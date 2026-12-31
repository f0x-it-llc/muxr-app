//! The overview: four tiles (cpu, memory, disk, network) over the top processes by cpu.
//! Page-agnostic: borrowed vitals and chart handles in, `Rc` callbacks out.

use std::rc::Rc;

use frust::authoring::text::{TextOverflow, TextStyle};
use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, SemanticsCtx, Size, Widget, build_child, rebuild_child,
    teardown_child,
};
use frust::{
    AnyView, Color, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, any, column, grid,
    icon, icons, row, text, wrap,
};
use frust_charts::{Series, SparkStyle, YDomain, meter, sparkline};
use frust_glyph::glyph_card;

use crate::features::monitor::domain::entities::{
    HostInfo, ProcessRow, ProcessSnapshot, VitalsSample,
};
use crate::features::monitor::presentation::controllers::LiveSeries;
use crate::features::monitor::presentation::format::{self, LoadTone, NO_READING};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::skeleton::skeleton_rows;
use crate::ui::spacing;

use super::card::tappable_card;
use super::process_row::{CPU_HEADING, MEM_HEADING, PROCESS_HEADING, process_memory};
use super::process_table::USER_HEADING;
use super::processes::row_label;

pub const CPU_TITLE: &str = "cpu";
pub const MEMORY_TITLE: &str = "memory";
pub const DISKS_TITLE: &str = "disk";
pub const NETWORK_TITLE: &str = "network";
/// The process table's card title.
pub const PROCESSES_TITLE: &str = "processes";
pub const TOP_PROCESSES_TITLE: &str = "PROCESSES \u{b7} TOP BY CPU";
pub const CPU_CARD_LABEL: &str = "open cpu";
pub const CPU_CHART_LABEL: &str = "cpu";
pub const MEMORY_CARD_LABEL: &str = "open memory";
pub const DISKS_CARD_LABEL: &str = "open disks";
pub const NETWORK_CARD_LABEL: &str = "open network";
pub const MEMORY_METER_LABEL: &str = "memory";
pub const NETWORK_CHART_LABEL: &str = "network";
/// The rows the phone lists.
pub const OVERVIEW_ROWS: u32 = 4;
/// The rows a tablet lists, and the most the top list asks the server for.
pub const TABLET_ROWS: u32 = 8;

const PAGE_PAD: f64 = spacing::XL;
const TABLET_PAD: f64 = spacing::XXL;
const TILE_GAP: f64 = spacing::MD;
const GRAPHIC_HEIGHT: f64 = 30.0;
const SPARK_WIDTH: f32 = 1.5;
const BAR_THICKNESS: f32 = 6.0;
const CHEVRON: f64 = 12.0;
const ROW_HEIGHT: f64 = 52.0;
const TABLE_ROW_HEIGHT: f64 = 44.0;
const LINK_HEIGHT: f64 = 48.0;
const CPU_COLUMN: f64 = 56.0;
const MEM_COLUMN: f64 = 72.0;
const USER_COLUMN: f64 = 90.0;

/// How the overview is laid out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverviewForm {
    /// Two tiles a row and the phone's two-line process rows.
    Phone,
    /// Two tiles a row over the tablet's process columns: a stage too narrow for four.
    Narrow,
    /// Four tiles in one row over the tablet's process columns.
    Wide,
}

/// What the tiles and rows read; every chart handle is the controller's own.
pub struct Overview<'a> {
    pub sample: Option<&'a VitalsSample>,
    pub host: Option<&'a HostInfo>,
    /// The cpu tile's line.
    pub cpu: &'a Series,
    pub live: &'a LiveSeries,
    pub processes: Option<&'a ProcessSnapshot>,
}

pub struct OverviewTaps {
    pub on_cpu: Rc<dyn Fn()>,
    pub on_memory: Rc<dyn Fn()>,
    pub on_disks: Rc<dyn Fn()>,
    pub on_network: Rc<dyn Fn()>,
    pub on_processes: Rc<dyn Fn()>,
    pub on_open: Rc<dyn Fn(&ProcessRow)>,
}

