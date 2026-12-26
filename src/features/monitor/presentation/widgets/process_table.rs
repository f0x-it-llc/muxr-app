//! The dashboard's processes card: the filter field, the sortable column header over the scrolling
//! rows, and the action bar a selected row raises. Page-agnostic: rows in, `Rc` callbacks out.

use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::{
    Align, Alignment, AnyView, Axis, ButtonStyle, Color, CrossAxisAlignment, EdgeInsets, FlexView,
    GestureDetector, Padding, SizedBox, View, any, button, column, container, divider, flexible,
    inflexible, row, scroll_view, semantics, text, text_input,
};
use frust_charts::Tone;
use frust_glyph::{
    GlyphTableView, TableAlign, TableCell, TableSort, TableWidth, glyph_table, table_column,
    table_text,
};

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSignal, ProcessSort};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::skeleton::skeleton_rows;
use crate::ui::spacing;

use super::card::{CardHead, monitor_card};
use super::overview::{PROCESSES_TITLE, TABLET_ROWS};
use super::process_row::{
    CPU_COLUMN, CPU_HEADING, MEM_COLUMN, MEM_HEADING, PROCESS_HEADING, cpu_cell, heading,
    memory_cell, name_cell, process_memory, right,
};
use super::process_sheet::{SIGNALS, signal_button};
use super::processes::{
    DESCENDING, FILTER_PLACEHOLDER, NO_MATCHES, ProcessList, ProcessTaps, listed_rows, row_label,
    sort_marker,
};

pub const PID_HEADING: &str = "PID";
pub const USER_HEADING: &str = "USER";
pub const DETAILS: &str = "Details";
pub const SELECTED: &str = "selected";

const PID_COLUMN: f64 = 56.0;
const USER_COLUMN: f64 = 72.0;
const CELL_GAP: f64 = spacing::SM;
const ROW_PAD_X: f64 = spacing::SM;
const ROW_PAD_Y: f64 = spacing::MD;
const MARK: f64 = 2.0;
const BAR_PAD_X: f64 = spacing::LG;
const BAR_PAD_Y: f64 = spacing::MD;
const TOP_CENTER: Alignment = Alignment { x: 0.0, y: -1.0 };
const SEPARATOR: &str = " \u{b7} ";

/// `selected` is the pinned `(pid, start)`; the bar shows while that row is listed.
pub struct ProcessTable<'a> {
    pub list: ProcessList<'a>,
    pub meta: Option<String>,
    pub selected: Option<(u32, i64)>,
    pub read_only: bool,
    pub busy: bool,
    pub utc_offset_s: i64,
}

type SignalTap = Rc<dyn Fn(ProcessSignal, &ProcessRow)>;

/// `rows.on_open` toggles a row's selection.
pub struct TableTaps {
    pub rows: ProcessTaps,
    pub on_details: Rc<dyn Fn(&ProcessRow)>,
    pub on_signal: SignalTap,
}

/// `pid N · T threads · started HH:MM`, the threads only when reported.
pub fn action_meta(process: &ProcessRow, utc_offset_s: i64) -> String {
    let mut parts = vec![format!("pid {}", process.pid)];
    if let Some(threads) = process.threads {
        parts.push(format!("{threads} threads"));
    }
    parts.push(format!(
        "started {}",
        format::clock(process.start_unix_s, utc_offset_s)
    ));
    parts.join(SEPARATOR)
}

fn column_sort(heading: &str) -> Option<ProcessSort> {
    match heading {
        PID_HEADING => Some(ProcessSort::Pid),
        PROCESS_HEADING => Some(ProcessSort::Name),
        CPU_HEADING => Some(ProcessSort::Cpu),
        MEM_HEADING => Some(ProcessSort::Memory),
        _ => None,
    }
}

