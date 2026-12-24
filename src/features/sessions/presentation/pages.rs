//! The `/sessions` route: the session list and every action a row, the detail or a sheet can take.
//! Every push goes through [`Actions`], which pauses the controller's mock poll first; both cadence
//! loops re-resolve `layout_refresh_secs` before every sleep.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use clean_signals_frust::{use_controller, use_failure_listener};
use frust::{
    AnyView, Axis, Component, CrossAxisAlignment, EitherOf4, FlexView, Get, GetUntracked,
    NavigatorController, Owner, RwSignal, Set, Stack, View, WindowMetrics, WithUntracked, any,
    component, flexible, inflexible, on_cleanup, scroll_view, spawn_local, use_context,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::sync::{Notify, broadcast};

use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller};
use crate::failure::AppFailure;
use crate::features::attention::di::{
    AttentionController, WaitingAgent, expect_attention_controller,
};
use crate::features::connect::di::{KeyringHandle, expect_keyring};
use crate::features::monitor::di::{VitalsSummaryController, expect_vitals_summary};
use crate::features::pro::di::{
    SharedMonitorTeaserStore, expect_monitor_teaser_store, expect_pro_controller,
};
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::UpgradeContext;
use crate::features::pro::presentation::controller::ProController;
use crate::features::pro::presentation::widgets::upgrade_sheet::show_upgrade_sheet_for;
use crate::features::servers::di::{SwitchGate, phone_gate, stage_settled, use_servers_controller};
use crate::features::servers::domain::entities::PageSnapshot;
use crate::features::servers::presentation::controller::ServersSwitcherController;
use crate::features::sessions::di::{
    SharedGroupCollapseRepository, ShellSessions, expect_group_collapse_repository,
    expect_sessions_repository, join_shell_sessions, leave_page_sessions, note_session_opened,
    offer_page_sessions, take_info_sheet_reopen,
};
use crate::features::sessions::domain::entities::{Session, SessionAgent, SessionBackend};
use crate::features::sessions::domain::groups::{BackendGroup, group_by_backend};
use crate::features::sessions::domain::home::build_home;
use crate::features::settings::di::{SharedPreferencesRepository, expect_preferences_repository};
use crate::net::wake::WakeReason;
use crate::responsive::Responsive;
use crate::routes::{
    CONNECT_LOCATION, MONITOR_ROUTE, Nav, SETTINGS_ROUTE, TERMINAL_PANE_QUERY_KEY,
    TERMINAL_SESSION_QUERY_KEY, TERMINAL_SPACE_QUERY_KEY, TERMINAL_TAB_QUERY_KEY,
    TERMINAL_VIEW_ONLY, TERMINAL_VIEW_QUERY_KEY, app_nav, sessions_back_signal,
};
use crate::ui::dialogs::{confirm_dialog, name_input_dialog};
use crate::ui::palette::Palette;
use crate::ui::splash::loading::loading_sequence;
use crate::ui::toasts::app_toasts;

use super::controllers::{ConnectionTrouble, POLL_PERIOD_SECS, SessionsController, each_wake};
use super::heartbeat::{self, HeartbeatState};
use super::widgets::{self, Access, HomeList, LiveVitals, LoadPhase, NeedsYou};

pub use super::widgets::{DISMISS_LABEL, STALE_SUFFIX, TEASER_TEXT, TEASER_VALUE, VITALS_LABEL};

/// The route this screen attaches into; the session id rides as a query param.
const TERMINAL_ROUTE: &str = "/terminal";
const READ_ONLY_TOAST: &str =
    "Read-only session \u{2014} reconnect with a read-write token to change this";

const DISCONNECT_TITLE: &str = "Disconnect from server?";
const DISCONNECT_CONFIRM_LABEL: &str = "Disconnect";
const DISCONNECT_UNKNOWN_HOST: &str = "this server";

/// Fixes the loading rain's whole field, so a replay paints the identical drops frame for frame.
const LOADING_RAIN_SEED: u64 = 0x6D75_7872;

static LOADING_RAIN: AtomicBool = AtomicBool::new(true);

/// How often a deferred rain arm re-checks that the switcher stage has settled.
const RAIN_SETTLE_POLL: Duration = Duration::from_millis(50);

static RAIN_ARMS: AtomicUsize = AtomicUsize::new(0);

pub fn deferred_rain_arms_for_tests() -> usize {
    RAIN_ARMS.load(Ordering::SeqCst)
}

static RAIN_BUILDS: AtomicUsize = AtomicUsize::new(0);

pub fn rain_overlay_builds_for_tests() -> usize {
    RAIN_BUILDS.load(Ordering::SeqCst)
}

/// Opts the process out of the loading rain: page-level suites tap under a pinned frame clock an overlay never advances.
pub fn set_loading_rain_for_tests(enabled: bool) {
    LOADING_RAIN.store(enabled, Ordering::Relaxed);
}

/// What a body slot is handed: the page's own handles, none of them workbench types.
#[derive(Clone)]
pub struct BodyInput {
    pub actions: Actions,
    pub connection: Arc<ConnectionController>,
    pub rule: Responsive,
}

/// Answers the view to show in place of the Tablet master-detail body, or `None` to keep it.
pub type BodySlot = Rc<dyn Fn(&BodyInput) -> Option<AnyView<SessionsState>>>;

thread_local! {
    /// The mounted page's Go to signal, with the number of the mount that set it.
    static GOTO: Cell<Option<(u64, RwSignal<u64>)>> = const { Cell::new(None) };
}

static GOTO_MOUNTS: AtomicU64 = AtomicU64::new(0);

/// Asks the mounted `/sessions` page to open Go to; nothing without one.
pub fn request_goto() {
    if let Some((_, asked)) = GOTO.get()
        && let Some(count) = asked.try_get_untracked()
    {
        asked.set(count + 1);
    }
}

/// Registers this mount's signal for as long as it lives.
fn goto_signal() -> RwSignal<u64> {
    let mount = GOTO_MOUNTS.fetch_add(1, Ordering::SeqCst);
    let asked = RwSignal::new(0);
    GOTO.set(Some((mount, asked)));
    on_cleanup(move || {
        if GOTO.get().is_some_and(|(at, _)| at == mount) {
            GOTO.set(None);
        }
    });
    asked
}

thread_local! {
    static BODY_SLOT: RefCell<Option<BodySlot>> = const { RefCell::new(None) };
}

pub fn install_body_slot(slot: BodySlot) {
    BODY_SLOT.with(|cell| *cell.borrow_mut() = Some(slot));
}

fn body_from_slot(input: &BodyInput) -> Option<AnyView<SessionsState>> {
    let slot = BODY_SLOT.with(|cell| cell.borrow().clone())?;
    slot(input)
}

pub fn sessions_page(
    controller: NavigatorController<AppState>,
    overlays: NavigatorController<AppState>,
) -> impl View<AppState> {
    component(SessionsScreen {
        nav: controller,
        overlays,
    })
}

pub struct SessionsScreen {
    nav: NavigatorController<AppState>,
    overlays: NavigatorController<AppState>,
}

pub struct SessionsState {
    pub actions: Actions,
    pub connection: Arc<ConnectionController>,
    /// The server switcher, when the shell provided one: the poll pauses while the Tablet's stage is
    /// open (it covers this screen without moving a navigator).
    pub(super) switcher: Option<Arc<ServersSwitcherController>>,
    switch_gate: SwitchGate,
    /// What the notice's Servers action opens; `None` without a switcher.
    server_sheet: Option<widgets::ServerSheetEnv>,
    held_dial: HeldDial,
    goto_asked: RwSignal<u64>,
    goto_seen: u64,
    goto_switch: widgets::GotoSwitch,
    attention: Arc<AttentionController>,
    pub(super) heartbeat: HeartbeatState,
    pub(super) back: BackConfirm,
    pub(super) loading_done: RwSignal<bool>,
    /// The overlay's picture, fixed when `build` first sees the release settled; the live band stays live.
    loading_snapshot: Option<(Vec<Session>, bool)>,
    rain: bool,
    seen_epoch: u64,
    /// Sticky: whether this mount has ever seen the connection up, as opposed to a first connect.
    has_connected: bool,
    seeded: Option<String>,
    seeded_gen: u64,
    seeded_page: Option<Arc<PageSnapshot>>,
    /// Generation of the deferred rain arm: every restart bumps it, so a stale arm task does nothing.
    rain_generation: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    /// Bumped when the close tail ends, so a build resumes the poll the tail held paused.
    tail_wake: RwSignal<u64>,
    tail_watch: Arc<AtomicBool>,
    vitals: VitalsRow,
    collapse: CollapseMemory,
    /// The Tablet detail's tab chip pick and the session it was made in; a new selection drops it.
    tab_pick: RwSignal<Option<(String, u32)>>,
}

/// The collapsed backend groups of the Tablet column, loaded per server and
/// saved on every toggle.
struct CollapseMemory {
    repository: SharedGroupCollapseRepository,
    endpoint: Option<String>,
    collapsed: RwSignal<Vec<SessionBackend>>,
}

impl CollapseMemory {
    fn load(repository: SharedGroupCollapseRepository, endpoint: Option<String>) -> Self {
        let collapsed = endpoint
            .as_deref()
            .map(|endpoint| repository.load(endpoint))
            .unwrap_or_default();
        Self {
            repository,
            endpoint,
            collapsed: RwSignal::new(collapsed),
        }
    }

    /// Re-reads the store when the shown server changed; writes only on a real difference, so a
    /// build converges.
    fn follow(&mut self, endpoint: Option<String>) {
        if endpoint == self.endpoint {
            return;
        }
        let collapsed = endpoint
            .as_deref()
            .map(|endpoint| self.repository.load(endpoint))
            .unwrap_or_default();
        self.endpoint = endpoint;
        if collapsed != self.collapsed.get_untracked() {
            self.collapsed.set(collapsed);
        }
    }

    fn toggle(&self, backend: SessionBackend) {
        let collapsed = toggled(&self.collapsed.get_untracked(), backend);
        if let Some(endpoint) = &self.endpoint {
            self.repository.save(endpoint, &collapsed);
        }
        self.collapsed.set(collapsed);
    }
}

