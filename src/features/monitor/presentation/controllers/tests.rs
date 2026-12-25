use std::collections::BTreeSet;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clean_signals::ControllerCore;
use frust::{GetUntracked, Set, Update};
use frust_charts::Series;
use tokio::sync::{Notify, Semaphore};

use super::stream::lock;
use super::vitals::missing_slots;
use super::*;
use crate::connection::{CAP_HOST_VITALS, ConnectionController, ServerInfo, TrustMode};
use crate::failure::AppFailure;
use crate::features::monitor::data::repositories::MockMonitorRepository;
use crate::features::monitor::di::SharedMonitorRepository;
use crate::features::monitor::domain::entities::{
    DiskVolume, HistoryRange, Memory, ProcessQuery, ProcessRow, ProcessSignal, ProcessSnapshot,
    ProcessSort, SeriesKind, VitalsDetail, VitalsHistory, VitalsSample,
};
use crate::features::monitor::domain::repositories::{
    MonitorRepository, MonitorWatch, ProcessSink, VitalsSink,
};
use crate::net::wake::{WakeBus, WakeReason};

const SEED_MS: i64 = 1_790_086_400_000;
const LOCAL_MS: i64 = 1_800_000_000_000;

#[derive(Default)]
struct ClockState {
    now: Duration,
    timers: Vec<(Duration, Arc<Notify>)>,
}

#[derive(Clone, Default)]
struct Clock(Arc<Mutex<ClockState>>);

impl Clock {
    fn sleep(&self, delay: Duration) -> Task {
        let ready = Arc::new(Notify::new());
        let mut state = lock(&self.0);
        let at = state.now + delay;
        state.timers.push((at, Arc::clone(&ready)));
        Box::pin(async move { ready.notified().await })
    }

    fn now_ms(&self) -> i64 {
        LOCAL_MS + lock(&self.0).now.as_millis() as i64
    }

    fn advance(&self, by: Duration) {
        let mut state = lock(&self.0);
        state.now += by;
        let now = state.now;
        state.timers.retain(|(at, ready)| {
            let due = *at <= now;
            if due {
                ready.notify_one();
            }
            !due
        });
    }
}

fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime");
    tokio::task::LocalSet::new().block_on(&runtime, test);
}

async fn settle() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

fn server(endpoint: &str, capable: bool) -> ServerInfo {
    let capabilities = if capable {
        BTreeSet::from([CAP_HOST_VITALS.to_string()])
    } else {
        BTreeSet::new()
    };
    ServerInfo {
        endpoint: endpoint.to_string(),
        trust_mode: TrustMode::System,
        tls_label: String::new(),
        version: String::new(),
        latency_ms: 0,
        backend_versions: Vec::new(),
        available_backends: Vec::new(),
        capabilities,
        is_read_only: false,
        server_version: String::new(),
        latest_version: None,
    }
}

struct Rig {
    mock: Arc<MockMonitorRepository>,
    connection: Arc<ConnectionController>,
    allowed: Arc<AtomicBool>,
    clock: Clock,
    bus: WakeBus,
}

impl Rig {
    fn new(info: Option<ServerInfo>) -> Self {
        let rig = Self {
            mock: Arc::new(MockMonitorRepository::seeded()),
            connection: Arc::new(ConnectionController::detached()),
            allowed: Arc::new(AtomicBool::new(true)),
            clock: Clock::default(),
            bus: WakeBus::new(),
        };
        rig.land(info);
        rig
    }

    fn capable() -> Self {
        Self::new(Some(server("rig:7777", true)))
    }

    fn land(&self, info: Option<ServerInfo>) {
        self.connection.server_info.set(info);
        self.connection.connection_epoch.update(|epoch| *epoch += 1);
    }

    fn env_over(&self, repository: SharedMonitorRepository) -> MonitorEnv {
        let allowed = Arc::clone(&self.allowed);
        let clock = self.clock.clone();
        let phone = self.clock.clone();
        let bus = self.bus.clone();
        MonitorEnv::new(
            repository,
            Arc::clone(&self.connection),
            move || allowed.load(Ordering::SeqCst),
            Scheduler::new(
                |task| {
                    tokio::task::spawn_local(task);
                },
                move |delay| clock.sleep(delay),
                move || bus.subscribe(),
            )
            .with_now(move || phone.now_ms()),
        )
    }

    fn env(&self) -> MonitorEnv {
        self.env_over(Arc::clone(&self.mock) as SharedMonitorRepository)
    }

    fn summary(&self) -> Arc<VitalsSummaryController> {
        Arc::new(VitalsSummaryController::new(self.env()))
    }

    fn monitor(&self) -> Arc<MonitorController> {
        Arc::new(MonitorController::new(self.env()))
    }

    fn processes(&self) -> Arc<ProcessesController> {
        Arc::new(ProcessesController::new(self.env()))
    }

    fn assert_untouched(&self) {
        assert!(self.mock.vitals_opens().is_empty());
        assert!(self.mock.process_opens().is_empty());
        assert!(self.mock.history_requests().is_empty());
        assert!(self.mock.signals().is_empty());
    }
}

struct Gated {
    inner: Arc<MockMonitorRepository>,
    gate: Semaphore,
    running: AtomicUsize,
    most: AtomicUsize,
}

