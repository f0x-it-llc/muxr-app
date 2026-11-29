//! The overview's five summary cards in btop's order: cpu, memory, disks, network and processes.
//! Page-agnostic: borrowed vitals and chart handles in, `Rc` callbacks out.

use std::rc::Rc;

use frust::{
    AnyView, Color, CrossAxisAlignment, EdgeInsets, FlexView, IconSource, Padding, SizedBox, View,
    any, column, divider, icon, icons, row, semantics, text,
};
use frust_charts::{
    MeterValue, PlotStyle, Samples, Segment, SeriesStyle, Tone, YDomain, heat_cells, meter,
    meter_segments, meter_strip, time_series,
};

use crate::features::monitor::domain::entities::{
    HostInfo, ProcessSnapshot, ProcessSort, VitalsSample,
};
use crate::features::monitor::presentation::controllers::{
    LiveSeries, METER_MEMORY_CACHE, METER_MEMORY_USED, METER_SWAP_USED,
};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::card::{CardHead, key_value, legend_dot, monitor_card, reading, tappable_card};
use super::process_row::{process_header, process_row};

pub const CPU_TITLE: &str = "cpu";
pub const MEMORY_TITLE: &str = "memory";
pub const DISKS_TITLE: &str = "disks";
pub const NETWORK_TITLE: &str = "network";
pub const PROCESSES_TITLE: &str = "processes";
pub const CPU_CARD_LABEL: &str = "open cpu";
pub const PROCESSES_CARD_LABEL: &str = "open processes";
pub const ALL_PROCESSES: &str = "all processes";
pub const CPU_CHART_LABEL: &str = "cpu";
pub const MEMORY_METER_LABEL: &str = "memory";
pub const SWAP_METER_LABEL: &str = "swap";
pub const NETWORK_CHART_LABEL: &str = "network";
pub const CORE_STRIP_LABEL: &str = "per-core load";
pub const CORE_HEAT_LABEL: &str = "per-core load grid";
pub const LOAD_KEY: &str = "load 1 \u{b7} 5 \u{b7} 15";
pub const IO_KEY: &str = "io";
pub const SWAP_KEY: &str = "swap";
pub const MAX_DISK_ROWS: usize = 4;
pub const MAX_STRIP_CORES: usize = 32;
pub const OVERVIEW_ROWS: u32 = 4;

const CARD_GAP: f64 = spacing::SHEET;
const PAGE_PAD: f64 = spacing::XL;
const CPU_CHART_HEIGHT: f32 = 56.0;
const NET_CHART_HEIGHT: f32 = 64.0;
const NET_BESIDE_HEIGHT: f32 = 112.0;
const CORE_HEIGHT: f32 = 28.0;
const CORE_GAP: f32 = 6.0;
const DENSE_CORE_GAP: f32 = 2.0;
const SPARSE_CORES: usize = 16;
const CORE_RADIUS: f32 = 3.0;
const HEAT_COLUMNS: usize = 16;
const MEMORY_THICKNESS: f32 = 8.0;
const SWAP_THICKNESS: f32 = 4.0;
const DISK_THICKNESS: f32 = 6.0;
const RATE_ICON: f64 = 14.0;
const LINK_CHEVRON: f64 = 14.0;
const CPU_GRID: [f32; 3] = [0.0, 0.5, 1.0];
const SEPARATOR: &str = " \u{b7} ";
const CHART_SPAN: &str = "60s";
const CHART_NOW: &str = "now";

/// What the cards read; every handle is the controller's own, so a write repaints without a rebuild.
pub struct Overview<'a> {
    pub sample: Option<&'a VitalsSample>,
    pub host: Option<&'a HostInfo>,
    pub live: &'a LiveSeries,
    pub cores: &'a Samples,
    pub meters: &'a Samples,
    pub disks: &'a Samples,
    pub processes: Option<&'a ProcessSnapshot>,
}

pub struct OverviewTaps {
    pub on_cpu: Rc<dyn Fn()>,
    pub on_processes: Rc<dyn Fn()>,
}

pub(super) struct Kit<'a> {
    colors: &'a Palette,
    tone: Tone,
    upload: Color,
}

impl<'a> Kit<'a> {
    pub(super) fn new(colors: &'a Palette) -> Self {
        Kit {
            colors,
            tone: Tone::load(colors.success, colors.warning, colors.error),
            upload: colors.amber,
        }
    }

    fn ink(&self, percent: Option<f32>) -> Color {
        percent.map_or(self.colors.fg_faintest, |p| self.tone.color_at(p))
    }

