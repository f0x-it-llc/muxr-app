//! Rail states per orientation and the pure transitions between them.

use frust::authoring::Size;
use frust::{WindowInsets, WindowMetrics};

use crate::features::settings::domain::entities::{Orientation, RailMemory, RailState};
use crate::responsive::WidthBand;
use crate::workbench::mode::StageMode;

pub use crate::features::servers::di::STRIP_WIDTH;
pub const NAVIGATOR_WIDTH: f32 = 272.0;
pub const TAB_BAR_HEIGHT: f32 = 40.0;
pub const STATUS_LINE_HEIGHT: f32 = 28.0;

/// The rail's overlay form, strip and navigator side by side: the peek and the drawer.
pub const OVERLAY_WIDTH: f64 = (STRIP_WIDTH + NAVIGATOR_WIDTH) as f64;
/// How deep the left-edge zone is, in logical px.
pub const EDGE_ZONE: f32 = 24.0;
/// Release speed, in px/s, past which a swipe decides open or closed whatever its travel.
const FLING_SPEED: f32 = 500.0;

/// Whether a released swipe leaves the overlay open: a fling decides by its direction, a slow
/// release by whether it got past halfway. `velocity` is positive toward open.
pub fn settles_open(progress: f32, velocity: f32) -> bool {
    if velocity.abs() >= FLING_SPEED {
        velocity > 0.0
    } else {
        progress >= 0.5
    }
}

/// What the lost-pane request shows, by the rail state the window has now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reveal {
    Nothing,
    /// A Strip rail shows its navigator too, without becoming the remembered state.
    ExpandRail,
    /// A hidden rail comes over the stage: the peek or the drawer.
    Overlay,
}

pub fn reveal_for(rail: RailState, band: WidthBand) -> Reveal {
    match (band, rail) {
        (WidthBand::Collapsed, _) | (WidthBand::Full, RailState::Hidden) => Reveal::Overlay,
        (WidthBand::Full, RailState::Strip) => Reveal::ExpandRail,
        (WidthBand::Full, RailState::Expanded) => Reveal::Nothing,
    }
}

/// The rail as shown: a revealed Strip reads Expanded.
pub fn shown_rail(rail: RailState, revealed: bool) -> RailState {
    if revealed && rail == RailState::Strip {
        RailState::Expanded
    } else {
        rail
    }
}

/// The rail a mode lays out: only a session shows the navigator column, so Expanded reads as Strip
/// elsewhere. The remembered state is untouched.
pub fn rail_for_mode(rail: RailState, mode: Option<StageMode>) -> RailState {
    match (rail, mode) {
        (RailState::Expanded, Some(StageMode::Map | StageMode::Monitor | StageMode::Settings)) => {
            RailState::Strip
        }
        _ => rail,
    }
}

/// The empty stage has only the navigator to offer, so the Full band lays it out whatever the
/// memory says, until the user folds it there. The Collapsed band keeps its drawer.
pub fn empty_stage_rail(rail: RailState, band: WidthBand, folded: bool) -> RailState {
    if band == WidthBand::Full && !folded {
        RailState::Expanded
    } else {
        rail
    }
}

/// The strip column's width: it stays with a collapsed navigator and goes only with the rail.
pub fn strip_width(rail: RailState) -> f64 {
    match rail {
        RailState::Expanded | RailState::Strip => f64::from(STRIP_WIDTH),
        RailState::Hidden => 0.0,
    }
}

pub fn navigator_width(rail: RailState) -> f64 {
    match rail {
        RailState::Expanded => f64::from(NAVIGATOR_WIDTH),
        RailState::Strip | RailState::Hidden => 0.0,
    }
}

/// How far the stage starts below the window's top edge: the top-trailing corner always, the
/// top-leading one only when no strip column stands there to clear it.
pub fn corner_clearance(top_leading: f64, top_trailing: f64, strip_shown: bool) -> f64 {
    let leading = if strip_shown { 0.0 } else { top_leading };
    leading.max(top_trailing).max(0.0)
}

/// What the stage's subtree reads of the window's insets: the top corners are cleared by the
/// stage's own offset, so they read zero there.
pub fn stage_insets(mut insets: WindowInsets) -> WindowInsets {
    insets.corner_insets.top_left = Default::default();
    insets.corner_insets.top_right = Default::default();
    insets
}

/// The window as the stage sees it: its own size, after the columns beside it, the safe area the
/// frame consumed and the corner clearance; `scale` stays, `orientation` follows the new size.
pub fn stage_metrics(window: WindowMetrics, rail: RailState) -> WindowMetrics {
    let pad = window.insets.padding();
    let corners = window.insets.corner_insets;
    let strip = strip_width(rail);
    let top = corner_clearance(
        corners.top_left.height,
        corners.top_right.height,
        strip > 0.0,
    );
    let width = window.size.width - pad.left - pad.right - strip - navigator_width(rail);
    let height = window.size.height - pad.top - pad.bottom - top;
    let insets = stage_insets(window.insets.consuming(true, true, true, true));
    WindowMetrics::new(
        Size::new(width.max(0.0), height.max(0.0)),
        window.scale,
        insets,
    )
}

