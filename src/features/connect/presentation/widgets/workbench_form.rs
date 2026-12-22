//! The workbench connect card's form: the same controller wiring as the phone fields, drawn
//! straight onto the card surface. Under `None` for [`Live`] (the splash) it only paints.

use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::text::{FontWeight, TextStyle};
use frust::authoring::{Color, Role};
use frust::{
    Align, Alignment, AnyView, ButtonStyle, EdgeInsets, Get, IconSource, Padding, SizedBox, Theme,
    View, any, button, checkbox, colored_box, container, flexible, icon, icons, inflexible, stack,
    text, text_input,
};
use frust_glyph::{BadgeVariant, badge};

use super::fields::{SERVER_URL_PLACEHOLDER, TOKEN_PLACEHOLDER, field_text_style};
use super::keyring_dock::{mono, press_target};
use super::pairing::{pairing_banner, pairing_chrome};
use super::trust::{PAIRED_CAPTION, PINNED_CAPTION};
use super::workbench::{BIOMETRIC_CAPTION, CONNECT_LABEL, URL_HINT};
use super::{Live, block_column, centered_row, h_gap, v_gap};
use crate::connection::TrustMode;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;

/// The token input's own scan button; distinct from the QR button's label.
pub const SCAN_TOKEN_LABEL: &str = "Scan a token";
const REMEMBER_LABEL: &str = "Remember for 4 weeks";
const INSECURE_CHIP: &str = "insecure";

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
const ROW_HEIGHT: f64 = 44.0;
const RING: f64 = 16.0;
const RING_SELECTED: f64 = 5.0;
const RING_IDLE: f64 = 1.5;
const SELECTED_BORDER_ALPHA: f32 = 0.5;
const SELECTED_WASH_ALPHA: f32 = 0.08;
const ACTION_HEIGHT: f64 = 48.0;
const QR_MARK: f64 = 18.0;
const QR_INSET: f64 = spacing::XL;

/// Three finder squares and a scatter of modules on the 24px design box.
const QR_ICON: IconSource = IconSource {
    d: "M 3 3 h 8 v 8 h -8 Z m 2 2 v 4 h 4 v -4 Z m 8 -2 h 8 v 8 h -8 Z m 2 2 v 4 h 4 v -4 Z M 3 13 h 8 v 8 h -8 Z m 2 2 v 4 h 4 v -4 Z m 8 -2 h 3 v 3 h -3 Z m 5 0 h 3 v 3 h -3 Z m -5 5 h 3 v 3 h -3 Z m 5 0 h 3 v 3 h -3 Z",
    design: 24.0,
};

const TRUST_OPTIONS: [(TrustMode, &str); 2] = [
    (TrustMode::System, "Public domain (CA)"),
    (TrustMode::NoVerification, "Trust anyway"),
];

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

pub(super) fn trust_group<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let selected = live.map_or(TrustMode::System, |live| live.controller.trust_mode.get());
    let mut rows: Vec<AnyView<S>> = vec![any(field_label::<S>(theme, "TRUST", colors.fg_dim))];
    for (index, (mode, label)) in TRUST_OPTIONS.into_iter().enumerate() {
        if index > 0 {
            rows.push(any(v_gap::<S>(spacing::SM)));
        }
        rows.push(any(trust_row(
            theme,
            colors,
            mode,
            label,
            selected == mode,
            live,
        )));
    }
    if TRUST_OPTIONS.iter().all(|(mode, _)| *mode != selected) {
        let caption = if pairing_chrome(live).is_some() {
            PAIRED_CAPTION
        } else {
            PINNED_CAPTION
        };
        rows.push(any(v_gap::<S>(spacing::SM)));
        rows.push(any(text(caption).style(mono(
            theme,
            HINT_TEXT,
            colors.fg_dim,
        ))));
    }
    block_column::<S, _>(rows)
}

