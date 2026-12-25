//! The tablet workbench frame, mounted through the whole app: behind the preference on a tablet
//! window the shell swaps its bar, FAB and switcher stage for the frame; everywhere else the tree
//! is the one the shell always built.

use std::any::Any;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use frust::{AnyView, Component, GetUntracked, Update};
use frust_core::accesskit::{NodeId, Role};
use frust_core::{
    CornerInset, CornerInsets, PointerPhase, RenderRoot, WindowEdgeInsets, WindowInsets,
};
use frust_reactive::{ReactiveRuntime, TrackedScope};
use frust_text::TextContext;
use kurbo::{Point, Size};
use muxr::features::terminal::di::{TerminalCommand, run_terminal_command};
use muxr::features::terminal::presentation::pages::debug_page_metrics;
use std::time::{Duration, Instant};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::sessions::presentation::pages::{
    rain_overlay_builds_for_tests, set_loading_rain_for_tests,
};
use muxr::features::settings::domain::entities::WorkbenchPrefs;
use muxr::features::settings::domain::entities::{Orientation, RailMemory, RailState};
use muxr::routes::app_nav;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::workbench::shell::{SIDEBAR_LABEL, STRIP_LABEL, WorkbenchUi};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_at_sized, frame_sized, metrics_at, ms, node_centers_by_label, node_labels,
    node_roles, node_values, pointer, pump_frames, reprovide_metrics, serial, set_workbench,
    settle_sized, setup, tap,
};

const LANDSCAPE: Size = Size::new(1194.0, 834.0);
const PORTRAIT: Size = Size::new(834.0, 1194.0);
const PHONE: Size = Size::new(390.0, 844.0);
const LARGE_PORTRAIT: Size = Size::new(1032.0, 1376.0);

const FRAME_MS: f64 = 16.0;
const PARK_FRAME_CAP: usize = 600;

const DISCONNECT_TITLE: &str = "Disconnect from server?";
const SWITCHER_FAB_LABEL: &str = "Servers";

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
    clock: f64,
    scope: TrackedScope,
    size: Size,
}

