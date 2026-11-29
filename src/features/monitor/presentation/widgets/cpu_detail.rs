//! The cpu route's cards: the range chips, usage over the selected range, one row per core and
//! the slow system facts. Page-agnostic: vitals and chart handles in, a range request out.

use std::rc::Rc;
use std::time::Duration;

use frust::{
    AnyView, Color, CrossAxisAlignment, EdgeInsets, Get, Padding, SizedBox, View, any, column,
    divider, row, text,
};
use frust_charts::{
    Corner, PlotStyle, Samples, Series, SeriesStyle, SparkStyle, Tone, YDomain, heat_cells, meter,
    sparkline, time_series,
};

use crate::features::monitor::domain::entities::{HistoryRange, HostInfo, VitalsSample};
use crate::features::monitor::presentation::controllers::{
    LiveSeries, MonitorController, RangeSeries,
};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::card::{CardHead, key_value, legend_dot, monitor_card, reading};
use super::host_strip::{frequency_label, uptime_label};
use super::range_chips::range_chips;

pub const USAGE_TITLE: &str = "usage";
pub const CORES_TITLE: &str = "cores";
pub const SYSTEM_TITLE: &str = "system";
pub const USAGE_CHART_LABEL: &str = "cpu usage";
pub const CORE_GRID_LABEL: &str = "core load grid";
pub const RANGES: [HistoryRange; 4] = [
    HistoryRange::OneMinute,
    HistoryRange::FiveMinutes,
    HistoryRange::FifteenMinutes,
    HistoryRange::OneHour,
];
pub const RANGE_CHIPS: [&str; 4] = ["1m", "5m", "15m", "1h"];
pub const MAX_SPARK_CORES: usize = 16;
pub const HEAT_CORES: usize = 64;
pub const MAX_SYSTEM_TEMPERATURES: usize = 4;

const CARD_GAP: f64 = spacing::SHEET;
const PAGE_PAD: f64 = spacing::XL;
const USAGE_HEIGHT: f32 = 130.0;
const USAGE_GRID: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
const CORNER_LABEL_SIZE: f32 = 9.0;
const SPARK_HEIGHT: f32 = 16.0;
const SPARK_COLUMN: f32 = 2.0;
const SPARK_GAP: f32 = 1.0;
const CORE_METER: f32 = 4.0;
const HEAT_COLUMNS: usize = 16;
const FACT_COLUMNS: usize = 4;
const CHART_NOW: &str = "now";

pub struct CpuDetail<'a> {
    pub sample: Option<&'a VitalsSample>,
    pub host: Option<&'a HostInfo>,
    pub now_ms: i64,
    pub selected: HistoryRange,
    pub shown: HistoryRange,
    pub total: &'a Series,
    pub system: &'a Series,
    pub cores: &'a Samples,
    pub core_history: &'a [Series],
}

/// The vitals a cpu chart reads, taken tracked from the shared controller.
pub struct CpuReadings {
    pub sample: Option<VitalsSample>,
    pub host: Option<HostInfo>,
    pub live: LiveSeries,
    pub shown: Option<RangeSeries>,
    pub cores: Samples,
    pub core_history: Vec<Series>,
    pub selected: HistoryRange,
}

impl CpuReadings {
    pub fn of(controller: &MonitorController) -> Self {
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
    pub fn detail(&self, now_ms: i64) -> CpuDetail<'_> {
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
            now_ms,
            selected: self.selected,
            shown,
            total,
            system,
            cores: &self.cores,
            core_history: &self.core_history,
        }
    }
}

pub fn span_label(range: HistoryRange) -> &'static str {
    match range {
        HistoryRange::OneMinute => "60s",
        HistoryRange::FiveMinutes => "5m",
        HistoryRange::FifteenMinutes => "15m",
        HistoryRange::OneHour => "1h",
    }
}

pub(super) struct Kit<'a> {
    colors: &'a Palette,
    tone: Tone,
}

impl<'a> Kit<'a> {
    pub(super) fn new(colors: &'a Palette) -> Self {
        Kit {
            colors,
            tone: Tone::load(colors.success, colors.warning, colors.error),
        }
    }