pub fn process_table<S: 'static>(
    data: &ProcessTable<'_>,
    taps: &TableTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let on_filter = Rc::clone(&taps.rows.on_filter);
    let field = text_input(
        data.list.filter.to_string(),
        move |_: &mut S, typed: String| on_filter(typed),
    )
    .placeholder(FILTER_PLACEHOLDER)
    .submit_on_enter(false);
    let mut items = vec![
        inflexible(any(field)),
        inflexible(any(Padding(
            EdgeInsets::symmetric(ROW_PAD_X + MARK, 0.0),
            header::<S>(&data.list, &taps.rows, colors),
        ))),
        inflexible(any(divider(colors.rule))),
        flexible(1, any(scroll_view(lines::<S>(data, taps, colors)))),
    ];
    let chosen = data.selected.and_then(|pick| {
        data.list
            .snapshot?
            .rows
            .iter()
            .find(|row| (row.pid, row.start_unix_s) == pick)
    });
    if let Some(chosen) = chosen {
        items.push(inflexible(any(action_bar::<S>(chosen, data, taps, colors))));
    }
    let body = SizedBox::<S>(None, Some(f64::INFINITY)).child(
        FlexView::new(Axis::Vertical, items)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Stretch),
    );
    monitor_card(
        &CardHead {
            title: PROCESSES_TITLE,
            meta: data.meta.clone(),
            chevron: false,
        },
        body,
        colors,
    )
}

fn header_cell<S: 'static>(
    title: &str,
    list: &ProcessList<'_>,
    taps: &ProcessTaps,
    colors: &Palette,
) -> AnyView<S> {
    let sort = column_sort(title);
    let active = sort == Some(list.sort);
    let marker = active.then(|| sort_marker(list.sort, list.reverse));
    let shown = heading::<S>(title, active, marker, colors);
    let Some(sort) = sort else {
        return any(shown);
    };
    let on_sort = Rc::clone(&taps.on_sort);
    let label = marker.map_or_else(|| title.to_string(), |m| format!("{title} {m}"));
    any(
        semantics(GestureDetector(shown).on_tap(move |_: &mut S| on_sort(sort)))
            .label(label)
            .button(),
    )
}

fn header<S: 'static>(
    list: &ProcessList<'_>,
    taps: &ProcessTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let cell = |title: &str| header_cell::<S>(title, list, taps, colors);
    row()
        .child(SizedBox::<S>(Some(PID_COLUMN), None).child(cell(PID_HEADING)))
        .child(SizedBox::<S>(Some(USER_COLUMN), None).child(cell(USER_HEADING)))
        .flex(1, cell(PROCESS_HEADING))
        .child(right(CPU_COLUMN, cell(CPU_HEADING)))
        .child(right(MEM_COLUMN, cell(MEM_HEADING)))
        .gap(CELL_GAP)
        .cross_axis(CrossAxisAlignment::Center)
}

fn lines<S: 'static>(data: &ProcessTable<'_>, taps: &TableTaps, colors: &Palette) -> AnyView<S> {
    let rows = match listed_rows(data.list.snapshot, colors) {
        Ok(rows) => rows,
        Err(notice) => return notice,
    };
    let tone = Tone::load(colors.success, colors.warning, colors.error);
    let mut body = column().cross_axis(CrossAxisAlignment::Stretch);
    for process in rows {
        let selected = data.selected == Some((process.pid, process.start_unix_s));
        body = body
            .child(line(process, selected, taps, &tone, colors))
            .child(divider(colors.rule));
    }
    any(body)
}

fn dim<S: 'static>(value: String, colors: &Palette) -> impl View<S> + use<S> {
    text(value)
        .style(inked(&active_theme().type_scale.body_small, colors.fg_dim))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

/// A selected row sits on the selection fill behind a leading mark.
fn line<S: 'static>(
    process: &ProcessRow,
    selected: bool,
    taps: &TableTaps,
    tone: &Tone,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let user = if process.user.is_empty() {
        NO_READING.to_string()
    } else {
        process.user.clone()
    };
    let cells = row()
        .child(SizedBox::<S>(Some(PID_COLUMN), None).child(dim(process.pid.to_string(), colors)))
        .child(SizedBox::<S>(Some(USER_COLUMN), None).child(dim(user, colors)))
        .flex(1, name_cell(&process.name, process.command.clone(), colors))
        .child(cpu_cell(process, tone, colors))
        .child(memory_cell(process, colors))
        .gap(CELL_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    let (wash, mark) = if selected {
        (colors.selected, colors.on_selected)
    } else {
        (Color::TRANSPARENT, Color::TRANSPARENT)
    };
    let inner = container(Padding(EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y), cells)).fill(wash);
    let marked = container(Padding(
        EdgeInsets {
            left: MARK,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        },
        inner,
    ))
    .fill(mark);
    let on_open = Rc::clone(&taps.rows.on_open);
    let picked = process.clone();
    let node = semantics(GestureDetector(marked).on_tap(move |_: &mut S| on_open(&picked)))
        .label(row_label(process))
        .button();
    if selected { node.value(SELECTED) } else { node }
}

