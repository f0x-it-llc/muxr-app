//! The Ctrl/Alt/Shift latch, applied at the emission choke point rather than the key bar, so
//! armed `Ctrl` plus an OS-keyboard `c` sends `0x03`.

use frust::authoring::Modifiers;

use super::bytes::ESC;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LatchState {
    #[default]
    Off,
    Once,
    /// Survives every emission until released.
    Locked,
}

impl LatchState {
    pub fn armed(self) -> bool {
        self != LatchState::Off
    }

    pub fn cycled(self) -> Self {
        match self {
            LatchState::Off => LatchState::Once,
            LatchState::Once => LatchState::Locked,
            LatchState::Locked => LatchState::Off,
        }
    }

    pub fn toggled(self) -> Self {
        if self.armed() {
            LatchState::Off
        } else {
            LatchState::Once
        }
    }

    pub fn spent(self) -> Self {
        match self {
            LatchState::Once => LatchState::Off,
            held => held,
        }
    }

    fn or(self, other: Self) -> Self {
        if self.armed() { self } else { other }
    }

    pub fn held(down: bool) -> Self {
        if down {
            LatchState::Once
        } else {
            LatchState::Off
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
}

/// `ctrl`/`alt` transform a single-unit character and stay armed across a sequence key.
/// `shift` never touches a character (the IME already cased it); it selects a shifted sequence.
/// No chord arithmetic: armed Ctrl then Shift+Up sends `\x1b[1;2A` and leaves Ctrl armed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierLatch {
    pub ctrl: LatchState,
    pub alt: LatchState,
    pub shift: bool,
}

impl ModifierLatch {
    pub const NONE: Self = Self {
        ctrl: LatchState::Off,
        alt: LatchState::Off,
        shift: false,
    };

    pub const CTRL: Self = Self {
        ctrl: LatchState::Once,
        ..Self::NONE
    };

    pub const ALT: Self = Self {
        alt: LatchState::Once,
        ..Self::NONE
    };

    pub const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };

    pub fn armed(self) -> bool {
        self.ctrl.armed() || self.alt.armed() || self.shift
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            ctrl: self.ctrl.or(other.ctrl),
            alt: self.alt.or(other.alt),
            shift: self.shift || other.shift,
        }
    }

    /// What a single-unit emission leaves: a lock stays, a one-shot is gone.
    pub fn spent(self) -> Self {
        Self {
            ctrl: self.ctrl.spent(),
            alt: self.alt.spent(),
            shift: false,
        }
    }

    pub fn spend(&mut self, modifier: Modifier) {
        match modifier {
            Modifier::Ctrl => self.ctrl = self.ctrl.spent(),
            Modifier::Alt => self.alt = self.alt.spent(),
            Modifier::Shift => self.shift = false,
        }
    }

    /// Applied once to that event and never retained, so it can neither set nor clear a lock.
    pub fn from_modifiers(mods: Modifiers) -> Self {
        Self {
            ctrl: LatchState::held(mods.ctrl),
            alt: LatchState::held(mods.alt),
            shift: mods.shift,
        }
    }
}

/// The latch's eligibility test: exactly one UTF-16 unit. Invalid UTF-8 is never eligible.
pub fn single_unit(data: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(data).ok()?;
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() || ch.len_utf16() != 1 {
        return None;
    }
    Some(ch as u32)
}

/// The uppercased code when Ctrl can mask it, i.e. it lands in `0x40..=0x5f`.
pub fn ctrl_target(unit: u32) -> Option<u32> {
    let upper = if (0x61..=0x7a).contains(&unit) {
        unit - 0x20
    } else {
        unit
    };
    (0x40..=0x5f).contains(&upper).then_some(upper)
}

fn ctrl_byte(unit: u32) -> Option<u8> {
    if unit == u32::from(b' ') {
        return Some(0x00);
    }
    ctrl_target(unit).map(|upper| (upper & 0x1f) as u8)
}

/// Only a single-unit emission is transformed; a longer one passes and leaves the latch armed.
/// Ctrl masks `& 0x1f` per [`ctrl_target`], and a space becomes NUL; Alt prefixes [`ESC`].
pub fn apply_latch(latch: ModifierLatch, data: &[u8]) -> Vec<u8> {
    let Some(unit) = single_unit(data) else {
        return data.to_vec();
    };
    if !latch.ctrl.armed() && !latch.alt.armed() {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len() + 1);
    if latch.alt.armed() {
        out.extend_from_slice(ESC);
    }
    if latch.ctrl.armed()
        && let Some(byte) = ctrl_byte(unit)
    {
        out.push(byte);
        return out;
    }
    out.extend_from_slice(data);
    out
}

