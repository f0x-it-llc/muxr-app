//! The workbench stage's pages lay out for the stage, not the window: the window's size less the
//! columns beside it and the safe area the frame consumed.

use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::{AnyView, Component, GetUntracked};
use frust_core::{
    CornerInset, CornerInsets, PointerPhase, RenderRoot, WindowInsets, WindowMetrics,
};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::settings::domain::entities::{RailMemory, RailState, WorkbenchPrefs};
use muxr::features::terminal::di::live_counts_for_tests;
use muxr::features::terminal::presentation::pages::{debug_controller, debug_live_probe};
use muxr::responsive::{Responsive, SizeClass, WidthBand};
use muxr::routes::app_nav;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::workbench::shell::{NAVIGATOR_LABEL, STRIP_LABEL, WorkbenchUi};
use muxr::workbench::state::stage_metrics;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, SETTLE_MS, frame_at_sized, metrics_at, ms, node_center_by_label, node_labels,
    pointer, reprovide_metrics, serial, set_workbench, setup,
};

const DEADLINE: Duration = Duration::from_secs(5);
/// The tablet Sessions page's empty detail pane; the Compact page has none.
const TABLET_ONLY: &str = "Select a session";
/// The detail pane of a selected session.
const DETAIL_ONLY: &str = "clients";
/// A row action only the Compact page shows.
const COMPACT_ONLY: &str = "Info";
const TERMINAL_AT: &str = "/terminal?session=zellij:dev&tab=2&pane=31";

fn mock_target() -> ConnectTarget {
    ConnectTarget {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::System,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: zeroize::Zeroizing::new(String::new()),
        remember: false,
        fingerprint: None,
    }
}

fn spend_cold_start() {
    static SPENT: OnceLock<()> = OnceLock::new();
    SPENT.get_or_init(|| {
        let mut throwaway = MuxrApp.init();
        let _ = MuxrApp.build(&mut throwaway);
    });
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    size: Size,
    clock: f64,
}

impl Harness {
    fn on_sessions(size: Size) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state: MuxrApp.init(),
            tcx: TextContext::new(),
            size,
            clock: 16.0,
        };
        reprovide_metrics(metrics_at(size.width, size.height));
        set_workbench(true);
        h.frame();
        expect_connection_controller().connect(mock_target());
        h.pump_until("the connection", |_| {
            expect_connection_controller()
                .server_info
                .get_untracked()
                .is_some()
        });
        h.push("/sessions");
        h.pump_for(Duration::from_millis(300));
        h
    }

    /// On a clock that runs on: the rail's columns glide, and a frame at a standing time would
    /// leave them where they were.
    fn frame(&mut self) -> RecScene {
        self.clock += 16.0;
        self.frame_now()
    }

    fn frame_now(&mut self) -> RecScene {
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
            ms(self.clock),
        )
    }

    fn settle(&mut self) -> RecScene {
        for _ in 0..3 {
            self.clock += SETTLE_MS;
            self.frame_now();
        }
        self.frame_now()
    }

    fn push(&mut self, location: &str) {
        app_nav().push(location);
        self.settle();
    }

    /// A frame at the harness's own size: `support::pump_frames` lays out at a fixed surface, which
    /// would read a portrait window as landscape.
    fn pump(&mut self) {
        let runtime = ReactiveRuntime::get().expect("setup() initialises the runtime");
        runtime.pump_local();
        std::thread::sleep(Duration::from_millis(1));
        self.frame();
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump();
        }
    }

    fn pump_for(&mut self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            self.pump();
        }
    }

    fn labels(&self) -> Vec<String> {
        node_labels(&self.root)
    }

    fn shown(&self, label: &str) -> bool {
        self.labels().iter().any(|l| l == label)
    }

    fn stage_is_tablet(&self) -> bool {
        let phone = self.shown(COMPACT_ONLY);
        assert!(
            phone || self.shown(TABLET_ONLY) || self.shown(DETAIL_ONLY),
            "one of the two layouts: {:?}",
            self.labels()
        );
        !phone
    }

    /// The highest edge of anything at or right of `from_x`: the stage's first band.
    fn stage_top(&self, from_x: f64) -> f64 {
        self.root
            .semantics()
            .nodes
            .into_iter()
            .filter_map(|(_, node)| node.bounds())
            .filter(|bounds| {
                bounds.x0 >= from_x && bounds.height() > 0.0 && bounds.width() < self.size.width
            })
            .map(|bounds| bounds.y0)
            .fold(f64::INFINITY, f64::min)
    }

    fn open_terminal(
        &mut self,
    ) -> Arc<muxr::features::terminal::presentation::controller::TerminalController> {
        self.push(TERMINAL_AT);
        self.pump_until("the terminal to load", |_| {
            debug_controller().is_some_and(|c| c.loaded.get_untracked())
        });
        let controller = debug_controller().expect("a terminal");
        controller.enter_live();
        self.pump_until("the live session", |_| debug_live_probe().is_some());
        controller
    }

    /// `frames` frames on a running animation clock, the last resize the feed saw after each.
    fn animate(&mut self, frames: usize) -> Vec<Option<(u16, u16)>> {
        let runtime = ReactiveRuntime::get().expect("setup() initialises the runtime");
        let mut seen = Vec::new();
        for _ in 0..frames {
            runtime.pump_local();
            self.frame();
            let feed = debug_live_probe().and_then(|probe| probe.feed);
            seen.push(feed.and_then(|feed| feed.borrow().last_resize()));
        }
        seen
    }

    fn resize(&mut self, size: Size, insets: WindowInsets) {
        self.size = size;
        reprovide_metrics(WindowMetrics::new(size, 1.0, insets));
        self.root.set_insets(insets);
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }
}

