//! The `/monitor`, `/monitor/cpu` and `/monitor/processes` screens: one scaffold per route over the
//! shared [`MonitorController`] (the full-band dashboard on every route), with the Pro guard, the
//! host strip, the full-page states, and the confirmed signals sent through the processes controller.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clean_signals::ControllerCore;
use clean_signals_frust::use_failure_listener;
use frust::{
    Align, Alignment, AnyView, Axis, Component, CrossAxisAlignment, Either, FlexView, Get,
    GetUntracked, NavigatorController, RwSignal, Set, SizedBox, View, WindowMetrics, any,
    component, container, flexible, inflexible, on_cleanup, safe_area, scroll_view, spawn_local,
    use_context,
};
use frust_charts::{Samples, Series};

use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller, host_of};
use crate::failure::AppFailure;
use crate::features::monitor::di::{
    expect_monitor_controller, monitor_env, new_processes_controller,
};
use crate::features::monitor::domain::entities::{
    HistoryRange, HostInfo, ProcessQuery, ProcessRow, ProcessSignal, ProcessSnapshot, ProcessSort,
    VitalsSample,
};
use crate::features::monitor::presentation::controllers::{
    Link, LiveSeries, MonitorController, MonitorEnv, ProcessesController, RangeSeries,
    default_process_query,
};
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::UpgradeContext;
use crate::features::pro::presentation::controller::ProController;
use crate::features::pro::presentation::widgets::upgrade_sheet::show_upgrade_sheet_for;
use crate::responsive::Responsive;
use crate::routes::{MONITOR_ROUTE, MonitorView, Nav, app_nav, monitor_location};
use crate::ui::dialogs::confirm_dialog;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::SheetHandle;
use crate::ui::sheet::show_sheet;
use crate::ui::toasts::app_toasts;

use super::widgets::{
    CpuDetail, Dashboard, DashboardTaps, HostStrip, OVERVIEW_ROWS, Overview, OverviewTaps,
    ProcessList, ProcessSheet, ProcessTable, ProcessTaps, SheetTaps, TableTaps, branded_identity,
    confirm_body, confirm_title, cpu_detail, cpu_identity, cpu_reading, dashboard, deciding_state,
    dimmed, disabled_state, host_strip, menu_body, offline_state, overview, process_sheet,
    processes_identity, processes_meta, processes_view, sent_toast, signal_label,
    unsupported_state,
};

const CLAMP_WIDTH: f64 = 640.0;

/// No local time zone reaches the app, so a process's start clock reads in UTC.
const CLOCK_OFFSET_S: i64 = 0;

/// How long the guard waits on an unresolved entitlement before it fails closed.
pub const DECIDING_LIMIT: Duration = Duration::from_secs(5);

pub fn monitor_page(
    view: MonitorView,
    overlays: NavigatorController<AppState>,
) -> impl View<AppState> {
    component(MonitorScreen { view, overlays })
}

pub struct MonitorScreen {
    view: MonitorView,
    overlays: NavigatorController<AppState>,
}

pub struct MonitorState {
    controller: Arc<MonitorController>,
    started: Arc<AtomicBool>,
    connection: Arc<ConnectionController>,
    pro: Arc<ProController>,
    guard: Guard,
    deciding_elapsed: RwSignal<bool>,
    nav: Nav,
    rows: Option<TopRows>,
    claim: RowsClaim,
    bar_pending: RwSignal<bool>,
}

/// The Pro guard's verdict: waits while the entitlement is unresolved, then lets in or sends away.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Guard {
    Deciding,
    Allowed,
    Redirected,
}

#[derive(Clone)]
struct MenuChrome {
    id: u64,
    overlays: NavigatorController<AppState>,
    controller: Arc<MonitorController>,
}

thread_local! {
    /// Tagged so a cleanup withdraws only its own mount: an incoming page builds before the outgoing one tears down.
    static MONITOR_CHROME: RefCell<Option<MenuChrome>> = const { RefCell::new(None) };
}

static NEXT_CHROME_ID: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn overview_query() -> ProcessQuery {
    ProcessQuery {
        sort: ProcessSort::Cpu,
        limit: OVERVIEW_ROWS,
        ..default_process_query()
    }
}

