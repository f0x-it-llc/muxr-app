//! The memory route's cards: the range chips, what is used now with its stacked bar and history,
//! then swap and the largest process. Page-agnostic: vitals and chart handles in, callbacks out.

use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::{
    AnyView, ConstrainedBox, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, any, column,
    divider, icon, icons, row, text, wrap,
};
use frust_charts::{
    Corner, PlotStyle, Samples, Segment, Series, SeriesStyle, YDomain, meter_segments, time_series,
};

use crate::features::monitor::domain::entities::{
    HistoryRange, ProcessRow, SeriesKind, VitalsHistory, VitalsSample,
};
use crate::features::monitor::presentation::controllers::{
    METER_MEMORY_CACHE, METER_MEMORY_USED, live_capacity, resample,
};
use crate::features::monitor::presentation::format::{self, LoadTone, NO_READING};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::card::{CardHead, legend_dot, monitor_card, reading, tappable_card};
use super::cpu_detail::{USAGE_TITLE, range_row, span_label};

pub const MEMORY_BAR_LABEL: &str = "memory use";
pub const MEMORY_CHART_LABEL: &str = "memory history";
pub const MEMORY_FACTS_TITLE: &str = "details";
pub const SWAP_ROW: &str = "Swap";
pub const LARGEST_ROW: &str = "Largest";
pub const NO_SWAP: &str = "none";

const CARD_GAP: f64 = spacing::SHEET;
const PAGE_PAD: f64 = spacing::XL;
const BAR_THICKNESS: f32 = 10.0;
const CACHE_ALPHA: f32 = 0.45;
const CHART_HEIGHT: f32 = 130.0;
const CHART_GRID: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
const CORNER_LABEL_SIZE: f32 = 9.0;
const CHART_NOW: &str = "now";
const FACT_HEIGHT: f64 = 44.0;
const FACT_VALUE_WIDTH: f64 = 220.0;
const CHEVRON: f64 = 12.0;

/// The live minute of memory used, in percent: the server's last minute once it answers, then one
/// slot per sample with the missed ones left as gaps.
#[derive(Default)]
pub struct MemoryTrail {
    series: Option<Series>,
    last_ms: i64,
}

impl MemoryTrail {
    /// True when the trail started over and wants the server's minute in front of it.
    pub fn follow(&mut self, sample: Option<&VitalsSample>, interval_ms: u32) -> bool {
        let Some(sample) = sample else {
            self.series = None;
            return false;
        };
        let capacity = live_capacity(interval_ms);
        let kept = self
            .series
            .as_ref()
            .filter(|series| series.capacity() == capacity && sample.unix_ms >= self.last_ms)
            .cloned();
        let fresh = kept.is_none();
        if !fresh && sample.unix_ms == self.last_ms {
            return false;
        }
        let series = kept.unwrap_or_else(|| Series::new(capacity));
        if !fresh {
            let spans =
                sample.unix_ms.saturating_sub(self.last_ms) as f64 / f64::from(interval_ms.max(1));
            let missed = (spans.round() as usize).saturating_sub(1).min(capacity);
            for _ in 0..missed {
                series.push_gap();
            }
        }
        series.push_slot(format::fraction_percent(
            sample.memory.used,
            sample.memory.total,
        ));
        self.series = Some(series);
        self.last_ms = sample.unix_ms;
        fresh
    }

    pub fn series(&self) -> Option<&Series> {
        self.series.as_ref()
    }
}

fn percents(values: impl IntoIterator<Item = Option<f32>>) -> impl Iterator<Item = Option<f32>> {
    values
        .into_iter()
        .map(|value| value.map(|fraction| fraction * 100.0))
}

/// Puts the server's minute in front of what `series` already holds.
pub fn seed_trail(series: &Series, history: &VitalsHistory, interval_ms: u32) {
    let Some(past) = history.series(SeriesKind::MemoryUsedFraction) else {
        return;
    };
    let past = resample(past, history.step_ms, interval_ms, series.capacity());
    let mut values: Vec<Option<f32>> = percents(past).collect();
    series.with_slots(|live| values.extend(live.iter()));
    series.replace(values);
}

/// A fetched range as a percent series of its own slot count.
pub fn memory_range_series(history: &VitalsHistory) -> Option<Series> {
    let past = history.series(SeriesKind::MemoryUsedFraction)?;
    let series = Series::new(past.len().max(1));
    series.replace(percents(past.iter().copied()));
    Some(series)
}