fn rails(landscape: RailState, portrait: RailState) {
    workbench_prefs_handle().publish(WorkbenchPrefs {
        enabled: true,
        rail: RailMemory::new(landscape, portrait),
    });
}

const LANDSCAPE_WIDE: Size = Size::new(951.0, 669.0);
const PORTRAIT_NARROW: Size = Size::new(669.0, 951.0);
/// The Full band in portrait: the only portrait window with a rail.
const PORTRAIT_FULL: Size = Size::new(840.0, 1180.0);
/// Expanded: a 572 pt stage, Strip: 844.
const CROSSING: Size = Size::new(900.0, 700.0);

#[test]
fn the_stage_derives_its_class_and_band_from_its_own_width() {
    let window = metrics_at(LANDSCAPE_WIDE.width, LANDSCAPE_WIDE.height);
    let frame = Responsive::of(Some(window));
    assert_eq!(
        (frame.class, frame.band),
        (SizeClass::Tablet, WidthBand::Full)
    );
    let stage = Responsive::of(Some(stage_metrics(window, RailState::Expanded)));
    assert_eq!(
        (stage.class, stage.band),
        (SizeClass::Tablet, WidthBand::Collapsed),
        "951 less strip and navigator is 623"
    );
    let strip = Responsive::of(Some(stage_metrics(window, RailState::Strip)));
    assert_eq!(strip.band, WidthBand::Full, "895 wide");
}

#[test]
fn a_wide_window_with_the_rail_open_gives_sessions_the_stage_s_layout() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    assert!(h.shown(STRIP_LABEL) && h.shown(NAVIGATOR_LABEL));
    assert!(h.stage_is_tablet(), "623 pt is still a tablet stage");

    h.resize(CROSSING, WindowInsets::default());
    assert!(
        !h.stage_is_tablet(),
        "the 900 pt window is a tablet, its 572 pt stage takes the phone layout"
    );
}

#[test]
fn a_portrait_window_with_the_rail_open_keeps_the_frame_and_the_compact_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PORTRAIT_NARROW);
    assert!(!h.shown(STRIP_LABEL), "the Collapsed band has no rail");
    assert!(h.stage_is_tablet(), "the whole 669 pt width is the stage");

    h.resize(PORTRAIT_FULL, WindowInsets::default());
    rails(RailState::Hidden, RailState::Expanded);
    h.pump_for(Duration::from_millis(200));
    assert!(
        h.shown(STRIP_LABEL) && h.shown(NAVIGATOR_LABEL),
        "the frame stays mounted: {:?}",
        h.labels()
    );
    assert!(!h.stage_is_tablet(), "512 pt of stage reads as a phone");

    rails(RailState::Hidden, RailState::Strip);
    h.pump_for(Duration::from_millis(200));
    assert!(h.stage_is_tablet(), "784 pt of stage reads as a tablet");
}

