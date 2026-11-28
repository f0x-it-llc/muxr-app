//! The `/monitor`, `/monitor/cpu` and `/monitor/processes` screens: one scaffold per route over the
//! shared [`MonitorController`], with the Pro guard, the host strip and the full-page states, and
//! the process sheet whose confirmed signals go back through the processes controller.

use std::cell::RefCell;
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

use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller, host_of};
use crate::failure::AppFailure;
use crate::features::monitor::di::{
    expect_monitor_controller, monitor_env, new_processes_controller,
};
use crate::features::monitor::domain::entities::{
    HistoryRange, ProcessQuery, ProcessRow, ProcessSignal, ProcessSnapshot, ProcessSort,
};
use crate::features::monitor::presentation::controllers::{
    Link, MonitorController, MonitorEnv, ProcessesController, default_process_query,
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
    CpuDetail, HostStrip, OVERVIEW_ROWS, Overview, OverviewTaps, ProcessList, ProcessSheet,
    ProcessTaps, SheetTaps, confirm_body, confirm_title, cpu_detail, cpu_identity, cpu_reading,
    deciding_state, dimmed, disabled_state, host_strip, menu_body, offline_state, overview,
    process_sheet, processes_identity, processes_view, sent_toast, signal_label, unsupported_state,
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
    processes: Option<Processes>,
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

/// The processes view's own controller, started once the guard lets the screen in.
struct Processes {
    controller: Arc<ProcessesController>,
    started: AtomicBool,
}

impl Processes {
    fn mount() -> Self {
        let controller = Arc::new(new_processes_controller());
        let held = Arc::clone(&controller);
        on_cleanup(move || AsRef::<ControllerCore<AppFailure>>::as_ref(&*held).dispose());
        Self {
            controller,
            started: AtomicBool::new(false),
        }
    }

    fn live(&self) -> &Arc<ProcessesController> {
        if !self.started.swap(true, Ordering::SeqCst) {
            self.controller.start();
        }
        self.controller.observe();
        &self.controller
    }
}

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

/// Opens the process sheet and carries a confirmed signal back through the captured controller.
#[derive(Clone)]
struct SheetOpener {
    overlays: NavigatorController<AppState>,
    controller: Arc<ProcessesController>,
    connection: Arc<ConnectionController>,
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
                    sent.sheet.close();
                }
                Err(failure) => toasts.raise(&failure),
            }
        });
    }
}

/// The open sheet's single-flight latch and the connection it belongs to.
#[derive(Clone)]
struct Sent {
    pending: RwSignal<bool>,
    epoch: u64,
    sheet: SheetHandle,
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

    /// Closing releases the pin, unless another sheet has taken it since.
    fn init(&self) -> ProcessSheetState {
        let (controller, pick) = (Arc::clone(&self.opener.controller), self.pick());
        on_cleanup(move || {
            if controller.selected.try_get_untracked() == Some(Some(pick)) {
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
        let snapshot = controller.snapshot.get();
        let pick = self.pick();
        let current_server = controller.selected.get() == Some(pick)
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
            sheet: self.sheet.clone(),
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
                busy: controller.signalling.get() || state.pending.get(),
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
        MonitorState {
            controller,
            started,
            connection: expect_connection_controller(),
            pro: expect_pro_controller(),
            guard: Guard::Deciding,
            deciding_elapsed: deciding_timer(),
            nav: app_nav(),
            rows,
            processes: (self.view == MonitorView::Processes).then(Processes::mount),
        }
    }

    fn build(&self, state: &mut MonitorState) -> impl View<MonitorState> {
        self.apply_guard(state);
        if state.guard != Guard::Allowed
            && let Some(rows) = &state.rows
        {
            rows.stop();
        }
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let colors = Palette::from_theme(&active_theme());
        let body: AnyView<MonitorState> = match state.guard {
            Guard::Allowed => self.body(state, &colors),
            Guard::Deciding => any(deciding_state::<MonitorState>(&colors)),
            Guard::Redirected => any(SizedBox::<MonitorState>(Some(0.0), Some(0.0))),
        };
        let page = container(body).fill(colors.base);
        if responsive.wide_clamp {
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

    fn body(&self, state: &MonitorState, colors: &Palette) -> AnyView<MonitorState> {
        state.controller.observe();
        let link = state.controller.link.get();
        if !matches!(link, Link::Live | Link::Stale { .. })
            && let Some(rows) = &state.rows
        {
            rows.stop();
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
            Link::Live | Link::Stale { .. } => self.live_body(state, link, colors),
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
        let controller = &state.controller;
        let (sample, host) = (controller.latest.get(), controller.host.get());
        let (live, shown) = (controller.live.get(), controller.range_series.get());
        let (cores, core_history) = (controller.cores.get(), controller.core_history.get());
        let (total, system, drawn) = match &shown {
            Some(range) => (&range.cpu_total, &range.cpu_system, range.range),
            None => (&live.cpu_total, &live.cpu_system, HistoryRange::OneMinute),
        };
        let selector = Arc::clone(controller);
        cpu_detail(
            &CpuDetail {
                sample: sample.as_ref(),
                host: host.as_ref(),
                now_ms: now_ms(),
                selected: controller.range.get().unwrap_or_default(),
                shown: drawn,
                total,
                system,
                cores: &cores,
                core_history: &core_history,
            },
            Rc::new(move |range| selector.select_range(range)),
            colors,
        )
    }

    fn processes_page(
        &self,
        state: &MonitorState,
        processes: &Processes,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = processes.live();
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
        colors: &Palette,
    ) -> AnyView<MonitorState> {
        let host = state.controller.host.get();
        let (identity, reading) = match (self.view, &state.processes) {
            (MonitorView::Cpu, _) => {
                let sample = state.controller.latest.get();
                (
                    cpu_identity(host.as_ref(), sample.as_ref()),
                    cpu_reading(sample.as_ref()),
                )
            }
            (MonitorView::Processes, Some(processes)) => {
                let snapshot = processes.live().snapshot.get();
                (processes_identity(snapshot.as_ref()), None)
            }
            _ => (None, None),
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
        let content: AnyView<MonitorState> = match (self.view, &state.rows, &state.processes) {
            (MonitorView::Overview, Some(rows), _) => {
                any(safe_area(scroll_view(self.overview_page(state, rows, colors))).top(false))
            }
            (MonitorView::Cpu, _, _) => {
                any(safe_area(scroll_view(self.cpu_page(state, colors))).top(false))
            }
            (MonitorView::Processes, _, Some(processes)) => {
                any(safe_area(self.processes_page(state, processes, colors)).top(false))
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