impl Gated {
    fn over(inner: &Arc<MockMonitorRepository>) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::clone(inner),
            gate: Semaphore::new(0),
            running: AtomicUsize::new(0),
            most: AtomicUsize::new(0),
        })
    }

    async fn pass(&self) {
        let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(running, Ordering::SeqCst);
        self.gate.acquire().await.expect("an open gate").forget();
        self.running.fetch_sub(1, Ordering::SeqCst);
    }

    fn release(&self, calls: usize) {
        self.gate.add_permits(calls);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl MonitorRepository for Gated {
    fn watch_vitals(&self, detail: VitalsDetail, sink: VitalsSink) -> MonitorWatch {
        self.inner.watch_vitals(detail, sink)
    }

    async fn vitals_history(&self, range: HistoryRange) -> Result<VitalsHistory, AppFailure> {
        self.pass().await;
        self.inner.vitals_history(range).await
    }

    fn watch_processes(&self, query: ProcessQuery, sink: ProcessSink) -> MonitorWatch {
        self.inner.watch_processes(query, sink)
    }

    async fn signal_process(
        &self,
        pid: u32,
        start_unix_s: i64,
        signal: ProcessSignal,
    ) -> Result<(), AppFailure> {
        self.pass().await;
        self.inner.signal_process(pid, start_unix_s, signal).await
    }
}

fn sample(unix_ms: i64, cpu: f32) -> VitalsSample {
    VitalsSample {
        unix_ms,
        cpu_percent: cpu,
        cpu_system_percent: Some(cpu / 4.0),
        ..VitalsSample::default()
    }
}

fn snapshot(pid: u32, start_unix_s: i64, cpu: f32) -> ProcessSnapshot {
    ProcessSnapshot {
        unix_ms: SEED_MS,
        rows: vec![ProcessRow {
            pid,
            start_unix_s,
            cpu_percent: cpu,
            ..ProcessRow::default()
        }],
        ..ProcessSnapshot::default()
    }
}

fn slots(series: &Series) -> Vec<Option<f32>> {
    series.with_slots(|view| view.iter().collect())
}

fn cpu_tail(monitor: &MonitorController, count: usize) -> Vec<Option<f32>> {
    let values = slots(&monitor.live.get_untracked().cpu_total);
    values[values.len().saturating_sub(count)..].to_vec()
}

fn dispose<C: AsRef<ControllerCore<AppFailure>>>(controller: &C) {
    controller.as_ref().dispose();
}

#[test]
fn without_the_capability_nothing_reaches_the_repository_and_the_link_reads_unsupported() {
    run(async {
        let rig = Rig::new(Some(server("old:7777", false)));
        let summary = rig.summary();
        let monitor = rig.monitor();
        let processes = rig.processes();
        summary.start();
        monitor.start();
        monitor.select_range(HistoryRange::OneHour);
        processes.start();
        let refused = processes.signal(1, 0, ProcessSignal::Term).await;
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Unsupported);
        assert_eq!(processes.link.get_untracked(), Link::Unsupported);
        assert!(!summary.available.get_untracked());
        assert!(refused.is_err());
        rig.assert_untouched();
    });
}

#[test]
fn while_disconnected_nothing_reaches_the_repository_and_the_link_reads_disconnected() {
    run(async {
        let rig = Rig::new(None);
        let summary = rig.summary();
        let monitor = rig.monitor();
        let processes = rig.processes();
        summary.start();
        monitor.start();
        monitor.select_range(HistoryRange::OneHour);
        processes.start();
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Disconnected);
        assert_eq!(processes.link.get_untracked(), Link::Disconnected);
        assert!(!summary.available.get_untracked());
        rig.assert_untouched();
    });
}

#[test]
fn without_permission_no_stream_opens_and_no_history_is_fetched() {
    run(async {
        let rig = Rig::capable();
        rig.allowed.store(false, Ordering::SeqCst);
        let summary = rig.summary();
        let monitor = rig.monitor();
        let processes = rig.processes();
        summary.start();
        monitor.start();
        monitor.select_range(HistoryRange::FiveMinutes);
        processes.start();
        let refused = processes.signal(1, 0, ProcessSignal::Term).await;
        settle().await;
        assert!(refused.is_err());
        assert!(summary.available.get_untracked());
        rig.assert_untouched();
    });
}

#[test]
fn the_summary_counts_its_starts_so_two_mounts_share_one_stream() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        summary.start();
        summary.start();
        settle().await;
        assert_eq!(rig.mock.vitals_opens(), [VitalsDetail::Summary]);
        summary.stop();
        assert_eq!(rig.mock.open_watches(), 1);
        summary.stop();
        assert_eq!(rig.mock.open_watches(), 0);
        assert_eq!(rig.mock.watch_drops(), 1);
    });
}

#[test]
fn the_summary_reads_cpu_memory_and_the_fullest_disk() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        summary.start();
        settle().await;
        let reading = summary.summary.get_untracked().expect("a reading");
        assert_eq!(reading.cpu_percent, 23.5);
        assert!((reading.memory_used_fraction - 0.375).abs() < 1e-6);
        assert_eq!(
            reading.fullest_disk.map(|disk| disk.mount),
            Some("/".into())
        );
        assert!(summary.available.get_untracked());
        assert!(!summary.stale.get_untracked());
    });
}

#[test]
fn an_epoch_change_reopens_the_summary_once_and_clears_the_old_reading() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        summary.start();
        settle().await;
        assert!(summary.summary.get_untracked().is_some());
        rig.land(Some(server("other:7777", true)));
        summary.observe();
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert_eq!(summary.summary.get_untracked(), None);
        settle().await;
        summary.observe();
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert_eq!(rig.mock.watch_drops(), 1);
    });
}

#[test]
fn a_wake_reopens_a_disabled_summary_once_and_a_second_disabled_sticks() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        summary.start();
        settle().await;
        rig.mock.set_disabled(true);
        settle().await;
        assert!(!summary.available.get_untracked());
        assert_eq!(summary.meters.get(SUMMARY_CPU), None);
        summary.observe();
        assert_eq!(rig.mock.vitals_opens().len(), 1);
        rig.bus.publish(WakeReason::Foregrounded);
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert!(!summary.available.get_untracked());
        summary.observe();
        rig.clock.advance(Duration::from_secs(60));
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        rig.mock.set_disabled(false);
        rig.bus.publish(WakeReason::NetworkChanged);
        settle().await;
        assert!(summary.available.get_untracked());
        assert_eq!(rig.mock.vitals_opens().len(), 3);
    });
}

