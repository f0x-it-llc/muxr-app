//! The workbench stage's monitor chrome: the status row, the process table page, and the page
//! bar's range and pause controls. Page-agnostic: borrowed vitals and rows in, `Rc` callbacks out.

use std::rc::Rc;
use std::time::Duration;

use frust::authoring::text::TextOverflow;
use frust::{
    Align, Alignment, Axis, CrossAxisAlignment, EdgeInsets, FlexView, Padding, SizedBox, View, any,
    flexible, inflexible, row, text,
};
use frust_glyph::{glyph_search_field, segmented_control};

use crate::features::monitor::domain::entities::{HistoryRange, HostInfo, VitalsSample};
use crate::features::monitor::presentation::controllers::Link;
use crate::features::monitor::presentation::format;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::recency::age_label;
use crate::ui::spacing;

use super::card::{CardHead, monitor_card};
use super::overview::{PROCESSES_TITLE, processes_meta};
use super::process_sheet::{Face, face_button};
use super::process_table::{StageTable, StageTableTaps, stage_table};
use super::processes::FILTER_PLACEHOLDER;

/// The back row's title while the cpu detail is on the stage.
pub const STAGE_CPU_TITLE: &str = "monitor \u{b7} cpu";
/// The back row's title while the memory detail is on the stage.
pub const STAGE_MEMORY_TITLE: &str = "monitor \u{b7} memory";
/// The back row's title while the disks detail is on the stage.
pub const STAGE_DISKS_TITLE: &str = "monitor \u{b7} disks";
/// The back row's title while the network detail is on the stage.
pub const STAGE_NETWORK_TITLE: &str = "monitor \u{b7} network";
/// The back row's title while the process table is on the stage.
pub const STAGE_PROCESSES_TITLE: &str = "monitor \u{b7} processes";
pub const BACK_BUTTON: &str = "Back";
pub const PAUSE_BUTTON: &str = "pause";
pub const RESUME_BUTTON: &str = "resume";
/// The page bar's range control: the live minute and the five-minute history.
pub const STAGE_RANGES: [HistoryRange; 2] = [HistoryRange::OneMinute, HistoryRange::FiveMinutes];
pub const STAGE_RANGE_LABELS: [&str; 2] = ["60s", "5m"];

const STATUS_HEIGHT: f64 = 32.0;
const BACK_ROW_HEIGHT: f64 = 44.0;
const PAGE_PAD: f64 = spacing::XXL;
const SEPARATOR: &str = " \u{b7} ";

/// What the status row reads.
pub struct StageStatus<'a> {
    pub link: Link,
    pub host: Option<&'a HostInfo>,
    pub clock_ms: i64,
    pub interval_ms: u32,
    pub paused: bool,
    /// A detail page is on the stage: the row is its back row, with a leading Back and this title.
    pub back: Option<&'static str>,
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
    if let Some(title) = data.back {
        let back = face_button::<S>(
            BACK_BUTTON,
            small_face(colors),
            move |_: &mut S| on_back(),
            colors,
        );
        line = line
            .child(back)
            .child(text(title).style(inked(&theme.type_scale.label_large, colors.amber)));
    }
    let identity = data.host.map(format::host_identity).unwrap_or_default();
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
    let height = if data.back.is_some() {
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

fn small_face(colors: &Palette) -> Face {
    Face {
        ink: colors.fg,
        disabled: false,
        height: None,
    }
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
    let colors = Palette::from_theme(&active_theme());
    let pause = face_button::<S>(
        toggle,
        small_face(&colors),
        move |_: &mut S| on_pause(),
        &colors,
    );
    row()
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Center)
        .child(ranges)
        .child(pause)
}

/// The process table with its filter, filling the stage under the status row.
pub fn stage_processes<S: 'static>(
    data: &StageTable<'_>,
    taps: &StageTableTaps,
    sample: Option<&VitalsSample>,
    full: bool,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let on_filter = Rc::clone(&taps.on_filter);
    let field = glyph_search_field(data.filter.to_string(), move |_: &mut S, typed| {
        on_filter(typed)
    })
    .placeholder(FILTER_PLACEHOLDER)
    .clearable(true);
    let body = SizedBox::<S>(None, Some(f64::INFINITY)).child(
        FlexView::new(
            Axis::Vertical,
            vec![
                inflexible(any(field)),
                flexible(1, any(stage_table::<S>(data, taps))),
            ],
        )
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch),
    );
    let pad = if full { PAGE_PAD } else { spacing::XL };
    Padding(
        below_status(pad),
        monitor_card(
            &CardHead {
                title: PROCESSES_TITLE,
                meta: processes_meta(data.snapshot, sample),
                chevron: false,
            },
            body,
            colors,
        ),
    )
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
}
