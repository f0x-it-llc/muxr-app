use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clean_signals::ControllerCore;
use frust::{GetUntracked, RwSignal, Set, WithUntracked};
use frust_charts::{Samples, Series};

use crate::failure::AppFailure;
use crate::features::monitor::domain::entities::{
    HistoryRange, HostInfo, SeriesKind, VitalsDetail, VitalsHistory, VitalsItem, VitalsSample,
};

use super::stream::{
    Aged, Base, Gate, Link, MonitorEnv, Streamed, hook_once, launch, lock, put, quiet_stale,
    stale_after, tick_while_stale,
};
use super::summary::percent;

pub const INTERVALS_MS: [u32; 3] = [2_000, 3_000, 5_000];
pub const DEFAULT_INTERVAL_MS: u32 = 3_000;
pub const LIVE_WINDOW_MS: u32 = 60_000;
pub const METER_MEMORY_USED: usize = 0;
pub const METER_MEMORY_CACHE: usize = 1;
pub const METER_SWAP_USED: usize = 2;
const METERS: usize = 3;

const LIVE_KINDS: [SeriesKind; 5] = [
    SeriesKind::CpuTotal,
    SeriesKind::CpuSystem,
    SeriesKind::NetRxBps,
    SeriesKind::NetTxBps,
    SeriesKind::MemoryUsedFraction,
];

pub fn live_capacity(interval_ms: u32) -> usize {
    (LIVE_WINDOW_MS / interval_ms.max(1)).max(1) as usize
}

/// One live minute per chart; an interval change installs handles of the new capacity.
#[derive(Clone, Debug)]
pub struct LiveSeries {
    pub cpu_total: Series,
    pub cpu_system: Series,
    pub net_rx: Series,
    pub net_tx: Series,
    /// Percent of memory used.
    pub memory: Series,
}

impl LiveSeries {
    pub fn new(capacity: usize) -> Self {
        Self {
            cpu_total: Series::new(capacity),
            cpu_system: Series::new(capacity),
            net_rx: Series::new(capacity),
            net_tx: Series::new(capacity),
            memory: Series::new(capacity),
        }
    }

    fn handles(&self) -> [&Series; 5] {
        [
            &self.cpu_total,
            &self.cpu_system,
            &self.net_rx,
            &self.net_tx,
            &self.memory,
        ]
    }

    fn push(&self, point: [Option<f32>; 5]) {
        for (series, slot) in self.handles().into_iter().zip(point) {
            series.push_slot(slot);
        }
    }

    fn push_gap(&self) {
        self.push([None; 5]);
    }

    fn clear(&self) {
        for series in self.handles() {
            series.clear();
        }
    }

    /// History resampled to the live spacing, then the `kept` newest live slots after it.
    fn seed(&self, history: &VitalsHistory, interval_ms: u32, kept: usize) {
        for (series, kind) in self.handles().into_iter().zip(LIVE_KINDS) {
            let slots = series.capacity();
            let mut values = history.series(kind).map_or_else(
                || vec![None; slots],
                |past| resample(past, history.step_ms, interval_ms, slots),
            );
            if kind == SeriesKind::MemoryUsedFraction {
                for value in values.iter_mut().flatten() {
                    *value *= 100.0;
                }
            }
            let tail = series.len().saturating_sub(kept.min(slots));
            series.with_slots(|live| values.extend(live.iter().skip(tail)));
            series.replace(values);
        }
    }
}

fn live_point(sample: &VitalsSample) -> [Option<f32>; 5] {
    let net = sample.net.as_ref();
    [
        Some(sample.cpu_percent),
        sample.cpu_system_percent,
        net.and_then(|net| net.rx_bps).map(|bps| bps as f32),
        net.and_then(|net| net.tx_bps).map(|bps| bps as f32),
        percent(sample.memory.used, sample.memory.total),
    ]
}

/// Writes in place, publishing a new handle only when the count changes.
fn refill(samples: RwSignal<Samples>, len: usize, values: impl IntoIterator<Item = Option<f32>>) {
    if samples.try_with_untracked(Samples::len) != Some(len) {
        let _ = samples.try_set(Samples::new(len));
    }
    let _ = samples.try_with_untracked(|samples| samples.set_all(values));
}

/// `slots` values `interval_ms` apart ending where `series` ends, each its nearest history slot.
pub fn resample(
    series: &[Option<f32>],
    step_ms: u32,
    interval_ms: u32,
    slots: usize,
) -> Vec<Option<f32>> {
    (0..slots)
        .map(|index| {
            if step_ms == 0 {
                return None;
            }
            let back_ms = (slots - 1 - index) as f64 * f64::from(interval_ms);
            let back = (back_ms / f64::from(step_ms)).round() as usize;
            series
                .len()
                .checked_sub(back + 1)
                .and_then(|slot| series[slot])
        })
        .collect()
}