#[test]
fn a_disabled_summary_comes_back_on_the_next_server() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        summary.start();
        settle().await;
        rig.mock.set_disabled(true);
        settle().await;
        assert!(!summary.available.get_untracked());
        rig.mock.set_disabled(false);
        rig.land(Some(server("other:7777", true)));
        summary.observe();
        assert!(summary.available.get_untracked());
        assert_eq!(rig.mock.vitals_opens().len(), 2);
    });
}

#[test]
fn no_summary_for_twice_its_interval_plus_two_seconds_reads_stale() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        summary.start();
        settle().await;
        let limit = stale_after(SUMMARY_INTERVAL_MS);
        assert_eq!(limit, Duration::from_secs(12));
        rig.clock.advance(limit - Duration::from_millis(1));
        settle().await;
        assert!(!summary.stale.get_untracked());
        rig.clock.advance(Duration::from_millis(1));
        settle().await;
        assert!(summary.stale.get_untracked());
    });
}

#[test]
fn the_first_sample_lands_with_the_host_in_one_drain_and_seeds_the_live_minute() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        assert_eq!(
            rig.mock.vitals_opens(),
            [VitalsDetail::Full {
                interval_ms: DEFAULT_INTERVAL_MS
            }]
        );
        tokio::task::yield_now().await;
        let host = monitor.host.get_untracked().expect("the host");
        let latest = monitor.latest.get_untracked().expect("the sample");
        assert_eq!(host.hostname, "workbench");
        assert_eq!(latest.cpu_percent, 23.5);
        settle().await;
        let live = monitor.live.get_untracked();
        assert_eq!(live.cpu_total.len(), live_capacity(DEFAULT_INTERVAL_MS));
        assert_eq!(cpu_tail(&monitor, 1), [Some(23.5)]);
        let seeded = slots(&live.cpu_total);
        assert_eq!(seeded[0], None, "a history gap survives the seed");
        let filled = seeded.into_iter().flatten().count();
        assert!(filled > 10, "{filled} seeded slots");
        assert_eq!(monitor.link.get_untracked(), Link::Live);
        assert_eq!(rig.mock.history_requests(), [HistoryRange::OneMinute]);
    });
}

#[test]
fn a_dropped_stream_reads_stale_keeps_the_sample_gaps_the_buffers_and_resumes() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        rig.mock.set_dropped(true);
        settle().await;
        assert_eq!(
            monitor.link.get_untracked(),
            Link::Stale {
                since_unix_ms: LOCAL_MS
            }
        );
        assert!(monitor.latest.get_untracked().is_some());
        assert_eq!(cpu_tail(&monitor, 1), [None]);
        rig.mock.push_sample(sample(SEED_MS + 9_000, 40.0));
        rig.mock.set_dropped(false);
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Live);
        assert_eq!(
            monitor.latest.get_untracked().map(|s| s.cpu_percent),
            Some(40.0)
        );
        assert_eq!(cpu_tail(&monitor, 4), [Some(23.5), None, None, Some(40.0)]);
    });
}

#[test]
fn no_sample_for_twice_the_interval_plus_two_seconds_reads_stale() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        let limit = stale_after(DEFAULT_INTERVAL_MS);
        assert_eq!(limit, Duration::from_secs(8));
        rig.clock.advance(limit - Duration::from_millis(1));
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Live);
        rig.clock.advance(Duration::from_millis(1));
        settle().await;
        assert_eq!(
            monitor.link.get_untracked(),
            Link::Stale {
                since_unix_ms: LOCAL_MS
            }
        );
        rig.mock.push_sample(sample(SEED_MS + 9_000, 30.0));
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Live);
    });
}

#[test]
fn a_disabled_monitor_reopens_once_on_a_wake_or_a_fresh_start_and_never_on_a_timer() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        rig.mock.set_disabled(true);
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Disabled);
        monitor.observe();
        rig.clock.advance(Duration::from_secs(60));
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 1);
        rig.bus.publish(WakeReason::NetworkChanged);
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert_eq!(monitor.link.get_untracked(), Link::Disabled);
        monitor.observe();
        rig.clock.advance(Duration::from_secs(60));
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert_eq!(monitor.link.get_untracked(), Link::Disabled);
        rig.mock.set_disabled(false);
        monitor.start();
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 3);
        assert_eq!(monitor.link.get_untracked(), Link::Live);
    });
}

#[test]
fn a_sample_writes_the_live_handles_in_place_and_an_interval_change_installs_new_ones() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        let before = monitor.live.get_untracked();
        rig.mock.push_sample(sample(SEED_MS + 3_000, 42.0));
        settle().await;
        let after = monitor.live.get_untracked();
        assert!(after.cpu_total.ptr_eq(&before.cpu_total));
        assert!(after.net_tx.ptr_eq(&before.net_tx));
        assert_eq!(before.cpu_total.latest(), Some(42.0));
        monitor.set_interval(5_000);
        let installed = monitor.live.get_untracked();
        assert!(!installed.cpu_total.ptr_eq(&before.cpu_total));
        assert_eq!(installed.cpu_total.capacity(), live_capacity(5_000));
        assert_eq!(
            before.cpu_total.capacity(),
            live_capacity(DEFAULT_INTERVAL_MS)
        );
    });
}

#[test]
fn the_per_core_handle_is_re_created_only_when_the_core_count_changes() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        let cores = monitor.cores.get_untracked();
        assert_eq!(cores.len(), 16);
        assert_eq!(cores.get(7), Some(60.0));
        rig.mock.push_sample(VitalsSample {
            core_percent: vec![5.0; 16],
            ..sample(SEED_MS + 3_000, 30.0)
        });
        settle().await;
        assert!(monitor.cores.get_untracked().ptr_eq(&cores));
        assert_eq!(cores.get(7), Some(5.0));
        rig.mock.push_sample(VitalsSample {
            core_percent: vec![9.0; 4],
            ..sample(SEED_MS + 6_000, 30.0)
        });
        settle().await;
        let fewer = monitor.cores.get_untracked();
        assert!(!fewer.ptr_eq(&cores));
        assert_eq!(fewer.len(), 4);
        assert_eq!(fewer.get(3), Some(9.0));
    });
}

