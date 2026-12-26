//! Headless coverage of the `pro` slice: the free-tier rule, the controller over the mock, and the upgrade sheet.
//! `Sheet::flush` carries each staged sheet action through its store call, close and completion frame.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clean_signals::Failure;
use frust::{AnyView, Component, GetUntracked, NavigatorController, Set, SizedBox, any, navigator};
use frust_core::{PointerPhase, RenderRoot};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::Point;

use muxr::failure::AppFailure;
use muxr::features::connect::domain::entities::{SavedServer, TrustMode};
use muxr::features::pro::data::monitor_teaser_store::MockMonitorTeaserStore;
use muxr::features::pro::data::repositories::MockEntitlementRepository;
use muxr::features::pro::di::{
    SharedEntitlementRepository, expect_entitlement_repository, expect_monitor_teaser_store,
    expect_pro_controller, mock_entitlement,
};
use muxr::features::pro::domain::entities::{
    Entitlement, FALLBACK_THEME_ID, ProFeature, PurchaseOutcome, ServerLimitVerdict,
    effective_theme_id, row_is_beyond_free_tier,
};
use muxr::features::pro::domain::repositories::MonitorTeaserStore;
use muxr::features::pro::domain::use_cases::check_server_limit;
use muxr::features::pro::domain::use_cases::check_server_limit::check_new_server_limit;
use muxr::features::pro::presentation::controller::{ProController, RestoreOutcome};
use muxr::features::pro::presentation::widgets::upgrade_sheet::{
    ALL_THEMES_COPY, show_upgrade_sheet_for,
};
use muxr::features::pro::presentation::widgets::{
    NOT_NOW_LABEL, NOTHING_TO_RESTORE_TOAST, PENDING_TOAST, RESTORE_LABEL, TRY_AGAIN_LABEL,
    UNAVAILABLE_COPY, UPGRADE_SHEET_TITLE,
};
use muxr::features::pro::presentation::{ServerLimitContext, UpgradeContext, show_upgrade_sheet};
use muxr::ui::themes::{DEFAULT_THEME_ID, is_free};
use muxr::ui::toasts::app_toasts;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, node_center_by_label, node_labels, node_values, pointer, pump_until, serial, settle,
    setup, tap,
};

const A: &str = "a.example:50051";
const B: &str = "b.example:50051";

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

fn row(endpoint: &str) -> SavedServer {
    let (host, port) = endpoint.rsplit_once(':').expect("host:port");
    SavedServer {
        host: host.to_string(),
        port: port.parse().expect("a port"),
        trust_mode: TrustMode::System,
        label: host.to_string(),
        last_used_ms: 1_700_000_000_000,
        read_only: false,
        has_credential: false,
        token_name: None,
        fingerprint: None,
    }
}

fn labelled_row(label: &str) -> SavedServer {
    SavedServer {
        label: label.to_string(),
        ..row(A)
    }
}

fn forgets(verdict: &ServerLimitVerdict) -> Vec<String> {
    match verdict {
        ServerLimitVerdict::Allowed => Vec::new(),
        ServerLimitVerdict::Blocked { to_forget } => {
            to_forget.iter().map(SavedServer::endpoint).collect()
        }
    }
}

fn controller() -> (Arc<MockEntitlementRepository>, ProController) {
    let mock = Arc::new(MockEntitlementRepository::free());
    let repository = Arc::clone(&mock) as SharedEntitlementRepository;
    (mock, ProController::new(repository))
}

fn failure_log(controller: &ProController) -> Arc<Mutex<Vec<AppFailure>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    controller
        .core()
        .failures()
        .subscribe(move |failure: &AppFailure| {
            sink.lock().expect("the failure log").push(failure.clone());
        })
        .forget();
    seen
}

fn raised(log: &Arc<Mutex<Vec<AppFailure>>>) -> Vec<AppFailure> {
    log.lock().expect("the failure log").clone()
}

fn block_on<T>(fut: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a current-thread runtime")
        .block_on(fut)
}

#[test]
fn pro_may_keep_every_server_it_has_saved() {
    let saved = vec![row(A), row(B)];
    assert_eq!(
        check_server_limit(Entitlement::Pro, &saved, "c.example:1"),
        ServerLimitVerdict::Allowed
    );
}

#[test]
fn a_free_install_with_nothing_saved_may_connect() {
    assert_eq!(
        check_server_limit(Entitlement::Free, &[], A),
        ServerLimitVerdict::Allowed
    );
}

#[test]
fn a_free_install_may_reconnect_to_the_one_server_it_remembers() {
    assert_eq!(
        check_server_limit(Entitlement::Free, &[row(A)], A),
        ServerLimitVerdict::Allowed
    );
}

#[test]
fn a_free_install_reaching_for_a_second_server_is_blocked() {
    let verdict = check_server_limit(Entitlement::Free, &[row(A)], B);
    assert_eq!(forgets(&verdict), vec![A.to_string()]);
}

#[test]
fn a_blocked_verdict_never_asks_to_forget_the_server_being_connected_to() {
    let verdict = check_server_limit(Entitlement::Free, &[row(A), row(B)], A);
    assert_eq!(forgets(&verdict), vec![B.to_string()]);
}