fn action_bar<S: 'static>(
    process: &ProcessRow,
    data: &ProcessTable<'_>,
    taps: &TableTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let names = column()
        .child(
            text(process.name.clone())
                .style(inked(&theme.type_scale.label_large, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(dim(action_meta(process, data.utc_offset_s), colors))
        .gap(spacing::MICRO)
        .cross_axis(CrossAxisAlignment::Stretch);
    let (on_details, opened) = (Rc::clone(&taps.on_details), process.clone());
    let mut bar = row()
        .flex(1, names)
        .child(button(DETAILS, move |_: &mut S| on_details(&opened)).style(ButtonStyle::Secondary));
    if !data.read_only {
        let (on_signal, target) = (Rc::clone(&taps.on_signal), process.clone());
        let send: Rc<dyn Fn(ProcessSignal)> = Rc::new(move |signal| on_signal(signal, &target));
        for signal in SIGNALS {
            bar = bar.child(signal_button(signal, data.busy, &send));
        }
    }
    container(Padding(
        EdgeInsets::symmetric(BAR_PAD_X, BAR_PAD_Y),
        bar.gap(spacing::SM).cross_axis(CrossAxisAlignment::Center),
    ))
    .fill(colors.raised)
    .border(colors.outline, HAIRLINE)
    .radius(theme.shape.small)
}

/// The stage table's columns, left to right.
const STAGE_COLUMNS: [&str; 5] = [
    PID_HEADING,
    PROCESS_HEADING,
    USER_HEADING,
    CPU_HEADING,
    MEM_HEADING,
];
const USER_COLUMN_AT: usize = 2;

/// The column a server-side sort orders by.
pub fn sort_column(sort: ProcessSort) -> usize {
    match sort {
        ProcessSort::Pid => 0,
        ProcessSort::Name => 1,
        ProcessSort::Cpu => 3,
        ProcessSort::Memory => 4,
    }
}

/// The server sort a column header stands for; the user column is sorted here, not there.
pub fn column_server_sort(column: usize) -> Option<ProcessSort> {
    match column {
        0 => Some(ProcessSort::Pid),
        1 => Some(ProcessSort::Name),
        3 => Some(ProcessSort::Cpu),
        4 => Some(ProcessSort::Memory),
        _ => None,
    }
}

/// The direction the active server sort runs, as the header draws it.
pub fn sort_direction(sort: ProcessSort, reverse: bool) -> TableSort {
    if sort_marker(sort, reverse) == DESCENDING {
        TableSort::Descending
    } else {
        TableSort::Ascending
    }
}

/// The received rows ordered by user name, ties keeping the server's order.
pub fn sorted_by_user(rows: &[ProcessRow], direction: TableSort) -> Vec<ProcessRow> {
    let mut sorted = rows.to_vec();
    sorted.sort_by(|a, b| {
        let order = a.user.to_lowercase().cmp(&b.user.to_lowercase());
        if direction == TableSort::Descending {
            order.reverse()
        } else {
            order
        }
    });
    sorted
}

/// What the stage table shows: the received rows, how the server and the client ordered them, and
/// the pid docked beside it.
pub struct StageTable<'a> {
    pub snapshot: Option<&'a crate::features::monitor::domain::entities::ProcessSnapshot>,
    pub sort: ProcessSort,
    pub reverse: bool,
    pub user_sort: Option<TableSort>,
    pub filter: &'a str,
    pub docked: Option<u32>,
}

pub struct StageTableTaps {
    pub on_filter: Rc<dyn Fn(String)>,
    pub on_sort: Rc<dyn Fn(ProcessSort)>,
    pub on_user_sort: Rc<dyn Fn(TableSort)>,
    pub on_open: Rc<dyn Fn(&ProcessRow)>,
}

fn stage_cell<S: 'static>(row: &ProcessRow, column: usize) -> TableCell<S> {
    match column {
        0 => table_text(row.pid.to_string()).muted(true),
        1 => table_text(row.name.clone()),
        USER_COLUMN_AT => table_text(if row.user.is_empty() {
            NO_READING.to_string()
        } else {
            row.user.clone()
        })
        .muted(true),
        3 => table_text(format!("{:.1}", row.cpu_percent)),
        _ => table_text(process_memory(row)),
    }
}