pub fn overview<S: 'static>(
    data: &Overview<'_>,
    taps: &OverviewTaps,
    form: OverviewForm,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let pad = if form == OverviewForm::Phone {
        PAGE_PAD
    } else {
        TABLET_PAD
    };
    Padding(
        EdgeInsets::all(pad),
        column()
            .child(tiles::<S>(data, taps, form, colors))
            .child(top_processes::<S>(data, taps, form, colors))
            .gap(spacing::XL)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

fn tiles<S: 'static>(
    data: &Overview<'_>,
    taps: &OverviewTaps,
    form: OverviewForm,
    colors: &Palette,
) -> AnyView<S> {
    let cpu = any(tappable_card(
        cpu_tile::<S>(data, colors),
        CPU_CARD_LABEL,
        Rc::clone(&taps.on_cpu),
    ));
    let memory = any(tappable_card(
        memory_tile::<S>(data, colors),
        MEMORY_CARD_LABEL,
        Rc::clone(&taps.on_memory),
    ));
    let disk = any(tappable_card(
        disk_tile::<S>(data, colors),
        DISKS_CARD_LABEL,
        Rc::clone(&taps.on_disks),
    ));
    let network = any(tappable_card(
        network_tile::<S>(data, colors),
        NETWORK_CARD_LABEL,
        Rc::clone(&taps.on_network),
    ));
    let columns = if form == OverviewForm::Wide { 4 } else { 2 };
    any(grid()
        .max_columns(columns)
        .gap(TILE_GAP)
        .stretch_rows(true)
        .child(cpu)
        .child(memory)
        .child(disk)
        .child(network))
}

/// A tile's big number takes the error colour at the critical load.
fn ink(percent: Option<f32>, calm: Color, colors: &Palette) -> Color {
    match percent.map(format::load_tone) {
        Some(LoadTone::Critical) => colors.error,
        _ => calm,
    }
}

/// A tile's text never wraps, so the four tiles' parts sit on the same lines.
fn one_line<S: 'static>(value: String, style: &TextStyle) -> impl View<S> + use<S> {
    text(value)
        .style(style.clone())
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

/// Shows `whole` when it fits the width on its one line, else `short`.
struct WholeOr<S: 'static> {
    whole: AnyView<S>,
    short: AnyView<S>,
}

struct WholeOrWidget {
    whole: ChildPod,
    short: ChildPod,
    fits: bool,
}

impl WholeOrWidget {
    fn shown(&self) -> &ChildPod {
        if self.fits { &self.whole } else { &self.short }
    }
}

impl<S: 'static> View<S> for WholeOr<S> {
    type Element = WholeOrWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> WholeOrWidget {
        WholeOrWidget {
            whole: build_child(&self.whole, ctx),
            short: build_child(&self.short, ctx),
            fits: true,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut WholeOrWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        rebuild_child(&prev.whole, &self.whole, &mut element.whole, ctx)
            | rebuild_child(&prev.short, &self.short, &mut element.short, ctx)
    }

    fn teardown(&self, element: &mut WholeOrWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.whole, &mut element.whole, ctx);
        teardown_child(&self.short, &mut element.short, ctx);
    }
}

impl Widget for WholeOrWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let max = bc.max();
        let unbounded = BoxConstraints::new(Size::ZERO, Size::new(f64::INFINITY, max.height));
        let mut size = self.whole.layout_child(ctx, &unbounded);
        self.fits = size.width <= max.width;
        if !self.fits {
            size = self
                .short
                .layout_child(ctx, &BoxConstraints::new(Size::ZERO, max));
        }
        self.whole.set_origin(Point::ZERO);
        self.short.set_origin(Point::ZERO);
        bc.constrain(size)
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        if self.fits {
            self.whole.paint_child(ctx, scene);
        } else {
            self.short.paint_child(ctx, scene);
        }
    }

    fn event(&mut self, _ctx: &mut EventCtx, _event: &InputEvent) -> EventResult {
        EventResult::Ignored
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.shown().semantics_child(ctx);
    }

    frust::authoring::visit_children!(whole, short);
}

fn tile<S: 'static, V: View<S>>(
    title: &str,
    opens: bool,
    value: String,
    value_ink: Color,
    sub: AnyView<S>,
    graphic: V,
    colors: &Palette,
) -> impl View<S> + use<S, V> {
    let theme = active_theme();
    let chevron: AnyView<S> = if opens {
        any(icon(icons::CHEVRON_RIGHT)
            .size(CHEVRON)
            .color(colors.fg_dim))
    } else {
        any(SizedBox::<S>(Some(0.0), Some(CHEVRON)))
    };
    let head = row()
        .flex(
            1,
            text(title.to_uppercase()).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        )
        .child(chevron)
        .cross_axis(CrossAxisAlignment::Center);
    let readout = column()
        .child(one_line::<S>(
            value,
            &inked(&theme.type_scale.headline_medium, value_ink),
        ))
        .child(sub)
        .gap(spacing::MICRO)
        .cross_axis(CrossAxisAlignment::Start);
    glyph_card::<S>()
        .title(head)
        .desc(readout)
        .footer(SizedBox::<S>(None, Some(GRAPHIC_HEIGHT)).child(graphic))
}

fn sub_line<S: 'static>(value: String, colors: &Palette) -> AnyView<S> {
    let style = inked(&active_theme().type_scale.body_small, colors.fg_muted);
    any(one_line::<S>(value, &style))
}