impl Harness {
    fn on_sessions(size: Size, workbench: bool) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut harness = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state: MuxrApp.init(),
            tcx: TextContext::new(),
            clock: support::SETTLE_MS,
            scope: TrackedScope::new(),
            size,
        };
        reprovide_metrics(metrics_at(size.width, size.height));
        set_workbench(workbench);
        harness.frame();
        expect_connection_controller().connect(mock_target());
        harness.push("/sessions");
        harness.park();
        harness
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        )
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        )
    }

    fn push(&mut self, location: &str) {
        app_nav().push(location);
        self.settle();
    }

    fn resize(&mut self, size: Size) {
        self.size = size;
        reprovide_metrics(metrics_at(size.width, size.height));
    }

    fn requested_frame(&mut self) -> bool {
        self.clock += FRAME_MS;
        let (root, logic, state, scope) = (
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &self.scope,
        );
        scope.track(|| root.rebuild(logic, state));
        let tcx: &mut dyn Any = &mut self.tcx;
        self.root.layout_with_text(self.size, tcx);
        let outcome = self.root.paint(&mut RecScene::default(), ms(self.clock));
        let converging = outcome.needs_frame && !outcome.needs_frame_paced_only;
        converging || self.scope.is_dirty()
    }

    /// Runs the deferred tasks, then frames until nothing asks for another.
    fn settle_tasks(&mut self) {
        let runtime = ReactiveRuntime::get().expect("setup() initialises the runtime");
        for _ in 0..3 {
            runtime.pump_local();
            self.park();
        }
    }

    /// Whether the stage's fill starts at the window's left edge and spans all of it.
    fn stage_spans_window(&mut self) -> bool {
        let scene = self.timed_frame();
        let page = muxr::ui::palette::Palette::from_theme(&frust_glyph::baseline()).page;
        scene.fills.iter().any(|(origin, size, color)| {
            *color == page && origin.x.abs() < 0.5 && (size.width - self.size.width).abs() < 0.5
        })
    }

    fn park(&mut self) {
        for _ in 0..PARK_FRAME_CAP {
            if !self.requested_frame() {
                return;
            }
        }
        panic!("the app never stopped asking for frames ({PARK_FRAME_CAP} of them)");
    }

    fn labels(&self) -> Vec<String> {
        node_labels(&self.root)
    }

    fn has_label(&self, label: &str) -> bool {
        self.labels().iter().any(|l| l == label)
    }

    fn has_bar(&self) -> bool {
        node_roles(&self.root).contains(&Role::TitleBar)
    }

    fn node_id(&self, label: &str) -> Option<NodeId> {
        self.root
            .semantics()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some(label))
            .map(|(id, _)| id)
    }

    fn top_of(&self, label: &str) -> Option<f64> {
        self.root
            .semantics()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .map(|bounds| bounds.y0)
    }

    fn columns(&self) -> (Option<NodeId>, Option<NodeId>) {
        (self.node_id(STRIP_LABEL), self.node_id(SIDEBAR_LABEL))
    }

    /// One frame on the animation clock.
    fn timed_frame(&mut self) -> RecScene {
        self.clock += FRAME_MS;
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
            ms(self.clock),
        )
    }

    /// The extents of the strip and sidebar columns, read off their painted fills.
    fn widths(&mut self) -> (f64, f64) {
        let scene = self.timed_frame();
        let surface = muxr::ui::palette::Palette::from_theme(&frust_glyph::baseline()).surface;
        let column = |x: f64| {
            scene
                .fills
                .iter()
                .find(|(origin, size, color)| {
                    *color == surface
                        && (origin.x - x).abs() < 0.5
                        && origin.y < 50.0
                        && size.height > 400.0
                })
                .map_or(0.0, |(_, size, _)| size.width)
        };
        let strip = column(0.0);
        (strip, column(strip))
    }

    fn event(&mut self, phase: PointerPhase, at: Point) {
        self.root.event(&mut self.state, &pointer(phase, at));
    }

    /// Frames until nothing asks for another, then reads the overlay's state.
    fn overlay_open(&mut self) -> bool {
        self.park();
        WorkbenchUi::ensure().overlay_open.get_untracked()
    }

    /// Mounts the mock terminal on the stage; its feed keeps asking for frames, so this pumps by
    /// time instead of parking.
    fn attach_terminal(&mut self) {
        app_nav().push("/terminal?session=zellij:dev");
        self.settle();
        self.pump_until("the tab bar", |h| h.has_label("Go to session, tab or pane"));
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {:?}",
                self.labels()
            );
            self.pump_for(Duration::from_millis(20));
        }
    }

    fn pump_for(&mut self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            pump_frames(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
                1,
            );
            self.clock += FRAME_MS;
        }
        self.settle();
    }

    fn tap_label(&mut self, label: &str) {
        let at = *node_centers_by_label(&self.root, label)
            .first()
            .unwrap_or_else(|| panic!("nothing labelled {label}: {:?}", self.labels()));
        tap(&mut self.root, &mut self.state, at);
        self.pump_for(Duration::from_millis(400));
    }

    fn outer_generation(&self) -> u64 {
        self.state.nav.controller().route_generation()
    }

    /// Labels and roles in pass order: what assistive technology reads of the tree.
    fn tree(&self) -> (Vec<String>, Vec<Role>) {
        (self.labels(), node_roles(&self.root))
    }
}

fn assert_workbench(h: &Harness) {
    assert!(h.has_label(STRIP_LABEL), "the strip: {:?}", h.labels());
    assert!(h.has_label(SIDEBAR_LABEL), "the sidebar: {:?}", h.labels());
    assert_frameless(h);
}

/// The frame outside session mode: the strip alone, no sidebar column.
fn assert_strip_alone(h: &Harness) {
    assert!(h.has_label(STRIP_LABEL), "the strip: {:?}", h.labels());
    assert!(
        !h.has_label(SIDEBAR_LABEL),
        "no sidebar column outside a session: {:?}",
        h.labels()
    );
    assert_frameless(h);
}

fn assert_frameless(h: &Harness) {
    assert!(!h.has_bar(), "no app bar: {:?}", node_roles(&h.root));
    assert!(
        !h.has_label(SWITCHER_FAB_LABEL),
        "no switcher FAB: {:?}",
        h.labels()
    );
}

fn assert_shell_tree(h: &Harness) {
    assert!(h.has_bar(), "the app bar: {:?}", node_roles(&h.root));
    let phone = h.size.width <= PHONE.width;
    let title = support::server_title("mock.example");
    assert_eq!(
        (h.has_label(SWITCHER_FAB_LABEL), h.has_label(&title)),
        (!phone, phone),
        "the switcher FAB on a tablet, the server title on a phone: {:?}",
        h.labels()
    );
    assert!(
        !h.has_label(STRIP_LABEL) && !h.has_label(SIDEBAR_LABEL),
        "no workbench column: {:?}",
        h.labels()
    );
}

