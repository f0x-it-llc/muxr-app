//! Lives under `widgets` so [`super::tablet`] and the page both import it from below.

use frust::{
    Align, Alignment, AnyView, Axis, CrossAxisAlignment, EdgeInsets, Either, FlexView, Padding,
    SizedBox, View, WindowMetrics, any, column, inflexible, safe_area, scroll_view, use_context,
};

use crate::responsive::Responsive;
use crate::ui::spacing;

pub const CONNECT_CLAMP_WIDTH: f64 = 520.0;
/// Not [`Alignment::CENTER`]: the splash assembles into a bounded `Stack` layer, where
/// `CENTER` would trade this clamp's horizontal jump for a vertical one.
const CLAMP_ALIGNMENT: Alignment = Alignment { x: 0.0, y: -1.0 };
/// The splash's arrangement of its own pieces.
pub fn connect_layout<S: 'static>(pieces: Vec<AnyView<S>>) -> AnyView<S> // erasure: keep stored view table/registry
{
    let layer = safe_area(Padding(
        EdgeInsets::symmetric(spacing::SHEET, spacing::HERO),
        gapped(pieces, spacing::SHEET),
    ));
    // `None` (no shell metrics yet, or a bare test harness) takes the narrow branch.
    let wide_clamp = Responsive::of(use_context::<WindowMetrics>()).wide_clamp;
    any(clamped(layer, wide_clamp))
}

/// The phone page: the form scrolls over a foot that stays at the bottom edge.
pub(crate) fn phone_layout<S: 'static>(
    pieces: Vec<AnyView<S>>,
    foot: Option<impl View<S>>,
    wide_clamp: bool,
) -> impl View<S> {
    let form = Padding(
        EdgeInsets {
            left: spacing::XXL,
            top: spacing::SM,
            right: spacing::XXL,
            bottom: spacing::XL,
        },
        gapped(pieces, spacing::XL),
    );
    let mut page = column()
        .flex(1, scroll_view(clamped(form, wide_clamp)))
        .cross_axis(CrossAxisAlignment::Stretch);
    if let Some(foot) = foot {
        let foot = Padding(EdgeInsets::symmetric(spacing::XXL, spacing::MICRO), foot);
        page = page.child(clamped(foot, wide_clamp));
    }
    page
}

fn clamped<S: 'static>(layer: impl View<S>, wide_clamp: bool) -> impl View<S> {
    if wide_clamp {
        Either::Right(clamp(layer))
    } else {
        Either::Left(layer)
    }
}

pub(super) fn clamp<S: 'static>(child: impl View<S>) -> impl View<S> {
    Align(
        CLAMP_ALIGNMENT,
        SizedBox::<S>(Some(CONNECT_CLAMP_WIDTH), None).child(child),
    )
}

pub(super) fn gapped<S: 'static>(pieces: Vec<AnyView<S>>, gap: f64) -> FlexView<S> {
    let mut children = Vec::with_capacity(pieces.len() * 2);
    for (index, piece) in pieces.into_iter().enumerate() {
        if index > 0 {
            children.push(inflexible(SizedBox::<S>(None, Some(gap))));
        }
        children.push(inflexible(piece));
    }
    FlexView::new(Axis::Vertical, children).cross_axis(CrossAxisAlignment::Stretch)
}
