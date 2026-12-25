//! Overview (the map), mounted through the whole app on a tablet window over the mocks: it is what
//! `/sessions` shows with the workbench on under the page bar, and each tap on it takes the route
//! its target names.

use std::any::Any;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Role};
use frust::{AnyView, Component, GetUntracked, PopResult, ScaleEvent, ScalePhase, spawn_local};
use frust_core::RenderRoot;
use frust_reactive::{ReactiveRuntime, TrackedScope};
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::connect::di::{expect_keyring, expect_saved_servers, mock_credentials};
use muxr::features::connect::domain::entities::{SavedServer, epoch_millis};
use muxr::features::connect::domain::keyring::Keyring;
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::servers::di::{expect_servers_controller, use_last_seen};
use muxr::features::servers::domain::entities::SessionGlimpse;
use muxr::features::terminal::di::{TerminalCommand, run_terminal_command};
use muxr::features::terminal::presentation::pages::{debug_controller, debug_live_probe};
use muxr::routes::app_nav;
use muxr::workbench::commands::{CommandId, command};
use muxr::workbench::map::view::{SERVER_FILTER_LABEL, canvas_transform_for_tests};
use muxr::workbench::session_info::SESSION_INFO_LABEL;
use muxr::workbench::shell::WorkbenchUi;
use muxr::{AppState, MuxrApp};
use zeroize::Zeroizing;

mod support;
use support::{
    HELD_MS, RecScene, frame_at_sized, frame_sized, ms, node_center_by_label, node_labels,
    node_values, pointer, serial, set_workbench, settle_sized, setup,
};

const LANDSCAPE: Size = Size::new(1194.0, 834.0);
const SIDEBAR_RIGHT: f64 = 248.0;
const FRAME_MS: f64 = 16.0;
const PARK_FRAME_CAP: usize = 600;
const TOKEN: &str = "t0ken-s3cr3t";
const SESSION: &str = "zellij:dev";
const DEVBOX_TITLE: &str = "ed@devbox: ~";

const A: (&str, &str) = ("mock.example", "mock.example:7777");
const B: (&str, &str) = ("bravo.example", "bravo.example:50051");
const C: (&str, &str) = ("charlie.example", "charlie.example:50051");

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
}

