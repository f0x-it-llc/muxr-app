//! The workbench stage's pages lay out for the stage, not the window: the window's size less the
//! columns beside it and the safe area the frame consumed.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::authoring::Role;
use frust::{AnyView, Component, GetUntracked, Set, spawn_local};
use frust_core::{
    CornerInset, CornerInsets, PointerPhase, RenderRoot, WindowEdgeInsets, WindowInsets,
    WindowMetrics,
};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::CAP_HOST_VITALS;
use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::settings::domain::entities::{RailMemory, RailState, WorkbenchPrefs};
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::di::live_counts_for_tests;
use muxr::features::terminal::domain::entities::PaneEntry;
use muxr::features::terminal::presentation::pages::{
    debug_controller, debug_live_probe, debug_page_metrics,
};
use muxr::features::terminal::presentation::workbench_keybar::BAR_HEIGHT;
use muxr::responsive::{Responsive, SizeClass, WidthBand};
use muxr::routes::app_nav;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::workbench::session_info::{InfoAnchor, SESSION_INFO_LABEL};
use muxr::workbench::shell::{SIDEBAR_LABEL, WorkbenchUi};
use muxr::workbench::state::stage_metrics;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, SETTLE_MS, frame_at_sized, metrics_at, ms, node_center_by_label, node_labels,
    pointer, reprovide_metrics, serial, set_workbench, setup,
};

const DEADLINE: Duration = Duration::from_secs(5);
/// A map zoom button; the Compact page has none.
const MAP_ONLY: &str = "Zoom in";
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
        self.shown(MAP_ONLY)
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
        ..WorkbenchPrefs::default()
    });
}

const LANDSCAPE_WIDE: Size = Size::new(951.0, 669.0);
const PORTRAIT_NARROW: Size = Size::new(669.0, 951.0);
/// The Full band in portrait: the only portrait window with a rail.
const PORTRAIT_FULL: Size = Size::new(840.0, 1180.0);
/// Docked: a 596 pt stage, under the tablet line; not docked: 844.
const CROSSING: Size = Size::new(844.0, 700.0);

#[test]
fn the_stage_derives_its_class_and_band_from_its_own_width() {
    let window = metrics_at(LANDSCAPE_WIDE.width, LANDSCAPE_WIDE.height);
    let frame = Responsive::of(Some(window));
    assert_eq!(
        (frame.class, frame.band),
        (SizeClass::Tablet, WidthBand::Full)
    );
    let stage = Responsive::of(Some(stage_metrics(window, RailState::Shown)));
    assert_eq!(
        (stage.class, stage.band),
        (SizeClass::Tablet, WidthBand::Collapsed),
        "951 less the sidebar is 703"
    );
    let hidden = Responsive::of(Some(stage_metrics(window, RailState::Hidden)));
    assert_eq!(hidden.band, WidthBand::Full, "951 wide");
}

#[test]
fn the_map_monitor_and_settings_keep_the_users_rail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    grant_pro(&mut h);
    give_host_vitals();
    for (rail, docked) in [(RailState::Shown, true), (RailState::Hidden, false)] {
        rails(rail, rail);
        for route in ["/sessions", "/monitor", "/settings"] {
            app_nav().switch_leaf(route);
            h.settle();
            h.pump_for(Duration::from_millis(400));
            assert_eq!(h.shown(SIDEBAR_LABEL), docked, "{route} {rail:?}");
            let stored = workbench_prefs_handle().get_untracked().rail;
            assert_eq!(stored, RailMemory::new(rail, rail), "{route}");
        }
    }
}

#[test]
fn the_stage_is_the_window_less_a_docked_sidebar_in_both_orientations() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    h.open_terminal();
    let cases = [
        (LANDSCAPE_WIDE, RailState::Shown, 703.0),
        (LANDSCAPE_WIDE, RailState::Hidden, 951.0),
        (PORTRAIT_FULL, RailState::Shown, 840.0),
        (PORTRAIT_FULL, RailState::Hidden, 840.0),
    ];
    for (size, rail, width) in cases {
        h.resize(size, WindowInsets::default());
        rails(rail, rail);
        h.pump_for(Duration::from_millis(400));
        let page = debug_page_metrics().expect("the page built").size;
        assert_eq!(
            (page.width, page.height),
            (width, size.height - 44.0),
            "{size:?} {rail:?}"
        );
    }
}