#[test]
fn an_unsettled_purchase_is_judged_exactly_as_free() {
    assert_eq!(
        check_server_limit(Entitlement::Pending, &[row(A)], B),
        check_server_limit(Entitlement::Free, &[row(A)], B)
    );
    assert_eq!(
        check_server_limit(Entitlement::Pending, &[row(A)], A),
        ServerLimitVerdict::Allowed
    );
}

/// The saved row's pro tag reads [`row_is_beyond_free_tier`] while the tap gate
/// takes [`check_server_limit`]'s verdict: they must agree on every row, so the
/// two cannot drift apart silently.
#[test]
fn the_pro_tag_is_true_exactly_when_the_gate_blocks() {
    let two = vec![row(A), row(B)];
    let one = vec![row(A)];
    let cases: [(Entitlement, &[SavedServer]); 5] = [
        (Entitlement::Free, &two),
        (Entitlement::Free, &one),
        (Entitlement::Pro, &two),
        (Entitlement::Pending, &two),
        (Entitlement::Free, &[]),
    ];
    for (entitlement, saved) in cases {
        for endpoint in [A, B, "c.example:1"] {
            let blocked = matches!(
                check_server_limit(entitlement, saved, endpoint),
                ServerLimitVerdict::Blocked { .. }
            );
            assert_eq!(
                row_is_beyond_free_tier(entitlement, saved, endpoint),
                blocked,
                "{entitlement:?} over {} rows at {endpoint}",
                saved.len()
            );
        }
    }
}

#[test]
fn adding_an_unnamed_server_is_judged_by_whether_anything_is_saved_yet() {
    assert_eq!(
        check_new_server_limit(Entitlement::Pro, &[row(A)]),
        ServerLimitVerdict::Allowed
    );
    assert_eq!(
        check_new_server_limit(Entitlement::Free, &[]),
        ServerLimitVerdict::Allowed
    );
    let verdict = check_new_server_limit(Entitlement::Free, &[row(A)]);
    assert_eq!(forgets(&verdict), vec![A.to_string()]);
}

#[test]
fn refresh_publishes_what_the_store_answers_in_one_call() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    mock.set_entitlement(Entitlement::Pro);

    block_on(controller.refresh());

    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Pro);
    assert!(controller.is_pro_untracked());
    assert_eq!(mock.refresh_calls(), 1);
}

#[test]
fn a_landed_purchase_publishes_pro_and_records_its_outcome() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();

    let outcome = block_on(controller.purchase());

    assert_eq!(outcome, PurchaseOutcome::Purchased);
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Pro);
    assert_eq!(
        controller.last_outcome.get_untracked(),
        Some(PurchaseOutcome::Purchased)
    );
    assert_eq!(mock.purchase_calls(), 1);
    assert!(!controller.busy.get_untracked(), "the guard is released");
}

#[test]
fn a_cancelled_purchase_leaves_the_install_free_and_raises_nothing() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    let log = failure_log(&controller);
    mock.script_purchase(PurchaseOutcome::Cancelled);

    let outcome = block_on(controller.purchase());

    assert_eq!(outcome, PurchaseOutcome::Cancelled);
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Free);
    assert!(
        raised(&log).is_empty(),
        "a dismissed sheet is not a failure"
    );
}

#[test]
fn an_unsettled_purchase_publishes_pending_rather_than_pro() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    mock.script_purchase(PurchaseOutcome::Pending);

    let outcome = block_on(controller.purchase());

    assert_eq!(outcome, PurchaseOutcome::Pending);
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Pending);
    assert!(!controller.is_pro_untracked(), "pending unlocks nothing");
}

#[test]
fn a_failed_refresh_is_logged_never_announced_and_leaves_the_entitlement_alone() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    mock.set_entitlement(Entitlement::Pro);
    block_on(controller.refresh());
    let log = failure_log(&controller);
    mock.fail_next_refresh(AppFailure::Network("store unreachable".to_string()));

    block_on(controller.refresh());

    assert!(
        raised(&log).is_empty(),
        "nothing the user did failed, so nothing reaches the bridge: {:?}",
        raised(&log)
    );
    assert_eq!(
        controller.entitlement.get_untracked(),
        Entitlement::Pro,
        "an unreachable store must not downgrade a paying install"
    );
}

#[test]
fn a_failed_first_refresh_leaves_the_entitlement_unresolved_until_one_answers() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    assert!(!controller.resolved.get_untracked());
    assert!(controller.is_deciding(ProFeature::ServerMonitor));

    mock.fail_next_refresh(AppFailure::Network("store unreachable".to_string()));
    block_on(controller.refresh());

    assert!(
        !controller.resolved.get_untracked(),
        "a failed refresh is no answer: the cached Free stays a guess"
    );
    assert!(controller.is_deciding(ProFeature::ServerMonitor));

    block_on(controller.refresh());

    assert!(controller.resolved.get_untracked());
    assert!(!controller.is_deciding(ProFeature::ServerMonitor));
}

