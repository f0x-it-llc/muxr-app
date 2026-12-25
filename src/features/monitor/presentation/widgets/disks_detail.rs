//! The disks route's cards: one block per volume, fullest first, then the current read and write
//! rates. Page-agnostic: the sample and the meter slots in.

use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, Padding, View, any, column, divider, row, text,
};
use frust_charts::{Samples, meter};

use crate::features::monitor::domain::entities::{DiskVolume, VitalsSample};
use crate::features::monitor::presentation::format::{self, LoadTone, NO_READING};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::card::{CardHead, monitor_card};
use super::memory_detail::fact_row;

pub const VOLUMES_TITLE: &str = "volumes";
pub const ACTIVITY_TITLE: &str = "activity";
pub const READING_ROW: &str = "Reading";
pub const WRITING_ROW: &str = "Writing";
pub const DISKS_NOTE: &str = "The fullest volume is listed first.";

const CARD_GAP: f64 = spacing::SHEET;
const PAGE_PAD: f64 = spacing::XL;
const BAR_THICKNESS: f32 = 6.0;

pub struct DisksDetail<'a> {
    pub sample: Option<&'a VitalsSample>,
    /// The controller's percent per volume, in the sample's order.
    pub meters: &'a Samples,
}

pub fn disk_bar_label(mount: &str) -> String {
    format!("disk {mount}")
}

/// Indices into `disks` by used fraction, largest first; a volume of no size goes last.
pub fn by_fullness(disks: &[DiskVolume]) -> Vec<usize> {
    let used = |index: usize| {
        let disk = &disks[index];
        format::fraction_percent(disk.used_bytes, disk.total_bytes).unwrap_or(-1.0)
    };
    let mut order: Vec<usize> = (0..disks.len()).collect();
    order.sort_by(|a, b| used(*b).total_cmp(&used(*a)));
    order
}

pub fn disks_detail<S: 'static>(data: &DisksDetail<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let cards: Vec<AnyView<S>> = vec![
        any(volumes_card::<S>(data, colors)),
        any(activity_card::<S>(data.sample, colors)),
        any(text(DISKS_NOTE).style(inked(&theme.type_scale.body_small, colors.fg_dim))),
    ];
    Padding(
        EdgeInsets::all(PAGE_PAD),
        column()
            .children(cards)
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

fn volume<S: 'static>(
    disk: &DiskVolume,
    index: usize,
    meters: &Samples,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let percent = format::fraction_percent(disk.used_bytes, disk.total_bytes);
    let tone = match percent.map(format::load_tone) {
        Some(LoadTone::Critical) => colors.error,
        _ => colors.cyan,
    };
    let head = row()
        .flex(
            1,
            text(disk.mount.clone())
                .style(
                    inked(&theme.type_scale.label_large, colors.fg).with_weight(FontWeight::MEDIUM),
                )
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(
            text(format::used_of_total(disk.used_bytes, disk.total_bytes))
                .style(inked(&theme.type_scale.body_small, colors.fg_muted)),
        )
        .child(
            text(percent.map_or_else(|| NO_READING.to_string(), format::percent))
                .style(inked(&theme.type_scale.label_large, tone).with_weight(FontWeight::BOLD)),
        )
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Center);
    column()
        .child(head)
        .child(
            meter(meters.slot(index))
                .thickness(BAR_THICKNESS)
                .color(tone)
                .track(colors.raised)
                .semantics(disk_bar_label(&disk.mount)),
        )
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn volumes_card<S: 'static>(data: &DisksDetail<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let disks = data.sample.map_or(&[][..], |s| s.disks.as_slice());
    let mut body: Vec<AnyView<S>> = Vec::new();
    for index in by_fullness(disks) {
        if !body.is_empty() {
            body.push(any(divider(colors.rule)));
        }
        body.push(any(volume::<S>(&disks[index], index, data.meters, colors)));
    }
    if body.is_empty() {
        body.push(any(
            text(NO_READING).style(inked(&theme.type_scale.label_large, colors.fg_faintest))
        ));
    }
    monitor_card(
        &CardHead {
            title: VOLUMES_TITLE,
            meta: (!disks.is_empty()).then(|| disks.len().to_string()),
            chevron: false,
        },
        column()
            .children(body)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

fn activity_card<S: 'static>(
    sample: Option<&VitalsSample>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let rate = |bps: Option<u64>| bps.map_or_else(|| NO_READING.to_string(), format::rate);
    monitor_card(
        &CardHead {
            title: ACTIVITY_TITLE,
            meta: None,
            chevron: false,
        },
        column()
            .child(fact_row::<S>(
                READING_ROW,
                rate(sample.and_then(|s| s.disk_read_bps)),
                false,
                colors,
            ))
            .child(divider(colors.rule))
            .child(fact_row::<S>(
                WRITING_ROW,
                rate(sample.and_then(|s| s.disk_write_bps)),
                false,
                colors,
            ))
            .cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_read_fullest_first_and_a_volume_of_no_size_last() {
        let disk = |used_bytes, total_bytes| DiskVolume {
            used_bytes,
            total_bytes,
            ..DiskVolume::default()
        };
        let disks = [disk(46, 100), disk(0, 0), disk(87, 100), disk(0, 100)];
        assert_eq!(by_fullness(&disks), [2, 0, 3, 1]);
    }
}