fn toggled(collapsed: &[SessionBackend], backend: SessionBackend) -> Vec<SessionBackend> {
    if collapsed.contains(&backend) {
        collapsed
            .iter()
            .copied()
            .filter(|b| *b != backend)
            .collect()
    } else {
        collapsed.iter().copied().chain([backend]).collect()
    }
}

/// The served backends a create can land on, in display order; zellij when the server advertises none.
fn creatable_backends(available: &[SessionBackend]) -> Vec<SessionBackend> {
    if available.is_empty() {
        return vec![SessionBackend::Zellij];
    }
    group_by_backend(&[], available)
        .into_iter()
        .filter(BackendGroup::can_create)
        .map(|group| group.backend)
        .collect()
}

/// The backend a create without a group behind it lands on: the first available one that offers a
/// create, zellij when the server advertises none, and `None` when every advertised one refuses.
pub(super) fn default_backend(available: &[SessionBackend]) -> Option<SessionBackend> {
    if available.is_empty() {
        return Some(SessionBackend::Zellij);
    }
    group_by_backend(&[], available)
        .into_iter()
        .find(BackendGroup::can_create)
        .map(|group| group.backend)
}

/// The inputs of the Tablet vitals row and of the phone's health notice. A route pushed past `/sessions` without [`Actions`] covers it too, once it was seen on top.
struct VitalsRow {
    pro: Arc<ProController>,
    teaser: SharedMonitorTeaserStore,
    dismissed: RwSignal<bool>,
    seen_on_route: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VitalsForm {
    Live,
    Teaser,
}

/// This screen's one counted `start` on the app-scoped summary, so starts and stops stay balanced.
/// A push covers from its pre-push depth until the stack has grown past it and come back.
struct VitalsHold {
    summary: Arc<VitalsSummaryController>,
    held: AtomicBool,
    covered_at: AtomicUsize,
    landed: AtomicBool,
}

const UNCOVERED: usize = usize::MAX;

impl VitalsHold {
    fn new(summary: Arc<VitalsSummaryController>) -> Self {
        Self {
            summary,
            held: AtomicBool::new(false),
            covered_at: AtomicUsize::new(UNCOVERED),
            landed: AtomicBool::new(false),
        }
    }

    fn cover(&self, depth: usize) {
        self.release();
        self.landed.store(false, Ordering::SeqCst);
        self.covered_at.store(depth, Ordering::SeqCst);
    }

    fn is_covered(&self, depth: usize) -> bool {
        let mark = self.covered_at.load(Ordering::SeqCst);
        if mark == UNCOVERED {
            return false;
        }
        if depth > mark {
            self.landed.store(true, Ordering::SeqCst);
            return true;
        }
        if self.landed.load(Ordering::SeqCst) {
            self.covered_at.store(UNCOVERED, Ordering::SeqCst);
            return false;
        }
        true
    }

    fn hold(&self) {
        if !self.held.swap(true, Ordering::SeqCst) {
            self.summary.start();
        }
    }

    fn release(&self) {
        if self.held.swap(false, Ordering::SeqCst) {
            self.summary.stop();
        }
    }
}

/// The phone's watch on a switch that shows no saved page while it dials.
struct HeldDial {
    dialing: bool,
    failures: BTreeMap<String, String>,
    held_failures: u64,
}

impl HeldDial {
    fn new(switcher: Option<&ServersSwitcherController>) -> Self {
        Self {
            dialing: false,
            failures: switcher
                .map(|switcher| switcher.failures.get_untracked())
                .unwrap_or_default(),
            held_failures: switcher.map_or(0, |switcher| switcher.held_failures.get_untracked()),
        }
    }

    /// Whether a dial failed since the last build; one frame may hold a whole dial, which only its
    /// new failure tells.
    fn failed(&mut self, dialing: bool, failures: BTreeMap<String, String>) -> bool {
        let fresh = failures
            .iter()
            .any(|(at, _)| !self.failures.contains_key(at));
        self.failures = failures;
        let ended = std::mem::replace(&mut self.dialing, dialing) && !dialing;
        !dialing && (ended || fresh)
    }

    /// Whether the switcher gave up on a switch it had no page for since the last build.
    fn refused(&mut self, held_failures: u64) -> bool {
        std::mem::replace(&mut self.held_failures, held_failures) != held_failures
    }
}

/// What a back press on `/sessions` means to this screen.
///
/// Plain state, not signals: read and written from `Component::build`, where a tracked write
/// would re-dirty the frame that made it.
pub(super) struct BackConfirm {
    signal: Rc<Cell<u64>>,
    /// Generation already answered; seeded from the cell so a mount answers only its own presses.
    answered: u64,
    confirming_at: Option<usize>,
}

impl BackConfirm {
    fn new() -> Self {
        let signal = sessions_back_signal();
        let answered = signal.get();
        BackConfirm {
            signal,
            answered,
            confirming_at: None,
        }
    }

    /// Whether a back press has landed since the last call; asked once per `build`.
    ///
    /// Answers `true` at most once per bump: `build` reruns several times per frame, so the generation
    /// is banked before the answer. A bump while a confirmation is up is banked and swallowed: the root
    /// host claims the back press ahead of the route navigator.
    fn take_request(&mut self, depth: usize) -> bool {
        if let Some(mark) = self.confirming_at
            && depth <= mark
        {
            self.confirming_at = None;
        }
        let generation = self.signal.get();
        if generation == self.answered {
            return false;
        }
        self.answered = generation;
        if self.confirming_at.is_some() {
            return false;
        }
        self.confirming_at = Some(depth);
        true
    }
}

/// Cloneable: a card's gesture reaches these through `&mut SessionsState`, while a sheet row
/// (a page on the app's navigator) captures a clone and calls the same method.
#[derive(Clone)]
pub struct Actions {
    pub nav: NavigatorController<AppState>,
    pub overlays: NavigatorController<AppState>,
    pub app_nav: Nav,
    pub controller: Arc<SessionsController>,
    pub keyring: KeyringHandle,
    vitals: Arc<VitalsHold>,
}

/// Resolves the live session-poll cadence (`layout_refresh_secs`) through the one `preferences`
/// handle `init` resolves; falls back to [`POLL_PERIOD_SECS`] on a read failure.
pub async fn resolve_poll_interval(preferences: &SharedPreferencesRepository) -> Duration {
    let secs = preferences
        .load_preferences()
        .await
        .map(|prefs| prefs.poll.layout_refresh_secs)
        .unwrap_or(POLL_PERIOD_SECS);
    Duration::from_secs(u64::from(secs))
}

/// Arms the loading rain once the switcher stage has settled, provided the restarted first load has
/// not settled and no later restart or unmount superseded this `generation`.
fn spawn_deferred_rain(state: &SessionsState, generation: u64) {
    let current = Arc::clone(&state.rain_generation);
    let alive = Arc::clone(&state.alive);
    let switcher = state.switcher.clone();
    let first_load_settled = state.actions.controller.first_load_settled;
    let loading_done = state.loading_done;
    let fenced =
        move || !alive.load(Ordering::SeqCst) || current.load(Ordering::SeqCst) != generation;
    spawn_local(async move {
        loop {
            clean_signals::time::sleep(RAIN_SETTLE_POLL).await;
            if fenced() {
                return;
            }
            let open = switcher.as_ref().is_some_and(|s| s.open.get_untracked());
            if !open && stage_settled() {
                break;
            }
        }
        if first_load_settled.get_untracked() {
            return;
        }
        RAIN_ARMS.fetch_add(1, Ordering::SeqCst);
        loading_done.set(false);
    });
}

/// Waits out the stage's close tail, then wakes a rebuild so the poll resumes. One task at a time.
fn spawn_tail_watch(state: &SessionsState) {
    if state.tail_watch.swap(true, Ordering::SeqCst) {
        return;
    }
    let watching = Arc::clone(&state.tail_watch);
    let alive = Arc::clone(&state.alive);
    let switcher = state.switcher.clone();
    let wake = state.tail_wake;
    spawn_local(async move {
        loop {
            clean_signals::time::sleep(RAIN_SETTLE_POLL).await;
            let reopened = switcher.as_ref().is_some_and(|s| s.open.get_untracked());
            if !alive.load(Ordering::SeqCst) || reopened {
                watching.store(false, Ordering::SeqCst);
                return;
            }
            if stage_settled() {
                watching.store(false, Ordering::SeqCst);
                wake.set(wake.get_untracked() + 1);
                return;
            }
        }
    });
}

/// Starts a self-rescheduling loop running `tick`, re-resolving [`resolve_poll_interval`] before every
/// sleep. Must run where a reactive `Owner` is ambient: `on_cleanup` no-ops outside one.
fn spawn_cadence_loop(
    preferences: SharedPreferencesRepository,
    tick: impl Fn() + Send + Sync + 'static,
) {
    let alive = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&alive);
    on_cleanup(move || flag.store(false, Ordering::SeqCst));

    spawn_local(async move {
        loop {
            let period = resolve_poll_interval(&preferences).await;
            clean_signals::time::sleep(period).await;
            if !alive.load(Ordering::SeqCst) {
                break;
            }
            tick();
        }
    });
}

/// One heartbeat round trip, shared by the cadence tick and a wake. A no-op while the poll is
/// covered or nothing is connected; the connection's single-flight `ping` stops beats stacking.
fn beat(
    polling: &SessionsController,
    connection: &Arc<ConnectionController>,
    heartbeat: HeartbeatState,
) {
    if !polling.is_polling() {
        return;
    }
    let Some(from) = connection
        .server_info
        .get_untracked()
        .map(|info| info.latency_ms)
    else {
        return;
    };
    heartbeat.start_ping();
    let connection = Arc::clone(connection);
    spawn_local(async move {
        // A ping that measured nothing rolls nothing; the list poll owns failure surfacing.
        if let Some(measured) = connection.ping().await {
            heartbeat.settle(from, measured);
        }
    });
}

static TROUBLE_RECONNECTS: AtomicUsize = AtomicUsize::new(0);

pub fn trouble_reconnects_for_tests() -> usize {
    TROUBLE_RECONNECTS.load(Ordering::SeqCst)
}

