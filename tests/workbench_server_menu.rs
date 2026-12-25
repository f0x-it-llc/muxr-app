//! The tablet server menu, opened over the whole app on a tablet window with the mocks: its rows,
//! the switch path, the Pro gate and the lock and disconnect confirmations.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::authoring::Rect;
use frust::{AnyView, Component, GetUntracked, Set, spawn_local};
use frust_core::RenderRoot;
use frust_reactive::{ReactiveRuntime, TrackedScope};
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{CAP_HOST_VITALS, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::connect::di::{expect_keyring, expect_saved_servers, mock_credentials};
use muxr::features::connect::domain::entities::{SavedServer, epoch_millis};
use muxr::features::connect::domain::keyring::Keyring;
use muxr::features::monitor::di::expect_vitals_summary;
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::{Entitlement, ProFeature};
use muxr::features::pro::presentation::widgets::upgrade_sheet::RESTORE_LABEL;
use muxr::features::servers::di::{expect_servers_controller, use_last_seen};
use muxr::features::servers::domain::entities::{PageSnapshot, SeenServer};
use muxr::features::sessions::di::expect_mock_sessions_repository;
use muxr::routes::app_nav;
use muxr::ui::popover::SheetHandle;
use muxr::workbench::server_menu::{ServerMenuActions, open_server_menu};
use muxr::{AppState, MuxrApp};
use zeroize::Zeroizing;

mod support;
use support::{
    RecScene, frame_sized, ms, node_center_by_label, node_centers_by_label, node_centers_by_value,
    node_labels, node_values, pointer, serial, set_workbench, settle_sized, setup,
};

const LANDSCAPE: Size = Size::new(1194.0, 834.0);
const FRAME_MS: f64 = 16.0;
const PARK_FRAME_CAP: usize = 600;
const TOKEN: &str = "t0ken-s3cr3t";

const A: (&str, &str) = ("mock.example", "mock.example:7777");
const B: (&str, &str) = ("bravo.example", "bravo.example:50051");
const C: (&str, &str) = ("charlie.example", "charlie.example:50051");

/// Clear of the sidebar, so the menu's nodes are told apart by position.
const ANCHOR: Rect = Rect::new(600.0, 20.0, 700.0, 60.0);
const MENU_RIGHT: f64 = 940.0;
const OUTSIDE: Point = Point::new(1100.0, 700.0);
const KEEP_RUNNING: &str = "Its sessions keep running.";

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
    h.pump_until(|_| {
        pro.is_pro_untracked() == (entitlement == Entitlement::Pro)
            && !pro.is_deciding(ProFeature::ServerMonitor)
    });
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

struct Menu {
    handle: SheetHandle,
    monitor: Rc<Cell<u32>>,
    settings: Rc<Cell<u32>>,
}

fn open_menu(h: &mut Harness) -> Menu {
    let (monitor, settings) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (opened_monitor, opened_settings) = (Rc::clone(&monitor), Rc::clone(&settings));
    let actions = ServerMenuActions::new(
        move || opened_monitor.set(opened_monitor.get() + 1),
        move || opened_settings.set(opened_settings.get() + 1),
    );
    let handle = open_server_menu(&mut h.state, &app_nav(), ANCHOR, actions)
        .expect("the frame shares its session list");
    h.settle();
    h.park();
    Menu {
        handle,
        monitor,
        settings,
    }
}

impl Harness {
    /// Where the menu shows `text`, as a node's label or value.
    fn in_menu(&self, text: &str) -> Option<Point> {
        node_centers_by_label(&self.root, text)
            .into_iter()
            .chain(node_centers_by_value(&self.root, text))
            .rfind(|at| at.x > ANCHOR.x0 && at.x < MENU_RIGHT)
    }

    fn shows(&self, text: &str) -> bool {
        self.in_menu(text).is_some()
    }

    fn click(&mut self, at: Point) {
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

    fn tap_row(&mut self, text: &str) {
        let at = self
            .in_menu(text)
            .unwrap_or_else(|| panic!("no {text:?} in the menu: {:?}", self.labels()));
        self.click(at);
    }

    fn has_value(&self, value: &str) -> bool {
        node_values(&self.root).iter().any(|v| v == value)
    }
}

/// `charlie` keeps no credential, so it reads cached while the others sit behind the keyring.
fn without_credential(endpoint_host: &str) {
    let saved = expect_saved_servers();
    let mut server = row(endpoint_host, 50051, 2);
    server.has_credential = false;
    saved.save(server).expect("mock store");
}

fn cache(endpoint: &str, ago_ms: i64) {
    use_last_seen().expect("last-seen handle").record_seen(
        endpoint,
        SeenServer {
            glimpses: Vec::new(),
            seen_at_ms: epoch_millis() - ago_ms,
            page: Some(Arc::new(PageSnapshot {
                sessions: expect_mock_sessions_repository().snapshot(),
                info: None,
                read_only: false,
            })),
        },
    );
    expect_servers_controller().refresh_faces();
}

fn current_path(state: &AppState) -> Option<String> {
    state
        .nav
        .controller()
        .route_stack()
        .current_route()
        .map(|location| location.path.clone())
}

fn unlocked() -> bool {
    expect_keyring().is_unlocked()
}

fn give_host_vitals() {
    let connection = expect_connection_controller();
    let mut info = connection
        .server_info
        .get_untracked()
        .expect("a connected server reports its info");
    info.capabilities.insert(CAP_HOST_VITALS.to_string());
    connection.server_info.set(Some(info));
}

fn epoch() -> u64 {
    expect_connection_controller()
        .connection_epoch
        .get_untracked()
}

#[test]
fn rows_tell_a_connected_a_cached_and_a_locked_server_apart() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(false);
    without_credential(C.0);
    cache(C.1, 3_600_000);
    h.park();
    let _menu = open_menu(&mut h);
    let info = expect_connection_controller()
        .server_info
        .get_untracked()
        .expect("connected");
    let ys: Vec<f64> = [A.0, B.0, C.0, "Add server", "THIS SERVER", "Monitor"]
        .iter()
        .map(|text| {
            h.in_menu(text)
                .unwrap_or_else(|| panic!("no {text:?} in {:?}", h.labels()))
                .y
        })
        .collect();
    assert!(ys.windows(2).all(|w| w[0] < w[1]), "menu order: {ys:?}");
    assert!(h.shows(&format!("connected \u{b7} {}ms", info.latency_ms)));
    assert!(h.shows("locked"), "{:?}", node_values(&h.root));
    assert!(h.shows("1 hour ago"), "{:?}", node_values(&h.root));
    assert!(h.shows("1 waiting"), "{:?}", node_values(&h.root));
    assert!(h.shows(&format!("muxrd {}", info.server_version)));
    assert!(h.shows("Server settings") && h.shows("Lock keyring") && h.shows("Disconnect"));
}

#[test]
fn a_cached_row_peeks_and_switches_through_one_dial() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Pro);
    cache(B.1, 3_600_000);
    h.park();
    let menu = open_menu(&mut h);
    let before = epoch();
    h.tap_row(B.0);
    assert!(!menu.handle.close(), "the selection closed the menu");
    assert_eq!(h.overlay_depth(), 2, "the peek replaced the menu");
    assert_eq!(epoch(), before, "a peek dials nothing");
    h.tap_label("switch to bravo.example");
    h.pump_until(|_| connected_endpoint().as_deref() == Some(B.1));
    assert_eq!(epoch(), before + 2);
}

