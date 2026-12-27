//! The group header the phone session list and the tablet sidebar share: a multiplexer's mark
//! and its name.

use frust::authoring::text::FontWeight;
use frust::{
    CrossAxisAlignment, EdgeInsets, MainAxisAlignment, Padding, SizedBox, View, column, row,
    semantics, text,
};

use crate::ui::backend_mark::{MarkKind, backend_mark};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

/// Design constants: the mark's size and the section headers' type metrics.
const MARK_SIZE: f64 = 16.0;
/// How far a row under the header sits in, so its name starts under the multiplexer's.
pub const GROUP_INDENT: f64 = MARK_SIZE + spacing::SM;
const NAME_SIZE: f32 = 10.0;
const NAME_TRACKING: f32 = 1.2;

/// A `height` high header, inset by `pad_x`. Reads as the multiplexer's name, once: the mark is
/// decorative.
pub fn backend_header<S: 'static>(
    kind: MarkKind,
    height: f64,
    pad_x: f64,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let name = text(kind.label().to_ascii_uppercase())
        .style(inked(&theme.type_scale.label_small, colors.fg_dim).with_size(NAME_SIZE))
        .weight(FontWeight::MEDIUM)
        .letter_spacing(NAME_TRACKING)
        .heading(2);
    let line = row::<S>()
        .child(semantics(backend_mark::<S>(kind, MARK_SIZE)).hidden(true))
        .child(SizedBox::<S>(Some(spacing::SM), None))
        .child(name)
        .cross_axis(CrossAxisAlignment::Center);
    // The column does the vertical centring: a fixed-height box around a centred row does not.
    SizedBox::<S>(None, Some(height)).child(Padding(
        EdgeInsets::symmetric(pad_x, 0.0),
        column().child(line).main_axis(MainAxisAlignment::Center),
    ))
}