    fn small<S: 'static>(&self, value: String, ink: Color) -> impl View<S> + use<S> {
        text(value).style(inked(&active_theme().type_scale.body_small, ink))
    }

    fn label<S: 'static>(&self, value: String, ink: Color) -> impl View<S> + use<S> {
        text(value).style(inked(&active_theme().type_scale.label_large, ink))
    }

    fn key<S: 'static>(&self, key: &str) -> impl View<S> + use<S> {
        text(key.to_uppercase()).style(inked(
            &active_theme().type_scale.label_small,
            self.colors.fg_dim,
        ))
    }
}

pub fn overview<S: 'static>(
    data: &Overview<'_>,
    taps: &OverviewTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let kit = Kit::new(colors);
    let cards: Vec<AnyView<S>> = vec![
        any(tappable_card(
            cpu_card(data, &kit),
            CPU_CARD_LABEL,
            Rc::clone(&taps.on_cpu),
        )),
        any(memory_card(data, &kit)),
        any(disks_card(data, &kit)),
        any(network_card(data, &kit)),
        any(tappable_card(
            processes_card(data, &kit),
            PROCESSES_CARD_LABEL,
            Rc::clone(&taps.on_processes),
        )),
    ];
    Padding(
        EdgeInsets::all(PAGE_PAD),
        column()
            .children(cards)
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

pub fn cpu_meta(sample: Option<&VitalsSample>, host: Option<&HostInfo>) -> Option<String> {
    let cores = sample
        .map(|s| s.core_percent.len())
        .filter(|count| *count > 0)
        .or_else(|| host.map(|h| h.logical_cores as usize).filter(|c| *c > 0));
    let celsius = sample
        .and_then(|s| s.temperatures.first())
        .map(|t| format::temperature(t.celsius));
    let parts: Vec<String> = cores
        .map(|count| format!("{count} cores"))
        .into_iter()
        .chain(celsius)
        .collect();
    (!parts.is_empty()).then(|| parts.join(SEPARATOR))
}

/// The big percent and, when reported, the load averages beside it.
pub(super) fn cpu_top<S: 'static>(sample: Option<&VitalsSample>, kit: &Kit<'_>) -> FlexView<S> {
    let colors = kit.colors;
    let percent = sample.map(|s| s.cpu_percent);
    let value = percent.map_or_else(|| NO_READING.to_string(), format::whole_percent);
    let mut top = row()
        .child(reading(&value, "%", kit.ink(percent), colors))
        .gap(spacing::HERO)
        .cross_axis(CrossAxisAlignment::Start);
    if let Some(load) = sample.and_then(|s| s.load) {
        let loads = [load.one, load.five, load.fifteen]
            .map(format::load)
            .join("  ");
        top = top.child(key_value(LOAD_KEY, kit.label(loads, colors.fg), colors));
    }
    top
}

fn cpu_card<S: 'static>(data: &Overview<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let percent = data.sample.map(|s| s.cpu_percent);
    let top = cpu_top(data.sample, kit);
    let spoken = percent.map_or_else(
        || format!("{CPU_CHART_LABEL} no reading"),
        |p| format!("{CPU_CHART_LABEL} {} percent", format::whole_percent(p)),
    );
    let chart = time_series::<S>()
        .series(
            data.live.cpu_total.clone(),
            SeriesStyle::color(colors.success).tone_along_value(kit.tone.clone()),
        )
        .domain(YDomain::percent())
        .style(PlotStyle::Area)
        .grid(CPU_GRID.to_vec())
        .grid_color(colors.rule)
        .height(CPU_CHART_HEIGHT)
        .semantics(CPU_CHART_LABEL)
        .semantic_value(spoken);
    let span = row()
        .child(kit.small(CHART_SPAN.to_string(), colors.fg_faintest))
        .flex(1, SizedBox::<S>(None, Some(0.0)))
        .child(kit.small(CHART_NOW.to_string(), colors.fg_faintest));
    let body = column()
        .child(top)
        .child(chart)
        .child(span)
        .child(cores_view(data.cores, kit))
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Stretch);
    monitor_card(
        &CardHead {
            title: CPU_TITLE,
            meta: cpu_meta(data.sample, data.host),
            chevron: true,
        },
        body,
        colors,
    )
}