#[test]
fn the_meters_read_percent_and_a_server_switch_leaves_every_handle_gapped() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        let monitor = rig.monitor();
        assert_eq!(summary.meters.get(SUMMARY_CPU), None);
        summary.start();
        settle().await;
        assert_eq!(summary.meters.get(SUMMARY_CPU), Some(23.5));
        assert_eq!(summary.meters.get(SUMMARY_MEMORY), Some(37.5));
        let fullest = summary.meters.get(SUMMARY_DISK).expect("a disk");
        assert!((fullest - 41.2).abs() < 1e-3, "{fullest}");
        monitor.start();
        rig.mock.push_sample(VitalsSample {
            memory: Memory {
                total: 32,
                used: 12,
                cache: 9,
                free: 11,
                available: 19,
            },
            core_percent: vec![10.0, 20.0],
            swap_used_bytes: 1,
            swap_total_bytes: 16,
            disks: vec![DiskVolume {
                mount: "/".to_string(),
                total_bytes: 4,
                used_bytes: 1,
                ..DiskVolume::default()
            }],
            ..sample(SEED_MS + 3_000, 30.0)
        });
        settle().await;
        assert_eq!(monitor.meters.get(METER_MEMORY_USED), Some(37.5));
        assert_eq!(monitor.meters.get(METER_MEMORY_CACHE), Some(28.125));
        assert_eq!(monitor.meters.get(METER_SWAP_USED), Some(6.25));
        let disks = monitor.disks.get_untracked();
        assert_eq!(disks.len(), 1);
        assert_eq!(disks.get(0), Some(25.0));
        let cores = monitor.cores.get_untracked();
        assert_eq!(cores.get(1), Some(20.0));
        rig.land(Some(server("other:7777", true)));
        summary.observe();
        monitor.observe();
        assert_eq!(summary.meters.with_values(<[_]>::to_vec), [None; 3]);
        assert_eq!(monitor.meters.with_values(<[_]>::to_vec), [None; 3]);
        assert_eq!(disks.get(0), None);
        assert_eq!(cores.with_values(<[_]>::to_vec), [None; 2]);
    });
}

#[test]
fn an_interval_change_reopens_with_the_new_interval() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        monitor.set_interval(5_000);
        monitor.set_interval(4_000);
        settle().await;
        assert_eq!(
            rig.mock.vitals_opens(),
            [
                VitalsDetail::Full { interval_ms: 3_000 },
                VitalsDetail::Full { interval_ms: 5_000 }
            ]
        );
        assert_eq!(monitor.interval_ms.get_untracked(), 5_000);
        assert_eq!(monitor.live.get_untracked().cpu_total.capacity(), 12);
        assert_eq!(rig.mock.open_watches(), 1);
    });
}

#[test]
fn pausing_stops_the_stream_and_resuming_reopens_it() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        monitor.set_paused(true);
        assert_eq!(rig.mock.open_watches(), 0);
        assert!(monitor.paused.get_untracked());
        monitor.set_paused(false);
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert_eq!(rig.mock.open_watches(), 1);
    });
}

#[test]
fn pausing_a_stale_link_reads_paused_not_stale_and_resuming_restarts_staleness() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        rig.clock.advance(stale_after(DEFAULT_INTERVAL_MS));
        settle().await;
        assert!(monitor.link.get_untracked().is_stale());
        monitor.set_paused(true);
        assert_eq!(monitor.link.get_untracked(), Link::Live);
        assert!(monitor.paused.get_untracked());
        rig.clock.advance(Duration::from_secs(120));
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Live);
        monitor.set_paused(false);
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Live);
        rig.clock.advance(stale_after(DEFAULT_INTERVAL_MS));
        settle().await;
        assert_eq!(
            monitor.link.get_untracked(),
            Link::Stale {
                since_unix_ms: LOCAL_MS + 8_000 + 120_000
            }
        );
    });
}

#[test]
fn the_stale_age_runs_on_the_phone_clock_and_re_renders_each_second() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        rig.clock.advance(Duration::from_secs(2));
        rig.mock.push_sample(sample(SEED_MS + 3_000, 30.0));
        settle().await;
        rig.clock.advance(stale_after(DEFAULT_INTERVAL_MS));
        settle().await;
        assert_eq!(
            monitor.link.get_untracked(),
            Link::Stale {
                since_unix_ms: LOCAL_MS + 2_000
            }
        );
        let before = monitor.stale_tick.get_untracked();
        for _ in 0..3 {
            rig.clock.advance(STALE_TICK);
            settle().await;
        }
        assert_eq!(monitor.stale_tick.get_untracked(), before + 3);
        rig.mock.push_sample(sample(SEED_MS + 20_000, 31.0));
        settle().await;
        assert_eq!(monitor.link.get_untracked(), Link::Live);
        rig.clock.advance(STALE_TICK);
        settle().await;
        assert_eq!(monitor.stale_tick.get_untracked(), before + 3);
    });
}

#[test]
fn the_slots_a_pause_spanned_fill_as_gaps_with_or_without_a_seed() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        monitor.set_paused(true);
        monitor.set_paused(false);
        rig.mock.push_sample(sample(SEED_MS + 12_000, 50.0));
        settle().await;
        assert_eq!(cpu_tail(&monitor, 4), [None, None, None, Some(50.0)]);
    });
}