/// Reports the failure streak's latest edge: trouble rebuilds the channel (single-flight) and goes
/// under the servers controller's banner; recovery flashes it away. Never tears the connection down.
fn report_streak(
    controller: &SessionsController,
    connection: &Arc<ConnectionController>,
    servers: Option<&Arc<ServersSwitcherController>>,
) {
    let Some(edge) = controller.take_trouble() else {
        return;
    };
    if edge == ConnectionTrouble::Recovered {
        if let Some(servers) = servers {
            servers.report_recovered();
        }
        return;
    }
    TROUBLE_RECONNECTS.fetch_add(1, Ordering::SeqCst);
    let rebuilding = Arc::clone(connection);
    spawn_local(async move {
        if let Err(failure) = rebuilding.reconnect().await {
            log::debug!("sessions: reconnect on a failure streak failed: {failure:?}");
        }
    });
    if let Some(servers) = servers {
        servers.report_trouble(edge == ConnectionTrouble::Persistent);
    }
}

/// Runs a wake-driven refresh and heartbeat ping for every wake on `wakes` while the screen is
/// mounted. Both go through the poll's single-flight paths, so a wake never starts a second one.
///
/// Every wake first rebuilds the shared client's channel (a suspended app's channel is dead on
/// return); a failed rebuild is logged and the refresh still runs. A wake while the poll is covered
/// does nothing more. With nothing connected a wake redials the pending reconnect, covered or not.
///
/// Must run where a reactive `Owner` is ambient.
fn spawn_wake_loop(
    wakes: broadcast::Receiver<WakeReason>,
    controller: Arc<SessionsController>,
    connection: Arc<ConnectionController>,
    heartbeat: HeartbeatState,
) {
    spawn_wake_duty(wakes, controller, connection, WakeDuty::Full(heartbeat));
}

/// What a wake asks of its loop: the page's whole reaction, or its two halves when the workbench
/// owns the list and the page keeps only its heartbeat.
#[derive(Clone, Copy)]
enum WakeDuty {
    Full(HeartbeatState),
    List,
    Beat(HeartbeatState),
}

fn spawn_wake_duty(
    wakes: broadcast::Receiver<WakeReason>,
    controller: Arc<SessionsController>,
    connection: Arc<ConnectionController>,
    duty: WakeDuty,
) {
    let servers = use_servers_controller();
    let cancel = Arc::new(Notify::new());
    let stop = Arc::clone(&cancel);
    on_cleanup(move || stop.notify_one());

    spawn_local(async move {
        each_wake(wakes, &cancel, move |_reason| {
            let heartbeat = match duty {
                WakeDuty::Beat(heartbeat) => {
                    if controller.is_polling() {
                        beat(&controller, &connection, heartbeat);
                    }
                    return;
                }
                WakeDuty::Full(heartbeat) => Some(heartbeat),
                WakeDuty::List => None,
            };
            if !connection.connected.get_untracked()
                && let Some(servers) = &servers
            {
                servers.end_trouble();
                servers.retry_pending();
            }
            if !controller.list_may_poll() {
                return;
            }
            let controller = Arc::clone(&controller);
            let connection = Arc::clone(&connection);
            let servers = servers.clone();
            spawn_local(async move {
                if let Err(failure) = connection.reconnect().await {
                    log::debug!("sessions: reconnect on a wake failed: {failure:?}");
                }
                let refresh = Arc::clone(&controller);
                let reporting = Arc::clone(&connection);
                spawn_local(async move {
                    refresh.refresh_on_wake().await;
                    report_streak(&refresh, &reporting, servers.as_ref());
                });
                if let Some(heartbeat) = heartbeat {
                    beat(&controller, &connection, heartbeat);
                }
            });
        })
        .await;
    });
}

/// The list poll: one refresh per cadence tick through the poll's gate, reporting the failure
/// streak; with nothing connected a tick ends the servers' trouble report instead.
fn spawn_list_poll(
    preferences: SharedPreferencesRepository,
    controller: Arc<SessionsController>,
    connection: Arc<ConnectionController>,
    servers: Option<Arc<ServersSwitcherController>>,
) {
    spawn_cadence_loop(preferences, move || {
        if controller.take_poll_tick() {
            let handle = Arc::clone(&controller);
            let connection = Arc::clone(&connection);
            let servers = servers.clone();
            spawn_local(async move {
                handle.refresh_from_poll().await;
                report_streak(&handle, &connection, servers.as_ref());
            });
        } else if !connection.connected.get_untracked()
            && let Some(servers) = &servers
        {
            servers.end_trouble();
        }
    });
}

/// A workbench frame's sessions poller under a new owner, a child of the ambient one: one
/// controller with its first load, list poll and wake refresh, which `/sessions` mounts join. The
/// owner is the caller's to clean up once the frame and every page have left. Taking over from
/// `previous`, the poller starts on its list and skips the first load it already made.
pub fn start_shell_sessions(previous: Option<&SessionsController>) -> (ShellSessions, Owner) {
    let owner = Owner::new();
    let sessions = owner.with(|| shell_sessions_poller(previous));
    (sessions, owner)
}

fn shell_sessions_poller(previous: Option<&SessionsController>) -> ShellSessions {
    let controller = use_controller::<SessionsController, AppFailure>(|| {
        SessionsController::new(expect_sessions_repository())
    });
    use_failure_listener(controller.core().failures(), |failure: AppFailure| {
        app_toasts().raise(&failure);
    });
    let connection = expect_connection_controller();
    let servers = use_servers_controller();
    if let Some(servers) = servers.clone() {
        on_cleanup(move || servers.sessions_left());
    }
    if !previous.is_some_and(|previous| controller.carry_over_from(previous)) {
        let first_load = Arc::clone(&controller);
        spawn_local(async move { first_load.refresh_background().await });
    } else {
        let carried = Arc::clone(&controller);
        spawn_local(async move { carried.load_missing_recency().await });
    }
    spawn_list_poll(
        expect_preferences_repository(),
        Arc::clone(&controller),
        Arc::clone(&connection),
        servers,
    );
    spawn_wake_duty(
        crate::net::wake::subscribe(),
        Arc::clone(&controller),
        Arc::clone(&connection),
        WakeDuty::List,
    );
    ShellSessions {
        controller,
        connection,
    }
}

impl Component for SessionsScreen {
    type State = SessionsState;

    fn init(&self) -> SessionsState {
        // Resolved synchronously in `init`: a future's first poll has no ambient owner, so a
        // `use_context` lookup there would panic.
        let preferences = expect_preferences_repository();
        let connection = expect_connection_controller();
        let heartbeat = HeartbeatState::new();

        // A mounted workbench frame already polls the list; this mount joins its controller.
        let controller = if let Some(shared) = join_shell_sessions() {
            spawn_wake_duty(
                crate::net::wake::subscribe(),
                Arc::clone(&shared),
                Arc::clone(&connection),
                WakeDuty::Beat(heartbeat),
            );
            shared
        } else {
            let controller = use_controller::<SessionsController, AppFailure>(|| {
                SessionsController::new(expect_sessions_repository())
            });
            use_failure_listener(controller.core().failures(), |failure: AppFailure| {
                app_toasts().raise(&failure);
            });
            let first_load = Arc::clone(&controller);
            spawn_local(async move { first_load.refresh_background().await });

            let servers = use_servers_controller();
            if let Some(servers) = servers.clone() {
                on_cleanup(move || servers.sessions_left());
            }
            spawn_list_poll(
                Arc::clone(&preferences),
                Arc::clone(&controller),
                Arc::clone(&connection),
                servers,
            );
            spawn_wake_loop(
                crate::net::wake::subscribe(),
                Arc::clone(&controller),
                Arc::clone(&connection),
                heartbeat,
            );
            offer_page_sessions(ShellSessions {
                controller: Arc::clone(&controller),
                connection: Arc::clone(&connection),
            });
            controller
        };
        let held = Arc::clone(&controller);
        on_cleanup(move || leave_page_sessions(&held));

        let beating = Arc::clone(&controller);
        let pinged = Arc::clone(&connection);
        spawn_cadence_loop(preferences, move || {
            beat(&beating, &pinged, heartbeat);
        });

        // Read once per mount: a process-wide test opt-out, never from `build` or a spawned block.
        let rain = LOADING_RAIN.load(Ordering::Relaxed);
        let connection_epoch = connection.connection_epoch.get_untracked();
        let seen_connected = connection.connected.get_untracked();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_flag = Arc::clone(&alive);
        on_cleanup(move || alive_flag.store(false, Ordering::SeqCst));

        let hold = Arc::new(VitalsHold::new(expect_vitals_summary()));
        let held = Arc::clone(&hold);
        on_cleanup(move || held.release());
        let teaser = expect_monitor_teaser_store();
        let collapse = CollapseMemory::load(
            expect_group_collapse_repository(),
            connection
                .server_info
                .get_untracked()
                .map(|info| info.endpoint),
        );

        SessionsState {
            actions: Actions {
                nav: self.nav.clone(),
                overlays: self.overlays.clone(),
                app_nav: app_nav(),
                controller,
                keyring: expect_keyring(),
                vitals: hold,
            },
            connection,
            switch_gate: phone_gate(&self.overlays, &app_nav()),
            server_sheet: use_servers_controller()
                .map(|_| widgets::ServerSheetEnv::resolve(&self.overlays, &app_nav())),
            held_dial: HeldDial::new(use_servers_controller().as_deref()),
            switcher: use_servers_controller(),
            goto_asked: goto_signal(),
            goto_seen: 0,
            goto_switch: widgets::GotoSwitch::default(),
            attention: expect_attention_controller(),
            heartbeat,
            back: BackConfirm::new(),
            loading_done: RwSignal::new(!rain),
            loading_snapshot: None,
            rain,
            seeded: None,
            seeded_gen: use_servers_controller()
                .and_then(|switcher| switcher.seed.get_untracked())
                .map_or(0, |seed| seed.generation),
            seeded_page: None,
            seen_epoch: connection_epoch,
            has_connected: seen_connected,
            rain_generation: Arc::new(AtomicU64::new(0)),
            alive,
            tail_wake: RwSignal::new(0),
            tail_watch: Arc::new(AtomicBool::new(false)),
            vitals: VitalsRow {
                pro: expect_pro_controller(),
                dismissed: RwSignal::new(teaser.is_dismissed()),
                teaser,
                seen_on_route: false,
            },
            collapse,
            tab_pick: RwSignal::new(None),
        }
    }

