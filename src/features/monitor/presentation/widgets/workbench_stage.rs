//! The workbench stage's monitor: a status row over the cards and the process table (side by side
//! on the Full band, one scrolling column on the Collapsed one), and the page bar's range and pause
//! controls. Page-agnostic: borrowed vitals and rows in, `Rc` callbacks out.

use std::rc::Rc;
use std::time::Duration;

use frust::authoring::text::TextOverflow;
use frust::{
    Align, Alignment, Axis, ButtonStyle, CrossAxisAlignment, EdgeInsets, FlexView, Padding,
    SizedBox, View, WrapAlignment, WrapView, any, button, column, flexible, inflexible, row,
    scroll_view, text, wrap,
};
use frust_glyph::{glyph_search_field, segmented_control};

use crate::features::monitor::domain::entities::{HistoryRange, HostInfo, ProcessSnapshot};
use crate::features::monitor::presentation::controllers::Link;
use crate::features::monitor::presentation::format;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::recency::age_label;
use crate::ui::spacing;

use super::card::{CardHead, key_value, monitor_card, tappable_card};
use super::cpu_detail::{self, CpuDetail, legend, usage_chart};
use super::host_strip::frequency_label;
use super::overview::CPU_CARD_LABEL;
use super::overview::PROCESSES_TITLE;
use super::overview::{
    self, CPU_TITLE, Overview, cores_view, cpu_meta, cpu_top, disks_card, memory_card,
    network_card_laid, processes_meta,
};
use super::process_table::{StageTable, StageTableTaps, stage_table};
use super::processes::FILTER_PLACEHOLDER;

/// The back row's title while the cpu detail is on the stage.
pub const STAGE_CPU_TITLE: &str = "monitor \u{b7} cpu";
pub const BACK_BUTTON: &str = "Back";
pub const PAUSE_BUTTON: &str = "pause";
pub const RESUME_BUTTON: &str = "resume";
pub const TASKS_KEY: &str = "tasks";
/// The page bar's range control: the live minute and the five-minute history.
pub const STAGE_RANGES: [HistoryRange; 2] = [HistoryRange::OneMinute, HistoryRange::FiveMinutes];
pub const STAGE_RANGE_LABELS: [&str; 2] = ["60s", "5m"];

const STATUS_HEIGHT: f64 = 32.0;
const BACK_ROW_HEIGHT: f64 = 44.0;
const PAGE_PAD: f64 = spacing::XXL;
const CARD_GAP: f64 = spacing::SHEET;
const COLLAPSED_TABLE_HEIGHT: f64 = 520.0;
const SEPARATOR: &str = " \u{b7} ";

/// What the status row reads.
pub struct StageStatus<'a> {
    pub link: Link,
    pub host: Option<&'a HostInfo>,
    pub clock_ms: i64,
    pub interval_ms: u32,
    pub paused: bool,
    /// The cpu detail is on the stage: the row is its back row, with a leading Back and title.
    pub cpu: bool,
    /// The Full band's wider page inset.
    pub full: bool,
}

/// What the page bar's controls read.
pub struct StageControls {
    pub paused: bool,
    pub range: HistoryRange,
}

pub struct ControlTaps {
    pub on_range: Rc<dyn Fn(HistoryRange)>,
    pub on_pause: Rc<dyn Fn()>,
}

/// What the cards and the table read.
pub struct StageBody<'a> {
    pub overview: Overview<'a>,
    pub cpu: CpuDetail<'a>,
    pub table: StageTable<'a>,
    /// The Full band lays the cards beside the table; the Collapsed one stacks them.
    pub full: bool,
    /// The cpu card's tap, which opens the cpu detail over the stage.
    pub on_cpu: Rc<dyn Fn()>,
}

/// `live · 3s`, `paused`, or the stale line with its age.
pub fn link_label(link: Link, paused: bool, interval_ms: u32, clock_ms: i64) -> String {
    match link {
        Link::Stale { since_unix_ms } => {
            let waited = u64::try_from(clock_ms.saturating_sub(since_unix_ms)).unwrap_or(0);
            format!(
                "reconnecting{SEPARATOR}last sample {}",
                age_label(Duration::from_millis(waited))
            )
        }
        _ if paused => "paused".to_string(),
        _ => format!("live{SEPARATOR}{}s", interval_ms / 1_000),
    }
}