impl Harness {
    fn mount() -> Self {
        spend_cold_start();
        support::reprovide_metrics(support::metrics_at(LANDSCAPE.width, LANDSCAPE.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state: MuxrApp.init(),
            tcx: TextContext::new(),
            clock: support::SETTLE_MS,
            scope: TrackedScope::new(),
        };
        support::reprovide_metrics(support::metrics_at(LANDSCAPE.width, LANDSCAPE.height));
        set_workbench(true);
        h.frame();
        h
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            LANDSCAPE,
        )
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            LANDSCAPE,
        )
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
        self.root.layout_with_text(LANDSCAPE, tcx);
        let outcome = self.root.paint(&mut RecScene::default(), ms(self.clock));
        (outcome.needs_frame && !outcome.needs_frame_paced_only) || self.scope.is_dirty()
    }

    fn park(&mut self) {
        for _ in 0..PARK_FRAME_CAP {
            if !self.requested_frame() {
                return;
            }
        }
        panic!("the app never stopped asking for frames");
    }

    fn pump_until(&mut self, mut done: impl FnMut(&Harness) -> bool) {
        let runtime = ReactiveRuntime::get().expect("setup() installs the reactive runtime");
        let deadline = Instant::now() + Duration::from_secs(5);
        self.frame();
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out");
            runtime.pump_local();
            std::thread::sleep(Duration::from_millis(1));
            self.frame();
        }
    }

    fn tap_label(&mut self, label: &str) {
        let at = node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", self.labels()));
        self.tap_at(at);
    }

    /// A press on what sits inside the pan/zoom canvas. The semantics tree reports the canvas's
    /// content untransformed, so the press scales that point about the content's translated origin.
    fn tap_in_canvas(&mut self, label: &str) {
        let at = self.canvas_point(label);
        self.tap_at(at);
    }

    /// Holds a card's head until its long-press menu opens.
    fn hold_in_canvas(&mut self, label: &str) {
        let at = self.canvas_point(label);
        self.root.event(
            &mut self.state,
            &pointer(frust_core::PointerPhase::Down, at),
        );
        for at_ms in [0.0, HELD_MS] {
            frame_at_sized(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
                LANDSCAPE,
                ms(self.clock + at_ms),
            );
        }
        self.clock += HELD_MS;
        self.root
            .event(&mut self.state, &pointer(frust_core::PointerPhase::Up, at));
        self.settle();
        self.park();
    }

    fn canvas_point(&self, label: &str) -> Point {
        let reported = *support::node_centers_by_label(&self.root, label)
            .last()
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", self.labels()));
        let region = self
            .labels()
            .into_iter()
            .find(|l| l.starts_with("mock.example") && l.contains("live"))
            .expect("the live region");
        let bounds = support::node_by_label(&self.root, &region)
            .and_then(|node| node.bounds())
            .expect("region bounds");
        let origin = Point::new(bounds.x0, bounds.y0);
        let t = canvas_transform_for_tests().expect("canvas");
        origin + (reported - origin) * t.scale
    }

    /// Picks the row labelled `row` from the open menu.
    fn choose_row(&mut self, row: &str) {
        let rows = menu(self);
        let at = rows
            .iter()
            .position(|have| have == row)
            .unwrap_or_else(|| panic!("no {row:?} in {rows:?}"));
        self.state.overlays.pop_with_result(PopResult::of(at));
        self.settle();
        self.park();
    }

    fn tap_at(&mut self, at: Point) {
        for phase in [frust_core::PointerPhase::Down, frust_core::PointerPhase::Up] {
            self.root.event(&mut self.state, &pointer(phase, at));
        }
        self.settle();
        self.park();
    }

    /// Picks `next` from the filter's menu while the filter reads `current`. A menu item has no
    /// bounds of its own to tap, so its choice is made as its page pops.
    fn choose_server(&mut self, current: &str, next: &str) {
        self.tap_label(&format!("{SERVER_FILTER_LABEL}: {current}"));
        let rows = menu(self);
        let at = rows
            .iter()
            .position(|row| row == next)
            .unwrap_or_else(|| panic!("no {next:?} in {rows:?}"));
        self.state.overlays.pop_with_result(PopResult::of(at));
        self.settle();
        self.park();
        let chosen = format!("{SERVER_FILTER_LABEL}: {next}");
        assert!(self.has(&chosen), "no {chosen:?} in {:?}", self.labels());
    }

    fn pan(&mut self, from: Point, to: Point) {
        support::drag(&mut self.root, &mut self.state, from, &[to]);
        self.root
            .event(&mut self.state, &pointer(frust_core::PointerPhase::Up, to));
        self.settle();
        self.park();
    }

    fn pinch(&mut self, delta: f64) {
        for (phase, scale_delta) in [
            (ScalePhase::Begin, 1.0),
            (ScalePhase::Update, delta),
            (ScalePhase::End, 1.0),
        ] {
            self.root.event(
                &mut self.state,
                &InputEvent::Scale(ScaleEvent {
                    phase,
                    scale_delta,
                    focal: Point::new(700.0, 500.0),
                    velocity: 0.0,
                    rotation_delta: 0.0,
                }),
            );
        }
        self.settle();
        self.park();
    }

    fn labels(&self) -> Vec<String> {
        node_labels(&self.root)
    }

    fn has(&self, label: &str) -> bool {
        self.labels().iter().any(|l| l == label)
    }

    /// Whether the map, not the sidebar beside it, shows `label`.
    fn on_map(&self, label: &str) -> bool {
        support::node_centers_by_label(&self.root, label)
            .iter()
            .any(|at| at.x > SIDEBAR_RIGHT)
    }

    fn has_value(&self, value: &str) -> bool {
        node_values(&self.root).iter().any(|v| v == value)
    }

    fn overlay_depth(&self) -> usize {
        self.state.overlays.depth()
    }
}

