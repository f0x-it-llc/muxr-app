//! The processes route's body: the filter field, the sort chips and the column header over the
//! scrolling process lines. Page-agnostic: a snapshot and the query in, `Rc` callbacks out.

use std::rc::Rc;

use frust::{
    AnyView, Axis, CrossAxisAlignment, EdgeInsets, FlexView, GestureDetector, Padding, View, any,
    column, divider, flexible, inflexible, scroll_view, semantics, text, text_input,
};
use frust_charts::Tone;

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSnapshot, ProcessSort};
use crate::features::monitor::presentation::format::NO_READING;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::process_row::{process_header, process_row};
use super::range_chips::range_chips;

pub const FILTER_PLACEHOLDER: &str = "filter by name, user or pid";
pub const NO_MATCHES: &str = "No matching processes";
pub const SORTS: [ProcessSort; 4] = [
    ProcessSort::Cpu,
    ProcessSort::Memory,
    ProcessSort::Pid,
    ProcessSort::Name,
];
pub const DESCENDING: &str = "\u{25be}";
pub const ASCENDING: &str = "\u{25b4}";

const PAGE_PAD: f64 = spacing::XL;
const HEAD_GAP: f64 = spacing::MD;
const ROW_PAD: f64 = spacing::MD;
const SEPARATOR: &str = " \u{b7} ";

pub struct ProcessList<'a> {
    pub snapshot: Option<&'a ProcessSnapshot>,
    pub filter: &'a str,
    pub sort: ProcessSort,
    pub reverse: bool,
}

pub struct ProcessTaps {
    pub on_filter: Rc<dyn Fn(String)>,
    pub on_sort: Rc<dyn Fn(ProcessSort)>,
    pub on_open: Rc<dyn Fn(&ProcessRow)>,
}

pub fn sort_name(sort: ProcessSort) -> &'static str {
    match sort {
        ProcessSort::Cpu => "cpu",
        ProcessSort::Memory => "memory",
        ProcessSort::Pid => "pid",
        ProcessSort::Name => "name",
    }
}

/// Cpu and memory run largest first, pid and name ascending; `reverse` flips either.
pub fn sort_marker(sort: ProcessSort, reverse: bool) -> &'static str {
    let largest_first = matches!(sort, ProcessSort::Cpu | ProcessSort::Memory);
    if largest_first != reverse {
        DESCENDING
    } else {
        ASCENDING
    }
}

pub fn sort_chip(sort: ProcessSort, active: ProcessSort, reverse: bool) -> String {
    if sort == active {
        format!("{} {}", sort_name(sort), sort_marker(sort, reverse))
    } else {
        sort_name(sort).to_string()
    }
}

pub fn processes_identity(snapshot: Option<&ProcessSnapshot>) -> Option<String> {
    snapshot.map(|s| format!("{} processes{SEPARATOR}{} running", s.total, s.running))
}

pub fn row_label(row: &ProcessRow) -> String {
    format!("{}, cpu {:.1}%", row.name, row.cpu_percent)
}

pub fn processes_view<S: 'static>(
    data: &ProcessList<'_>,
    taps: &ProcessTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let labels: Vec<String> = SORTS
        .iter()
        .map(|sort| sort_chip(*sort, data.sort, data.reverse))
        .collect();
    let shown: Vec<&str> = labels.iter().map(String::as_str).collect();
    let selected = SORTS.iter().position(|s| *s == data.sort).unwrap_or(0);
    let on_sort = Rc::clone(&taps.on_sort);
    let chips = range_chips::<S>(
        &shown,
        selected,
        Rc::new(move |index| on_sort(SORTS[index])),
        colors,
    );
    let on_filter = Rc::clone(&taps.on_filter);
    let field = text_input(data.filter.to_string(), move |_: &mut S, typed: String| {
        on_filter(typed)
    })
    .placeholder(FILTER_PLACEHOLDER)
    .submit_on_enter(false);
    let head = Padding(
        EdgeInsets {
            left: PAGE_PAD,
            top: PAGE_PAD,
            right: PAGE_PAD,
            bottom: HEAD_GAP,
        },
        column()
            .child(field)
            .child(chips)
            .child(process_header(
                data.sort,
                Some(sort_marker(data.sort, data.reverse)),
                colors,
            ))
            .gap(HEAD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    );
    let list = Padding(
        EdgeInsets::symmetric(PAGE_PAD, 0.0),
        lines::<S>(data, taps, colors),
    );
    FlexView::new(
        Axis::Vertical,
        vec![
            inflexible(head),
            inflexible(divider(colors.rule)),
            flexible(1, scroll_view(list)),
        ],
    )
    .cross_axis(CrossAxisAlignment::Stretch)
}