#[test]
fn only_the_home_inset_lies_beneath_the_key_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    h.open_terminal();
    for home in [0.0, 20.0] {
        let insets = WindowInsets::new(
            WindowEdgeInsets::new(0.0, 0.0, 0.0, home),
            WindowEdgeInsets::ZERO,
        );
        h.resize(LANDSCAPE_WIDE, insets);
        h.pump_for(Duration::from_millis(400));
        let page = debug_page_metrics().expect("the page built").size;
        assert_eq!(page.height, LANDSCAPE_WIDE.height - home - 44.0, "{home}");
        let key = node_center_by_label(&h.root, "Escape").expect("the key bar");
        let middle = LANDSCAPE_WIDE.height - home - BAR_HEIGHT / 2.0;
        assert!(
            (key.y - middle).abs() < 1.0,
            "{home}: {} vs {middle}",
            key.y
        );
    }
}

#[test]
fn the_terminal_only_view_takes_the_whole_window_in_both_orientations() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    h.open_terminal();
    for size in [LANDSCAPE_WIDE, PORTRAIT_FULL] {
        h.resize(size, WindowInsets::default());
        WorkbenchUi::ensure().focused.set(true);
        h.pump_for(Duration::from_millis(400));
        let page = debug_page_metrics().expect("the page built").size;
        assert_eq!(
            (page.width, page.height),
            (size.width, size.height),
            "{size:?}"
        );
        WorkbenchUi::ensure().focused.set(false);
        h.pump_for(Duration::from_millis(400));
        let page = debug_page_metrics().expect("the page built").size;
        assert_eq!(
            page.height,
            size.height - 44.0,
            "{size:?}: the tab bar is back"
        );
    }
}

#[test]
fn the_stage_keeps_its_width_under_the_session_info_popover() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    h.open_terminal();
    h.pump_for(Duration::from_millis(400));
    let before = debug_page_metrics().expect("the page built").size;

    WorkbenchUi::ensure().open_session_info("zellij:dev".to_string(), InfoAnchor::Corner);
    h.pump_until("the popover", |h| h.shown(SESSION_INFO_LABEL));
    h.pump_for(Duration::from_millis(400));

    let under = debug_page_metrics().expect("the page built").size;
    assert_eq!(under, before);
}

#[test]
fn the_page_bar_toggle_on_settings_folds_the_docked_sidebar_and_brings_it_back() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(Size::new(1194.0, 834.0));
    h.push("/settings/app");
    h.pump_for(Duration::from_millis(400));
    assert!(h.shown(SIDEBAR_LABEL));
    let tap_button = |h: &mut Harness, label: &str| {
        let at = node_center_by_label(&h.root, label)
            .unwrap_or_else(|| panic!("no {label:?}: {:?}", h.labels()));
        h.root.event(&mut h.state, &pointer(PointerPhase::Down, at));
        h.root.event(&mut h.state, &pointer(PointerPhase::Up, at));
        h.pump_for(Duration::from_millis(500));
    };

    tap_button(&mut h, "Hide sidebar");
    assert!(!h.shown(SIDEBAR_LABEL), "folded");
    let landscape = workbench_prefs_handle().get_untracked().rail.landscape;
    assert_eq!(landscape, RailState::Hidden);

    tap_button(&mut h, "Show sidebar");
    assert!(h.shown(SIDEBAR_LABEL), "the sidebar came out");
}

