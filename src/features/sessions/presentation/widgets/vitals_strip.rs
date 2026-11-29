//! The 44 px vitals row under the server strip: cpu, memory and the fullest disk opening the monitor,
//! or the free tier's dismissable teaser. Page-agnostic: a data borrow in, `Rc` callbacks out.

use std::rc::Rc;

use frust::{
    Axis, CrossAxisAlignment, EdgeInsets, FlexChild, FlexView, GestureDetector, Padding, SizedBox,
    View, column, divider, flexible, icon, icon_button, icons, inflexible, semantics, text,
};
use frust_charts::{Samples, Tone, meter};
use frust_glyph::{BadgeVariant, badge};

use crate::features::monitor::di::{SUMMARY_CPU, SUMMARY_DISK, SUMMARY_MEMORY, VitalsSummary};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

pub const VITALS_LABEL: &str = "Server vitals";
pub const TEASER_TEXT: &str = "server vitals";
pub const TEASER_VALUE: &str = "pro feature";
pub const DISMISS_LABEL: &str = "Dismiss";
const WAITING_VALUE: &str = "waiting for the first sample";
pub const STALE_SUFFIX: &str = ", last sample";
const PRO_BADGE: &str = "pro";
const NO_READING: &str = "\u{2014}";
const CELLS: [(&str, &str, usize); 3] = [
    ("CPU", "cpu", SUMMARY_CPU),
    ("MEM", "memory", SUMMARY_MEMORY),
    ("DISK", "disk", SUMMARY_DISK),
];

const ROW_HEIGHT: f64 = 44.0;
const PAD_X: f64 = spacing::XL;
const CELL_GAP: f64 = spacing::XXL;
const VALUE_GAP: f64 = spacing::TIGHT;
const VALUE_WIDTH: f64 = 36.0;
const METER_THICKNESS: f32 = 4.0;
const TRACK_GAP: f64 = spacing::BASE;
const CHEVRON: f64 = 16.0;
const DISMISS_ICON: f64 = 14.0;
const DISMISS_TARGET: f64 = 44.0;

pub struct LiveVitals<'a> {
    pub summary: Option<&'a VitalsSummary>,
    pub meters: &'a Samples,
    pub stale: bool,
}

pub fn live_vitals_strip<S: 'static>(
    vitals: &LiveVitals<'_>,
    on_open: Rc<dyn Fn()>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let tone = Tone::load(colors.success, colors.warning, colors.error);
    let mut children = Vec::new();
    for (index, (label, _, slot)) in CELLS.into_iter().enumerate() {
        if index > 0 {
            children.push(h_gap(CELL_GAP));
        }
        let reading = vitals.summary.and_then(|summary| reading(summary, slot));
        children.push(flexible(
            1,
            cell::<S>(label, reading, vitals, slot, &tone, colors),
        ));
    }
    children.push(h_gap(CELL_GAP));
    children.push(inflexible(
        icon(icons::CHEVRON_RIGHT)
            .size(CHEVRON)
            .color(colors.fg_faintest),
    ));
    let target = GestureDetector(band::<S>(children)).on_tap(move |_state: &mut S| on_open());
    ruled(
        semantics(target)
            .label(VITALS_LABEL)
            .value(spoken(vitals))
            .tappable(true),
        colors,
    )
}