/// The rows as the table lists them: the user order when the client sorts, else the server's.
pub fn stage_rows(data: &StageTable<'_>) -> Vec<ProcessRow> {
    let rows = data.snapshot.map(|s| s.rows.as_slice()).unwrap_or(&[]);
    match data.user_sort {
        Some(direction) => sorted_by_user(rows, direction),
        None => rows.to_vec(),
    }
}

/// The body of a table with no rows. No snapshot is no reading yet, as the caller withholds an
/// unfiltered empty one; one that is there was filtered down to nothing.
fn stage_empty<S: 'static>(has_snapshot: bool) -> AnyView<S> {
    if has_snapshot {
        return any(text(NO_MATCHES));
    }
    any(Align(
        TOP_CENTER,
        SizedBox::<S>(Some(f64::INFINITY), None).child(skeleton_rows::<S>(TABLET_ROWS as usize)),
    ))
}

/// A `glyph_table` over the rows: the header sorts, a row press opens its process.
pub fn stage_table<S: 'static>(data: &StageTable<'_>, taps: &StageTableTaps) -> GlyphTableView<S> {
    let rows = Rc::new(stage_rows(data));
    let columns = vec![
        table_column(STAGE_COLUMNS[0])
            .width(TableWidth::Fixed(PID_COLUMN))
            .sortable(true),
        table_column(STAGE_COLUMNS[1])
            .width(TableWidth::Flex(1.0))
            .sortable(true),
        table_column(STAGE_COLUMNS[2])
            .width(TableWidth::Fixed(USER_COLUMN))
            .sortable(true),
        table_column(STAGE_COLUMNS[3])
            .width(TableWidth::Fixed(CPU_COLUMN))
            .align(TableAlign::End)
            .numeric()
            .sortable(true),
        table_column(STAGE_COLUMNS[4])
            .width(TableWidth::Fixed(MEM_COLUMN))
            .align(TableAlign::End)
            .numeric()
            .sortable(true),
    ];
    let sort = match data.user_sort {
        Some(direction) => (USER_COLUMN_AT, direction),
        None => (
            sort_column(data.sort),
            sort_direction(data.sort, data.reverse),
        ),
    };
    let selected = data
        .docked
        .and_then(|pid| rows.iter().position(|row| row.pid == pid));
    let (on_sort, on_user) = (Rc::clone(&taps.on_sort), Rc::clone(&taps.on_user_sort));
    let (on_open, listed) = (Rc::clone(&taps.on_open), Rc::clone(&rows));
    let keyed = Rc::clone(&rows);
    let cells = Rc::clone(&rows);
    glyph_table(columns, rows.len(), move |row, column| {
        stage_cell::<S>(&cells[row], column)
    })
    .sort(Some(sort))
    .on_sort(
        move |_: &mut S, column, direction| match column_server_sort(column) {
            Some(server) => on_sort(server),
            None => on_user(direction),
        },
    )
    .selected(selected)
    .on_select(move |_: &mut S, index| {
        if let Some(row) = listed.get(index) {
            on_open(row);
        }
    })
    .row_key(move |index| {
        let row = &keyed[index];
        u64::from(row.pid) << 32 ^ row.start_unix_s as u64
    })
    .empty(stage_empty::<S>(data.snapshot.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_action_meta_omits_unknown_threads() {
        let start = 1_790_000_000 - 1_790_000_000 % 86_400 + 14 * 3_600 + 2 * 60;
        let mut process = ProcessRow {
            pid: 48_213,
            threads: Some(17),
            start_unix_s: start,
            ..ProcessRow::default()
        };
        assert_eq!(
            action_meta(&process, 0),
            "pid 48213 \u{b7} 17 threads \u{b7} started 14:02"
        );
        process.threads = None;
        assert_eq!(action_meta(&process, 0), "pid 48213 \u{b7} started 14:02");
    }

    #[test]
    fn every_column_but_the_user_sorts() {
        assert_eq!(column_sort(PID_HEADING), Some(ProcessSort::Pid));
        assert_eq!(column_sort(PROCESS_HEADING), Some(ProcessSort::Name));
        assert_eq!(column_sort(CPU_HEADING), Some(ProcessSort::Cpu));
        assert_eq!(column_sort(MEM_HEADING), Some(ProcessSort::Memory));
        assert_eq!(column_sort(USER_HEADING), None);
    }
}