#[test]
fn a_portrait_window_keeps_the_whole_width_for_the_map() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PORTRAIT_NARROW);
    assert!(!h.shown(SIDEBAR_LABEL), "the Collapsed band has no rail");
    assert!(h.stage_is_tablet(), "the whole 669 pt width is the stage");

    h.resize(PORTRAIT_FULL, WindowInsets::default());
    rails(RailState::Shown, RailState::Shown);
    h.pump_for(Duration::from_millis(200));
    assert!(!h.shown(SIDEBAR_LABEL), "{:?}", h.labels());
    assert!(h.stage_is_tablet(), "840 pt of stage reads as a tablet");
}

#[test]
fn a_rail_toggle_across_the_line_swaps_no_arrangement_and_leaves_a_live_terminal_alone() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(CROSSING);
    assert!(
        !h.stage_is_tablet(),
        "the map shares the window with the sidebar"
    );
    let first = h.open_terminal();
    let emulator = debug_live_probe().expect("a live session").emulator;
    let counts = live_counts_for_tests();
    let outer = app_nav().outer_generation_for_tests();
    let ui = WorkbenchUi::ensure();

    for (landscape, wide) in [(RailState::Hidden, true), (RailState::Shown, false)] {
        rails(landscape, RailState::Hidden);
        h.pump_for(Duration::from_millis(300));
        let stage = Responsive::of(Some(stage_metrics(
            metrics_at(CROSSING.width, CROSSING.height),
            landscape,
        )));
        assert_eq!(stage.is_tablet(), wide, "the stage crossed the line");
        assert_eq!(h.shown(SIDEBAR_LABEL), !wide, "the frame stays mounted");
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
    rails(RailState::Hidden, RailState::Hidden);
    h.pump_for(Duration::from_millis(200));
    assert!(h.stage_is_tablet());
    rails(RailState::Shown, RailState::Hidden);
    h.pump_for(Duration::from_millis(200));
    assert!(
        !h.stage_is_tablet(),
        "the page below keeps the docked sidebar"
    );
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
    // Tall enough that the page under the page bar still reads as a tablet below a corner.
    let window = Size::new(LANDSCAPE_WIDE.width, 700.0);
    let mut h = Harness::on_sessions(window);
    let stage_x = 248.0;
    let flush = h.stage_top(stage_x);

    h.resize(window, corner(0.0, 30.0));
    assert!(h.stage_is_tablet());
    assert_eq!(h.stage_top(stage_x), flush + 30.0);

    h.resize(window, corner(40.0, 0.0));
    assert_eq!(
        h.stage_top(stage_x),
        flush,
        "the sidebar clears the leading corner, so the stage does not"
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

    rails(RailState::Hidden, RailState::Hidden);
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
    let button = node_center_by_label(&h.root, muxr::workbench::stage::tab_bar::SHOW_SIDEBAR_LABEL)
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
    assert!(h.shown(SIDEBAR_LABEL), "{:?}", h.labels());

    let pane = Point::new(600.0, 500.0);
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Down, pane));
    h.root.event(&mut h.state, &pointer(PointerPhase::Up, pane));
    h.pump_for(Duration::from_millis(300));
    assert!(!ui.overlay_open.get_untracked(), "the scrim tap closes it");
}

/// Two tiled panes that fill the live grid, the first focused.
fn seed_two(h: &mut Harness) {
    let controller = debug_controller().expect("a terminal");
    let geo = debug_live_probe()
        .and_then(|probe| probe.selection.metrics())
        .expect("the grid has laid out");
    let (cols, rows) = (u32::from(geo.cols), u32::from(geo.rows));
    let mut tabs = controller.tabs.get_untracked();
    let tab = tabs.iter_mut().find(|tab| tab.active).expect("a tab");
    let base: PaneEntry = tab.panes[0].clone();
    let left = cols / 2;
    tab.panes = [(0, left), (left, cols - left)]
        .iter()
        .enumerate()
        .map(|(at, &(x, width))| PaneEntry {
            id: 40 + at as u32,
            x,
            y: 0,
            rows,
            cols: width,
            focused: at == 0,
            floating: false,
            ..base.clone()
        })
        .collect();
    controller.tabs.set(tabs);
    h.settle();
}