#[test]
fn a_rail_toggle_across_the_line_swaps_no_arrangement_and_leaves_a_live_terminal_alone() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(CROSSING);
    assert!(!h.stage_is_tablet());
    let first = h.open_terminal();
    let emulator = debug_live_probe().expect("a live session").emulator;
    let counts = live_counts_for_tests();
    let outer = app_nav().outer_generation_for_tests();
    let ui = WorkbenchUi::ensure();

    for (landscape, wide) in [(RailState::Strip, true), (RailState::Expanded, false)] {
        rails(landscape, RailState::Hidden);
        h.pump_for(Duration::from_millis(300));
        let stage = Responsive::of(Some(stage_metrics(
            metrics_at(CROSSING.width, CROSSING.height),
            landscape,
        )));
        assert_eq!(stage.is_tablet(), wide, "the stage crossed the line");
        assert!(h.shown(STRIP_LABEL), "the frame stays mounted");
        assert_eq!(app_nav().outer_generation_for_tests(), outer, "no outer op");
        assert_eq!(live_counts_for_tests(), counts, "no feed opened or closed");
        let now = debug_controller().expect("the terminal stayed");
        assert!(Arc::ptr_eq(&first, &now), "the same terminal controller");
        assert!(
            Rc::ptr_eq(&emulator, &debug_live_probe().expect("still live").emulator),
            "the same live session"
        );
        assert!(ui.take_reopen_as_sheet().is_none(), "no sheet was queued");
    }

    app_nav().pop();
    h.settle();
    rails(RailState::Strip, RailState::Hidden);
    h.pump_for(Duration::from_millis(200));
    assert!(h.stage_is_tablet(), "the page below follows the stage too");
    rails(RailState::Expanded, RailState::Hidden);
    h.pump_for(Duration::from_millis(200));
    assert!(!h.stage_is_tablet());
    assert_eq!(app_nav().outer_generation_for_tests(), outer);
}

fn corner(top_left: f64, top_right: f64) -> WindowInsets {
    let at = |height: f64| CornerInset::new(72.0, height);
    WindowInsets::default().with_corner_insets(CornerInsets::new(
        at(top_left),
        at(top_right),
        CornerInset::ZERO,
        CornerInset::ZERO,
    ))
}

#[test]
fn the_stage_starts_below_the_top_trailing_corner() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    let stage_x = 56.0 + 272.0;
    let flush = h.stage_top(stage_x);

    h.resize(LANDSCAPE_WIDE, corner(0.0, 30.0));
    assert!(h.stage_is_tablet());
    assert_eq!(h.stage_top(stage_x), flush + 30.0);

    h.resize(LANDSCAPE_WIDE, corner(40.0, 0.0));
    assert_eq!(
        h.stage_top(stage_x),
        flush,
        "the strip clears the leading corner, so the stage does not"
    );
}

#[test]
fn a_hidden_rail_leaves_the_leading_corner_to_the_stage() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    rails(RailState::Hidden, RailState::Hidden);
    h.pump_for(Duration::from_millis(200));
    let flush = h.stage_top(0.0);

    h.resize(LANDSCAPE_WIDE, corner(40.0, 30.0));
    assert_eq!(h.stage_top(0.0), flush + 40.0);
}

#[test]
fn a_rail_toggle_animates_the_columns_and_resizes_a_live_terminal_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    let first = h.open_terminal();
    let emulator = debug_live_probe().expect("a live session").emulator;
    h.animate(5);
    let before = h.animate(1).pop().flatten().expect("a first resize");

    rails(RailState::Strip, RailState::Hidden);
    let seen = h.animate(150);
    let mut changes = vec![before];
    for size in seen.into_iter().flatten() {
        if changes.last() != Some(&size) {
            changes.push(size);
        }
    }
    assert_eq!(
        changes.len(),
        2,
        "one resize, not one per frame of the glide: {changes:?}"
    );
    assert_ne!(changes[1], before, "and it is the new grid");
    assert!(Arc::ptr_eq(&first, &debug_controller().expect("kept")));
    assert!(Rc::ptr_eq(
        &emulator,
        &debug_live_probe().expect("still live").emulator
    ));
}

#[test]
fn the_rail_button_opens_the_drawer_and_a_scrim_tap_closes_it_over_a_live_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PORTRAIT_NARROW);
    h.open_terminal();
    let ui = WorkbenchUi::ensure();
    let button = node_center_by_label(&h.root, muxr::workbench::stage::tab_bar::SHOW_RAIL_LABEL)
        .expect("the rail button");
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Down, button));
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Up, button));
    h.pump_for(Duration::from_millis(300));
    assert!(
        ui.overlay_open.get_untracked(),
        "the button opens the drawer"
    );
    assert!(h.shown(NAVIGATOR_LABEL), "{:?}", h.labels());

    let pane = Point::new(600.0, 500.0);
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Down, pane));
    h.root.event(&mut h.state, &pointer(PointerPhase::Up, pane));
    h.pump_for(Duration::from_millis(300));
    assert!(!ui.overlay_open.get_untracked(), "the scrim tap closes it");
}