/// The listed rows, or the line shown instead: no snapshot yet, or none matching.
pub(super) fn listed_rows<'a, S: 'static>(
    snapshot: Option<&'a ProcessSnapshot>,
    colors: &Palette,
) -> Result<&'a [ProcessRow], AnyView<S>> {
    let line = match snapshot {
        Some(snapshot) if !snapshot.rows.is_empty() => return Ok(&snapshot.rows),
        Some(_) => NO_MATCHES,
        None => NO_READING,
    };
    Err(any(Padding(
        EdgeInsets::symmetric(0.0, PAGE_PAD),
        text(line.to_string()).style(inked(&active_theme().type_scale.body_small, colors.fg_dim)),
    )))
}

fn lines<S: 'static>(data: &ProcessList<'_>, taps: &ProcessTaps, colors: &Palette) -> AnyView<S> {
    let rows = match listed_rows(data.snapshot, colors) {
        Ok(rows) => rows,
        Err(notice) => return notice,
    };
    let tone = Tone::load(colors.success, colors.warning, colors.error);
    let mut body = column().cross_axis(CrossAxisAlignment::Stretch);
    for process in rows {
        body = body
            .child(line(process, taps, &tone, colors))
            .child(divider(colors.rule));
    }
    any(body)
}

fn line<S: 'static>(
    process: &ProcessRow,
    taps: &ProcessTaps,
    tone: &Tone,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let on_open = Rc::clone(&taps.on_open);
    let picked = process.clone();
    semantics(
        GestureDetector(Padding(
            EdgeInsets::symmetric(0.0, ROW_PAD),
            process_row(process, tone, colors),
        ))
        .on_tap(move |_: &mut S| on_open(&picked)),
    )
    .label(row_label(process))
    .button()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_active_chip_carries_its_direction() {
        assert_eq!(
            sort_chip(ProcessSort::Cpu, ProcessSort::Cpu, false),
            "cpu \u{25be}"
        );
        assert_eq!(
            sort_chip(ProcessSort::Cpu, ProcessSort::Cpu, true),
            "cpu \u{25b4}"
        );
        assert_eq!(
            sort_chip(ProcessSort::Name, ProcessSort::Name, false),
            "name \u{25b4}"
        );
        assert_eq!(
            sort_chip(ProcessSort::Pid, ProcessSort::Pid, true),
            "pid \u{25be}"
        );
        assert_eq!(
            sort_chip(ProcessSort::Memory, ProcessSort::Cpu, false),
            "memory"
        );
    }

    #[test]
    fn the_strip_counts_and_the_row_label_name_the_process() {
        let snapshot = ProcessSnapshot {
            total: 214,
            running: 3,
            ..ProcessSnapshot::default()
        };
        assert_eq!(
            processes_identity(Some(&snapshot)).as_deref(),
            Some("214 processes \u{b7} 3 running")
        );
        assert_eq!(processes_identity(None), None);
        let row = ProcessRow {
            name: "cargo".to_string(),
            cpu_percent: 61.44,
            ..ProcessRow::default()
        };
        assert_eq!(row_label(&row), "cargo, cpu 61.4%");
    }
}