/// The stage as the page between the bars sees it: the tab bar and the status line take their
/// height off the top and bottom.
pub fn without_bars(stage: WindowMetrics) -> WindowMetrics {
    let bars = f64::from(TAB_BAR_HEIGHT + STATUS_LINE_HEIGHT);
    WindowMetrics::new(
        Size::new(stage.size.width, (stage.size.height - bars).max(0.0)),
        stage.scale,
        stage.insets,
    )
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
    use frust::WindowEdgeInsets;

    const BOTH: [Orientation; 2] = [Orientation::Landscape, Orientation::Portrait];

    fn memory_with(orientation: Orientation, state: RailState) -> RailMemory {
        RailMemory::default().with(orientation, state)
    }

    #[test]
    fn a_swipe_settles_by_fling_direction_or_halfway() {
        assert!(settles_open(0.2, 900.0));
        assert!(!settles_open(0.9, -900.0));
        assert!(settles_open(0.5, 0.0));
        assert!(!settles_open(0.49, 100.0));
        assert_eq!(OVERLAY_WIDTH, 328.0);
    }

    #[test]
    fn a_lost_pane_reveals_what_the_band_and_rail_hide() {
        for rail in [RailState::Expanded, RailState::Strip, RailState::Hidden] {
            assert_eq!(reveal_for(rail, WidthBand::Collapsed), Reveal::Overlay);
        }
        assert_eq!(
            reveal_for(RailState::Strip, WidthBand::Full),
            Reveal::ExpandRail
        );
        assert_eq!(
            reveal_for(RailState::Hidden, WidthBand::Full),
            Reveal::Overlay
        );
        assert_eq!(
            reveal_for(RailState::Expanded, WidthBand::Full),
            Reveal::Nothing
        );
        assert_eq!(shown_rail(RailState::Strip, true), RailState::Expanded);
        assert_eq!(shown_rail(RailState::Hidden, true), RailState::Hidden);
        assert_eq!(shown_rail(RailState::Strip, false), RailState::Strip);
    }

    #[test]
    fn only_a_session_shows_the_navigator_column() {
        for mode in [StageMode::Map, StageMode::Monitor, StageMode::Settings] {
            assert_eq!(
                rail_for_mode(RailState::Expanded, Some(mode)),
                RailState::Strip
            );
            assert_eq!(
                rail_for_mode(RailState::Strip, Some(mode)),
                RailState::Strip
            );
            assert_eq!(
                rail_for_mode(RailState::Hidden, Some(mode)),
                RailState::Hidden
            );
        }
        for rail in [RailState::Expanded, RailState::Strip, RailState::Hidden] {
            assert_eq!(rail_for_mode(rail, Some(StageMode::Session)), rail);
            assert_eq!(rail_for_mode(rail, None), rail);
        }
    }

    #[test]
    fn the_empty_stage_opens_the_navigator_until_it_is_folded() {
        for rail in [RailState::Expanded, RailState::Strip, RailState::Hidden] {
            let shown = rail_for_mode(rail, Some(StageMode::Session));
            assert_eq!(
                empty_stage_rail(shown, WidthBand::Full, false),
                RailState::Expanded
            );
            assert_eq!(empty_stage_rail(shown, WidthBand::Full, true), rail);
            assert_eq!(empty_stage_rail(shown, WidthBand::Collapsed, false), rail);
        }
    }

    #[test]
    fn a_stage_mode_gets_the_width_beside_the_strip_alone() {
        let window = WindowMetrics::new(Size::new(1194.0, 834.0), 1.0, WindowInsets::default());
        let shown = rail_for_mode(RailState::Expanded, Some(StageMode::Settings));
        assert_eq!(
            stage_metrics(window, shown).size.width,
            1194.0 - f64::from(STRIP_WIDTH)
        );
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

    #[test]
    fn the_stage_loses_the_columns_the_safe_area_and_the_corner() {
        let insets = WindowInsets::new(
            WindowEdgeInsets::new(10.0, 20.0, 30.0, 40.0),
            WindowEdgeInsets::ZERO,
        );
        let window = WindowMetrics::new(Size::new(1000.0, 700.0), 2.0, insets);
        let stage = stage_metrics(window, RailState::Expanded);
        assert_eq!(stage.size, Size::new(1000.0 - 40.0 - 56.0 - 272.0, 640.0));
        assert_eq!(stage.scale, 2.0);
        assert_eq!(stage.insets.padding(), WindowEdgeInsets::ZERO);
        let hidden = stage_metrics(window, RailState::Hidden);
        assert_eq!(hidden.size, Size::new(960.0, 640.0));
    }

    #[test]
    fn the_bars_take_their_height_off_the_stage() {
        let window = WindowMetrics::new(Size::new(1000.0, 700.0), 2.0, WindowInsets::default());
        let stage = stage_metrics(window, RailState::Hidden);
        let inner = without_bars(stage);
        assert_eq!(inner.size, Size::new(1000.0, 700.0 - 68.0));
        assert_eq!(inner.scale, 2.0);
        let tiny = without_bars(WindowMetrics::new(
            Size::new(300.0, 50.0),
            1.0,
            WindowInsets::default(),
        ));
        assert_eq!(tiny.size.height, 0.0);
    }

    #[test]
    fn the_stage_orientation_follows_its_own_size() {
        let window = WindowMetrics::new(Size::new(700.0, 600.0), 1.0, WindowInsets::default());
        let stage = stage_metrics(window, RailState::Expanded);
        assert_eq!(stage.size, Size::new(372.0, 600.0));
        assert_eq!(stage.orientation, frust::Orientation::Portrait);
    }

    #[test]
    fn the_corner_clearance_skips_a_leading_corner_a_strip_covers() {
        assert_eq!(corner_clearance(30.0, 20.0, true), 20.0);
        assert_eq!(corner_clearance(30.0, 20.0, false), 30.0);
        assert_eq!(corner_clearance(0.0, 0.0, false), 0.0);
    }
}