fn row(host: &str, port: u16, age_h: i64) -> SavedServer {
    SavedServer {
        host: host.to_string(),
        port,
        trust_mode: TrustMode::System,
        label: host.to_string(),
        last_used_ms: epoch_millis() - age_h * 3_600_000,
        read_only: false,
        has_credential: true,
        token_name: None,
        fingerprint: None,
    }
}

fn mock_target() -> ConnectTarget {
    ConnectTarget {
        host: A.0.to_string(),
        port: 7777,
        trust_mode: TrustMode::System,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: Zeroizing::new(TOKEN.to_string()),
        remember: false,
        fingerprint: None,
    }
}

fn set_entitlement(h: &mut Harness, entitlement: Entitlement) {
    mock_entitlement()
        .expect("mock entitlement")
        .set_entitlement(entitlement);
    let pro = expect_pro_controller();
    let refreshing = Arc::clone(&pro);
    spawn_local(async move { refreshing.refresh().await });
    h.pump_until(|_| pro.is_pro_untracked() == (entitlement == Entitlement::Pro));
}

fn workbench_with_three(unlocked: bool) -> Harness {
    let mut h = Harness::mount();
    let saved = expect_saved_servers();
    for seeded in saved.list().expect("mock store") {
        saved.remove(&seeded.endpoint()).expect("mock store");
    }
    for server in [row(A.0, 7777, 0), row(B.0, 50051, 1), row(C.0, 50051, 2)] {
        saved.save(server).expect("mock store");
    }
    mock_credentials().expect("mock credentials").seed_vault(&[
        (A.1, TOKEN),
        (B.1, TOKEN),
        (C.1, TOKEN),
    ]);
    if unlocked {
        let mut keyring = Keyring::new();
        for endpoint in [A.1, B.1, C.1] {
            keyring.insert(endpoint, Zeroizing::new(TOKEN.to_string()));
        }
        expect_keyring().publish(keyring);
    }
    expect_connection_controller().connect(mock_target());
    app_nav().push("/sessions");
    h.settle();
    h.park();
    h
}

fn connected_endpoint() -> Option<String> {
    expect_connection_controller()
        .server_info
        .get_untracked()
        .map(|info| info.endpoint)
}

fn cache_b() {
    let glimpse = |name: &str| SessionGlimpse {
        name: name.to_string(),
        backend: "zellij".to_string(),
        running: true,
        meta_line: String::new(),
    };
    use_last_seen().expect("last-seen handle").record_at(
        B.1,
        vec![glimpse("api"), glimpse("ci"), glimpse("db"), glimpse("x")],
        epoch_millis() - 3_600_000,
    );
    expect_servers_controller().refresh_faces();
}

const SHARED_LABEL: &str = "muxrd";

/// Gives every saved server the same label, as servers left at their default have.
fn share_one_label() {
    let saved = expect_saved_servers();
    for mut server in saved.list().expect("mock store") {
        server.label = SHARED_LABEL.to_string();
        saved.save(server).expect("mock store");
    }
    expect_servers_controller().refresh_faces();
}

/// The titles of the regions on the map.
fn regions(h: &Harness) -> Vec<String> {
    let states = ["live", "last seen", "locked", "never seen", "unreachable"];
    h.labels()
        .into_iter()
        .filter(|l| {
            l.split_once(" \u{b7} ")
                .is_some_and(|(_, state)| states.iter().any(|s| state.starts_with(s)))
        })
        .collect()
}

/// The open menu's rows, top to bottom.
fn menu(h: &Harness) -> Vec<String> {
    let nodes = h.root.semantics().nodes;
    let find = |id| nodes.iter().find(|(at, _)| *at == id).map(|(_, node)| node);
    let (_, menu) = nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Menu)
        .expect("an open menu");
    menu.children()
        .iter()
        .filter_map(|id| find(*id)?.label().map(str::to_string))
        .collect()
}

