//! The monitor card: a surface box with its title, and an optional meta label, sitting on the top
//! border, and an optional trailing chevron. Page-agnostic: data in, no page state.

use std::rc::Rc;

use frust::{
    Color, CrossAxisAlignment, EdgeInsets, Either, GestureDetector, Padding, SizedBox, Stack, View,
    colored_box, column, container, icon, icons, row, semantics, text,
};

use crate::ui::paint::{HAIRLINE, RADIUS_FULL};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

/// Half the title chip's line height: the border runs through the chip's middle.
const TITLE_DROP: f64 = 7.0;
const TITLE_INSET: f64 = spacing::MD;
const CHIP_PAD: f64 = spacing::XS;
const BODY_PAD: f64 = spacing::LG;
const BODY_TOP: f64 = spacing::XL;
const CHEVRON: f64 = 16.0;
const LEGEND_DOT: f64 = 6.0;

pub struct CardHead<'a> {
    pub title: &'a str,
    pub meta: Option<String>,
    pub chevron: bool,
}

fn chip<S: 'static>(label: &str, ink: Color, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    container(Padding(
        EdgeInsets::symmetric(CHIP_PAD, 0.0),
        text(label.to_uppercase()).style(inked(&theme.type_scale.label_small, ink)),
    ))
    .fill(colors.base)
}

pub fn monitor_card<S: 'static, V: View<S>>(
    head: &CardHead<'_>,
    body: V,
    colors: &Palette,
) -> impl View<S> + use<S, V> {
    let theme = active_theme();
    let content = if head.chevron {
        Either::Left(
            row()
                .flex(1, body)
                .child(
                    icon(icons::CHEVRON_RIGHT)
                        .size(CHEVRON)
                        .color(colors.fg_faintest),
                )
                .cross_axis(CrossAxisAlignment::Start),
        )
    } else {
        Either::Right(body)
    };
    let boxed = Padding(
        EdgeInsets {
            left: 0.0,
            top: TITLE_DROP,
            right: 0.0,
            bottom: 0.0,
        },
        container(Padding(
            EdgeInsets {
                left: BODY_PAD,
                top: BODY_TOP,
                right: BODY_PAD,
                bottom: BODY_PAD,
            },
            content,
        ))
        .fill(colors.surface)
        .border(colors.outline, HAIRLINE)
        .radius(theme.shape.medium),
    );
    let mut heading = row().child(chip(head.title, colors.fg_dim, colors));
    if let Some(meta) = &head.meta {
        heading = heading.flex(1, SizedBox::<S>(None, Some(0.0))).child(chip(
            meta,
            colors.fg_faintest,
            colors,
        ));
    }
    Stack((
        full_width(boxed),
        full_width(Padding(EdgeInsets::symmetric(TITLE_INSET, 0.0), heading)),
    ))
}

fn full_width<S: 'static, V: View<S>>(child: V) -> impl View<S> + use<S, V> {
    SizedBox::<S>(Some(f64::INFINITY), None).child(child)
}

/// The whole card as one tap target, its texts still reachable under the labelled group.
pub fn tappable_card<S: 'static, V: View<S>>(
    card: V,
    label: &str,
    on_tap: Rc<dyn Fn()>,
) -> impl View<S> + use<S, V> {
    semantics(GestureDetector(card).on_tap(move |_: &mut S| on_tap()))
        .label(label.to_string())
        .tappable(true)
        .merged(false)
}

/// A big reading in `ink` with its unit dimmed beside it.
pub fn reading<S: 'static>(
    value: &str,
    unit: &str,
    ink: Color,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let mut line = row()
        .child(text(value.to_string()).style(inked(&theme.type_scale.headline_medium, ink)))
        .cross_axis(CrossAxisAlignment::Center)
        .gap(spacing::MICRO);
    if !unit.is_empty() {
        line = line.child(
            text(unit.to_string()).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        );
    }
    line
}

/// An uppercase micro label above a value line.
pub fn key_value<S: 'static, V: View<S>>(
    key: &str,
    value: V,
    colors: &Palette,
) -> impl View<S> + use<S, V> {
    let theme = active_theme();
    column()
        .child(text(key.to_uppercase()).style(inked(&theme.type_scale.label_small, colors.fg_dim)))
        .child(value)
        .gap(spacing::MICRO)
        .cross_axis(CrossAxisAlignment::Start)
}

pub fn legend_dot<S: 'static>(color: Color) -> impl View<S> + use<S> {
    colored_box::<S>()
        .size(LEGEND_DOT, LEGEND_DOT)
        .radius(RADIUS_FULL)
        .fill(color)
}
