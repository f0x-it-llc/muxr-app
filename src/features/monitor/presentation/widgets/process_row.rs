//! One process line: name over `user · command`, cpu percent in the load tone over a hair meter,
//! and resident memory; plus the column header above the lines.

use frust::authoring::text::TextOverflow;
use frust::{CrossAxisAlignment, MainAxisAlignment, SizedBox, View, column, row, text};
use frust_charts::{Tone, meter};

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSort};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

pub const PROCESS_HEADING: &str = "PROCESS";
pub const CPU_HEADING: &str = "CPU%";
pub const MEM_HEADING: &str = "MEM";
const CPU_COLUMN: f64 = 64.0;
const MEM_COLUMN: f64 = 64.0;
const HAIR_THICKNESS: f32 = 3.0;
const HAIR_LENGTH: f32 = 38.0;
const SEPARATOR: &str = " \u{b7} ";

pub fn process_subtitle(row: &ProcessRow) -> String {
    if row.command.is_empty() {
        row.user.clone()
    } else {
        format!("{}{SEPARATOR}{}", row.user, row.command)
    }
}

pub fn process_memory(row: &ProcessRow) -> String {
    row.memory_bytes
        .map_or_else(|| NO_READING.to_string(), format::bytes)
}

fn right<S: 'static>(width: f64, child: impl View<S>) -> impl View<S> {
    SizedBox::<S>(Some(width), None).child(
        row()
            .child(child)
            .main_axis(MainAxisAlignment::End)
            .cross_axis(CrossAxisAlignment::Start),
    )
}

fn sorts_column(sort: ProcessSort, column: &str) -> bool {
    match sort {
        ProcessSort::Cpu => column == CPU_HEADING,
        ProcessSort::Memory => column == MEM_HEADING,
        ProcessSort::Pid | ProcessSort::Name => column == PROCESS_HEADING,
    }
}

/// The sorted column reads in the accent, with `marker` after it when given.
pub fn process_header<S: 'static>(
    sort: ProcessSort,
    marker: Option<&str>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let heading = |label: &str| {
        let (label, ink) = if sorts_column(sort, label) {
            let shown = marker.map_or_else(|| label.to_string(), |m| format!("{label} {m}"));
            (shown, colors.amber)
        } else {
            (label.to_string(), colors.fg_dim)
        };
        text(label).style(inked(&theme.type_scale.label_small, ink))
    };
    row()
        .flex(1, heading(PROCESS_HEADING))
        .child(right(CPU_COLUMN, heading(CPU_HEADING)))
        .child(right(MEM_COLUMN, heading(MEM_HEADING)))
        .cross_axis(CrossAxisAlignment::Center)
}

pub fn process_row<S: 'static>(
    row_data: &ProcessRow,
    tone: &Tone,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let cpu = row_data.cpu_percent;
    let identity = column()
        .child(
            text(row_data.name.clone())
                .style(inked(&theme.type_scale.label_large, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(
            text(process_subtitle(row_data))
                .style(inked(&theme.type_scale.label_small, colors.fg_dim))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .gap(spacing::MICRO)
        .cross_axis(CrossAxisAlignment::Stretch);
    let load = column()
        .child(
            text(format!("{cpu:.1}"))
                .style(inked(&theme.type_scale.label_large, tone.color_at(cpu))),
        )
        .child(
            meter(cpu)
                .thickness(HAIR_THICKNESS)
                .length(HAIR_LENGTH)
                .tone(tone.clone())
                .track(colors.raised)
                .semantics(format!("{} cpu", row_data.name)),
        )
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Start);
    row()
        .flex(1, identity)
        .child(right(CPU_COLUMN, load))
        .child(right(
            MEM_COLUMN,
            text(process_memory(row_data)).style(inked(&theme.type_scale.label_large, colors.fg)),
        ))
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_subtitle_falls_back_to_the_user_and_memory_to_a_dash() {
        let mut process = ProcessRow {
            name: "cargo".to_string(),
            user: "ed".to_string(),
            command: "cargo build".to_string(),
            memory_bytes: Some(184 << 20),
            ..ProcessRow::default()
        };
        assert_eq!(process_subtitle(&process), "ed \u{b7} cargo build");
        assert_eq!(process_memory(&process), "184 MB");
        process.command.clear();
        process.memory_bytes = None;
        assert_eq!(process_subtitle(&process), "ed");
        assert_eq!(process_memory(&process), NO_READING);
    }

    #[test]
    fn each_sort_accents_its_own_column() {
        assert!(sorts_column(ProcessSort::Cpu, CPU_HEADING));
        assert!(sorts_column(ProcessSort::Memory, MEM_HEADING));
        assert!(sorts_column(ProcessSort::Pid, PROCESS_HEADING));
        assert!(sorts_column(ProcessSort::Name, PROCESS_HEADING));
        assert!(!sorts_column(ProcessSort::Name, CPU_HEADING));
    }
}
