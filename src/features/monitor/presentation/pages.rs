//! The `/monitor` screens (overview, cpu, memory, disks, network, processes): one scaffold per
//! route over the app-scoped vitals session and process lists, with the Pro guard, the host strip,
//! the reconnecting notice and the full-page states.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use clean_signals_frust::use_failure_listener;
use frust::{
    Align, Alignment, AnyView, Axis, Component, CrossAxisAlignment, EdgeInsets, Either, FlexView,
    Get, GetUntracked, NavigatorController, Padding, RwSignal, Set, SizedBox, View, WindowMetrics,
    any, component, container, flexible, inflexible, on_cleanup, safe_area, scroll_view,
    spawn_local, use_context,
};
use frust_glyph::{GlyphDockMode, GlyphDockSide, TableSort, glyph_docked};

use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller, host_of};
use crate::failure::AppFailure;
use crate::features::monitor::di::{
    close_docked_process, dock_process, docked_process, expect_monitor_controller,
    expect_process_lists, take_process_sheet_reopen,
};
use crate::features::monitor::domain::entities::{HistoryRange, ProcessSnapshot};
use crate::features::monitor::presentation::controllers::{
    Link, MonitorController, ProcessesHold, RangeHistory,
};
use crate::features::monitor::presentation::format;
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::UpgradeContext;
use crate::features::pro::presentation::controller::ProController;
use crate::features::pro::presentation::widgets::upgrade_sheet::show_upgrade_sheet_for;
use crate::features::settings::di::workbench_prefs;
use crate::responsive::{OnWorkbenchStage, Responsive};
use crate::routes::{MONITOR_ROUTE, MonitorView, Nav, SESSIONS_ROUTE, app_nav, monitor_location};
use crate::ui::notice::{NoticeSpec, NoticeTone, notice};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::show_sheet;
use crate::ui::spacing;
use crate::ui::toasts::app_toasts;

use super::actions::{
    CLOCK_OFFSET_S, PanelSheetGuard, ProcessPanelScreen, SheetOpener, choose_sort, now_ms,
    open_sort_menu,
};
use super::widgets::{
    ControlTaps, CpuReadings, DisksDetail, HostStrip, ListTaps, MemoryDetail, MemoryTaps,
    NetworkDetail, Overview, OverviewForm, OverviewTaps, PANEL_LABEL, PANEL_WIDTH, ProcessList,
    ProcessTable, ProcessTaps, STAGE_CPU_TITLE, STAGE_DISKS_TITLE, STAGE_MEMORY_TITLE,
    STAGE_NETWORK_TITLE, STAGE_PROCESSES_TITLE, StageControls, StageStatus, StageTable,
    StageTableTaps, TableTaps, branded_identity, cpu_detail, cpu_identity, cpu_reading,
    deciding_state, dimmed, disabled_state, disks_detail, host_strip, largest_process,
    memory_detail, memory_range_series, menu_body, network_detail, network_range_series,
    offline_state, overview, process_table, processes_identity, processes_meta, processes_view,
    stage_controls, stage_processes, stage_status, unsupported_state, unverified_state,
    uptime_label,
};

const CLAMP_WIDTH: f64 = 640.0;
pub const RECONNECT_TITLE: &str = "Reconnecting";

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
    /// The memory view's own list.
    largest: Option<Arc<ProcessesHold>>,
    cover: Arc<Cover>,
    chips: Arc<AtomicBool>,
    bar_pending: RwSignal<bool>,
    /// The client's own order over the received rows, set by the user column's header.
    user_sort: RwSignal<Option<TableSort>>,
    panel_sheet: PanelSheetGuard,
    /// This mount has drawn the workbench stage and is counted in `ProcessLists::stages`.
    staged: Arc<AtomicBool>,
    stages: Arc<AtomicUsize>,
}