#[test]
fn a_locked_row_runs_the_unlock_once_and_switches() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(false);
    set_entitlement(&mut h, Entitlement::Pro);
    let credentials = mock_credentials().expect("mock credentials");
    let _menu = open_menu(&mut h);
    h.tap_row(B.0);
    h.pump_until(|_| connected_endpoint().as_deref() == Some(B.1));
    assert_eq!(credentials.prompts().len(), 1);
}

#[test]
fn the_free_tier_meets_the_paywall_instead_of_a_second_server() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Free);
    cache(B.1, 3_600_000);
    h.park();
    let _menu = open_menu(&mut h);
    let before = epoch();
    h.tap_row(B.0);
    h.tap_label("switch to bravo.example");
    h.pump_until(|h| h.overlay_depth() == 2);
    assert!(!h.has_value("switch to bravo.example"));
    assert_eq!(connected_endpoint().as_deref(), Some(A.1));
    assert_eq!(epoch(), before, "nothing dialed");
}

/// The paywall's own retry runs only while the frame says it is still on screen.
#[test]
fn unlocking_from_the_paywall_runs_the_blocked_switch() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Free);
    cache(B.1, 3_600_000);
    h.park();
    let _menu = open_menu(&mut h);
    h.tap_row(B.0);
    h.tap_label("switch to bravo.example");
    h.pump_until(|h| h.overlay_depth() == 2);
    assert_eq!(connected_endpoint().as_deref(), Some(A.1));
    mock_entitlement()
        .expect("mock entitlement")
        .set_entitlement(Entitlement::Pro);
    h.tap_label(RESTORE_LABEL);
    // The sheet closes on an animation before it runs the retry, so frames have to settle.
    let runtime = ReactiveRuntime::get().expect("setup() installs the reactive runtime");
    let deadline = Instant::now() + Duration::from_secs(5);
    while connected_endpoint().as_deref() != Some(B.1) {
        assert!(Instant::now() < deadline, "the retry never ran");
        runtime.pump_local();
        std::thread::sleep(Duration::from_millis(1));
        h.settle();
    }
}