#[test]
fn a_cached_pro_is_never_deciding_even_before_the_first_refresh() {
    let _g = serial();
    let _ambient = setup();
    let mock = Arc::new(MockEntitlementRepository::pro());
    let controller = ProController::new(Arc::clone(&mock) as SharedEntitlementRepository);

    assert!(!controller.resolved.get_untracked());
    assert!(!controller.is_deciding(ProFeature::ServerMonitor));
    assert!(controller.can_use_untracked(ProFeature::ServerMonitor));
}

#[test]
fn a_landed_purchase_resolves_the_entitlement() {
    let _g = serial();
    let _ambient = setup();
    let (_mock, controller) = controller();

    block_on(controller.purchase());

    assert!(controller.resolved.get_untracked());
}

#[test]
fn a_failed_offer_lookup_settles_unavailable_and_announces_nothing() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    let log = failure_log(&controller);
    mock.fail_next_offer(AppFailure::Network("store unreachable".to_string()));

    block_on(controller.load_offer());

    assert!(
        controller.offer_settled.get_untracked(),
        "the lookup came back"
    );
    assert_eq!(controller.offer.get_untracked(), None);
    assert!(
        raised(&log).is_empty(),
        "the sheet's unavailable copy is the one thing said about it"
    );
}

#[test]
fn a_failed_purchase_answers_failed_without_reaching_the_sink() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    let log = failure_log(&controller);
    let failure = AppFailure::Network("store unreachable".to_string());
    mock.fail_next_purchase(failure.clone());

    let outcome = block_on(controller.purchase());

    assert_eq!(outcome, PurchaseOutcome::Failed(failure.user_message()));
    assert!(
        raised(&log).is_empty(),
        "the outcome carries the message; the sink stays silent so it is toasted once"
    );
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Free);
    assert!(!controller.busy.get_untracked(), "the guard is released");
}

#[test]
fn a_restore_that_finds_an_unsettled_purchase_answers_pending() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    mock.set_entitlement(Entitlement::Pending);

    let outcome = block_on(controller.restore());

    assert_eq!(outcome, RestoreOutcome::Pending);
    assert_eq!(
        controller.entitlement.get_untracked(),
        Entitlement::Pending,
        "published as what it is: taken, unsettled, unlocking nothing"
    );
}

#[test]
fn a_restore_with_no_store_answers_unavailable_and_never_nothing_to_restore() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    let log = failure_log(&controller);
    mock.script_restore_unavailable();

    let outcome = block_on(controller.restore());

    assert_eq!(outcome, RestoreOutcome::Unavailable);
    assert!(
        raised(&log).is_empty(),
        "no store was asked, so nothing failed"
    );
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Free);
    assert!(!controller.busy.get_untracked(), "the guard is released");
}

#[test]
fn restore_reaches_the_store_once_and_publishes_what_it_found() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    mock.set_entitlement(Entitlement::Pro);

    block_on(controller.restore());

    assert_eq!(mock.restore_calls(), 1);
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Pro);
}

#[test]
fn a_restore_that_finds_the_purchase_answers_restored() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    mock.set_entitlement(Entitlement::Pro);

    let outcome = block_on(controller.restore());

    assert_eq!(outcome, RestoreOutcome::Restored);
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Pro);
    assert_eq!(mock.restore_calls(), 1);
    assert!(!controller.busy.get_untracked(), "the guard is released");
}

#[test]
fn a_restore_that_finds_nothing_answers_nothing_to_restore() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    let log = failure_log(&controller);

    let outcome = block_on(controller.restore());

    assert_eq!(outcome, RestoreOutcome::NothingToRestore);
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Free);
    assert_eq!(mock.restore_calls(), 1);
    assert!(
        raised(&log).is_empty(),
        "an empty account is an answer, not a failure"
    );
}

#[test]
fn a_failed_restore_answers_failed_and_never_nothing_to_restore() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    mock.set_entitlement(Entitlement::Pro);
    block_on(controller.restore());
    let log = failure_log(&controller);
    let failure = AppFailure::Network("store unreachable".to_string());
    mock.fail_next_restore(failure.clone());

    let outcome = block_on(controller.restore());

    assert_eq!(outcome, RestoreOutcome::Failed(failure.user_message()));
    assert_eq!(raised(&log).len(), 1, "reported once, on the sink");
    assert_eq!(
        controller.entitlement.get_untracked(),
        Entitlement::Pro,
        "an unreachable store must not downgrade a paying install"
    );
    assert!(!controller.busy.get_untracked(), "the guard is released");
}

#[test]
fn a_restore_raised_while_one_is_in_flight_never_reaches_the_store() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();
    app_toasts().clear();

    block_on(controller.restore());
    // The mock resolves without ever yielding, so an overlapping call is
    // staged by holding the guard the first one would still be holding.
    controller.busy.set(true);
    let refused = block_on(controller.restore());

    assert_eq!(refused, RestoreOutcome::Busy);
    assert_eq!(mock.restore_calls(), 1, "the second call was refused");
    assert!(
        app_toasts().pending_untracked().is_empty(),
        "a refused overlap says nothing at all"
    );
}

#[test]
fn a_purchase_raised_while_one_is_in_flight_never_reaches_the_store() {
    let _g = serial();
    let _ambient = setup();
    let (mock, controller) = controller();

    block_on(controller.purchase());
    // The mock resolves without ever yielding, so an overlapping call is
    // staged by holding the guard the first one would still be holding.
    controller.busy.set(true);
    let refused = block_on(controller.purchase());

    assert_eq!(refused, PurchaseOutcome::Cancelled);
    assert_eq!(mock.purchase_calls(), 1, "the second call was refused");
}