#[derive(Default)]
struct RowsInner {
    live: Option<Arc<ProcessesController>>,
    last: Option<ProcessSnapshot>,
    covered: bool,
    landed: bool,
}

/// The overview's top processes: one controller per stretch on top, disposed when a push covers
/// the overview or it unmounts, so no row stream runs under a sub-route.
#[derive(Clone)]
struct TopRows {
    env: MonitorEnv,
    inner: Arc<Mutex<RowsInner>>,
}

impl TopRows {
    fn new(env: MonitorEnv) -> Self {
        Self {
            env,
            inner: Arc::default(),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut RowsInner) -> R) -> R {
        f(&mut self.inner.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn stop(&self) {
        let ended = self.with(|inner| inner.live.take());
        if let Some(controller) = ended {
            if let Some(snapshot) = controller.snapshot.try_get_untracked().flatten() {
                self.with(|inner| inner.last = Some(snapshot));
            }
            AsRef::<ControllerCore<AppFailure>>::as_ref(&*controller).dispose();
        }
    }

    /// Held until the route has moved off the overview and come back.
    fn cover(&self) {
        self.stop();
        self.with(|inner| {
            inner.covered = true;
            inner.landed = false;
        });
    }

    /// Runs while the overview is on top and the monitor is not paused.
    fn sync(&self, on_top: bool, paused: bool) -> Option<ProcessSnapshot> {
        let run = self.with(|inner| {
            if inner.covered {
                if !on_top {
                    inner.landed = true;
                } else if inner.landed {
                    inner.covered = false;
                }
            }
            on_top && !inner.covered && !paused
        });
        if !run {
            self.stop();
            return self.with(|inner| inner.last.clone());
        }
        let started = self.with(|inner| inner.live.clone());
        let controller = started.unwrap_or_else(|| {
            let controller = Arc::new(ProcessesController::new(self.env.clone()));
            controller.query.set(overview_query());
            controller.start();
            self.with(|inner| inner.live = Some(Arc::clone(&controller)));
            controller
        });
        controller.observe();
        controller
            .snapshot
            .get()
            .or_else(|| self.with(|inner| inner.last.clone()))
    }
}

/// What a released process list is rebuilt from, for the server it was read on.
#[derive(Clone, Default)]
struct Kept {
    epoch: u64,
    query: Option<ProcessQuery>,
    filter: String,
    pick: Option<(u32, i64)>,
    last: Option<ProcessSnapshot>,
}

impl Kept {
    fn of(controller: &ProcessesController, epoch: u64) -> Self {
        Kept {
            epoch,
            query: controller.query.try_get_untracked(),
            filter: controller.filter.try_get_untracked().unwrap_or_default(),
            pick: controller.selected.try_get_untracked().flatten(),
            last: controller.snapshot.try_get_untracked().flatten(),
        }
    }
}

/// `creator` is the mount whose owner the controller's signals live under.
struct Held {
    controller: Arc<ProcessesController>,
    creator: u64,
}

#[derive(Default)]
struct SharedRows {
    holders: BTreeSet<u64>,
    held: Option<Held>,
    kept: Kept,
}

thread_local! {
    /// The process list the monitor routes share, so a sub-route or a resize opens no second one.
    static SHARED_ROWS: RefCell<SharedRows> = RefCell::default();
}

/// One mount's claim on the shared process list: the processes route always holds it, the other
/// routes while they show the dashboard live.
struct RowsClaim {
    id: u64,
    connection: Arc<ConnectionController>,
}

impl RowsClaim {
    fn mount(connection: Arc<ConnectionController>) -> Self {
        let id = NEXT_CHROME_ID.fetch_add(1, Ordering::Relaxed);
        let unmounted = Arc::clone(&connection);
        on_cleanup(move || release_rows(id, true, &unmounted));
        Self { id, connection }
    }

    fn hold(&self) -> Arc<ProcessesController> {
        let held = SHARED_ROWS.with(|cell| {
            let mut shared = cell.borrow_mut();
            shared.holders.insert(self.id);
            shared
                .held
                .as_ref()
                .map(|held| Arc::clone(&held.controller))
        });
        let controller = held.unwrap_or_else(|| self.revive());
        controller.observe();
        controller
    }

    /// Picks up the kept query, filter, pin and rows when they belong to this server.
    fn revive(&self) -> Arc<ProcessesController> {
        let kept = self.kept_for(self.connection.connection_epoch.get_untracked());
        let controller = Arc::new(new_processes_controller());
        if let Some(query) = kept.query {
            controller.query.set(query);
        }
        controller.filter.set(kept.filter);
        controller.selected.set(kept.pick);
        controller.snapshot.set(kept.last);
        controller.start();
        SHARED_ROWS.with(|cell| {
            cell.borrow_mut().held = Some(Held {
                controller: Arc::clone(&controller),
                creator: self.id,
            });
        });
        controller
    }

    fn release(&self) {
        release_rows(self.id, false, &self.connection);
    }

    fn kept_for(&self, epoch: u64) -> Kept {
        let kept = SHARED_ROWS.with(|cell| cell.borrow().kept.clone());
        if kept.epoch == epoch {
            kept
        } else {
            Kept::default()
        }
    }
}

/// The last holder out closes the list and keeps what rebuilds it; an unmount also ends a list
/// created under its owner, and the last mount out keeps nothing.
fn release_rows(id: u64, ending: bool, connection: &ConnectionController) {
    let ended = SHARED_ROWS.with(|cell| {
        let mut shared = cell.borrow_mut();
        shared.holders.remove(&id);
        let last = shared.holders.is_empty();
        if ending && last {
            shared.kept = Kept::default();
        }
        let orphaned = ending && shared.held.as_ref().is_some_and(|held| held.creator == id);
        (last || orphaned)
            .then(|| shared.held.take())
            .flatten()
            .map(|held| (held.controller, !(ending && last)))
    });
    let Some((controller, keep)) = ended else {
        return;
    };
    if keep {
        let epoch = connection
            .connection_epoch
            .try_get_untracked()
            .unwrap_or_default();
        let kept = Kept::of(&controller, epoch);
        SHARED_ROWS.with(|cell| cell.borrow_mut().kept = kept);
    }
    AsRef::<ControllerCore<AppFailure>>::as_ref(&*controller).dispose();
}

/// A new column sorts its own way; the active one flips.
fn choose_sort(controller: &Arc<ProcessesController>, sort: ProcessSort) {
    let Some(query) = controller.query.try_get_untracked() else {
        return;
    };
    if query.sort == sort {
        controller.set_reverse(!query.reverse);
    } else {
        controller.set_sort(sort);
        controller.set_reverse(false);
    }
}

/// Opens the process sheet and carries a confirmed signal, from the sheet or the dashboard's action
/// bar, back through the captured controller. `keeps_pick` leaves the selection after the sheet.
#[derive(Clone)]
struct SheetOpener {
    overlays: NavigatorController<AppState>,
    controller: Arc<ProcessesController>,
    connection: Arc<ConnectionController>,
    keeps_pick: bool,
}

impl SheetOpener {
    fn open(&self, row: &ProcessRow) {
        self.controller.select(Some((row.pid, row.start_unix_s)));
        let (opener, opened) = (self.clone(), row.clone());
        show_sheet(&self.overlays, move |sheet| {
            component(ProcessSheetScreen {
                opener: opener.clone(),
                opened: opened.clone(),
                sheet: sheet.clone(),
            })
        });
    }

    fn toggle(&self, row: &ProcessRow) {
        let pick = (row.pid, row.start_unix_s);
        let chosen = self.controller.selected.try_get_untracked().flatten();
        self.controller
            .select((chosen != Some(pick)).then_some(pick));
    }

    fn still_open(&self, pick: (u32, i64), epoch: u64) -> bool {
        self.controller.selected.try_get_untracked() == Some(Some(pick))
            && self.connection.connection_epoch.try_get_untracked() == Some(epoch)
    }

    fn confirm(&self, signal: ProcessSignal, opened: &ProcessRow, sent: Sent) {
        if sent.busy() || self.controller.signalling.get_untracked() {
            return;
        }
        let (host, version) = self
            .connection
            .server_info
            .get_untracked()
            .map(|info| (host_of(&info.endpoint).to_string(), info.server_version))
            .unwrap_or_default();
        let (pick, name) = ((opened.pid, opened.start_unix_s), opened.name.clone());
        let opener = self.clone();
        confirm_dialog(
            &self.overlays,
            confirm_title(signal, &name),
            confirm_body(signal, opened.pid, &host, &version),
            signal_label(signal),
            move |_app: &mut AppState| opener.send(signal, pick, name.clone(), sent.clone()),
        );
    }

    /// Only the server the sheet was opened on, and only once at a time.
    fn send(&self, signal: ProcessSignal, pick: (u32, i64), name: String, sent: Sent) {
        if !self.still_open(pick, sent.epoch) || sent.busy() {
            return;
        }
        let _ = sent.pending.try_set(true);
        let (controller, toasts) = (Arc::clone(&self.controller), app_toasts());
        spawn_local(async move {
            let result = controller.signal(pick.0, pick.1, signal).await;
            let _ = sent.pending.try_set(false);
            match result {
                Ok(()) => {
                    toasts.show(sent_toast(signal, &name));
                    if let Some(sheet) = &sent.sheet {
                        sheet.close();
                    }
                }
                Err(failure) => toasts.raise(&failure),
            }
        });
    }
}

/// A sender's single-flight latch, the connection it belongs to, and the sheet it closes, if any.
#[derive(Clone)]
struct Sent {
    pending: RwSignal<bool>,
    epoch: u64,
    sheet: Option<SheetHandle>,
}

impl Sent {
    fn busy(&self) -> bool {
        self.pending.try_get_untracked().unwrap_or(true)
    }
}

struct ProcessSheetScreen {
    opener: SheetOpener,
    opened: ProcessRow,
    sheet: SheetHandle,
}

struct ProcessSheetState {
    epoch: u64,
    pending: RwSignal<bool>,
    others: RwSignal<bool>,
}

impl ProcessSheetScreen {
    fn pick(&self) -> (u32, i64) {
        (self.opened.pid, self.opened.start_unix_s)
    }
}

impl Component for ProcessSheetScreen {
    type State = ProcessSheetState;

    /// Closing releases the pin, unless another sheet has taken it since or the opener keeps it.
    fn init(&self) -> ProcessSheetState {
        let (controller, pick) = (Arc::clone(&self.opener.controller), self.pick());
        let keeps = self.opener.keeps_pick;
        on_cleanup(move || {
            if !keeps && controller.selected.try_get_untracked() == Some(Some(pick)) {
                controller.select(None);
            }
        });
        ProcessSheetState {
            epoch: self.opener.connection.connection_epoch.get_untracked(),
            pending: RwSignal::new(false),
            others: RwSignal::new(false),
        }
    }

    fn build(&self, state: &mut ProcessSheetState) -> impl View<ProcessSheetState> {
        let colors = Palette::from_theme(&active_theme());
        let (controller, connection) = (&self.opener.controller, &self.opener.connection);
        let snapshot = controller.snapshot.try_get().flatten();
        let pick = self.pick();
        let current_server = controller.selected.try_get() == Some(Some(pick))
            && connection.connection_epoch.get() == state.epoch;
        let listed = snapshot
            .as_ref()
            .filter(|_| current_server)
            .and_then(|s| s.rows.iter().find(|r| (r.pid, r.start_unix_s) == pick));
        let row = listed.unwrap_or(&self.opened);
        let parent = row.parent_pid.and_then(|ppid| {
            snapshot
                .as_ref()
                .filter(|_| current_server)?
                .rows
                .iter()
                .find(|r| r.pid == ppid)
                .map(|r| r.name.as_str())
        });
        let sent = Sent {
            pending: state.pending,
            epoch: state.epoch,
            sheet: Some(self.sheet.clone()),
        };
        let (opener, opened) = (self.opener.clone(), self.opened.clone());
        let others = state.others;
        process_sheet(
            &ProcessSheet {
                row,
                parent,
                exited: listed.is_none(),
                now_ms: now_ms(),
                utc_offset_s: CLOCK_OFFSET_S,
                cpu: &controller.selected_cpu,
                read_only: connection.is_read_only.get(),
                busy: controller.signalling.try_get().unwrap_or(true) || state.pending.get(),
                others: state.others.get(),
            },
            &SheetTaps {
                on_signal: Rc::new(move |signal| opener.confirm(signal, &opened, sent.clone())),
                on_others: Rc::new(move || {
                    let _ = others.try_set(true);
                }),
            },
            &colors,
        )
    }
}

/// The vitals a cpu chart reads, taken tracked from the shared controller.
struct CpuReadings {
    sample: Option<VitalsSample>,
    host: Option<HostInfo>,
    live: LiveSeries,
    shown: Option<RangeSeries>,
    cores: Samples,
    core_history: Vec<Series>,
    selected: HistoryRange,
}

impl CpuReadings {
    fn of(controller: &MonitorController) -> Self {
        CpuReadings {
            sample: controller.latest.get(),
            host: controller.host.get(),
            live: controller.live.get(),
            shown: controller.range_series.get(),
            cores: controller.cores.get(),
            core_history: controller.core_history.get(),
            selected: controller.range.get().unwrap_or_default(),
        }
    }

    /// The selected range's series once fetched, else the live minute.
    fn detail(&self) -> CpuDetail<'_> {
        let (total, system, shown) = match &self.shown {
            Some(range) => (&range.cpu_total, &range.cpu_system, range.range),
            None => (
                &self.live.cpu_total,
                &self.live.cpu_system,
                HistoryRange::OneMinute,
            ),
        };
        CpuDetail {
            sample: self.sample.as_ref(),
            host: self.host.as_ref(),
            now_ms: now_ms(),
            selected: self.selected,
            shown,
            total,
            system,
            cores: &self.cores,
            core_history: &self.core_history,
        }
    }
}

/// A press with no overview mounted is ignored.
pub fn open_monitor_menu(_state: &mut AppState) {
    let Some(chrome) = MONITOR_CHROME.with(|cell| cell.borrow().clone()) else {
        return;
    };
    let controller = chrome.controller;
    show_sheet(&chrome.overlays, move |sheet| menu_body(&controller, sheet));
}

/// Flips once [`DECIDING_LIMIT`] after mount; a screen torn down first is never written.
fn deciding_timer() -> RwSignal<bool> {
    let elapsed = RwSignal::new(false);
    let alive = Arc::new(AtomicBool::new(true));
    let mounted = Arc::clone(&alive);
    on_cleanup(move || mounted.store(false, Ordering::SeqCst));
    spawn_local(async move {
        clean_signals::time::sleep(DECIDING_LIMIT).await;
        if alive.load(Ordering::SeqCst) {
            let _ = elapsed.try_set(true);
        }
    });
    elapsed
}

/// The per-core history runs while the cpu view is mounted; leaving it returns to the live minute.
fn follow_the_cpu_view(controller: &Arc<MonitorController>) {
    controller.follow_cores(true);
    use_failure_listener(controller.core().failures(), |failure: AppFailure| {
        app_toasts().raise(&failure);
    });
    let held = Arc::clone(controller);
    on_cleanup(move || {
        held.follow_cores(false);
        held.select_range(HistoryRange::OneMinute);
    });
}

/// Pops rather than going: a `go` would replace the retained Sessions page under the monitor.
fn redirect_to_sessions(
    nav: Nav,
    overlays: NavigatorController<AppState>,
    pro: Arc<ProController>,
) {
    spawn_local(async move {
        nav.pop();
        let unlocked = nav.clone();
        show_upgrade_sheet_for(
            &overlays,
            pro,
            ProFeature::ServerMonitor,
            UpgradeContext {
                on_unlocked: Rc::new(move || unlocked.push(MONITOR_ROUTE)),
                server_limit: None,
            },
        );
    });
}

impl Component for MonitorScreen {
    type State = MonitorState;