pub(super) fn cores_view<S: 'static>(cores: &Samples, kit: &Kit<'_>) -> AnyView<S> {
    if cores.len() > MAX_STRIP_CORES {
        return any(heat_cells::<S>(cores.clone())
            .columns(HEAT_COLUMNS)
            .tone(kit.tone.clone())
            .empty(kit.colors.raised)
            .semantics(CORE_HEAT_LABEL));
    }
    let gap = if cores.len() > SPARSE_CORES {
        DENSE_CORE_GAP
    } else {
        CORE_GAP
    };
    any(meter_strip(cores.clone())
        .gap(gap)
        .bar_radius(CORE_RADIUS)
        .tone(kit.tone.clone())
        .track(kit.colors.raised)
        .height(CORE_HEIGHT)
        .semantics(CORE_STRIP_LABEL))
}

pub(super) fn memory_card<S: 'static>(data: &Overview<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let memory = data.sample.map(|s| s.memory);
    let used_percent = memory.and_then(|m| format::fraction_percent(m.used, m.total));
    let (used, unit) = memory.map_or((NO_READING.to_string(), "GB"), |m| {
        format::bytes_parts(m.used)
    });
    let top = row()
        .flex(
            1,
            reading(
                &used,
                &format!("{unit} used"),
                kit.ink(used_percent),
                colors,
            ),
        )
        .child(kit.label(
            used_percent.map_or_else(|| NO_READING.to_string(), format::percent),
            colors.fg_dim,
        ))
        .cross_axis(CrossAxisAlignment::Center);
    let segments = meter_segments([
        Segment::new(data.meters.slot(METER_MEMORY_USED), kit.ink(used_percent)),
        Segment::new(data.meters.slot(METER_MEMORY_CACHE), colors.cyan),
    ])
    .thickness(MEMORY_THICKNESS)
    .track(colors.raised)
    .semantics(MEMORY_METER_LABEL);
    let amount = |bytes: Option<u64>| bytes.map_or_else(|| NO_READING.to_string(), format::bytes);
    let legend = row()
        .child(legend_item(
            format!("used {}", amount(memory.map(|m| m.used))),
            kit.ink(used_percent),
            kit,
        ))
        .child(legend_item(
            format!("cache {}", amount(memory.map(|m| m.cache))),
            colors.cyan,
            kit,
        ))
        .child(legend_item(
            format!("free {}", amount(memory.map(|m| m.free))),
            colors.fg_dim,
            kit,
        ))
        .gap(spacing::LG)
        .cross_axis(CrossAxisAlignment::Center);
    let mut body = column()
        .child(top)
        .child(segments)
        .child(legend)
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    let swap = data.sample.map(|s| (s.swap_used_bytes, s.swap_total_bytes));
    if swap.is_none_or(|(_, total)| total > 0) {
        let swap_text = swap.map_or_else(
            || NO_READING.to_string(),
            |(used, total)| format::used_of(used, total),
        );
        body = body.child(
            row()
                .child(kit.key(SWAP_KEY))
                .flex(
                    1,
                    meter(data.meters.slot(METER_SWAP_USED))
                        .thickness(SWAP_THICKNESS)
                        .tone(kit.tone.clone())
                        .track(colors.raised)
                        .semantics(SWAP_METER_LABEL),
                )
                .child(kit.small(swap_text, colors.fg_dim))
                .gap(spacing::MD)
                .cross_axis(CrossAxisAlignment::Center),
        );
    }
    monitor_card(
        &CardHead {
            title: MEMORY_TITLE,
            meta: memory
                .filter(|m| m.total > 0)
                .map(|m| format::bytes(m.total)),
            chevron: false,
        },
        body,
        colors,
    )
}

fn legend_item<S: 'static>(label: String, color: Color, kit: &Kit<'_>) -> impl View<S> + use<S> {
    row()
        .child(legend_dot(color))
        .child(kit.small(label, color))
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Center)
}

pub fn volumes_meta(count: usize) -> String {
    if count == 1 {
        "1 volume".to_string()
    } else {
        format!("{count} volumes")
    }
}

pub fn io_line(read: Option<u64>, write: Option<u64>) -> Option<String> {
    let parts: Vec<String> = [("read", read), ("write", write)]
        .into_iter()
        .filter_map(|(word, bps)| bps.map(|bps| format!("{word} {}", format::rate(bps))))
        .collect();
    (!parts.is_empty()).then(|| parts.join("   "))
}