#[cfg(test)]
mod tests {
    use frust::authoring::{Key, NamedKey};

    use super::super::bytes::{ARROW_UP, BarKey};
    use super::super::harness::{hex, locked, type_text};
    use super::super::source::KeystrokeSource;
    use super::*;

    #[test]
    fn the_latch_table_matches_the_incumbent_verbatim() {
        let ctrl = ModifierLatch::CTRL;
        let alt = ModifierLatch::ALT;
        let both = ModifierLatch::CTRL.union(ModifierLatch::ALT);
        let shift = ModifierLatch::SHIFT;
        let ctrl_shift = ModifierLatch::CTRL.union(ModifierLatch::SHIFT);
        let cases: [(ModifierLatch, &[u8], &str, &str); 12] = [
            (ctrl, b"c", "03", "Ctrl+c is ETX"),
            (
                ctrl,
                b"C",
                "03",
                "an already-uppercase letter masks the same",
            ),
            (ctrl, b"[", "1b", "0x5b is inside the window"),
            (ctrl, b"2", "32", "0x32 is outside: no Ctrl transform"),
            (alt, b"c", "1b63", "Alt prefixes ESC"),
            (both, b"a", "1b01", "Alt's ESC, then Ctrl's masked byte"),
            (both, b"2", "1b32", "outside the window, Alt still applies"),
            (
                ctrl,
                ARROW_UP,
                "1b5b41",
                "a multi-unit sequence passes through",
            ),
            (
                ctrl,
                "\u{1f600}".as_bytes(),
                "f09f9880",
                "a surrogate pair is two units: untouched",
            ),
            (shift, b"a", "61", "Shift never rewrites a character"),
            (
                shift,
                b"A",
                "41",
                "…including the one the IME already cased",
            ),
            (
                ctrl_shift,
                b"c",
                "03",
                "…and adds nothing to Ctrl's own transform",
            ),
        ];
        for (latch, data, expected, why) in cases {
            assert_eq!(hex(&apply_latch(latch, data)), expected, "{why}");
        }
        let locked = ModifierLatch {
            ctrl: LatchState::Locked,
            ..ModifierLatch::NONE
        };
        assert_eq!(hex(&apply_latch(locked, b"w")), "17");
    }

    #[test]
    fn ctrl_turns_a_space_into_nul_and_alt_still_prefixes_it() {
        let both = ModifierLatch::CTRL.union(ModifierLatch::ALT);
        assert_eq!(hex(&apply_latch(ModifierLatch::CTRL, b" ")), "00");
        assert_eq!(hex(&apply_latch(both, b" ")), "1b00");
        assert_eq!(hex(&apply_latch(ModifierLatch::ALT, b" ")), "1b20");
        assert_eq!(hex(&apply_latch(ModifierLatch::NONE, b" ")), "20");
        assert_eq!(ctrl_target(0x20), None, "the chord table is unchanged");
    }

    #[test]
    fn an_armed_ctrl_spends_on_a_typed_space_and_a_lock_stays() {
        let mut source = KeystrokeSource::new();
        source.on_latch(Modifier::Ctrl);
        assert_eq!(hex(&type_text(&mut source, " ")), "00");
        assert_eq!(source.latch(), ModifierLatch::NONE);

        let mut source = locked(Modifier::Ctrl);
        assert_eq!(hex(&type_text(&mut source, "  ")), "0000");
        assert_eq!(source.latch().ctrl, LatchState::Locked);
    }

    #[test]
    fn a_single_unit_emission_disarms_both_flags_and_a_longer_one_does_not() {
        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Ctrl);
        source.on_bar_key(BarKey::Alt);
        assert_eq!(
            source.latch(),
            ModifierLatch::CTRL.union(ModifierLatch::ALT)
        );

        // An arrow is three units: it passes through and leaves the latch armed.
        let arrow = source.on_bar_key(BarKey::Up);
        assert_eq!(hex(&arrow.bytes), "1b5b41");
        assert!(source.latch().armed(), "arrows leave the latch armed");