    fn init(&self) -> MonitorState {
        let controller = expect_monitor_controller();
        let started = Arc::new(AtomicBool::new(false));
        let (held, mounted) = (Arc::clone(&controller), Arc::clone(&started));
        on_cleanup(move || {
            if mounted.swap(false, Ordering::SeqCst) {
                held.stop();
            }
        });
        if self.view == MonitorView::Cpu {
            follow_the_cpu_view(&controller);
        }
        let rows = (self.view == MonitorView::Overview).then(|| {
            self.publish_menu(&controller);
            let rows = TopRows::new(monitor_env());
            let unmounted = rows.clone();
            on_cleanup(move || unmounted.stop());
            rows
        });
        let connection = expect_connection_controller();
        MonitorState {
            controller,
            started,
            claim: RowsClaim::mount(Arc::clone(&connection)),
            connection,
            pro: expect_pro_controller(),
            guard: Guard::Deciding,
            deciding_elapsed: deciding_timer(),
            nav: app_nav(),
            rows,
            bar_pending: RwSignal::new(false),
        }
    }

    fn build(&self, state: &mut MonitorState) -> impl View<MonitorState> {
        self.apply_guard(state);
        if state.guard != Guard::Allowed {
            state.claim.release();
            if let Some(rows) = &state.rows {
                rows.stop();
            }
        }
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let full = responsive.is_full();
        let colors = Palette::from_theme(&active_theme());
        let body: AnyView<MonitorState> = match state.guard {
            Guard::Allowed => self.body(state, full, &colors),
            Guard::Deciding => any(deciding_state::<MonitorState>(&colors)),
            Guard::Redirected => any(SizedBox::<MonitorState>(Some(0.0), Some(0.0))),
        };
        let page = container(body).fill(colors.base);
        if responsive.wide_clamp && !full {
            Either::Left(Align(
                Alignment::CENTER,
                SizedBox::<MonitorState>(Some(CLAMP_WIDTH), None).child(page),
            ))
        } else {
            Either::Right(page)
        }
    }
}

impl MonitorScreen {
    /// Tracked on every build, so a revocation while mounted redirects once, and the pop disposes the stream.
    fn apply_guard(&self, state: &mut MonitorState) {
        if state.guard == Guard::Redirected {
            return;
        }
        let usable = state.pro.can_use(ProFeature::ServerMonitor);
        let elapsed = state.deciding_elapsed.get();
        let deciding = state.pro.is_deciding(ProFeature::ServerMonitor) && !elapsed;
        if usable {
            if state.guard != Guard::Allowed {
                state.guard = Guard::Allowed;
                if !state.started.swap(true, Ordering::SeqCst) {
                    state.controller.start();
                }
            }
        } else if !deciding {
            state.guard = Guard::Redirected;
            redirect_to_sessions(app_nav(), self.overlays.clone(), Arc::clone(&state.pro));
        }
    }