#[test]
fn add_server_raises_the_paywall_on_the_free_tier_and_pushes_the_page_with_pro() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Free);
    let _menu = open_menu(&mut h);
    let path = current_path(&h.state);
    h.tap_row("Add server");
    assert_eq!(h.overlay_depth(), 2, "the upgrade sheet");
    assert_eq!(current_path(&h.state), path);

    h.click(Point::new(20.0, 20.0));
    h.pump_until(|h| h.overlay_depth() == 1);
    set_entitlement(&mut h, Entitlement::Pro);
    let _menu = open_menu(&mut h);
    h.tap_row("Add server");
    assert_eq!(h.overlay_depth(), 1);
    assert_ne!(current_path(&h.state), path);
}

#[test]
fn monitor_without_pro_raises_the_upgrade_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Free);
    let menu = open_menu(&mut h);
    assert!(h.shows("Pro"), "{:?}", node_values(&h.root));
    h.tap_row("Monitor");
    assert_eq!(h.overlay_depth(), 2, "the sheet alone, the menu gone");
    assert_eq!(menu.monitor.get(), 0);
    assert!(!menu.handle.close());
}

#[test]
fn monitor_with_pro_shows_the_readings_and_opens_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    set_entitlement(&mut h, Entitlement::Pro);
    give_host_vitals();
    expect_vitals_summary().start();
    let menu = open_menu(&mut h);
    h.pump_until(|h| {
        node_values(&h.root)
            .iter()
            .any(|v| v.starts_with("cpu ") && v.contains(" \u{b7} mem ") && v.contains("disk "))
    });
    assert!(!h.shows("Pro"));
    h.tap_row("Monitor");
    assert_eq!(menu.monitor.get(), 1);
    assert_eq!(menu.settings.get(), 0);
    assert_eq!(h.overlay_depth(), 1);
    assert!(!menu.handle.close(), "one close per selection");
}

#[test]
fn server_settings_and_the_connected_row_close_the_menu_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    let menu = open_menu(&mut h);
    h.tap_row("Server settings");
    assert_eq!((menu.settings.get(), menu.monitor.get()), (1, 0));
    assert_eq!(h.overlay_depth(), 1);
    assert!(!menu.handle.close());

    let menu = open_menu(&mut h);
    let before = epoch();
    h.tap_row(A.0);
    assert_eq!(h.overlay_depth(), 1);
    assert!(!menu.handle.close());
    assert_eq!((menu.settings.get(), epoch()), (0, before));
}

#[test]
fn lock_asks_first_and_locks_only_when_confirmed() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    let menu = open_menu(&mut h);
    h.tap_row("Lock keyring");
    assert!(!menu.handle.close());
    assert_eq!(h.overlay_depth(), 2, "the confirmation replaced the menu");
    assert!(h.has_value(KEEP_RUNNING), "{:?}", node_values(&h.root));
    h.tap_label("Cancel");
    assert_eq!(h.overlay_depth(), 1);
    assert!(unlocked());
    assert_eq!(connected_endpoint().as_deref(), Some(A.1));

    let _menu = open_menu(&mut h);
    h.tap_row("Lock keyring");
    h.tap_label("Lock keyring");
    h.pump_until(|_| !unlocked());
    assert_eq!(connected_endpoint(), None);
}

#[test]
fn disconnect_asks_first_and_keeps_the_keyring() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    let _menu = open_menu(&mut h);
    h.tap_row("Disconnect");
    assert!(h.has_value(KEEP_RUNNING), "{:?}", node_values(&h.root));
    assert_eq!(connected_endpoint().as_deref(), Some(A.1));
    h.tap_label("Disconnect");
    h.pump_until(|_| connected_endpoint().is_none());
    assert!(unlocked());
}

#[test]
fn an_outside_tap_closes_the_menu_and_selects_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = workbench_with_three(true);
    let menu = open_menu(&mut h);
    assert_eq!(h.overlay_depth(), 2);
    let before = epoch();
    h.click(OUTSIDE);
    assert_eq!(h.overlay_depth(), 1);
    assert!(!menu.handle.close());
    assert_eq!(
        (menu.monitor.get(), menu.settings.get(), epoch()),
        (0, 0, before)
    );
}