/// `N CORES · T°C · F GHz`, each part dropped when the host does not report it.
pub fn stage_cpu_meta(
    sample: Option<&crate::features::monitor::domain::entities::VitalsSample>,
    host: Option<&HostInfo>,
) -> Option<String> {
    let mut meta = cpu_meta(sample, host);
    if let Some(mhz) = sample.and_then(|s| s.cpu_freq_mhz) {
        let frequency = frequency_label(mhz);
        meta = Some(match meta {
            Some(meta) => format!("{meta}{SEPARATOR}{frequency}"),
            None => frequency,
        });
    }
    meta
}

/// `312 · 2 running`, from the sample's task counts.
pub fn tasks_line(total: u32, running: u32) -> String {
    format!("{total}{SEPARATOR}{running} running")
}

/// The page body's first row: the host line and the stream's state.
pub fn stage_status<S: 'static>(
    data: &StageStatus<'_>,
    on_back: Rc<dyn Fn()>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let mut line = row()
        .gap(spacing::LG)
        .cross_axis(CrossAxisAlignment::Center);
    if data.cpu {
        line = line
            .child(
                button(BACK_BUTTON, move |_: &mut S| on_back())
                    .style(ButtonStyle::Secondary)
                    .small(),
            )
            .child(text(STAGE_CPU_TITLE).style(inked(&theme.type_scale.label_large, colors.amber)));
    }
    let identity = data
        .host
        .map(|host| format::host_line(host, data.clock_ms))
        .unwrap_or_default();
    let ink = match data.link {
        Link::Stale { .. } => colors.warning,
        _ if data.paused => colors.fg_faintest,
        _ => colors.success,
    };
    let line = line
        .flex(
            1,
            text(identity)
                .style(inked(&theme.type_scale.body_small, colors.fg_dim))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(
            text(link_label(
                data.link,
                data.paused,
                data.interval_ms,
                data.clock_ms,
            ))
            .style(inked(&theme.type_scale.body_small, ink)),
        );
    let height = if data.cpu {
        BACK_ROW_HEIGHT
    } else {
        STATUS_HEIGHT
    };
    let pad = if data.full { PAGE_PAD } else { spacing::XL };
    SizedBox::<S>(None, Some(height)).child(Padding(
        EdgeInsets::symmetric(pad, 0.0),
        Align(Alignment::CENTER, line),
    ))
}

/// The range choice and Pause / Resume.
pub fn stage_controls<S: 'static>(
    data: &StageControls,
    taps: &ControlTaps,
) -> impl View<S> + use<S> {
    let selected = STAGE_RANGES
        .iter()
        .position(|range| *range == data.range)
        .unwrap_or(0);
    let on_range = Rc::clone(&taps.on_range);
    let ranges = segmented_control(
        STAGE_RANGE_LABELS.iter().map(ToString::to_string).collect(),
        selected,
        move |_: &mut S, index| on_range(STAGE_RANGES[index]),
    );
    let on_pause = Rc::clone(&taps.on_pause);
    let toggle = if data.paused {
        RESUME_BUTTON
    } else {
        PAUSE_BUTTON
    };
    row()
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Center)
        .child(ranges)
        .child(
            button(toggle, move |_: &mut S| on_pause())
                .style(ButtonStyle::Secondary)
                .small(),
        )
}