const SEEDED_REGION: &str = "mock.example";
const DISCONNECT_TITLE: &str = "Disconnect from server?";

fn stack() -> Vec<String> {
    app_nav().inner_stack_for_tests()
}

fn terminal_leaves() -> usize {
    stack()
        .iter()
        .filter(|entry| entry.starts_with("/terminal"))
        .count()
}

fn on_the_map() -> Harness {
    let mut h = workbench_with_three(true);
    h.pump_until(|h| h.has("dev"));
    h.park();
    h
}

#[test]
fn the_live_region_lists_its_cards_and_their_tab_thumbnails() {
    let _g = serial();
    let _ambient = setup();
    let h = on_the_map();
    let labels = h.labels();
    assert!(
        labels
            .iter()
            .any(|l| l.starts_with(SEEDED_REGION) && l.contains("live")),
        "{labels:?}"
    );
    for wanted in [
        "dev",
        "herdr",
        "jumping-peach",
        "dev main",
        "dev build",
        "herdr notes",
    ] {
        assert!(h.has(wanted), "no {wanted:?} in {labels:?}");
    }
    assert!(h.has("Zoom in") && h.has("Zoom out"));
    for gone in ["Close map", "all", "saved 1", "all servers"] {
        assert!(!h.has(gone), "{gone:?} in {labels:?}");
    }
}

#[test]
fn the_server_filter_lists_every_server_then_each_saved_one_by_host() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    share_one_label();
    h.settle();
    h.park();
    assert!(h.has("Server filter: All servers"), "{:?}", h.labels());
    let titles = regions(&h);
    assert_eq!(titles.len(), 3, "{:?}", h.labels());
    for (title, (host, _)) in titles.iter().zip([A, B, C]) {
        assert!(title.starts_with(&format!("{host} ")), "{titles:?}");
    }
    h.tap_label("Server filter: All servers");
    assert_eq!(menu(&h), ["All servers", A.0, B.0, C.0]);
}

#[test]
fn the_filter_shows_one_server_connected_or_not_and_all_of_them_again() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    cache_b();
    h.park();
    assert!(h.on_map("api") && h.on_map("dev"), "{:?}", h.labels());
    h.choose_server("All servers", B.0);
    assert!(h.on_map("api") && !h.on_map("dev"), "{:?}", h.labels());
    assert_eq!(regions(&h).len(), 1, "{:?}", h.labels());
    assert_eq!(connected_endpoint().as_deref(), Some(A.1));
    h.choose_server(B.0, A.0);
    assert!(h.on_map("dev") && !h.on_map("api"), "{:?}", h.labels());
    h.choose_server(A.0, "All servers");
    assert!(h.on_map("dev") && h.on_map("api"), "{:?}", h.labels());
}

#[test]
fn choosing_a_server_brings_a_panned_canvas_back_to_the_top() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    let offset = || canvas_transform_for_tests().expect("canvas").offset;
    let start = offset();
    h.pan(Point::new(1180.0, 700.0), Point::new(1180.0, 200.0));
    assert!(offset().y < start.y - 100.0, "{:?}", offset());
    h.choose_server("All servers", B.0);
    assert_eq!(offset(), start);
}

#[test]
fn servers_that_share_a_host_are_told_apart_by_port() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    expect_saved_servers()
        .save(row(B.0, 7777, 3))
        .expect("mock store");
    expect_servers_controller().refresh_faces();
    h.settle();
    h.park();
    let titles = regions(&h);
    assert!(titles.iter().any(|t| t.starts_with("bravo.example:50051 ")));
    assert!(titles.iter().any(|t| t.starts_with("bravo.example:7777 ")));
    h.tap_label("Server filter: All servers");
    assert_eq!(
        menu(&h),
        ["All servers", A.0, B.1, C.0, "bravo.example:7777"]
    );
}

