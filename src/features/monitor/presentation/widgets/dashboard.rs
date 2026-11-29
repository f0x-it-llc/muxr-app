//! The full-band tablet monitor: cpu, then memory beside disks, then network down the left, and the
//! process table down the right. Page-agnostic: borrowed vitals, chart handles and rows in.

use std::rc::Rc;

use frust::{CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, column, row, scroll_view};

use crate::features::monitor::domain::entities::HistoryRange;
use crate::ui::palette::Palette;
use crate::ui::spacing;

use super::card::{CardHead, monitor_card};
use super::cpu_detail::{self, CpuDetail, legend, range_row, usage_chart};
use super::overview::{
    self, CPU_TITLE, Overview, cores_view, cpu_meta, cpu_top, disks_card, memory_card,
    network_card_laid,
};
use super::process_table::{ProcessTable, TableTaps, process_table};

const CARD_GAP: f64 = spacing::SHEET;
const PAGE_PAD: f64 = spacing::XXL;

/// The cards' readings and the cpu chart's range; every handle is the controller's own.
pub struct Dashboard<'a> {
    pub overview: Overview<'a>,
    pub cpu: CpuDetail<'a>,
    pub table: ProcessTable<'a>,
}

pub struct DashboardTaps {
    pub on_range: Rc<dyn Fn(HistoryRange)>,
    pub table: TableTaps,
}

pub fn dashboard<S: 'static>(
    data: &Dashboard<'_>,
    taps: &DashboardTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let kit = overview::Kit::new(colors);
    let pair = row()
        .flex(1, memory_card(&data.overview, &kit))
        .flex(1, disks_card(&data.overview, &kit))
        .gap(CARD_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    let left = column()
        .child(cpu_card(data, Rc::clone(&taps.on_range), colors))
        .child(pair)
        .child(network_card_laid(&data.overview, &kit, true))
        .gap(CARD_GAP)
        .cross_axis(CrossAxisAlignment::Stretch);
    Padding(
        EdgeInsets::all(PAGE_PAD),
        row()
            .flex(1, scroll_view(left))
            .flex(1, process_table(&data.table, &taps.table, colors))
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

/// The overview's reading and core strip around the cpu route's legend, chart and range chips.
fn cpu_card<S: 'static>(
    data: &Dashboard<'_>,
    on_range: Rc<dyn Fn(HistoryRange)>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let (kit, detail) = (overview::Kit::new(colors), cpu_detail::Kit::new(colors));
    let mut top = cpu_top::<S>(data.overview.sample, &kit);
    if let Some(split) = data.cpu.sample.and_then(|s| legend::<S>(s, &detail)) {
        top = top.flex(1, SizedBox::<S>(None, Some(0.0))).child(split);
    }
    let body = column()
        .child(top)
        .child(usage_chart::<S>(&data.cpu, &detail))
        .child(range_row::<S>(data.cpu.selected, on_range, colors))
        .child(cores_view::<S>(data.overview.cores, &kit))
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    monitor_card(
        &CardHead {
            title: CPU_TITLE,
            meta: cpu_meta(data.overview.sample, data.overview.host),
            chevron: false,
        },
        body,
        colors,
    )
}