    fn ink(&self, percent: Option<f32>) -> Color {
        percent.map_or(self.colors.fg_faintest, |p| self.tone.color_at(p))
    }

    fn small<S: 'static>(&self, value: String, ink: Color) -> impl View<S> + use<S> {
        text(value).style(inked(&active_theme().type_scale.body_small, ink))
    }

    fn value<S: 'static>(&self, value: String, ink: Color) -> impl View<S> + use<S> {
        text(value).style(inked(&active_theme().type_scale.label_large, ink))
    }
}

pub fn cpu_detail<S: 'static>(
    data: &CpuDetail<'_>,
    on_range: Rc<dyn Fn(HistoryRange)>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let kit = Kit::new(colors);
    let cards: Vec<AnyView<S>> = vec![
        any(range_row::<S>(data.selected, on_range, colors)),
        any(usage_card(data, &kit)),
        any(cores_card(data, &kit)),
        any(system_card(data, &kit)),
    ];
    Padding(
        EdgeInsets::all(PAGE_PAD),
        column()
            .children(cards)
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

pub(super) fn range_row<S: 'static>(
    selected: HistoryRange,
    on_range: Rc<dyn Fn(HistoryRange)>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let selected = RANGES
        .iter()
        .position(|range| *range == selected)
        .unwrap_or(0);
    range_chips::<S>(
        &RANGE_CHIPS,
        selected,
        Rc::new(move |index| on_range(RANGES[index])),
        colors,
    )
}

/// `user`, `system`, `iowait` and `idle`, or nothing when the host reports no user/system split.
pub fn usage_split(sample: &VitalsSample) -> Vec<(&'static str, f32)> {
    let (Some(user), Some(system)) = (sample.cpu_user_percent, sample.cpu_system_percent) else {
        return Vec::new();
    };
    let mut split = vec![("user", user), ("system", system)];
    if let Some(iowait) = sample.cpu_iowait_percent {
        split.push(("iowait", iowait));
    }
    split.push(("idle", (100.0 - sample.cpu_percent).max(0.0)));
    split
}

pub(super) fn legend<S: 'static>(
    sample: &VitalsSample,
    kit: &Kit<'_>,
) -> Option<impl View<S> + use<S>> {
    let colors = kit.colors;
    let entries: Vec<AnyView<S>> = usage_split(sample)
        .into_iter()
        .map(|(name, percent)| {
            let ink = match name {
                "user" => kit.ink(Some(sample.cpu_percent)),
                "system" => colors.cyan,
                "iowait" => colors.fg_muted,
                _ => colors.fg_dim,
            };
            any(row()
                .child(legend_dot(ink))
                .child(kit.small(format!("{name} {}", format::percent(percent)), ink))
                .gap(spacing::TIGHT)
                .cross_axis(CrossAxisAlignment::Center))
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    let mut halves = (Vec::new(), Vec::new());
    for (index, entry) in entries.into_iter().enumerate() {
        if index % 2 == 0 {
            halves.0.push(entry);
        } else {
            halves.1.push(entry);
        }
    }
    let half = |entries: Vec<AnyView<S>>| {
        column()
            .children(entries)
            .gap(spacing::TIGHT)
            .cross_axis(CrossAxisAlignment::Start)
    };
    Some(
        row()
            .child(half(halves.0))
            .child(half(halves.1))
            .gap(spacing::LG)
            .cross_axis(CrossAxisAlignment::Start),
    )
}

/// Total usage over the shown range with the system share drawn over it.
pub(super) fn usage_chart<S: 'static>(
    data: &CpuDetail<'_>,
    kit: &Kit<'_>,
) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let percent = data.sample.map(|s| s.cpu_percent);
    let span = span_label(data.shown);
    let spoken = percent.map_or_else(
        || format!("no reading, last {span}"),
        |p| format!("{} percent, last {span}", format::whole_percent(p)),
    );
    time_series::<S>()
        .series(
            data.total.clone(),
            SeriesStyle::color(colors.success).tone_along_value(kit.tone.clone()),
        )
        .series(data.system.clone(), SeriesStyle::color(colors.cyan))
        .domain(YDomain::percent())
        .style(PlotStyle::Area)
        .grid(USAGE_GRID.to_vec())
        .grid_color(colors.rule)
        .label(Corner::BottomLeft, span)
        .label(Corner::BottomRight, CHART_NOW)
        .label_style(CORNER_LABEL_SIZE, colors.fg_faintest)
        .height(USAGE_HEIGHT)
        .semantics(USAGE_CHART_LABEL)
        .semantic_value(spoken)
}