#[test]
fn losing_permission_while_mounted_closes_the_stream_until_it_returns() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        let processes = rig.processes();
        monitor.start();
        processes.start();
        settle().await;
        assert_eq!(rig.mock.open_watches(), 2);
        rig.allowed.store(false, Ordering::SeqCst);
        monitor.observe();
        processes.observe();
        assert_eq!(rig.mock.open_watches(), 0);
        monitor.observe();
        processes.observe();
        assert_eq!(rig.mock.vitals_opens().len(), 1);
        assert_eq!(rig.mock.process_opens().len(), 1);
        rig.allowed.store(true, Ordering::SeqCst);
        monitor.observe();
        processes.observe();
        assert_eq!(rig.mock.open_watches(), 2);
    });
}

#[test]
fn a_dropped_signal_future_releases_the_single_flight_claim() {
    run(async {
        let rig = Rig::capable();
        let gated = Gated::over(&rig.mock);
        let processes = Arc::new(ProcessesController::new(
            rig.env_over(Arc::clone(&gated) as SharedMonitorRepository),
        ));
        processes.start();
        settle().await;
        rig.mock.push_snapshot(snapshot(4211, 7, 10.0));
        settle().await;
        let sending = Arc::clone(&processes);
        let first =
            tokio::task::spawn_local(
                async move { sending.signal(4211, 7, ProcessSignal::Term).await },
            );
        settle().await;
        assert!(processes.signalling.get_untracked());
        first.abort();
        settle().await;
        assert!(!processes.signalling.get_untracked());
        gated.release(1);
        assert_eq!(processes.signal(4211, 7, ProcessSignal::Kill).await, Ok(()));
    });
}

#[test]
fn a_signal_across_an_epoch_change_is_refused_without_a_repository_call() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        processes.select(Some((4211, 7)));
        rig.land(Some(server("other:7777", true)));
        let refused = processes.signal(4211, 7, ProcessSignal::Term).await;
        assert_eq!(
            refused,
            Err(AppFailure::Internal(MONITOR_UNAVAILABLE.to_string()))
        );
        assert!(rig.mock.signals().is_empty());
    });
}

#[test]
fn a_row_listed_on_the_previous_server_cannot_be_signalled_on_the_next() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        rig.mock.push_snapshot(snapshot(4211, 7, 10.0));
        settle().await;
        rig.land(Some(server("other:7777", true)));
        processes.observe();
        settle().await;
        rig.mock.push_snapshot(snapshot(902, 9, 5.0));
        settle().await;
        let refused = processes.signal(4211, 7, ProcessSignal::Term).await;
        assert_eq!(
            refused,
            Err(AppFailure::Internal(MONITOR_UNAVAILABLE.to_string()))
        );
        assert!(rig.mock.signals().is_empty());
    });
}

#[test]
fn selecting_after_a_server_switch_does_not_vouch_for_the_old_snapshot() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        rig.mock.push_snapshot(snapshot(4211, 7, 10.0));
        settle().await;
        rig.land(Some(server("other:7777", true)));
        processes.select(Some((4211, 7)));
        let refused = processes.signal(4211, 7, ProcessSignal::Term).await;
        assert_eq!(
            refused,
            Err(AppFailure::Internal(MONITOR_UNAVAILABLE.to_string()))
        );
        assert!(rig.mock.signals().is_empty());
    });
}

#[test]
fn an_adopted_pick_outlives_a_late_epoch_look_and_signals_until_a_snapshot_drops_it() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        processes.stop();
        rig.land(Some(server("other:7777", true)));
        let row = snapshot(4211, 7, 10.0).rows.remove(0);

        processes.adopt((4211, 7), Some(row.clone()));
        processes.start();
        settle().await;

        assert_eq!(processes.selected.get_untracked(), Some((4211, 7)));
        assert_eq!(processes.row((4211, 7)), Some(row));
        let sent = processes.signal(4211, 7, ProcessSignal::Term).await;
        assert_eq!(sent, Ok(()));

        rig.mock.push_snapshot(snapshot(9, 9, 1.0));
        settle().await;
        assert_eq!(processes.row((4211, 7)), None);
        let refused = processes.signal(4211, 7, ProcessSignal::Term).await;
        assert_eq!(
            refused,
            Err(AppFailure::Internal(MONITOR_UNAVAILABLE.to_string()))
        );
    });
}

#[test]
fn slot_math_survives_extreme_server_timestamps() {
    for (last, now) in [
        (i64::MIN, i64::MAX),
        (i64::MAX, i64::MIN),
        (i64::MIN, 0),
        (0, i64::MAX),
    ] {
        let _ = missing_slots(last, now, 3_000);
    }
    assert_eq!(missing_slots(i64::MAX, i64::MIN, 3_000), 0);
}

#[test]
fn an_epoch_change_while_mounted_drops_the_old_server_and_reopens_once() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        assert!(monitor.host.get_untracked().is_some());
        rig.land(Some(server("other:7777", true)));
        monitor.observe();
        assert_eq!(monitor.host.get_untracked(), None);
        assert_eq!(monitor.latest.get_untracked(), None);
        assert!(monitor.live.get_untracked().cpu_total.is_empty());
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert_eq!(rig.mock.watch_drops(), 1);
        settle().await;
        monitor.observe();
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert!(monitor.host.get_untracked().is_some());
    });
}

#[test]
fn a_switch_to_a_server_without_the_capability_ends_the_stream() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        rig.land(Some(server("old:7777", false)));
        monitor.observe();
        assert_eq!(monitor.link.get_untracked(), Link::Unsupported);
        assert_eq!(rig.mock.open_watches(), 0);
        assert_eq!(rig.mock.vitals_opens().len(), 1);
    });
}

#[test]
fn a_wake_reopens_a_stale_stream_but_not_a_live_one() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        rig.bus.publish(WakeReason::Foregrounded);
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 1);
        rig.mock.set_dropped(true);
        settle().await;
        rig.bus.publish(WakeReason::NetworkChanged);
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 2);
        assert_eq!(rig.mock.open_watches(), 1);
    });
}