    fn build(&self, state: &mut SessionsState) -> impl View<SessionsState> {
        // Plain atomic, not a signal (see `BackConfirm`).
        let depth = state.actions.stack_depth();
        state.actions.controller.observe_depth(depth);
        // Tracked, so a close wakes this build and the observe above resumes the poll; while open, the
        // pause is re-marked at the current depth right after that observe. The close tail keeps the
        // pause: the live page must not change while the neighbours still paint.
        state.tail_wake.get();
        if let Some(switcher) = state.switcher.clone() {
            if switcher.open.get() {
                state.actions.pause_for_stage();
            } else if !stage_settled() {
                state.actions.pause_for_stage();
                spawn_tail_watch(state);
            }
        }

        if state.back.take_request(depth) {
            // The route navigator outranks the switcher's `SwitcherBack` fallback: a press with the stage up
            // closes the stage, not the session.
            match state.switcher.as_ref().filter(|s| s.open.get_untracked()) {
                Some(switcher) => switcher.close(),
                None => state.actions.open_disconnect_confirm(&state.connection),
            }
        }

        open_carried_info_sheet(state);

        // A cached switch committed: show its snapshot from this build on (one write, never an empty
        // list) and stay plain, no rain.
        if let Some(seed) = state.switcher.as_ref().and_then(|s| s.seed.get())
            && seed.generation != state.seeded_gen
        {
            state.seeded_gen = seed.generation;
            state.seeded = Some(seed.endpoint.clone());
            state.seeded_page = Some(Arc::clone(&seed.page));
            state.loading_snapshot = None;
            state.rain_generation.fetch_add(1, Ordering::SeqCst);
            state.loading_done.set(true);
            state.actions.controller.seed_from(&seed.page);
        }

        // A new connection (the epoch moved while connected) starts this mount over and the rain replays.
        // A move to disconnected is the guard/back flow's business. Untracked: `server_info`, set in the
        // same step, wakes this rebuild.
        let epoch = state.connection.connection_epoch.get_untracked();
        let connected = state.connection.connected.get_untracked();
        if epoch != state.seen_epoch {
            // A switch is an ever-connected screen seeing a new epoch, or a teardown and re-dial inside one
            // frame. A lone move from disconnected is the first connect, which `init`'s load serves.
            let switched = state.has_connected || epoch - state.seen_epoch >= 2;
            state.seen_epoch = epoch;
            let landed = state
                .connection
                .server_info
                .get_untracked()
                .map(|info| info.endpoint);
            if connected && switched && landed.is_some() && state.seeded == landed {
                state.seeded = None;
                state.seeded_page = None;
                state.actions.controller.refresh_in_place();
            } else if connected && switched {
                state.seeded = None;
                state.seeded_page = None;
                state.loading_snapshot = None;
                let generation = state.rain_generation.fetch_add(1, Ordering::SeqCst) + 1;
                if state.rain && !stage_settled() {
                    // The switcher stage is still animating: the rain's offscreen layers must not nest inside it.
                    // Stay plain and arm the rain once the stage settles.
                    state.loading_done.set(true);
                    state.actions.controller.restart();
                    spawn_deferred_rain(state, generation);
                } else {
                    state.loading_done.set(!state.rain);
                    state.actions.controller.restart();
                }
            }
        }
        state.has_connected |= connected;

        let sessions = state.actions.controller.sessions.get();
        let loaded = state.actions.controller.loaded.get();
        let settled = state.actions.controller.first_load_settled.get();
        let loading_done = state.loading_done.get();
        let live_info = state.connection.server_info.get();
        let live_read_only = state.connection.is_read_only.get();
        // A seeded page with no connection keeps the snapshot's header facts through the disconnect and
        // the dial, with every action that needs the server off.
        let rule = Responsive::of(use_context::<WindowMetrics>());
        let dialing = held_dial(state, rule);
        let offline = dialing.is_some()
            || state.seeded.is_some() && !state.connection.connected.get_untracked();
        state.actions.controller.set_offline(offline);
        follow_goto(state, rule, depth);
        let seeded_page = state.seeded_page.clone().filter(|_| offline);
        let (sessions, loaded, settled) = match dialing {
            Some(_) => (Vec::new(), false, false),
            None => (sessions, loaded, settled),
        };
        let info = match &seeded_page {
            Some(page) if live_info.is_none() => page.info.clone(),
            _ => live_info,
        };
        let shown_read_only = seeded_page.as_ref().map_or(live_read_only, |p| p.read_only);
        let read_only = live_read_only || offline;
        state
            .collapse
            .follow(info.as_ref().map(|info| info.endpoint.clone()));
        let rows = ListRows {
            available: widgets::available_backends(info.as_ref()),
            collapsed: state.collapse.collapsed.get(),
            read_only,
            host: dialing.clone().or_else(|| {
                info.as_ref()
                    .map(|info| widgets::host_of(&info.endpoint).to_string())
            }),
            recency: state.actions.controller.recency.get(),
            needs_you: if rule.is_tablet() || dialing.is_some() {
                NeedsYou::default()
            } else {
                needs_you(state, offline)
            },
        };

        let theme = widgets::active_theme();
        let colors = Palette::from_theme(&theme);

        let selected = state.actions.controller.selected.get();
        let layout = if rule.is_tablet() {
            ListLayout::Tablet {
                full: rule.is_full(),
                selected: selected.clone(),
            }
        } else {
            ListLayout::Compact {
                wide: rule.wide_clamp,
            }
        };
        state
            .actions
            .controller
            .set_detail_visible(rule.is_tablet());
        let agents = state.actions.controller.agents.get();
        let agents_of = state.actions.controller.agents_of.get();
        let tone = if rule.is_tablet() {
            colors.surface
        } else {
            colors.base
        };

        let slot_body = rule
            .is_tablet()
            .then(|| {
                body_from_slot(&BodyInput {
                    actions: state.actions.clone(),
                    connection: Arc::clone(&state.connection),
                    rule,
                })
            })
            .flatten();
        let has_slot_body = slot_body.is_some();
        // The rain resolves into the list, which a slot body replaces: it would land on the wrong page.
        let loading_done = if has_slot_body && !loading_done {
            state.loading_done.set(true);
            true
        } else {
            loading_done
        };
        // Always a `Stack`: an erased child type flipping Some to None tears the pod under it down.
        let mut children = vec![match slot_body {
            Some(body) => body,
            None => any(list_view(
                list_pieces(&sessions, loaded, settled, &rows, &colors, &layout),
                &layout,
                true,
            )),
        }]; // erasure: keep accumulator into Vec<AnyView>
        if !loading_done {
            RAIN_BUILDS.fetch_add(1, Ordering::SeqCst);
            let (overlay_pieces, stale) = if settled {
                let frozen = state
                    .loading_snapshot
                    .get_or_insert_with(|| (sessions.clone(), loaded));
                // The id ladder is the picture: a card that gained a pane or preview between polls stays the same
                // card in the same slot, and telemetry churn must not hold input on the overlay.
                let stale = frozen.1 != loaded
                    || row_ids(&frozen.0, &rows, &layout) != row_ids(&sessions, &rows, &layout);
                (
                    list_pieces(&frozen.0, frozen.1, settled, &rows, &colors, &layout),
                    stale,
                )
            } else {
                (
                    list_pieces(&sessions, loaded, settled, &rows, &colors, &layout),
                    false,
                )
            };
            let overlay_layout = layout.clone();
            children.push(loading_sequence(
                LOADING_RAIN_SEED,
                tone,
                overlay_pieces,
                move |pieces| list_view(pieces, &overlay_layout, false),
                settled,
                stale,
                state.loading_done,
            ));
        }
        let vitals = vitals_form(state);
        let list = Stack(children);
        let bands = match layout {
            ListLayout::Compact { wide } => {
                let health = (vitals == Some(VitalsForm::Live))
                    .then(|| state.actions.vitals.summary.summary.get())
                    .flatten();
                let notice =
                    widgets::home_notice(state, info.as_ref(), shown_read_only, health.as_ref());
                vec![
                    inflexible(widgets::notice_slot(notice, wide)),
                    flexible(1, list),
                ]
            }
            ListLayout::Tablet { full, .. } => {
                let beat = state.heartbeat.visual(
                    info.as_ref().map_or(0, |info| info.latency_ms),
                    theme.motion.reduce_motion,
                );
                let mut bands = if has_slot_body {
                    vec![flexible(1, list)]
                } else {
                    let strip = widgets::header_band(
                        widgets::server_strip(info.as_ref(), beat, shown_read_only, &colors),
                        vitals.map(|form| vitals_row(state, form, &colors)),
                    );
                    let detail = widgets::detail_pane(
                        &sessions,
                        (agents_of.as_deref(), &agents),
                        (selected.as_deref(), Some(state.tab_pick)),
                        LoadPhase::of(loaded, settled),
                        read_only,
                        full,
                        &colors,
                    );
                    let body = widgets::master_detail(strip, list, detail, full, &colors);
                    vec![flexible(1, body)]
                };
                // Mounted only while ring/roll still owe a frame; last, so the body keeps its slot.
                if beat.animating() {
                    bands.push(heartbeat::frame_ticker());
                }
                bands
            }
        };
        // The shell scaffold's app-bar slot already reserves the bar's band; no clearance to add.
        widgets::page_tone(
            FlexView::new(Axis::Vertical, bands).cross_axis(CrossAxisAlignment::Stretch),
            &colors,
        )
    }
}

/// Opens Go to when the phone's bar asked for it, and follows a switch it left waiting.
fn follow_goto(state: &mut SessionsState, rule: Responsive, depth: usize) {
    let asked = state.goto_asked.get();
    if std::mem::replace(&mut state.goto_seen, asked) != asked && !rule.is_tablet() {
        widgets::open_goto(
            &state.actions,
            &state.attention,
            &state.connection,
            state.switcher.as_ref(),
            &state.switch_gate,
            &state.goto_switch,
        );
    }
    state.goto_switch.follow(
        &state.actions,
        &state.connection,
        state.switcher.as_deref(),
        depth,
    );
}