fn bar<S: 'static>(percent: Option<f32>, label: String, colors: &Palette) -> impl View<S> + use<S> {
    Padding(
        EdgeInsets::symmetric(0.0, (GRAPHIC_HEIGHT - f64::from(BAR_THICKNESS)) / 2.0),
        meter(percent)
            .thickness(BAR_THICKNESS)
            .color(ink(percent, colors.cyan, colors))
            .track(colors.raised)
            .semantics(label),
    )
}

/// A series of fewer than two readings draws nothing, not a lone dot.
fn spark<S: 'static>(
    series: &Series,
    domain: YDomain,
    color: Color,
    label: &str,
    spoken: String,
) -> impl View<S> + use<S> {
    let readings = series.with_slots(|slots| slots.iter().flatten().count());
    let drawn = if readings < 2 {
        Series::new(series.capacity())
    } else {
        series.clone()
    };
    sparkline(drawn)
        .style(SparkStyle::Line { width: SPARK_WIDTH })
        .color(color)
        .domain(domain)
        .semantics(label)
        .semantic_value(spoken)
}

fn cpu_tile<S: 'static>(data: &Overview<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let sample = data.sample;
    let percent = sample.map(|s| s.cpu_percent);
    let cores = sample
        .map(|s| s.core_percent.len())
        .filter(|count| *count > 0)
        .or_else(|| {
            data.host
                .map(|h| h.logical_cores as usize)
                .filter(|count| *count > 0)
        });
    let spoken = percent.map_or_else(
        || format!("{CPU_CHART_LABEL} no reading"),
        |p| format!("{CPU_CHART_LABEL} {} percent", format::whole_percent(p)),
    );
    let load = sample.and_then(|s| s.load).map(|load| load.one);
    let celsius = sample
        .and_then(|s| s.temperatures.first())
        .map(|t| t.celsius);
    let sub = any(WholeOr {
        whole: sub_line::<S>(format::cpu_sub(load, cores, celsius), colors),
        short: sub_line::<S>(format::cpu_sub(load, cores, None), colors),
    });
    tile(
        CPU_TITLE,
        true,
        percent.map_or_else(|| NO_READING.to_string(), format::percent),
        ink(percent, colors.fg, colors),
        sub,
        spark::<S>(
            data.cpu,
            YDomain::percent(),
            ink(percent, colors.cyan, colors),
            CPU_CHART_LABEL,
            spoken,
        ),
        colors,
    )
}

fn memory_tile<S: 'static>(data: &Overview<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let memory = data.sample.map(|s| s.memory);
    let percent = memory.and_then(|m| format::fraction_percent(m.used, m.total));
    let sub = data.sample.map_or_else(
        || NO_READING.to_string(),
        |s| format::memory_sub(s.memory.total, s.swap_used_bytes, s.swap_total_bytes),
    );
    tile(
        MEMORY_TITLE,
        true,
        memory.map_or_else(|| NO_READING.to_string(), |m| format::bytes(m.used)),
        ink(percent, colors.fg, colors),
        sub_line::<S>(sub, colors),
        bar::<S>(percent, MEMORY_METER_LABEL.to_string(), colors),
        colors,
    )
}

fn disk_tile<S: 'static>(data: &Overview<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let disks = data.sample.map_or(&[][..], |s| s.disks.as_slice());
    let fullest = format::fullest_volume(disks);
    let percent = fullest.map(|(_, percent)| percent);
    let (value, sub, label) = fullest.map_or_else(
        || {
            (
                NO_READING.to_string(),
                NO_READING.to_string(),
                DISKS_TITLE.to_string(),
            )
        },
        |(mount, percent)| {
            (
                format::percent(percent),
                format::disk_sub(mount, percent, disks.len()),
                format!("{DISKS_TITLE} {mount}"),
            )
        },
    );
    tile(
        DISKS_TITLE,
        true,
        value,
        ink(percent, colors.fg, colors),
        sub_line::<S>(sub, colors),
        bar::<S>(percent, label, colors),
        colors,
    )
}

fn network_tile<S: 'static>(data: &Overview<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let net = data.sample.and_then(|s| s.net.as_ref());
    let (rx, tx) = (net.and_then(|n| n.rx_bps), net.and_then(|n| n.tx_bps));
    let spoken = |bps: Option<u64>| bps.map_or_else(|| NO_READING.to_string(), format::rate);
    tile(
        NETWORK_TITLE,
        true,
        spoken(rx),
        colors.fg,
        sub_line::<S>(format::network_sub(tx), colors),
        spark::<S>(
            &data.live.net_rx,
            YDomain::auto_from_zero(),
            colors.cyan,
            NETWORK_CHART_LABEL,
            format!("down {}, up {}", spoken(rx), spoken(tx)),
        ),
        colors,
    )
}