        let typed = type_text(&mut source, "a");
        assert_eq!(hex(&typed), "1b01", "Ctrl+Alt+a");
        assert_eq!(
            source.latch(),
            ModifierLatch::NONE,
            "both flags clear together"
        );
    }

    #[test]
    fn ctrl_outside_the_window_still_consumes_the_latch() {
        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Ctrl);
        assert_eq!(hex(&type_text(&mut source, "2")), "32", "'2' is unchanged");
        assert!(!source.latch().armed(), "…but the latch is consumed");
    }

    #[test]
    fn the_latch_transforms_a_soft_keyboard_character_too() {
        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Ctrl);
        assert_eq!(hex(&type_text(&mut source, "c")), "03");
    }

    #[test]
    fn a_sequence_key_consumes_the_shift_it_used() {
        // Shift is spent by the arrow that selected a variant, not the character after it.
        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Shift);
        assert!(source.latch().shift, "armed by its own tap");

        let arrow = source.on_bar_key(BarKey::Up);
        assert_eq!(hex(&arrow.bytes), "1b5b313b3241", "Shift+↑");
        assert_eq!(source.latch(), ModifierLatch::NONE, "…and it is spent");

        assert_eq!(hex(&source.on_bar_key(BarKey::Up).bytes), "1b5b41");
    }

    #[test]
    fn a_shift_that_selected_nothing_survives_a_multi_unit_emission() {
        // `Esc` is one unit and spends the latch; a longer key with no shifted variant does not.
        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Shift);
        source.on_bar_key(BarKey::Esc);
        assert_eq!(source.latch(), ModifierLatch::NONE, "Esc is one unit");

        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Shift);
        let home = source.on_key(&Key::Named(NamedKey::Home), Modifiers::default());
        assert_eq!(hex(&home.bytes), "1b5b48", "Home has no shifted variant");
        assert!(source.latch().shift, "…so nothing consumed the Shift");
    }

    #[test]
    fn a_shift_only_latch_is_spent_by_a_character_it_did_not_touch() {
        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Shift);
        assert_eq!(
            hex(&type_text(&mut source, "a")),
            "61",
            "the byte is the one the IME handed over"
        );
        assert!(!source.latch().armed(), "…and the one shot is still spent");
    }

    #[test]
    fn an_arrow_consumes_shift_and_leaves_ctrl_armed_for_the_next_character() {
        let mut source = KeystrokeSource::new();
        source.on_bar_key(BarKey::Ctrl);
        source.on_bar_key(BarKey::Shift);

        let arrow = source.on_bar_key(BarKey::Right);
        assert_eq!(
            hex(&arrow.bytes),
            "1b5b313b3243",
            "Shift's variant, with NO Ctrl arithmetic folded in"
        );
        assert_eq!(
            source.latch(),
            ModifierLatch::CTRL,
            "Shift spent, Ctrl still armed"
        );

        assert_eq!(hex(&type_text(&mut source, "c")), "03", "Ctrl+c");
        assert_eq!(source.latch(), ModifierLatch::NONE);
    }

    #[test]
    fn ctrl_and_alt_cycle_through_three_states_and_shift_through_two() {
        let mut source = KeystrokeSource::new();
        let states: Vec<LatchState> = (0..3)
            .map(|_| {
                source.on_latch(Modifier::Ctrl);
                source.latch().ctrl
            })
            .collect();
        assert_eq!(
            states,
            [LatchState::Once, LatchState::Locked, LatchState::Off]
        );
        source.on_latch(Modifier::Alt);
        source.on_latch(Modifier::Alt);
        assert_eq!(source.latch().alt, LatchState::Locked);
        source.on_latch(Modifier::Shift);
        assert!(source.latch().shift);
        source.on_latch(Modifier::Shift);
        assert!(!source.latch().shift);
    }

    #[test]
    fn a_bar_tap_releases_a_lock_and_never_sets_one() {
        let mut source = locked(Modifier::Ctrl);
        source.on_bar_key(BarKey::Ctrl);
        assert_eq!(source.latch().ctrl, LatchState::Off);
        source.on_bar_key(BarKey::Ctrl);
        source.on_bar_key(BarKey::Ctrl);
        assert_eq!(source.latch().ctrl, LatchState::Off, "two-state toggle");
    }

    #[test]
    fn a_lock_survives_characters_sequences_and_f_keys() {
        let mut source = locked(Modifier::Ctrl);
        assert_eq!(hex(&type_text(&mut source, "www")), "171717");
        source.on_bar_key(BarKey::Up);
        source.on_bar_key(BarKey::Tab);
        assert_eq!(
            hex(&source.on_bar_key(BarKey::F(5)).bytes),
            "1b5b31353b357e"
        );
        assert_eq!(source.latch().ctrl, LatchState::Locked);
    }

    #[test]
    fn a_hardware_modifier_neither_sets_nor_clears_a_lock() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let mut source = KeystrokeSource::new();
        source.on_key(&Key::Character("c".to_string()), ctrl);
        assert_eq!(source.latch(), ModifierLatch::NONE);

        let mut source = locked(Modifier::Alt);
        let typed = source.on_key(&Key::Character("c".to_string()), ctrl);
        assert_eq!(hex(&typed.bytes), "1b03");
        assert_eq!(source.latch().alt, LatchState::Locked);
        assert_eq!(source.latch().ctrl, LatchState::Off);
    }
}
