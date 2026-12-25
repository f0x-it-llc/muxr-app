//! The network route's cards: the range chips, the primary interface's rates over their history,
//! then its name, address and totals. Page-agnostic: the sample and chart handles in, a range
//! request out.

use std::rc::Rc;

use frust::{
    AnyView, Color, CrossAxisAlignment, EdgeInsets, Padding, View, any, column, divider, row, text,
};
use frust_charts::{Corner, PlotStyle, Series, SeriesStyle, YDomain, time_series};
use frust_glyph::empty_state;

use crate::features::monitor::domain::entities::{
    HistoryRange, NetInterface, SeriesKind, VitalsHistory, VitalsSample,
};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::card::{CardHead, legend_dot, monitor_card, reading};
use super::cpu_detail::{range_row, span_label};
use super::memory_detail::fact_row;

pub const TRAFFIC_TITLE: &str = "traffic";
pub const NETWORK_FACTS_TITLE: &str = "details";
pub const NETWORK_HISTORY_LABEL: &str = "network history";
pub const DOWN_LABEL: &str = "down";
pub const UP_LABEL: &str = "up";
pub const INTERFACE_ROW: &str = "Interface";
pub const ADDRESS_ROW: &str = "Address";
pub const SINCE_BOOT_ROW: &str = "Since boot";
pub const NO_NETWORK_TITLE: &str = "No network data from this server";

const CARD_GAP: f64 = spacing::SHEET;
const PAGE_PAD: f64 = spacing::XL;
const CHART_HEIGHT: f32 = 130.0;
const CHART_GRID: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
const CORNER_LABEL_SIZE: f32 = 9.0;
const CHART_NOW: &str = "now";

/// A fetched range as receive and transmit series; a direction the server left out is all gaps.
pub fn network_range_series(history: &VitalsHistory) -> Option<(Series, Series)> {
    let rx = history.series(SeriesKind::NetRxBps);
    let tx = history.series(SeriesKind::NetTxBps);
    let slots = rx.or(tx)?.len().max(1);
    let loaded = |values: Option<&[Option<f32>]>| {
        let series = Series::new(slots);
        series.replace(values.map_or_else(|| vec![None; slots], <[_]>::to_vec));
        series
    };
    Some((loaded(rx), loaded(tx)))
}

pub struct NetworkDetail<'a> {
    pub sample: Option<&'a VitalsSample>,
    pub selected: HistoryRange,
    pub shown: HistoryRange,
    pub rx: &'a Series,
    pub tx: &'a Series,
}

/// A sample without an interface is the empty state; before the first sample the cards read dashes.
pub fn network_detail<S: 'static>(
    data: &NetworkDetail<'_>,
    on_range: Rc<dyn Fn(HistoryRange)>,
    colors: &Palette,
) -> AnyView<S> {
    let net = data.sample.and_then(|sample| sample.net.as_ref());
    if data.sample.is_some() && net.is_none() {
        return any(Padding(
            EdgeInsets::all(PAGE_PAD),
            empty_state(NO_NETWORK_TITLE, ""),
        ));
    }
    let cards: Vec<AnyView<S>> = vec![
        any(range_row::<S>(data.selected, on_range, colors)),
        any(traffic_card::<S>(data, net, colors)),
        any(facts_card::<S>(net, colors)),
    ];
    any(Padding(
        EdgeInsets::all(PAGE_PAD),
        column()
            .children(cards)
            .gap(CARD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    ))
}

/// One direction's big rate under its name, the dot keying its line in the chart.
fn rate_readout<S: 'static>(
    name: &str,
    bps: Option<u64>,
    key: Color,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let (value, unit) = bps.map_or_else(|| (NO_READING.to_string(), ""), format::rate_parts);
    column()
        .child(
            row()
                .child(legend_dot(key))
                .child(
                    text(name.to_string())
                        .style(inked(&theme.type_scale.body_small, colors.fg_muted)),
                )
                .gap(spacing::TIGHT)
                .cross_axis(CrossAxisAlignment::Center),
        )
        .child(reading(&value, unit, colors.fg, colors))
        .gap(spacing::MICRO)
        .cross_axis(CrossAxisAlignment::Start)
}

fn traffic_card<S: 'static>(
    data: &NetworkDetail<'_>,
    net: Option<&NetInterface>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let (rx, tx) = (net.and_then(|n| n.rx_bps), net.and_then(|n| n.tx_bps));
    let rates = row()
        .flex(1, rate_readout::<S>(DOWN_LABEL, rx, colors.cyan, colors))
        .flex(1, rate_readout::<S>(UP_LABEL, tx, colors.fg_muted, colors))
        .gap(spacing::LG)
        .cross_axis(CrossAxisAlignment::Start);
    let span = span_label(data.shown);
    let spoken = |bps: Option<u64>| bps.map_or_else(|| NO_READING.to_string(), format::rate);
    let chart = time_series::<S>()
        .series(data.rx.clone(), SeriesStyle::color(colors.cyan))
        .series(data.tx.clone(), SeriesStyle::color(colors.fg_muted))
        .domain(YDomain::auto_from_zero())
        .style(PlotStyle::Area)
        .grid(CHART_GRID.to_vec())
        .grid_color(colors.rule)
        .label(Corner::BottomLeft, span)
        .label(Corner::BottomRight, CHART_NOW)
        .label_style(CORNER_LABEL_SIZE, colors.fg_faintest)
        .height(CHART_HEIGHT)
        .semantics(NETWORK_HISTORY_LABEL)
        .semantic_value(format!(
            "down {}, up {}, last {span}",
            spoken(rx),
            spoken(tx)
        ));
    monitor_card(
        &CardHead {
            title: TRAFFIC_TITLE,
            meta: Some(format!("last {span}")),
            chevron: false,
        },
        column()
            .child(rates)
            .child(chart)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

fn facts_card<S: 'static>(net: Option<&NetInterface>, colors: &Palette) -> impl View<S> + use<S> {
    let dash = || NO_READING.to_string();
    let name = net.map_or_else(dash, |n| n.name.clone());
    let mut body: Vec<AnyView<S>> = vec![any(fact_row::<S>(INTERFACE_ROW, name, false, colors))];
    if let Some(address) = net.and_then(|n| n.address.clone()) {
        body.push(any(divider(colors.rule)));
        body.push(any(fact_row::<S>(ADDRESS_ROW, address, false, colors)));
    }
    let totals = net.map_or_else(dash, |n| {
        format::traffic_totals(n.rx_total_bytes, n.tx_total_bytes)
    });
    body.push(any(divider(colors.rule)));
    body.push(any(fact_row::<S>(SINCE_BOOT_ROW, totals, false, colors)));
    monitor_card(
        &CardHead {
            title: NETWORK_FACTS_TITLE,
            meta: None,
            chevron: false,
        },
        column()
            .children(body)
            .cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_keeps_both_directions_on_one_slot_count() {
        let history = VitalsHistory {
            series: vec![(SeriesKind::NetRxBps, vec![Some(1.0), None, Some(3.0)])],
            ..VitalsHistory::default()
        };
        let (rx, tx) = network_range_series(&history).expect("a network history");
        assert_eq!((rx.len(), tx.len()), (3, 3));
        assert_eq!(tx.max(), None);
        assert!(network_range_series(&VitalsHistory::default()).is_none());
    }
}