#[test]
fn a_landscape_tablet_with_the_preference_mounts_both_columns_and_no_bar_or_fab() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    assert_strip_alone(&h);

    h.attach_terminal();
    assert_workbench(&h);
    // The sidebar replaced the navigator: no tab tree, filter field or vitals footer.
    let fields = node_roles(&h.root)
        .iter()
        .filter(|role| **role == Role::TextInput)
        .count();
    assert_eq!(fields, 0, "no filter field");
    for gone in [
        "Navigator",
        "Filter sessions, tabs and panes",
        "Server vitals, open monitor",
        "+ new tab",
        "dev actions",
    ] {
        assert!(!h.has_label(gone), "{gone}: {:?}", h.labels());
    }
}

#[test]
fn a_portrait_tablet_with_the_preference_drops_the_bar_and_fab_and_lays_out_no_column() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::on_sessions(PORTRAIT, true);
    assert_frameless(&h);
    assert_eq!(
        h.columns(),
        (None, None),
        "the Collapsed band has no rail column: {:?}",
        h.labels()
    );
}

#[test]
fn navigating_the_stage_keeps_both_columns_and_never_touches_the_outer_navigator() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    let strip = h.columns().0;
    assert!(strip.is_some(), "{:?}", h.labels());
    let generation = h.outer_generation();
    let depth = h.state.nav.controller().depth();

    for location in ["/terminal?session=s-1", "/monitor", "/settings"] {
        h.push(location);
        let columns = h.columns();
        assert_eq!(columns.0, strip, "{location}: the same strip stays mounted");
        if location.starts_with("/terminal") {
            assert!(columns.1.is_some(), "{location}: {:?}", h.labels());
        } else {
            assert_eq!(columns.1, None, "{location}: the strip alone");
        }
        assert_frameless(&h);
        assert_eq!(
            h.outer_generation(),
            generation,
            "{location}: no outer-navigator op"
        );
        assert_eq!(h.state.nav.controller().depth(), depth);
    }
}

#[test]
fn the_strip_starts_below_the_top_leading_window_control() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    h.attach_terminal();
    let control = CornerInset::new(72.0, 30.0);
    h.root.set_insets(
        WindowInsets::default().with_corner_insets(CornerInsets::new(
            control,
            CornerInset::ZERO,
            CornerInset::ZERO,
            CornerInset::ZERO,
        )),
    );
    h.park();

    assert_eq!(h.top_of(STRIP_LABEL), Some(control.height));
    assert_eq!(h.top_of(SIDEBAR_LABEL), Some(0.0));
}

#[test]
fn a_full_band_portrait_window_follows_the_portrait_rail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LARGE_PORTRAIT, true);
    assert_frameless(&h);
    assert_eq!(h.columns(), (None, None), "portrait starts hidden");

    workbench_prefs_handle().publish(WorkbenchPrefs {
        enabled: true,
        rail: RailMemory::new(RailState::Expanded, RailState::Strip),
        ..WorkbenchPrefs::default()
    });
    h.park();
    assert!(h.has_label(STRIP_LABEL), "{:?}", h.labels());
    assert!(!h.has_label(SIDEBAR_LABEL), "{:?}", h.labels());
}

#[test]
fn a_landscape_tablet_without_the_preference_keeps_the_bar_and_the_fab() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::on_sessions(LANDSCAPE, false);
    assert_shell_tree(&h);
}

#[test]
fn a_phone_window_ignores_the_preference() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PHONE, true);
    assert_shell_tree(&h);
    let with_preference = h.tree();

    set_workbench(false);
    h.park();
    assert_eq!(
        h.tree(),
        with_preference,
        "the phone tree is the same with the preference on or off"
    );
}

#[test]
fn shrinking_to_a_phone_swaps_back_to_the_shell_tree_within_three_frames() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    assert_strip_alone(&h);

    h.resize(PHONE);
    for _ in 0..3 {
        h.frame();
    }
    assert_shell_tree(&h);
}

#[test]
fn switching_the_preference_on_swaps_the_frame_in_place() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, false);
    assert_shell_tree(&h);

    set_workbench(true);
    h.park();
    assert_strip_alone(&h);
}

