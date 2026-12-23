//! Read-only mirrors of the panes beside the attach: one emulator per pane id, fed by the pane
//! stream. No input seam and no selection; all input stays on the one attach.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::features::terminal::domain::feed::LinkStatus;
use crate::features::terminal::domain::pane_feed::{
    CellRect, CellSize, PaneLayout, PaneStream, PaneStreamEnd, PaneStreamEvent, PaneStreamFeed,
    PaneWatch,
};

use super::term::{SharedEmulator, TerminalEmulator};

/// The waits before the retries one attach gets for a failed stream.
pub const MIRROR_BACKOFF: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// How long the last arrangement stands while the layout lacks the attach's pane.
pub const ATTACH_SETTLE: Duration = Duration::from_secs(3);

const INSTANCE_SUFFIX: &str = "-panes";

/// Far above any real pane: a corrupt seed size must not size the allocation.
const MAX_SEED_CELLS: u32 = 1000;

/// What a tick decides from.
#[derive(Clone, Copy, Debug)]
pub struct MirrorInputs<'a> {
    /// The workbench stage is up, the preference is on and the server advertises pane streams.
    pub enabled: bool,
    /// The attached session, when its backend serves pane streams.
    pub session: Option<&'a str>,
    pub link: LinkStatus,
    /// The live attach's id; empty while none is minted.
    pub connection_id: &'a str,
    /// The pane the attach was last pointed at; `None` leaves it where the server put it.
    pub attach_pane: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorPane {
    pub pane_id: u32,
    pub rect: CellRect,
    pub title: String,
    /// The multiplexer's focus, which re-pointing the attach does not move on herdr and rex.
    pub focused: bool,
    /// The live attach shows this pane; at most one does.
    pub attached: bool,
    /// An emulator exists for it.
    pub mirrored: bool,
    /// Over the server's cap: it gets no content.
    pub unmirrored: bool,
    /// (cols, rows) of the emulator's content; `None` until its first reset.
    pub seed: Option<(u16, u16)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneMirrorSnapshot {
    pub area: CellSize,
    pub revision: u64,
    pub panes: Vec<MirrorPane>,
}

/// What [`PaneMirrors::hand_over`] exchanged, for [`PaneMirrors::give_back`] to undo.
#[derive(Debug)]
pub struct HandOver {
    from: u32,
    to: u32,
    seed: Option<(u16, u16)>,
}

struct Slot {
    pane: MirrorPane,
    emulator: Option<SharedEmulator>,
    unmirrored: bool,
    /// The current stream has sent this pane a reset, so increments apply.
    seeded: bool,
    /// Moves whenever this pane's emulator takes bytes or is replaced.
    generation: u64,
}

/// Dropping it drops the stream, which cancels it.
#[derive(Default)]
pub struct PaneMirrors {
    stream: Option<Box<dyn PaneStream>>,
    /// The attach the rules below are counted against.
    attach: String,
    /// No further stream until a new attach.
    halted: bool,
    retries: usize,
    retry_at: Option<Instant>,
    read_only_retried: bool,
    /// Minted from the view's first attach and kept, so a reopen replaces the earlier stream.
    instance_id: Option<String>,
    area: CellSize,
    revision: u64,
    slots: Vec<Slot>,
    tab_id: u64,
    /// The `(tab, pane)` the attach was last known on.
    latched: Option<(u64, u32)>,
    attached: Option<u32>,
    /// Since when the layout has lacked the attach's pane.
    absent_since: Option<Instant>,
    /// The arrangement last published.
    shown: PaneMirrorSnapshot,
    changed: bool,
    rendered: bool,
    closed: bool,
}

impl PaneMirrors {
    /// One wake: opens, replaces or stops the stream as `inputs` ask, then applies what arrived.
    pub fn tick(&mut self, feed: &dyn PaneStreamFeed, inputs: MirrorInputs<'_>, now: Instant) {
        if self.closed {
            return;
        }
        let Some(session) = inputs.session.filter(|_| inputs.enabled) else {
            self.reset();
            return;
        };
        match inputs.link {
            LinkStatus::Closed | LinkStatus::PaneGone | LinkStatus::Disconnected => {
                self.halt();
                return;
            }
            LinkStatus::Connected if !inputs.connection_id.is_empty() => {
                self.follow(inputs.connection_id);
                self.open_when_due(feed, session, now);
            }
            LinkStatus::Connected | LinkStatus::Idle | LinkStatus::Reconnecting => {}
        }
        self.drain(now);
        self.settle(inputs.attach_pane, now);
    }

    /// The view is gone: frees everything and never opens again.
    pub fn close(&mut self) {
        self.reset();
        self.closed = true;
    }

    pub fn emulator(&self, pane_id: u32) -> Option<SharedEmulator> {
        self.slots
            .iter()
            .find(|slot| slot.pane.pane_id == pane_id)
            .and_then(|slot| slot.emulator.clone())
    }

    /// The repaint generation of `pane_id`'s mirror; other panes' output leaves it still.
    pub fn generation(&self, pane_id: u32) -> u64 {
        self.slots
            .iter()
            .find(|slot| slot.pane.pane_id == pane_id)
            .map_or(0, |slot| slot.generation)
    }

    /// Moves the attach's arrangement to `to` before the server answers: the attach's tile keeps
    /// a copy of `attach`'s screen, and `attach` takes over `to`'s mirror. `None`, with nothing
    /// moved, unless both panes have a mirror to exchange.
    pub fn hand_over(&mut self, to: u32, attach: &SharedEmulator) -> Option<HandOver> {
        let from = self.attached.filter(|from| *from != to)?;
        let source = self.slot_mut(to).filter(|slot| !slot.unmirrored)?;
        let seed = Some(source.pane.seed?);
        let shown = source.emulator.clone()?;
        let vacated = self.slot_mut(from).filter(|slot| !slot.unmirrored)?;

        let picture = attach.borrow().pictured();
        vacated.pane.seed = Some(picture.size());
        vacated.pane.mirrored = true;
        // Increments wait for the reset the stream sends once the attach has left this pane.
        vacated.seeded = false;
        vacated.generation = vacated.generation.wrapping_add(1);
        let tile = vacated.emulator.get_or_insert_with(blank_emulator);
        *tile.borrow_mut() = picture;
        attach.borrow_mut().adopt(&shown.borrow());

        // Still `seeded`: its output keeps landing until the server moves, in case of an undo.
        if let Some(slot) = self.slot_mut(to) {
            slot.pane.seed = None;
        }
        self.rendered = true;
        self.point(to);
        self.publish();
        Some(HandOver { from, to, seed })
    }

    /// Undoes a [`hand_over`](Self::hand_over) the server refused; `false`, with `attach`
    /// untouched, when the arrangement has moved on since.
    pub fn give_back(&mut self, handed: HandOver, attach: &SharedEmulator) -> bool {
        let HandOver { from, to, seed } = handed;
        if let Some(slot) = self.slot_mut(to).filter(|slot| slot.emulator.is_some()) {
            slot.pane.seed = slot.pane.seed.or(seed);
        }
        if self.attached != Some(to) {
            return false;
        }
        let Some(slot) = self.slot_mut(from) else {
            return false;
        };
        slot.seeded = false;
        slot.pane.seed = None;
        if let Some(picture) = &slot.emulator {
            attach.borrow_mut().adopt(&picture.borrow());
        }
        self.point(from);
        self.publish();
        true
    }

    fn slot_mut(&mut self, pane_id: u32) -> Option<&mut Slot> {
        self.slots
            .iter_mut()
            .find(|slot| slot.pane.pane_id == pane_id)
    }

    fn point(&mut self, pane_id: u32) {
        self.latched = Some((self.tab_id, pane_id));
        self.absent_since = None;
        self.attached = Some(pane_id);
    }

    pub fn snapshot(&self) -> PaneMirrorSnapshot {
        self.shown.clone()
    }

    /// Whether the snapshot may differ from the last time this was asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Whether any emulator took bytes since the last time this was asked.
    pub fn take_rendered(&mut self) -> bool {
        std::mem::take(&mut self.rendered)
    }

    /// A new attach id drops the old stream and starts the per-attach rules over.
    fn follow(&mut self, connection_id: &str) {
        if self.attach == connection_id {
            return;
        }
        self.stream = None;
        connection_id.clone_into(&mut self.attach);
        self.halted = false;
        self.retries = 0;
        self.retry_at = None;
        self.read_only_retried = false;
        // A new attach sits wherever the server puts it until it is pointed again.
        self.latched = None;
    }

    /// Marks the attach's pane and publishes, holding the last arrangement while a re-point and
    /// the layout disagree.
    fn settle(&mut self, hint: Option<u32>, now: Instant) {
        let tab_id = self.tab_id;
        let known = self.latched.filter(|(tab, _)| *tab == tab_id);
        let wanted = hint.or(known.map(|(_, pane_id)| pane_id)).or_else(|| {
            let own = self.slots.iter().find(|slot| slot.pane.focused);
            own.or(self.slots.first()).map(|slot| slot.pane.pane_id)
        });
        let found = wanted.filter(|id| self.slots.iter().any(|slot| slot.pane.pane_id == *id));
        if let Some(pane_id) = found {
            if self.attached != found
                && let Some(slot) = self.slot_mut(pane_id)
            {
                // The server stops rendering it, so what it holds goes stale until a new reset.
                slot.seeded = false;
                slot.pane.seed = None;
            }
            self.point(pane_id);
        } else if !self.slots.is_empty() {
            let since = *self.absent_since.get_or_insert(now);
            let held = self.shown.panes.iter().any(|pane| pane.attached);
            if held && now.saturating_duration_since(since) < ATTACH_SETTLE {
                return;
            }
            self.attached = None;
        }
        self.publish();
    }

    fn publish(&mut self) {
        let next = PaneMirrorSnapshot {
            area: self.area,
            revision: self.revision,
            panes: self
                .slots
                .iter()
                .map(|slot| MirrorPane {
                    attached: Some(slot.pane.pane_id) == self.attached,
                    ..slot.pane.clone()
                })
                .collect(),
        };
        if self.shown != next {
            self.shown = next;
            self.changed = true;
        }
    }

    fn open_when_due(&mut self, feed: &dyn PaneStreamFeed, session: &str, now: Instant) {
        if self.stream.is_some() || self.halted || self.retry_at.is_some_and(|at| now < at) {
            return;
        }
        self.retry_at = None;
        // Kept content stays on screen, but takes no increment before the new stream's reset.
        for slot in &mut self.slots {
            slot.seeded = false;
        }
        let attach = &self.attach;
        let instance_id = self
            .instance_id
            .get_or_insert_with(|| format!("{attach}{INSTANCE_SUFFIX}"));
        self.stream = Some(feed.watch(PaneWatch {
            session: session.to_string(),
            tab_id: 0,
            exclude_connection_id: self.attach.clone(),
            max_panes: 0,
            client_instance_id: instance_id.clone(),
        }));
    }

    fn drain(&mut self, now: Instant) {
        let Some(stream) = self.stream.as_mut() else {
            return;
        };
        let mut events = Vec::new();
        stream.drain(&mut |event| events.push(event));
        for event in events {
            match event {
                PaneStreamEvent::Layout(layout) => self.apply_layout(layout),
                PaneStreamEvent::Render {
                    pane_id,
                    bytes,
                    reset,
                    seed,
                    ..
                } => self.apply_render(pane_id, &bytes, reset, seed),
                PaneStreamEvent::Gone { pane_id } => self.apply_gone(pane_id),
                PaneStreamEvent::Ended(end) => {
                    self.end(end, now);
                    return;
                }
            }
        }
    }

    fn apply_layout(&mut self, layout: PaneLayout) {
        let mut old = std::mem::take(&mut self.slots);
        self.tab_id = layout.tab_id;
        self.area = layout.area;
        self.revision = layout.revision;
        for entry in layout.panes {
            let unmirrored = layout.unmirrored.contains(&entry.pane_id);
            let kept = old
                .iter()
                .position(|slot| slot.pane.pane_id == entry.pane_id)
                .map(|at| old.swap_remove(at))
                .filter(|slot| slot.unmirrored == unmirrored);
            let mut slot = kept.unwrap_or_else(|| Slot {
                pane: MirrorPane::default(),
                emulator: (!unmirrored).then(blank_emulator),
                unmirrored,
                seeded: false,
                generation: 0,
            });
            slot.pane = MirrorPane {
                pane_id: entry.pane_id,
                rect: entry.rect,
                title: entry.title,
                focused: layout
                    .focused
                    .map_or(entry.focused, |id| id == entry.pane_id),
                attached: false,
                unmirrored,
                mirrored: slot.emulator.is_some(),
                seed: slot.pane.seed,
            };
            self.slots.push(slot);
        }
    }

    fn apply_render(&mut self, pane_id: u32, bytes: &[u8], reset: bool, seed: Option<CellSize>) {
        let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| slot.pane.pane_id == pane_id && !slot.unmirrored)
        else {
            return;
        };
        if reset {
            let emulator = slot.emulator.get_or_insert_with(blank_emulator);
            let (cols, rows) = seed.map_or_else(
                || emulator.borrow().size(),
                |size| (seed_cells(size.cols), seed_cells(size.rows)),
            );
            // In place, so whoever holds the handle sees the new state.
            *emulator.borrow_mut() = TerminalEmulator::new(cols, rows, 0);
            slot.seeded = true;
            slot.pane.mirrored = true;
            slot.pane.seed = Some((cols, rows));
        }
        if let Some(emulator) = slot.emulator.as_ref().filter(|_| slot.seeded) {
            emulator.borrow_mut().feed(bytes);
            slot.generation = slot.generation.wrapping_add(1);
            self.rendered = true;
        }
    }

    fn apply_gone(&mut self, pane_id: u32) {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| slot.pane.pane_id == pane_id)
        {
            slot.emulator = None;
            slot.seeded = false;
            slot.pane.mirrored = false;
            slot.pane.seed = None;
        }
    }

    fn end(&mut self, end: PaneStreamEnd, now: Instant) {
        self.stream = None;
        match end {
            // Content is kept for the stream the next attach opens.
            PaneStreamEnd::ReattachRequired | PaneStreamEnd::ClosedOk => self.halted = true,
            PaneStreamEnd::NotAvailable
            | PaneStreamEnd::Busy { .. }
            | PaneStreamEnd::Unauthenticated => self.halt(),
            PaneStreamEnd::ReadOnlyTab if !self.read_only_retried => {
                self.read_only_retried = true;
            }
            PaneStreamEnd::ReadOnlyTab => self.halt(),
            PaneStreamEnd::TabGone | PaneStreamEnd::Failed => {
                let Some(wait) = MIRROR_BACKOFF.get(self.retries) else {
                    self.halt();
                    return;
                };
                let at_once = end == PaneStreamEnd::TabGone && self.retries == 0;
                self.retry_at = Some(if at_once { now } else { now + *wait });
                self.retries += 1;
            }
        }
    }

    /// Stops for this attach and frees the panes.
    fn halt(&mut self) {
        self.stream = None;
        self.halted = true;
        self.free();
    }

    /// Forgets the attach too, so turning back on reopens on the same one.
    fn reset(&mut self) {
        self.follow("");
        self.free();
    }

    fn free(&mut self) {
        if self.slots.is_empty() && self.revision == 0 {
            return;
        }
        self.slots.clear();
        self.area = CellSize::default();
        self.revision = 0;
        self.attached = None;
        self.absent_since = None;
        self.shown = PaneMirrorSnapshot::default();
        self.changed = true;
    }
}

