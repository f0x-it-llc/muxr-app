//! The phone's settings cards: one per group of rows.

use frust::{
    AnyView, Axis, CrossAxisAlignment, EdgeInsets, FlexView, Padding, View, any, inflexible,
};
use frust_glyph::glyph_card;

use crate::ui::palette::Palette;
use crate::ui::spacing;

use super::rows::group_label;

fn group_card<S: 'static>(
    label: &str,
    rows: Vec<AnyView<S>>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    glyph_card::<S>().title(group_label(label, colors)).desc(
        FlexView::new(Axis::Vertical, rows.into_iter().map(inflexible).collect())
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

/// One phone card: a captioned group, or with no label a bare run of rows.
pub(in super::super) fn section_card<S: 'static>(
    label: Option<&str>,
    rows: Vec<AnyView<S>>,
    colors: &Palette,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    let card = match label {
        Some(label) => any(group_card(label, rows, colors)),
        None => any(glyph_card::<S>().desc(
            FlexView::new(Axis::Vertical, rows.into_iter().map(inflexible).collect())
                .cross_axis(CrossAxisAlignment::Stretch),
        )),
    };
    any(Padding(
        EdgeInsets::symmetric(spacing::BASE, spacing::SM),
        card,
    ))
}