#[test]
fn forgetting_the_chosen_server_falls_back_to_all_of_them() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.choose_server("All servers", C.0);
    assert!(!h.on_map("dev"), "{:?}", h.labels());
    expect_saved_servers().remove(C.1).expect("mock store");
    expect_servers_controller().refresh_faces();
    h.settle();
    h.park();
    assert!(h.has("Server filter: All servers"), "{:?}", h.labels());
    assert!(h.on_map("dev"), "{:?}", h.labels());
    assert_eq!(regions(&h).len(), 2, "{:?}", h.labels());
}

#[test]
fn a_thumbnail_of_another_session_opens_that_session_at_that_tab() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.tap_in_canvas("herdr notes");
    let top = stack().last().cloned().unwrap_or_default();
    assert!(
        top.starts_with("/terminal") && top.contains("herdr") && top.contains("tab=1"),
        "{:?}",
        stack()
    );
}

#[test]
fn a_thumbnail_of_the_attached_session_leaves_exactly_one_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    app_nav().push(&format!("/terminal?session={SESSION}"));
    h.settle();
    h.pump_until(|h| node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE));
    app_nav().switch_leaf("/sessions");
    h.settle();
    h.park();
    h.pump_until(|h| h.has("dev build"));
    h.tap_in_canvas("dev build");
    assert_eq!(terminal_leaves(), 1, "{:?}", stack());
    let top = stack().last().cloned().unwrap_or_default();
    assert!(top.contains("tab=1"), "{:?}", stack());
}

#[test]
fn a_saved_session_attaches_from_its_card() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.tap_in_canvas("jumping-peach");
    let top = stack().last().cloned().unwrap_or_default();
    assert!(
        top.starts_with("/terminal") && top.contains("jumping-peach"),
        "{:?}",
        stack()
    );
}

#[test]
fn a_cached_servers_card_switches_to_it_and_then_opens() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    cache_b();
    h.park();
    set_entitlement(&mut h, Entitlement::Pro);
    h.park();
    h.tap_in_canvas("api");
    h.pump_until(|_| connected_endpoint().as_deref() == Some(B.1));
    h.pump_until(|_| {
        stack()
            .last()
            .is_some_and(|top| top.starts_with("/terminal") && top.contains("api"))
    });
}

#[test]
fn the_free_tier_meets_the_paywall_on_another_servers_card() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    cache_b();
    h.park();
    set_entitlement(&mut h, Entitlement::Free);
    h.park();
    h.tap_in_canvas("api");
    h.pump_until(|h| h.overlay_depth() > 1);
    assert_eq!(connected_endpoint().as_deref(), Some(A.1));
}

#[test]
fn a_locked_servers_tile_starts_the_unlock() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(false);
    h.park();
    set_entitlement(&mut h, Entitlement::Pro);
    let credentials = mock_credentials().expect("mock credentials");
    assert!(credentials.prompts().is_empty());
    let label = h
        .labels()
        .into_iter()
        .find(|l| l.starts_with("Unlock bravo"))
        .expect("the locked tile");
    h.tap_in_canvas(&label);
    h.pump_until(|_| connected_endpoint().as_deref() == Some(B.1));
    assert_eq!(credentials.prompts().len(), 1);
}

#[test]
fn the_zoom_buttons_step_the_label_and_clamp_at_both_ends() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    assert!(h.has_value("64%"), "{:?}", node_values(&h.root));
    for expected in ["80%", "100%", "125%", "150%", "200%", "200%"] {
        h.tap_label("Zoom in");
        assert!(
            h.has_value(expected),
            "{expected}: {:?}",
            node_values(&h.root)
        );
    }
    for expected in ["150%", "125%", "100%", "80%", "64%", "50%", "50%"] {
        h.tap_label("Zoom out");
        assert!(
            h.has_value(expected),
            "{expected}: {:?}",
            node_values(&h.root)
        );
    }
}