#[test]
fn back_on_sessions_still_asks_to_disconnect() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    let depth = h.state.nav.controller().depth();

    frust::push_back_press();
    h.settle();
    h.park();

    assert!(
        node_values(&h.root).iter().any(|v| v == DISCONNECT_TITLE),
        "the disconnect confirmation: {:?}",
        node_values(&h.root)
    );
    assert_eq!(h.state.nav.controller().depth(), depth, "nothing popped");
    assert!(expect_connection_controller().connected.get_untracked());
}

fn rails(landscape: RailState, portrait: RailState) {
    workbench_prefs_handle().publish(WorkbenchPrefs {
        enabled: true,
        rail: RailMemory::new(landscape, portrait),
        ..WorkbenchPrefs::default()
    });
}

#[test]
fn the_columns_glide_to_their_widths_and_a_reduced_motion_theme_snaps() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    for _ in 0..90 {
        h.timed_frame();
    }
    assert_eq!(
        h.widths(),
        (56.0, 0.0),
        "the remembered Expanded rail shows the strip alone on the map"
    );

    h.attach_terminal();
    for _ in 0..90 {
        h.timed_frame();
    }
    assert_eq!(h.widths(), (56.0, 248.0));

    rails(RailState::Strip, RailState::Hidden);
    let mut seen = Vec::new();
    for _ in 0..90 {
        seen.push(h.widths().1);
    }
    assert!(
        seen.iter().any(|w| *w > 0.0 && *w < 248.0),
        "the sidebar column passed through widths in between: {seen:?}"
    );
    assert_eq!(h.widths(), (56.0, 0.0), "and landed");

    let mut reduced = frust_glyph::baseline();
    reduced.motion.reduce_motion = true;
    h.root.set_theme(Box::new(reduced));
    h.timed_frame();
    rails(RailState::Hidden, RailState::Hidden);
    h.timed_frame();
    h.timed_frame();
    assert_eq!(h.widths(), (0.0, 0.0), "reduce_motion snaps");
}

#[test]
fn the_tab_bar_rail_button_acts_on_the_portrait_rail_in_portrait() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LARGE_PORTRAIT, true);
    rails(RailState::Strip, RailState::Hidden);
    h.park();
    h.attach_terminal();

    h.tap_label("Show sidebar");
    let memory = workbench_prefs_handle().get_untracked().rail;
    assert_eq!(memory.get(Orientation::Portrait), RailState::Expanded);
    assert_eq!(memory.get(Orientation::Landscape), RailState::Strip);

    h.tap_label("Hide sidebar");
    let memory = workbench_prefs_handle().get_untracked().rail;
    assert_eq!(memory.get(Orientation::Portrait), RailState::Strip);
    assert_eq!(memory.get(Orientation::Landscape), RailState::Strip);
}

#[test]
fn rotation_restores_the_remembered_state_of_each_orientation() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    rails(RailState::Strip, RailState::Expanded);
    h.attach_terminal();
    assert!(h.has_label(STRIP_LABEL) && !h.has_label(SIDEBAR_LABEL));

    h.resize(LARGE_PORTRAIT);
    h.park();
    assert!(h.has_label(STRIP_LABEL) && h.has_label(SIDEBAR_LABEL));

    h.resize(LANDSCAPE);
    h.park();
    assert!(h.has_label(STRIP_LABEL) && !h.has_label(SIDEBAR_LABEL));

    h.resize(LARGE_PORTRAIT);
    h.park();
    h.push("/sessions");
    h.park();
    assert!(
        h.has_label(STRIP_LABEL) && !h.has_label(SIDEBAR_LABEL),
        "the remembered Expanded portrait rail shows the strip alone on the map: {:?}",
        h.labels()
    );
}