/// The process holding the most memory among `rows`; none while no row reports any.
pub fn largest_process(rows: &[ProcessRow]) -> Option<&ProcessRow> {
    rows.iter()
        .filter(|row| row.memory_bytes.is_some())
        .max_by_key(|row| row.memory_bytes)
}

pub struct MemoryDetail<'a> {
    pub sample: Option<&'a VitalsSample>,
    pub selected: HistoryRange,
    pub shown: HistoryRange,
    pub used: Option<&'a Series>,
    /// The controller's meter slots, read for the stacked bar.
    pub meters: &'a Samples,
    pub largest: Option<&'a ProcessRow>,
}

pub struct MemoryTaps {
    pub on_range: Rc<dyn Fn(HistoryRange)>,
    pub on_open: Rc<dyn Fn(&ProcessRow)>,
}

pub fn memory_detail<S: 'static>(
    data: &MemoryDetail<'_>,
    taps: &MemoryTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let cards: Vec<AnyView<S>> = vec![
        any(range_row::<S>(
            data.selected,
            Rc::clone(&taps.on_range),
            colors,
        )),
        any(usage_card::<S>(data, colors)),
        any(facts_card::<S>(data, taps, colors)),
    ];
    Padding(
        EdgeInsets::all(PAGE_PAD),
        column()
            .children(cards)
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

fn usage_card<S: 'static>(data: &MemoryDetail<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let memory = data.sample.map(|s| s.memory);
    let percent = memory.and_then(|m| format::fraction_percent(m.used, m.total));
    let (value, unit) = memory.map_or_else(
        || (NO_READING.to_string(), String::new()),
        |m| {
            let (value, unit) = format::bytes_parts(m.used);
            (value, format!("{unit} used"))
        },
    );
    let ink = match percent.map(format::load_tone) {
        Some(LoadTone::Critical) => colors.error,
        _ => colors.fg,
    };
    let top = row()
        .flex(1, reading(&value, &unit, ink, colors))
        .child(
            text(percent.map_or_else(|| NO_READING.to_string(), format::percent))
                .style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        )
        .cross_axis(CrossAxisAlignment::Center);
    let cache_ink = colors.cyan.with_alpha(CACHE_ALPHA);
    let bar = meter_segments([
        Segment::new(data.meters.slot(METER_MEMORY_USED), colors.cyan),
        Segment::new(data.meters.slot(METER_MEMORY_CACHE), cache_ink),
    ])
    .thickness(BAR_THICKNESS)
    .track(colors.raised)
    .semantics(MEMORY_BAR_LABEL);
    let part = |name: &str, bytes: Option<u64>| {
        let value = bytes.map_or_else(|| NO_READING.to_string(), format::bytes);
        text(format!("{name} {value}")).style(inked(&theme.type_scale.body_small, colors.fg_muted))
    };
    let keyed = |dot, label| {
        row::<S>()
            .child(legend_dot(dot))
            .child(label)
            .gap(spacing::TIGHT)
            .cross_axis(CrossAxisAlignment::Center)
    };
    let legend = wrap::<S>()
        .spacing(spacing::LG)
        .child(keyed(colors.cyan, part("used", memory.map(|m| m.used))))
        .child(keyed(cache_ink, part("cache", memory.map(|m| m.cache))))
        .child(part("free", memory.map(|m| m.free)));
    let span = span_label(data.shown);
    let chart: AnyView<S> = match data.used {
        Some(series) => any(time_series::<S>()
            .series(series.clone(), SeriesStyle::color(colors.cyan))
            .domain(YDomain::percent())
            .style(PlotStyle::Area)
            .grid(CHART_GRID.to_vec())
            .grid_color(colors.rule)
            .label(Corner::BottomLeft, span)
            .label(Corner::BottomRight, CHART_NOW)
            .label_style(CORNER_LABEL_SIZE, colors.fg_faintest)
            .height(CHART_HEIGHT)
            .semantics(MEMORY_CHART_LABEL)
            .semantic_value(percent.map_or_else(
                || format!("no reading, last {span}"),
                |p| format!("{} percent, last {span}", format::whole_percent(p)),
            ))),
        None => any(SizedBox::<S>(None, Some(f64::from(CHART_HEIGHT)))),
    };
    monitor_card(
        &CardHead {
            title: USAGE_TITLE,
            meta: Some(format!("last {span}")),
            chevron: false,
        },
        column()
            .child(top)
            .child(bar)
            .child(legend)
            .child(chart)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

/// A label with its value at the trailing edge, and a chevron when the row opens something.
pub(super) fn fact_row<S: 'static>(
    key: &str,
    value: String,
    opens: bool,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let mut line = row()
        .flex(
            1,
            text(key.to_string()).style(inked(&theme.type_scale.label_large, colors.fg)),
        )
        .child(
            ConstrainedBox().max_width(FACT_VALUE_WIDTH).child(
                text(value)
                    .style(inked(&theme.type_scale.label_large, colors.fg_muted))
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            ),
        )
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);
    if opens {
        line = line.child(
            icon(icons::CHEVRON_RIGHT)
                .size(CHEVRON)
                .color(colors.fg_dim),
        );
    }
    SizedBox::<S>(None, Some(FACT_HEIGHT)).child(line)
}