fn grid_origin(h: &Harness) -> Point {
    let semantics = h.root.semantics();
    let (_, node) = semantics
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Terminal)
        .expect("the grid's node");
    let bounds = node.bounds().expect("bounds");
    Point::new(bounds.x0, bounds.y0)
}

/// Down, then enough frames past the long-press threshold for a hold to fire.
fn hold(h: &mut Harness, at: Point) {
    h.root.event(&mut h.state, &pointer(PointerPhase::Down, at));
    for _ in 0..3 {
        h.clock += 300.0;
        h.frame_now();
    }
}

#[test]
fn the_edge_zone_does_not_start_a_terminal_selection() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    rails(RailState::Hidden, RailState::Hidden);
    h.pump_for(Duration::from_millis(300));
    h.open_terminal();
    h.pump_for(Duration::from_millis(300));
    let selection = debug_live_probe().expect("live").selection;
    let probe = debug_live_probe().expect("live");
    probe
        .emulator
        .borrow_mut()
        .feed(b"\x1b[2J\x1b[Hcargo build release\r\n");
    h.settle();
    let origin = grid_origin(&h);
    let geo = selection.metrics().expect("laid out");
    let y = origin.y + geo.height * 0.5;
    let word = Point::new(origin.x + geo.width * 8.5, y);

    hold(&mut h, word);
    h.root.event(&mut h.state, &pointer(PointerPhase::Up, word));
    h.frame();
    assert!(selection.range().is_some(), "a hold off the edge selects");
    selection.clear();
    h.settle();
    assert!(!selection.is_active());

    hold(&mut h, Point::new(4.0, y));
    for x in [30.0, 120.0, 260.0] {
        h.root
            .event(&mut h.state, &pointer(PointerPhase::Move, Point::new(x, y)));
        h.clock += 16.0;
        h.frame_now();
    }
    assert!(!selection.is_active(), "the edge zone starts no selection");
    assert_eq!(selection.range(), None);
    h.root.event(
        &mut h.state,
        &pointer(PointerPhase::Up, Point::new(260.0, y)),
    );
}

#[test]
fn a_tap_that_closes_the_peek_is_not_a_focus_tap_for_the_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    rails(RailState::Hidden, RailState::Hidden);
    h.pump_for(Duration::from_millis(300));
    h.open_terminal();
    h.pump_for(Duration::from_millis(300));
    seed_two(&mut h);
    let geo = debug_live_probe()
        .and_then(|probe| probe.selection.metrics())
        .expect("laid out");
    let origin = grid_origin(&h);
    let right = Point::new(
        origin.x + geo.width * (f64::from(geo.cols) * 0.75),
        origin.y + geo.height * (f64::from(geo.rows) * 0.5),
    );
    let ui = WorkbenchUi::ensure();

    ui.open_overlay();
    h.pump_for(Duration::from_millis(300));
    assert!(ui.overlay_open.get_untracked());
    clear_verb_log_for_tests();
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Down, right));
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Up, right));
    h.pump_for(Duration::from_millis(600));
    assert!(!ui.overlay_open.get_untracked(), "the tap closed the peek");
    let log = verb_log_for_tests();
    assert!(
        !log.iter().any(|verb| verb.starts_with("focus_pane:")),
        "no focus tap reached the terminal: {log:?}"
    );

    h.root
        .event(&mut h.state, &pointer(PointerPhase::Down, right));
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Up, right));
    h.pump_until("the next tap focusing the pane", |_| {
        verb_log_for_tests()
            .iter()
            .any(|verb| verb == "focus_pane:41")
    });
}

fn grant_pro(h: &mut Harness) {
    mock_entitlement()
        .expect("mock entitlement")
        .set_entitlement(Entitlement::Pro);
    let pro = expect_pro_controller();
    let refreshing = Arc::clone(&pro);
    spawn_local(async move { refreshing.refresh().await });
    h.pump_until("Pro", |_| pro.is_pro_untracked());
}