#[test]
fn the_peek_follows_the_finger_overlays_the_stage_and_settles_on_release() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    rails(RailState::Hidden, RailState::Hidden);
    h.park();
    assert_eq!(h.columns(), (None, None));
    let ui = WorkbenchUi::ensure();

    h.event(PointerPhase::Down, Point::new(4.0, 400.0));
    h.event(PointerPhase::Move, Point::new(30.0, 400.0));
    h.event(PointerPhase::Move, Point::new(140.0, 400.0));
    h.park();
    let progress = ui.overlay_progress.get_untracked().expect("a drag");
    assert!(
        (progress - 136.0 / 304.0).abs() < 0.02,
        "the peek is where the finger is: {progress}"
    );
    assert!(h.has_label(SIDEBAR_LABEL), "{:?}", h.labels());

    h.event(PointerPhase::Up, Point::new(300.0, 400.0));
    assert!(h.overlay_open(), "past halfway settles open");
    assert_eq!(ui.overlay_progress.get_untracked(), None);
    assert!(h.has_label(SIDEBAR_LABEL) && h.has_label(STRIP_LABEL));
    assert!(
        h.stage_spans_window(),
        "the stage keeps the whole window: the peek overlays it"
    );

    h.event(PointerPhase::Down, Point::new(900.0, 400.0));
    h.event(PointerPhase::Up, Point::new(900.0, 400.0));
    assert!(!h.overlay_open(), "a tap in the stage hides it");
    assert!(!h.has_label(SIDEBAR_LABEL));

    h.event(PointerPhase::Down, Point::new(4.0, 400.0));
    h.event(PointerPhase::Move, Point::new(30.0, 400.0));
    h.event(PointerPhase::Move, Point::new(60.0, 400.0));
    h.event(PointerPhase::Up, Point::new(60.0, 400.0));
    assert!(!h.overlay_open(), "short of halfway settles closed");
}

#[test]
fn the_drawer_closes_on_the_scrim_on_a_swipe_back_and_on_back() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PORTRAIT, true);
    let ui = WorkbenchUi::ensure();
    assert!(!h.has_label(SIDEBAR_LABEL));

    ui.open_overlay();
    assert!(h.overlay_open());
    assert!(h.has_label(SIDEBAR_LABEL) && h.has_label(STRIP_LABEL));
    assert!(
        h.has_label("mock.example, connected. Switch server") && h.has_label("Settings"),
        "the drawer is the sidebar: {:?}",
        h.labels()
    );

    h.event(PointerPhase::Down, Point::new(700.0, 600.0));
    h.event(PointerPhase::Up, Point::new(700.0, 600.0));
    assert!(!h.overlay_open(), "scrim tap");

    ui.open_overlay();
    assert!(h.overlay_open());
    frust::push_back_press();
    h.settle();
    assert!(!h.overlay_open(), "back closes it first");
    assert!(
        !node_values(&h.root).iter().any(|v| v == DISCONNECT_TITLE),
        "and asks nothing else"
    );

    ui.open_overlay();
    assert!(h.overlay_open());
    h.event(PointerPhase::Down, Point::new(300.0, 600.0));
    h.event(PointerPhase::Move, Point::new(250.0, 600.0));
    h.event(PointerPhase::Move, Point::new(60.0, 600.0));
    h.event(PointerPhase::Up, Point::new(60.0, 600.0));
    assert!(!h.overlay_open(), "a swipe back");
}

#[test]
fn the_drawer_starts_below_the_status_bar_and_fills_the_band_above() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PORTRAIT, true);
    let status_bar = 24.0;
    h.root.set_insets(WindowInsets::new(
        WindowEdgeInsets::new(0.0, status_bar, 0.0, 0.0),
        WindowEdgeInsets::ZERO,
    ));
    WorkbenchUi::ensure().open_overlay();
    h.park();
    assert!(h.overlay_open());

    for label in [STRIP_LABEL, SIDEBAR_LABEL] {
        let top = h.top_of(label).expect(label);
        assert!(top >= status_bar, "{label} starts at {top}");
    }
    let surface = muxr::ui::palette::Palette::from_theme(&frust_glyph::baseline()).surface;
    let scene = h.settle();
    assert!(
        scene.rounded_fills.iter().any(|(origin, size, _, color)| {
            *color == surface
                && origin.x.abs() < 0.5
                && origin.y.abs() < 0.5
                && (size.width - 304.0).abs() < 0.5
                && size.height >= status_bar
        }),
        "the rail colour fills the band under the status bar"
    );
}