#[test]
fn range_selection_is_single_flight_and_the_last_selection_wins() {
    run(async {
        let rig = Rig::capable();
        let gated = Gated::over(&rig.mock);
        let monitor = Arc::new(MonitorController::new(
            rig.env_over(Arc::clone(&gated) as SharedMonitorRepository),
        ));
        monitor.select_range(HistoryRange::FiveMinutes);
        settle().await;
        monitor.select_range(HistoryRange::OneHour);
        settle().await;
        assert_eq!(monitor.history.get_untracked(), None);
        assert_eq!(monitor.range.get_untracked(), Some(HistoryRange::OneHour));
        gated.release(2);
        settle().await;
        assert_eq!(
            rig.mock.history_requests(),
            [HistoryRange::FiveMinutes, HistoryRange::OneHour]
        );
        assert_eq!(gated.most.load(Ordering::SeqCst), 1);
        let shown = monitor.history.get_untracked().expect("a fetched range");
        assert_eq!(shown.range, HistoryRange::OneHour);
        let cpu = shown.history.series(SeriesKind::CpuTotal).expect("cpu");
        assert_eq!(cpu.len(), 60);
        assert_eq!(cpu[..3], [None, None, None]);
        assert!(cpu[3].is_some());
    });
}

#[test]
fn the_filter_applies_three_hundred_milliseconds_after_the_last_keystroke() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        processes.set_filter("c".to_string());
        rig.clock.advance(Duration::from_millis(200));
        settle().await;
        processes.set_filter("car".to_string());
        rig.clock.advance(Duration::from_millis(299));
        settle().await;
        assert_eq!(rig.mock.process_opens().len(), 1);
        assert_eq!(processes.filter.get_untracked(), "car");
        assert_eq!(processes.query.get_untracked().filter, "");
        rig.clock.advance(Duration::from_millis(1));
        settle().await;
        let opens = rig.mock.process_opens();
        assert_eq!(opens.len(), 2);
        assert_eq!(opens[1].filter, "car");
        assert_eq!(opens[0].limit, PROCESS_LIMIT);
    });
}

#[test]
fn a_sort_or_reverse_change_reopens_and_a_repeat_does_not() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        processes.set_sort(ProcessSort::Memory);
        processes.set_sort(ProcessSort::Memory);
        processes.set_reverse(true);
        let opens = rig.mock.process_opens();
        assert_eq!(opens.len(), 3);
        assert_eq!(opens[1].sort, ProcessSort::Memory);
        assert!(opens[2].reverse);
        assert_eq!(rig.mock.open_watches(), 1);
    });
}

#[test]
fn one_order_change_sets_sort_and_reverse_in_a_single_reopen() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        processes.set_reverse(true);
        let before = rig.mock.process_opens().len();
        processes.set_order(ProcessSort::Memory, false);
        let opens = rig.mock.process_opens();
        assert_eq!(opens.len(), before + 1);
        let last = opens.last().expect("the reopen");
        assert_eq!((last.sort, last.reverse), (ProcessSort::Memory, false));
        processes.set_order(ProcessSort::Memory, false);
        assert_eq!(rig.mock.process_opens().len(), before + 1);
        assert_eq!(rig.mock.open_watches(), 1);
    });
}

#[test]
fn process_starts_are_counted_and_a_restart_keeps_the_query_filter_and_pin() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        processes.start();
        settle().await;
        assert_eq!(rig.mock.process_opens().len(), 1);
        processes.set_filter("car".to_string());
        rig.clock.advance(FILTER_DEBOUNCE);
        settle().await;
        processes.set_sort(ProcessSort::Memory);
        processes.select(Some((4211, 7)));
        let wanted = processes.query.get_untracked();
        processes.stop();
        assert_eq!(rig.mock.open_watches(), 1, "one holder is left");
        processes.stop();
        assert_eq!(rig.mock.open_watches(), 0, "the last stop closes it");
        let opened = rig.mock.process_opens().len();
        processes.start();
        settle().await;
        let opens = rig.mock.process_opens();
        assert_eq!(opens.len(), opened + 1);
        assert_eq!(opens.last(), Some(&wanted));
        assert_eq!(wanted.filter, "car");
        assert_eq!(wanted.pinned, Some((4211, 7)));
        assert_eq!(processes.filter.get_untracked(), "car");
        assert_eq!(processes.selected.get_untracked(), Some((4211, 7)));
        assert_eq!(rig.mock.open_watches(), 1);
    });
}

#[test]
fn a_stopped_list_keeps_its_rows_while_the_server_stays() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        processes.stop();
        rig.clock.advance(Duration::from_secs(60));
        settle().await;
        processes.observe();
        let rows = processes.snapshot.get_untracked().map(|s| s.rows.len());
        assert_eq!(rows, Some(4));
        assert_eq!(rig.mock.open_watches(), 0);
        assert_eq!(rig.mock.process_opens().len(), 1);
    });
}

#[test]
fn a_server_switch_while_stopped_drops_the_rows_and_the_pin() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        processes.select(Some((4211, 1_790_004_211)));
        processes.stop();
        rig.land(Some(server("other:7777", true)));
        processes.observe();
        assert_eq!(processes.snapshot.get_untracked(), None);
        assert_eq!(processes.selected.get_untracked(), None);
        assert_eq!(processes.query.get_untracked().pinned, None);
        assert_eq!(rig.mock.open_watches(), 0);
        processes.start();
        settle().await;
        assert_eq!(
            rig.mock.process_opens().last().map(|q| q.pinned),
            Some(None)
        );
    });
}

#[test]
fn selecting_a_process_pins_it_once_and_builds_its_cpu_run() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        assert_eq!(
            processes.snapshot.get_untracked().map(|s| s.rows.len()),
            Some(4)
        );
        let cargo = (4211, 1_790_004_211);
        processes.select(Some(cargo));
        processes.select(Some(cargo));
        let opens = rig.mock.process_opens();
        assert_eq!(opens.len(), 2);
        assert_eq!(opens[1].pinned, Some(cargo));
        rig.mock.push_snapshot(snapshot(cargo.0, cargo.1, 50.0));
        settle().await;
        rig.mock.push_snapshot(snapshot(cargo.0, cargo.1, 60.0));
        settle().await;
        assert_eq!(slots(&processes.selected_cpu), [Some(50.0), Some(60.0)]);
        processes.select(Some((902, 1_790_000_902)));
        assert!(processes.selected_cpu.is_empty());
        assert_eq!(rig.mock.process_opens().len(), 3);
    });
}