/// The host a switch is dialing, which the phone's list shows as loading: the old server is gone and
/// no saved page stands in. A dial that fails there leaves nothing to show, so it lands on Connect.
fn held_dial(state: &mut SessionsState, rule: Responsive) -> Option<String> {
    let switcher = state.switcher.clone()?;
    let dialing = widgets::dialing_host(&switcher, &state.connection);
    let failed = state
        .held_dial
        .failed(dialing.is_some(), switcher.failures.get());
    // A page still up is the server's before the one refused, whose own retry the switch dropped.
    let refused = state.held_dial.refused(switcher.held_failures.get());
    if rule.is_tablet() {
        return None;
    }
    let connection = &state.connection;
    let down = !connection.connected.get_untracked() && !connection.connecting.get_untracked();
    if down && (refused || failed && state.seeded.is_none()) {
        let nav = state.actions.app_nav.clone();
        spawn_local(async move { nav.go(CONNECT_LOCATION) });
    }
    dialing
}

/// What this build may show of the server's vitals, if anything; the summary is held only while the live form is up and uncovered.
fn vitals_form(state: &mut SessionsState) -> Option<VitalsForm> {
    let summary = &state.actions.vitals.summary;
    summary.observe();
    let row = &mut state.vitals;
    let feature = ProFeature::ServerMonitor;
    let form = if !summary.available.get() {
        None
    } else if row.pro.can_use(feature) {
        Some(VitalsForm::Live)
    } else if row.pro.is_deciding(feature) || row.dismissed.get() {
        None
    } else {
        Some(VitalsForm::Teaser)
    };
    let on_route = state.actions.app_nav.on_sessions();
    row.seen_on_route |= on_route;
    let routed_over = row.seen_on_route && !on_route;
    let pushed_over = state.actions.vitals.is_covered(state.actions.stack_depth());
    let uncovered = !routed_over && !pushed_over && state.actions.controller.is_polling();
    if form == Some(VitalsForm::Live) && uncovered {
        state.actions.vitals.hold();
    } else {
        state.actions.vitals.release();
    }
    form
}

fn vitals_row(state: &SessionsState, form: VitalsForm, colors: &Palette) -> AnyView<SessionsState> // erasure: the live strip and the teaser are different view types
{
    let actions = state.actions.clone();
    match form {
        VitalsForm::Live => {
            let summary = &state.actions.vitals.summary;
            let current = summary.summary.get();
            let vitals = LiveVitals {
                summary: current.as_ref(),
                meters: &summary.meters,
                stale: summary.stale.get(),
            };
            let on_open = Rc::new(move || actions.open_monitor());
            any(widgets::live_vitals_strip(&vitals, on_open, colors))
        }
        VitalsForm::Teaser => {
            let pro = Arc::clone(&state.vitals.pro);
            let on_upgrade = Rc::new(move || actions.open_vitals_upgrade(&pro));
            let teaser = Arc::clone(&state.vitals.teaser);
            let dismissed = state.vitals.dismissed;
            let on_dismiss = Rc::new(move || {
                teaser.dismiss();
                dismissed.set(true);
            });
            any(widgets::vitals_teaser(on_upgrade, on_dismiss, colors))
        }
    }
}

/// The disconnect confirmation's body, naming the connected `host`. The second sentence keeps
/// "Disconnect" from reading like Settings' "Forget server".
fn disconnect_message(host: &str) -> String {
    format!(
        "You will be disconnected from {host}. Saved servers and credentials stay on this \
         device."
    )
}

#[derive(Clone)]
enum ListLayout {
    Compact {
        wide: bool,
    },
    Tablet {
        full: bool,
        selected: Option<String>,
    },
}

/// What the list builds from beside the sessions themselves.
struct ListRows {
    available: Vec<SessionBackend>,
    collapsed: Vec<SessionBackend>,
    read_only: bool,
    host: Option<String>,
    recency: HashMap<String, u64>,
    needs_you: NeedsYou,
}

/// What waits for the user, for the phone list; follows the poll this build follows.
fn needs_you(state: &SessionsState, offline: bool) -> NeedsYou {
    let sessions = ShellSessions {
        controller: Arc::clone(&state.actions.controller),
        connection: Arc::clone(&state.connection),
    };
    if !offline {
        state.attention.refresh(&sessions.controller);
    }
    NeedsYou {
        items: state.attention.waiting(&sessions),
        elsewhere: state.attention.elsewhere(),
    }
}

/// The session ids in the order `layout` draws them.
fn row_ids(sessions: &[Session], rows: &ListRows, layout: &ListLayout) -> Vec<String> {
    match layout {
        ListLayout::Compact { .. } => build_home(sessions, &rows.recency)
            .into_iter()
            .map(|row| row.id)
            .collect(),
        ListLayout::Tablet { .. } => sessions.iter().map(|s| s.id.clone()).collect(),
    }
}

/// The list's children in stagger order: the Tablet column's sections, or the phone's home list.
fn list_pieces(
    sessions: &[Session],
    loaded: bool,
    settled: bool,
    rows: &ListRows,
    colors: &Palette,
    layout: &ListLayout,
) -> Vec<AnyView<SessionsState>> // erasure: keep accumulator into Vec<AnyView>
{
    let phase = LoadPhase::of(loaded, settled);
    if let ListLayout::Tablet { selected, .. } = layout {
        return widgets::tablet_list_pieces(
            sessions,
            &rows.available,
            phase,
            rows.read_only,
            &rows.collapsed,
            selected.as_deref(),
            colors,
        );
    }
    let home = HomeList {
        sessions,
        recency: &rows.recency,
        needs_you: &rows.needs_you,
        host: rows.host.as_deref(),
        phase,
        read_only: rows.read_only,
        creatable: default_backend(&rows.available).is_some(),
    };
    widgets::home_pieces(&home, colors)
}

fn list_view(
    pieces: Vec<AnyView<SessionsState>>,
    layout: &ListLayout,
    scroll: bool,
) -> impl View<SessionsState> + use<> {
    match (layout, scroll) {
        (ListLayout::Compact { wide }, true) => EitherOf4::A(widgets::home_band(
            scroll_view(widgets::home_column(pieces)),
            *wide,
        )),
        (ListLayout::Compact { wide }, false) => {
            EitherOf4::B(widgets::home_band(widgets::home_column(pieces), *wide))
        }
        (ListLayout::Tablet { .. }, true) => {
            EitherOf4::C(scroll_view(widgets::tablet_list(pieces)))
        }
        (ListLayout::Tablet { .. }, false) => EitherOf4::D(widgets::tablet_list(pieces)),
    }
}

impl Actions {
    /// How deep the app's page stack is, counting both navigators: overlays are pages of the root host,
    /// so route depth alone stops moving when a dialog or sheet opens.
    fn stack_depth(&self) -> usize {
        self.nav.depth() + self.overlays.depth()
    }

    fn pause_for_push(&self) {
        self.vitals.cover(self.stack_depth());
        self.controller.pause_until_depth(self.stack_depth());
    }

    /// The switcher stage covers without moving a navigator.
    fn pause_for_stage(&self) {
        self.controller.pause_until_depth(self.stack_depth());
    }

    fn note_opened(&self, id: &str) {
        if let Some(endpoint) = self.controller.recency_endpoint() {
            note_session_opened(&endpoint, id);
        }
    }

    pub fn open_monitor(&self) {
        if self.controller.is_offline() {
            return;
        }
        self.pause_for_push();
        self.app_nav.push(MONITOR_ROUTE);
    }

    pub fn open_server_settings(&self) {
        if self.controller.is_offline() {
            return;
        }
        self.pause_for_push();
        self.app_nav.push(SETTINGS_ROUTE);
    }

    /// The teaser's sheet; a purchase needs no callback, the row follows the entitlement.
    pub fn open_vitals_upgrade(&self, pro: &Arc<ProController>) {
        self.pause_for_push();
        show_upgrade_sheet_for(
            &self.overlays,
            Arc::clone(pro),
            ProFeature::ServerMonitor,
            UpgradeContext {
                on_unlocked: Rc::new(|| {}),
                server_limit: None,
            },
        );
    }

    pub fn attach(&self, id: &str) {
        if self.controller.is_offline() {
            return;
        }
        self.note_opened(id);
        self.pause_for_push();
        self.app_nav.open_terminal(&terminal_location(id, None));
    }

    /// Attach to `id` with `tab` (0-based position) in front.
    pub fn attach_tab(&self, id: &str, tab: u32) {
        if self.controller.is_offline() {
            return;
        }
        self.note_opened(id);
        self.pause_for_push();
        self.app_nav.open_terminal(&terminal_tab_location(id, tab));
    }

    /// Attach to `id` carrying a Tablet pane pill's `(tab, pane id)` target; until attach-into-pane
    /// lands the terminal attaches at the session's server focus.
    pub fn attach_pane(&self, id: &str, tab: u32, pane: u32) {
        if self.controller.is_offline() {
            return;
        }
        self.note_opened(id);
        self.pause_for_push();
        self.app_nav
            .open_terminal(&terminal_location(id, Some((tab, pane))));
    }

    /// Attach to `id` aimed at an agent row's pane; an agent the layout could not place has no target,
    /// so nothing happens.
    pub fn attach_agent(&self, id: &str, agent: &SessionAgent) {
        let Some(location) = terminal_location_for_agent(id, agent) else {
            return;
        };
        if self.controller.is_offline() {
            return;
        }
        self.note_opened(id);
        self.pause_for_push();
        self.app_nav.open_terminal(&location);
    }

    /// Attach to a waiting agent's session at its tab and pane, or just to the session for an agent
    /// the layout could not place.
    pub fn attach_waiting(&self, agent: &WaitingAgent) {
        if self.controller.is_offline() {
            return;
        }
        self.note_opened(&agent.session_id);
        self.pause_for_push();
        self.app_nav.open_terminal(&waiting_location(agent));
    }

