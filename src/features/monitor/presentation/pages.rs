//! The `/monitor`, `/monitor/cpu` and `/monitor/processes` screens: one scaffold per route over the
//! app-scoped vitals session and process lists (the full-band dashboard on every route), with the
//! Pro guard, the host strip and the full-page states.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use clean_signals_frust::use_failure_listener;
use frust::{
    Align, Alignment, AnyView, Axis, Component, CrossAxisAlignment, Either, FlexView, Get,
    NavigatorController, RwSignal, Set, SizedBox, View, WindowMetrics, any, component, container,
    flexible, inflexible, on_cleanup, safe_area, scroll_view, spawn_local, use_context,
};

use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller, host_of};
use crate::failure::AppFailure;
use crate::features::monitor::di::{expect_monitor_controller, expect_process_lists};
use crate::features::monitor::domain::entities::HistoryRange;
use crate::features::monitor::presentation::controllers::{Link, MonitorController, ProcessesHold};
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::UpgradeContext;
use crate::features::pro::presentation::controller::ProController;
use crate::features::pro::presentation::widgets::upgrade_sheet::show_upgrade_sheet_for;
use crate::responsive::Responsive;
use crate::routes::{MONITOR_ROUTE, MonitorView, Nav, app_nav, monitor_location};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::show_sheet;
use crate::ui::toasts::app_toasts;

use super::actions::{CLOCK_OFFSET_S, SheetOpener, choose_sort, now_ms};
use super::widgets::{
    CpuReadings, Dashboard, DashboardTaps, HostStrip, Overview, OverviewTaps, ProcessList,
    ProcessTable, ProcessTaps, TableTaps, branded_identity, cpu_detail, cpu_identity, cpu_reading,
    dashboard, deciding_state, dimmed, disabled_state, host_strip, menu_body, offline_state,
    overview, processes_identity, processes_meta, processes_view, unsupported_state,
    unverified_state,
};

const CLAMP_WIDTH: f64 = 640.0;

/// How long the guard waits on an unresolved entitlement before it offers a retry.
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
    deciding: DecidingWait,
    nav: Nav,
    list: Arc<ProcessesHold>,
    top: Option<Arc<ProcessesHold>>,
    cover: Arc<Cover>,
    chips: Arc<AtomicBool>,
    bar_pending: RwSignal<bool>,
}

impl MonitorState {
    /// Nothing of this mount streams or toasts.
    fn idle(&self) {
        self.chips.store(false, Ordering::SeqCst);
        self.list.run(false);
        if let Some(top) = &self.top {
            top.run(false);
        }
    }
}

/// The Pro guard's verdict: waits while the entitlement is unresolved, then lets in, sends a free
/// tier away, or holds on a retry when the store never answered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Guard {
    Deciding,
    Unverified,
    Allowed,
    Redirected,
}

/// Set by a card tap before its push lands; lifted once the route has left the overview and come back.
#[derive(Default)]
struct Cover {
    covered: AtomicBool,
    left: AtomicBool,
}

impl Cover {
    fn cover(&self) {
        self.covered.store(true, Ordering::SeqCst);
        self.left.store(false, Ordering::SeqCst);
    }

    fn uncovered(&self, on_top: bool) -> bool {
        if self.covered.load(Ordering::SeqCst) {
            if !on_top {
                self.left.store(true, Ordering::SeqCst);
            } else if self.left.load(Ordering::SeqCst) {
                self.covered.store(false, Ordering::SeqCst);
            }
        }
        on_top && !self.covered.load(Ordering::SeqCst)
    }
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

/// A press with no overview mounted is ignored.
pub fn open_monitor_menu(_state: &mut AppState) {
    let Some(chrome) = MONITOR_CHROME.with(|cell| cell.borrow().clone()) else {
        return;
    };
    let controller = chrome.controller;
    show_sheet(&chrome.overlays, move |sheet| menu_body(&controller, sheet));
}

/// The bounded wait on the store: `elapsed` flips [`DECIDING_LIMIT`] after the latest [`Self::begin`];
/// a screen torn down first is never written.
#[derive(Clone)]
struct DecidingWait {
    elapsed: RwSignal<bool>,
    alive: Arc<AtomicBool>,
    round: Arc<AtomicU64>,
}

impl DecidingWait {
    fn mounted() -> Self {
        let alive = Arc::new(AtomicBool::new(true));
        let mounted = Arc::clone(&alive);
        on_cleanup(move || mounted.store(false, Ordering::SeqCst));
        Self {
            elapsed: RwSignal::new(false),
            alive,
            round: Arc::default(),
        }
    }

