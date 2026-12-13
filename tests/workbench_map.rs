//! The workbench map, mounted through the whole app on a tablet window over the mocks: it is what
//! `/sessions` shows with the workbench on, and each tap on it takes the route its target names.

use std::any::Any;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::{AnyView, Component, GetUntracked, spawn_local};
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
use muxr::routes::app_nav;
use muxr::{AppState, MuxrApp};
use zeroize::Zeroizing;

mod support;
use support::{
    RecScene, frame_sized, ms, node_center_by_label, node_labels, node_values, pointer, serial,
    set_workbench, settle_sized, setup,
};

const LANDSCAPE: Size = Size::new(1194.0, 834.0);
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
        let t = muxr::workbench::map::view::canvas_transform_for_tests().expect("canvas");
        let at = origin + (reported - origin) * t.scale;
        self.tap_at(at);
    }

    fn tap_at(&mut self, at: Point) {
        for phase in [frust_core::PointerPhase::Down, frust_core::PointerPhase::Up] {
            self.root.event(&mut self.state, &pointer(phase, at));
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
    assert!(h.has("Zoom in") && h.has("Zoom out") && h.has("Close map"));
}

#[test]
fn a_chip_filters_the_cards_to_what_it_counts() {
    let _g = serial();
    let _ambient = setup();
    let mut h = on_the_map();
    h.tap_label("saved 1");
    assert!(h.has("jumping-peach"), "{:?}", h.labels());
    assert!(
        !h.has("herdr notes") && !h.has("dev main"),
        "{:?}",
        h.labels()
    );
    h.tap_label("all");
    assert!(h.has("herdr notes") && h.has("dev main"));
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
    h.tap_label("Map");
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
    for expected in ["80%", "100%", "100%"] {
        h.tap_label("Zoom in");
        assert!(
            h.has_value(expected),
            "{expected}: {:?}",
            node_values(&h.root)
        );
    }
    for expected in ["80%", "64%", "50%", "50%"] {
        h.tap_label("Zoom out");
        assert!(
            h.has_value(expected),
            "{expected}: {:?}",
            node_values(&h.root)
        );
    }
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