#[test]
fn signals_are_single_flight_and_a_failure_is_returned() {
    run(async {
        let rig = Rig::capable();
        let gated = Gated::over(&rig.mock);
        let processes = Arc::new(ProcessesController::new(
            rig.env_over(Arc::clone(&gated) as SharedMonitorRepository),
        ));
        processes.start();
        settle().await;
        rig.mock.push_snapshot(snapshot(4211, 7, 10.0));
        settle().await;
        let sending = Arc::clone(&processes);
        let first =
            tokio::task::spawn_local(
                async move { sending.signal(4211, 7, ProcessSignal::Term).await },
            );
        settle().await;
        assert!(processes.signalling.get_untracked());
        let second = processes.signal(4211, 7, ProcessSignal::Kill).await;
        assert_eq!(
            second,
            Err(AppFailure::Internal(SIGNAL_IN_FLIGHT.to_string()))
        );
        gated.release(1);
        assert_eq!(first.await.expect("the first send"), Ok(()));
        assert!(!processes.signalling.get_untracked());
        rig.mock
            .fail_signal(Some(AppFailure::Network("refused".to_string())));
        rig.mock.push_snapshot(snapshot(1, 2, 0.0));
        settle().await;
        gated.release(1);
        let failed = processes.signal(1, 2, ProcessSignal::Kill).await;
        assert_eq!(failed, Err(AppFailure::Network("refused".to_string())));
        assert_eq!(
            rig.mock.signals(),
            [(4211, 7, ProcessSignal::Term), (1, 2, ProcessSignal::Kill)]
        );
        assert!(!processes.signalling.get_untracked());
    });
}

#[test]
fn an_epoch_change_clears_the_process_snapshot_and_selection() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        processes.select(Some((4211, 1_790_004_211)));
        rig.mock.push_snapshot(snapshot(4211, 1_790_004_211, 50.0));
        settle().await;
        rig.land(Some(server("other:7777", true)));
        processes.observe();
        assert_eq!(processes.snapshot.get_untracked(), None);
        assert_eq!(processes.selected.get_untracked(), None);
        assert!(processes.selected_cpu.is_empty());
        let opens = rig.mock.process_opens();
        assert_eq!(opens.len(), 3);
        assert_eq!(opens[2].pinned, None);
    });
}

#[test]
fn a_disabled_process_view_reopens_once_on_a_wake_or_a_fresh_start() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        rig.mock.set_disabled(true);
        settle().await;
        assert_eq!(processes.link.get_untracked(), Link::Disabled);
        rig.bus.publish(WakeReason::Foregrounded);
        settle().await;
        assert_eq!(rig.mock.process_opens().len(), 2);
        assert_eq!(processes.link.get_untracked(), Link::Disabled);
        processes.observe();
        rig.clock.advance(Duration::from_secs(60));
        settle().await;
        assert_eq!(rig.mock.process_opens().len(), 2);
        rig.mock.set_disabled(false);
        processes.start();
        settle().await;
        assert_eq!(rig.mock.process_opens().len(), 3);
        assert_eq!(processes.link.get_untracked(), Link::Live);
    });
}

#[test]
fn no_snapshot_for_twice_the_query_interval_plus_two_seconds_reads_stale() {
    run(async {
        let rig = Rig::capable();
        let processes = rig.processes();
        processes.start();
        settle().await;
        let limit = stale_after(PROCESS_INTERVAL_MS);
        assert_eq!(limit, Duration::from_secs(8));
        rig.clock.advance(limit - Duration::from_millis(1));
        settle().await;
        assert_eq!(processes.link.get_untracked(), Link::Live);
        rig.clock.advance(Duration::from_millis(1));
        settle().await;
        assert_eq!(
            processes.link.get_untracked(),
            Link::Stale {
                since_unix_ms: LOCAL_MS
            }
        );
    });
}

#[test]
fn dispose_stops_every_stream() {
    run(async {
        let rig = Rig::capable();
        let summary = rig.summary();
        let monitor = rig.monitor();
        let processes = rig.processes();
        summary.start();
        monitor.start();
        processes.start();
        settle().await;
        assert_eq!(rig.mock.open_watches(), 3);
        dispose(&*summary);
        dispose(&*monitor);
        dispose(&*processes);
        assert_eq!(rig.mock.open_watches(), 0);
        assert_eq!(rig.mock.watch_drops(), 3);
        monitor.start();
        processes.set_sort(ProcessSort::Name);
        rig.bus.publish(WakeReason::NetworkChanged);
        settle().await;
        assert_eq!(rig.mock.open_watches(), 0);
        assert_eq!(rig.mock.vitals_opens().len(), 2);
    });
}

#[test]
fn the_summary_picks_the_fullest_disk_and_survives_empty_totals() {
    let reading = VitalsSummary::of(&VitalsSample {
        cpu_percent: 5.0,
        memory: Memory::default(),
        disks: vec![
            DiskVolume {
                mount: "/".to_string(),
                total_bytes: 100,
                used_bytes: 40,
                ..DiskVolume::default()
            },
            DiskVolume {
                mount: "/data".to_string(),
                total_bytes: 100,
                used_bytes: 90,
                ..DiskVolume::default()
            },
            DiskVolume {
                mount: "/empty".to_string(),
                ..DiskVolume::default()
            },
        ],
        ..VitalsSample::default()
    });
    assert_eq!(reading.memory_used_fraction, 0.0);
    let fullest = reading.fullest_disk.expect("a disk");
    assert_eq!(fullest.mount, "/data");
    assert!((fullest.used_fraction - 0.9).abs() < 1e-6);
}