fn facts_card<S: 'static>(
    data: &MemoryDetail<'_>,
    taps: &MemoryTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let swap = data.sample.map_or_else(
        || NO_READING.to_string(),
        |s| {
            if s.swap_total_bytes == 0 {
                NO_SWAP.to_string()
            } else {
                format::used_of_total(s.swap_used_bytes, s.swap_total_bytes)
            }
        },
    );
    let mut body: Vec<AnyView<S>> = vec![any(fact_row::<S>(SWAP_ROW, swap, false, colors))];
    if let Some(process) = data.largest {
        let value = format!(
            "{} \u{b7} {}",
            process.name,
            process
                .memory_bytes
                .map_or_else(|| NO_READING.to_string(), format::bytes)
        );
        let label = largest_label(process);
        let (on_open, picked) = (Rc::clone(&taps.on_open), process.clone());
        body.push(any(divider(colors.rule)));
        body.push(any(tappable_card(
            fact_row::<S>(LARGEST_ROW, value, true, colors),
            &label,
            Rc::new(move || on_open(&picked)),
        )));
    }
    monitor_card(
        &CardHead {
            title: MEMORY_FACTS_TITLE,
            meta: None,
            chevron: false,
        },
        column()
            .children(body)
            .cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

/// The largest row's spoken name.
pub fn largest_label(process: &ProcessRow) -> String {
    format!("open {}", process.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::monitor::domain::entities::Memory;

    fn sample(unix_ms: i64, used: u64) -> VitalsSample {
        VitalsSample {
            unix_ms,
            memory: Memory {
                total: 100,
                used,
                ..Memory::default()
            },
            ..VitalsSample::default()
        }
    }

    fn slots(trail: &MemoryTrail) -> Vec<Option<f32>> {
        trail
            .series()
            .map(|series| series.with_slots(|slots| slots.iter().collect()))
            .unwrap_or_default()
    }

    #[test]
    fn the_trail_keeps_one_slot_per_sample_gaps_the_missed_ones_and_starts_over() {
        let mut trail = MemoryTrail::default();
        assert!(trail.follow(Some(&sample(3_000, 10)), 3_000));
        assert!(!trail.follow(Some(&sample(3_000, 10)), 3_000));
        assert!(!trail.follow(Some(&sample(12_000, 20)), 3_000));
        assert_eq!(slots(&trail), [Some(10.0), None, None, Some(20.0)]);
        assert!(trail.follow(Some(&sample(15_000, 30)), 5_000));
        assert_eq!(slots(&trail), [Some(30.0)]);
        assert!(!trail.follow(None, 5_000));
        assert!(trail.series().is_none());
    }

    #[test]
    fn the_seed_goes_in_front_of_the_live_slots_in_percent() {
        let mut trail = MemoryTrail::default();
        trail.follow(Some(&sample(0, 50)), 3_000);
        let series = trail.series().expect("a trail");
        let history = VitalsHistory {
            step_ms: 3_000,
            series: vec![(SeriesKind::MemoryUsedFraction, vec![Some(0.25); 20])],
            ..VitalsHistory::default()
        };
        seed_trail(series, &history, 3_000);
        let seeded = slots(&trail);
        assert_eq!(seeded.len(), series.capacity());
        assert_eq!(seeded[seeded.len() - 2..], [Some(25.0), Some(50.0)]);
    }

    #[test]
    fn the_largest_process_skips_rows_without_memory() {
        let row = |pid, memory_bytes| ProcessRow {
            pid,
            memory_bytes,
            ..ProcessRow::default()
        };
        let rows = [row(1, Some(5)), row(2, None), row(3, Some(9))];
        assert_eq!(largest_process(&rows).map(|row| row.pid), Some(3));
        assert!(largest_process(&rows[1..2]).is_none());
    }
}
