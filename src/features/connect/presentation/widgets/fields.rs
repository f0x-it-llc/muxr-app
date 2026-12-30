//! The address and token fields: the splash's still ones and the phone page's.

use std::sync::Arc;

use frust::authoring::Color;
use frust::authoring::Size;
use frust::authoring::text::{FamilyName, FontFamily, GenericSlot, TextStyle};
use frust::{Get, SizedBox, Theme, View, flexible, icons, inflexible, text, text_input};

use super::keyring_dock::mono;
use super::{Live, backed, block_column, centered_row, h_gap, v_gap};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

/// `pub`: the exact string `tests/connect.rs`'s shaping suite measures.
pub const SERVER_URL_PLACEHOLDER: &str = "zelli.example.com:50051";
/// All letters: the control string the device rendered correctly.
pub const TOKEN_PLACEHOLDER: &str = "paste or scan a token";

pub const PHONE_ADDRESS_LABEL: &str = "SERVER ADDRESS";
pub const PHONE_TOKEN_LABEL: &str = "LOGIN TOKEN";
pub const PHONE_TOKEN_PLACEHOLDER: &str = "Paste a token";

const PHONE_INPUT_HEIGHT: f64 = 48.0;
const PHONE_INPUT_RADIUS: f64 = 11.0;
const PHONE_INPUT_PAD_Y: f64 = 6.0;
const PHONE_INPUT_TEXT: f32 = 14.0;
const PHONE_LABEL_TEXT: f32 = 10.0;
const PHONE_LABEL_TRACKING: f32 = 1.2;

/// The token input's own scan button; distinct from the QR button's label.
pub const SCAN_TOKEN_LABEL: &str = "Scan a token";
const SCAN_BOX: f64 = 44.0;
const SCAN_MARK: f64 = 20.0;

/// The splash's fields: they paint the placeholders and refuse input at full alpha.
pub(super) fn server_url_field<S: 'static>(
    theme: &Theme,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let input = still_input::<S>(theme, colors, SERVER_URL_PLACEHOLDER, false);
    still_field(theme, colors, "SERVER URL", input)
}

pub(super) fn token_field<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> + use<S> {
    let scan = icon_button(icons::SCAN_MARK, SCAN_TOKEN_LABEL, |_state: &mut S| {})
        .ink(colors.fg_muted)
        .icon_size(SCAN_MARK)
        .box_size(Size::new(SCAN_BOX, SCAN_BOX));
    let input = centered_row::<S>(vec![
        flexible(1, still_input::<S>(theme, colors, TOKEN_PLACEHOLDER, true)),
        inflexible(h_gap::<S>(spacing::SM)),
        inflexible(scan),
    ]);
    still_field(theme, colors, "LOGIN TOKEN", input)
}

/// `read_only`, not `enabled(false)`, which would also dim.
fn still_input<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    placeholder: &str,
    obscured: bool,
) -> impl View<S> + use<S> {
    text_input::<S, _>(String::new(), |_state: &mut S, _next: String| {})
        .placeholder(placeholder)
        .text_style(field_text_style(theme, colors.fg))
        .obscured(obscured)
        .read_only(true)
}

fn still_field<S: 'static, V: View<S>>(
    theme: &Theme,
    colors: &Palette,
    label: &str,
    input: V,
) -> impl View<S> + use<S, V> {
    backed(
        block_column::<S, _>((
            text(label).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
            v_gap::<S>(spacing::XS),
            input,
        )),
        colors,
    )
}

/// The label inks `error` while `invalid` is set: `TextInput` exposes no error state.
pub(super) fn phone_address_field<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: &Live,
) -> impl View<S> + use<S> {
    let controller = Arc::clone(&live.controller);
    let spec = PhoneField {
        label: PHONE_ADDRESS_LABEL,
        placeholder: SERVER_URL_PLACEHOLDER,
        value: controller.url.get(),
        invalid: controller.invalid.get(),
        error: controller.url_error.get(),
        obscured: false,
    };
    phone_field(theme, colors, spec, move |next| controller.set_url(next))
}

