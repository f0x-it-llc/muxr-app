//! Rail states per orientation and the pure transitions between them.

use crate::responsive::WidthBand;

pub const STRIP_WIDTH: f32 = 56.0;
pub const NAVIGATOR_WIDTH: f32 = 272.0;
pub const TAB_BAR_HEIGHT: f32 = 40.0;
pub const STATUS_LINE_HEIGHT: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailState {
    Expanded,
    Strip,
    Hidden,
}

impl RailState {
    /// What leaving focus brings back when nothing visible is remembered.
    fn visible_or_expanded(self) -> RailState {
        match self {
            RailState::Hidden => RailState::Expanded,
            visible => visible,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Landscape,
    Portrait,
}

impl Orientation {
    /// A square window counts as landscape.
    pub fn of(width: f64, height: f64) -> Orientation {
        if width >= height {
            Orientation::Landscape
        } else {
            Orientation::Portrait
        }
    }
}

/// The rail state each orientation last had; rotating leaves the other orientation's untouched.
/// Each orientation also remembers its last non-hidden state, which leaving focus restores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailMemory {
    pub landscape: RailState,
    pub portrait: RailState,
    landscape_visible: RailState,
    portrait_visible: RailState,
}

impl Default for RailMemory {
    fn default() -> Self {
        RailMemory::new(RailState::Expanded, RailState::Hidden)
    }
}

impl RailMemory {
    /// The last-visible states are derived: a hidden one reads back as Expanded.
    pub fn new(landscape: RailState, portrait: RailState) -> Self {
        RailMemory {
            landscape,
            portrait,
            landscape_visible: landscape.visible_or_expanded(),
            portrait_visible: portrait.visible_or_expanded(),
        }
    }

    pub fn get(self, orientation: Orientation) -> RailState {
        match orientation {
            Orientation::Landscape => self.landscape,
            Orientation::Portrait => self.portrait,
        }
    }

    fn last_visible(self, orientation: Orientation) -> RailState {
        match orientation {
            Orientation::Landscape => self.landscape_visible,
            Orientation::Portrait => self.portrait_visible,
        }
    }