#[test]
fn a_reveal_request_shows_the_sidebar_without_writing_the_remembered_state() {
    let _g = serial();
    let _ambient = setup();
    let ui = WorkbenchUi::ensure();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    rails(RailState::Strip, RailState::Hidden);
    h.park();
    assert!(!h.has_label(SIDEBAR_LABEL));
    let remembered = workbench_prefs_handle().get_untracked();

    ui.reveal_navigator_requests.update(|n| *n += 1);
    h.settle_tasks();
    assert!(h.has_label(SIDEBAR_LABEL), "{:?}", h.labels());
    assert_eq!(workbench_prefs_handle().get_untracked(), remembered);

    let mut h = Harness::on_sessions(PORTRAIT, true);
    assert!(!h.has_label(SIDEBAR_LABEL));
    let remembered = workbench_prefs_handle().get_untracked();
    WorkbenchUi::ensure()
        .reveal_navigator_requests
        .update(|n| *n += 1);
    h.settle_tasks();
    assert!(WorkbenchUi::ensure().overlay_open.get_untracked());
    assert!(h.has_label(SIDEBAR_LABEL), "{:?}", h.labels());
    assert_eq!(workbench_prefs_handle().get_untracked(), remembered);
}

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("reading {}: {e}", dir.display())) {
        let path = entry.unwrap_or_else(|e| panic!("dir entry: {e}")).path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Code lines naming `workbench_page`, with the name of the `fn` each sits in.
fn references(contents: &str) -> Vec<(usize, Option<String>)> {
    let mut current_fn = None;
    let mut hits = Vec::new();
    for (index, line) in contents.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        if !line.starts_with(' ')
            && let Some(at) = code.find("fn ")
        {
            let name: String = code[at + 3..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            current_fn = Some(name);
        }
        if code.starts_with("use ") {
            continue;
        }
        if code.contains("workbench_page") {
            hits.push((index + 1, current_fn.clone()));
        }
    }
    hits
}

#[test]
fn the_workbench_page_is_reached_only_from_the_shell_page() {
    let mut files = Vec::new();
    rust_files(&src_dir(), &mut files);
    let mut stray = Vec::new();
    let mut from_shell_page = 0;
    for path in files {
        let rel = path
            .strip_prefix(src_dir())
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let contents = fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {rel}: {e}"));
        for (line, inside) in references(&contents) {
            match (rel.as_str(), inside.as_deref()) {
                ("workbench/shell.rs", Some("workbench_page")) => {}
                ("shell.rs", Some("shell_page")) => from_shell_page += 1,
                _ => stray.push(format!("{rel}:{line} (in {inside:?})")),
            }
        }
    }
    assert!(
        stray.is_empty(),
        "workbench_page is mounted only by shell_page: {stray:?}"
    );
    assert_eq!(from_shell_page, 1, "shell_page mounts it exactly once");
}

#[test]
fn the_reference_scan_reads_the_enclosing_fn_and_skips_imports_and_comments() {
    let source = "use crate::workbench::shell::workbench_page;\n\
                  pub(crate) fn shell_page() {\n    workbench_page();\n}\n\
                  // workbench_page in prose\n\
                  fn other() {\n    let _ = workbench_page;\n}\n";
    assert_eq!(
        references(source),
        [
            (3, Some("shell_page".to_string())),
            (7, Some("other".to_string()))
        ]
    );
}

#[test]
fn a_navigation_from_the_open_drawer_closes_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PORTRAIT, true);
    let ui = WorkbenchUi::ensure();
    let stack = app_nav().inner_stack_for_tests();

    ui.open_overlay();
    assert!(h.overlay_open());
    h.push("/settings");
    h.settle_tasks();
    assert_ne!(app_nav().inner_stack_for_tests(), stack, "the route moved");
    assert!(!h.overlay_open(), "the drawer closed after the navigation");

    ui.open_overlay();
    assert!(h.overlay_open());
    h.settle_tasks();
    assert!(h.overlay_open(), "and stays open while nothing navigates");
}

#[test]
fn a_leading_edge_drag_on_the_stage_does_not_pop_a_pushed_route() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    rails(RailState::Hidden, RailState::Hidden);
    h.park();
    h.push("/monitor");
    let stack = app_nav().inner_stack_for_tests();
    assert!(stack.len() > 1, "a route is pushed: {stack:?}");

    h.event(PointerPhase::Down, Point::new(4.0, 400.0));
    h.event(PointerPhase::Move, Point::new(30.0, 400.0));
    h.event(PointerPhase::Move, Point::new(200.0, 400.0));
    h.event(PointerPhase::Move, Point::new(600.0, 400.0));
    h.event(PointerPhase::Up, Point::new(600.0, 400.0));
    h.settle();
    assert_eq!(app_nav().inner_stack_for_tests(), stack, "nothing popped");
}