impl MonitorState {
    /// Nothing of this mount streams or toasts.
    fn idle(&self) {
        self.chips.store(false, Ordering::SeqCst);
        self.list.run(false);
        for held in [&self.top, &self.largest].into_iter().flatten() {
            held.run(false);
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

/// The stream has a server to report on; tracked.
fn streaming(controller: &MonitorController) -> bool {
    matches!(controller.link.get(), Link::Live | Link::Stale { .. })
}

/// The page bar's line under the workbench: `<server> · up <uptime>`, the uptime only while the
/// server reports it.
pub fn monitor_bar_summary(server: &str) -> String {
    let controller = expect_monitor_controller();
    let boot = controller
        .host
        .get()
        .filter(|_| streaming(&controller))
        .and_then(|host| host.boot_unix_s);
    let Some(boot) = boot else {
        return server.to_string();
    };
    let clock_ms = controller
        .latest
        .get()
        .map_or_else(now_ms, |sample| sample.unix_ms);
    let uptime = u64::try_from((clock_ms / 1_000).saturating_sub(boot)).unwrap_or(0);
    format!(
        "{server} \u{b7} up {}",
        uptime_label(Duration::from_secs(uptime))
    )
}

/// The page bar's range choice and Pause / Resume; none while there is nothing to hold.
pub fn monitor_bar_controls<S: 'static>() -> Option<AnyView<S>> {
    let controller = expect_monitor_controller();
    let permitted = expect_pro_controller().can_use(ProFeature::ServerMonitor);
    if !(streaming(&controller) && permitted) {
        return None;
    }
    let data = StageControls {
        paused: controller.paused.get(),
        range: controller.range.get().unwrap_or_default(),
    };
    let (ranger, pauser) = (Arc::clone(&controller), controller);
    Some(any(stage_controls::<S>(
        &data,
        &ControlTaps {
            on_range: Rc::new(move |range| ranger.select_range(range)),
            on_pause: Rc::new(move || pauser.set_paused(!pauser.paused.get_untracked())),
        },
    )))
}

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

/// Pops rather than going: a `go` would replace the retained Sessions page under the monitor. The
/// workbench stage has no page under it, so it switches to the map instead.
fn redirect_to_sessions(
    nav: Nav,
    overlays: NavigatorController<AppState>,
    pro: Arc<ProController>,
    stage: bool,
) {
    spawn_local(async move {
        if stage {
            nav.switch_leaf(SESSIONS_ROUTE);
        } else {
            nav.pop();
        }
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
        if matches!(self.view, MonitorView::Memory | MonitorView::Network) {
            let held = Arc::clone(&controller);
            on_cleanup(move || held.select_range(HistoryRange::OneMinute));
        }
        let chips = toast_range_failures(&controller);
        let lists = expect_process_lists();
        let list = Arc::new(ProcessesHold::new(lists.shared));
        let top = (self.view == MonitorView::Overview).then(|| {
            self.publish_menu(&controller);
            Arc::new(ProcessesHold::new(lists.top))
        });
        let largest =
            (self.view == MonitorView::Memory).then(|| Arc::new(ProcessesHold::new(lists.largest)));
        let (unmounted, held) = (Arc::clone(&list), [top.clone(), largest.clone()]);
        on_cleanup(move || {
            unmounted.run(false);
            for list in held.iter().flatten() {
                list.run(false);
            }
        });
        let staged = Arc::new(AtomicBool::new(false));
        let stages = Arc::clone(&expect_process_lists().stages);
        let (held, staged_mount, counted) = (
            Arc::clone(&controller),
            Arc::clone(&staged),
            Arc::clone(&stages),
        );
        on_cleanup(move || {
            if staged_mount.swap(false, Ordering::SeqCst) {
                held.select_range(HistoryRange::OneMinute);
                if counted.fetch_sub(1, Ordering::SeqCst) == 1 {
                    close_docked_process();
                }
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
            largest,
            cover: Arc::default(),
            chips,
            bar_pending: RwSignal::new(false),
            user_sort: RwSignal::new(None),
            panel_sheet: PanelSheetGuard::default(),
            staged,
            stages,
        }
    }

    fn build(&self, state: &mut MonitorState) -> impl View<MonitorState> {
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let full = responsive.is_full();
        // The workbench frame hosts the stage on a tablet-class window with the preference on.
        let stage = OnWorkbenchStage::of(use_context())
            || (responsive.is_tablet() && workbench_prefs().enabled);
        if stage && !state.staged.swap(true, Ordering::SeqCst) {
            state.stages.fetch_add(1, Ordering::SeqCst);
        }
        self.apply_guard(state, stage);
        if state.guard != Guard::Allowed {
            state.idle();
        }
        let colors = Palette::from_theme(&active_theme());
        let body: AnyView<MonitorState> = match state.guard {
            Guard::Allowed => self.body(state, full, stage, &colors),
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
    fn apply_guard(&self, state: &mut MonitorState, stage: bool) {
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
            redirect_to_sessions(
                app_nav(),
                self.overlays.clone(),
                Arc::clone(&state.pro),
                stage,
            );
        } else if elapsed {
            state.guard = Guard::Unverified;
        } else {
            state.guard = Guard::Deciding;
        }
    }

    fn body(
        &self,
        state: &MonitorState,
        full: bool,
        stage: bool,
        colors: &Palette,
    ) -> AnyView<MonitorState> {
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
            Link::Live | Link::Stale { .. } => self.live_body(state, link, full, stage, colors),
        }
    }

    /// Paused, no list streams; what each list last showed stays on screen.
    fn run_lists(&self, state: &MonitorState, stage: bool) {
        let paused = state.controller.paused.get();
        let on_top = state.nav.route_observer().path() == monitor_location(self.view);
        let chips = stage
            || matches!(
                self.view,
                MonitorView::Cpu | MonitorView::Memory | MonitorView::Network
            );
        state.chips.store(chips && on_top, Ordering::SeqCst);
        // Every stage mount builds, so only the one on top runs the table's list there; the
        // other pages drawing the docked inspector need it too while a process is docked.
        let docked = stage && self.view != MonitorView::Cpu && docked_process().is_some();
        let shared = (docked || self.view == MonitorView::Processes) && (!stage || on_top);
        state.list.run(shared && !paused);
        if shared {
            state.list.list().observe();
        }
        if let Some(top) = &state.top {
            let uncovered = state.cover.uncovered(on_top);
            top.run(uncovered && !paused);
        }
        if let Some(largest) = &state.largest {
            largest.run(on_top && !paused);
            largest.list().observe();
        }
    }

    /// Paused, the rows hold still and open nothing.
    fn overview_page(
        &self,
        state: &MonitorState,
        top: &Arc<ProcessesHold>,
        form: OverviewForm,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = &state.controller;
        top.list().observe();
        let processes = top.list().snapshot.get();
        let readings = CpuReadings::of(controller);
        let detail = readings.detail(now_ms());
        let push = |view: MonitorView| -> Rc<dyn Fn()> {
            let (top, cover, nav) = (Arc::clone(top), Arc::clone(&state.cover), state.nav.clone());
            Rc::new(move || {
                cover.cover();
                top.run(false);
                nav.push(monitor_location(view));
            })
        };
        let opener = SheetOpener::new(
            self.overlays.clone(),
            Arc::clone(top.list()),
            Arc::clone(&state.connection),
            false,
        );
        let live = !controller.paused.get();
        overview(
            &Overview {
                sample: readings.sample.as_ref(),
                host: readings.host.as_ref(),
                cpu: detail.total,
                live: &readings.live,
                processes: processes.as_ref(),
            },
            &OverviewTaps {
                on_cpu: push(MonitorView::Cpu),
                on_memory: push(MonitorView::Memory),
                on_disks: push(MonitorView::Disks),
                on_network: push(MonitorView::Network),
                on_processes: push(MonitorView::Processes),
                on_open: Rc::new(move |row| {
                    if live {
                        opener.open(row);
                    }
                }),
            },
            form,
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

    /// Paused, the largest process opens nothing.
    fn memory_page(
        &self,
        state: &MonitorState,
        list: &Arc<ProcessesHold>,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = &state.controller;
        let sample = controller.latest.get();
        let minute = controller.live.get();
        let selected = controller.range.get().unwrap_or_default();
        let range = fetched_range(controller);
        let fetched = range
            .as_ref()
            .and_then(|fetched| memory_range_series(&fetched.history));
        let snapshot = list.list().snapshot.get();
        let largest = snapshot
            .as_ref()
            .and_then(|snapshot| largest_process(&snapshot.rows));
        let opener = SheetOpener::new(
            self.overlays.clone(),
            Arc::clone(list.list()),
            Arc::clone(&state.connection),
            false,
        );
        let selector = Arc::clone(controller);
        let live = !controller.paused.get();
        memory_detail(
            &MemoryDetail {
                sample: sample.as_ref(),
                selected,
                shown: range.map_or(HistoryRange::OneMinute, |fetched| fetched.range),
                used: fetched.as_ref().unwrap_or(&minute.memory),
                meters: &controller.meters,
                largest,
            },
            &MemoryTaps {
                on_range: Rc::new(move |range| selector.select_range(range)),
                on_open: Rc::new(move |row| {
                    if live {
                        opener.open(row);
                    }
                }),
            },
            colors,
        )
    }

    fn disks_page(
        &self,
        state: &MonitorState,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let sample = state.controller.latest.get();
        let meters = state.controller.disks.get();
        disks_detail(
            &DisksDetail {
                sample: sample.as_ref(),
                meters: &meters,
            },
            colors,
        )
    }

    fn network_page(
        &self,
        state: &MonitorState,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let controller = &state.controller;
        let sample = controller.latest.get();
        let minute = controller.live.get();
        let selected = controller.range.get().unwrap_or_default();
        let range = fetched_range(controller);
        let fetched = range
            .as_ref()
            .and_then(|fetched| network_range_series(&fetched.history));
        let (rx, tx) = fetched
            .as_ref()
            .map_or((&minute.net_rx, &minute.net_tx), |(rx, tx)| (rx, tx));
        let selector = Arc::clone(controller);
        network_detail(
            &NetworkDetail {
                sample: sample.as_ref(),
                selected,
                shown: range.map_or(HistoryRange::OneMinute, |fetched| fetched.range),
                rx,
                tx,
            },
            Rc::new(move |range| selector.select_range(range)),
            colors,
        )
    }

    /// The cpu, memory, disks or network cards; none for the other views.
    fn detail_page(&self, state: &MonitorState, colors: &Palette) -> Option<AnyView<MonitorState>> {
        match self.view {
            MonitorView::Cpu => Some(any(self.cpu_page(state, colors))),
            MonitorView::Memory => state
                .largest
                .as_ref()
                .map(|list| any(self.memory_page(state, list, colors))),
            MonitorView::Disks => Some(any(self.disks_page(state, colors))),
            MonitorView::Network => Some(any(self.network_page(state, colors))),
            MonitorView::Overview | MonitorView::Processes => None,
        }
    }

    /// The full band's process table; paused, it holds still and takes no taps.
    fn table_page(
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
        let snapshot = listed(snapshot, &filter);
        let meta = processes_meta(snapshot.as_ref(), controller.latest.get().as_ref());
        Padding(
            EdgeInsets::all(spacing::XXL),
            process_table(
                &ProcessTable {
                    list: ProcessList {
                        snapshot: snapshot.as_ref(),
                        filter: &filter,
                        sort: query.sort,
                        reverse: query.reverse,
                    },
                    meta,
                    selected,
                    read_only: state.connection.is_read_only.get(),
                    busy,
                    utc_offset_s: CLOCK_OFFSET_S,
                },
                &self.table_taps(state, live),
                colors,
            ),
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
        let overlays = self.overlays.clone();
        let opener = SheetOpener::new(
            self.overlays.clone(),
            Arc::clone(controller),
            Arc::clone(&state.connection),
            false,
        );
        let snapshot = listed(snapshot, &filter);
        processes_view(
            &ProcessList {
                snapshot: snapshot.as_ref(),
                filter: &filter,
                sort: query.sort,
                reverse: query.reverse,
            },
            &ListTaps {
                on_filter: Rc::new(move |typed| {
                    if live {
                        filtering.set_filter(typed);
                    }
                }),
                on_sort_menu: Rc::new(move |anchor| {
                    if live {
                        open_sort_menu(&overlays, &sorting, anchor);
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

    /// A docked inspector that turned into a sheet on the way to Compact comes back as the sheet.
    fn reopen_process_sheet(&self, state: &MonitorState) {
        if state.nav.route_observer().path() != monitor_location(self.view) {
            return;
        }
        let Some(picked) = take_process_sheet_reopen() else {
            return;
        };
        let opener = SheetOpener::new(
            self.overlays.clone(),
            Arc::clone(state.list.list()),
            Arc::clone(&state.connection),
            false,
        );
        let list = Arc::clone(state.list.list());
        let connection = Arc::clone(&state.connection);
        spawn_local(async move {
            if connection.connection_epoch.try_get_untracked() != Some(picked.epoch) {
                return;
            }
            let listed = list.snapshot.try_get_untracked().flatten().and_then(|s| {
                s.rows.into_iter().find(|row| {
                    row.pid == picked.pid
                        && picked.start_unix_s.is_none_or(|s| s == row.start_unix_s)
                })
            });
            if let Some(row) = listed.or(picked.live) {
                list.adopt((row.pid, row.start_unix_s), Some(row.clone()));
                opener.open(&row);
            }
        });
    }

    /// The workbench stage: the status row over the tiles, a detail page or the process table; all
    /// but the cpu detail dock the inspector over the trailing edge (Full) or in a side sheet
    /// (Collapsed).
    fn stage_page(
        &self,
        state: &MonitorState,
        link: Link,
        full: bool,
        colors: &Palette,
    ) -> AnyView<MonitorState> {
        let controller = &state.controller;
        let clock_ms = controller
            .latest
            .get()
            .map_or_else(now_ms, |sample| sample.unix_ms);
        let backer = state.nav.clone();
        let status = stage_status::<MonitorState>(
            &StageStatus {
                link,
                host: controller.host.get().as_ref(),
                clock_ms,
                interval_ms: controller.interval_ms.get(),
                paused: controller.paused.get(),
                back: match self.view {
                    MonitorView::Overview => None,
                    MonitorView::Cpu => Some(STAGE_CPU_TITLE),
                    MonitorView::Memory => Some(STAGE_MEMORY_TITLE),
                    MonitorView::Disks => Some(STAGE_DISKS_TITLE),
                    MonitorView::Network => Some(STAGE_NETWORK_TITLE),
                    MonitorView::Processes => Some(STAGE_PROCESSES_TITLE),
                },
                full,
            },
            Rc::new(move || backer.pop()),
            colors,
        );
        let stale = link.is_stale();
        let content: AnyView<MonitorState> = match (self.view, &state.top) {
            (MonitorView::Overview, Some(top)) => {
                let form = if full {
                    OverviewForm::Wide
                } else {
                    OverviewForm::Narrow
                };
                let body = scroll_view(self.overview_page(state, top, form, colors));
                self.docked_over(state, any(dimmed(body, stale)), full)
            }
            (MonitorView::Processes, _) => {
                let body = self.stage_table(state, full, colors);
                self.docked_over(state, any(dimmed(body, stale)), full)
            }
            (view, _) => match self.detail_page(state, colors) {
                Some(page) => {
                    let body = any(dimmed(scroll_view(page), stale));
                    if view == MonitorView::Cpu {
                        body
                    } else {
                        self.docked_over(state, body, full)
                    }
                }
                None => any(SizedBox::<MonitorState>(Some(0.0), Some(0.0))),
            },
        };
        let mut items = vec![inflexible(any(status))];
        if let Some(notice) = self.overview_notice(link) {
            items.push(inflexible(notice));
        }
        items.push(flexible(1, content));
        any(FlexView::new(Axis::Vertical, items).cross_axis(CrossAxisAlignment::Stretch))
    }

    fn stage_table(
        &self,
        state: &MonitorState,
        full: bool,
        colors: &Palette,
    ) -> impl View<MonitorState> + use<> {
        let rows = state.list.list();
        let (snapshot, query, filter) = (rows.snapshot.get(), rows.query.get(), rows.filter.get());
        let snapshot = listed(snapshot, &filter);
        let (filtering, sorting) = (Arc::clone(rows), Arc::clone(rows));
        let user_sort = state.user_sort;
        let taps = StageTableTaps {
            on_filter: Rc::new(move |typed| filtering.set_filter(typed)),
            on_sort: Rc::new(move |sort| {
                if user_sort.get_untracked().is_some() {
                    user_sort.set(None);
                    sorting.set_order(sort, false);
                } else {
                    choose_sort(&sorting, sort);
                }
            }),
            on_user_sort: Rc::new(move |direction| user_sort.set(Some(direction))),
            on_open: Rc::new(|row| dock_process(row.pid)),
        };
        stage_processes::<MonitorState>(
            &StageTable {
                snapshot: snapshot.as_ref(),
                sort: query.sort,
                reverse: query.reverse,
                user_sort: state.user_sort.get(),
                filter: &filter,
                docked: docked_process(),
            },
            &taps,
            state.controller.latest.get().as_ref(),
            full,
            colors,
        )
    }

    /// `body` with the docked inspector over its trailing edge (Full) or in a side sheet
    /// (Collapsed); only the mount on top draws either.
    fn docked_over(
        &self,
        state: &MonitorState,
        body: AnyView<MonitorState>,
        full: bool,
    ) -> AnyView<MonitorState> {
        let on_top = state.nav.route_observer().path() == monitor_location(self.view);
        let open = docked_process().is_some() && on_top;
        let opener = SheetOpener::new(
            self.overlays.clone(),
            Arc::clone(state.list.list()),
            Arc::clone(&state.connection),
            true,
        );
        state
            .panel_sheet
            .0
            .sync(&self.overlays, &opener, !full && open);
        if !full {
            return body;
        }
        let panel: AnyView<MonitorState> = if open {
            any(component(ProcessPanelScreen {
                opener,
                header: true,
            }))
        } else {
            any(SizedBox::<MonitorState>(Some(0.0), Some(0.0)))
        };
        any(glyph_docked(body, panel)
            .side(GlyphDockSide::Trailing)
            .mode(GlyphDockMode::Overlay)
            .width(PANEL_WIDTH)
            .open(open)
            .animate(false)
            .semantics_label(PANEL_LABEL)
            .on_request_close(|_: &mut MonitorState| {
                close_docked_process();
            }))
    }

    /// Over the overview's dimmed tiles while the stream reconnects.
    fn overview_notice(&self, link: Link) -> Option<AnyView<MonitorState>> {
        let Link::Stale { since_unix_ms } = link else {
            return None;
        };
        if self.view != MonitorView::Overview {
            return None;
        }
        let elapsed = u64::try_from(now_ms().saturating_sub(since_unix_ms)).unwrap_or(0);
        let spec = NoticeSpec::<MonitorState>::new(NoticeTone::Link, RECONNECT_TITLE)
            .detail(format::stale_detail(Duration::from_millis(elapsed)));
        Some(any(Padding(
            EdgeInsets::symmetric(spacing::XL, spacing::SM),
            notice(spec),
        )))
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
        stage: bool,
        colors: &Palette,
    ) -> AnyView<MonitorState> {
        self.run_lists(state, stage);
        if stage {
            return self.stage_page(state, link, full, colors);
        }
        self.reopen_process_sheet(state);
        state.panel_sheet.0.release_if_open();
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
            MonitorView::Memory => {
                let sample = state.controller.latest.get();
                let total = sample.map(|s| s.memory.total).filter(|total| *total > 0);
                (total.map(format::installed), None)
            }
            MonitorView::Disks => {
                let sample = state.controller.latest.get();
                let volumes = sample.map(|s| s.disks.len()).filter(|count| *count > 0);
                (volumes.map(format::volume_count), None)
            }
            MonitorView::Network => {
                let sample = state.controller.latest.get();
                (sample.and_then(|s| s.net).and_then(|net| net.address), None)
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
            (MonitorView::Overview, Some(top)) => {
                let form = if full {
                    OverviewForm::Wide
                } else {
                    OverviewForm::Phone
                };
                let page = self.overview_page(state, top, form, colors);
                any(safe_area(scroll_view(page)).top(false))
            }
            (MonitorView::Processes, _) if full => {
                any(safe_area(self.table_page(state, colors)).top(false))
            }
            (MonitorView::Processes, _) => {
                any(safe_area(self.processes_page(state, colors)).top(false))
            }
            _ => match self.detail_page(state, colors) {
                Some(page) => any(safe_area(scroll_view(page)).top(false)),
                None => any(SizedBox::<MonitorState>(Some(0.0), Some(0.0))),
            },
        };
        let mut items = vec![inflexible(any(strip))];
        if let Some(notice) = self.overview_notice(link) {
            items.push(inflexible(notice));
        }
        items.push(flexible(1, any(dimmed(content, link.is_stale()))));
        any(FlexView::new(Axis::Vertical, items).cross_axis(CrossAxisAlignment::Stretch))
    }
}

/// The fetched history of the range on show; none on the live minute.
fn fetched_range(controller: &MonitorController) -> Option<RangeHistory> {
    let history = controller.history.get();
    controller
        .range_series
        .get()
        .and_then(|shown| history.filter(|fetched| fetched.range == shown.range))
}

/// No rows with nothing filtering them means none have arrived, not that none match.
fn listed(snapshot: Option<ProcessSnapshot>, filter: &str) -> Option<ProcessSnapshot> {
    snapshot.filter(|snapshot| !snapshot.rows.is_empty() || !filter.is_empty())
}