    fn with(self, orientation: Orientation, state: RailState) -> RailMemory {
        let visible = state != RailState::Hidden;
        match orientation {
            Orientation::Landscape => RailMemory {
                landscape: state,
                landscape_visible: if visible {
                    state
                } else {
                    self.landscape_visible
                },
                ..self
            },
            Orientation::Portrait => RailMemory {
                portrait: state,
                portrait_visible: if visible {
                    state
                } else {
                    self.portrait_visible
                },
                ..self
            },
        }
    }
}

/// The Collapsed band has no rail: its navigator is the drawer overlay, not a rail state.
pub fn effective_rail(memory: RailMemory, orientation: Orientation, band: WidthBand) -> RailState {
    match band {
        WidthBand::Collapsed => RailState::Hidden,
        WidthBand::Full => memory.get(orientation),
    }
}

/// Expanded and Strip swap; a hidden rail comes back Expanded.
pub fn toggle_navigator(memory: RailMemory, orientation: Orientation) -> RailMemory {
    let next = match memory.get(orientation) {
        RailState::Expanded => RailState::Strip,
        RailState::Strip | RailState::Hidden => RailState::Expanded,
    };
    memory.with(orientation, next)
}

/// Focus hides the rail; leaving it restores the last non-hidden state for that orientation.
pub fn toggle_focus(memory: RailMemory, orientation: Orientation) -> RailMemory {
    let next = match memory.get(orientation) {
        RailState::Hidden => memory.last_visible(orientation),
        _ => RailState::Hidden,
    };
    memory.with(orientation, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [Orientation; 2] = [Orientation::Landscape, Orientation::Portrait];

    fn memory_with(orientation: Orientation, state: RailState) -> RailMemory {
        RailMemory::default().with(orientation, state)
    }

    #[test]
    fn the_defaults_are_expanded_landscape_and_hidden_portrait() {
        let memory = RailMemory::default();
        assert_eq!(memory.landscape, RailState::Expanded);
        assert_eq!(memory.portrait, RailState::Hidden);
    }

    #[test]
    fn orientation_follows_the_longer_side() {
        assert_eq!(Orientation::of(1180.0, 820.0), Orientation::Landscape);
        assert_eq!(Orientation::of(820.0, 1180.0), Orientation::Portrait);
        assert_eq!(Orientation::of(800.0, 800.0), Orientation::Landscape);
    }

    #[test]
    fn the_navigator_toggle_swaps_expanded_and_strip_and_reopens_hidden() {
        for o in BOTH {
            assert_eq!(
                toggle_navigator(memory_with(o, RailState::Expanded), o).get(o),
                RailState::Strip
            );
            assert_eq!(
                toggle_navigator(memory_with(o, RailState::Strip), o).get(o),
                RailState::Expanded
            );
            assert_eq!(
                toggle_navigator(memory_with(o, RailState::Hidden), o).get(o),
                RailState::Expanded
            );
        }
    }

    #[test]
    fn the_focus_toggle_hides_anything() {
        for o in BOTH {
            for state in [RailState::Expanded, RailState::Strip] {
                assert_eq!(
                    toggle_focus(memory_with(o, state), o).get(o),
                    RailState::Hidden
                );
            }
        }
    }

    #[test]
    fn leaving_focus_restores_the_last_visible_state() {
        for o in BOTH {
            for state in [RailState::Expanded, RailState::Strip] {
                let focused = toggle_focus(memory_with(o, state), o);
                assert_eq!(toggle_focus(focused, o).get(o), state);
            }
        }
    }

    #[test]
    fn leaving_focus_with_nothing_remembered_opens_expanded() {
        let memory = RailMemory::default();
        assert_eq!(
            toggle_focus(memory, Orientation::Portrait).get(Orientation::Portrait),
            RailState::Expanded
        );
        let hidden = RailMemory::new(RailState::Hidden, RailState::Hidden);
        assert_eq!(
            toggle_focus(hidden, Orientation::Landscape).get(Orientation::Landscape),
            RailState::Expanded
        );
    }

    #[test]
    fn a_toggle_changes_only_the_current_orientation() {
        let start = RailMemory::default();
        let toggled = toggle_navigator(start, Orientation::Landscape);
        assert_eq!(toggled.portrait, start.portrait);
        let toggled = toggle_navigator(start, Orientation::Portrait);
        assert_eq!(toggled.landscape, start.landscape);
    }

    #[test]
    fn the_collapsed_band_is_always_hidden() {
        for o in BOTH {
            for state in [RailState::Expanded, RailState::Strip, RailState::Hidden] {
                assert_eq!(
                    effective_rail(memory_with(o, state), o, WidthBand::Collapsed),
                    RailState::Hidden
                );
            }
        }
    }

    #[test]
    fn the_full_band_honours_the_memory() {
        let memory = RailMemory::new(RailState::Strip, RailState::Expanded);
        assert_eq!(
            effective_rail(memory, Orientation::Landscape, WidthBand::Full),
            RailState::Strip
        );
        assert_eq!(
            effective_rail(memory, Orientation::Portrait, WidthBand::Full),
            RailState::Expanded
        );
    }

    #[test]
    fn memory_survives_an_orientation_round_trip() {
        let memory = toggle_navigator(RailMemory::default(), Orientation::Landscape);
        assert_eq!(memory.landscape, RailState::Strip);
        let portrait = toggle_navigator(memory, Orientation::Portrait);
        let back = effective_rail(portrait, Orientation::Landscape, WidthBand::Full);
        assert_eq!(back, RailState::Strip);
        assert_eq!(portrait.portrait, RailState::Expanded);
    }
}