pub(super) fn disks_card<S: 'static>(data: &Overview<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let mut body = column()
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    let Some(sample) = data.sample else {
        return monitor_card(
            &CardHead {
                title: DISKS_TITLE,
                meta: None,
                chevron: false,
            },
            body.child(kit.label(NO_READING.to_string(), colors.fg_faintest)),
            colors,
        );
    };
    for (index, disk) in sample.disks.iter().take(MAX_DISK_ROWS).enumerate() {
        let percent = format::fraction_percent(disk.used_bytes, disk.total_bytes);
        let value: MeterValue = if index < data.disks.len() {
            data.disks.slot(index).into()
        } else {
            percent.into()
        };
        body = body.child(
            column()
                .child(
                    row()
                        .flex(1, kit.label(disk.mount.clone(), colors.fg))
                        .child(kit.small(
                            format::used_of(disk.used_bytes, disk.total_bytes),
                            colors.fg_dim,
                        ))
                        .cross_axis(CrossAxisAlignment::Center),
                )
                .child(
                    row()
                        .flex(
                            1,
                            meter(value)
                                .thickness(DISK_THICKNESS)
                                .tone(kit.tone.clone())
                                .track(colors.raised)
                                .semantics(format!("disk {}", disk.mount)),
                        )
                        .child(kit.small(
                            percent.map_or_else(|| NO_READING.to_string(), format::percent),
                            kit.ink(percent),
                        ))
                        .gap(spacing::MD)
                        .cross_axis(CrossAxisAlignment::Center),
                )
                .gap(spacing::TIGHT)
                .cross_axis(CrossAxisAlignment::Stretch),
        );
    }
    if sample.disks.len() > MAX_DISK_ROWS {
        body = body.child(kit.small(
            format!("+{} more", sample.disks.len() - MAX_DISK_ROWS),
            colors.fg_dim,
        ));
    }
    if let Some(io) = io_line(sample.disk_read_bps, sample.disk_write_bps) {
        body = body.child(divider(colors.rule)).child(
            row()
                .child(kit.key(IO_KEY))
                .child(kit.small(io, colors.fg))
                .gap(spacing::LG)
                .cross_axis(CrossAxisAlignment::Center),
        );
    }
    monitor_card(
        &CardHead {
            title: DISKS_TITLE,
            meta: Some(volumes_meta(sample.disks.len())),
            chevron: false,
        },
        body,
        colors,
    )
}

fn rate_reading<S: 'static>(
    glyph: IconSource,
    tint: Color,
    bps: Option<u64>,
    kit: &Kit<'_>,
) -> impl View<S> + use<S> {
    let (value, unit) = bps.map_or((NO_READING.to_string(), ""), format::rate_parts);
    row()
        .child(icon(glyph).size(RATE_ICON).color(tint))
        .child(reading(&value, unit, kit.colors.fg, kit.colors))
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Center)
}

pub fn network_totals(rx_total: u64, tx_total: u64, address: Option<&str>) -> String {
    let totals = format!(
        "total \u{2193} {}  \u{2191} {}",
        format::bytes(rx_total),
        format::bytes(tx_total)
    );
    match address {
        Some(address) => format!("{totals}{SEPARATOR}{address}"),
        None => totals,
    }
}

fn network_card<S: 'static>(data: &Overview<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    network_card_laid(data, kit, false)
}

/// `beside` puts the readouts in a column left of a taller chart; otherwise they sit above it.
pub(super) fn network_card_laid<S: 'static>(
    data: &Overview<'_>,
    kit: &Kit<'_>,
    beside: bool,
) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let net = data.sample.and_then(|s| s.net.as_ref());
    let (rx, tx) = (net.and_then(|n| n.rx_bps), net.and_then(|n| n.tx_bps));
    let (down, up) = (
        rate_reading(icons::ARROW_DOWNWARD, colors.cyan, rx, kit),
        rate_reading(icons::ARROW_UPWARD, kit.upload, tx, kit),
    );
    let spoken = |bps: Option<u64>| bps.map_or_else(|| NO_READING.to_string(), format::rate);
    let chart = time_series::<S>()
        .mirrored(
            (data.live.net_rx.clone(), SeriesStyle::color(colors.cyan)),
            (data.live.net_tx.clone(), SeriesStyle::color(kit.upload)),
        )
        .domain(YDomain::auto_from_zero())
        .grid_color(colors.rule)
        .height(if beside {
            NET_BESIDE_HEIGHT
        } else {
            NET_CHART_HEIGHT
        })
        .semantics(NETWORK_CHART_LABEL)
        .semantic_value(format!("down {}, up {}", spoken(rx), spoken(tx)));
    let totals = net.map(|net| {
        kit.small::<S>(
            network_totals(
                net.rx_total_bytes,
                net.tx_total_bytes,
                net.address.as_deref(),
            ),
            colors.fg_dim,
        )
    });
    let body: AnyView<S> = if beside {
        let mut readouts = column()
            .child(down)
            .child(up)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Start);
        if let Some(totals) = totals {
            readouts = readouts.child(totals);
        }
        any(row()
            .child(readouts)
            .flex(1, chart)
            .gap(spacing::XL)
            .cross_axis(CrossAxisAlignment::Start))
    } else {
        let rates = row()
            .flex(1, down)
            .flex(1, up)
            .cross_axis(CrossAxisAlignment::Center);
        let mut body = column()
            .child(rates)
            .child(chart)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Stretch);
        if let Some(totals) = totals {
            body = body.child(totals);
        }
        any(body)
    };
    monitor_card(
        &CardHead {
            title: NETWORK_TITLE,
            meta: net.map(|n| n.name.clone()).filter(|name| !name.is_empty()),
            chevron: false,
        },
        body,
        colors,
    )
}