    fn body(&self, state: &MonitorState, full: bool, colors: &Palette) -> AnyView<MonitorState> {
        state.controller.observe();
        let link = state.controller.link.get();
        if !matches!(link, Link::Live | Link::Stale { .. }) {
            if self.view != MonitorView::Processes {
                state.claim.release();
            }
            if let Some(rows) = &state.rows {
                rows.stop();
            }
        }
        match link {
            Link::Unsupported => {
                let (host, version) = state
                    .connection
                    .server_info
                    .get()
                    .map(|info| (host_of(&info.endpoint).to_string(), info.server_version))
                    .unwrap_or_default();
                any(unsupported_state(&host, &version))
            }
            Link::Disabled => any(disabled_state()),
            Link::Disconnected => any(offline_state()),
            Link::Live | Link::Stale { .. } => self.live_body(state, link, full, colors),
        }
    }

    fn overview_page(
        &self,
        state: &MonitorState,
        rows: &TopRows,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let on_top = state.nav.route_observer().path() == MONITOR_ROUTE;
        let controller = &state.controller;
        let processes = rows.sync(on_top, controller.paused.get());
        let (sample, host) = (controller.latest.get(), controller.host.get());
        let (live, cores, disks) = (
            controller.live.get(),
            controller.cores.get(),
            controller.disks.get(),
        );
        let push = |view: MonitorView| -> Rc<dyn Fn()> {
            let (rows, nav) = (rows.clone(), state.nav.clone());
            Rc::new(move || {
                rows.cover();
                nav.push(monitor_location(view));
            })
        };
        overview(
            &Overview {
                sample: sample.as_ref(),
                host: host.as_ref(),
                live: &live,
                cores: &cores,
                meters: &controller.meters,
                disks: &disks,
                processes: processes.as_ref(),
            },
            &OverviewTaps {
                on_cpu: push(MonitorView::Cpu),
                on_processes: push(MonitorView::Processes),
            },
            colors,
        )
    }