const EXIT_IMMERSIVE: &str = "Exit immersive";

/// An attached terminal gone immersive under a hidden rail, with the peek pulled out by a left-edge drag.
fn immersive_peek(h: &mut Harness) {
    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.pump_for(Duration::from_millis(200));
    drag_peek(h);
}

/// A left-edge drag from x=0 past halfway, then time for the peek to settle.
fn drag_peek(h: &mut Harness) {
    h.event(PointerPhase::Down, Point::new(4.0, 400.0));
    h.event(PointerPhase::Move, Point::new(30.0, 400.0));
    h.event(PointerPhase::Move, Point::new(140.0, 400.0));
    h.event(PointerPhase::Up, Point::new(300.0, 400.0));
    h.pump_for(Duration::from_millis(500));
}

fn handle_hint_painted(scene: &RecScene) -> bool {
    scene
        .rounded_fills
        .iter()
        .any(|(_, size, _, _)| (size.width - 5.0).abs() < 0.1 && (size.height - 72.0).abs() < 0.1)
}

#[test]
fn the_edge_peek_opens_while_immersive_and_carries_exit_immersive() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    rails(RailState::Hidden, RailState::Hidden);
    h.attach_terminal();
    assert!(!h.has_label(EXIT_IMMERSIVE), "not immersive: no exit row");
    immersive_peek(&mut h);
    assert!(WorkbenchUi::ensure().overlay_open.get_untracked());
    assert!(h.has_label(EXIT_IMMERSIVE), "{:?}", h.labels());
    assert!(h.has_label(STRIP_LABEL) && h.has_label(SIDEBAR_LABEL));
}

#[test]
fn pressing_exit_immersive_leaves_immersive_and_closes_the_peek() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    rails(RailState::Hidden, RailState::Hidden);
    h.attach_terminal();
    immersive_peek(&mut h);
    let full = debug_page_metrics().expect("the page built").size.height;
    assert_eq!(full, LANDSCAPE.height, "immersive has no bars");

    h.tap_label(EXIT_IMMERSIVE);
    h.pump_until("the bars", |h| h.has_label("Go to session, tab or pane"));
    assert!(!WorkbenchUi::ensure().overlay_open.get_untracked());
    assert!(!h.has_label(EXIT_IMMERSIVE));
    let height = debug_page_metrics().expect("the page built").size.height;
    assert!(height < LANDSCAPE.height, "the bars take height: {height}");
}

#[test]
fn immersive_shows_where_to_swipe_on_either_band() {
    let _g = serial();
    let _ambient = setup();
    for size in [LANDSCAPE, PORTRAIT] {
        let mut h = Harness::on_sessions(size, true);
        rails(RailState::Hidden, RailState::Hidden);
        h.attach_terminal();
        run_terminal_command(TerminalCommand::ToggleImmersive);
        h.pump_until("no bars", |h| !h.has_label("Go to session, tab or pane"));
        h.pump_for(Duration::from_millis(300));
        assert!(
            handle_hint_painted(&h.timed_frame()),
            "the edge hint while immersive at {size:?}"
        );
        run_terminal_command(TerminalCommand::ToggleImmersive);
        h.pump_until("the bars", |h| h.has_label("Go to session, tab or pane"));
    }
}

/// Opts the loading rain in for one test and back out when dropped, even on a panic.
struct RainOn;

impl RainOn {
    fn new() -> Self {
        set_loading_rain_for_tests(true);
        RainOn
    }
}

impl Drop for RainOn {
    fn drop(&mut self) {
        set_loading_rain_for_tests(false);
    }
}

#[test]
fn the_map_lands_without_the_lists_loading_rain_over_it() {
    let _g = serial();
    let _ambient = setup();
    let _rain = RainOn::new();
    let before = rain_overlay_builds_for_tests();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    assert_strip_alone(&h);
    assert_eq!(
        rain_overlay_builds_for_tests(),
        before,
        "a connect lands on the map, not on the list's rain"
    );

    let mut h2 = Harness::on_sessions(PHONE, true);
    assert_shell_tree(&h2);
    let before = rain_overlay_builds_for_tests();
    h2.resize(LANDSCAPE);
    h2.park();
    assert_strip_alone(&h2);
    assert_eq!(
        rain_overlay_builds_for_tests(),
        before,
        "growing into the workbench shows the map at once"
    );
    h.park();
}