/// The press target lies under the row's content, so a tap anywhere on the row selects it.
fn trust_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    mode: TrustMode,
    label: &'static str,
    selected: bool,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let (fill, border, ring_ink, ring_width) = if selected {
        (
            Some(colors.amber.with_alpha(SELECTED_WASH_ALPHA)),
            colors.amber.with_alpha(SELECTED_BORDER_ALPHA),
            colors.amber,
            RING_SELECTED,
        )
    } else {
        (None, colors.hairline, colors.fg_muted, RING_IDLE)
    };
    let mut face = colored_box::<S>()
        .size(f64::INFINITY, ROW_HEIGHT)
        .radius(INPUT_RADIUS)
        .border(border, HAIRLINE);
    if let Some(fill) = fill {
        face = face.fill(fill);
    }
    let controller = live.map(|live| Arc::clone(&live.controller));
    let on_press = controller.map(|controller| {
        Rc::new(move |_state: &mut S| controller.select_trust_mode(mode)) as Rc<dyn Fn(&mut S)>
    });
    let background = press_target(
        face,
        label.to_string(),
        INPUT_RADIUS,
        colors.fg_muted,
        on_press,
    )
    .role(Role::RadioButton)
    .selected(selected);
    let ring = colored_box::<S>()
        .size(RING, RING)
        .radius(RING / 2.0)
        .border(ring_ink, ring_width);
    // A row hugs its tallest child, so the strut is what centres the rest in the 44px target.
    let mut items = vec![
        inflexible(v_gap::<S>(ROW_HEIGHT)),
        inflexible(h_gap::<S>(spacing::BASE)),
        inflexible(ring),
        inflexible(h_gap::<S>(spacing::MD)),
        flexible(
            1,
            text(label).style(mono(theme, INPUT_TEXT, colors.fg).with_weight(FontWeight::MEDIUM)),
        ),
    ];
    if mode == TrustMode::NoVerification {
        items.push(inflexible(badge(INSECURE_CHIP, BadgeVariant::Warning)));
    }
    items.push(inflexible(h_gap::<S>(spacing::BASE)));
    stack().child(background).child(centered_row::<S>(items))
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

/// The QR button and `Connect →` side by side; a stashed pairing's pinned CTA rides above them.
/// `button` paints a label only, so the QR mark is laid over the button's leading edge.
pub(super) fn card_actions<S: 'static, Q: View<S>>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
    qr: Q,
) -> impl View<S> + use<S, Q> {
    let busy = live.is_some_and(|live| live.controller.busy());
    let on_connect = live.map(|live| Rc::clone(&live.on_connect));
    let connect = SizedBox::<S>(None, Some(ACTION_HEIGHT)).child(
        button(CONNECT_LABEL, move |_state: &mut S| {
            if let Some(on_connect) = &on_connect {
                on_connect();
            }
        })
        .style(ButtonStyle::Primary)
        .label_alignment(Alignment::CENTER)
        .loading(busy),
    );
    let mark = Align(
        Alignment { x: -1.0, y: 0.0 },
        Padding(
            EdgeInsets {
                left: QR_INSET,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            },
            icon(QR_ICON).size(QR_MARK).color(colors.fg),
        ),
    );
    let qr = SizedBox::<S>(None, Some(ACTION_HEIGHT)).child(
        stack()
            .child(SizedBox::<S>(Some(f64::INFINITY), Some(ACTION_HEIGHT)).child(qr))
            .child(mark),
    );
    let actions = centered_row::<S>(vec![
        flexible(1, qr),
        inflexible(h_gap::<S>(spacing::MD)),
        flexible(1, connect),
    ]);
    let pinned = pairing_chrome(live).map(|pairing| {
        let on_connect_pinned = live.map(|live| Rc::clone(&live.on_connect_pinned));
        block_column::<S, _>((
            pairing_banner(theme, colors, pairing),
            v_gap::<S>(spacing::MD),
            SizedBox::<S>(None, Some(ACTION_HEIGHT)).child(
                button(pairing.connect_label(), move |_state: &mut S| {
                    if let Some(on_connect_pinned) = &on_connect_pinned {
                        on_connect_pinned();
                    }
                })
                .label_alignment(Alignment::CENTER)
                .loading(busy),
            ),
            v_gap::<S>(spacing::MD),
        ))
    });
    block_column::<S, _>((pinned, actions))
}