    /// Asks the store while the entitlement is still a guess and restarts the wait; an earlier round's timer is void.
    fn begin(&self, pro: &Arc<ProController>) {
        let round = self.round.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.elapsed.try_set(false);
        let asking = Arc::clone(pro);
        spawn_local(async move { asking.resolve().await });
        let wait = self.clone();
        spawn_local(async move {
            clean_signals::time::sleep(DECIDING_LIMIT).await;
            if wait.alive.load(Ordering::SeqCst) && wait.round.load(Ordering::SeqCst) == round {
                let _ = wait.elapsed.try_set(true);
            }
        });
    }
}

/// The per-core history runs while the cpu view is mounted; leaving it returns to the live minute.
fn follow_the_cpu_view(controller: &Arc<MonitorController>) {
    controller.follow_cores(true);
    let held = Arc::clone(controller);
    on_cleanup(move || {
        held.follow_cores(false);
        held.select_range(HistoryRange::OneMinute);
    });
}

/// One subscription per mount; only the mount showing range chips on top raises a failed fetch.
fn toast_range_failures(controller: &MonitorController) -> Arc<AtomicBool> {
    let chips = Arc::new(AtomicBool::new(false));
    let showing = Arc::clone(&chips);
    use_failure_listener(controller.core().failures(), move |failure: AppFailure| {
        if showing.load(Ordering::SeqCst) {
            app_toasts().raise(&failure);
        }
    });
    chips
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
        let chips = toast_range_failures(&controller);
        let lists = expect_process_lists();
        let list = Arc::new(ProcessesHold::new(lists.shared));
        let top = (self.view == MonitorView::Overview).then(|| {
            self.publish_menu(&controller);
            Arc::new(ProcessesHold::new(lists.top))
        });
        let (unmounted, unmounted_top) = (Arc::clone(&list), top.clone());
        on_cleanup(move || {
            unmounted.run(false);
            if let Some(top) = &unmounted_top {
                top.run(false);
            }
        });
        let pro = expect_pro_controller();
        let deciding = DecidingWait::mounted();
        deciding.begin(&pro);
        MonitorState {
            controller,
            started,
            connection: expect_connection_controller(),
            pro,
            guard: Guard::Deciding,
            deciding,
            nav: app_nav(),
            list,
            top,
            cover: Arc::default(),
            chips,
            bar_pending: RwSignal::new(false),
        }
    }

