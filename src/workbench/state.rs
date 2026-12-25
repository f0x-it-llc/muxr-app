//! Rail states per orientation and the pure transitions between them.

use frust::authoring::Size;
use frust::{WindowInsets, WindowMetrics};

use crate::features::settings::domain::entities::{Orientation, RailMemory, RailState};
use crate::responsive::WidthBand;

pub use crate::workbench::sidebar::view::SIDEBAR_WIDTH;
pub const TAB_BAR_HEIGHT: f32 = 44.0;
pub const STATUS_LINE_HEIGHT: f32 = 28.0;

/// The rail's overlay form, the sidebar over the stage: the peek and the drawer.
pub const OVERLAY_WIDTH: f64 = SIDEBAR_WIDTH;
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

/// Only the Full band in landscape has room to dock the sidebar; elsewhere it is the drawer.
pub fn docks(orientation: Orientation, band: WidthBand) -> bool {
    band == WidthBand::Full && orientation == Orientation::Landscape
}

/// The empty stage has only the sidebar to offer, so it docks where it can whatever the memory
/// says, until the user folds it there.
pub fn empty_stage_rail(rail: RailState, dockable: bool, folded: bool) -> RailState {
    if dockable && !folded {
        RailState::Shown
    } else {
        rail
    }
}

pub fn sidebar_width(rail: RailState) -> f64 {
    match rail {
        RailState::Shown => SIDEBAR_WIDTH,
        RailState::Hidden => 0.0,
    }
}

/// How far the stage starts below the window's top edge: the top-trailing corner always, the
/// top-leading one only when no docked sidebar stands there to clear it.
pub fn corner_clearance(top_leading: f64, top_trailing: f64, leading_covered: bool) -> f64 {
    let leading = if leading_covered { 0.0 } else { top_leading };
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
    let sidebar = sidebar_width(rail);
    let top = corner_clearance(
        corners.top_left.height,
        corners.top_right.height,
        sidebar > 0.0,
    );
    let width = window.size.width - pad.left - pad.right - sidebar;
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

/// The rail as laid out: the remembered one where the sidebar docks, else hidden.
pub fn effective_rail(memory: RailMemory, orientation: Orientation, band: WidthBand) -> RailState {
    if docks(orientation, band) {
        memory.get(orientation)
    } else {
        RailState::Hidden
    }
}

pub fn toggle_sidebar(memory: RailMemory, orientation: Orientation) -> RailMemory {
    let next = match memory.get(orientation) {
        RailState::Shown => RailState::Hidden,
        RailState::Hidden => RailState::Shown,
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
        assert_eq!(OVERLAY_WIDTH, 248.0);
    }

    #[test]
    fn only_the_full_band_in_landscape_docks_the_sidebar() {
        assert!(docks(Orientation::Landscape, WidthBand::Full));
        assert!(!docks(Orientation::Portrait, WidthBand::Full));
        assert!(!docks(Orientation::Landscape, WidthBand::Collapsed));
        assert!(!docks(Orientation::Portrait, WidthBand::Collapsed));
    }

    #[test]
    fn the_empty_stage_docks_the_sidebar_until_it_is_folded() {
        for rail in [RailState::Shown, RailState::Hidden] {
            assert_eq!(empty_stage_rail(rail, true, false), RailState::Shown);
            assert_eq!(empty_stage_rail(rail, true, true), rail);
            assert_eq!(empty_stage_rail(rail, false, false), rail);
        }
    }

    #[test]
    fn the_defaults_are_shown_landscape_and_hidden_portrait() {
        let memory = RailMemory::default();
        assert_eq!(memory.landscape, RailState::Shown);
        assert_eq!(memory.portrait, RailState::Hidden);
    }

    #[test]
    fn orientation_follows_the_longer_side() {
        assert_eq!(Orientation::of(1180.0, 820.0), Orientation::Landscape);
        assert_eq!(Orientation::of(820.0, 1180.0), Orientation::Portrait);
        assert_eq!(Orientation::of(800.0, 800.0), Orientation::Landscape);
    }

    #[test]
    fn the_sidebar_toggle_swaps_shown_and_hidden() {
        for o in BOTH {
            assert_eq!(
                toggle_sidebar(memory_with(o, RailState::Shown), o).get(o),
                RailState::Hidden
            );
            assert_eq!(
                toggle_sidebar(memory_with(o, RailState::Hidden), o).get(o),
                RailState::Shown
            );
        }
    }

    #[test]
    fn a_toggle_changes_only_the_current_orientation() {
        let start = RailMemory::default();
        let toggled = toggle_sidebar(start, Orientation::Landscape);
        assert_eq!(toggled.portrait, start.portrait);
        let toggled = toggle_sidebar(start, Orientation::Portrait);
        assert_eq!(toggled.landscape, start.landscape);
    }

    #[test]
    fn where_the_sidebar_cannot_dock_it_is_laid_out_hidden() {
        for state in [RailState::Shown, RailState::Hidden] {
            for o in BOTH {
                assert_eq!(
                    effective_rail(memory_with(o, state), o, WidthBand::Collapsed),
                    RailState::Hidden
                );
            }
            let o = Orientation::Portrait;
            assert_eq!(
                effective_rail(memory_with(o, state), o, WidthBand::Full),
                RailState::Hidden
            );
        }
    }

    #[test]
    fn the_full_band_in_landscape_honours_the_memory() {
        let o = Orientation::Landscape;
        for state in [RailState::Shown, RailState::Hidden] {
            assert_eq!(
                effective_rail(memory_with(o, state), o, WidthBand::Full),
                state
            );
        }
    }

    #[test]
    fn the_stage_loses_the_columns_the_safe_area_and_the_corner() {
        let insets = WindowInsets::new(
            WindowEdgeInsets::new(10.0, 20.0, 30.0, 40.0),
            WindowEdgeInsets::ZERO,
        );
        let window = WindowMetrics::new(Size::new(1000.0, 700.0), 2.0, insets);
        let stage = stage_metrics(window, RailState::Shown);
        assert_eq!(stage.size, Size::new(1000.0 - 40.0 - 248.0, 640.0));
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
        assert_eq!(inner.size, Size::new(1000.0, 700.0 - 72.0));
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
        let stage = stage_metrics(window, RailState::Shown);
        assert_eq!(stage.size, Size::new(452.0, 600.0));
        assert_eq!(stage.orientation, frust::Orientation::Portrait);
    }

    #[test]
    fn the_corner_clearance_skips_a_leading_corner_the_sidebar_covers() {
        assert_eq!(corner_clearance(30.0, 20.0, true), 20.0);
        assert_eq!(corner_clearance(30.0, 20.0, false), 30.0);
        assert_eq!(corner_clearance(0.0, 0.0, false), 0.0);
    }
}