    fn cpu_page(&self, state: &MonitorState, colors: &Palette) -> impl View<MonitorState> + use<> {
        let readings = CpuReadings::of(&state.controller);
        let selector = Arc::clone(&state.controller);
        cpu_detail(
            &readings.detail(),
            Rc::new(move |range| selector.select_range(range)),
            colors,
        )
    }

    /// Paused, the dashboard lets its list go and shows what it kept; only the processes route
    /// keeps listing, as its phone view does.
    fn dashboard_page(
        &self,
        state: &MonitorState,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = &state.controller;
        if let Some(rows) = &state.rows {
            rows.stop();
        }
        let held = (self.view == MonitorView::Processes || !controller.paused.get())
            .then(|| state.claim.hold());
        if held.is_none() {
            state.claim.release();
        }
        let (snapshot, query, filter, selected) = match &held {
            Some(rows) => (
                rows.snapshot.get(),
                rows.query.get(),
                rows.filter.get(),
                rows.selected.get(),
            ),
            None => {
                let kept = state
                    .claim
                    .kept_for(state.connection.connection_epoch.get());
                (
                    kept.last,
                    kept.query.unwrap_or_else(default_process_query),
                    kept.filter,
                    kept.pick,
                )
            }
        };
        let busy =
            held.as_ref().is_none_or(|rows| rows.signalling.get()) || state.bar_pending.get();
        let readings = CpuReadings::of(controller);
        let disks = controller.disks.get();
        let selector = Arc::clone(controller);
        dashboard(
            &Dashboard {
                overview: Overview {
                    sample: readings.sample.as_ref(),
                    host: readings.host.as_ref(),
                    live: &readings.live,
                    cores: &readings.cores,
                    meters: &controller.meters,
                    disks: &disks,
                    processes: snapshot.as_ref(),
                },
                cpu: readings.detail(),
                table: ProcessTable {
                    list: ProcessList {
                        snapshot: snapshot.as_ref(),
                        filter: &filter,
                        sort: query.sort,
                        reverse: query.reverse,
                    },
                    meta: processes_meta(snapshot.as_ref(), readings.sample.as_ref()),
                    selected,
                    read_only: state.connection.is_read_only.get(),
                    busy,
                    utc_offset_s: CLOCK_OFFSET_S,
                },
            },
            &DashboardTaps {
                on_range: Rc::new(move |range| selector.select_range(range)),
                table: self.table_taps(state, held.as_ref()),
            },
            colors,
        )
    }

