//! The tablet stage's process table: its columns, sorting and rows. Page-agnostic: rows in, `Rc`
//! callbacks out.

use std::rc::Rc;

use frust::{Align, Alignment, AnyView, SizedBox, any, text};
use frust_glyph::{
    GlyphTableView, TableAlign, TableCell, TableSort, TableWidth, glyph_table, table_column,
    table_text,
};

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSort};
use crate::features::monitor::presentation::format::NO_READING;
use crate::ui::skeleton::skeleton_rows;

use super::overview::TABLET_ROWS;
use super::process_row::{
    CPU_COLUMN, CPU_HEADING, MEM_COLUMN, MEM_HEADING, PROCESS_HEADING, process_memory,
};
use super::processes::{DESCENDING, NO_MATCHES, sort_marker};

pub const PID_HEADING: &str = "PID";
pub const USER_HEADING: &str = "USER";
pub const DETAILS: &str = "Details";

const PID_COLUMN: f64 = 56.0;
const USER_COLUMN: f64 = 72.0;
const TOP_CENTER: Alignment = Alignment { x: 0.0, y: -1.0 };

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