/// Obscuring hides the rendered glyphs, not the platform IME's suggestion strip, which
/// still surfaces the text as it is typed.
pub(super) fn phone_token_field<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: &Live,
) -> impl View<S> + use<S> {
    let controller = Arc::clone(&live.controller);
    let spec = PhoneField {
        label: PHONE_TOKEN_LABEL,
        placeholder: PHONE_TOKEN_PLACEHOLDER,
        value: controller.token.get().as_str().to_owned(),
        invalid: false,
        error: None,
        obscured: true,
    };
    phone_field(theme, colors, spec, move |next| controller.set_token(next))
}

struct PhoneField {
    label: &'static str,
    placeholder: &'static str,
    value: String,
    invalid: bool,
    error: Option<String>,
    obscured: bool,
}

fn phone_field<S: 'static, F: Fn(String) + 'static>(
    theme: &Theme,
    colors: &Palette,
    spec: PhoneField,
    on_change: F,
) -> impl View<S> + use<S, F> {
    let ink = if spec.invalid {
        colors.error
    } else {
        colors.fg_dim
    };
    let label = mono(theme, PHONE_LABEL_TEXT, ink).with_letter_spacing(PHONE_LABEL_TRACKING);
    let input = text_input::<S, _>(spec.value, move |_state: &mut S, next: String| {
        on_change(next)
    })
    .placeholder(spec.placeholder)
    .text_style(field_text_style(theme, colors.fg).with_size(PHONE_INPUT_TEXT))
    .obscured(spec.obscured)
    .padding(spacing::LG, PHONE_INPUT_PAD_Y)
    .background(colors.surface)
    .border_color(colors.hairline_strong)
    .border_width(HAIRLINE)
    .corner_radius(PHONE_INPUT_RADIUS);
    let error = spec.error.map(|message| {
        block_column::<S, _>((
            v_gap::<S>(spacing::XS),
            text(message).style(inked(&theme.type_scale.body_small, colors.error)),
        ))
    });
    block_column::<S, _>((
        text(spec.label).style(label),
        v_gap::<S>(spacing::SM),
        SizedBox::<S>(None, Some(PHONE_INPUT_HEIGHT)).child(input),
        error,
    ))
}

/// `pub` so `tests/connect.rs`'s shaping suite uses the real style, not a copy.
pub fn field_text_style(theme: &Theme, ink: Color) -> TextStyle {
    let mut style = inked(&theme.type_scale.body_medium, ink);
    style.family = field_font_family(&style.family);
    style
}

/// Appends a generic that resolves everywhere: `TextInputWidget` owns a private
/// `TextContext`, so the bundled faces never reach a field and `monospace` resolves to
/// nothing on Android, where parley then advances every digit a full em.
fn field_font_family(family: &FontFamily) -> FontFamily {
    let mut names: Vec<FamilyName> = match family {
        FontFamily::SystemUi => vec![FamilyName::Generic(GenericSlot::SystemUi)],
        FontFamily::Named(names) => names.iter().cloned().map(FamilyName::Named).collect(),
        FontFamily::NamedWithGeneric(names) => names.clone(),
    };
    names.push(FamilyName::Generic(GenericSlot::SansSerif));
    FontFamily::NamedWithGeneric(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fields_font_stack_always_ends_in_a_resolvable_generic() {
        let theme = frust_glyph::baseline();
        let style = field_text_style(&theme, Color::WHITE);
        let FontFamily::NamedWithGeneric(names) = &style.family else {
            panic!("a field's family must be a stack ending in a generic slot");
        };
        assert_eq!(
            names.last(),
            Some(&FamilyName::Generic(GenericSlot::SansSerif)),
            "got {names:?}"
        );
        assert!(
            names.contains(&FamilyName::Named("IBM Plex Mono".to_string())),
            "the bundled Glyph face is still preferred: {names:?}"
        );
        assert!(
            names.contains(&FamilyName::Generic(GenericSlot::Monospace)),
            "a platform monospace is still tried before the rescue: {names:?}"
        );
    }
}
