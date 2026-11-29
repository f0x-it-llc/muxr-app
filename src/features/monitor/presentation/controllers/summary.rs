use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clean_signals::ControllerCore;
use frust::{GetUntracked, RwSignal};
use frust_charts::Samples;

use crate::failure::AppFailure;
use crate::features::monitor::domain::entities::{VitalsDetail, VitalsItem, VitalsSample};

use super::stream::{Base, Gate, MonitorEnv, Streamed, hook_once, launch, lock, put, stale_after};

pub const SUMMARY_INTERVAL_MS: u32 = 5_000;
pub const SUMMARY_CPU: usize = 0;
pub const SUMMARY_MEMORY: usize = 1;
pub const SUMMARY_DISK: usize = 2;
const SUMMARY_METERS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct DiskFill {
    pub mount: String,
    pub used_fraction: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VitalsSummary {
    pub cpu_percent: f32,
    pub memory_used_fraction: f32,
    pub fullest_disk: Option<DiskFill>,
}

fn fraction(used: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64) as f32
    }
}

/// `None` when there is no total to measure against.
pub(super) fn percent(used: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| fraction(used, total) * 100.0)
}

impl VitalsSummary {
    pub fn of(sample: &VitalsSample) -> Self {
        let fullest_disk = sample
            .disks
            .iter()
            .filter(|disk| disk.total_bytes > 0)
            .map(|disk| DiskFill {
                mount: disk.mount.clone(),
                used_fraction: fraction(disk.used_bytes, disk.total_bytes),
            })
            .max_by(|a, b| a.used_fraction.total_cmp(&b.used_fraction));
        Self {
            cpu_percent: sample.cpu_percent,
            memory_used_fraction: fraction(sample.memory.used, sample.memory.total),
            fullest_disk,
        }
    }

    fn meters(&self) -> [Option<f32>; SUMMARY_METERS] {
        [
            Some(self.cpu_percent),
            Some(self.memory_used_fraction * 100.0),
            self.fullest_disk
                .as_ref()
                .map(|disk| disk.used_fraction * 100.0),
        ]
    }
}

/// App-scoped: `start`/`stop` are counted, so two mounts share one stream.
pub struct VitalsSummaryController {
    base: Base<VitalsItem>,
    starts: Mutex<usize>,
    pub available: RwSignal<bool>,
    pub summary: RwSignal<Option<VitalsSummary>>,
    pub stale: RwSignal<bool>,
    /// Percent per [`SUMMARY_CPU`], [`SUMMARY_MEMORY`] and [`SUMMARY_DISK`].
    pub meters: Samples,
}

impl VitalsSummaryController {
    pub fn new(env: MonitorEnv) -> Self {
        Self {
            base: Base::new(env),
            starts: Mutex::new(0),
            available: RwSignal::new(false),
            summary: RwSignal::new(None),
            stale: RwSignal::new(false),
            meters: Samples::new(SUMMARY_METERS),
        }
    }

    pub fn start(self: &Arc<Self>) {
        if self.base.core.is_disposed() {
            return;
        }
        hook_once(self);
        *lock(&self.starts) += 1;
        self.reconcile();
    }

    pub fn stop(&self) {
        let idle = {
            let mut starts = lock(&self.starts);
            *starts = starts.saturating_sub(1);
            *starts == 0
        };
        if idle {
            self.base.stream.close();
        }
    }

    pub fn observe(self: &Arc<Self>) {
        self.base.env.track_epoch();
        self.reconcile();
    }

    fn forget_server(&self) {
        self.base.stream.close();
        self.base.disabled.store(false, Ordering::SeqCst);
        self.clear();
    }

    fn clear(&self) {
        put(self.summary, None);
        put(self.stale, false);
        self.meters.set_all([]);
    }
}

impl Streamed for VitalsSummaryController {
    type Item = VitalsItem;

    fn base(&self) -> &Base<VitalsItem> {
        &self.base
    }

    fn quiet_limit(&self) -> Duration {
        stale_after(SUMMARY_INTERVAL_MS)
    }

    fn is_stale(&self) -> bool {
        self.stale.try_get_untracked() == Some(true)
    }

    fn reconcile(self: &Arc<Self>) {
        let base = &self.base;
        if base.core.is_disposed() {
            return;
        }
        if base.epoch.moved(&base.env) {
            self.forget_server();
        }
        let available = base.env.gate() == Gate::Open && !base.is_disabled();
        put(self.available, available);
        let wanted = available && *lock(&self.starts) > 0 && base.env.permitted();
        if !wanted {
            base.stream.close();
        } else if !base.stream.is_open() {
            let repository = Arc::clone(&base.env.repository);
            launch(self, |sink| {
                repository.watch_vitals(VitalsDetail::Summary, sink)
            });
        }
    }

    fn absorb(self: &Arc<Self>, _generation: u64, items: Vec<VitalsItem>) {
        if !self.base.epoch.is_current(&self.base.env) {
            self.reconcile();
            return;
        }
        let mut summary = None;
        let mut stale = None;
        for item in items {
            match item {
                VitalsItem::Host(_) => {}
                VitalsItem::Sample(sample) => {
                    summary = Some(VitalsSummary::of(&sample));
                    stale = Some(false);
                }
                VitalsItem::Live => stale = Some(false),
                VitalsItem::Dropped => stale = Some(true),
                VitalsItem::Disabled => {
                    self.base.disabled.store(true, Ordering::SeqCst);
                    self.base.stream.close();
                    put(self.available, false);
                    self.clear();
                    return;
                }
            }
        }
        if let Some(summary) = summary {
            self.meters.set_all(summary.meters());
            put(self.summary, Some(summary));
        }
        if let Some(stale) = stale {
            put(self.stale, stale);
        }
    }

    fn went_quiet(self: &Arc<Self>) {
        put(self.stale, true);
    }
}

impl AsRef<ControllerCore<AppFailure>> for VitalsSummaryController {
    fn as_ref(&self) -> &ControllerCore<AppFailure> {
        &self.base.core
    }
}
