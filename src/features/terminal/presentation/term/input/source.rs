//! [`KeystrokeSource`]: diffs IME snapshots against a rolling mirror window and guards desync.
//! The window re-anchors from typed history, front-padded with [`MIRROR_FILLER`], never to empty;
//! sound only because both bridges apply the republished state inside the keystroke's round trip.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

use frust::authoring::{EditingState, Key, Modifiers, NamedKey};
use zeroize::{Zeroize, Zeroizing};

use super::bytes::{
    BACKSPACE_BYTE, BarKey, ENTER_BYTE, Echo, RailKey, held_sequence, modified_sequence,
    named_key_bytes, paste_bytes, text_bytes,
};
use super::latch::{LatchState, Modifier, ModifierLatch, apply_latch, ctrl_target, single_unit};
use super::utf16::{clamp_front, clamp_index, diff, len_utf16, utf16_prefix, utf16_suffix};

/// UTF-16 units the published mirror may reach before a re-anchor.
pub const MIRROR_CAP: usize = 96;

/// One past the cap, since `reanchor_if_needed` fires on `len > MIRROR_CAP`; more would reallocate.
const MIRROR_STORE_CAP: usize = MIRROR_CAP + 1;

/// The gap to [`MIRROR_CAP`] is how many characters may be typed between platform `restartInput`s;
/// the gap to [`MIRROR_FLOOR`] is how many backspaces may land between two re-pads.
pub const MIRROR_TAIL: usize = 24;

/// The window is never shorter: a delete is only observable as a shortening, so filler makes up
/// what typed history cannot.
pub const MIRROR_FLOOR: usize = 4;

/// Pads the window's front so a soft backspace has something to remove. Not user text: it is
/// tracked by length and never counted as buffered. The one content test is the replay guard's,
/// which cannot tell a stale buffer's filler from a line's own leading spaces and trims both.
pub const MIRROR_FILLER: char = ' ';

/// Past it, the oldest typing cannot be backspaced into.
pub const HISTORY_CAP: usize = 256;

/// A ceiling on un-echoed `Key::Named(Backspace)` arms, not a queue.
pub const MAX_PENDING_BACKSPACES: usize = 4;

/// UTF-16 units one snapshot may delete before it reads as a desync. Two or three collapsed deletes
/// of a surrogate pair (6) is the genuine ceiling; 8 keeps headroom below [`MIRROR_TAIL`]. The diff
/// deletes the whole tail after the first difference, so a keyboard replacement that changes a
/// character more than this many units before the window's end is refused: nothing is sent and
/// the window is re-published.
pub const MAX_SNAPSHOT_DELETE: usize = 8;

/// 2: an emoji panel commits a surrogate pair for one tap.
const SINGLE_KEYSTROKE_UNITS: usize = 2;

/// 16: a gesture-typed word of fifteen letters plus its trailing space. A word-shaped stale line
/// is caught by the guard's content test instead.
pub const MAX_POST_SCRUB_ADD: usize = 16;

/// Below it a replay is one keystroke no rule can tell from the same key pressed again, and
/// refusing it would make that key permanently untypeable.
const MIN_REPLAY_DIGEST_UNITS: usize = SINGLE_KEYSTROKE_UNITS + 1;

/// Validated against its own text because these indices are echoed back; a bad range is `None`.
fn composing_range(state: &EditingState) -> Option<(i32, i32)> {
    if state.composing_base < 0 || state.composing_extent <= state.composing_base {
        return None;
    }
    let len = i32::try_from(len_utf16(&state.text)).unwrap_or(i32::MAX);
    let base = state.composing_base.min(len);
    let extent = state.composing_extent.min(len);
    (extent > base).then_some((base, extent))
}

/// Both spellings: a pasted `"\r\n"` is two Returns on the way out.
fn carries_return(text: &str) -> bool {
    text.contains(['\n', '\r'])
}

/// The one Return-carrying add the stale-snapshot guard admits: it has no command text to replay.
fn is_bare_return(text: &str) -> bool {
    matches!(text, "\n" | "\r" | "\r\n")
}