fn blank_emulator() -> SharedEmulator {
    Rc::new(RefCell::new(TerminalEmulator::new(1, 1, 0)))
}

fn seed_cells(cells: u32) -> u16 {
    cells.clamp(1, MAX_SEED_CELLS) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::terminal::data::feeds::mock_pane_feed::MockPaneStreamFeed;
    use crate::features::terminal::domain::pane_feed::PaneEntry;

    const A: u32 = 1;
    const B: u32 = 2;
    const UNSEEDED: u32 = 3;
    const CAPPED: u32 = 4;
    const ATTACH_SIZE: (u16, u16) = (40, 12);
    const MIRROR_SIZE: (u16, u16) = (30, 6);

    struct Rig {
        feed: MockPaneStreamFeed,
        mirrors: PaneMirrors,
        attach: SharedEmulator,
        attach_pane: Option<u32>,
    }

    impl Rig {
        /// The attach on A with A's text; B seeded, the third pane not yet, the fourth capped.
        fn new() -> Self {
            let (cols, rows) = ATTACH_SIZE;
            let mut attach = TerminalEmulator::new(cols, rows, 100);
            attach.feed(b"text of a");
            let mut rig = Rig {
                feed: MockPaneStreamFeed::default(),
                mirrors: PaneMirrors::default(),
                attach: Rc::new(RefCell::new(attach)),
                attach_pane: Some(A),
            };
            rig.tick();
            let panes = [A, B, UNSEEDED, CAPPED].map(|pane_id| PaneEntry {
                pane_id,
                rect: CellRect::default(),
                title: String::new(),
                focused: pane_id == A,
            });
            rig.feed.push(PaneStreamEvent::Layout(PaneLayout {
                tab_id: 7,
                area: CellSize { cols: 80, rows: 24 },
                panes: panes.to_vec(),
                focused: Some(A),
                revision: 1,
                unmirrored: vec![CAPPED],
            }));
            rig.render(B, "text of b", Some(MIRROR_SIZE));
            rig.mirrors.take_changed();
            rig.mirrors.take_rendered();
            rig
        }

        fn tick(&mut self) {
            let inputs = MirrorInputs {
                enabled: true,
                session: Some("herdr:alpha"),
                link: LinkStatus::Connected,
                connection_id: "conn-1",
                attach_pane: self.attach_pane,
            };
            self.mirrors.tick(&self.feed, inputs, Instant::now());
        }

        /// A reset at `seed`, or an increment.
        fn render(&mut self, pane_id: u32, text: &str, seed: Option<(u16, u16)>) {
            self.feed.push(PaneStreamEvent::Render {
                pane_id,
                bytes: text.as_bytes().to_vec(),
                reset: seed.is_some(),
                revision: 1,
                seed: seed.map(|(cols, rows)| CellSize {
                    cols: cols.into(),
                    rows: rows.into(),
                }),
            });
            self.tick();
        }

        fn hand_over(&mut self, to: u32) -> Option<HandOver> {
            let handed = self.mirrors.hand_over(to, &self.attach);
            if handed.is_some() {
                self.attach_pane = Some(to);
            }
            handed
        }

        fn attached(&self) -> Vec<u32> {
            let panes = self.mirrors.snapshot().panes;
            let attached = panes.iter().filter(|pane| pane.attached);
            attached.map(|pane| pane.pane_id).collect()
        }

        fn seed(&self, pane_id: u32) -> Option<(u16, u16)> {
            let panes = self.mirrors.snapshot().panes;
            panes.iter().find(|pane| pane.pane_id == pane_id)?.seed
        }

        fn tile(&self, pane_id: u32) -> String {
            let emulator = self.mirrors.emulator(pane_id).expect("an emulator");
            emulator.borrow().screen().contents()
        }

        fn grid(&self) -> String {
            self.attach.borrow().screen().contents()
        }
    }

    #[test]
    fn a_hand_over_swaps_the_two_panes_content_and_publishes_at_once() {
        let mut rig = Rig::new();
        let tile = rig.mirrors.emulator(A).expect("a blank emulator");
        let generation = rig.mirrors.generation(A);

        assert!(rig.hand_over(B).is_some());

        assert_eq!(rig.attached(), [B]);
        assert_eq!(rig.seed(A), Some(ATTACH_SIZE));
        assert_eq!(rig.tile(A), "text of a");
        assert!(Rc::ptr_eq(&tile, &rig.mirrors.emulator(A).expect("kept")));
        assert_ne!(rig.mirrors.generation(A), generation);
        assert_eq!(rig.grid(), "text of b");
        assert_eq!(rig.attach.borrow().size(), MIRROR_SIZE);
        assert_eq!(
            rig.attach.borrow_mut().take_pending_resize(),
            Some(MIRROR_SIZE)
        );
        assert!(rig.mirrors.take_changed() && rig.mirrors.take_rendered());
    }

    #[test]
    fn a_tick_after_a_hand_over_changes_nothing_further() {
        let mut rig = Rig::new();
        assert!(rig.hand_over(B).is_some());
        let published = rig.mirrors.snapshot();
        rig.mirrors.take_changed();

        rig.tick();

        assert!(!rig.mirrors.take_changed());
        assert_eq!(rig.mirrors.snapshot(), published);
        assert_eq!(rig.tile(A), "text of a");
    }

    #[test]
    fn the_vacated_panes_copy_waits_for_its_reset_and_is_replaced_by_it() {
        let mut rig = Rig::new();
        assert!(rig.hand_over(B).is_some());

        rig.render(A, " and more", None);
        assert_eq!(rig.tile(A), "text of a", "no increment before the reset");

        rig.render(A, "fresh a", Some((50, 20)));
        assert_eq!(rig.tile(A), "fresh a");
        assert_eq!(rig.seed(A), Some((50, 20)));
        assert_eq!(rig.attached(), [B]);
    }

    #[test]
    fn giving_back_restores_both_panes_and_the_arrangement() {
        let mut rig = Rig::new();
        let before = rig.mirrors.snapshot();
        let handed = rig.hand_over(B).expect("both panes have content");
        rig.render(B, ", still going", None);

        assert!(rig.mirrors.give_back(handed, &rig.attach));
        assert_eq!(rig.mirrors.snapshot(), before);
        assert_eq!(rig.grid(), "text of a");
        assert_eq!(rig.attach.borrow().size(), ATTACH_SIZE);
        assert_eq!(rig.tile(B), "text of b, still going");

        rig.attach_pane = Some(A);
        rig.mirrors.take_changed();
        rig.tick();
        assert!(!rig.mirrors.take_changed());
    }

    #[test]
    fn giving_back_leaves_an_arrangement_that_moved_on() {
        let mut rig = Rig::new();
        let handed = rig.hand_over(B).expect("both panes have content");
        rig.attach_pane = Some(A);
        rig.tick();

        assert!(!rig.mirrors.give_back(handed, &rig.attach));
        assert_eq!(rig.attached(), [A]);
        assert_eq!(rig.grid(), "text of b", "the new attach repaints it");
    }

    #[test]
    fn a_pane_without_content_declines_the_hand_over_and_nothing_moves() {
        let mut rig = Rig::new();
        let before = rig.mirrors.snapshot();
        for pane_id in [A, UNSEEDED, CAPPED, 99] {
            assert!(rig.hand_over(pane_id).is_none(), "pane {pane_id}");
        }
        assert!(!rig.mirrors.take_changed() && !rig.mirrors.take_rendered());
        assert_eq!(rig.mirrors.snapshot(), before);
        assert_eq!(rig.grid(), "text of a");
        assert_eq!(rig.attach.borrow_mut().take_pending_resize(), None);

        let mut off = PaneMirrors::default();
        assert!(off.hand_over(B, &rig.attach).is_none(), "mirrors off");
    }
}