    /// A released list takes no taps; the action bar confirms and signals through the sheet's path.
    fn table_taps(
        &self,
        state: &MonitorState,
        held: Option<&Arc<ProcessesController>>,
    ) -> TableTaps {
        let Some(rows) = held else {
            return TableTaps {
                rows: ProcessTaps {
                    on_filter: Rc::new(|_| {}),
                    on_sort: Rc::new(|_| {}),
                    on_open: Rc::new(|_| {}),
                },
                on_details: Rc::new(|_| {}),
                on_signal: Rc::new(|_, _| {}),
            };
        };
        let opener = SheetOpener {
            overlays: self.overlays.clone(),
            controller: Arc::clone(rows),
            connection: Arc::clone(&state.connection),
            keeps_pick: true,
        };
        let (filtering, sorting) = (Arc::clone(rows), Arc::clone(rows));
        let (picking, detailing) = (opener.clone(), opener.clone());
        let pending = state.bar_pending;
        TableTaps {
            rows: ProcessTaps {
                on_filter: Rc::new(move |typed| filtering.set_filter(typed)),
                on_sort: Rc::new(move |sort| choose_sort(&sorting, sort)),
                on_open: Rc::new(move |row| picking.toggle(row)),
            },
            on_details: Rc::new(move |row| detailing.open(row)),
            on_signal: Rc::new(move |signal, row| {
                let sent = Sent {
                    pending,
                    epoch: opener.connection.connection_epoch.get_untracked(),
                    sheet: None,
                };
                opener.confirm(signal, row, sent);
            }),
        }
    }