pub fn vitals_teaser<S: 'static>(
    on_upgrade: Rc<dyn Fn()>,
    on_dismiss: Rc<dyn Fn()>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let mut tracks = Vec::new();
    for index in 0..CELLS.len() {
        if index > 0 {
            tracks.push(h_gap(TRACK_GAP));
        }
        tracks.push(flexible(1, empty_track(colors)));
    }
    let content = vec![
        inflexible(text(TEASER_TEXT).style(inked(&theme.type_scale.label_small, colors.fg_dim))),
        h_gap(CELL_GAP),
        flexible(1, centered(tracks)),
        h_gap(TRACK_GAP),
        inflexible(badge(PRO_BADGE, BadgeVariant::Accent)),
    ];
    let target =
        semantics(GestureDetector(band::<S>(content)).on_tap(move |_state: &mut S| on_upgrade()))
            .label(VITALS_LABEL)
            .value(TEASER_VALUE)
            .tappable(true);
    let dismiss = icon_button(icons::CLOSE, DISMISS_LABEL, move |_state: &mut S| {
        on_dismiss()
    })
    .icon_size(DISMISS_ICON)
    .slot_size(DISMISS_TARGET)
    .ink(colors.fg_dim);
    ruled(
        centered(vec![flexible(1, target), inflexible(dismiss)]),
        colors,
    )
}

fn reading(summary: &VitalsSummary, slot: usize) -> Option<f32> {
    match slot {
        SUMMARY_CPU => Some(summary.cpu_percent),
        SUMMARY_MEMORY => Some(summary.memory_used_fraction * 100.0),
        _ => summary
            .fullest_disk
            .as_ref()
            .map(|disk| disk.used_fraction * 100.0),
    }
}

fn whole(percent: f32) -> i64 {
    percent.round() as i64
}

/// The row's accessible value, e.g. `cpu 63 percent, memory 61 percent, disk 87 percent`.
fn spoken(vitals: &LiveVitals<'_>) -> String {
    let Some(summary) = vitals.summary else {
        return WAITING_VALUE.to_string();
    };
    let parts: Vec<String> = CELLS
        .iter()
        .map(|(_, word, slot)| match reading(summary, *slot) {
            Some(percent) => format!("{word} {} percent", whole(percent)),
            None => format!("{word} unknown"),
        })
        .collect();
    let mut value = parts.join(", ");
    if vitals.stale {
        value.push_str(STALE_SUFFIX);
    }
    value
}

fn cell<S: 'static>(
    label: &str,
    reading: Option<f32>,
    vitals: &LiveVitals<'_>,
    slot: usize,
    tone: &Tone,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let (value, ink) = match reading {
        Some(percent) if vitals.stale => (format!("{}%", whole(percent)), colors.fg_dim),
        Some(percent) => (format!("{}%", whole(percent)), tone.color_at(percent)),
        None => (NO_READING.to_string(), colors.fg_faintest),
    };
    let gauge = meter(vitals.meters.slot(slot))
        .thickness(METER_THICKNESS)
        .track(colors.raised);
    let gauge = if vitals.stale {
        gauge.color(colors.fg_dim)
    } else {
        gauge.tone(tone.clone())
    };
    column()
        .child(text(label.to_string()).style(inked(&theme.type_scale.label_small, colors.fg_dim)))
        .child(centered(vec![
            inflexible(
                SizedBox::<S>(Some(VALUE_WIDTH), None)
                    .child(text(value).style(inked(&theme.type_scale.label_medium, ink))),
            ),
            h_gap(VALUE_GAP),
            flexible(1, gauge),
        ]))
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn empty_track<S: 'static>(colors: &Palette) -> impl View<S> + use<S> {
    meter(None::<f32>)
        .thickness(METER_THICKNESS)
        .track(colors.raised)
}

fn band<S: 'static>(children: Vec<FlexChild<S>>) -> impl View<S> {
    SizedBox::<S>(None, Some(ROW_HEIGHT)).child(Padding(
        EdgeInsets::symmetric(PAD_X, 0.0),
        centered(children),
    ))
}

fn ruled<S: 'static, V: View<S>>(row: V, colors: &Palette) -> impl View<S> + use<S, V> {
    column()
        .child(row)
        .child(divider(colors.rule))
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn centered<S: 'static>(children: Vec<FlexChild<S>>) -> FlexView<S> {
    FlexView::new(Axis::Horizontal, children).cross_axis(CrossAxisAlignment::Center)
}

fn h_gap<S: 'static>(gap: f64) -> FlexChild<S> {
    inflexible(SizedBox::<S>(Some(gap), None))
}
