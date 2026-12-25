use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clean_signals::ControllerCore;
use frust::{GetUntracked, RwSignal, Set, Update, WithUntracked};
use frust_charts::Series;

use crate::failure::AppFailure;
use crate::features::monitor::domain::entities::{
    ProcessItem, ProcessQuery, ProcessRow, ProcessSignal, ProcessSnapshot, ProcessSort,
};

use super::stream::{
    Aged, Base, Gate, Link, MonitorEnv, Streamed, hook_once, launch, lock, put, quiet_stale,
    stale_after, tick_while_stale,
};
use super::vitals::live_capacity;

pub const FILTER_DEBOUNCE: Duration = Duration::from_millis(300);
pub const PROCESS_LIMIT: u32 = 50;
pub const PROCESS_INTERVAL_MS: u32 = 3_000;
pub const SIGNAL_IN_FLIGHT: &str = "a signal is already on its way";
pub const MONITOR_UNAVAILABLE: &str = "host monitoring is not available on this connection";

/// Releases the single-flight claim however the signal future ends, a drop included.
struct SignalClaim<'a> {
    claim: &'a AtomicBool,
    signalling: RwSignal<bool>,
}

impl Drop for SignalClaim<'_> {
    fn drop(&mut self) {
        self.claim.store(false, Ordering::SeqCst);
        put(self.signalling, false);
    }
}

pub fn default_process_query() -> ProcessQuery {
    ProcessQuery {
        limit: PROCESS_LIMIT,
        interval_ms: PROCESS_INTERVAL_MS,
        ..ProcessQuery::default()
    }
}

/// App-scoped and counted like the vitals session; `query` is what the stream runs, `filter` the
/// text as typed. A stopped list keeps its query, filter, pin and rows until the server changes.
pub struct ProcessesController {
    base: Base<ProcessItem>,
    last_received_ms: Mutex<Option<i64>>,
    snapshot_epoch: Mutex<Option<u64>>,
    ticking: AtomicBool,
    filter_seq: AtomicU64,
    signal_claim: AtomicBool,
    starts: Mutex<usize>,
    /// The pinned row another list vouched for, with its server epoch, until this one reports.
    carried: Mutex<Option<(ProcessRow, u64)>>,
    pub query: RwSignal<ProcessQuery>,
    pub filter: RwSignal<String>,
    pub snapshot: RwSignal<Option<ProcessSnapshot>>,
    pub link: RwSignal<Link>,
    pub stale_tick: RwSignal<u64>,
    pub selected: RwSignal<Option<(u32, i64)>>,
    pub selected_cpu: Series,
    pub signalling: RwSignal<bool>,
}

impl ProcessesController {
    pub fn new(env: MonitorEnv) -> Self {
        Self::with_query(env, default_process_query())
    }

    pub fn with_query(env: MonitorEnv, query: ProcessQuery) -> Self {
        let link = env.gate().link();
        Self {
            base: Base::new(env),
            last_received_ms: Mutex::new(None),
            snapshot_epoch: Mutex::new(None),
            ticking: AtomicBool::new(false),
            filter_seq: AtomicU64::new(0),
            signal_claim: AtomicBool::new(false),
            starts: Mutex::new(0),
            carried: Mutex::new(None),
            query: RwSignal::new(query),
            filter: RwSignal::new(String::new()),
            snapshot: RwSignal::new(None),
            link: RwSignal::new(link),
            stale_tick: RwSignal::new(0),
            selected: RwSignal::new(None),
            selected_cpu: Series::new(live_capacity(PROCESS_INTERVAL_MS)),
            signalling: RwSignal::new(false),
        }
    }

    pub fn start(self: &Arc<Self>) {
        if self.base.core.is_disposed() {
            return;
        }
        hook_once(self);
        *lock(&self.starts) += 1;
        self.base.disabled.store(false, Ordering::SeqCst);
        self.reconcile();
    }

    /// The last stop closes the stream and leaves what it showed in place.
    pub fn stop(&self) {
        let idle = {
            let mut starts = lock(&self.starts);
            *starts = starts.saturating_sub(1);
            *starts == 0
        };
        if idle {
            self.base.stream.close();
            if self.link.try_get_untracked().is_some_and(Link::is_stale) {
                put(self.link, Link::Live);
            }
        }
    }

    fn running(&self) -> bool {
        *lock(&self.starts) > 0
    }

    pub fn observe(self: &Arc<Self>) {
        self.base.env.track_epoch();
        self.reconcile();
    }

    pub fn set_sort(self: &Arc<Self>, sort: ProcessSort) {
        self.requery(|query| query.sort = sort);
    }

    pub fn set_reverse(self: &Arc<Self>, reverse: bool) {
        self.requery(|query| query.reverse = reverse);
    }