fn usage_card<S: 'static>(data: &CpuDetail<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let percent = data.sample.map(|s| s.cpu_percent);
    let value = percent.map_or_else(|| NO_READING.to_string(), format::whole_percent);
    let mut top = row()
        .flex(1, reading(&value, "%", kit.ink(percent), colors))
        .cross_axis(CrossAxisAlignment::Start);
    if let Some(legend) = data.sample.and_then(|s| legend(s, kit)) {
        top = top.child(legend);
    }
    let span = span_label(data.shown);
    let chart = usage_chart::<S>(data, kit);
    monitor_card(
        &CardHead {
            title: USAGE_TITLE,
            meta: Some(format!("last {span}")),
            chevron: false,
        },
        column()
            .child(top)
            .child(chart)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

fn core_row<S: 'static>(data: &CpuDetail<'_>, index: usize, kit: &Kit<'_>) -> AnyView<S> {
    let colors = kit.colors;
    let percent = data
        .sample
        .and_then(|s| s.core_percent.get(index).copied())
        .or_else(|| data.cores.get(index));
    let ink = kit.ink(percent);
    let label = kit.small::<S>(index.to_string(), colors.fg_dim);
    let value = kit.small::<S>(
        percent.map_or_else(|| NO_READING.to_string(), format::percent),
        ink,
    );
    let bar = meter(data.cores.slot(index))
        .thickness(CORE_METER)
        .tone(kit.tone.clone())
        .track(colors.raised)
        .semantics(format!("core {index}"));
    let dense = data.cores.len() > MAX_SPARK_CORES;
    if dense {
        return any(row()
            .child(label)
            .flex(1, bar)
            .child(value)
            .gap(spacing::SM)
            .cross_axis(CrossAxisAlignment::Center));
    }
    let history: AnyView<S> = match data.core_history.get(index) {
        Some(series) => any(sparkline(series.clone())
            .style(SparkStyle::Blocks {
                column_width: SPARK_COLUMN,
                gap: SPARK_GAP,
            })
            .tone(kit.tone.clone())
            .size(f32::INFINITY, SPARK_HEIGHT)),
        None => any(SizedBox::<S>(None, Some(f64::from(SPARK_HEIGHT)))),
    };
    any(column()
        .child(
            row()
                .child(label)
                .flex(1, history)
                .child(value)
                .gap(spacing::SM)
                .cross_axis(CrossAxisAlignment::Center),
        )
        .child(bar)
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Stretch))
}

fn cores_card<S: 'static>(data: &CpuDetail<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let count = data.cores.len();
    let body: AnyView<S> = if count == 0 {
        any(kit.value::<S>(NO_READING.to_string(), colors.fg_faintest))
    } else if count >= HEAT_CORES {
        any(heat_cells::<S>(data.cores.clone())
            .columns(HEAT_COLUMNS)
            .tone(kit.tone.clone())
            .empty(colors.raised)
            .semantics(CORE_GRID_LABEL))
    } else {
        let rows: Vec<AnyView<S>> = (0..count)
            .step_by(2)
            .map(|left| {
                let right: AnyView<S> = if left + 1 < count {
                    core_row(data, left + 1, kit)
                } else {
                    any(SizedBox::<S>(None, Some(0.0)))
                };
                any(row()
                    .flex(1, core_row::<S>(data, left, kit))
                    .flex(1, right)
                    .gap(spacing::LG)
                    .cross_axis(CrossAxisAlignment::Start))
            })
            .collect();
        any(column()
            .children(rows)
            .gap(spacing::BASE)
            .cross_axis(CrossAxisAlignment::Stretch))
    };
    monitor_card(
        &CardHead {
            title: CORES_TITLE,
            meta: (count > 0).then(|| count.to_string()),
            chevron: false,
        },
        body,
        colors,
    )
}