/// Post-scrub shape test: a bare Return, any single keystroke, or one word of at most
/// [`MAX_POST_SCRUB_ADD`] alphanumerics plus a trailing space (`"status "`, never `"sudo -i"`).
fn is_one_commit(added: &str) -> bool {
    if carries_return(added) {
        return is_bare_return(added);
    }
    let units = len_utf16(added);
    if units <= SINGLE_KEYSTROKE_UNITS {
        return true;
    }
    if units > MAX_POST_SCRUB_ADD {
        return false;
    }
    added
        .strip_suffix(' ')
        .unwrap_or(added)
        .chars()
        .all(char::is_alphanumeric)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputClass {
    /// Nothing derivable: our own echo, a composition bracket, a latch tap.
    #[default]
    None,
    Text,
    Backspace,
    Enter,
    Composing,
    Sequence,
    Latch,
    /// An oversized delete or a replayed submitted line: nothing emitted, mirror re-published.
    Desync,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Emission {
    pub bytes: Vec<u8>,
    /// The caller must publish [`KeystrokeSource::published`] so the platform mirror follows.
    pub reconciled: bool,
    pub class: InputClass,
    pub echo: Option<Echo>,
}

impl Emission {
    fn inert(class: InputClass) -> Self {
        Self {
            bytes: Vec::new(),
            reconciled: false,
            class,
            echo: None,
        }
    }

    fn pressed(bytes: Vec<u8>, class: InputClass, echo: Echo) -> Self {
        Self {
            bytes,
            reconciled: false,
            class,
            echo: Some(echo),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty() && !self.reconciled && self.class == InputClass::None
    }
}

/// Not an `EditingState`: a composing snapshot carries the whole mirror, so it is held `Zeroizing`.
struct ComposingEcho {
    /// Never clamped: a composition's indices are indices into this.
    text: Zeroizing<String>,
    selection_base: i32,
    selection_extent: i32,
    composing_base: i32,
    composing_extent: i32,
}

impl ComposingEcho {
    /// Pre-allocated at the mirror's bound so an ordinary composition never grows it.
    fn new() -> Self {
        Self {
            text: Zeroizing::new(String::with_capacity(MIRROR_STORE_CAP * 3)),
            selection_base: -1,
            selection_extent: -1,
            composing_base: -1,
            composing_extent: -1,
        }
    }

    /// Rebuilt per call so the plain copy lives only as long as the platform round trip.
    fn state(&self) -> EditingState {
        EditingState {
            text: self.text.as_str().to_owned(),
            selection_base: self.selection_base,
            selection_extent: self.selection_extent,
            composing_base: self.composing_base,
            composing_extent: self.composing_extent,
        }
    }

    fn units(&self) -> usize {
        len_utf16(&self.text)
    }
}

/// Shared behind `Rc<RefCell<_>>` by the grid and key bar so both emit through one latch. Buffers
/// are `Zeroizing` and rewritten in place; the unbounded composing echo is zeroize-then-push.
pub struct KeystrokeSource {
    /// The diff baseline: `filler` units of [`MIRROR_FILLER`], then a suffix of `history`.
    mirror: Zeroizing<String>,
    filler: usize,
    history: Zeroizing<String>,
    /// The platform's own selection over the window, echoed by `published` so a range the
    /// keyboard selects before a replacement is still selected when it deletes. `None` is a
    /// caret at the end; every window the source builds itself drops it.
    selection: Option<(i32, i32)>,
    /// Echoed verbatim by `published` so the paint-pass republish cannot destroy the composition.
    composing: Option<ComposingEcho>,
    /// Armed by every scrub, spent by the next adding snapshot let through, re-armed by `desync`.
    baseline_dropped: bool,
    /// Keyed digest and UTF-16 length of the dropped baseline past its leading spaces, never
    /// plaintext.
    dropped: Option<(u64, usize)>,
    /// Per-instance seed, so a digest is meaningless outside this source.
    replay_seed: RandomState,
    /// Armed by `Key::Named(Backspace)`, consumed by the matching snapshot shortening.
    pending_backspaces: usize,
    latch: ModifierLatch,
    revision: u64,
    reconciles: u64,
    emitted: usize,
}

impl Default for KeystrokeSource {
    fn default() -> Self {
        Self::new()
    }
}

impl KeystrokeSource {
    /// Reserved at steady-state capacity (3 bytes per UTF-16 unit), since growth frees plaintext.
    /// History gets one unit more: an outward clamp can leave `HISTORY_CAP + 1` units.
    pub fn new() -> Self {
        let mut source = Self {
            mirror: Zeroizing::new(String::with_capacity(MIRROR_STORE_CAP * 3)),
            filler: 0,
            history: Zeroizing::new(String::with_capacity((HISTORY_CAP + 1) * 3)),
            selection: None,
            composing: None,
            baseline_dropped: false,
            dropped: None,
            replay_seed: RandomState::new(),
            pending_backspaces: 0,
            latch: ModifierLatch::NONE,
            revision: 0,
            reconciles: 0,
            emitted: 0,
        };
        source.refill();
        source
    }

    /// While composing, the platform's own snapshot, so re-publishing is a no-op on both bridges.
    pub fn published(&self) -> EditingState {
        if let Some(echo) = &self.composing {
            return echo.state();
        }
        let end = i32::try_from(len_utf16(&self.mirror)).unwrap_or(i32::MAX);
        let (selection_base, selection_extent) = self.selection.unwrap_or((end, end));
        EditingState {
            text: self.mirror.as_str().to_owned(),
            selection_base,
            selection_extent,
            composing_base: -1,
            composing_extent: -1,
        }
    }

    pub fn latch(&self) -> ModifierLatch {
        self.latch
    }

    /// Test-only: the one accessor that hands out plaintext.
    #[cfg(test)]
    pub fn mirror(&self) -> &str {
        &self.mirror
    }

    /// An upper bound (the mirror is also inside history) that leaves filler out; `0` means
    /// nothing is retained.
    pub fn buffered_units(&self) -> usize {
        len_utf16(self.typed())
            + len_utf16(&self.history)
            + self.composing.as_ref().map_or(0, ComposingEcho::units)
    }

    /// The leading [`MIRROR_FILLER`] units of the published window.
    pub fn filler_units(&self) -> usize {
        self.filler
    }

    /// The window past its filler; filler is ASCII, so its unit count is its byte count.
    fn typed(&self) -> &str {
        &self.mirror[self.filler..]
    }

    pub fn reconciles(&self) -> u64 {
        self.reconciles
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn emitted(&self) -> usize {
        self.emitted
    }

    pub fn is_composing(&self) -> bool {
        self.composing.is_some()
    }

    /// Zeroizes each buffer's whole capacity without reallocating, re-pads the window with filler
    /// and arms the post-scrub guard. The latch survives: not a secret, and a paint-pass blur must
    /// not write the key bar's signal.
    pub fn scrub(&mut self) {
        let line = self.typed().trim_start_matches(MIRROR_FILLER);
        let units = len_utf16(line);
        self.dropped = (units >= MIN_REPLAY_DIGEST_UNITS).then(|| (self.digest(line), units));
        self.mirror.zeroize();
        self.history.zeroize();
        self.refill();
        self.composing = None;
        self.pending_backspaces = 0;
        self.baseline_dropped = true;
        self.revision += 1;
    }

    /// Counted as a re-anchor: it costs one platform `restartInput`.
    fn submit_line(&mut self) -> bool {
        self.scrub();
        self.reconciles += 1;
        true
    }

    /// Emits nothing and re-publishes the believed state. Re-arms the shot, since the baseline is
    /// unchanged; idempotent, so it cannot livelock.
    fn desync(&mut self) -> Emission {
        self.pending_backspaces = 0;
        self.selection = None;
        self.baseline_dropped = true;
        self.reconciles += 1;
        self.revision += 1;
        Emission {
            bytes: Vec::new(),
            reconciled: true,
            class: InputClass::Desync,
            echo: None,
        }
    }

    fn digest(&self, text: &str) -> u64 {
        self.replay_seed.hash_one(text)
    }

    /// Compared past leading spaces, the form `scrub` digests, so no split of a stale buffer's
    /// spaces between filler and line decides the match. A prefix test, so the line plus typing
    /// during the window (`"hunter2x"`) is caught too; sound because `utf16_prefix` rounds inward.
    fn is_replay(&self, added: &str) -> bool {
        let Some((digest, units)) = self.dropped else {
            return false;
        };
        let head = utf16_prefix(added.trim_start_matches(MIRROR_FILLER), units);
        len_utf16(head) == units && self.digest(head) == digest
    }

    /// Rewrites the echo in place so a composing keystroke leaves no plaintext copy.
    fn set_composing(&mut self, text: &str, selection: (i32, i32), composing: (i32, i32)) {
        let echo = self.composing.get_or_insert_with(ComposingEcho::new);
        echo.text.zeroize();
        echo.text.push_str(text);
        echo.selection_base = selection.0;
        echo.selection_extent = selection.1;
        echo.composing_base = composing.0;
        echo.composing_extent = composing.1;
    }

    /// The one place bytes are produced; a single-unit emission spends every one-shot together.
    fn emit(&mut self, data: &[u8], transient: ModifierLatch) -> Vec<u8> {
        if data.is_empty() {
            return Vec::new();
        }
        let effective = self.latch.union(transient);
        let out = apply_latch(effective, data);
        if single_unit(data).is_some() && self.latch.armed() {
            self.latch = self.latch.spent();
        }
        self.emitted += out.len();
        self.revision += 1;
        out
    }

    /// Picks the variant an armed modifier has and consumes only that flag; Ctrl/Alt on a non-F-key
    /// stay armed and never reach the bytes.
    fn emit_sequence(&mut self, sequence: &'static [u8], transient: ModifierLatch) -> Vec<u8> {
        let chosen = modified_sequence(sequence, self.latch.union(transient));
        let out = self.emit(chosen.map_or(sequence, |(variant, _)| variant), transient);
        if let Some((_, spent)) = chosen {
            self.latch.spend(spent);
        }
        out
    }

    /// A held-modifier form: the rail and bar latch is neither read nor spent.
    fn emit_held(&mut self, bytes: Vec<u8>) -> Vec<u8> {
        self.emitted += bytes.len();
        self.revision += 1;
        bytes
    }

    /// Rewrites both buffers in place and stores only the clamped suffix, so no plaintext
    /// escapes a scrub. History is clamped before the push so `head` cannot underflow. Filler
    /// survives only as the leading run the snapshot kept in common, and is clamped away first.
    fn set_mirror(&mut self, next: &str) {
        let kept = utf16_suffix(next, MIRROR_STORE_CAP);
        let clamped = len_utf16(next) - len_utf16(kept);
        let common = next
            .chars()
            .take(self.filler)
            .take_while(|&ch| ch == MIRROR_FILLER)
            .count();
        let filler = common.saturating_sub(clamped);
        let typed = &kept[filler..];
        let head = self.history.len() - self.typed().len();
        self.history.truncate(head);
        clamp_front(
            &mut self.history,
            HISTORY_CAP.saturating_sub(len_utf16(typed)),
        );
        self.history.push_str(typed);
        self.mirror.zeroize();
        self.mirror.push_str(kept);
        self.filler = filler;
        self.selection = None;
    }

    /// The newest typed history, with filler making up any shortfall to [`MIRROR_TAIL`].
    fn refill(&mut self) {
        // A byte range, so the refill copies between scrubbed buffers with no temporary.
        let start = self.history.len() - utf16_suffix(&self.history, MIRROR_TAIL).len();
        let pad = MIRROR_TAIL.saturating_sub(len_utf16(&self.history[start..]));
        self.mirror.zeroize();
        self.mirror.extend(std::iter::repeat_n(MIRROR_FILLER, pad));
        self.mirror.push_str(&self.history[start..]);
        self.filler = pad;
        self.selection = None;
    }

    /// Costs one platform `restartInput`, so the caller must publish.
    fn reanchor(&mut self) -> bool {
        self.refill();
        self.reconciles += 1;
        self.revision += 1;
        true
    }

    fn reanchor_if_needed(&mut self) -> bool {
        let len = len_utf16(&self.mirror);
        if (MIRROR_FLOOR..=MIRROR_CAP).contains(&len) {
            return false;
        }
        self.reanchor()
    }

    /// Order: a live composition only reports and leaves the post-scrub shot armed; then the desync
    /// guards; a shortening consumes an armed backspace echo; backspaces and added text go through
    /// the latch; a Return in the add drops the baseline, else the snapshot becomes the mirror.
    pub fn on_snapshot(&mut self, state: &EditingState) -> Emission {
        if let Some((base, extent)) = composing_range(state) {
            // Report-only: re-publishing mid-composition destroys the platform's composition.
            let len = i32::try_from(len_utf16(&state.text)).unwrap_or(i32::MAX);
            self.set_composing(
                &state.text,
                (
                    clamp_index(state.selection_base, len),
                    clamp_index(state.selection_extent, len),
                ),
                (base, extent),
            );
            self.revision += 1;
            return Emission::inert(InputClass::Composing);
        }
        self.composing = None;

        let rewrite = diff(&self.mirror, &state.text);
        let (removed, erased) = (rewrite.units, rewrite.chars);
        // Owned here so its drop scrubs it.
        let added = Zeroizing::new(rewrite.retyped);

        if !added.is_empty() {
            // The platform may still hold the dropped line (Return on iOS, none on Android) and
            // nothing was removed. The shot is spent only here; a refusal re-arms in `desync`.
            let armed = std::mem::take(&mut self.baseline_dropped);
            if armed {
                if self.is_replay(&added) || !is_one_commit(&added) {
                    return self.desync();
                }
                self.dropped = None;
            }
        }

        // Past the cap a removal confined to filler is a word delete with no text to protect: one
        // backspace and a re-pad. Up to the cap it is collapsed taps, one delete each.
        let filler_run =
            removed > MAX_SNAPSHOT_DELETE && added.is_empty() && self.typed().is_empty();
        if removed > MAX_SNAPSHOT_DELETE && !filler_run {
            return self.desync();
        }

        // Counted in characters: a shell erases one per delete, and a key backspace echoes as one
        // character gone however many units it spanned.
        let mut backspaces = if filler_run { 1 } else { erased };
        if backspaces > 0 {
            let echoed = if filler_run { removed } else { backspaces };
            let consumed = echoed.min(self.pending_backspaces);
            backspaces = backspaces.saturating_sub(consumed);
            self.pending_backspaces -= consumed;
        } else {
            self.pending_backspaces = 0;
        }

        let mut bytes = Vec::new();
        if backspaces > 0 {
            bytes.extend(self.emit(&vec![BACKSPACE_BYTE; backspaces], ModifierLatch::NONE));
        }
        if !added.is_empty() {
            bytes.extend(self.emit(&text_bytes(&added), ModifierLatch::NONE));
        }

        let class = match (removed > 0, added.as_str()) {
            (_, text) if is_bare_return(text) => InputClass::Enter,
            (_, "") if removed > 0 => InputClass::Backspace,
            (_, "") => InputClass::None,
            _ => InputClass::Text,
        };

        let reconciled = if carries_return(&added) {
            self.submit_line()
        } else if filler_run {
            self.reanchor()
        } else {
            self.set_mirror(&state.text);
            let reanchored = self.reanchor_if_needed();
            // Only a window stored whole is the platform's own text, so only then are its
            // offsets ours.
            if !reanchored && self.mirror.as_str() == state.text {
                let len = i32::try_from(len_utf16(&state.text)).unwrap_or(i32::MAX);
                self.selection = Some((
                    clamp_index(state.selection_base, len),
                    clamp_index(state.selection_extent, len),
                ));
            }
            reanchored
        };
        Emission {
            bytes,
            reconciled,
            class,
            echo: None,
        }
    }

    /// No platform mirror on desktop: the mirror is untouched unless the commit carries a Return.
    pub fn on_commit(&mut self, text: &str) -> Emission {
        self.composing = None;
        if text.is_empty() {
            return Emission::inert(InputClass::None);
        }
        let class = if is_bare_return(text) {
            InputClass::Enter
        } else {
            InputClass::Text
        };
        let bytes = self.emit(&text_bytes(text), ModifierLatch::NONE);
        let reconciled = carries_return(text) && self.submit_line();
        Emission {
            bytes,
            reconciled,
            class,
            echo: None,
        }
    }

    /// Literal text, so an armed latch neither transforms it nor is spent by it.
    pub fn on_paste(&mut self, text: &str, bracketed: bool) -> Emission {
        self.composing = None;
        let bytes = paste_bytes(text, bracketed);
        if bytes.is_empty() {
            return Emission::inert(InputClass::None);
        }
        self.emitted += bytes.len();
        self.revision += 1;
        let reconciled = bytes.contains(&ENTER_BYTE) && self.submit_line();
        Emission {
            bytes,
            reconciled,
            class: InputClass::Text,
            echo: None,
        }
    }

    pub fn on_compose(&mut self, text: &str) -> Emission {
        if text.is_empty() {
            self.composing = None;
            return Emission::inert(InputClass::None);
        }
        let units = i32::try_from(len_utf16(text)).unwrap_or(i32::MAX);
        self.set_composing(text, (units, units), (0, units));
        self.revision += 1;
        Emission::inert(InputClass::Composing)
    }

    pub fn on_composition_end(&mut self) -> Emission {
        if self.composing.take().is_some() {
            self.revision += 1;
        }
        Emission::inert(InputClass::None)
    }

    /// `Key::Named(Backspace)` arms the dedupe that swallows the platform's echo; Android's Return
    /// (`IME_ACTION_DONE`) drops the baseline as iOS's literal `"\n"` does. A Meta character is
    /// inert, reported as an empty one is.
    pub fn on_key(&mut self, key: &Key, mods: Modifiers) -> Emission {
        let transient = ModifierLatch::from_modifiers(mods);
        match key {
            Key::Named(named) => {
                if *named == NamedKey::Backspace {
                    self.pending_backspaces =
                        (self.pending_backspaces + 1).min(MAX_PENDING_BACKSPACES);
                }
                let class = match named {
                    NamedKey::Enter => InputClass::Enter,
                    NamedKey::Backspace => InputClass::Backspace,
                    _ => InputClass::Sequence,
                };
                let plain = named_key_bytes(*named);
                let bytes = match held_sequence(plain, mods) {
                    Some(held) => self.emit_held(held),
                    None => self.emit_sequence(plain, transient),
                };
                let reconciled = *named == NamedKey::Enter && self.submit_line();
                Emission {
                    bytes,
                    reconciled,
                    class,
                    echo: None,
                }
            }
            Key::Character(text) => {
                if text.is_empty() || mods.meta {
                    return Emission::inert(InputClass::None);
                }
                let class = if text == "\n" || text == "\r" {
                    InputClass::Enter
                } else {
                    InputClass::Text
                };
                let bytes = self.emit(&text_bytes(text), transient);
                let reconciled = carries_return(text) && self.submit_line();
                Emission {
                    bytes,
                    reconciled,
                    class,
                    echo: None,
                }
            }
        }
    }

    /// A latch cap is a two-state toggle that releases a lock; `Fn` and an out-of-range `F(n)`
    /// derive nothing.
    pub fn on_bar_key(&mut self, key: BarKey) -> Emission {
        let modifier = match key {
            BarKey::Ctrl => Modifier::Ctrl,
            BarKey::Alt => Modifier::Alt,
            BarKey::Shift => Modifier::Shift,
            _ => {
                let Some(sequence) = key.sequence() else {
                    return Emission::inert(InputClass::None);
                };
                let bytes = self.emit_sequence(sequence, ModifierLatch::NONE);
                return Emission::pressed(bytes, InputClass::Sequence, Echo::Bar(key));
            }
        };
        self.step_latch(modifier, LatchState::toggled)
    }

    /// Ctrl and Alt cycle Off, Once, Locked; Shift has no lock and toggles.
    pub fn on_latch(&mut self, modifier: Modifier) -> Emission {
        self.step_latch(modifier, LatchState::cycled)
    }

    fn step_latch(&mut self, modifier: Modifier, step: fn(LatchState) -> LatchState) -> Emission {
        let latch = &mut self.latch;
        let state = match modifier {
            Modifier::Ctrl => {
                latch.ctrl = step(latch.ctrl);
                latch.ctrl
            }
            Modifier::Alt => {
                latch.alt = step(latch.alt);
                latch.alt
            }
            Modifier::Shift => {
                latch.shift = !latch.shift;
                LatchState::held(latch.shift)
            }
        };
        self.revision += 1;
        Emission::pressed(Vec::new(), InputClass::Latch, Echo::Latch(modifier, state))
    }

    pub fn on_rail_key(&mut self, key: RailKey) -> Emission {
        let bytes = match key {
            RailKey::Chord(ch) => {
                if ch.len_utf16() != 1 || ctrl_target(u32::from(ch)).is_none() {
                    return Emission::inert(InputClass::None);
                }
                let mut unit = [0u8; 4];
                let data = ch.encode_utf8(&mut unit).as_bytes();
                self.emit(data, ModifierLatch::CTRL)
            }
            _ => match key.sequence() {
                Some(sequence) => self.emit(sequence, ModifierLatch::NONE),
                None => return Emission::inert(InputClass::None),
            },
        };
        Emission::pressed(bytes, InputClass::Sequence, Echo::Rail(key))
    }
}

#[cfg(test)]
mod tests {
    use super::super::harness::{held, hex, locked, press, snapshot, type_text};
    use super::*;

    /// What the platform holds once it applied the window: the current filler, then `text`.
    fn filled(source: &KeystrokeSource, text: &str) -> EditingState {
        snapshot(&format!("{}{text}", &source.mirror[..source.filler]))
    }

    fn pad(units: usize) -> String {
        MIRROR_FILLER.to_string().repeat(units)
    }

    /// iOS selects the mistyped span before it replaces it. A reply that collapsed the range made
    /// the keyboard delete one character and retype against a line it no longer matched.
    #[test]
    fn a_range_the_keyboard_selects_survives_the_reply_so_its_replacement_lands() {
        let mut source = KeystrokeSource::new();
        let mut line = String::new();
        for typed in ["h", "he", "hek", "hekl"] {
            let state = filled(&source, typed);
            shell_line(&mut line, &source.on_snapshot(&state).bytes);
        }
        let mut selecting = filled(&source, "hekl");
        let end = selecting.selection_extent;
        selecting.selection_base = end - 2;
        let emission = source.on_snapshot(&selecting);
        assert!(emission.bytes.is_empty() && !emission.reconciled);
        let reply = source.published();
        assert_eq!(
            (reply.selection_base, reply.selection_extent),
            (end - 2, end)
        );
        let deleted = filled(&source, "he");
        shell_line(&mut line, &source.on_snapshot(&deleted).bytes);
        let caret = source.published();
        assert_eq!(caret.selection_base, caret.selection_extent);
        let replaced = filled(&source, "help ");
        shell_line(&mut line, &source.on_snapshot(&replaced).bytes);
        assert_eq!(line, "help ");
    }

    /// A window the source builds itself has no platform offsets to echo.
    #[test]
    fn a_rebuilt_window_publishes_a_caret_at_its_end() {
        let mut source = KeystrokeSource::new();
        let mut selecting = filled(&source, "ab");
        source.on_snapshot(&selecting.clone());
        selecting.selection_base -= 1;
        source.on_snapshot(&selecting);
        source.scrub();
        let reply = source.published();
        let end = i32::try_from(len_utf16(&reply.text)).unwrap();
        assert_eq!((reply.selection_base, reply.selection_extent), (end, end));
    }

    /// One soft backspace: the published window less its last character.
    fn backspace(source: &mut KeystrokeSource) -> Emission {
        let window = source.mirror().to_string();
        let end = window.char_indices().next_back().map_or(0, |(at, _)| at);
        source.on_snapshot(&snapshot(&window[..end]))
    }

    #[test]
    fn one_appended_character_emits_one_byte() {
        let mut source = KeystrokeSource::new();
        let emission = source.on_snapshot(&filled(&source, "a"));
        assert_eq!(emission.bytes, b"a");
        assert_eq!(emission.class, InputClass::Text);
        assert!(!emission.reconciled, "no re-anchor this early");
    }

    #[test]
    fn a_swipe_typed_word_arrives_as_one_contiguous_burst() {
        let mut source = KeystrokeSource::new();
        let emission = source.on_snapshot(&filled(&source, "hello"));
        assert_eq!(emission.bytes, b"hello");
        assert_eq!(emission.class, InputClass::Text);
    }

    #[test]
    fn repeated_identical_characters_each_emit() {
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "aaa")), "616161");
    }

    #[test]
    fn a_shortened_snapshot_emits_one_backspace_per_removed_unit() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "abc");

        let one = source.on_snapshot(&filled(&source, "ab"));
        assert_eq!(hex(&one.bytes), "7f");
        assert_eq!(one.class, InputClass::Backspace);

        // The platform collapsed two deletes into one snapshot.
        let run = source.on_snapshot(&filled(&source, ""));
        assert_eq!(hex(&run.bytes), "7f7f");
    }

    #[test]
    fn a_replaced_span_rewrites_the_tail_from_the_first_difference() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "abc");
        let emission = source.on_snapshot(&filled(&source, "axyc"));
        assert_eq!(
            hex(&emission.bytes),
            "7f7f787963",
            "two deletes, then 'xyc'"
        );
        assert_eq!(emission.class, InputClass::Text);
    }

    /// A shell that edits only at its end, as a line editor does: each 0x7f erases one character,
    /// whatever its width; every other byte is accumulated and decoded as UTF-8.
    fn shell_line(line: &mut String, bytes: &[u8]) {
        fn flush(line: &mut String, pending: &mut Vec<u8>) {
            line.push_str(std::str::from_utf8(pending).expect("emitted bytes are UTF-8"));
            pending.clear();
        }
        let mut pending = Vec::new();
        for &byte in bytes {
            if byte == BACKSPACE_BYTE {
                flush(line, &mut pending);
                line.pop();
            } else {
                pending.push(byte);
            }
        }
        flush(line, &mut pending);
    }

    fn typed_then_replaced(typed: &str, next: &str) -> (String, Emission) {
        let mut source = KeystrokeSource::new();
        let mut line = String::new();
        shell_line(&mut line, &type_text(&mut source, typed));
        let emission = source.on_snapshot(&filled(&source, next));
        shell_line(&mut line, &emission.bytes);
        (line, emission)
    }

    #[test]
    fn a_suggestion_replacing_a_misspelt_word_leaves_the_shell_line_equal_to_the_window() {
        let (line, emission) = typed_then_replaced("hekp", "help");
        assert_eq!(line, "help");
        assert_eq!(hex(&emission.bytes), "7f7f6c70");
    }

    #[test]
    fn a_replacement_at_the_start_the_middle_and_the_end_of_a_word_rewrites_the_line() {
        for (typed, next) in [("xelp", "help"), ("hxlp", "help"), ("helx", "help")] {
            let (line, _) = typed_then_replaced(typed, next);
            assert_eq!(line, next, "{typed} to {next}");
        }
    }

    #[test]
    fn typing_after_a_replacement_continues_from_the_rewritten_line() {
        let mut source = KeystrokeSource::new();
        let mut line = String::new();
        shell_line(&mut line, &type_text(&mut source, "hekp"));
        shell_line(
            &mut line,
            &source.on_snapshot(&filled(&source, "help")).bytes,
        );
        shell_line(
            &mut line,
            &source.on_snapshot(&filled(&source, "help ")).bytes,
        );
        shell_line(
            &mut line,
            &source.on_snapshot(&filled(&source, "help me")).bytes,
        );
        assert_eq!(line, "help me");
    }

    #[test]
    fn a_replacement_that_also_changes_the_length_rewrites_the_line() {
        let (line, _) = typed_then_replaced("teh", "the ");
        assert_eq!(line, "the ");
    }

    #[test]
    fn a_wide_character_before_the_changed_span_is_kept_whole() {
        let (line, emission) = typed_then_replaced("\u{1f600}ab", "\u{1f600}xb");
        assert_eq!(line, "\u{1f600}xb", "the pair survives the rewrite");
        assert_eq!(
            hex(&emission.bytes),
            "7f7f7862",
            "two deletes for 'ab', then 'xb'"
        );

        let (line, wide) = typed_then_replaced("a\u{1f600}b", "a\u{1f601}b");
        assert_eq!(line, "a\u{1f601}b", "'a' survives: the pair is one delete");
        assert_eq!(
            hex(&wide.bytes),
            format!("{}{}", "7f".repeat(2), hex("\u{1f601}b".as_bytes())),
            "one delete for 'b', one for the pair, then the new tail"
        );
    }

    #[test]
    fn a_rewrite_one_over_the_delete_cap_is_a_desync_with_no_bytes() {
        let mut source = KeystrokeSource::new();
        let typed = format!("x{}", "a".repeat(MAX_SNAPSHOT_DELETE));
        type_text(&mut source, &typed);
        let next = format!("y{}", "a".repeat(MAX_SNAPSHOT_DELETE));
        let emission = source.on_snapshot(&filled(&source, &next));
        assert!(emission.bytes.is_empty());
        assert_eq!(emission.class, InputClass::Desync);
        assert!(emission.reconciled, "the window is published back");
    }

    #[test]
    fn ios_delivers_return_as_a_literal_newline_and_it_emits_cr() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ls");
        let emission = source.on_snapshot(&filled(&source, "ls\n"));
        assert_eq!(hex(&emission.bytes), "0d", "CR, never LF");
        assert_eq!(emission.class, InputClass::Enter);

        assert!(emission.reconciled, "the window re-anchors, to filler");
        assert_eq!(source.typed(), "", "no `\\n` is left in the mirror");
        assert_eq!(source.buffered_units(), 0, "…and none in history either");
    }

    #[test]
    fn the_keystroke_after_a_return_diffs_against_an_empty_baseline() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ls");
        source.on_snapshot(&filled(&source, "ls\n"));

        // The platform reconciled to the empty mirror inside the same round trip.
        assert_eq!(
            hex(&type_text(&mut source, "x")),
            "78",
            "one byte, not `lsx`"
        );
        assert_eq!(source.typed(), "x");
    }

    #[test]
    fn a_multi_line_paste_sends_every_return_and_still_leaves_no_newline() {
        let mut source = KeystrokeSource::new();
        let emission = source.on_snapshot(&filled(&source, "a\nb"));
        assert_eq!(hex(&emission.bytes), "610d62", "'a', CR, 'b'");
        assert!(emission.reconciled);
        assert_eq!(source.buffered_units(), 0, "the whole paste is dropped");
    }

    #[test]
    fn a_paste_whose_only_newline_is_past_the_cap_does_not_submit_the_line() {
        use super::super::bytes::PASTE_LIMIT;
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "hunter2");
        let text = format!("{}\nls", "a".repeat(PASTE_LIMIT));
        let emission = source.on_paste(&text, false);
        assert_eq!(emission.bytes.len(), PASTE_LIMIT);
        assert!(!emission.bytes.contains(&ENTER_BYTE));
        assert!(
            !emission.reconciled,
            "no CR was sent, so no line was submitted"
        );
        assert!(source.buffered_units() > 0, "the mirror is not scrubbed");

        assert!(source.on_paste("ls\n", false).reconciled);
    }

    #[test]
    fn android_delivers_return_as_a_key_event_and_it_emits_the_same_cr() {
        let mut source = KeystrokeSource::new();
        let emission = source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        assert_eq!(hex(&emission.bytes), "0d");
        assert_eq!(emission.class, InputClass::Enter);
    }

    #[test]
    fn an_android_return_key_drops_the_baseline_the_same_way_ios_does() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "hunter2");
        assert!(source.buffered_units() > 0);

        let emission = source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        assert!(emission.reconciled, "one restartInput, on the rarest key");
        assert_eq!(source.buffered_units(), 0);
        assert_eq!(hex(&type_text(&mut source, "x")), "78");
    }

    #[test]
    fn a_stale_snapshot_after_a_return_replays_nothing_to_the_host() {
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "ls")), "6c73");
        let submitted = source.on_snapshot(&filled(&source, "ls\n"));
        assert_eq!(hex(&submitted.bytes), "0d", "the Return went out");
        assert_eq!(source.typed(), "", "…and guard 1 dropped the baseline");
        let sent = source.emitted();

        // The platform's stale buffer, not `source.mirror()`, which would hide the replay.
        let stale = source.on_snapshot(&filled(&source, "ls\n"));
        assert!(
            stale.bytes.is_empty(),
            "NOTHING is re-emitted, got {}",
            hex(&stale.bytes)
        );
        assert_eq!(stale.class, InputClass::Desync);
        assert!(stale.reconciled, "…and the caller re-publishes");
        assert_eq!(source.emitted(), sent, "not one byte reached the session");
        assert_eq!(
            source.published().text,
            pad(MIRROR_TAIL),
            "the filler baseline is what the platform is pulled back to"
        );
    }

    #[test]
    fn the_stale_android_shape_carries_no_newline_and_is_still_caught() {
        // `IME_ACTION_DONE` leaves as an editor action, so Android's stale buffer has no newline.
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "sudo -i")), "7375646f202d69");
        assert_eq!(
            hex(&source
                .on_key(&Key::Named(NamedKey::Enter), Modifiers::default())
                .bytes),
            "0d"
        );
        assert_eq!(source.typed(), "", "…leaving a filler baseline, armed");
        let sent = source.emitted();

        let stale = source.on_snapshot(&filled(&source, "sudo -i"));
        assert!(
            stale.bytes.is_empty(),
            "a missing newline is no excuse, got {}",
            hex(&stale.bytes)
        );
        assert_eq!(stale.class, InputClass::Desync);
        assert!(stale.reconciled, "…and the caller re-publishes");
        assert_eq!(source.emitted(), sent, "not one byte reached the session");
        assert_eq!(
            source.published().text,
            pad(MIRROR_TAIL),
            "the filler baseline is what the platform is pulled back to"
        );
    }

    #[test]
    fn the_stale_ios_shape_carries_the_return_and_is_caught_separately() {
        // iOS keeps the literal Return in its stale buffer.
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "sudo -i")), "7375646f202d69");
        assert_eq!(
            hex(&source.on_snapshot(&filled(&source, "sudo -i\r")).bytes),
            "0d",
            "the Return went out"
        );
        assert_eq!(source.typed(), "", "…leaving a filler baseline, armed");
        let sent = source.emitted();

        let stale = source.on_snapshot(&filled(&source, "sudo -i\r"));
        assert!(
            stale.bytes.is_empty(),
            "no replay from the iOS shape either"
        );
        assert_eq!(stale.class, InputClass::Desync);
        assert!(stale.reconciled);
        assert_eq!(source.emitted(), sent);
    }

    #[test]
    fn genuine_first_input_after_a_return_still_lands() {
        let cases: [(&str, &str); 4] = [
            ("x", "78"),
            ("\u{1f600}", "f09f9880"),
            ("status", "737461747573"),
            ("status ", "73746174757320"),
        ];
        for (first, expected) in cases {
            let mut source = KeystrokeSource::new();
            assert_eq!(hex(&type_text(&mut source, "ls")), "6c73");
            assert_eq!(
                hex(&source.on_snapshot(&filled(&source, "ls\n")).bytes),
                "0d"
            );
            assert_eq!(source.typed(), "", "armed, on a filler baseline");

            let emission = source.on_snapshot(&filled(&source, first));
            assert_eq!(hex(&emission.bytes), expected, "{first:?} must land");
            assert_eq!(emission.class, InputClass::Text);
            assert_eq!(source.typed(), first, "…and become the new baseline");
        }
    }

    #[test]
    fn a_no_op_snapshot_does_not_spend_the_stale_shot() {
        // Gboard's `finishComposingText()` re-sends the mirror unchanged without spending the shot.
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "ls")), "6c73");
        assert_eq!(
            hex(&source.on_snapshot(&filled(&source, "ls\n")).bytes),
            "0d"
        );
        assert_eq!(source.typed(), "", "the baseline was dropped");
        let sent = source.emitted();

        let no_op = source.on_snapshot(&filled(&source, ""));
        assert!(no_op.bytes.is_empty());
        assert_eq!(no_op.class, InputClass::None);
        assert_eq!(source.emitted(), sent, "a positive precondition: no-op");

        let stale = source.on_snapshot(&filled(&source, "ls -la"));
        assert!(
            stale.bytes.is_empty(),
            "the shot was spent on a no-op, got {}",
            hex(&stale.bytes)
        );
        assert_eq!(stale.class, InputClass::Desync);
        assert!(stale.reconciled);
        assert_eq!(source.emitted(), sent, "not one byte reached the session");
    }

    #[test]
    fn the_one_commit_test_admits_a_keystroke_and_rejects_a_line() {
        let cases: [(&str, bool, &str); 12] = [
            ("x", true, "one character"),
            (" ", true, "…whatever character it is"),
            ("-", true, "…including shell punctuation"),
            ("\u{1f600}", true, "an emoji tap is two units, one commit"),
            ("\n", true, "a bare Return has no command text to replay"),
            ("\r\n", true, "…in either spelling"),
            ("status", true, "one gesture-typed word"),
            ("status ", true, "…plus the space a gesture commit appends"),
            ("ls -la", false, "a shell line's whitespace gives it away"),
            ("cd /tmp", false, "…as does its punctuation"),
            ("ls\n", false, "a Return WITH text is the stale-line shape"),
            (
                "abcdefghijklmnopq",
                false,
                "one unit past the bound is no longer one commit",
            ),
        ];
        for (added, expected, why) in cases {
            assert_eq!(is_one_commit(added), expected, "{added:?}: {why}");
        }
        assert_eq!(
            len_utf16("abcdefghijklmnopq"),
            MAX_POST_SCRUB_ADD + 1,
            "the long case really is one past the bound"
        );
    }

    #[test]
    fn the_stale_guard_is_one_shot_and_never_suppresses_ordinary_typing() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ls");
        source.on_snapshot(&filled(&source, "ls\n"));

        assert_eq!(
            hex(&type_text(&mut source, "x")),
            "78",
            "typing still lands"
        );
        let second = source.on_snapshot(&filled(&source, "x\n"));
        assert_eq!(hex(&second.bytes), "0d", "the next line still submits");
        assert_eq!(second.class, InputClass::Enter);
        let stale = source.on_snapshot(&filled(&source, "x\n"));
        assert!(stale.bytes.is_empty());
        assert_eq!(stale.class, InputClass::Desync);
    }

    #[test]
    fn a_return_and_nothing_else_is_let_through_after_a_return() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ls");
        assert_eq!(
            hex(&source.on_snapshot(&filled(&source, "ls\n")).bytes),
            "0d"
        );

        let blank = source.on_snapshot(&filled(&source, "\n"));
        assert_eq!(hex(&blank.bytes), "0d", "the blank line still submits");
        assert_eq!(blank.class, InputClass::Enter);
        assert_eq!(source.buffered_units(), 0, "and still keeps nothing");
    }

    #[test]
    fn a_second_stale_snapshot_in_the_same_window_replays_nothing_either() {
        // The same stale buffer can be polled on several frames.
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "sudo -i")), "7375646f202d69");
        assert_eq!(
            hex(&source
                .on_key(&Key::Named(NamedKey::Enter), Modifiers::default())
                .bytes),
            "0d"
        );
        assert_eq!(source.typed(), "", "armed, on a filler baseline");
        let sent = source.emitted();

        for round in 1..=2 {
            let stale = source.on_snapshot(&filled(&source, "sudo -i"));
            assert!(
                stale.bytes.is_empty(),
                "round {round} replayed {}",
                hex(&stale.bytes)
            );
            assert_eq!(stale.class, InputClass::Desync, "round {round}");
            assert!(stale.reconciled, "round {round} must re-publish");
            assert_eq!(
                source.emitted(),
                sent,
                "round {round}: bytes reached the session"
            );
        }
        assert_eq!(
            source.published().text,
            pad(MIRROR_TAIL),
            "the filler baseline is still what the platform is pulled back to"
        );

        assert_eq!(hex(&type_text(&mut source, "x")), "78");
    }

    #[test]
    fn an_oversized_delete_desync_leaves_the_guard_armed_for_the_frame_after_it() {
        let mut source = KeystrokeSource::new();
        let typed = "a".repeat(MIRROR_CAP / 2);
        type_text(&mut source, &typed);
        let sent = source.emitted();
        assert_eq!(
            sent,
            typed.len(),
            "a positive precondition: it all went out"
        );

        let over = &typed[..typed.len() - (MAX_SNAPSHOT_DELETE + 1)];
        let refused = source.on_snapshot(&filled(&source, over));
        assert_eq!(refused.class, InputClass::Desync);
        assert_eq!(source.typed(), typed, "the baseline does not move");

        // A bulk add is what a bridge one frame behind reports.
        let mut bulk = typed.clone();
        bulk.push_str("wholly different text");
        let after = source.on_snapshot(&filled(&source, &bulk));
        assert!(
            after.bytes.is_empty(),
            "the frame after a desync was unguarded: {}",
            hex(&after.bytes)
        );
        assert_eq!(after.class, InputClass::Desync);
        assert_eq!(source.emitted(), sent, "not one byte reached the session");

        assert_eq!(hex(&type_text(&mut source, "x")), "78");
    }

    #[test]
    fn a_word_shaped_stale_line_is_refused_on_its_content_not_its_shape() {
        // By shape `"hunter2"` is one commit; only the content test refuses it.
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "hunter2")), "68756e74657232");
        assert_eq!(
            hex(&source
                .on_key(&Key::Named(NamedKey::Enter), Modifiers::default())
                .bytes),
            "0d"
        );
        assert_eq!(source.typed(), "", "armed, on a filler baseline");
        assert!(
            is_one_commit("hunter2"),
            "the shape rule admits it — the content rule is what must not"
        );
        let sent = source.emitted();

        let stale = source.on_snapshot(&filled(&source, "hunter2"));
        assert!(
            stale.bytes.is_empty(),
            "the password replayed to the host: {}",
            hex(&stale.bytes)
        );
        assert_eq!(stale.class, InputClass::Desync);
        assert!(stale.reconciled, "…and the caller re-publishes");
        assert_eq!(source.emitted(), sent, "not one byte reached the session");
        assert_eq!(source.published().text, pad(MIRROR_TAIL));
    }

    #[test]
    fn a_stale_line_plus_a_character_typed_during_the_window_is_refused_whole() {
        // Refused whole rather than emitting the `x` alone: a fragment of a keystroke run is worse
        // than a dropped one.
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "hunter2")), "68756e74657232");
        assert_eq!(
            hex(&source
                .on_key(&Key::Named(NamedKey::Enter), Modifiers::default())
                .bytes),
            "0d"
        );
        assert!(
            is_one_commit("hunter2x"),
            "a positive precondition: by shape this is one commit too"
        );
        let sent = source.emitted();

        let stale = source.on_snapshot(&filled(&source, "hunter2x"));
        assert!(
            stale.bytes.is_empty(),
            "replay-plus-suffix emitted {}",
            hex(&stale.bytes)
        );
        assert_eq!(stale.class, InputClass::Desync);
        assert_eq!(source.emitted(), sent, "not one byte reached the session");

        assert_eq!(hex(&type_text(&mut source, "x")), "78");
    }

    #[test]
    fn a_genuine_gesture_word_after_a_word_shaped_line_still_lands() {
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "hunter2")), "68756e74657232");
        assert_eq!(
            hex(&source
                .on_key(&Key::Named(NamedKey::Enter), Modifiers::default())
                .bytes),
            "0d"
        );
        assert!(
            source.dropped.is_some(),
            "a positive precondition: the digest really is armed"
        );

        let emission = source.on_snapshot(&filled(&source, "status"));
        assert_eq!(
            hex(&emission.bytes),
            "737461747573",
            "a genuine swipe word must still land"
        );
        assert_eq!(emission.class, InputClass::Text);
        assert_eq!(source.typed(), "status", "…and become the new baseline");
        assert!(
            source.dropped.is_none(),
            "the spent shot takes the dropped line's fingerprint with it"
        );
    }

    #[test]
    fn the_replay_digest_is_seeded_per_instance_and_keeps_no_plaintext() {
        // Lengths match and digests do not: the seed is a per-instance `RandomState`.
        let line = "hunter2";
        let mut first = KeystrokeSource::new();
        let mut second = KeystrokeSource::new();
        for source in [&mut first, &mut second] {
            type_text(source, line);
            source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        }

        let (first_digest, first_units) = first.dropped.expect("the dropped line is recorded");
        let (second_digest, second_units) = second.dropped.expect("…in both sources");
        assert_eq!(
            (first_units, second_units),
            (len_utf16(line), len_utf16(line)),
            "a length and a digest is ALL that is kept"
        );
        assert_ne!(
            first_digest, second_digest,
            "two sources digest the same line identically: the seed is fixed"
        );
        for probe in ["", "a", "ls -la", "hunter2x"] {
            assert_ne!(
                first.digest(probe),
                second.digest(probe),
                "{probe:?} digests the same in both sources"
            );
        }
        assert_eq!(first.digest(line), first_digest);
        assert_eq!(first.buffered_units(), 0);
        assert_eq!(first.published().text, pad(MIRROR_TAIL));
    }

    #[test]
    fn a_one_keystroke_baseline_records_no_digest_and_stays_typeable() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ls");
        source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        assert!(
            len_utf16("ls") < MIN_REPLAY_DIGEST_UNITS,
            "`ls` really is inside one keystroke's worth"
        );
        assert!(
            source.dropped.is_none(),
            "no digest at one keystroke's worth: `ls` stays the documented residual"
        );

        let mut source = KeystrokeSource::new();
        type_text(&mut source, "htop");
        source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        assert!(len_utf16("htop") >= MIN_REPLAY_DIGEST_UNITS);
        assert_eq!(
            source.dropped.map(|(_, units)| units),
            Some(len_utf16("htop")),
            "`htop` is past the bound, so its digest is kept"
        );
        assert!(is_one_commit("htop"), "a positive precondition: bare word");
        let stale = source.on_snapshot(&filled(&source, "htop"));
        assert!(stale.bytes.is_empty(), "got {}", hex(&stale.bytes));
        assert_eq!(stale.class, InputClass::Desync);

        // A digest this short would make `y` at a `[y/n]` prompt untypeable: a refusal re-arms.
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "y");
        source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        assert_eq!(hex(&type_text(&mut source, "y")), "79", "`y` still types");
    }

    #[test]
    fn a_blur_arms_the_same_shot_a_return_does() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "secret");
        source.scrub();

        let stale = source.on_snapshot(&filled(&source, "secret\n"));
        assert!(stale.bytes.is_empty(), "no replay after a blur either");
        assert_eq!(stale.class, InputClass::Desync);
    }

    #[test]
    fn a_whole_buffer_replacement_emits_nothing_and_re_publishes() {
        // Dictation, a replace-span rewrite or a lagging bridge: one snapshot deleting the buffer.
        let mut source = KeystrokeSource::new();
        let typed = "rm -rf /tmp/x";
        type_text(&mut source, typed);
        let before = source.emitted();

        let emission = source.on_snapshot(&filled(&source, "something else entirely"));
        assert!(emission.bytes.is_empty(), "NOTHING is emitted");
        assert_eq!(emission.class, InputClass::Desync);
        assert!(emission.reconciled, "…and the caller re-publishes");
        assert_eq!(source.emitted(), before, "not one byte reached the session");
        assert_eq!(
            source.published().text,
            format!("{}{typed}", pad(MIRROR_TAIL)),
            "the re-published state is the mirror the source still believes in"
        );
    }

    #[test]
    fn a_delete_run_up_to_the_threshold_still_emits_and_past_it_does_not() {
        let mut source = KeystrokeSource::new();
        let typed = "a".repeat(MIRROR_CAP / 2);
        type_text(&mut source, &typed);

        let keep = typed.len() - MAX_SNAPSHOT_DELETE;
        let emission = source.on_snapshot(&filled(&source, &typed[..keep]));
        assert_eq!(emission.bytes.len(), MAX_SNAPSHOT_DELETE);
        assert_eq!(emission.class, InputClass::Backspace);

        let mirror = source.mirror().to_string();
        let shorter = &mirror[..mirror.len() - (MAX_SNAPSHOT_DELETE + 1)];
        let emission = source.on_snapshot(&snapshot(shorter));
        assert!(emission.bytes.is_empty());
        assert_eq!(emission.class, InputClass::Desync);
        assert_eq!(source.mirror(), mirror, "the baseline does not move");
    }

    #[test]
    fn scrub_empties_both_buffers_and_the_composing_echo() {
        let mut source = KeystrokeSource::new();
        // Past one trim, so history holds more than the mirror does.
        type_text(&mut source, &"abcdefghij".repeat(12));
        source.on_compose("ni");
        assert!(source.buffered_units() > 0);
        assert!(source.is_composing());

        source.scrub();

        assert_eq!(source.buffered_units(), 0, "nothing retained");
        assert!(!source.is_composing());
        assert_eq!(
            source.published().text,
            pad(MIRROR_TAIL),
            "and nothing left to publish"
        );
        assert_eq!(hex(&type_text(&mut source, "z")), "7a");
    }

    #[test]
    fn the_composing_echo_is_retained_typing_and_is_scrubbed_as_such() {
        let mut source = KeystrokeSource::new();
        source.on_compose("hunter");
        assert!(source.is_composing(), "a positive precondition: it is live");
        assert_eq!(source.published().text, "hunter", "…and echoed verbatim");
        assert_eq!(
            source.buffered_units(),
            6,
            "the echo counts as retained typing, like every other buffer"
        );

        source.scrub();

        assert!(!source.is_composing());
        assert_eq!(
            source.buffered_units(),
            0,
            "the echo goes with the buffers, and its `Zeroizing` drop scrubs it"
        );
        assert_eq!(source.published().text, pad(MIRROR_TAIL));
    }

    #[test]
    fn a_composing_snapshot_replaces_the_previous_one_leaving_no_tail() {
        let mut source = KeystrokeSource::new();
        source.on_compose("nih");
        assert_eq!(source.published().text, "nih");
        assert_eq!(source.published().composing_extent, 3);

        source.on_compose("n");
        assert_eq!(source.published().text, "n", "no stale tail survives");
        assert_eq!(source.published().composing_extent, 1);
        assert_eq!(source.buffered_units(), 1);

        source.on_composition_end();
        assert_eq!(
            hex(&source.on_snapshot(&filled(&source, "\u{4f60}")).bytes),
            "e4bda0"
        );
    }

    #[test]
    fn a_key_backspace_and_its_echoed_shortening_emit_exactly_one_byte() {
        // Android's shape: the key event and the mirror shortening.
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ab");

        let key = source.on_key(&Key::Named(NamedKey::Backspace), Modifiers::default());
        assert_eq!(hex(&key.bytes), "7f");
        let echo = source.on_snapshot(&filled(&source, "a"));
        assert!(echo.bytes.is_empty(), "the echo is swallowed, not doubled");
        assert_eq!(source.typed(), "a", "…but the mirror still follows it");
    }

    #[test]
    fn a_snapshot_only_shortening_emits_exactly_one_byte() {
        // iOS's shape: no key event at all.
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ab");
        assert_eq!(hex(&source.on_snapshot(&filled(&source, "a")).bytes), "7f");
    }

    #[test]
    fn an_unechoed_key_backspace_cannot_swallow_a_later_real_delete() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ab");
        source.on_key(&Key::Named(NamedKey::Backspace), Modifiers::default());
        assert_eq!(
            hex(&source.on_snapshot(&filled(&source, "abc")).bytes),
            "63"
        );
        assert_eq!(hex(&source.on_snapshot(&filled(&source, "ab")).bytes), "7f");
    }

    #[test]
    fn a_surrogate_pair_emits_its_utf8_and_is_never_split() {
        let mut source = KeystrokeSource::new();
        let emission = source.on_snapshot(&filled(&source, "a\u{1f600}"));
        assert_eq!(hex(&emission.bytes), "61f09f9880");
        let deleted = source.on_snapshot(&filled(&source, "a"));
        assert_eq!(
            hex(&deleted.bytes),
            "7f",
            "one character, so one delete: a shell erases the pair whole"
        );
    }

    #[test]
    fn quotes_and_dashes_are_never_transformed() {
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&source.on_snapshot(&filled(&source, "\"")).bytes), "22");
        let mut source = KeystrokeSource::new();
        assert_eq!(
            hex(&source.on_snapshot(&filled(&source, "--")).bytes),
            "2d2d"
        );
    }

    #[test]
    fn a_composing_range_is_reported_and_never_committed() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "a");
        let end = (MIRROR_TAIL + 3) as i32;
        let composing = EditingState {
            text: format!("{}ani", pad(MIRROR_TAIL)),
            selection_base: end,
            selection_extent: end,
            composing_base: end - 2,
            composing_extent: end,
        };
        let emission = source.on_snapshot(&composing);
        assert!(emission.bytes.is_empty(), "marked text is not committed");
        assert_eq!(emission.class, InputClass::Composing);
        assert!(!emission.reconciled, "and it must NEVER re-publish");
        assert_eq!(source.typed(), "a", "the baseline does not move");
        assert_eq!(
            source.published(),
            composing,
            "the published state echoes the composition verbatim, so a \
             paint-pass republish cannot destroy it"
        );

        let committed = source.on_snapshot(&filled(&source, "a\u{4f60}"));
        assert_eq!(hex(&committed.bytes), "e4bda0");
    }

    #[test]
    fn a_composing_range_is_validated_before_it_is_echoed_back() {
        let out_of_range = EditingState {
            text: "ab".to_string(),
            selection_base: 99,
            selection_extent: 99,
            composing_base: 1,
            composing_extent: 99,
        };
        let mut source = KeystrokeSource::new();
        source.on_snapshot(&out_of_range);
        let published = source.published();
        assert_eq!(published.composing_extent, 2, "clamped to the text's end");
        assert_eq!(published.composing_base, 1);
        assert_eq!(published.selection_base, 2, "…and so is the caret");
        assert_eq!(published.selection_extent, 2);

        let inverted = EditingState {
            text: format!("{}ab", pad(MIRROR_TAIL)),
            selection_base: -1,
            selection_extent: -1,
            composing_base: 2,
            composing_extent: 1,
        };
        let mut source = KeystrokeSource::new();
        let emission = source.on_snapshot(&inverted);
        assert!(!source.is_composing());
        assert_eq!(hex(&emission.bytes), "6162");
    }

    #[test]
    fn an_unchanged_snapshot_is_our_own_echo_and_emits_nothing() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ab");
        let emission = source.on_snapshot(&filled(&source, "ab"));
        assert!(emission.bytes.is_empty());
        assert_eq!(emission.class, InputClass::None);
        assert!(emission.is_empty());
    }

    #[test]
    fn the_published_state_collapses_the_caret_at_the_mirror_end() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "abc");
        let published = source.published();
        let end = (MIRROR_TAIL + 3) as i32;
        assert_eq!(published.text, format!("{}abc", pad(MIRROR_TAIL)));
        assert_eq!(published.selection_base, end);
        assert_eq!(published.selection_extent, end);
        assert_eq!(published.composing_base, -1);
        assert_eq!(published.composing_extent, -1);
    }

    #[test]
    fn typing_past_the_cap_re_anchors_the_window_once_per_trim() {
        let mut source = KeystrokeSource::new();
        let typed = 300usize;
        let bytes = type_text(&mut source, &"a".repeat(typed));
        assert_eq!(bytes.len(), typed, "every keystroke still emitted");

        assert!(
            len_utf16(source.mirror()) <= MIRROR_CAP,
            "the mirror stays bounded: {}",
            len_utf16(source.mirror())
        );
        let expected = typed / (MIRROR_CAP - MIRROR_TAIL);
        assert!(
            source.reconciles() <= expected as u64 + 1,
            "{} re-anchors for {typed} keystrokes",
            source.reconciles()
        );
        assert!(source.reconciles() >= 1, "the cap must actually have fired");
    }

    #[test]
    fn the_window_is_re_anchored_from_history_rather_than_left_empty() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, &"abcdefghij".repeat(12));
        assert!(source.reconciles() >= 1);

        let mut deletes = 0usize;
        for _ in 0..40 {
            let mirror = source.mirror().to_string();
            let Some(shorter) = mirror
                .char_indices()
                .next_back()
                .map(|(at, _)| &mirror[..at])
            else {
                break;
            };
            let emission = source.on_snapshot(&snapshot(shorter));
            deletes += emission.bytes.len();
        }
        assert_eq!(deletes, 40, "every delete emitted exactly one byte");
        assert!(
            !source.mirror().is_empty(),
            "the window is never left empty while history has more to give"
        );
    }

    #[test]
    fn an_oversized_snapshot_is_never_stored_whole() {
        // Called directly: the re-anchor after it would hide the oversized store.
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "abc");
        assert_eq!(source.typed(), "abc", "a positive precondition");
        let (mirror_capacity, history_capacity) =
            (source.mirror.capacity(), source.history.capacity());

        let pasted = "s".repeat(MIRROR_CAP * 4);
        source.set_mirror(&pasted);

        assert_eq!(
            len_utf16(source.mirror()),
            MIRROR_STORE_CAP,
            "only the clamped suffix is stored"
        );
        assert!(
            len_utf16(&source.history) <= HISTORY_CAP,
            "…and the history stays inside its own bound: {}",
            len_utf16(&source.history)
        );
        assert_eq!(
            (source.mirror.capacity(), source.history.capacity()),
            (mirror_capacity, history_capacity),
            "neither buffer reallocated, so no plaintext was freed unscrubbed"
        );
        assert!(
            source.history.ends_with(source.typed()),
            "the accounting invariant holds: the mirror is a suffix of history"
        );

        assert!(source.reanchor_if_needed(), "the window still re-anchors");
        assert_eq!(len_utf16(source.mirror()), MIRROR_TAIL);
        assert_eq!(hex(&type_text(&mut source, "x")), "78");
    }

    #[test]
    fn an_oversized_paste_emits_every_byte_before_it_is_clamped_away() {
        let mut source = KeystrokeSource::new();
        let pasted = "s".repeat(MIRROR_CAP * 4);
        let emission = source.on_snapshot(&filled(&source, &pasted));
        assert_eq!(emission.bytes.len(), pasted.len(), "every byte was sent");
        assert!(emission.reconciled, "…and the window re-anchored");
        assert_eq!(len_utf16(source.mirror()), MIRROR_TAIL);
    }

    #[test]
    fn a_re_anchor_reports_itself_so_the_caller_republishes() {
        let mut source = KeystrokeSource::new();
        let mut buffer = source.mirror().to_string();
        let mut reported = 0usize;
        for _ in 0..(MIRROR_CAP + 8) {
            buffer.push('x');
            if source.on_snapshot(&snapshot(&buffer)).reconciled {
                reported += 1;
                buffer = source.mirror().to_string();
            }
        }
        assert_eq!(reported as u64, source.reconciles());
        assert_eq!(reported, 1, "exactly one publish for one trim");
    }

    #[test]
    fn a_re_anchor_publishes_the_trimmed_tail_of_what_was_typed() {
        let mut source = KeystrokeSource::new();
        // With the fresh filler, one unit past the cap, so the trim is the last thing to fire.
        let typed: String = (0..=MIRROR_CAP - MIRROR_TAIL)
            .map(|i| char::from(b'a' + (i % 26) as u8))
            .collect();
        type_text(&mut source, &typed);
        assert_eq!(source.reconciles(), 1);

        let published = source.published();
        assert_eq!(len_utf16(&published.text), MIRROR_TAIL);
        assert_eq!(
            published.text,
            utf16_suffix(&typed, MIRROR_TAIL),
            "the republished window is the user's own text, never an invented one"
        );
        assert_eq!(
            published.selection_base, MIRROR_TAIL as i32,
            "the caret is collapsed at its end"
        );
    }

    #[test]
    fn the_only_invented_text_in_the_published_state_is_leading_filler() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ls -la");
        assert_eq!(
            source.published().text,
            format!("{}ls -la", pad(MIRROR_TAIL))
        );
        assert!(
            !source.published().text.contains('\u{200b}'),
            "no sentinel character ever enters the mirror"
        );
    }

    #[test]
    fn a_desktop_commit_emits_straight_through() {
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&source.on_commit("hi").bytes), "6869");
        assert_eq!(
            source.on_commit("\n").class,
            InputClass::Enter,
            "a lone newline commit is Return"
        );
        assert_eq!(source.typed(), "", "desktop has no mirror to move");
    }

    #[test]
    fn a_desktop_preedit_is_reported_and_cleared_by_its_bracket() {
        let mut source = KeystrokeSource::new();
        let emission = source.on_compose("ni");
        assert!(emission.bytes.is_empty());
        assert!(source.is_composing());
        assert_eq!(source.published().text, "ni", "echoed verbatim");
        source.on_composition_end();
        assert!(!source.is_composing());
        assert_eq!(source.published().text, pad(MIRROR_TAIL));
    }

    #[test]
    fn a_hardware_modifier_applies_to_its_own_event_only() {
        let mut source = KeystrokeSource::new();
        let mods = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let emission = source.on_key(&Key::Character("c".to_string()), mods);
        assert_eq!(hex(&emission.bytes), "03");
        assert!(
            !source.latch().armed(),
            "a transient modifier is never retained"
        );
        let plain = source.on_key(&Key::Character("c".to_string()), Modifiers::default());
        assert_eq!(hex(&plain.bytes), "63");
    }

    #[test]
    fn a_hardware_shift_picks_the_shifted_sequence_for_its_own_event_only() {
        let mut source = KeystrokeSource::new();
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };

        let tab = source.on_key(&Key::Named(NamedKey::Tab), shift);
        assert_eq!(hex(&tab.bytes), "1b5b5a", "Shift+Tab is back-tab");
        assert_eq!(tab.class, InputClass::Sequence);

        let up = source.on_key(&Key::Named(NamedKey::ArrowUp), shift);
        assert_eq!(hex(&up.bytes), "1b5b313b3241", "Shift+↑");

        assert!(!source.latch().armed());
        let plain = source.on_key(&Key::Named(NamedKey::ArrowUp), Modifiers::default());
        assert_eq!(hex(&plain.bytes), "1b5b41");

        let typed = source.on_key(&Key::Character("A".to_string()), shift);
        assert_eq!(hex(&typed.bytes), "41");
    }

    #[test]
    fn a_named_key_sends_its_sequence_without_touching_the_mirror() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ab");
        let emission = source.on_key(&Key::Named(NamedKey::ArrowLeft), Modifiers::default());
        assert_eq!(hex(&emission.bytes), "1b5b44");
        assert_eq!(emission.class, InputClass::Sequence);
        assert_eq!(source.typed(), "ab");
    }

    #[test]
    fn a_hardware_f_key_takes_its_modified_form_from_its_plain_bytes() {
        let mods = |shift, alt, ctrl| Modifiers {
            shift,
            alt,
            ctrl,
            ..Modifiers::default()
        };
        let mut source = KeystrokeSource::new();
        let f5 = Key::Named(NamedKey::F5);
        let cases: [(Modifiers, &[u8]); 3] = [
            (mods(true, false, false), b"\x1b[15;2~"),
            (mods(false, true, false), b"\x1b[15;3~"),
            (mods(false, false, true), b"\x1b[15;5~"),
        ];
        for (m, expected) in cases {
            assert_eq!(source.on_key(&f5, m).bytes, expected);
        }
        let f1 = Key::Named(NamedKey::F1);
        assert_eq!(
            source.on_key(&f1, Modifiers::default()).bytes,
            b"\x1bOP".to_vec()
        );
        assert_eq!(
            source.on_key(&f1, mods(false, false, true)).bytes,
            b"\x1b[1;5P".to_vec()
        );
    }

    #[test]
    fn a_held_modifier_never_reads_or_spends_the_rail_latch() {
        let mut source = KeystrokeSource::new();
        source.on_latch(Modifier::Ctrl);
        let left = press(&mut source, NamedKey::ArrowLeft, Modifiers::default());
        assert_eq!(left, "1b5b44");
        assert_eq!(
            source.latch(),
            ModifierLatch::CTRL,
            "as before: still armed"
        );

        let mut source = locked(Modifier::Ctrl);
        let up = press(&mut source, NamedKey::ArrowUp, held(true, false, false));
        assert_eq!(up, "1b5b313b3241", "the held Shift alone");
        assert_eq!(source.latch().ctrl, LatchState::Locked);

        let mut source = KeystrokeSource::new();
        source.on_latch(Modifier::Shift);
        source.on_latch(Modifier::Alt);
        let home = press(&mut source, NamedKey::Home, held(false, false, true));
        assert_eq!(home, "1b5b313b3548");
        assert_eq!(
            source.latch(),
            ModifierLatch::ALT.union(ModifierLatch::SHIFT)
        );

        let mut source = KeystrokeSource::new();
        press(&mut source, NamedKey::ArrowDown, held(false, true, true));
        assert_eq!(source.latch(), ModifierLatch::NONE);
    }

    #[test]
    fn a_hardware_ctrl_space_sends_nul_and_ctrl_letters_keep_their_bytes() {
        let mut source = KeystrokeSource::new();
        let typed = |source: &mut KeystrokeSource, text: &str, mods| {
            hex(&source.on_key(&Key::Character(text.to_string()), mods).bytes)
        };
        assert_eq!(typed(&mut source, " ", held(false, false, true)), "00");
        assert_eq!(typed(&mut source, " ", held(false, true, true)), "1b00");
        assert_eq!(typed(&mut source, "c", held(false, false, true)), "03");
        assert_eq!(typed(&mut source, "b", held(false, true, false)), "1b62");
        assert_eq!(source.latch(), ModifierLatch::NONE);
    }

    #[test]
    fn a_meta_character_is_inert_and_a_meta_named_key_ignores_meta() {
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let mut source = KeystrokeSource::new();
        source.on_latch(Modifier::Ctrl);
        let revision = source.revision();
        let emission = source.on_key(&Key::Character("k".to_string()), meta);
        assert!(emission.is_empty() && emission.echo.is_none());
        assert_eq!(emission, Emission::inert(InputClass::None));
        assert_eq!(source.latch(), ModifierLatch::CTRL, "still armed");
        assert_eq!(source.revision(), revision);
        assert_eq!(source.typed(), "");

        assert_eq!(press(&mut source, NamedKey::ArrowLeft, meta), "1b5b44");
        let shifted = Modifiers {
            shift: true,
            ..meta
        };
        assert_eq!(
            press(&mut source, NamedKey::ArrowUp, shifted),
            "1b5b313b3241"
        );
    }

    #[test]
    fn a_chord_sends_its_control_byte_from_every_ctrl_state() {
        let chord = RailKey::Chord('c');
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&source.on_rail_key(chord).bytes), "03");
        assert_eq!(source.latch(), ModifierLatch::NONE);

        source.on_latch(Modifier::Ctrl);
        assert_eq!(hex(&source.on_rail_key(chord).bytes), "03");
        assert_eq!(source.latch().ctrl, LatchState::Off, "Once is spent");

        let mut source = locked(Modifier::Ctrl);
        assert_eq!(hex(&source.on_rail_key(chord).bytes), "03");
        assert_eq!(source.latch().ctrl, LatchState::Locked, "a lock stays");
    }

    #[test]
    fn a_chord_on_a_character_ctrl_cannot_mask_sends_nothing() {
        let mut source = KeystrokeSource::new();
        source.on_latch(Modifier::Alt);
        let emission = source.on_rail_key(RailKey::Chord('2'));
        assert!(emission.bytes.is_empty() && emission.echo.is_none());
        assert_eq!(source.latch().alt, LatchState::Once, "nothing spent");
    }

    #[test]
    fn the_rail_literals_type_through_the_latch_and_back_tab_ignores_it() {
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&source.on_rail_key(RailKey::Tilde).bytes), "7e");
        assert_eq!(hex(&source.on_rail_key(RailKey::Pipe).bytes), "7c");

        source.on_latch(Modifier::Alt);
        assert_eq!(hex(&source.on_rail_key(RailKey::Pipe).bytes), "1b7c");
        assert_eq!(source.latch(), ModifierLatch::NONE, "Once is spent");

        source.on_latch(Modifier::Ctrl);
        source.on_latch(Modifier::Shift);
        let back = source.on_rail_key(RailKey::BackTab);
        assert_eq!(hex(&back.bytes), "1b5b5a");
        assert_eq!(
            source.latch(),
            ModifierLatch::CTRL.union(ModifierLatch::SHIFT),
            "consumes nothing"
        );
    }

    #[test]
    fn every_press_carries_an_echo_and_typing_carries_none() {
        let mut source = KeystrokeSource::new();
        let cases = [
            (
                source.on_latch(Modifier::Ctrl),
                Echo::Latch(Modifier::Ctrl, LatchState::Once),
            ),
            (
                source.on_latch(Modifier::Ctrl),
                Echo::Latch(Modifier::Ctrl, LatchState::Locked),
            ),
            (
                source.on_bar_key(BarKey::Ctrl),
                Echo::Latch(Modifier::Ctrl, LatchState::Off),
            ),
            (
                source.on_bar_key(BarKey::Shift),
                Echo::Latch(Modifier::Shift, LatchState::Once),
            ),
            (source.on_bar_key(BarKey::Up), Echo::Bar(BarKey::Up)),
            (
                source.on_rail_key(RailKey::Tilde),
                Echo::Rail(RailKey::Tilde),
            ),
        ];
        for (emission, echo) in cases {
            assert_eq!(emission.echo, Some(echo));
        }
        assert_eq!(source.on_bar_key(BarKey::Fn).echo, None);
        assert_eq!(source.on_snapshot(&filled(&source, "a")).echo, None);
        let key = source.on_key(&Key::Named(NamedKey::Tab), Modifiers::default());
        assert_eq!(key.echo, None);
    }

    fn assert_floor(source: &KeystrokeSource) {
        let units = len_utf16(&source.published().text);
        assert!(units >= MIRROR_FLOOR, "the window fell to {units} units");
    }

    #[test]
    fn a_fresh_source_publishes_a_filler_window_that_one_backspace_shortens() {
        let mut source = KeystrokeSource::new();
        let published = source.published();
        assert_eq!(published.text, pad(MIRROR_TAIL));
        assert_eq!(
            published.selection_base, MIRROR_TAIL as i32,
            "caret at the end"
        );
        assert_eq!(source.filler_units(), MIRROR_TAIL);

        let emission = backspace(&mut source);
        assert_eq!(hex(&emission.bytes), "7f");
        assert_eq!(emission.class, InputClass::Backspace);
        assert!(!emission.reconciled, "no re-pad above the floor");
        assert_eq!(source.filler_units(), MIRROR_TAIL - 1);
    }

    #[test]
    fn a_backspace_right_after_a_return_still_emits_on_either_platform() {
        for android in [false, true] {
            let mut source = KeystrokeSource::new();
            type_text(&mut source, "ls -la");
            let enter = if android {
                source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default())
            } else {
                source.on_snapshot(&filled(&source, "ls -la\n"))
            };
            assert_eq!(hex(&enter.bytes), "0d");
            assert_eq!(source.published().text, pad(MIRROR_TAIL));
            assert_eq!(
                hex(&backspace(&mut source).bytes),
                "7f",
                "android {android}"
            );

            let mut source = KeystrokeSource::new();
            type_text(&mut source, "ls");
            source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
            let run: Vec<u8> = (0..10).flat_map(|_| backspace(&mut source).bytes).collect();
            assert_eq!(
                hex(&run),
                "7f".repeat(10),
                "ten in a row, android {android}"
            );
        }
    }

    #[test]
    fn backspaces_over_a_recalled_history_line_each_emit() {
        let mut source = KeystrokeSource::new();
        assert_eq!(hex(&type_text(&mut source, "gi")), "6769");
        assert_eq!(
            press(&mut source, NamedKey::ArrowUp, Modifiers::default()),
            "1b5b41"
        );
        let run: Vec<u8> = (0..5).flat_map(|_| backspace(&mut source).bytes).collect();
        assert_eq!(hex(&run), "7f".repeat(5));
    }

    #[test]
    fn deleting_past_the_typed_text_runs_on_into_filler() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "abc");
        for round in 1..=5 {
            assert_eq!(hex(&backspace(&mut source).bytes), "7f", "delete {round}");
            assert_floor(&source);
        }
        assert_eq!(source.typed(), "");
        assert_eq!(source.buffered_units(), 0);
    }

    #[test]
    fn thirty_backspaces_in_a_row_re_pad_at_most_twice() {
        let mut source = KeystrokeSource::new();
        let mut sent = Vec::new();
        for _ in 0..30 {
            let emission = backspace(&mut source);
            assert_eq!(emission.class, InputClass::Backspace);
            sent.extend(emission.bytes);
            assert_floor(&source);
        }
        assert_eq!(hex(&sent), "7f".repeat(30));
        assert!(
            (1..=2).contains(&source.reconciles()),
            "{} re-pads for thirty backspaces",
            source.reconciles()
        );
        assert!(
            source.reconciles() as usize <= 30 / (MIRROR_TAIL - MIRROR_FLOOR),
            "no more than one re-pad per {} deletes",
            MIRROR_TAIL - MIRROR_FLOOR
        );
    }

    #[test]
    fn a_word_delete_of_the_whole_filler_run_is_one_backspace_not_a_desync() {
        let mut source = KeystrokeSource::new();
        let emission = source.on_snapshot(&snapshot(""));
        assert_eq!(hex(&emission.bytes), "7f");
        assert_eq!(emission.class, InputClass::Backspace);
        assert!(
            emission.reconciled,
            "the window is re-padded and re-published"
        );
        assert_eq!(source.published().text, pad(MIRROR_TAIL));

        let partial = source.on_snapshot(&snapshot(&pad(MIRROR_TAIL - MAX_SNAPSHOT_DELETE - 1)));
        assert_eq!(
            hex(&partial.bytes),
            "7f",
            "a run past the cap is one delete"
        );
        assert!(partial.reconciled, "…and a re-pad");
        assert_eq!(source.published().text, pad(MIRROR_TAIL));

        // Android: the key event arms the echo the shortening then spends.
        let key = source.on_key(&Key::Named(NamedKey::Backspace), Modifiers::default());
        assert_eq!(hex(&key.bytes), "7f");
        assert!(
            source.on_snapshot(&snapshot("")).bytes.is_empty(),
            "not doubled"
        );
    }

    #[test]
    fn collapsed_backspaces_over_filler_are_one_delete_each_up_to_the_cap() {
        for removed in [2, 3, MAX_SNAPSHOT_DELETE] {
            let mut source = KeystrokeSource::new();
            let emission = source.on_snapshot(&snapshot(&pad(MIRROR_TAIL - removed)));
            assert_eq!(
                hex(&emission.bytes),
                "7f".repeat(removed),
                "{removed} taps collapsed into one snapshot are {removed} deletes"
            );
            assert_eq!(emission.class, InputClass::Backspace);
            assert!(
                source.filler_units() >= MIRROR_FLOOR,
                "the window keeps its floor ({removed})"
            );
            assert_eq!(hex(&backspace(&mut source).bytes), "7f");
        }
    }

    #[test]
    fn a_wide_character_is_one_delete_from_the_keyboard_and_from_a_key() {
        let mut source = KeystrokeSource::new();
        let mut line = String::new();
        shell_line(&mut line, &type_text(&mut source, "a\u{1f600}"));
        let soft = source.on_snapshot(&filled(&source, "a"));
        shell_line(&mut line, &soft.bytes);
        assert_eq!(
            hex(&soft.bytes),
            "7f",
            "two units, one character, one delete"
        );
        assert_eq!(line, "a");

        // Android: the key goes out first, and the shortening that echoes it adds nothing.
        shell_line(&mut line, &type_text(&mut source, "\u{1f600}"));
        let key = source.on_key(&Key::Named(NamedKey::Backspace), Modifiers::default());
        shell_line(&mut line, &key.bytes);
        let echo = source.on_snapshot(&filled(&source, "a"));
        assert!(
            echo.bytes.is_empty(),
            "the echo of the key is not a second delete"
        );
        assert_eq!(line, "a");
    }

    #[test]
    fn two_collapsed_key_backspaces_over_filler_are_not_doubled() {
        let mut source = KeystrokeSource::new();
        let keys: Vec<u8> = (0..2)
            .flat_map(|_| {
                source
                    .on_key(&Key::Named(NamedKey::Backspace), Modifiers::default())
                    .bytes
            })
            .collect();
        assert_eq!(hex(&keys), "7f7f");
        let echo = source.on_snapshot(&snapshot(&pad(MIRROR_TAIL - 2)));
        assert!(echo.bytes.is_empty(), "both deletes already went out");
        assert_eq!(
            hex(&backspace(&mut source).bytes),
            "7f",
            "and none is left armed"
        );
    }

    #[test]
    fn a_word_delete_that_reaches_typed_text_keeps_the_desync_rule() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "abc");
        let emission = source.on_snapshot(&snapshot(""));
        assert!(emission.bytes.is_empty());
        assert_eq!(emission.class, InputClass::Desync);
        assert_eq!(source.typed(), "abc", "the baseline does not move");
    }

    #[test]
    fn a_typed_space_after_filler_is_typed_text() {
        let mut source = KeystrokeSource::new();
        let space = source.on_snapshot(&filled(&source, " "));
        assert_eq!(hex(&space.bytes), "20");
        assert_eq!(space.class, InputClass::Text);
        assert!(
            source.buffered_units() > 0,
            "a typed space is retained typing"
        );
        assert_eq!(source.filler_units(), MIRROR_TAIL, "…and not filler");
        assert_eq!(source.typed(), " ");

        assert_eq!(hex(&backspace(&mut source).bytes), "7f");
        assert_eq!(source.buffered_units(), 0);
        assert_eq!(source.filler_units(), MIRROR_TAIL);
    }

    #[test]
    fn typed_history_refills_the_window_before_any_filler_does() {
        let mut source = KeystrokeSource::new();
        let typed = "abcdefghij".repeat(12);
        type_text(&mut source, &typed);
        assert_eq!(
            source.filler_units(),
            0,
            "the over-cap re-anchor drops filler first"
        );

        for round in 1..=typed.len() + 10 {
            assert_eq!(hex(&backspace(&mut source).bytes), "7f", "delete {round}");
            assert_floor(&source);
            if source.filler_units() > 0 {
                assert_eq!(
                    source.history.as_str(),
                    source.typed(),
                    "filler only once the window shows all of history (delete {round})"
                );
            }
        }
        assert_eq!(source.buffered_units(), 0);
    }

    #[test]
    fn a_stale_line_is_refused_whatever_filler_stands_in_front_of_it() {
        let line = "sudo -i";
        let shapes = [
            line.to_string(),
            format!("{}{line}", pad(MIRROR_TAIL)),
            format!("{}{line}", pad(MIRROR_TAIL - 4)),
            format!("{}{line}x", pad(MIRROR_TAIL)),
            format!("{}{line}\n", pad(MIRROR_TAIL)),
            format!("{}{}{line}", pad(MIRROR_TAIL), pad(MIRROR_TAIL)),
        ];
        for stale in &shapes {
            for android in [false, true] {
                let mut source = KeystrokeSource::new();
                type_text(&mut source, line);
                if android {
                    source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
                } else {
                    source.on_snapshot(&filled(&source, &format!("{line}\n")));
                }
                let sent = source.emitted();

                for round in 1..=2 {
                    let replay = source.on_snapshot(&snapshot(stale));
                    assert!(
                        replay.bytes.is_empty(),
                        "{stale:?} round {round} replayed {}",
                        hex(&replay.bytes)
                    );
                    assert_eq!(replay.class, InputClass::Desync, "{stale:?}");
                    assert!(replay.reconciled, "{stale:?} must re-publish");
                    assert_eq!(source.published().text, pad(MIRROR_TAIL));
                }
                assert_eq!(
                    source.emitted(),
                    sent,
                    "{stale:?}: bytes reached the session"
                );
                assert_eq!(hex(&type_text(&mut source, "x")), "78", "{stale:?}");
            }
        }
    }

    /// A source whose window held `filler` units when `line` was typed, then submitted.
    fn submitted_with_filler(line: &str, filler: usize, android: bool) -> KeystrokeSource {
        let mut source = KeystrokeSource::new();
        while source.filler_units() > filler {
            backspace(&mut source);
        }
        assert_eq!(source.filler_units(), filler, "a positive precondition");
        type_text(&mut source, line);
        assert_eq!(source.typed(), line, "the line's own spaces are typed text");
        let enter = if android {
            source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default())
        } else {
            source.on_snapshot(&filled(&source, &format!("{line}\n")))
        };
        assert_eq!(hex(&enter.bytes), "0d");
        source
    }

    #[test]
    fn a_stale_line_that_starts_with_spaces_is_refused_at_any_split_of_its_spaces() {
        for line in [" hunter2", "   hunter2", " htop", "  sudo -i"] {
            for filler in [MIRROR_TAIL, MIRROR_TAIL - 1, MIRROR_FLOOR] {
                for android in [false, true] {
                    let tails: &[&str] = if android { &["", "x"] } else { &["\n", "x\n"] };
                    for tail in tails {
                        for front in 0..=MIRROR_TAIL + filler {
                            let mut source = submitted_with_filler(line, filler, android);
                            let sent = source.emitted();
                            let stale = format!("{}{line}{tail}", pad(front));
                            for round in 1..=2 {
                                let replay = source.on_snapshot(&snapshot(&stale));
                                assert!(
                                    replay.bytes.is_empty(),
                                    "{stale:?} after filler {filler}, round {round}, replayed {}",
                                    hex(&replay.bytes)
                                );
                                assert_eq!(replay.class, InputClass::Desync, "{stale:?}");
                                assert!(replay.reconciled, "{stale:?} must re-publish");
                                assert_eq!(source.published().text, pad(MIRROR_TAIL));
                            }
                            assert_eq!(source.emitted(), sent, "{stale:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_android_trace_one_backspace_then_a_spaced_line_does_not_retype_it() {
        let mut source = KeystrokeSource::new();
        type_text(&mut source, "ls");
        source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        assert_eq!(hex(&backspace(&mut source).bytes), "7f");
        assert_eq!(source.filler_units(), MIRROR_TAIL - 1);
        assert_eq!(hex(&type_text(&mut source, " hunter2")), "2068756e74657232");
        let stale = source.published().text;
        source.on_key(&Key::Named(NamedKey::Enter), Modifiers::default());
        let sent = source.emitted();

        assert!(
            is_one_commit("hunter2"),
            "a positive precondition: by shape the filler-matched remainder is one commit"
        );
        let replay = source.on_snapshot(&snapshot(&stale));
        assert!(replay.bytes.is_empty(), "retyped {}", hex(&replay.bytes));
        assert_eq!(replay.class, InputClass::Desync);
        assert_eq!(source.emitted(), sent);
        assert_eq!(
            source.dropped.map(|(_, units)| units),
            Some(len_utf16("hunter2")),
            "only a digest and a length are kept, past the leading space"
        );
    }

    #[test]
    fn a_genuine_first_keystroke_after_a_spaced_line_still_lands() {
        for filler in [MIRROR_TAIL, MIRROR_TAIL - 1, MIRROR_FLOOR] {
            for android in [false, true] {
                for first in ["x", " ", "status", "htop", "hunter"] {
                    let mut source = submitted_with_filler(" hunter2", filler, android);
                    let emission = source.on_snapshot(&filled(&source, first));
                    assert_eq!(
                        emission.bytes,
                        first.as_bytes(),
                        "{first:?} after filler {filler}, android {android}"
                    );
                    assert_eq!(emission.class, InputClass::Text);
                    assert_eq!(source.typed(), first);
                }
            }
        }
    }

    #[test]
    fn nothing_is_buffered_on_a_fresh_source_or_after_a_scrub() {
        let mut source = KeystrokeSource::new();
        assert_eq!(source.buffered_units(), 0);
        type_text(&mut source, "hunter2");
        source.scrub();
        assert_eq!(source.buffered_units(), 0);
        assert_eq!(source.published().text, pad(MIRROR_TAIL));
    }
}