pub fn processes_meta(
    snapshot: Option<&ProcessSnapshot>,
    sample: Option<&VitalsSample>,
) -> Option<String> {
    let counts = snapshot
        .map(|s| (s.total, s.running))
        .or_else(|| sample.and_then(|s| s.process_count.zip(s.running_count)));
    counts.map(|(total, running)| format!("{total}{SEPARATOR}{running} running"))
}

fn processes_card<S: 'static>(data: &Overview<'_>, kit: &Kit<'_>) -> impl View<S> + use<S> {
    let colors = kit.colors;
    let mut body = column()
        .child(process_header(ProcessSort::Cpu, None, colors))
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    match data.processes {
        Some(snapshot) => {
            for process in snapshot.rows.iter().take(OVERVIEW_ROWS as usize) {
                body = body
                    .child(process_row(process, &kit.tone, colors))
                    .child(divider(colors.rule));
            }
        }
        None => body = body.child(kit.label(NO_READING.to_string(), colors.fg_faintest)),
    }
    let link = semantics(
        row()
            .child(kit.label(ALL_PROCESSES.to_string(), colors.amber))
            .child(
                icon(icons::CHEVRON_RIGHT)
                    .size(LINK_CHEVRON)
                    .color(colors.amber),
            )
            .gap(spacing::MICRO)
            .cross_axis(CrossAxisAlignment::Center),
    )
    .label(ALL_PROCESSES)
    .button();
    monitor_card(
        &CardHead {
            title: PROCESSES_TITLE,
            meta: processes_meta(data.processes, data.sample),
            chevron: true,
        },
        body.child(row().child(link)),
        colors,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::monitor::domain::entities::{NetInterface, Temperature};

    #[test]
    fn the_cpu_meta_drops_an_absent_temperature() {
        let mut sample = VitalsSample {
            core_percent: vec![10.0; 8],
            temperatures: vec![Temperature {
                label: "Tctl".to_string(),
                celsius: 54.2,
            }],
            ..VitalsSample::default()
        };
        assert_eq!(
            cpu_meta(Some(&sample), None).as_deref(),
            Some("8 cores \u{b7} 54\u{b0}C")
        );
        sample.temperatures.clear();
        assert_eq!(cpu_meta(Some(&sample), None).as_deref(), Some("8 cores"));
        assert_eq!(cpu_meta(None, None), None);
    }

    #[test]
    fn the_io_line_and_totals_name_only_what_the_host_reports() {
        assert_eq!(io_line(None, None), None);
        assert_eq!(io_line(Some(0), None).as_deref(), Some("read 0 B/s"));
        let net = NetInterface {
            rx_total_bytes: 1 << 30,
            tx_total_bytes: 1 << 20,
            ..NetInterface::default()
        };
        assert_eq!(
            network_totals(net.rx_total_bytes, net.tx_total_bytes, None),
            "total \u{2193} 1.0 GB  \u{2191} 1.0 MB"
        );
        assert_eq!(volumes_meta(1), "1 volume");
        assert_eq!(volumes_meta(5), "5 volumes");
    }

    #[test]
    fn the_process_meta_prefers_the_snapshot_counts() {
        let sample = VitalsSample {
            process_count: Some(9),
            running_count: Some(2),
            ..VitalsSample::default()
        };
        let snapshot = ProcessSnapshot {
            total: 412,
            running: 3,
            ..ProcessSnapshot::default()
        };
        assert_eq!(
            processes_meta(Some(&snapshot), Some(&sample)).as_deref(),
            Some("412 \u{b7} 3 running")
        );
        assert_eq!(
            processes_meta(None, Some(&sample)).as_deref(),
            Some("9 \u{b7} 2 running")
        );
        assert_eq!(processes_meta(None, None), None);
    }
}