    /// Attach to `id` as a watcher for this attach alone.
    pub fn attach_view_only(&self, id: &str) {
        if self.controller.is_offline() {
            return;
        }
        self.note_opened(id);
        self.pause_for_push();
        self.app_nav.open_terminal(&terminal_view_only_location(id));
    }

    /// The create dialog for a place no group fixes a backend for: it offers the served backends
    /// that can create, and `Create & attach` lands on the new session's terminal. Nothing opens
    /// for a read-only credential.
    pub fn open_new_session_dialog(&self) {
        self.open_new_session_dialog_on(&expect_connection_controller());
    }

    /// [`Self::open_new_session_dialog`] over a `connection` the caller holds.
    pub fn open_new_session_dialog_on(&self, connection: &ConnectionController) {
        let info = connection.server_info.get_untracked();
        let read_only = connection.is_read_only.get_untracked()
            || info.as_ref().is_some_and(|info| info.is_read_only);
        if self.controller.is_offline() || read_only {
            return;
        }
        let served = widgets::available_backends(info.as_ref());
        let backends = creatable_backends(&served);
        self.pause_for_push();
        let actions = self.clone();
        widgets::open_new_session_dialog_for(
            &self.overlays,
            widgets::BackendChoice::Pick(backends),
            move |_app: &mut AppState, name: String, backend: SessionBackend| {
                actions.create_and_attach(name, backend);
            },
        );
    }

    /// The phone's [`Self::open_new_session_dialog_on`]: a sheet that also names the backends whose
    /// only session is running already.
    fn open_new_session_sheet(&self, connection: &ConnectionController) {
        if self.controller.is_offline() || Access::of(connection).read_only {
            return;
        }
        let info = connection.server_info.get_untracked();
        let served = widgets::available_backends(info.as_ref());
        let sessions = self.controller.sessions.get_untracked();
        self.pause_for_push();
        let actions = self.clone();
        widgets::open_new_session_sheet(
            &self.overlays,
            creatable_backends(&served),
            widgets::taken_backends(&sessions, &served),
            move |name, backend| {
                if !actions.page_left() {
                    actions.create_and_attach(name, backend);
                }
            },
        );
    }

    /// The page behind these actions is gone, and its controller's signals with it: a sheet's exit
    /// or a call in flight can outlive both, as when the window changes class.
    pub(super) fn page_left(&self) -> bool {
        let controller = &self.controller;
        controller.core().is_disposed() || controller.sessions.try_with_untracked(|_| ()).is_none()
    }

    fn session(&self, id: &str) -> Option<Session> {
        let sessions = self.controller.sessions.try_get_untracked()?;
        sessions.into_iter().find(|session| session.id == id)
    }

    fn create_and_attach(&self, name: String, backend: SessionBackend) {
        let actions = self.clone();
        spawn_local(async move {
            actions.controller.create(name.clone(), backend).await;
            let made = actions
                .controller
                .sessions
                .try_get_untracked()
                .unwrap_or_default()
                .into_iter()
                .find(|session| session.name == name && session.backend == backend);
            if let Some(made) = made {
                actions.attach(&made.id);
            }
        });
    }

    pub fn open_create_dialog(&self, backend: SessionBackend) {
        if self.controller.is_offline() {
            return;
        }
        self.pause_for_push();
        let controller = Arc::clone(&self.controller);
        widgets::open_new_session_dialog(
            &self.overlays,
            backend,
            move |_app: &mut AppState, name: String, backend: SessionBackend| {
                let handle = Arc::clone(&controller);
                spawn_local(async move { handle.create(name, backend).await });
            },
        );
    }

    /// Seeded with the session's current name, re-read from the controller so an old sheet cannot seed a stale one.
    pub fn open_rename_dialog(&self, id: &str) {
        if self.controller.is_offline() {
            return;
        }
        let Some(session) = self.session(id) else {
            // List moved since paint (a poll landed between paint and tap): nothing to rename.
            return;
        };
        self.pause_for_push();
        let (actions, controller) = (self.clone(), Arc::clone(&self.controller));
        let id = id.to_string();
        name_input_dialog(
            &self.overlays,
            "Rename session",
            session.name,
            move |_app: &mut AppState, name: String| {
                let handle = Arc::clone(&controller);
                let id = id.clone();
                if !actions.page_left() {
                    spawn_local(async move { handle.rename(id, name).await });
                }
            },
        );
    }

    pub fn open_kill_dialog(&self, id: &str) {
        if self.controller.is_offline() {
            return;
        }
        self.pause_for_push();
        let (actions, controller) = (self.clone(), Arc::clone(&self.controller));
        let id = id.to_string();
        confirm_dialog(
            &self.overlays,
            "Kill session?",
            "Any attached client is disconnected immediately.",
            "Kill",
            move |_app: &mut AppState| {
                let handle = Arc::clone(&controller);
                let id = id.clone();
                if !actions.page_left() {
                    spawn_local(async move { handle.kill(id).await });
                }
            },
        );
    }

    /// Open the back press's disconnect confirmation. Confirming locks the keyring, closes the
    /// connection and clears its signals, then navigates through [`Nav`] so the shell bar's mirror drops
    /// this route's entry on the same frame. Every dismissal does nothing: the polls come back through
    /// [`Component::build`]'s depth observation.
    pub fn open_disconnect_confirm(&self, connection: &Arc<ConnectionController>) {
        self.pause_for_push();
        let host = connection
            .server_info
            .get_untracked()
            .map(|info| widgets::host_of(&info.endpoint).to_string())
            .unwrap_or_else(|| DISCONNECT_UNKNOWN_HOST.to_string());
        let connection = Arc::clone(connection);
        let keyring = self.keyring.clone();
        let app_nav = self.app_nav.clone();
        confirm_dialog(
            &self.overlays,
            DISCONNECT_TITLE,
            disconnect_message(&host),
            DISCONNECT_CONFIRM_LABEL,
            move |_app: &mut AppState| {
                connection.lock_and_disconnect(&keyring);
                app_nav.pop();
            },
        );
    }

    /// No poll pause: the sheet follows the polled session it shows.
    pub fn open_info_sheet(&self, id: &str, read_only: bool) {
        if self.controller.is_offline() || self.session(id).is_none() {
            return;
        }
        widgets::open_info_sheet(self, id, read_only);
    }

    /// No poll pause either: the rows follow the poll while the dialog is up.
    pub fn open_agents_dialog(&self, id: &str) {
        if self.controller.is_offline() || self.session(id).is_none() {
            return;
        }
        widgets::open_agents_dialog(self, id);
    }

    /// What a long-press on a phone row offers. No poll pause: the sheet follows the session.
    fn open_manage_sheet(&self, id: &str, access: Access) {
        if self.controller.is_offline() || self.session(id).is_none() {
            return;
        }
        widgets::open_manage_sheet(self, id, access);
    }

    /// The phone's info sheet, whose manage sheet has the other actions.
    pub(super) fn open_phone_info_sheet(&self, id: &str, access: Access) {
        if self.controller.is_offline() || self.session(id).is_none() {
            return;
        }
        widgets::open_phone_info_sheet(self, id, access);
    }

    /// The phone's list of the agents in `id`, grouped by state.
    pub fn open_agents_list(&self, id: &str) {
        if self.controller.is_offline() || self.session(id).is_none() {
            return;
        }
        widgets::open_agents_list(self, id);
    }

    /// [`Self::open_agents_list`] over every live session.
    pub fn open_all_agents(&self) {
        if !self.controller.is_offline() {
            widgets::open_all_agents(self);
        }
    }
}

/// The session actions the workbench navigator calls: [`Actions`] over the frame's shared
/// controller, assembled where an owner is ambient and completed with the overlays of the
/// `AppState` a press handler holds.
#[derive(Clone)]
pub struct NavigatorActions {
    nav: NavigatorController<AppState>,
    app_nav: Nav,
    controller: Arc<SessionsController>,
    keyring: KeyringHandle,
    vitals: Arc<VitalsHold>,
}

impl NavigatorActions {
    /// `nav` is the stage's own navigator, whose depth the poll pause measures.
    pub fn new(nav: &NavigatorController<AppState>, controller: Arc<SessionsController>) -> Self {
        NavigatorActions {
            nav: nav.clone(),
            app_nav: app_nav(),
            controller,
            keyring: expect_keyring(),
            vitals: Arc::new(VitalsHold::new(expect_vitals_summary())),
        }
    }

    fn actions(&self, state: &AppState) -> Actions {
        Actions {
            nav: self.nav.clone(),
            overlays: state.overlays.clone(),
            app_nav: self.app_nav.clone(),
            controller: Arc::clone(&self.controller),
            keyring: self.keyring.clone(),
            vitals: Arc::clone(&self.vitals),
        }
    }

    pub fn attach(&self, state: &AppState, id: &str) {
        self.actions(state).attach(id);
    }

    /// Attach to `id` with `tab` (0-based position) in front.
    pub fn attach_tab(&self, state: &AppState, id: &str, tab: u32) {
        let actions = self.actions(state);
        if actions.controller.is_offline() {
            return;
        }
        actions.note_opened(id);
        actions.pause_for_push();
        actions
            .app_nav
            .open_terminal(&terminal_tab_location(id, tab));
    }

    /// Attach to `id` aimed at the pane of the agent `pane_id` the poll lists for it.
    pub fn attach_agent(&self, state: &AppState, id: &str, pane_id: u32) {
        if self.controller.agents_of.get_untracked().as_deref() != Some(id) {
            return;
        }
        let agent = self
            .controller
            .agents
            .get_untracked()
            .into_iter()
            .find(|agent| agent.pane_id == pane_id);
        match agent {
            Some(agent) => self.actions(state).attach_agent(id, &agent),
            None => self.attach(state, id),
        }
    }

    pub fn open_create_dialog(&self, state: &AppState, backend: SessionBackend) {
        self.actions(state).open_create_dialog(backend);
    }

    /// The create dialog with a multiplexer choice, for places no backend group fixes.
    pub fn open_new_session_dialog(&self, state: &AppState) {
        self.actions(state).open_new_session_dialog();
    }