    fn processes_page(
        &self,
        state: &MonitorState,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = &state.claim.hold();
        let (snapshot, query, filter) = (
            controller.snapshot.get(),
            controller.query.get(),
            controller.filter.get(),
        );
        let (filtering, sorting) = (Arc::clone(controller), Arc::clone(controller));
        let opener = SheetOpener {
            overlays: self.overlays.clone(),
            controller: Arc::clone(controller),
            connection: Arc::clone(&state.connection),
            keeps_pick: false,
        };
        processes_view(
            &ProcessList {
                snapshot: snapshot.as_ref(),
                filter: &filter,
                sort: query.sort,
                reverse: query.reverse,
            },
            &ProcessTaps {
                on_filter: Rc::new(move |typed| filtering.set_filter(typed)),
                on_sort: Rc::new(move |sort| choose_sort(&sorting, sort)),
                on_open: Rc::new(move |row| opener.open(row)),
            },
            colors,
        )
    }

    fn publish_menu(&self, controller: &Arc<MonitorController>) {
        let id = NEXT_CHROME_ID.fetch_add(1, Ordering::Relaxed);
        MONITOR_CHROME.with(|cell| {
            *cell.borrow_mut() = Some(MenuChrome {
                id,
                overlays: self.overlays.clone(),
                controller: Arc::clone(controller),
            });
        });
        on_cleanup(move || {
            MONITOR_CHROME.with(|cell| {
                let mut published = cell.borrow_mut();
                if published.as_ref().is_some_and(|chrome| chrome.id == id) {
                    *published = None;
                }
            });
        });
    }