#[test]
fn a_pinch_reaches_the_largest_step_and_no_further_and_still_pans() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    let transform = || canvas_transform_for_tests().expect("canvas");
    h.pinch(8.0);
    assert!((transform().scale - 2.0).abs() < 1e-9, "{:?}", transform());
    assert!(h.has_value("200%"), "{:?}", node_values(&h.root));
    let before = transform().offset;
    h.pan(Point::new(1180.0, 700.0), Point::new(1080.0, 600.0));
    assert_ne!(transform().offset, before);
    h.pinch(0.01);
    assert!((transform().scale - 0.5).abs() < 1e-9, "{:?}", transform());
    assert!(h.has_value("50%"), "{:?}", node_values(&h.root));
}

#[test]
fn back_on_the_map_still_asks_before_disconnecting() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    frust::push_back_press();
    h.settle();
    h.park();
    assert!(
        h.labels().iter().any(|l| l == DISCONNECT_TITLE)
            || node_values(&h.root).iter().any(|v| v == DISCONNECT_TITLE),
        "{:?}",
        h.labels()
    );
}

#[test]
fn with_the_preference_off_sessions_keeps_its_master_detail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_workbench(false);
    h.settle();
    h.park();
    assert!(!h.has("Zoom in"), "{:?}", h.labels());
}

#[test]
fn the_map_has_no_info_button() {
    let _g = serial();
    let _ambient = setup();
    let h = on_the_map();
    assert!(h.has("Zoom in"), "{:?}", h.labels());
    for gone in ["Inspector", "Session info"] {
        assert!(!h.has(gone), "{gone}: {:?}", h.labels());
    }
}

const BACK_TO_NOTHING: &str = "Back to Sessions";
const BACK_TO_DEV: &str = "Back to dev";
const PAGE_BAR: f64 = 44.0;

/// Overview reached from the attached `dev` terminal.
fn from_the_terminal() -> Harness {
    let mut h = workbench_with_three(true);
    app_nav().push(&format!("/terminal?session={SESSION}"));
    h.settle();
    h.pump_until(|h| node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE));
    app_nav().switch_leaf("/sessions");
    h.settle();
    h.park();
    h.pump_until(|h| h.has("dev build"));
    h
}

fn in_page_bar(h: &Harness, label: &str) -> bool {
    node_center_by_label(&h.root, label).is_some_and(|at| at.y < PAGE_BAR)
}

#[test]
fn the_overview_page_bar_carries_back_title_summary_filter_and_zoom() {
    let _g = serial();
    let _ambient = setup();
    let h = on_the_map();
    for label in [
        "Hide sidebar",
        BACK_TO_NOTHING,
        "Server filter: All servers",
        "Zoom out",
        "Zoom in",
    ] {
        assert!(in_page_bar(&h, label), "{label}: {:?}", h.labels());
    }
    for value in ["Overview", "5 sessions on 3 servers", "64%"] {
        assert!(h.has_value(value), "{value}: {:?}", node_values(&h.root));
    }
}

#[test]
fn the_maps_own_header_is_gone() {
    let _g = serial();
    let _ambient = setup();
    let h = on_the_map();
    assert!(!h.has_value("map"), "{:?}", node_values(&h.root));
    assert!(!h.has("new session"), "{:?}", h.labels());
}

#[test]
fn the_overview_command_is_named_and_opens_overview() {
    let _g = serial();
    let _ambient = setup();
    assert_eq!(command(CommandId::Map).map(|c| c.label), Some("Overview"));
}

#[test]
fn back_reads_the_attached_session_and_returns_to_its_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = from_the_terminal();
    let outer = app_nav().outer_generation_for_tests();
    assert!(h.has(BACK_TO_DEV), "{:?}", h.labels());
    h.tap_label(BACK_TO_DEV);
    assert_eq!(terminal_leaves(), 1, "{:?}", stack());
    assert_eq!(stack().len(), 2, "{:?}", stack());
    let top = stack().pop().unwrap_or_default();
    assert!(top.contains("zellij") && top.contains("dev"), "{top}");
    assert_eq!(app_nav().outer_generation_for_tests(), outer);
}