#[test]
fn the_offer_is_published_only_once_looked_up() {
    let _g = serial();
    let _ambient = setup();
    let (_mock, controller) = controller();
    assert_eq!(controller.offer.get_untracked(), None);
    assert!(
        !controller.offer_settled.get_untracked(),
        "nothing has been asked yet, which a paywall renders as loading"
    );

    block_on(controller.load_offer());

    let offer = controller.offer.get_untracked().expect("the seeded offer");
    assert_eq!(offer.display_price, "$4.99");
    assert!(
        controller.offer_settled.get_untracked(),
        "the lookup landed"
    );
}

#[test]
fn the_controllers_verdict_reads_its_own_live_entitlement() {
    let _g = serial();
    let _ambient = setup();
    let (_mock, controller) = controller();
    let saved = vec![row(A)];

    assert_eq!(
        forgets(&controller.verdict_for(&saved, B)),
        vec![A.to_string()]
    );

    block_on(controller.purchase());

    assert_eq!(
        controller.verdict_for(&saved, B),
        ServerLimitVerdict::Allowed,
        "buying Pro lifts the limit without the caller re-reading anything"
    );
}

#[test]
fn app_init_publishes_the_pro_seam_and_fires_one_launch_refresh() {
    let _g = serial();
    let _ambient = setup();
    let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
    root.set_theme(Box::new(frust_glyph::baseline()));
    let mut logic: Logic = Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state)));
    let mut state = MuxrApp.init();
    let mut tcx = TextContext::new();

    let controller = expect_pro_controller();
    let mock = mock_entitlement().expect("the test seam publishes the scriptable store");
    assert_eq!(expect_entitlement_repository().cached(), Entitlement::Free);
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Free);

    pump_until(
        &mut root,
        &mut logic,
        &mut state,
        &mut tcx,
        RecScene::default(),
        || mock.refresh_calls() >= 1,
    );

    assert_eq!(mock.refresh_calls(), 1, "the launch refresh runs once");
    assert_eq!(controller.entitlement.get_untracked(), Entitlement::Free);
}

const SEEDED_UPGRADE: &str = "Upgrade \u{b7} $4.99";
const FORGET_HOME_RIG: &str = "Forget Home rig and connect";

const SCRIM_POINT: Point = Point::new(4.0, 4.0);

/// How many pump-and-settle rounds [`Sheet::flush`] runs — comfortably more
/// than the spawn → store answer → staged close → completion-frame chain needs.
const FLUSH_ROUNDS: usize = 4;

struct Sheet {
    nav: NavigatorController<AppState>,
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    pro: Arc<ProController>,
    mock: Arc<MockEntitlementRepository>,
    unlocked: Rc<Cell<usize>>,
    forgotten: Rc<Cell<usize>>,
}

impl Sheet {
    /// Mount the whole app's `pro` seam plus an empty overlay host, and drain
    /// `MuxrApp::init`'s launch refresh so a later script cannot race it.
    fn mount() -> Self {
        let state = MuxrApp.init();
        let pro = expect_pro_controller();
        let mock = mock_entitlement().expect("the test seam publishes the scriptable store");
        let nav: NavigatorController<AppState> = NavigatorController::new();
        let logic_nav = nav.clone();
        let logic: Logic = Box::new(move |_state: &mut AppState| {
            let overlay_nav = logic_nav.clone();
            any(navigator(&overlay_nav, || {
                any(SizedBox::<AppState>(
                    Some(f64::INFINITY),
                    Some(f64::INFINITY),
                ))
            }))
        });
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut sheet = Sheet {
            nav,
            root,
            logic,
            state,
            tcx: TextContext::new(),
            pro,
            mock,
            unlocked: Rc::new(Cell::new(0)),
            forgotten: Rc::new(Cell::new(0)),
        };
        let launch = Arc::clone(&sheet.mock);
        pump_until(
            &mut sheet.root,
            &mut sheet.logic,
            &mut sheet.state,
            &mut sheet.tcx,
            RecScene::default(),
            || launch.refresh_calls() >= 1,
        );
        sheet
    }

    fn open_for(&mut self, feature: ProFeature) {
        let unlocked = Rc::clone(&self.unlocked);
        show_upgrade_sheet_for(
            &self.nav,
            Arc::clone(&self.pro),
            feature,
            UpgradeContext {
                on_unlocked: Rc::new(move || unlocked.set(unlocked.get() + 1)),
                server_limit: None,
            },
        );
        self.flush();
    }

    fn open(&mut self, to_forget: Vec<SavedServer>) {
        let unlocked = Rc::clone(&self.unlocked);
        let forgotten = Rc::clone(&self.forgotten);
        let server_limit = (!to_forget.is_empty()).then(|| ServerLimitContext {
            to_forget,
            on_forget_and_connect: Rc::new(move || forgotten.set(forgotten.get() + 1)),
        });
        show_upgrade_sheet(
            &self.nav,
            Arc::clone(&self.pro),
            UpgradeContext {
                on_unlocked: Rc::new(move || unlocked.set(unlocked.get() + 1)),
                server_limit,
            },
        );
        self.flush();
    }

