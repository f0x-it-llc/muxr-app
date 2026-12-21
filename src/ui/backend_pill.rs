//! The backend pill the phone's server strip and the workbench navigator share: a multiplexer's
//! mark, its label and its version on a rounded chip, in a sideways-scrolling strip.

use frust::authoring::text::FontWeight;
use frust::{
    Align, Alignment, AnyView, Axis, Color, CrossAxisAlignment, EdgeInsets, FlexChild, FlexView,
    Padding, ScrollAxis, SizedBox, View, any, colored_box, container, inflexible, item_strip,
    semantics, stack, text,
};

use crate::ui::backend_mark::{MarkKind, backend_mark};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

/// Design constants (Penpot 12 · Cockpit `chip`): pill radius, mark size, gap between chips.
const PILL_RADIUS: f64 = 14.0;
const PILL_MARK: f64 = 16.0;
const PILL_GAP: f64 = spacing::XS;
const PILL_PAD_X: f64 = spacing::SM;
const PILL_PAD_Y: f64 = 6.0;
const FADE_STEPS: usize = 7;
const FADE_STEP_W: f64 = 4.0;
const FADE_HEIGHT: f64 = 28.0;

/// One pill. Exposes `"<label> <version>"` as one semantics value.
pub fn backend_pill<S: 'static>(
    kind: MarkKind,
    label: &str,
    version: &str,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let mut label_style = inked(&theme.type_scale.body_small, colors.fg);
    label_style.weight = FontWeight::MEDIUM;
    let row = row_of(vec![
        inflexible(backend_mark::<S>(kind, PILL_MARK)),
        gap(spacing::XS),
        inflexible(text(label.to_string()).style(label_style)),
        gap(spacing::XS),
        inflexible(
            text(version.to_string()).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        ),
    ]);
    let pill = container(Padding(EdgeInsets::symmetric(PILL_PAD_X, PILL_PAD_Y), row))
        .fill(colors.raised)
        .border(colors.outline, 1.0)
        .radius(PILL_RADIUS);
    semantics(SizedBox::<S>(None, None).child(pill))
        .value(format!("{label} {version}"))
        .merged(true)
}

/// The pills in a sideways-scrolling strip; a stepped fade to `fade_to` over the right edge cues
/// that more can scroll.
pub fn backend_pill_strip<S: 'static>(pills: Vec<AnyView<S>>, fade_to: Color) -> impl View<S> {
    let strip = item_strip(pills.into_iter().enumerate())
        .axis(ScrollAxis::Horizontal)
        .gap(PILL_GAP)
        .hug_cross(true);
    stack()
        .child(strip)
        .child(Align(Alignment::new(1.0, 0.0), trailing_fade::<S>(fade_to)))
}

/// A stepped ramp from clear to `color`: the framework has no gradient fill.
fn trailing_fade<S: 'static>(color: Color) -> impl View<S> {
    let steps = (0..FADE_STEPS)
        .map(|step| {
            let alpha = (step + 1) as f32 / FADE_STEPS as f32;
            inflexible(
                colored_box::<S>()
                    .size(FADE_STEP_W, FADE_HEIGHT)
                    .fill(color.with_alpha(alpha)),
            )
        })
        .collect();
    row_of(steps)
}

fn row_of<S: 'static>(children: Vec<FlexChild<S>>) -> FlexView<S> {
    FlexView::new(Axis::Horizontal, children).cross_axis(CrossAxisAlignment::Center)
}

fn gap<S: 'static>(width: f64) -> FlexChild<S> {
    inflexible(SizedBox::<S>(Some(width), None))
}

/// [`backend_pill`] type-erased, for a strip built from a list.
pub fn backend_pill_any<S: 'static>(
    kind: MarkKind,
    label: &str,
    version: &str,
    colors: &Palette,
) -> AnyView<S> {
    any(backend_pill::<S>(kind, label, version, colors))
}
