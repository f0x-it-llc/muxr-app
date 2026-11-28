//! Monitor view models: the app-scoped vitals summary and the per-mount vitals and process views.
//! Every stream is fenced by a generation; a screen calls `observe` from `build`, so a connection
//! epoch change ends the old server's stream and state before anything reopens.

mod processes;
mod stream;
mod summary;
mod vitals;

#[cfg(test)]
mod tests;

pub use processes::{
    FILTER_DEBOUNCE, MONITOR_UNAVAILABLE, PROCESS_INTERVAL_MS, PROCESS_LIMIT, ProcessesController,
    SIGNAL_IN_FLIGHT, default_process_query,
};
pub use stream::{Link, MonitorEnv, STALE_TICK, Scheduler, Task, stale_after};
pub use summary::{DiskFill, SUMMARY_INTERVAL_MS, VitalsSummary, VitalsSummaryController};
pub use vitals::{
    DEFAULT_INTERVAL_MS, INTERVALS_MS, LIVE_WINDOW_MS, LiveSeries, MonitorController, RangeHistory,
    live_capacity, resample,
};