    fn live_body(
        &self,
        state: &MonitorState,
        link: Link,
        full: bool,
        colors: &Palette,
    ) -> AnyView<MonitorState> {
        let host = state.controller.host.get();
        let (identity, reading) = match self.view {
            _ if full => (host.as_ref().map(|h| branded_identity(h, now_ms())), None),
            MonitorView::Cpu => {
                let sample = state.controller.latest.get();
                (
                    cpu_identity(host.as_ref(), sample.as_ref()),
                    cpu_reading(sample.as_ref()),
                )
            }
            MonitorView::Processes => {
                let snapshot = state.claim.hold().snapshot.get();
                (processes_identity(snapshot.as_ref()), None)
            }
            MonitorView::Overview => (None, None),
        };
        let strip = host_strip::<MonitorState>(
            &HostStrip {
                link,
                host: host.as_ref(),
                interval_ms: state.controller.interval_ms.get(),
                paused: state.controller.paused.get(),
                now_ms: now_ms(),
                identity,
                reading,
            },
            colors,
        );
        if !full && self.view != MonitorView::Processes {
            state.claim.release();
        }
        let content: AnyView<MonitorState> = match (self.view, &state.rows) {
            _ if full => any(safe_area(self.dashboard_page(state, colors)).top(false)),
            (MonitorView::Overview, Some(rows)) => {
                any(safe_area(scroll_view(self.overview_page(state, rows, colors))).top(false))
            }
            (MonitorView::Cpu, _) => {
                any(safe_area(scroll_view(self.cpu_page(state, colors))).top(false))
            }
            (MonitorView::Processes, _) => {
                any(safe_area(self.processes_page(state, colors)).top(false))
            }
            _ => any(SizedBox::<MonitorState>(Some(0.0), Some(0.0))),
        };
        any(FlexView::new(
            Axis::Vertical,
            vec![
                inflexible(strip),
                flexible(1, dimmed(content, link.is_stale())),
            ],
        )
        .cross_axis(CrossAxisAlignment::Stretch))
    }
}