    /// Pump the UI-thread queue and settle the frames, then deliver the pop's
    /// result — see the [module docs](self) for the chain this carries.
    fn flush(&mut self) {
        let runtime = ReactiveRuntime::get().expect("flush: ReactiveRuntime::init must have run");
        for _ in 0..FLUSH_ROUNDS {
            runtime.pump_local();
            std::thread::sleep(Duration::from_millis(1));
            settle(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
            );
        }
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Move, SCRIM_POINT));
    }

    fn tap_label(&mut self, label: &str) {
        let point = node_center_by_label(&self.root, label).unwrap_or_else(|| {
            panic!(
                "nothing labelled {label:?}; labels on screen: {:?}",
                node_labels(&self.root)
            )
        });
        tap(&mut self.root, &mut self.state, point);
        self.flush();
    }

    fn labels(&self) -> Vec<String> {
        node_labels(&self.root)
    }

    fn values(&self) -> Vec<String> {
        node_values(&self.root)
    }

    /// Whether any action offers to buy — the one control an entitled or
    /// unsellable sheet must not carry.
    fn offers_upgrade(&self) -> bool {
        self.labels().iter().any(|l| l.starts_with("Upgrade"))
    }

    fn depth(&self) -> usize {
        self.nav.depth()
    }
}

#[test]
fn the_sheet_prints_the_stores_own_price_and_the_free_tier_actions() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open(Vec::new());

    assert_eq!(sheet.depth(), 2, "the sheet is a page of the overlay host");
    let values = sheet.values();
    assert!(
        values.iter().any(|v| v == UPGRADE_SHEET_TITLE),
        "{values:?}"
    );
    let labels = sheet.labels();
    for expected in [SEEDED_UPGRADE, RESTORE_LABEL, NOT_NOW_LABEL] {
        assert!(
            labels.iter().any(|l| l == expected),
            "{expected}: {labels:?}"
        );
    }
    assert!(
        !labels.iter().any(|l| l.starts_with("Forget")),
        "no server limit was passed, so nothing offers to forget: {labels:?}"
    );
}

#[test]
fn the_sheet_lists_each_feature_over_its_sub_line_with_restore_beside_not_now() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open(Vec::new());

    let values = sheet.values();
    let position = |wanted: &str| {
        values
            .iter()
            .position(|v| v == wanted)
            .unwrap_or_else(|| panic!("{wanted:?} is not on the sheet: {values:?}"))
    };
    position("One-time purchase. Yours on this account for good.");
    for (title, detail) in [
        ("Multiple servers", "Save several and switch between them."),
        (
            "Server monitor",
            "CPU, memory, disks, network and processes, live.",
        ),
        (ALL_THEMES_COPY, "The full set of colour schemes."),
    ] {
        assert!(position(title) < position(detail), "{values:?}");
    }
    let restore = node_center_by_label(&sheet.root, RESTORE_LABEL).expect("Restore");
    let not_now = node_center_by_label(&sheet.root, NOT_NOW_LABEL).expect("Not now");
    assert_eq!(restore.y, not_now.y, "the two share one line");
    assert!(restore.x < not_now.x);
    assert!(!sheet.labels().iter().any(|l| l == TRY_AGAIN_LABEL));
}

#[test]
fn a_failed_offer_lookup_offers_try_again_and_the_second_lookup_prices_the_button() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet
        .mock
        .fail_next_offer(AppFailure::Network("store unreachable".to_string()));

    sheet.open(Vec::new());

    let values = sheet.values();
    assert!(values.iter().any(|v| v == UNAVAILABLE_COPY), "{values:?}");
    assert!(!sheet.offers_upgrade(), "{:?}", sheet.labels());

    sheet.tap_label(TRY_AGAIN_LABEL);

    let labels = sheet.labels();
    assert!(labels.iter().any(|l| l == SEEDED_UPGRADE), "{labels:?}");
    assert!(!labels.iter().any(|l| l == TRY_AGAIN_LABEL), "{labels:?}");
    let values = sheet.values();
    assert!(!values.iter().any(|v| v == UNAVAILABLE_COPY), "{values:?}");
    assert_eq!(sheet.depth(), 2, "retrying keeps the sheet up");
    assert_eq!(sheet.mock.purchase_calls(), 0);
}

#[test]
fn a_landed_purchase_closes_the_sheet_and_unlocks_exactly_once() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.open(Vec::new());

    sheet.tap_label(SEEDED_UPGRADE);

    assert_eq!(sheet.depth(), 1, "the sheet closed behind the purchase");
    assert_eq!(sheet.mock.purchase_calls(), 1);
    assert_eq!(
        sheet.unlocked.get(),
        1,
        "the follow-on runs once, on the exit's completion frame"
    );
}

#[test]
fn a_cancelled_purchase_leaves_the_sheet_up_and_unlocks_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.mock.script_purchase(PurchaseOutcome::Cancelled);
    sheet.open(Vec::new());

    sheet.tap_label(SEEDED_UPGRADE);

    assert_eq!(
        sheet.mock.purchase_calls(),
        1,
        "the tap did reach the store"
    );
    assert_eq!(
        sheet.depth(),
        2,
        "a dismissed store sheet is not an answer — the paywall stays"
    );
    assert_eq!(sheet.unlocked.get(), 0);
}