#[test]
fn resampling_picks_the_nearest_history_slot_from_the_end() {
    let series = [Some(0.0), Some(1.0), Some(2.0), None, Some(4.0)];
    assert_eq!(
        resample(&series, 1_000, 2_000, 3),
        [Some(0.0), Some(2.0), Some(4.0)]
    );
    assert_eq!(resample(&series, 1_000, 1_000, 7)[..2], [None, None]);
    assert_eq!(resample(&series, 0, 1_000, 2), [None, None]);
}

#[test]
fn counted_starts_share_one_stream_and_the_last_stop_closes_it_keeping_interval_and_pause() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        monitor.start();
        settle().await;
        assert_eq!(rig.mock.vitals_opens().len(), 1);
        monitor.set_interval(5_000);
        monitor.select_range(HistoryRange::FiveMinutes);
        settle().await;
        monitor.stop();
        assert_eq!(rig.mock.open_watches(), 1, "one view is still up");
        assert!(monitor.range_series.get_untracked().is_some());
        monitor.set_paused(true);
        monitor.stop();
        assert_eq!(rig.mock.open_watches(), 0);
        assert_eq!(monitor.range.get_untracked(), None);
        assert!(monitor.range_series.get_untracked().is_none());
        assert!(monitor.latest.get_untracked().is_none());
        assert_eq!(monitor.interval_ms.get_untracked(), 5_000);
        assert!(monitor.paused.get_untracked());
        monitor.start();
        assert_eq!(rig.mock.open_watches(), 0, "still paused");
        monitor.set_paused(false);
        assert_eq!(
            rig.mock.vitals_opens().last(),
            Some(&VitalsDetail::Full { interval_ms: 5_000 })
        );
        assert_eq!(rig.mock.open_watches(), 1);
    });
}

#[test]
fn a_loaded_range_keeps_its_missing_slots_as_gaps() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.select_range(HistoryRange::FifteenMinutes);
        settle().await;
        let loaded = monitor
            .range_series
            .get_untracked()
            .expect("a loaded range");
        assert_eq!(loaded.range, HistoryRange::FifteenMinutes);
        assert_eq!(loaded.cpu_total.capacity(), 60);
        let cpu = slots(&loaded.cpu_total);
        assert_eq!(cpu.len(), 60);
        assert_eq!(cpu[..3], [None, None, None]);
        assert!(cpu[3..].iter().all(Option::is_some));
        assert_eq!(slots(&loaded.cpu_system)[..3], [None, None, None]);
    });
}

#[test]
fn a_failed_range_fetch_keeps_the_drawn_range_selected_and_emits_the_failure() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        let seen: Arc<Mutex<Vec<AppFailure>>> = Arc::default();
        let sink = Arc::clone(&seen);
        let _listening = monitor
            .core()
            .failures()
            .subscribe(move |failure: &AppFailure| lock(&sink).push(failure.clone()));
        monitor.select_range(HistoryRange::FiveMinutes);
        settle().await;
        let drawn = monitor.range_series.get_untracked().expect("five minutes");
        rig.mock.set_disabled(true);
        monitor.select_range(HistoryRange::OneHour);
        assert_eq!(monitor.range.get_untracked(), Some(HistoryRange::OneHour));
        settle().await;
        assert_eq!(
            monitor.range.get_untracked(),
            Some(HistoryRange::FiveMinutes)
        );
        let still = monitor.range_series.get_untracked().expect("kept");
        assert!(still.cpu_total.ptr_eq(&drawn.cpu_total));
        assert_eq!(lock(&seen).len(), 1);
    });
}

#[test]
fn selecting_the_live_minute_drops_the_loaded_range_without_a_fetch() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.select_range(HistoryRange::FifteenMinutes);
        settle().await;
        assert!(monitor.range_series.get_untracked().is_some());
        monitor.select_range(HistoryRange::OneMinute);
        assert!(monitor.range_series.get_untracked().is_none());
        assert_eq!(monitor.range.get_untracked(), Some(HistoryRange::OneMinute));
        monitor.select_range(HistoryRange::OneHour);
        monitor.select_range(HistoryRange::OneMinute);
        settle().await;
        assert!(monitor.range_series.get_untracked().is_none());
        assert_eq!(monitor.range.get_untracked(), Some(HistoryRange::OneMinute));
        assert_eq!(rig.mock.history_requests()[0], HistoryRange::FifteenMinutes);
    });
}

#[test]
fn the_per_core_history_fills_only_while_followed_and_a_server_switch_drops_it() {
    run(async {
        let rig = Rig::capable();
        let monitor = rig.monitor();
        monitor.start();
        settle().await;
        assert!(monitor.core_history.get_untracked().is_empty());
        monitor.follow_cores(true);
        rig.mock.push_sample(VitalsSample {
            core_percent: vec![12.0, 34.0],
            ..sample(SEED_MS + 3_000, 30.0)
        });
        settle().await;
        let history = monitor.core_history.get_untracked();
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].latest(), Some(34.0));
        assert_eq!(history[0].capacity(), live_capacity(DEFAULT_INTERVAL_MS));
        rig.mock.push_sample(VitalsSample {
            core_percent: vec![15.0, 30.0],
            ..sample(SEED_MS + 6_000, 30.0)
        });
        settle().await;
        assert!(monitor.core_history.get_untracked()[0].ptr_eq(&history[0]));
        assert_eq!(slots(&history[0]), [Some(12.0), Some(15.0)]);
        rig.land(Some(server("other:7777", true)));
        monitor.observe();
        assert!(monitor.core_history.get_untracked().is_empty());
        settle().await;
        monitor.follow_cores(false);
        rig.mock.push_sample(VitalsSample {
            core_percent: vec![1.0],
            ..sample(SEED_MS + 9_000, 30.0)
        });
        settle().await;
        assert!(monitor.core_history.get_untracked().is_empty());
    });
}
