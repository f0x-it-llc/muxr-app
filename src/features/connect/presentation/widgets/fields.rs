//! The phone form's address and token fields. Without a [`Live`] (the splash) they only paint.

use std::sync::Arc;

use frust::authoring::Color;
use frust::authoring::text::{FamilyName, FontFamily, GenericSlot, TextStyle};
use frust::{Get, SizedBox, Theme, View, text, text_input};

use super::keyring_dock::mono;
use super::{Live, block_column, v_gap};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;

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

/// The label inks `error` while `invalid` is set: `TextInput` exposes no error state.
pub(super) fn phone_address_field<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let controller = live.map(|live| Arc::clone(&live.controller));
    let form = controller.as_deref();
    let spec = PhoneField {
        label: PHONE_ADDRESS_LABEL,
        placeholder: SERVER_URL_PLACEHOLDER,
        value: form.map(|form| form.url.get()).unwrap_or_default(),
        invalid: form.is_some_and(|form| form.invalid.get()),
        error: form.and_then(|form| form.url_error.get()),
        obscured: false,
        read_only: form.is_none(),
    };
    phone_field(theme, colors, spec, move |next| {
        if let Some(controller) = &controller {
            controller.set_url(next);
        }
    })
}

/// Obscuring hides the rendered glyphs, not the platform IME's suggestion strip, which
/// still surfaces the text as it is typed.
pub(super) fn phone_token_field<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let controller = live.map(|live| Arc::clone(&live.controller));
    let form = controller.as_deref();
    let spec = PhoneField {
        label: PHONE_TOKEN_LABEL,
        placeholder: PHONE_TOKEN_PLACEHOLDER,
        value: form
            .map(|form| form.token.get().as_str().to_owned())
            .unwrap_or_default(),
        invalid: false,
        error: None,
        obscured: true,
        read_only: form.is_none(),
    };
    phone_field(theme, colors, spec, move |next| {
        if let Some(controller) = &controller {
            controller.set_token(next);
        }
    })
}

struct PhoneField {
    label: &'static str,
    placeholder: &'static str,
    value: String,
    invalid: bool,
    error: Option<String>,
    obscured: bool,
    /// Not `enabled(false)`, which would also dim.
    read_only: bool,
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
    .read_only(spec.read_only)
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