    /// Sort and direction in one requery.
    pub fn set_order(self: &Arc<Self>, sort: ProcessSort, reverse: bool) {
        self.requery(|query| {
            query.sort = sort;
            query.reverse = reverse;
        });
    }

    /// Applied [`FILTER_DEBOUNCE`] after the last keystroke.
    pub fn set_filter(self: &Arc<Self>, text: String) {
        if self.base.core.is_disposed() {
            return;
        }
        put(self.filter, text.clone());
        let seq = self.filter_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let settle = (self.base.env.scheduler.sleep)(FILTER_DEBOUNCE);
        let weak = Arc::downgrade(self);
        self.base.env.scheduler.run(async move {
            settle.await;
            let Some(controller) = weak.upgrade() else {
                return;
            };
            if controller.filter_seq.load(Ordering::SeqCst) == seq {
                controller.requery(|query| query.filter = text);
            }
        });
    }

    /// Reopens only when the pin changes; a new pick starts its cpu run over.
    pub fn select(self: &Arc<Self>, pick: Option<(u32, i64)>) {
        if self.base.core.is_disposed() || self.selected.try_get_untracked() == Some(pick) {
            return;
        }
        *lock(&self.carried) = None;
        put(self.selected, pick);
        self.selected_cpu.clear();
        self.requery(|query| query.pinned = pick);
    }

    /// Pins a process picked on another list; `live` stands for its row until a snapshot arrives.
    pub fn adopt(self: &Arc<Self>, pick: (u32, i64), live: Option<ProcessRow>) {
        // Settled first: a server change noticed later would drop the pin just taken.
        if self.base.epoch.moved(&self.base.env) {
            self.forget_server();
        }
        self.select(Some(pick));
        *lock(&self.carried) = live.zip(self.base.env.epoch());
    }

    /// The adopted row of `pick`, while no snapshot has arrived and the server is the same.
    pub fn carried(&self, pick: (u32, i64)) -> Option<ProcessRow> {
        let epoch = self.base.env.epoch();
        lock(&self.carried)
            .as_ref()
            .filter(|(row, taken)| (row.pid, row.start_unix_s) == pick && Some(*taken) == epoch)
            .map(|(row, _)| row.clone())
    }

    /// `pick`'s row as last listed, else as adopted.
    pub fn row(&self, pick: (u32, i64)) -> Option<ProcessRow> {
        self.snapshot
            .try_get_untracked()
            .flatten()
            .and_then(|snapshot| {
                snapshot
                    .rows
                    .into_iter()
                    .find(|row| (row.pid, row.start_unix_s) == pick)
            })
            .or_else(|| self.carried(pick))
    }

    /// Single-flight through [`signalling`](Self::signalling); nothing is sent while monitoring is unavailable.
    pub async fn signal(
        &self,
        pid: u32,
        start_unix_s: i64,
        signal: ProcessSignal,
    ) -> Result<(), AppFailure> {
        let env = &self.base.env;
        let current = lock(&self.snapshot_epoch).is_some_and(|taken| Some(taken) == env.epoch());
        let listed = current
            && self
                .snapshot
                .try_get_untracked()
                .flatten()
                .is_some_and(|snap| {
                    snap.rows
                        .iter()
                        .any(|row| row.pid == pid && row.start_unix_s == start_unix_s)
                });
        let known = listed || self.carried((pid, start_unix_s)).is_some();
        let usable =
            known && env.gate() == Gate::Open && !self.base.is_disabled() && env.permitted();
        if self.base.core.is_disposed() || !usable {
            return Err(AppFailure::Internal(MONITOR_UNAVAILABLE.to_string()));
        }
        if self.signal_claim.swap(true, Ordering::SeqCst) {
            return Err(AppFailure::Internal(SIGNAL_IN_FLIGHT.to_string()));
        }
        let _claim = SignalClaim {
            claim: &self.signal_claim,
            signalling: self.signalling,
        };
        put(self.signalling, true);
        env.repository
            .signal_process(pid, start_unix_s, signal)
            .await
    }

    fn requery(self: &Arc<Self>, change: impl FnOnce(&mut ProcessQuery)) {
        if self.base.core.is_disposed() {
            return;
        }
        let Some(mut query) = self.query.try_get_untracked() else {
            return;
        };
        let before = query.clone();
        change(&mut query);
        if query == before {
            return;
        }
        put(self.query, query);
        self.base.stream.close();
        self.reconcile();
    }