fn give_host_vitals() {
    let connection = expect_connection_controller();
    let mut info = connection
        .server_info
        .get_untracked()
        .expect("a connected server reports its info");
    info.capabilities = BTreeSet::from([CAP_HOST_VITALS.to_string()]);
    connection.server_info.set(Some(info));
}

/// Opens `route` on a 596 pt stage (a 900 pt window with the sidebar expanded), which reads as
/// a phone by its own size, and returns the harness with Pro and host vitals in place.
fn narrow_stage_at(route: &str) -> Harness {
    let mut h = Harness::on_sessions(CROSSING);
    grant_pro(&mut h);
    give_host_vitals();
    h.push(route);
    h.pump_for(Duration::from_millis(300));
    h
}

#[test]
fn a_narrow_stage_still_hosts_the_monitor_stage_page() {
    let _g = serial();
    let _ambient = setup();
    let h = narrow_stage_at("/monitor");
    assert!(
        h.shown("60s") && h.shown("5m") && h.shown("pause"),
        "the page bar's controls, not the phone overview: {:?}",
        h.labels()
    );
    assert_eq!(
        app_nav().inner_stack_for_tests(),
        vec!["/sessions", "/monitor"]
    );
}

#[test]
fn settings_on_a_narrow_stage_lists_its_sections() {
    let _g = serial();
    let _ambient = setup();
    let h = narrow_stage_at("/settings");
    assert!(
        h.shown("terminal") && h.shown("appearance") && h.shown("lock & disconnect"),
        "the stage's section list: {:?}",
        h.labels()
    );
}

#[test]
fn a_narrow_stage_hosts_the_workbench_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = narrow_stage_at("/sessions");
    let _ = h.open_terminal();
    assert!(
        h.shown("Escape") && h.shown("Session and pane actions"),
        "the stage's key bar and pane menu: {:?}",
        h.labels()
    );
}

#[test]
fn a_pages_area_is_the_stage_less_the_44_pt_page_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE_WIDE);
    grant_pro(&mut h);
    give_host_vitals();
    // The vertical centre of what tops each page once it starts at y = 44: the first region's
    // title (14 pt tall, under the canvas margin and its own padding), the monitor's status row
    // (32 pt tall) and the settings section list's first caption.
    let tops = [
        ("/sessions", "mock.example \u{b7} live", 44.0 + 48.0 + 7.0),
        ("/monitor", "live \u{b7}", 44.0 + 16.0),
        ("/settings/app", "app", 44.0 + 10.0 + 18.0),
    ];
    for (route, mark, expected) in tops {
        app_nav().switch_leaf(route);
        h.settle();
        h.pump_for(Duration::from_millis(400));
        let nodes = h.root.semantics().nodes;
        let bounds = |wanted: &str| {
            nodes
                .iter()
                .find(|(_, node)| {
                    [node.label(), node.value()]
                        .into_iter()
                        .flatten()
                        .any(|text| text.starts_with(wanted))
                })
                .and_then(|(_, node)| node.bounds())
                .unwrap_or_else(|| panic!("{route}: no {wanted:?}: {:?}", h.labels()))
        };
        let toggle = bounds("Hide sidebar");
        assert_eq!((toggle.y0, toggle.y1), (0.0, 44.0), "{route}: the bar");
        for gone in ["monitor", "settings"] {
            let read = nodes
                .iter()
                .any(|(_, node)| node.label() == Some(gone) || node.value() == Some(gone));
            assert!(!read, "{route}: no {gone:?} header");
        }
        let top = bounds(mark);
        let centre = (top.y0 + top.y1) / 2.0;
        assert!(
            (centre - expected).abs() < 1.0,
            "{route}: {mark} at {centre}, not {expected}"
        );
        // The map's hint line ends 8 pt above the page's bottom edge.
        if route == "/sessions" {
            let hint = bounds("tap a tab to open it");
            assert_eq!(hint.y1, LANDSCAPE_WIDE.height - 8.0, "{route}");
        }
    }
}