    fn build(&self, state: &mut MonitorState) -> impl View<MonitorState> {
        self.apply_guard(state);
        if state.guard != Guard::Allowed {
            state.idle();
        }
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let full = responsive.is_full();
        let colors = Palette::from_theme(&active_theme());
        let body: AnyView<MonitorState> = match state.guard {
            Guard::Allowed => self.body(state, full, &colors),
            Guard::Deciding => any(deciding_state::<MonitorState>(&colors)),
            Guard::Unverified => any(unverified_state(|state: &mut MonitorState| {
                state.deciding.begin(&state.pro);
            })),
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
        let elapsed = state.deciding.elapsed.get();
        let unknown = state.pro.is_deciding(ProFeature::ServerMonitor);
        if usable {
            if state.guard != Guard::Allowed {
                state.guard = Guard::Allowed;
                if !state.started.swap(true, Ordering::SeqCst) {
                    state.controller.start();
                }
            }
        } else if !unknown {
            state.guard = Guard::Redirected;
            redirect_to_sessions(app_nav(), self.overlays.clone(), Arc::clone(&state.pro));
        } else if elapsed {
            state.guard = Guard::Unverified;
        } else {
            state.guard = Guard::Deciding;
        }
    }

    fn body(&self, state: &MonitorState, full: bool, colors: &Palette) -> AnyView<MonitorState> {
        state.controller.observe();
        let link = state.controller.link.get();
        if !matches!(link, Link::Live | Link::Stale { .. }) {
            state.idle();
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

    /// Paused, no list streams; what each list last showed stays on screen.
    fn run_lists(&self, state: &MonitorState, full: bool) {
        let paused = state.controller.paused.get();
        let on_top = state.nav.route_observer().path() == monitor_location(self.view);
        let chips = full || self.view == MonitorView::Cpu;
        state.chips.store(chips && on_top, Ordering::SeqCst);
        let shared = full || self.view == MonitorView::Processes;
        state.list.run(shared && !paused);
        if shared {
            state.list.list().observe();
        }
        if let Some(top) = &state.top {
            let uncovered = !full && state.cover.uncovered(on_top);
            top.run(uncovered && !paused);
        }
    }

    fn overview_page(
        &self,
        state: &MonitorState,
        top: &Arc<ProcessesHold>,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = &state.controller;
        top.list().observe();
        let processes = top.list().snapshot.get();
        let (sample, host) = (controller.latest.get(), controller.host.get());
        let (live, cores, disks) = (
            controller.live.get(),
            controller.cores.get(),
            controller.disks.get(),
        );
        let push = |view: MonitorView| -> Rc<dyn Fn()> {
            let (top, cover, nav) = (Arc::clone(top), Arc::clone(&state.cover), state.nav.clone());
            Rc::new(move || {
                cover.cover();
                top.run(false);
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
            &readings.detail(now_ms()),
            Rc::new(move |range| selector.select_range(range)),
            colors,
        )
    }

    /// Paused, the dashboard's list holds still and takes no taps.
    fn dashboard_page(
        &self,
        state: &MonitorState,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = &state.controller;
        let rows = state.list.list();
        let live = !controller.paused.get();
        let (snapshot, query, filter, selected) = (
            rows.snapshot.get(),
            rows.query.get(),
            rows.filter.get(),
            rows.selected.get(),
        );
        let busy = !live || rows.signalling.get() || state.bar_pending.get();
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
                cpu: readings.detail(now_ms()),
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
                table: self.table_taps(state, live),
            },
            colors,
        )
    }

    /// A still list takes no taps; the action bar confirms and signals through the sheet's path.
    fn table_taps(&self, state: &MonitorState, live: bool) -> TableTaps {
        if !live {
            return TableTaps {
                rows: ProcessTaps {
                    on_filter: Rc::new(|_| {}),
                    on_sort: Rc::new(|_| {}),
                    on_open: Rc::new(|_| {}),
                },
                on_details: Rc::new(|_| {}),
                on_signal: Rc::new(|_, _| {}),
            };
        }
        let rows = state.list.list();
        let opener = SheetOpener::new(
            self.overlays.clone(),
            Arc::clone(rows),
            Arc::clone(&state.connection),
            true,
        );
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
            on_signal: Rc::new(move |signal, row| opener.confirm_from_bar(signal, row, pending)),
        }
    }

    /// Paused, the list holds still and takes no taps, as the dashboard's does.
    fn processes_page(
        &self,
        state: &MonitorState,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = state.list.list();
        let live = !state.controller.paused.get();
        let (snapshot, query, filter) = (
            controller.snapshot.get(),
            controller.query.get(),
            controller.filter.get(),
        );
        let (filtering, sorting) = (Arc::clone(controller), Arc::clone(controller));
        let opener = SheetOpener::new(
            self.overlays.clone(),
            Arc::clone(controller),
            Arc::clone(&state.connection),
            false,
        );
        processes_view(
            &ProcessList {
                snapshot: snapshot.as_ref(),
                filter: &filter,
                sort: query.sort,
                reverse: query.reverse,
            },
            &ProcessTaps {
                on_filter: Rc::new(move |typed| {
                    if live {
                        filtering.set_filter(typed);
                    }
                }),
                on_sort: Rc::new(move |sort| {
                    if live {
                        choose_sort(&sorting, sort);
                    }
                }),
                on_open: Rc::new(move |row| {
                    if live {
                        opener.open(row);
                    }
                }),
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
        self.run_lists(state, full);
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
                let snapshot = state.list.list().snapshot.get();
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
        let content: AnyView<MonitorState> = match (self.view, &state.top) {
            _ if full => any(safe_area(self.dashboard_page(state, colors)).top(false)),
            (MonitorView::Overview, Some(top)) => {
                any(safe_area(scroll_view(self.overview_page(state, top, colors))).top(false))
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