#[test]
fn an_unsettled_purchase_says_so_and_closes_without_unlocking() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    app_toasts().clear();
    sheet.mock.script_purchase(PurchaseOutcome::Pending);
    sheet.open(Vec::new());

    sheet.tap_label(SEEDED_UPGRADE);

    let toasts = app_toasts().pending();
    assert!(toasts.iter().any(|t| t == PENDING_TOAST), "{toasts:?}");
    assert_eq!(sheet.depth(), 1);
    assert_eq!(sheet.unlocked.get(), 0, "pending unlocks nothing");
}

#[test]
fn a_store_that_cannot_sell_here_says_so_instead_of_offering_a_price() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.mock.script_offer(None);

    sheet.open(Vec::new());

    let values = sheet.values();
    assert!(values.iter().any(|v| v == UNAVAILABLE_COPY), "{values:?}");
    assert!(!sheet.offers_upgrade(), "{:?}", sheet.labels());
    assert!(
        sheet.labels().iter().any(|l| l == TRY_AGAIN_LABEL),
        "{:?}",
        sheet.labels()
    );
    assert!(
        sheet.labels().iter().any(|l| l == RESTORE_LABEL),
        "a purchase made elsewhere can still be restored: {:?}",
        sheet.labels()
    );
}

#[test]
fn the_server_limit_context_names_the_one_row_it_would_forget() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open(vec![labelled_row("Home rig")]);

    let labels = sheet.labels();
    assert!(labels.iter().any(|l| l == FORGET_HOME_RIG), "{labels:?}");
}

#[test]
fn forgetting_and_connecting_closes_the_sheet_and_retries_exactly_once() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.open(vec![labelled_row("Home rig")]);

    sheet.tap_label(FORGET_HOME_RIG);

    assert_eq!(sheet.depth(), 1, "the sheet closed behind the retry");
    assert_eq!(sheet.forgotten.get(), 1);
    assert_eq!(
        sheet.unlocked.get(),
        0,
        "forgetting a row is not a purchase"
    );
}

#[test]
fn a_restore_that_finds_the_purchase_closes_the_sheet_and_unlocks() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.open(Vec::new());
    // Scripted *after* the open: the sheet has to raise itself against a free
    // install, or it would render its entitled body and offer no Restore.
    sheet.mock.set_entitlement(Entitlement::Pro);

    sheet.tap_label(RESTORE_LABEL);

    assert_eq!(sheet.mock.restore_calls(), 1);
    assert_eq!(sheet.depth(), 1);
    assert_eq!(sheet.unlocked.get(), 1);
}

#[test]
fn a_restore_that_finds_nothing_says_so_and_leaves_the_sheet_up() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    app_toasts().clear();
    sheet.open(Vec::new());

    sheet.tap_label(RESTORE_LABEL);

    let toasts = app_toasts().pending();
    assert!(
        toasts.iter().any(|t| t == NOTHING_TO_RESTORE_TOAST),
        "{toasts:?}"
    );
    assert_eq!(sheet.depth(), 2, "the paywall stays up to buy from");
    assert_eq!(sheet.unlocked.get(), 0);
}

#[test]
fn a_restore_the_store_refused_toasts_the_failure_and_never_the_empty_account() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    app_toasts().clear();
    let log = failure_log(&sheet.pro);
    sheet.open(Vec::new());
    let failure = AppFailure::Network("store unreachable".to_string());
    sheet.mock.fail_next_restore(failure.clone());

    sheet.tap_label(RESTORE_LABEL);

    assert_eq!(raised(&log).len(), 1, "reported once, on the sink");
    assert_eq!(
        app_toasts().pending(),
        vec![failure.user_message()],
        "the app's failure bridge announced it, and nothing else did"
    );
    assert_eq!(sheet.depth(), 2, "the paywall stays up");
    assert_eq!(sheet.unlocked.get(), 0);
}

#[test]
fn a_purchase_the_store_refused_is_toasted_exactly_once() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    app_toasts().clear();
    let log = failure_log(&sheet.pro);
    sheet.open(Vec::new());
    let failure = AppFailure::Network("store unreachable".to_string());
    sheet.mock.fail_next_purchase(failure.clone());

    sheet.tap_label(SEEDED_UPGRADE);

    assert_eq!(
        app_toasts().pending(),
        vec![failure.user_message()],
        "the sheet announced it, and the app's failure bridge did not double it"
    );
    assert!(
        raised(&log).is_empty(),
        "the purchase run stays off the sink"
    );
    assert_eq!(sheet.depth(), 2, "the paywall stays up");
    assert_eq!(sheet.unlocked.get(), 0);
}