    /// Attach to `id` as a watcher; the terminal sends no input for it.
    pub fn attach_view_only(&self, state: &AppState, id: &str) {
        self.actions(state).attach_view_only(id);
    }

    pub fn open_rename_dialog(&self, state: &AppState, id: &str) {
        self.actions(state).open_rename_dialog(id);
    }

    pub fn open_kill_dialog(&self, state: &AppState, id: &str) {
        self.actions(state).open_kill_dialog(id);
    }

    pub fn open_info_sheet(&self, state: &AppState, id: &str, read_only: bool) {
        self.actions(state).open_info_sheet(id, read_only);
    }

    /// Attach to `id` aimed at `pane` of the tab at 0-based position `tab`.
    pub fn attach_pane(&self, state: &AppState, id: &str, tab: u32, pane: u32) {
        self.actions(state).attach_pane(id, tab, pane);
    }

    /// [`Actions::open_all_agents`] over the frame's controller, on `overlays`.
    pub(in crate::features::sessions) fn open_all_agents(
        &self,
        overlays: &NavigatorController<AppState>,
    ) {
        let actions = Actions {
            nav: self.nav.clone(),
            overlays: overlays.clone(),
            app_nav: self.app_nav.clone(),
            controller: Arc::clone(&self.controller),
            keyring: self.keyring.clone(),
            vitals: Arc::clone(&self.vitals),
        };
        actions.open_all_agents();
    }

    /// Whether rename and kill apply: not read-only, and not herdr, which the server refuses.
    pub fn can_change(session: &Session, read_only: bool) -> bool {
        widgets::mutable(session, read_only)
    }
}

/// The inspector a Tablet window had open when it shrank to Compact, as the info sheet of the
/// selected session. Taken once, so the next build finds nothing; a no-op while it is unset.
fn open_carried_info_sheet(state: &SessionsState) {
    if widgets::shell_responsive().is_tablet() || !take_info_sheet_reopen() {
        return;
    }
    let Some(id) = state.actions.controller.selected.get_untracked() else {
        return;
    };
    let actions = state.actions.clone();
    let access = Access::of(&state.connection);
    spawn_local(async move { actions.open_phone_info_sheet(&id, access) });
}

pub(super) fn attach(state: &mut SessionsState, id: &str) {
    state.actions.attach(id);
}

pub(super) fn open_monitor(state: &mut SessionsState) {
    state.actions.open_monitor();
}

pub(super) fn open_server_settings(state: &mut SessionsState) {
    state.actions.open_server_settings();
}

pub(super) fn select(state: &mut SessionsState, id: &str) {
    let reselected = state.actions.controller.selected.get_untracked().as_deref() == Some(id);
    if !reselected && state.tab_pick.get_untracked().is_some() {
        state.tab_pick.set(None);
    }
    state.actions.controller.select_and_refresh_agents(id);
}

pub(super) fn open_needs_you(state: &mut SessionsState, agent: &WaitingAgent) {
    widgets::open_needs_you_sheet(
        &state.actions,
        &state.attention,
        &state.connection,
        &agent.key,
    );
}

/// Where `agent` waits: its pane, or just its session for an agent the layout could not place.
pub fn waiting_location(agent: &WaitingAgent) -> String {
    match agent.tab {
        Some(tab) => terminal_agent_location(
            &agent.session_id,
            (tab, agent.pane_id),
            agent.space_id.as_deref(),
        ),
        None => terminal_location(&agent.session_id, None),
    }
}

pub(super) fn open_servers(state: &mut SessionsState) {
    if let Some(env) = &state.server_sheet {
        widgets::open_server_sheet(env);
    }
}

/// Switches to another saved server as the strip does: the paywall, the add-server page and the
/// keyring prompt apply.
pub(super) fn switch_server(state: &mut SessionsState, endpoint: &str) {
    state.goto_switch.cancel();
    if let Some(switcher) = &state.switcher {
        switcher.select_endpoint(endpoint.to_string(), &state.switch_gate);
    }
}

pub(super) fn open_new_session(state: &mut SessionsState) {
    state.actions.open_new_session_sheet(&state.connection);
}

pub(super) fn attach_pane(state: &mut SessionsState, id: &str, tab: u32, pane: u32) {
    state.actions.attach_pane(id, tab, pane);
}

pub(super) fn attach_agent(state: &mut SessionsState, id: &str, agent: &SessionAgent) {
    state.actions.attach_agent(id, agent);
}

pub(super) fn open_rename(state: &mut SessionsState, id: &str) {
    if !refused_read_only(state) {
        state.actions.open_rename_dialog(id);
    }
}

pub(super) fn open_kill(state: &mut SessionsState, id: &str) {
    if !refused_read_only(state) {
        state.actions.open_kill_dialog(id);
    }
}

fn refused_read_only(state: &SessionsState) -> bool {
    let read_only = state.connection.is_read_only.get_untracked();
    if read_only {
        app_toasts().show(READ_ONLY_TOAST);
    }
    read_only
}

pub(super) fn retry_first_load(state: &mut SessionsState) {
    let controller = Arc::clone(&state.actions.controller);
    spawn_local(async move { controller.retry_first_load().await });
}

/// A create with no group behind it (the empty state) lands on [`default_backend`].
pub(super) fn open_create_dialog(state: &mut SessionsState) {
    let info = state.connection.server_info.get_untracked();
    if let Some(backend) = default_backend(&widgets::available_backends(info.as_ref())) {
        open_create_dialog_for(state, backend);
    }
}

pub(super) fn open_create_dialog_for(state: &mut SessionsState, backend: SessionBackend) {
    if !refused_read_only(state) {
        state.actions.open_create_dialog(backend);
    }
}

pub(super) fn toggle_group(state: &mut SessionsState, backend: SessionBackend) {
    state.collapse.toggle(backend);
}

/// Open the info sheet for `id`. Reads the read-only state untracked: a one-shot decision at open time.
pub(super) fn open_info_sheet(state: &mut SessionsState, id: &str) {
    let read_only = state.connection.is_read_only.get_untracked();
    state.actions.open_info_sheet(id, read_only);
}

pub(super) fn open_manage_sheet(state: &mut SessionsState, id: &str) {
    let access = Access::of(&state.connection);
    state.actions.open_manage_sheet(id, access);
}

/// The `/terminal` location for `id`, optionally aimed at one `(tab index, pane id)`; the session
/// id is percent-encoded. Pushed through the guarded [`Nav`] like a deep link.
fn terminal_location(id: &str, pane: Option<(u32, u32)>) -> String {
    let id = utf8_percent_encode(id, NON_ALPHANUMERIC);
    let mut location = format!("{TERMINAL_ROUTE}?{TERMINAL_SESSION_QUERY_KEY}={id}");
    if let Some((tab, pane)) = pane {
        location.push_str(&format!(
            "&{TERMINAL_TAB_QUERY_KEY}={tab}&{TERMINAL_PANE_QUERY_KEY}={pane}"
        ));
    }
    location
}

/// The `/terminal` location for `id` that attaches view only.
fn terminal_view_only_location(id: &str) -> String {
    format!(
        "{}&{TERMINAL_VIEW_QUERY_KEY}={TERMINAL_VIEW_ONLY}",
        terminal_location(id, None)
    )
}

/// The `/terminal` location for `id` aimed at one tab, with no pane.
fn terminal_tab_location(id: &str, tab: u32) -> String {
    format!(
        "{}&{TERMINAL_TAB_QUERY_KEY}={tab}",
        terminal_location(id, None)
    )
}

/// [`terminal_location`] for an agent row: its tab position and pane id, and `space`
/// (percent-encoded) when reported. `None` for an agent with no tab position.
fn terminal_location_for_agent(id: &str, agent: &SessionAgent) -> Option<String> {
    let tab = agent.tab_position?;
    Some(terminal_agent_location(
        id,
        (tab, agent.pane_id),
        agent.space_id.as_deref(),
    ))
}

fn terminal_agent_location(id: &str, pane: (u32, u32), space: Option<&str>) -> String {
    let mut location = terminal_location(id, Some(pane));
    if let Some(space) = space {
        let space = utf8_percent_encode(space, NON_ALPHANUMERIC);
        location.push_str(&format!("&{TERMINAL_SPACE_QUERY_KEY}={space}"));
    }
    location
}

#[cfg(test)]
mod tests {
    use super::*;
    use frust::Set;

    #[test]
    fn the_attach_location_carries_the_session_id_as_a_query_param() {
        // The path stays flat `/terminal` (route table and session guard match on it); the id is in the query.
        let raw = format!("{TERMINAL_ROUTE}?{TERMINAL_SESSION_QUERY_KEY}=s-1");
        let loc = frust::Location::parse(&raw);

        assert_eq!(loc.path, TERMINAL_ROUTE);
        assert_eq!(
            loc.query
                .get(TERMINAL_SESSION_QUERY_KEY)
                .map(String::as_str),
            Some("s-1")
        );
    }

    #[test]
    fn a_pane_location_adds_the_tab_index_and_the_pane_id_and_encodes_the_session() {
        let raw = terminal_location("zellij:a&b=c d", Some((2, 7)));
        assert!(raw.contains("session=zellij%3Aa%26b%3Dc%20d"), "{raw}");
        let loc = frust::Location::parse(&raw);

        assert_eq!(loc.path, TERMINAL_ROUTE);
        let query = |key: &str| loc.query.get(key).map(String::as_str);
        assert_eq!(query(TERMINAL_SESSION_QUERY_KEY), Some("zellij:a&b=c d"));
        assert_eq!(query(TERMINAL_TAB_QUERY_KEY), Some("2"));
        assert_eq!(query(TERMINAL_PANE_QUERY_KEY), Some("7"));
        assert_eq!(terminal_location("s-1", None), "/terminal?session=s%2D1");
    }

