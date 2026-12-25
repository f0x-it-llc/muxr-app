use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use frust::{Get, GetUntracked, RwSignal, Set, provide_context, use_context};

use crate::connection::expect_connection_controller;
use crate::features::monitor::data::repositories::{GrpcMonitorRepository, MockMonitorRepository};
use crate::features::monitor::domain::entities::{ProcessQuery, ProcessSort};
use crate::features::monitor::domain::repositories::MonitorRepository;
pub use crate::features::monitor::presentation::controllers::{
    DiskFill, SUMMARY_CPU, SUMMARY_DISK, SUMMARY_MEMORY, VitalsSummary, VitalsSummaryController,
};
use crate::features::monitor::presentation::controllers::{
    MonitorController, MonitorEnv, ProcessesController, Scheduler, default_process_query,
};
pub use crate::features::monitor::presentation::format::{LoadTone, load_tone, whole_percent};
pub use crate::features::monitor::presentation::pages::{
    monitor_bar_controls, monitor_bar_summary,
};
use crate::features::monitor::presentation::widgets::TABLET_ROWS;
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
pub use crate::stage_host::{StageHost, StageHostGuard, register_stage_host, stage_host};
use crate::ui::sheet::SheetHandle;

pub type SharedMonitorRepository = Arc<dyn MonitorRepository + Send + Sync>;

static USE_MOCK_MONITOR_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Must run before `provide`; there is no `cfg(test)` branch because `tests/*.rs` links the normal build.
pub fn use_mock_monitor_for_tests() {
    USE_MOCK_MONITOR_FOR_TESTS.store(true, Ordering::Relaxed);
}

pub fn provide() {
    provide_context(platform_monitor_repository());
}

fn platform_monitor_repository() -> SharedMonitorRepository {
    if USE_MOCK_MONITOR_FOR_TESTS.load(Ordering::Relaxed) {
        let mock = Arc::new(MockMonitorRepository::seeded());
        provide_context(Arc::clone(&mock));
        return mock;
    }
    Arc::new(GrpcMonitorRepository::new(expect_connection_controller()))
}

/// Panics before `provide` has run.
pub fn expect_monitor_repository() -> SharedMonitorRepository {
    use_context::<SharedMonitorRepository>().expect(
        "expect_monitor_repository: features::monitor::di::provide() must run first \
         (MuxrApp::init calls it)",
    )
}

/// Panics unless `provide` ran on the mock.
pub fn expect_mock_monitor_repository() -> Arc<MockMonitorRepository> {
    use_context::<Arc<MockMonitorRepository>>().expect(
        "expect_mock_monitor_repository: provide() must run on the mock \
         (use_mock_monitor_for_tests)",
    )
}

/// Needs `provide` and `pro::di::provide` first; the permission reads Pro untracked at each open.
pub fn monitor_env() -> MonitorEnv {
    let pro = expect_pro_controller();
    MonitorEnv::new(
        expect_monitor_repository(),
        expect_connection_controller(),
        move || pro.can_use_untracked(ProFeature::ServerMonitor),
        Scheduler::ui(),
    )
}

pub fn provide_controller() -> Arc<VitalsSummaryController> {
    let controller = Arc::new(VitalsSummaryController::new(monitor_env()));
    provide_context(Arc::clone(&controller));
    controller
}

pub fn expect_vitals_summary() -> Arc<VitalsSummaryController> {
    use_context::<Arc<VitalsSummaryController>>().expect(
        "expect_vitals_summary: features::monitor::di::provide_controller() must run first \
         (MuxrApp::init calls it)",
    )
}

/// The one vitals session the `/monitor` routes share.
pub fn provide_monitor_controller() -> Arc<MonitorController> {
    let controller = Arc::new(MonitorController::new(monitor_env()));
    provide_context(Arc::clone(&controller));
    controller
}

