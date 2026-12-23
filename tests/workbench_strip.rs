//! The workbench strip, mounted through the whole app on a tablet window over the mocks: server
//! tiles with their states, the add-server entry, the four modes, and the peek dialog.

use std::any::Any;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::{AnyView, Component, GetUntracked, spawn_local};
use frust_core::RenderRoot;
use frust_reactive::{ReactiveRuntime, TrackedScope};
use frust_text::TextContext;
use kurbo::Size;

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
    RecScene, frame_sized, ms, node_by_label, node_center_by_label, node_centers_by_label,
    node_labels, node_values, pointer, serial, set_workbench, settle_sized, setup,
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
        for phase in [frust_core::PointerPhase::Down, frust_core::PointerPhase::Up] {
            if self
                .root
                .event(&mut self.state, &pointer(phase, at))
                .needs_redraw
            {
                self.park();
            }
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

    fn selected(&self, label: &str) -> bool {
        node_by_label(&self.root, label).is_some_and(|node| node.is_selected() == Some(true))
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

const A_LIVE: &str = "mock.example, connected";
const B_CACHED: &str = "bravo.example, last seen 1 hour ago, tap to connect";
const C_NEVER: &str = "charlie.example, not connected yet, tap to connect";

#[test]
fn tiles_follow_the_strip_order_with_their_labelled_states() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    cache_b();
    h.park();
    let ys: Vec<f64> = [A_LIVE, B_CACHED, C_NEVER]
        .iter()
        .map(|label| {
            node_centers_by_label(&h.root, label)
                .first()
                .unwrap_or_else(|| panic!("no {label:?} in {:?}", h.labels()))
                .y
        })
        .collect();
    assert!(ys[0] < ys[1] && ys[1] < ys[2], "strip order: {ys:?}");
    assert!(h.has("Add server"));
    assert!(!h.has("Servers"), "no switcher FAB: {:?}", h.labels());
}

#[test]
fn a_locked_keyring_reads_locked_and_a_tap_runs_the_unlock_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(false);
    let locked = "bravo.example, locked, tap to unlock";
    assert!(h.has(locked), "{:?}", h.labels());
    let credentials = mock_credentials().expect("mock credentials");
    assert!(credentials.prompts().is_empty());
    set_entitlement(&mut h, Entitlement::Pro);
    h.tap_label(locked);
    h.pump_until(|_| connected_endpoint().as_deref() == Some(B.1));
    assert_eq!(credentials.prompts().len(), 1);
}

#[test]
fn the_selected_mode_follows_navigation_both_ways() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    assert!(h.selected("Map"), "{:?}", h.labels());
    app_nav().switch_leaf("/settings");
    h.settle();
    h.park();
    assert!(h.selected("Settings") && !h.selected("Map"));
    h.tap_label("Map");
    assert!(h.selected("Map") && !h.selected("Settings"));
}

#[test]
fn map_lands_on_sessions_and_sessions_on_the_terminal_it_left() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    app_nav().push(&format!("/terminal?session={SESSION}"));
    h.settle();
    h.pump_until(|h| node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE));
    assert!(h.selected("Sessions") && !h.selected("Map"));
    h.tap_label("Sessions");
    assert!(h.selected("Sessions"), "the attached session stays put");
    h.tap_label("Map");
    assert!(h.selected("Map") && !h.selected("Sessions"));
    h.tap_label("Sessions");
    assert!(
        h.selected("Sessions") && !h.selected("Map"),
        "the session the stage left comes back"
    );
}

#[test]
fn a_cached_tile_peeks_with_its_sessions_and_switches_through_one_dial() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Pro);
    cache_b();
    h.park();
    let before = expect_connection_controller()
        .connection_epoch
        .get_untracked();
    h.tap_label(B_CACHED);
    let labels = h.labels();
    assert!(
        labels.iter().any(|l| l == "switch to bravo.example"),
        "{labels:?}"
    );
    let values = node_values(&h.root).join("|");
    assert!(
        values.contains("api") && values.contains("db") && !values.contains("zellij · x"),
        "three cached sessions: {values}"
    );
    h.tap_label("switch to bravo.example");
    h.pump_until(|_| connected_endpoint().as_deref() == Some(B.1));
    assert_eq!(
        expect_connection_controller()
            .connection_epoch
            .get_untracked(),
        before + 2,
        "one switch: the old connection ends and one dial lands"
    );
}

#[test]
fn the_free_tier_meets_the_paywall_instead_of_a_second_server() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Free);
    cache_b();
    h.park();
    let before = expect_connection_controller()
        .connection_epoch
        .get_untracked();
    h.tap_label(B_CACHED);
    h.tap_label("switch to bravo.example");
    h.pump_until(|h| h.overlay_depth() > 1);
    assert_eq!(connected_endpoint().as_deref(), Some(A.1));
    assert_eq!(
        expect_connection_controller()
            .connection_epoch
            .get_untracked(),
        before,
        "nothing dialed"
    );
}

#[test]
fn the_selected_strip_tile_has_the_designs_radius() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    h.park();
    let scene = h.settle();
    assert_eq!(muxr::workbench::strip::TILE_RADIUS, 10.0);
    assert!(
        scene.rounded_fills.iter().any(|(_, size, radius, _)| {
            (size.width - 40.0).abs() < 0.5
                && (size.height - 40.0).abs() < 0.5
                && (radius - 10.0).abs() < 0.01
        }),
        "a 40 square tile with radius 10"
    );
}