#[test]
fn a_restore_that_finds_an_unsettled_purchase_says_so_and_closes_without_unlocking() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    app_toasts().clear();
    sheet.mock.set_entitlement(Entitlement::Pending);
    sheet.open(Vec::new());

    sheet.tap_label(RESTORE_LABEL);

    let toasts = app_toasts().pending();
    assert!(toasts.iter().any(|t| t == PENDING_TOAST), "{toasts:?}");
    assert!(
        !toasts.iter().any(|t| t == NOTHING_TO_RESTORE_TOAST),
        "a pending purchase is not an empty account: {toasts:?}"
    );
    assert_eq!(sheet.depth(), 1, "closed, as a pending purchase closes it");
    assert_eq!(sheet.unlocked.get(), 0, "pending unlocks nothing");
}

#[test]
fn a_restore_with_no_store_says_purchases_are_unavailable_and_leaves_the_sheet_up() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    app_toasts().clear();
    sheet.mock.script_restore_unavailable();
    sheet.open(Vec::new());

    sheet.tap_label(RESTORE_LABEL);

    let toasts = app_toasts().pending();
    assert_eq!(toasts, vec![UNAVAILABLE_COPY.to_string()], "{toasts:?}");
    assert_eq!(sheet.depth(), 2, "the paywall stays up");
    assert_eq!(sheet.unlocked.get(), 0);
}

#[test]
fn an_entitled_install_is_told_it_is_entitled_and_offered_nothing_to_buy() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.mock.set_entitlement(Entitlement::Pro);
    block_on(sheet.pro.refresh());

    sheet.open(Vec::new());

    let labels = sheet.labels();
    assert!(!sheet.offers_upgrade(), "{labels:?}");
    assert!(
        !labels.iter().any(|l| l == RESTORE_LABEL),
        "nothing left to restore: {labels:?}"
    );
    assert!(labels.iter().any(|l| l == NOT_NOW_LABEL), "{labels:?}");
}

#[test]
fn not_now_closes_the_sheet_and_runs_no_callback() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.open(vec![labelled_row("Home rig")]);

    sheet.tap_label(NOT_NOW_LABEL);

    assert_eq!(sheet.depth(), 1);
    assert_eq!(sheet.unlocked.get(), 0);
    assert_eq!(sheet.forgotten.get(), 0);
}

#[test]
fn the_develop_marker_selects_the_develop_repository_only_outside_tests_and_mock_iap() {
    use muxr::features::pro::di::{EntitlementSource, is_develop_marker, select_source};
    assert_eq!(
        select_source(false, false, Some("develop")),
        EntitlementSource::Develop
    );
    assert_eq!(
        select_source(false, false, None),
        EntitlementSource::Platform
    );
    assert_eq!(
        select_source(false, false, Some("production")),
        EntitlementSource::Platform
    );
    assert_eq!(
        select_source(true, false, Some("develop")),
        EntitlementSource::Mock
    );
    assert_eq!(
        select_source(false, true, Some("develop")),
        EntitlementSource::Mock
    );
    assert!(is_develop_marker(Some("develop")));
    assert!(!is_develop_marker(None));
}

#[test]
fn the_develop_repository_reports_pro_and_never_reaches_a_store() {
    use muxr::features::pro::data::repositories::DevelopEntitlementRepository;
    use muxr::features::pro::domain::entities::RestoreResult;
    use muxr::features::pro::domain::repositories::EntitlementRepository;
    let repo = DevelopEntitlementRepository;
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    assert_eq!(repo.cached(), Entitlement::Pro);
    assert_eq!(rt.block_on(repo.refresh()), Ok(Entitlement::Pro));
    assert_eq!(rt.block_on(repo.purchase()), Ok(PurchaseOutcome::Purchased));
    assert_eq!(
        rt.block_on(repo.restore()),
        Ok(RestoreResult::Found(Entitlement::Pro))
    );
}

fn position_of(values: &[String], wanted: &str) -> usize {
    values
        .iter()
        .position(|v| v == wanted)
        .unwrap_or_else(|| panic!("{wanted:?} missing from {values:?}"))
}

#[test]
fn the_monitor_is_usable_only_by_pro_and_follows_the_entitlement() {
    let (mock, controller) = controller();
    assert!(!controller.can_use_untracked(ProFeature::ServerMonitor));

    mock.set_entitlement(Entitlement::Pending);
    block_on(controller.refresh());
    assert!(!controller.can_use_untracked(ProFeature::ServerMonitor));

    mock.set_entitlement(Entitlement::Pro);
    block_on(controller.refresh());
    assert!(controller.can_use_untracked(ProFeature::ServerMonitor));
    assert!(controller.can_use(ProFeature::ServerMonitor));

    mock.set_entitlement(Entitlement::Free);
    block_on(controller.refresh());
    assert!(!controller.can_use_untracked(ProFeature::ServerMonitor));
}

#[test]
fn opened_for_the_monitor_the_sheet_lists_it_before_multiple_servers() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open_for(ProFeature::ServerMonitor);

    let values = sheet.values();
    assert!(
        position_of(&values, "Server monitor") < position_of(&values, "Multiple servers"),
        "{values:?}"
    );
    assert!(
        values
            .iter()
            .any(|v| v == "CPU, memory, disks, network and processes, live."),
        "{values:?}"
    );
    let labels = sheet.labels();
    for expected in [SEEDED_UPGRADE, RESTORE_LABEL, NOT_NOW_LABEL] {
        assert!(labels.iter().any(|l| l == expected), "{labels:?}");
    }
}