fn fixed<S: 'static>(width: f64, child: impl View<S>) -> impl View<S> {
    SizedBox::<S>(Some(width), None).child(child)
}

fn cell<S: 'static>(value: String, color: Color) -> impl View<S> + use<S> {
    text(value)
        .style(inked(&active_theme().type_scale.label_large, color))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

fn column_header<S: 'static>(form: OverviewForm, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let head = |label: &str| {
        text(label.to_string()).style(inked(&theme.type_scale.label_small, colors.fg_dim))
    };
    let mut line = row()
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);
    if form != OverviewForm::Phone {
        line = line
            .flex(1, head(PROCESS_HEADING))
            .child(fixed::<S>(USER_COLUMN, head(USER_HEADING)));
    } else {
        line = line.flex(1, SizedBox::<S>(None, Some(0.0)));
    }
    line.child(fixed::<S>(CPU_COLUMN, head(CPU_HEADING)))
        .child(fixed::<S>(MEM_COLUMN, head(MEM_HEADING)))
}

fn process_line<S: 'static>(
    process: &ProcessRow,
    on_open: &Rc<dyn Fn(&ProcessRow)>,
    form: OverviewForm,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let name = wrap::<S>()
        .spacing(spacing::SM)
        .child(
            text(process.name.clone())
                .style(inked(&theme.type_scale.label_large, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(
            text(process.pid.to_string())
                .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        );
    let cpu = cell::<S>(
        format!("{:.1}", process.cpu_percent),
        ink(Some(process.cpu_percent), colors.fg, colors),
    );
    let memory = cell::<S>(process_memory(process), colors.fg_muted);
    let mut line = row()
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);
    let height = if form == OverviewForm::Phone {
        let user = text(process.user.clone())
            .style(inked(&theme.type_scale.label_small, colors.fg_dim))
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis);
        line = line.flex(
            1,
            column()
                .child(name)
                .child(user)
                .gap(spacing::MICRO)
                .cross_axis(CrossAxisAlignment::Start),
        );
        ROW_HEIGHT
    } else {
        line = line.flex(1, name).child(fixed::<S>(
            USER_COLUMN,
            cell::<S>(process.user.clone(), colors.fg_muted),
        ));
        TABLE_ROW_HEIGHT
    };
    let line = line
        .child(fixed::<S>(CPU_COLUMN, cpu))
        .child(fixed::<S>(MEM_COLUMN, memory));
    let (on_open, picked) = (Rc::clone(on_open), process.clone());
    tappable_card(
        SizedBox::<S>(None, Some(height)).child(line),
        &row_label(process),
        Rc::new(move || on_open(&picked)),
    )
}

/// Skeleton rows stand in until the first rows arrive.
fn top_processes<S: 'static>(
    data: &Overview<'_>,
    taps: &OverviewTaps,
    form: OverviewForm,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let limit = if form == OverviewForm::Phone {
        OVERVIEW_ROWS
    } else {
        TABLET_ROWS
    } as usize;
    let rows = data
        .processes
        .map_or(&[][..], |snapshot| snapshot.rows.as_slice());
    let mut body: Vec<AnyView<S>> = vec![
        any(text(TOP_PROCESSES_TITLE).style(inked(&theme.type_scale.label_small, colors.fg_dim))),
        any(column_header::<S>(form, colors)),
    ];
    if rows.is_empty() {
        body.push(any(skeleton_rows::<S>(limit)));
    }
    for process in rows.iter().take(limit) {
        body.push(any(process_line::<S>(process, &taps.on_open, form, colors)));
    }
    let total = data
        .processes
        .filter(|snapshot| !snapshot.rows.is_empty())
        .map(|snapshot| snapshot.total)
        .or_else(|| data.sample.and_then(|s| s.process_count));
    let label = format::all_processes(total);
    let link = row()
        .flex(
            1,
            text(label.clone()).style(inked(&theme.type_scale.label_large, colors.fg_muted)),
        )
        .child(
            icon(icons::CHEVRON_RIGHT)
                .size(CHEVRON)
                .color(colors.fg_muted),
        )
        .cross_axis(CrossAxisAlignment::Center);
    body.push(any(tappable_card(
        SizedBox::<S>(None, Some(LINK_HEIGHT)).child(link),
        &label,
        Rc::clone(&taps.on_processes),
    )));
    column()
        .children(body)
        .gap(spacing::XS)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// `total · running` for the process table's card.
pub fn processes_meta(
    snapshot: Option<&ProcessSnapshot>,
    sample: Option<&VitalsSample>,
) -> Option<String> {
    let counts = snapshot
        .map(|s| (s.total, s.running))
        .or_else(|| sample.and_then(|s| s.process_count.zip(s.running_count)));
    counts.map(|(total, running)| format!("{total} \u{b7} {running} running"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