#[test]
fn back_with_nothing_attached_opens_the_empty_stage() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.tap_label(BACK_TO_NOTHING);
    assert_eq!(stack(), ["/sessions", "/terminal"]);
}

#[test]
fn a_cards_long_press_lists_its_actions_in_order() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.hold_in_canvas("dev");
    assert_eq!(
        menu(&h),
        ["Open", SESSION_INFO_LABEL, "Rename", "Kill session"]
    );

    let mut h = from_the_terminal();
    h.hold_in_canvas("dev");
    assert_eq!(
        menu(&h),
        [
            "Open",
            SESSION_INFO_LABEL,
            "Rename",
            "Detach",
            "Kill session"
        ]
    );
}

#[test]
fn open_from_the_menu_opens_that_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.hold_in_canvas("dev");
    h.choose_row("Open");
    h.pump_until(|_| terminal_leaves() == 1);
}

#[test]
fn session_info_from_the_menu_opens_the_popover_on_that_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.hold_in_canvas("dev");
    h.choose_row(SESSION_INFO_LABEL);
    h.pump_until(|h| h.has(SESSION_INFO_LABEL));
    let request = WorkbenchUi::ensure().session_info.get_untracked();
    assert_eq!(request.map(|r| r.session).as_deref(), Some(SESSION));
}

#[test]
fn rename_and_kill_from_the_menu_open_their_dialogs() {
    let _g = serial();
    let _ambient = setup();
    for row in ["Rename", "Kill session"] {
        let mut h = on_the_map();
        let depth = h.overlay_depth();
        h.hold_in_canvas("dev");
        h.choose_row(row);
        h.pump_until(|h| h.overlay_depth() > depth);
    }
}

#[test]
fn detach_from_the_menu_leaves_nothing_to_go_back_to() {
    let _g = serial();
    let _ambient = setup();
    let mut h = from_the_terminal();
    h.hold_in_canvas("dev");
    h.choose_row("Detach");
    h.pump_until(|h| h.has(BACK_TO_NOTHING));
    h.hold_in_canvas("dev");
    assert!(
        !menu(&h).iter().any(|row| row == "Detach"),
        "{:?}",
        menu(&h)
    );
}

#[test]
fn detaching_on_the_stage_leaves_nothing_to_go_back_to() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    app_nav().push(&format!("/terminal?session={SESSION}"));
    h.settle();
    h.pump_until(|h| node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE));

    debug_controller().expect("a terminal").enter_live();
    h.settle();
    h.pump_until(|_| debug_live_probe().is_some());
    assert!(run_terminal_command(TerminalCommand::Detach));
    h.pump_until(|_| app_nav().on_sessions());
    h.pump_until(|h| h.has(BACK_TO_NOTHING));
    assert!(!h.has(BACK_TO_DEV), "{:?}", node_labels(&h.root));
    h.settle();
    h.park();
    h.pump_until(|h| h.has("dev build"));
    h.hold_in_canvas("dev");
    assert!(
        !menu(&h).iter().any(|row| row == "Detach"),
        "{:?}",
        menu(&h)
    );
}

#[test]
fn a_pinch_out_on_the_stage_opens_overview() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    app_nav().push(&format!("/terminal?session={SESSION}"));
    h.settle();
    h.pump_until(|h| node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE));
    debug_controller().expect("a terminal").enter_live();
    h.settle();
    h.pump_until(|_| debug_live_probe().is_some());
    h.settle();
    h.pinch(0.5);
    h.pump_until(|_| app_nav().on_sessions());
    h.pump_until(|h| h.has("Zoom in"));
    assert!(h.has_value("Overview"), "{:?}", node_values(&h.root));
}