/// The facts the host reports, in the card's order; an absent value has no entry.
pub fn system_facts(
    sample: Option<&VitalsSample>,
    host: Option<&HostInfo>,
    now_ms: i64,
) -> Vec<(String, String)> {
    let mut facts = Vec::new();
    if let Some(load) = sample.and_then(|s| s.load) {
        for (key, value) in [
            ("load 1m", load.one),
            ("load 5m", load.five),
            ("load 15m", load.fifteen),
        ] {
            facts.push((key.to_string(), format::load(value)));
        }
    }
    if let Some(tasks) = sample.and_then(|s| s.process_count) {
        facts.push(("tasks".to_string(), tasks.to_string()));
    }
    let temperatures = sample.map_or(&[][..], |s| s.temperatures.as_slice());
    for temperature in temperatures.iter().take(MAX_SYSTEM_TEMPERATURES) {
        let key = if temperature.label.is_empty() {
            "temp".to_string()
        } else {
            temperature.label.clone()
        };
        facts.push((key, format::temperature(temperature.celsius)));
    }
    if let Some(mhz) = sample.and_then(|s| s.cpu_freq_mhz) {
        facts.push(("frequency".to_string(), frequency_label(mhz)));
    }
    if let Some(boot) = host.and_then(|h| h.boot_unix_s) {
        let secs = u64::try_from((now_ms / 1_000).saturating_sub(boot)).unwrap_or(0);
        facts.push((
            "uptime".to_string(),
            uptime_label(Duration::from_secs(secs)),
        ));
    }
    facts
}

fn system_card<S: 'static>(data: &CpuDetail<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let facts = system_facts(data.sample, data.host, data.now_ms);
    let mut body = column()
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    if facts.is_empty() {
        body = body.child(kit.value(NO_READING.to_string(), colors.fg_faintest));
    }
    for (index, chunk) in facts.chunks(FACT_COLUMNS).enumerate() {
        if index > 0 {
            body = body.child(divider(colors.rule));
        }
        let mut line = row().cross_axis(CrossAxisAlignment::Start);
        for (key, value) in chunk {
            line = line.flex(
                1,
                key_value(key, kit.value::<S>(value.clone(), colors.fg), colors),
            );
        }
        for _ in chunk.len()..FACT_COLUMNS {
            line = line.flex(1, SizedBox::<S>(None, Some(0.0)));
        }
        body = body.child(line);
    }
    monitor_card(
        &CardHead {
            title: SYSTEM_TITLE,
            meta: None,
            chevron: false,
        },
        body,
        colors,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::monitor::domain::entities::{LoadAverage, Temperature};

    #[test]
    fn the_split_reads_user_system_iowait_and_idle_only_when_reported() {
        let sample = VitalsSample {
            cpu_percent: 63.0,
            cpu_user_percent: Some(48.0),
            cpu_system_percent: Some(12.0),
            cpu_iowait_percent: Some(3.0),
            ..VitalsSample::default()
        };
        assert_eq!(
            usage_split(&sample),
            [
                ("user", 48.0),
                ("system", 12.0),
                ("iowait", 3.0),
                ("idle", 37.0)
            ]
        );
        let bare = VitalsSample {
            cpu_user_percent: None,
            ..sample
        };
        assert!(usage_split(&bare).is_empty());
    }

    #[test]
    fn the_system_facts_omit_what_the_host_does_not_report() {
        let sample = VitalsSample {
            load: Some(LoadAverage {
                one: 2.41,
                five: 1.18,
                fifteen: 0.92,
            }),
            process_count: Some(214),
            temperatures: (0..6)
                .map(|n| Temperature {
                    label: format!("t{n}"),
                    celsius: 40.0,
                })
                .collect(),
            ..VitalsSample::default()
        };
        let keys: Vec<String> = system_facts(Some(&sample), None, 0)
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        assert_eq!(
            keys,
            [
                "load 1m", "load 5m", "load 15m", "tasks", "t0", "t1", "t2", "t3"
            ]
        );
        assert!(system_facts(Some(&VitalsSample::default()), None, 0).is_empty());
        assert_eq!(span_label(HistoryRange::OneMinute), "60s");
    }
}