/// The overview's reading, load and tasks, then the chart and the per-core bars.
fn cpu_card<S: 'static>(data: &StageBody<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let on_cpu = Rc::clone(&data.on_cpu);
    let (kit, detail) = (overview::Kit::new(colors), cpu_detail::Kit::new(colors));
    let sample = data.overview.sample;
    let mut top = cpu_top::<S>(sample, &kit);
    if let Some((total, running)) = sample.and_then(|s| s.process_count.zip(s.running_count)) {
        top = top.child(key_value(
            TASKS_KEY,
            text(tasks_line(total, running))
                .style(inked(&active_theme().type_scale.label_large, colors.fg)),
            colors,
        ));
    }
    // Space-between keeps the legend trailing while it fits and wraps it under a narrow card.
    let head = wrap::<S>()
        .spacing(spacing::XL)
        .run_spacing(spacing::MD)
        .alignment(WrapAlignment::SpaceBetween)
        .child(top)
        .when_some(
            data.cpu.sample.and_then(|s| legend::<S>(s, &detail)),
            WrapView::child,
        );
    let body = column()
        .child(head)
        .child(usage_chart::<S>(&data.cpu, &detail))
        .child(cores_view::<S>(data.overview.cores, &kit))
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    let card = monitor_card(
        &CardHead {
            title: CPU_TITLE,
            meta: stage_cpu_meta(sample, data.overview.host),
            chevron: true,
        },
        body,
        colors,
    );
    tappable_card(card, CPU_CARD_LABEL, on_cpu)
}

fn process_card<S: 'static>(
    data: &StageBody<'_>,
    taps: &StageTableTaps,
    height: Option<f64>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let on_filter = Rc::clone(&taps.on_filter);
    let field = glyph_search_field(data.table.filter.to_string(), move |_: &mut S, typed| {
        on_filter(typed)
    })
    .placeholder(FILTER_PLACEHOLDER)
    .clearable(true);
    let snapshot: Option<&ProcessSnapshot> = data.table.snapshot;
    let body = SizedBox::<S>(None, Some(height.unwrap_or(f64::INFINITY))).child(
        FlexView::new(
            Axis::Vertical,
            vec![
                inflexible(any(field)),
                flexible(1, any(stage_table::<S>(&data.table, taps))),
            ],
        )
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch),
    );
    monitor_card(
        &CardHead {
            title: PROCESSES_TITLE,
            meta: processes_meta(snapshot, data.overview.sample),
            chevron: false,
        },
        body,
        colors,
    )
}

/// The cards and the table; the status row is [`stage_status`], above.
pub fn stage_body<S: 'static>(
    data: &StageBody<'_>,
    taps: &StageTableTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let kit = overview::Kit::new(colors);
    if data.full {
        let pair = row()
            .flex(1, memory_card(&data.overview, &kit))
            .flex(1, disks_card(&data.overview, &kit))
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Start);
        let left = column()
            .child(cpu_card::<S>(data, colors))
            .child(pair)
            .child(network_card_laid(&data.overview, &kit, true))
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch);
        return any(Padding(
            below_status(PAGE_PAD),
            row()
                .flex(1, scroll_view(left))
                .flex(1, process_card::<S>(data, taps, None, colors))
                .gap(CARD_GAP)
                .cross_axis(CrossAxisAlignment::Stretch),
        ));
    }
    any(scroll_view(Padding(
        below_status(spacing::XL),
        column()
            .child(cpu_card::<S>(data, colors))
            .child(memory_card(&data.overview, &kit))
            .child(disks_card(&data.overview, &kit))
            .child(network_card_laid(&data.overview, &kit, false))
            .child(process_card::<S>(
                data,
                taps,
                Some(COLLAPSED_TABLE_HEIGHT),
                colors,
            ))
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    )))
}

/// The page inset under the status row, which already stands clear of the bar.
fn below_status(pad: f64) -> EdgeInsets {
    EdgeInsets {
        left: pad,
        top: spacing::SM,
        right: pad,
        bottom: pad,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_reads_live_paused_or_stale() {
        assert_eq!(link_label(Link::Live, false, 3_000, 0), "live \u{b7} 3s");
        assert_eq!(link_label(Link::Live, true, 3_000, 0), "paused");
        let stale = Link::Stale { since_unix_ms: 0 };
        assert!(link_label(stale, false, 3_000, 5 * 60_000).starts_with("reconnecting \u{b7}"));
    }

    #[test]
    fn tasks_read_total_and_running() {
        assert_eq!(tasks_line(312, 2), "312 \u{b7} 2 running");
    }
}