#[test]
fn opened_the_old_way_the_sheet_lists_the_monitor_after_multiple_servers() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open(Vec::new());

    let values = sheet.values();
    assert!(
        position_of(&values, "Multiple servers") < position_of(&values, "Server monitor"),
        "{values:?}"
    );
}

#[test]
fn a_purchase_from_the_monitor_sheet_unlocks_exactly_once() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();
    sheet.open_for(ProFeature::ServerMonitor);

    sheet.tap_label(SEEDED_UPGRADE);

    assert_eq!(sheet.depth(), 1);
    assert_eq!(sheet.unlocked.get(), 1);
    assert!(sheet.pro.can_use_untracked(ProFeature::ServerMonitor));
}

#[test]
fn the_teaser_flag_is_per_install_and_published_by_the_composition_root() {
    let _g = serial();
    let _ambient = setup();
    let _state = MuxrApp.init();

    let store = expect_monitor_teaser_store();
    assert!(!store.is_dismissed());
    store.dismiss();
    assert!(expect_monitor_teaser_store().is_dismissed());
}

#[test]
fn a_dismissed_teaser_reads_dismissed_from_a_fresh_store_over_the_same_backing() {
    let first = MockMonitorTeaserStore::new();
    assert!(!first.is_dismissed());
    first.dismiss();

    let relaunched = MockMonitorTeaserStore::sharing_backing_with(&first);
    assert!(relaunched.is_dismissed());
}

const MULTIPLE_SERVERS: &str = "Multiple servers";
const SERVER_MONITOR: &str = "Server monitor";

fn benefit_order(values: &[String]) -> [usize; 3] {
    [ALL_THEMES_COPY, MULTIPLE_SERVERS, SERVER_MONITOR].map(|label| position_of(values, label))
}

#[test]
fn opened_for_themes_the_sheet_lists_all_three_benefits_with_all_themes_first() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open_for(ProFeature::Themes);

    let values = sheet.values();
    let [themes, servers, monitor] = benefit_order(&values);
    assert!(themes < servers && themes < monitor, "{values:?}");
    assert!(
        values
            .iter()
            .any(|v| v == "The full set of colour schemes."),
        "{values:?}"
    );
}

#[test]
fn opened_for_the_monitor_the_sheet_still_leads_with_it_and_lists_themes_too() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open_for(ProFeature::ServerMonitor);

    let values = sheet.values();
    let [themes, _, monitor] = benefit_order(&values);
    assert!(monitor < themes, "{values:?}");
}

#[test]
fn opened_for_multiple_servers_the_sheet_still_leads_with_it_and_lists_themes_too() {
    let _g = serial();
    let _ambient = setup();
    let mut sheet = Sheet::mount();

    sheet.open(Vec::new());

    let values = sheet.values();
    let [themes, servers, _] = benefit_order(&values);
    assert!(servers < themes, "{values:?}");
}

#[test]
fn themes_are_a_pro_feature_that_follows_the_entitlement() {
    let (mock, controller) = controller();
    assert!(!controller.can_use_untracked(ProFeature::Themes));

    mock.set_entitlement(Entitlement::Pro);
    block_on(controller.refresh());
    assert!(controller.can_use_untracked(ProFeature::Themes));
}

#[test]
fn the_theme_fallback_is_the_catalogues_default_theme() {
    assert_eq!(FALLBACK_THEME_ID, DEFAULT_THEME_ID);
}

#[test]
fn the_rule_reads_the_catalogues_own_free_list() {
    assert_eq!(
        effective_theme_id("gruvbox-dark", is_free("gruvbox-dark"), Entitlement::Free),
        "gruvbox-dark"
    );
    assert_eq!(
        effective_theme_id("dracula", is_free("dracula"), Entitlement::Free),
        DEFAULT_THEME_ID
    );
}

#[test]
fn an_entitlement_listener_hears_each_change_once_and_never_a_repeat() {
    let (mock, controller) = controller();
    let heard: Arc<Mutex<Vec<Entitlement>>> = Arc::default();
    let sink = Arc::clone(&heard);
    controller.on_entitlement_change(move |entitlement| {
        sink.lock().expect("listener log").push(entitlement);
    });

    block_on(controller.refresh());
    assert!(
        heard.lock().expect("listener log").is_empty(),
        "Free to Free is no change"
    );

    mock.set_entitlement(Entitlement::Pro);
    block_on(controller.refresh());
    block_on(controller.refresh());
    mock.set_entitlement(Entitlement::Free);
    block_on(controller.refresh());

    assert_eq!(
        *heard.lock().expect("listener log"),
        vec![Entitlement::Pro, Entitlement::Free]
    );
}

#[test]
fn a_landed_purchase_is_heard_by_the_entitlement_listener() {
    let (_mock, controller) = controller();
    let heard: Arc<Mutex<Vec<Entitlement>>> = Arc::default();
    let sink = Arc::clone(&heard);
    controller.on_entitlement_change(move |entitlement| {
        sink.lock().expect("listener log").push(entitlement);
    });

    assert_eq!(block_on(controller.purchase()), PurchaseOutcome::Purchased);

    assert_eq!(*heard.lock().expect("listener log"), vec![Entitlement::Pro]);
}