    #[test]
    fn an_agent_location_adds_the_encoded_space_only_when_the_agent_has_one() {
        let mut agent = SessionAgent {
            pane_id: 7,
            tab_position: Some(2),
            space_id: Some("sp a&b".to_string()),
            space_name: None,
            tab_name: "t".to_string(),
            kind: "claude".to_string(),
            name: None,
            display_kind: None,
            status: crate::agents::AgentStatus::Idle,
            title: None,
            summary: None,
            change_seq: 1,
            state_since_unix_s: None,
        };
        let loc = frust::Location::parse(&terminal_location_for_agent("herdr:h", &agent).unwrap());
        let query = |key: &str| loc.query.get(key).map(String::as_str);
        assert_eq!(query(TERMINAL_SPACE_QUERY_KEY), Some("sp a&b"));
        assert_eq!(query(TERMINAL_TAB_QUERY_KEY), Some("2"));
        assert_eq!(query(TERMINAL_PANE_QUERY_KEY), Some("7"));

        agent.space_id = None;
        let raw = terminal_location_for_agent("herdr:h", &agent).unwrap();
        assert!(!raw.contains(TERMINAL_SPACE_QUERY_KEY), "{raw}");

        agent.tab_position = None;
        assert_eq!(terminal_location_for_agent("herdr:h", &agent), None);
    }

    fn observer(signal: &Rc<Cell<u64>>) -> BackConfirm {
        BackConfirm {
            signal: Rc::clone(signal),
            answered: signal.get(),
            confirming_at: None,
        }
    }

    fn back_press(signal: &Rc<Cell<u64>>) {
        signal.set(signal.get().wrapping_add(1));
    }

    #[test]
    fn one_back_press_raises_one_confirmation_however_often_build_reruns() {
        // Two-navigator sum: 3 at rest (route on top), 4 while confirming.
        const AT_REST: usize = 3;
        const CONFIRMING: usize = 4;

        let signal = Rc::new(Cell::new(0));
        let mut back = observer(&signal);
        assert!(!back.take_request(AT_REST), "nothing owed at rest");

        back_press(&signal);
        assert!(
            back.take_request(AT_REST),
            "the press raises a confirmation"
        );
        assert!(
            !back.take_request(CONFIRMING),
            "…exactly one, not one per rebuild"
        );

        // A press reaching this screen while confirming is banked, not queued.
        back_press(&signal);
        assert!(!back.take_request(CONFIRMING));
        assert!(!back.take_request(CONFIRMING));

        assert!(
            !back.take_request(AT_REST),
            "the swallowed press stays spent"
        );
        back_press(&signal);
        assert!(
            back.take_request(AT_REST),
            "the next press raises a fresh confirmation"
        );
    }

    #[test]
    fn a_screen_that_mounted_over_a_used_cell_answers_only_its_own_presses() {
        let signal = Rc::new(Cell::new(7));
        let mut back = observer(&signal);
        assert!(
            !back.take_request(3),
            "the mount answers nothing on its own"
        );
        back_press(&signal);
        assert!(back.take_request(3));
    }

    #[test]
    fn a_toggle_adds_a_backend_once_and_a_second_toggle_removes_it() {
        let once = toggled(&[SessionBackend::Zellij], SessionBackend::Tmux);
        assert_eq!(once, vec![SessionBackend::Zellij, SessionBackend::Tmux]);
        assert_eq!(
            toggled(&once, SessionBackend::Zellij),
            vec![SessionBackend::Tmux]
        );
    }

    #[test]
    fn a_create_without_a_group_lands_on_the_first_creatable_backend_else_zellij() {
        assert_eq!(
            default_backend(&[SessionBackend::Rex, SessionBackend::Tmux]),
            Some(SessionBackend::Tmux)
        );
        assert_eq!(
            default_backend(&[SessionBackend::Herdr, SessionBackend::Rex]),
            Some(SessionBackend::Rex)
        );
        assert_eq!(default_backend(&[SessionBackend::Herdr]), None);
        assert_eq!(default_backend(&[]), Some(SessionBackend::Zellij));
    }

    #[test]
    fn the_disconnect_wording_names_the_host_and_promises_the_saved_rows_stay() {
        let message = disconnect_message("100.64.0.7");
        assert!(message.contains("100.64.0.7"), "{message}");
        assert!(message.contains("Saved servers"), "{message}");
        assert!(
            DISCONNECT_TITLE.ends_with('?'),
            "it asks: {DISCONNECT_TITLE}"
        );
        assert!(
            disconnect_message(DISCONNECT_UNKNOWN_HOST).contains(DISCONNECT_UNKNOWN_HOST),
            "…and still reads as a sentence with no endpoint published"
        );
    }

    type Events = Arc<std::sync::Mutex<Vec<&'static str>>>;

    fn note(events: &Events, what: &'static str) {
        events.lock().expect("events").push(what);
    }

    fn noted(events: &Events) -> Vec<&'static str> {
        events.lock().expect("events").clone()
    }

    struct RecordingBackend(Events);

    impl crate::connection::ConnectionBackend for RecordingBackend {
        fn begin_connect(
            &self,
            _: crate::connection::ConnectTarget,
        ) -> crate::connection::ConnectRun {
            unreachable!("the wake loop never connects")
        }

        fn disconnect(&self) {}

        fn client(&self) -> Option<crate::net::MuxrClient> {
            note(&self.0, "ping");
            None
        }

        fn reconnect(&self) -> crate::connection::ReconnectFuture {
            note(&self.0, "reconnect");
            Box::pin(async { Ok(()) })
        }
    }

    struct RecordingRepository {
        events: Events,
        inner: crate::features::sessions::data::repositories::MockSessionsRepository,
    }

    #[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
    #[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
    impl crate::features::sessions::domain::repositories::SessionsRepository for RecordingRepository {
        async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
            note(&self.events, "refresh");
            self.inner.list_sessions().await
        }

        async fn create_session(
            &self,
            params: crate::features::sessions::domain::entities::CreateSessionParams,
        ) -> Result<Session, AppFailure> {
            self.inner.create_session(params).await
        }

        async fn rename_session(
            &self,
            request: crate::features::sessions::domain::entities::RenameRequest,
        ) -> Result<Session, AppFailure> {
            self.inner.rename_session(request).await
        }

        async fn kill_session(&self, id: String) -> Result<(), AppFailure> {
            self.inner.kill_session(id).await
        }
    }

    struct WakeRig {
        runtime: &'static frust_reactive::ReactiveRuntime,
        owner: Option<frust_reactive::Owner>,
        bus: crate::net::wake::WakeBus,
        events: Events,
        controller: Arc<SessionsController>,
    }

    impl WakeRig {
        fn mount() -> Self {
            let runtime = frust_reactive::ReactiveRuntime::init(Arc::new(|| {}));
            let events: Events = Events::default();
            let controller = Arc::new(SessionsController::new(Arc::new(RecordingRepository {
                events: Arc::clone(&events),
                inner:
                    crate::features::sessions::data::repositories::MockSessionsRepository::seeded(),
            })));
            let connection = Arc::new(ConnectionController::with_backend(Arc::new(
                RecordingBackend(Arc::clone(&events)),
            )));
            connection
                .server_info
                .set(Some(crate::connection::ServerInfo {
                    endpoint: "host:1".to_string(),
                    trust_mode: crate::connection::TrustMode::System,
                    tls_label: String::new(),
                    version: String::new(),
                    latency_ms: 10,
                    backend_versions: Vec::new(),
                    available_backends: Vec::new(),
                    capabilities: Default::default(),
                    is_read_only: false,
                    server_version: String::new(),
                    latest_version: None,
                }));
            let bus = crate::net::wake::WakeBus::new();
            let owner = frust_reactive::Owner::new();
            owner.with(|| {
                spawn_wake_loop(
                    bus.subscribe(),
                    Arc::clone(&controller),
                    connection,
                    HeartbeatState::new(),
                )
            });
            let first = Arc::clone(&controller);
            spawn_local(async move { first.refresh().await });
            let rig = Self {
                runtime,
                owner: Some(owner),
                bus,
                events,
                controller,
            };
            rig.pump();
            assert!(rig.controller.loaded.get_untracked());
            rig.events.lock().expect("events").clear();
            rig
        }

        /// Controller calls hop to the background runtime and back, so one drain is not enough.
        fn pump(&self) {
            for _ in 0..60 {
                self.runtime.pump_local();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_network_change_wake_reconnects_then_refreshes_once_and_pings_once() {
        let rig = WakeRig::mount();

        rig.bus.publish(WakeReason::NetworkChanged);
        rig.pump();

        let events = noted(&rig.events);
        assert_eq!(events.first(), Some(&"reconnect"), "{events:?}");
        assert_eq!(
            events.iter().filter(|e| **e == "refresh").count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events.iter().filter(|e| **e == "ping").count(),
            1,
            "{events:?}"
        );
        assert_eq!(events.len(), 3, "{events:?}");
    }

    #[test]
    fn a_foregrounded_wake_redials_then_refreshes_once_and_pings_once() {
        let rig = WakeRig::mount();

        rig.bus.publish(WakeReason::Foregrounded);
        rig.pump();

        let events = noted(&rig.events);
        assert_eq!(events.first(), Some(&"reconnect"), "{events:?}");
        assert_eq!(
            events.iter().filter(|e| **e == "reconnect").count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events.iter().filter(|e| **e == "refresh").count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events.iter().filter(|e| **e == "ping").count(),
            1,
            "{events:?}"
        );
    }

    #[test]
    fn a_wake_while_the_poll_is_covered_does_nothing() {
        let rig = WakeRig::mount();
        rig.controller.pause_until_depth(0);

        rig.bus.publish(WakeReason::NetworkChanged);
        rig.pump();

        assert_eq!(noted(&rig.events), Vec::<&str>::new());
    }

    #[test]
    fn unmounting_ends_the_wake_loop_and_releases_what_it_held() {
        let mut rig = WakeRig::mount();
        assert!(
            Arc::strong_count(&rig.controller) > 1,
            "the running loop holds the controller"
        );

        drop(rig.owner.take());
        rig.pump();

        assert_eq!(
            Arc::strong_count(&rig.controller),
            1,
            "cleanup ended the loop with no wake published"
        );
        rig.bus.publish(WakeReason::NetworkChanged);
        rig.pump();
        assert_eq!(
            noted(&rig.events),
            Vec::<&str>::new(),
            "a late wake reaches nobody"
        );
    }
}