    fn forget_server(&self) {
        self.base.stream.close();
        self.base.disabled.store(false, Ordering::SeqCst);
        *lock(&self.last_received_ms) = None;
        *lock(&self.snapshot_epoch) = None;
        *lock(&self.carried) = None;
        put(self.snapshot, None);
        put(self.selected, None);
        self.selected_cpu.clear();
        let _ = self.query.try_update(|query| query.pinned = None);
        put(self.link, self.base.env.gate().link());
    }

    fn record(&self, snapshot: &ProcessSnapshot) {
        *lock(&self.last_received_ms) = Some(self.base.env.now_ms());
        *lock(&self.snapshot_epoch) = self.base.env.epoch();
        *lock(&self.carried) = None;
        let Some(Some((pid, start_unix_s))) = self.selected.try_get_untracked() else {
            return;
        };
        let cpu = snapshot
            .rows
            .iter()
            .find(|row| row.pid == pid && row.start_unix_s == start_unix_s)
            .map(|row| row.cpu_percent);
        self.selected_cpu.push_slot(cpu);
    }
}

impl Streamed for ProcessesController {
    type Item = ProcessItem;

    fn base(&self) -> &Base<ProcessItem> {
        &self.base
    }

    fn quiet_limit(&self) -> Duration {
        let interval_ms = self
            .query
            .try_with_untracked(|query| query.interval_ms)
            .filter(|interval| *interval > 0)
            .unwrap_or(PROCESS_INTERVAL_MS);
        stale_after(interval_ms)
    }

    fn is_stale(&self) -> bool {
        self.link.try_get_untracked().is_some_and(Link::is_stale)
    }

    fn reconcile(self: &Arc<Self>) {
        let base = &self.base;
        if base.core.is_disposed() {
            return;
        }
        if base.epoch.moved(&base.env) {
            self.forget_server();
        }
        if !base.admit(self.link) {
            return;
        }
        if !self.running() || !base.env.permitted() {
            base.stream.close();
        } else if !base.stream.is_open()
            && let Some(query) = self.query.try_get_untracked()
        {
            let repository = Arc::clone(&base.env.repository);
            launch(self, |sink| repository.watch_processes(query, sink));
        }
    }

    fn absorb(self: &Arc<Self>, generation: u64, items: Vec<ProcessItem>) {
        if !self.base.epoch.is_current(&self.base.env) {
            self.reconcile();
            return;
        }
        let mut snapshot = None;
        let mut link = None;
        for item in items {
            if !self.base.stream.current(generation) {
                break;
            }
            match item {
                ProcessItem::Snapshot(next) => {
                    self.record(&next);
                    snapshot = Some(next);
                    link = Some(Link::Live);
                }
                ProcessItem::Live => link = Some(Link::Live),
                ProcessItem::Dropped => link = Some(self.go_stale()),
                ProcessItem::Disabled => {
                    self.base.disabled.store(true, Ordering::SeqCst);
                    self.base.stream.close();
                    link = Some(Link::Disabled);
                }
            }
        }
        if let Some(snapshot) = snapshot {
            let _ = self.snapshot.try_set(Some(snapshot));
        }
        if let Some(link) = link {
            put(self.link, link);
            if link.is_stale() {
                tick_while_stale(self);
            }
        }
    }

    fn went_quiet(self: &Arc<Self>) {
        quiet_stale(self);
    }
}

impl Aged for ProcessesController {
    fn ticking(&self) -> &AtomicBool {
        &self.ticking
    }

    fn link_signal(&self) -> RwSignal<Link> {
        self.link
    }

    fn tick_signal(&self) -> RwSignal<u64> {
        self.stale_tick
    }

    fn go_stale(&self) -> Link {
        if self.selected.try_get_untracked().flatten().is_some() {
            self.selected_cpu.push_gap();
        }
        let since_unix_ms = lock(&self.last_received_ms).unwrap_or_else(|| self.base.env.now_ms());
        Link::Stale { since_unix_ms }
    }
}

/// One holder's share of a counted list: `run(true)` starts it once, `run(false)` stops it once.
pub struct ProcessesHold {
    list: Arc<ProcessesController>,
    held: AtomicBool,
}

impl ProcessesHold {
    pub fn new(list: Arc<ProcessesController>) -> Self {
        Self {
            list,
            held: AtomicBool::new(false),
        }
    }

    pub fn list(&self) -> &Arc<ProcessesController> {
        &self.list
    }

    pub fn run(&self, on: bool) {
        if self.held.swap(on, Ordering::SeqCst) == on {
            return;
        }
        if on {
            self.list.start();
        } else {
            self.list.stop();
        }
    }
}

impl Drop for ProcessesHold {
    fn drop(&mut self) {
        self.run(false);
    }
}

impl AsRef<ControllerCore<AppFailure>> for ProcessesController {
    fn as_ref(&self) -> &ControllerCore<AppFailure> {
        &self.base.core
    }
}