pub(super) fn missing_slots(last_unix_ms: i64, unix_ms: i64, interval_ms: u32) -> usize {
    let spans = unix_ms.saturating_sub(last_unix_ms) as f64 / f64::from(interval_ms.max(1));
    (spans.round() as i64).saturating_sub(1).max(0) as usize
}

/// A fetched range loaded into handles of its own slot count; a `None` slot stays a gap.
#[derive(Clone, Debug)]
pub struct RangeSeries {
    pub range: HistoryRange,
    pub cpu_total: Series,
    pub cpu_system: Series,
}

fn loaded(history: &VitalsHistory, kind: SeriesKind, slots: usize) -> Series {
    let series = Series::new(slots.max(1));
    series.replace(
        history
            .series(kind)
            .map_or_else(|| vec![None; slots], <[_]>::to_vec),
    );
    series
}

impl RangeSeries {
    pub fn of(range: HistoryRange, history: &VitalsHistory) -> Self {
        let slots = history.series(SeriesKind::CpuTotal).map_or(0, <[_]>::len);
        Self {
            range,
            cpu_total: loaded(history, SeriesKind::CpuTotal, slots),
            cpu_system: loaded(history, SeriesKind::CpuSystem, slots),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RangeHistory {
    pub range: HistoryRange,
    pub history: VitalsHistory,
    pub revision: u64,
}

#[derive(Default)]
struct VitalsState {
    last_sample_ms: Option<i64>,
    last_received_ms: Option<i64>,
    gap_pending: bool,
    gap_pushed: bool,
    pushed_since_open: usize,
    wanted_range: Option<HistoryRange>,
}

/// App-scoped: the `/monitor` routes share it, and `start`/`stop` are counted.
pub struct MonitorController {
    base: Base<VitalsItem>,
    state: Mutex<VitalsState>,
    starts: Mutex<usize>,
    core_watchers: Mutex<usize>,
    history_in_flight: AtomicBool,
    history_generation: AtomicU64,
    history_revision: AtomicU64,
    ticking: AtomicBool,
    pub host: RwSignal<Option<HostInfo>>,
    pub latest: RwSignal<Option<VitalsSample>>,
    pub link: RwSignal<Link>,
    pub stale_tick: RwSignal<u64>,
    pub interval_ms: RwSignal<u32>,
    pub paused: RwSignal<bool>,
    pub live: RwSignal<LiveSeries>,
    /// Percent per core, re-published when the core count changes.
    pub cores: RwSignal<Samples>,
    /// Percent per [`METER_MEMORY_USED`], [`METER_MEMORY_CACHE`] and [`METER_SWAP_USED`].
    pub meters: Samples,
    /// Percent used per listed volume, re-published when the volume count changes.
    pub disks: RwSignal<Samples>,
    pub range: RwSignal<Option<HistoryRange>>,
    pub history: RwSignal<Option<RangeHistory>>,
    /// What a range other than the live minute draws; the previous one stays while a fetch runs.
    pub range_series: RwSignal<Option<RangeSeries>>,
    /// One live-minute handle per core, kept only while a view follows the cores.
    pub core_history: RwSignal<Vec<Series>>,
}

impl MonitorController {
    pub fn new(env: MonitorEnv) -> Self {
        let link = env.gate().link();
        Self {
            base: Base::new(env),
            state: Mutex::new(VitalsState::default()),
            starts: Mutex::new(0),
            core_watchers: Mutex::new(0),
            history_in_flight: AtomicBool::new(false),
            history_generation: AtomicU64::new(0),
            history_revision: AtomicU64::new(0),
            ticking: AtomicBool::new(false),
            host: RwSignal::new(None),
            latest: RwSignal::new(None),
            link: RwSignal::new(link),
            stale_tick: RwSignal::new(0),
            interval_ms: RwSignal::new(DEFAULT_INTERVAL_MS),
            paused: RwSignal::new(false),
            live: RwSignal::new(LiveSeries::new(live_capacity(DEFAULT_INTERVAL_MS))),
            cores: RwSignal::new(Samples::new(0)),
            meters: Samples::new(METERS),
            disks: RwSignal::new(Samples::new(0)),
            range: RwSignal::new(None),
            history: RwSignal::new(None),
            range_series: RwSignal::new(None),
            core_history: RwSignal::new(Vec::new()),
        }
    }

    pub fn core(&self) -> &ControllerCore<AppFailure> {
        &self.base.core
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

    /// The last stop closes the stream and forgets the visit; interval and pause persist.
    pub fn stop(&self) {
        let idle = {
            let mut starts = lock(&self.starts);
            *starts = starts.saturating_sub(1);
            *starts == 0
        };
        if idle {
            self.forget_server();
        }
    }

    /// Counted; the last release drops the per-core handles.
    pub fn follow_cores(&self, on: bool) {
        let following = {
            let mut watchers = lock(&self.core_watchers);
            *watchers = if on {
                *watchers + 1
            } else {
                watchers.saturating_sub(1)
            };
            *watchers > 0
        };
        if !following {
            self.drop_core_history();
        }
    }

    fn drop_core_history(&self) {
        if self.core_history.try_with_untracked(Vec::is_empty) == Some(false) {
            let _ = self.core_history.try_set(Vec::new());
        }
    }

    pub fn observe(self: &Arc<Self>) {
        self.base.env.track_epoch();
        self.reconcile();
    }

    /// Ignores a value outside [`INTERVALS_MS`].
    pub fn set_interval(self: &Arc<Self>, interval_ms: u32) {
        if self.base.core.is_disposed()
            || !INTERVALS_MS.contains(&interval_ms)
            || self.interval() == interval_ms
        {
            return;
        }
        put(self.interval_ms, interval_ms);
        {
            let mut state = lock(&self.state);
            state.gap_pending = false;
            state.gap_pushed = false;
        }
        let _ = self
            .live
            .try_set(LiveSeries::new(live_capacity(interval_ms)));
        self.base.stream.close();
        self.reconcile();
    }

    pub fn set_paused(self: &Arc<Self>, paused: bool) {
        if self.base.core.is_disposed() || self.paused.try_get_untracked() == Some(paused) {
            return;
        }
        put(self.paused, paused);
        if paused {
            self.base.stream.close();
            self.mark_paused_span();
            if self.link.try_get_untracked().is_some_and(Link::is_stale) {
                put(self.link, Link::Live);
            }
        } else {
            lock(&self.state).last_received_ms = Some(self.base.env.now_ms());
            self.reconcile();
        }
    }

    /// Single-flight: a selection made while a fetch is out supersedes it once it lands. The live
    /// minute needs no fetch; a failed fetch returns the selection to what is drawn and is emitted.
    pub fn select_range(self: &Arc<Self>, range: HistoryRange) {
        if self.base.core.is_disposed() {
            return;
        }
        if range == HistoryRange::OneMinute {
            self.show_live_window();
            return;
        }
        if !self.qualifies() {
            return;
        }
        put(self.range, Some(range));
        lock(&self.state).wanted_range = Some(range);
        if self.history_in_flight.swap(true, Ordering::SeqCst) {
            return;
        }
        let controller = Arc::clone(self);
        self.base.env.scheduler.run(async move {
            controller.fetch_wanted_ranges().await;
        });
    }

    fn show_live_window(&self) {
        self.history_generation.fetch_add(1, Ordering::SeqCst);
        lock(&self.state).wanted_range = None;
        put(self.range, Some(HistoryRange::OneMinute));
        self.clear_range_series();
    }

    fn clear_range_series(&self) {
        if self.range_series.try_with_untracked(Option::is_some) == Some(true) {
            let _ = self.range_series.try_set(None);
        }
    }

    fn shown_range(&self) -> HistoryRange {
        self.range_series
            .try_with_untracked(|shown| shown.as_ref().map(|shown| shown.range))
            .flatten()
            .unwrap_or_default()
    }

    async fn fetch_wanted_ranges(&self) {
        loop {
            let wanted = lock(&self.state).wanted_range.take();
            let Some(range) = wanted else {
                self.history_in_flight.store(false, Ordering::SeqCst);
                let late = lock(&self.state).wanted_range.is_some();
                if !late || self.history_in_flight.swap(true, Ordering::SeqCst) {
                    return;
                }
                continue;
            };
            let generation = self.history_generation.load(Ordering::SeqCst);
            let answer = self.base.env.repository.vitals_history(range).await;
            if self.base.core.is_disposed() {
                self.history_in_flight.store(false, Ordering::SeqCst);
                return;
            }
            let superseded = lock(&self.state).wanted_range.is_some();
            if superseded || self.history_generation.load(Ordering::SeqCst) != generation {
                continue;
            }
            match answer {
                Ok(history) => {
                    let revision = self.history_revision.fetch_add(1, Ordering::SeqCst) + 1;
                    let _ = self
                        .range_series
                        .try_set(Some(RangeSeries::of(range, &history)));
                    let _ = self.history.try_set(Some(RangeHistory {
                        range,
                        history,
                        revision,
                    }));
                }
                Err(failure) => {
                    put(self.range, Some(self.shown_range()));
                    self.base.core.failures().emit(&failure);
                }
            }
        }
    }

    fn interval(&self) -> u32 {
        self.interval_ms
            .try_get_untracked()
            .unwrap_or(DEFAULT_INTERVAL_MS)
    }

    fn qualifies(&self) -> bool {
        let env = &self.base.env;
        env.gate() == Gate::Open && !self.base.is_disabled() && env.permitted()
    }

    fn open(self: &Arc<Self>) {
        let interval_ms = self.interval();
        lock(&self.state).pushed_since_open = 0;
        let repository = Arc::clone(&self.base.env.repository);
        let generation = launch(self, |sink| {
            repository.watch_vitals(VitalsDetail::Full { interval_ms }, sink)
        });
        let repository = Arc::clone(&self.base.env.repository);
        let weak = Arc::downgrade(self);
        self.base.env.scheduler.run(async move {
            let answer = repository.vitals_history(HistoryRange::OneMinute).await;
            let Some(controller) = weak.upgrade() else {
                return;
            };
            if controller.base.core.is_disposed() || !controller.base.stream.current(generation) {
                return;
            }
            match answer {
                Ok(history) => controller.seed(&history, interval_ms),
                Err(failure) => log::debug!("monitor: seeding the live view failed: {failure}"),
            }
        });
    }

    fn seed(&self, history: &VitalsHistory, interval_ms: u32) {
        let kept = lock(&self.state).pushed_since_open;
        let _ = self
            .live
            .try_with_untracked(|live| live.seed(history, interval_ms, kept));
    }

    fn forget_server(&self) {
        self.base.stream.close();
        self.base.disabled.store(false, Ordering::SeqCst);
        self.history_generation.fetch_add(1, Ordering::SeqCst);
        *lock(&self.state) = VitalsState::default();
        put(self.host, None);
        put(self.latest, None);
        put(self.range, None);
        put(self.history, None);
        self.clear_range_series();
        self.drop_core_history();
        let _ = self.live.try_with_untracked(LiveSeries::clear);
        for samples in [self.cores, self.disks] {
            let _ = samples.try_with_untracked(|samples| samples.set_all([]));
        }
        self.meters.set_all([]);
        put(self.link, self.base.env.gate().link());
    }

    fn record(&self, sample: &VitalsSample) {
        let interval_ms = self.interval();
        let gaps = {
            let mut state = lock(&self.state);
            let placed = usize::from(state.gap_pushed);
            let gaps = match (state.gap_pending, state.last_sample_ms) {
                (true, Some(last)) => missing_slots(last, sample.unix_ms, interval_ms)
                    .saturating_sub(placed)
                    .min(live_capacity(interval_ms)),
                _ => 0,
            };
            state.gap_pending = false;
            state.gap_pushed = false;
            state.last_sample_ms = Some(sample.unix_ms);
            state.last_received_ms = Some(self.base.env.now_ms());
            state.pushed_since_open += gaps + 1;
            gaps
        };
        let point = live_point(sample);
        let _ = self.live.try_with_untracked(|live| {
            for _ in 0..gaps {
                live.push_gap();
            }
            live.push(point);
        });
        let cores = sample.core_percent.iter().copied().map(Some);
        refill(self.cores, sample.core_percent.len(), cores);
        self.record_cores(&sample.core_percent, gaps, interval_ms);
        let disks = sample.disks.iter();
        refill(
            self.disks,
            sample.disks.len(),
            disks.map(|disk| percent(disk.used_bytes, disk.total_bytes)),
        );
        let memory = &sample.memory;
        self.meters.set_all([
            percent(memory.used, memory.total),
            percent(memory.cache, memory.total),
            percent(sample.swap_used_bytes, sample.swap_total_bytes),
        ]);
    }

    fn record_cores(&self, cores: &[f32], gaps: usize, interval_ms: u32) {
        if *lock(&self.core_watchers) == 0 {
            return;
        }
        let capacity = live_capacity(interval_ms);
        let fits = self.core_history.try_with_untracked(|history| {
            history.len() == cores.len() && history.iter().all(|core| core.capacity() == capacity)
        });
        if fits == Some(false) {
            let fresh = cores.iter().map(|_| Series::new(capacity)).collect();
            let _ = self.core_history.try_set(fresh);
        }
        let _ = self.core_history.try_with_untracked(|history| {
            for (series, percent) in history.iter().zip(cores) {
                for _ in 0..gaps {
                    series.push_gap();
                }
                series.push(*percent);
            }
        });
    }

    /// The next sample fills the slots the pause spanned as gaps.
    fn mark_paused_span(&self) {
        let mut state = lock(&self.state);
        if !state.gap_pending && state.last_sample_ms.is_some() {
            state.gap_pending = true;
            state.gap_pushed = false;
        }
    }
}

impl Streamed for MonitorController {
    type Item = VitalsItem;

    fn base(&self) -> &Base<VitalsItem> {
        &self.base
    }

    fn quiet_limit(&self) -> Duration {
        stale_after(self.interval())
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
        let paused = self.paused.try_get_untracked().unwrap_or(true);
        let started = *lock(&self.starts) > 0;
        if !started || paused || !base.env.permitted() {
            base.stream.close();
        } else if !base.stream.is_open() {
            self.open();
        }
    }

    fn absorb(self: &Arc<Self>, generation: u64, items: Vec<VitalsItem>) {
        if !self.base.epoch.is_current(&self.base.env) {
            self.reconcile();
            return;
        }
        let mut host = None;
        let mut latest = None;
        let mut link = None;
        for item in items {
            if !self.base.stream.current(generation) {
                break;
            }
            match item {
                VitalsItem::Host(info) => host = Some(info),
                VitalsItem::Sample(sample) => {
                    self.record(&sample);
                    latest = Some(sample);
                    link = Some(Link::Live);
                }
                VitalsItem::Live => link = Some(Link::Live),
                VitalsItem::Dropped => link = Some(self.go_stale()),
                VitalsItem::Disabled => {
                    self.base.disabled.store(true, Ordering::SeqCst);
                    self.base.stream.close();
                    link = Some(Link::Disabled);
                }
            }
        }
        if let Some(host) = host {
            put(self.host, Some(host));
        }
        if let Some(latest) = latest {
            let _ = self.latest.try_set(Some(latest));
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

impl Aged for MonitorController {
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
        let now = self.base.env.now_ms();
        let (since_unix_ms, first) = {
            let mut state = lock(&self.state);
            let first = !state.gap_pending || !state.gap_pushed;
            if first {
                state.gap_pending = true;
                state.gap_pushed = true;
                state.pushed_since_open += 1;
            }
            (state.last_received_ms.unwrap_or(now), first)
        };
        if first {
            let _ = self.live.try_with_untracked(LiveSeries::push_gap);
        }
        Link::Stale { since_unix_ms }
    }
}

impl AsRef<ControllerCore<AppFailure>> for MonitorController {
    fn as_ref(&self) -> &ControllerCore<AppFailure> {
        &self.base.core
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::monitor::domain::entities::Memory;

    fn sample(used: u64, total: u64) -> VitalsSample {
        VitalsSample {
            memory: Memory {
                total,
                used,
                ..Memory::default()
            },
            ..VitalsSample::default()
        }
    }

    fn slots(series: &Series) -> Vec<Option<f32>> {
        series.with_slots(|slots| slots.iter().collect())
    }

    #[test]
    fn the_live_memory_line_is_one_percent_per_sample_with_gaps_kept() {
        let live = LiveSeries::new(20);
        live.push(live_point(&sample(10, 100)));
        live.push_gap();
        live.push(live_point(&sample(1, 0)));
        live.push(live_point(&sample(50, 200)));
        assert_eq!(slots(&live.memory), [Some(10.0), None, None, Some(25.0)]);
        live.clear();
        assert!(live.memory.is_empty());
    }

    #[test]
    fn the_seed_scales_only_memory_to_percent_and_goes_in_front_of_the_kept_slots() {
        let live = LiveSeries::new(20);
        live.push(live_point(&sample(50, 100)));
        let history = VitalsHistory {
            step_ms: 3_000,
            series: vec![
                (SeriesKind::MemoryUsedFraction, vec![Some(0.25); 20]),
                (SeriesKind::NetRxBps, vec![Some(900.0); 20]),
            ],
            ..VitalsHistory::default()
        };
        live.seed(&history, 3_000, 1);
        let memory = slots(&live.memory);
        assert_eq!(memory.len(), live.memory.capacity());
        assert_eq!(memory[memory.len() - 2..], [Some(25.0), Some(50.0)]);
        assert_eq!(slots(&live.net_rx)[0], Some(900.0));
    }
}
