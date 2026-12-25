//! The workbench connect card's form: the same controller wiring as the phone fields, drawn
//! straight onto the card surface. Under `None` for [`Live`] (the splash) it only paints.

use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::Color;
use frust::authoring::text::TextStyle;
use frust::{
    Align, Alignment, EdgeInsets, Get, Padding, SizedBox, Theme, View, checkbox, container,
    flexible, icon, icons, inflexible, text, text_input,
};

use super::fields::{
    SCAN_TOKEN_LABEL, SERVER_URL_PLACEHOLDER, TOKEN_PLACEHOLDER, field_text_style,
};
use super::keyring_dock::{mono, press_target};
use super::workbench::{BIOMETRIC_CAPTION, URL_HINT};
use super::{Live, block_column, centered_row, v_gap};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;

const REMEMBER_LABEL: &str = "Remember for 4 weeks";

const INPUT_HEIGHT: f64 = 44.0;
const INPUT_RADIUS: f64 = 9.0;
const INPUT_PAD_Y: f64 = 6.0;
const INPUT_TEXT: f32 = 13.0;
const LABEL_TEXT: f32 = 10.0;
const LABEL_TRACKING: f32 = 1.2;
const HINT_TEXT: f32 = 11.0;
const HINT_LINE: f32 = 17.0;
const ERROR_TEXT: f32 = 12.0;
const SCAN_BOX: f64 = 36.0;
const SCAN_MARK: f64 = 18.0;

fn field_label<S: 'static>(
    theme: &Theme,
    copy: &str,
    ink: frust::authoring::Color,
) -> impl View<S> {
    block_column::<S, _>((
        text(copy).style(mono(theme, LABEL_TEXT, ink).with_letter_spacing(LABEL_TRACKING)),
        v_gap::<S>(spacing::SM),
    ))
}

struct InputOptions {
    obscured: bool,
    read_only: bool,
    /// The input draws its own fill and border; off when a frame around it draws them.
    chrome: bool,
}

fn input<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    value: String,
    placeholder: &str,
    options: InputOptions,
    on_change: impl Fn(String) + 'static,
) -> impl View<S> {
    let style: TextStyle = field_text_style(theme, colors.fg).with_size(INPUT_TEXT);
    let (fill, border) = if options.chrome {
        (colors.void, HAIRLINE)
    } else {
        (Color::TRANSPARENT, 0.0)
    };
    SizedBox::<S>(None, Some(INPUT_HEIGHT)).child(
        text_input::<S, _>(value, move |_state: &mut S, next: String| on_change(next))
            .placeholder(placeholder)
            .text_style(style)
            .obscured(options.obscured)
            .read_only(options.read_only)
            .padding(spacing::BASE, INPUT_PAD_Y)
            .background(fill)
            .border_color(colors.hairline_strong)
            .border_width(border)
            .corner_radius(INPUT_RADIUS),
    )
}

/// The label, the input, a validation line when there is one, and the port hint.
pub(super) fn url_group<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let invalid = live.is_some_and(|live| live.controller.invalid.get());
    let value = live
        .map(|live| live.controller.url.get())
        .unwrap_or_default();
    let error = live.and_then(|live| live.controller.url_error.get());
    let controller = live.map(|live| Arc::clone(&live.controller));
    let ink = if invalid { colors.error } else { colors.fg_dim };
    let options = InputOptions {
        obscured: false,
        read_only: live.is_none(),
        chrome: true,
    };
    let field = input::<S>(
        theme,
        colors,
        value,
        SERVER_URL_PLACEHOLDER,
        options,
        move |next| {
            if let Some(controller) = &controller {
                controller.set_url(next);
            }
        },
    );
    let error = error.map(|message| {
        block_column::<S, _>((
            v_gap::<S>(spacing::XS),
            text(message).style(mono(theme, ERROR_TEXT, colors.error)),
        ))
    });
    let hint = mono(theme, HINT_TEXT, colors.fg_dim)
        .with_line_height(frust::authoring::text::LineHeight::Absolute(HINT_LINE));
    block_column::<S, _>((
        field_label::<S>(theme, "SERVER URL", ink),
        field,
        error,
        v_gap::<S>(spacing::SM),
        text(URL_HINT).style(hint),
    ))
}

/// The token input and its scan button side by side in one input frame, so a long token stops
/// short of the button.
pub(super) fn token_group<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let value = live
        .map(|live| live.controller.token.get().as_str().to_owned())
        .unwrap_or_default();
    let controller = live.map(|live| Arc::clone(&live.controller));
    let options = InputOptions {
        obscured: true,
        read_only: live.is_none(),
        chrome: false,
    };
    let field = input::<S>(
        theme,
        colors,
        value,
        TOKEN_PLACEHOLDER,
        options,
        move |next| {
            if let Some(controller) = &controller {
                controller.set_token(next);
            }
        },
    );
    let on_scan = live.map(|live| Rc::clone(&live.on_scan));
    let face = container(Align(
        Alignment::CENTER,
        icon(icons::SCAN_MARK)
            .size(SCAN_MARK)
            .color(colors.fg_muted),
    ))
    .fill(colors.void);
    let scan = press_target(
        SizedBox::<S>(Some(SCAN_BOX), Some(SCAN_BOX)).child(face),
        SCAN_TOKEN_LABEL.to_string(),
        INPUT_RADIUS,
        colors.fg_muted,
        on_scan.map(|on_scan| Rc::new(move |_state: &mut S| on_scan()) as Rc<dyn Fn(&mut S)>),
    );
    let framed = container(Padding(
        EdgeInsets {
            left: 0.0,
            top: 0.0,
            right: spacing::TIGHT,
            bottom: 0.0,
        },
        centered_row::<S>(vec![flexible(1, field), inflexible(scan)]),
    ))
    .fill(colors.void)
    .border(colors.hairline_strong, HAIRLINE)
    .radius(INPUT_RADIUS);
    block_column::<S, _>((
        field_label::<S>(theme, "LOGIN TOKEN", colors.fg_dim),
        SizedBox::<S>(None, Some(INPUT_HEIGHT)).child(framed),
    ))
}

pub(super) fn remember_check<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let remembered = live.is_none_or(|live| live.controller.remember.get());
    let controller = live.map(|live| Arc::clone(&live.controller));
    let check = checkbox::<S, _>(
        remembered,
        REMEMBER_LABEL,
        move |_state: &mut S, _requested: bool| {
            if let Some(controller) = &controller {
                controller.toggle_remember();
            }
        },
    );
    centered_row::<S>(vec![
        flexible(1, check),
        inflexible(text(BIOMETRIC_CAPTION).style(mono(theme, HINT_TEXT, colors.fg_dim))),
    ])
}