pub fn expect_monitor_controller() -> Arc<MonitorController> {
    use_context::<Arc<MonitorController>>().expect(
        "expect_monitor_controller: features::monitor::di::provide_monitor_controller() must run \
         first (MuxrApp::init calls it)",
    )
}

/// The list every monitor route shares, and the overview's top rows by cpu.
#[derive(Clone)]
pub struct ProcessLists {
    pub shared: Arc<ProcessesController>,
    pub top: Arc<ProcessesController>,
    /// The one row holding the most memory, for the memory page.
    pub largest: Arc<ProcessesController>,
    /// The pid the workbench's docked inspector shows.
    pub docked: RwSignal<Option<u32>>,
    /// The mounts drawing the workbench stage: the docked inspector goes with the last of them.
    pub stages: Arc<AtomicUsize>,
}

pub fn provide_process_lists() -> ProcessLists {
    let top = ProcessQuery {
        sort: ProcessSort::Cpu,
        limit: TABLET_ROWS,
        ..default_process_query()
    };
    let largest = ProcessQuery {
        sort: ProcessSort::Memory,
        limit: 1,
        ..default_process_query()
    };
    let lists = ProcessLists {
        shared: Arc::new(ProcessesController::new(monitor_env())),
        top: Arc::new(ProcessesController::with_query(monitor_env(), top)),
        largest: Arc::new(ProcessesController::with_query(monitor_env(), largest)),
        docked: RwSignal::new(None),
        stages: Arc::default(),
    };
    provide_context(lists.clone());
    lists
}

pub fn expect_process_lists() -> ProcessLists {
    use_context::<ProcessLists>().expect(
        "expect_process_lists: features::monitor::di::provide_process_lists() must run first \
         (MuxrApp::init calls it)",
    )
}

thread_local! {
    /// The process sheet a Compact monitor page last opened, with its pid.
    static PROCESS_SHEET: RefCell<Option<(u32, SheetHandle)>> = const { RefCell::new(None) };
    static PROCESS_SHEET_REOPEN: Cell<Option<u32>> = const { Cell::new(None) };
}

/// The pid docked beside the dashboard, read tracked; `None` outside a mounted app.
pub fn docked_process() -> Option<u32> {
    use_context::<ProcessLists>()?.docked.try_get()?
}

/// Docks `pid`, pinning its row in the shared list when that lists it.
pub fn dock_process(pid: u32) {
    let Some(lists) = use_context::<ProcessLists>() else {
        return;
    };
    lists.docked.set(Some(pid));
    let start = lists
        .shared
        .snapshot
        .try_get_untracked()
        .flatten()
        .and_then(|snapshot| {
            snapshot
                .rows
                .iter()
                .find(|row| row.pid == pid)
                .map(|row| row.start_unix_s)
        });
    if let Some(start) = start {
        lists.shared.select(Some((pid, start)));
    }
}

/// Closes the docked inspector and releases its pin; the pid it showed, when one was docked.
pub fn close_docked_process() -> Option<u32> {
    let lists = use_context::<ProcessLists>()?;
    let pid = lists.docked.try_get_untracked().flatten()?;
    lists.docked.set(None);
    lists.shared.select(None);
    Some(pid)
}

pub(in crate::features::monitor) fn track_process_sheet(pid: u32, sheet: SheetHandle) {
    PROCESS_SHEET.with(|cell| *cell.borrow_mut() = Some((pid, sheet)));
}

/// Closes the process sheet when one is still open; the pid it showed, when it was.
pub fn close_process_sheet() -> Option<u32> {
    let (pid, sheet) = PROCESS_SHEET.with(|cell| cell.borrow().clone())?;
    sheet.close().then_some(pid)
}

pub fn request_process_sheet_reopen(pid: u32) {
    PROCESS_SHEET_REOPEN.with(|slot| slot.set(Some(pid)));
}

/// Taken once: the next Compact monitor build gets the pid, the one after nothing.
pub fn take_process_sheet_reopen() -> Option<u32> {
    PROCESS_SHEET_REOPEN.with(Cell::take)
}
