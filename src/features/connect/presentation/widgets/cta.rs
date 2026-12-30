//! The primary button, the pinned pairing button above it, and the failure notice above both.

use std::rc::Rc;

use frust::authoring::text::{FontWeight, TextStyle};
use frust::{Alignment, ButtonStyle, ButtonView, SizedBox, Theme, View, button};

use super::super::controller::ConnectFailure;
use super::keyring_dock::{TRY_AGAIN_LABEL, mono};
use super::pairing::{pairing_banner, pairing_chrome};
use super::{Live, block_column, v_gap};
use crate::connection::{ConnectStep, FailureKind};
use crate::ui::notice::{NoticeSpec, NoticeTone, notice};
use crate::ui::palette::Palette;
use crate::ui::spacing;

/// The splash's label.
pub const CONNECT_LABEL: &str = "→ connect";
pub const PHONE_CONNECT_LABEL: &str = "Connect";

/// `ButtonWidget`'s own padding lands short of the platform minimum tap target here.
const CTA_HEIGHT: f64 = 44.0;
pub(super) const PHONE_ACTION_HEIGHT: f64 = 52.0;
pub(super) const PHONE_ACTION_RADIUS: f64 = 14.0;
const PHONE_LABEL_TEXT: f32 = 15.0;

/// The label shape and radius a surface asks for; `None` keeps the theme's.
type Face = Option<(TextStyle, f64)>;

/// The splash's button; it acts on nothing.
pub(super) fn connect_button<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> + use<S> {
    connect_block(theme, colors, None, CONNECT_LABEL, CTA_HEIGHT)
}

pub(super) fn phone_connect_button<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: &Live,
) -> impl View<S> + use<S> {
    let ink = theme.scheme().on_primary;
    let style = mono(theme, PHONE_LABEL_TEXT, ink).with_weight(FontWeight::BOLD);
    faced_block(
        theme,
        colors,
        Some(live),
        PHONE_CONNECT_LABEL,
        PHONE_ACTION_HEIGHT,
        Some((style, PHONE_ACTION_RADIUS)),
    )
}

pub(super) fn faced<S: 'static>(button: ButtonView<S>, face: Face) -> ButtonView<S> {
    match face {
        Some((style, radius)) => button.label_style(style).corner_radius(radius),
        None => button,
    }
}

pub(super) fn connect_block<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
    label: &'static str,
    height: f64,
) -> impl View<S> + use<S> {
    faced_block(theme, colors, live, label, height, None)
}

/// After a failure the button that dialed reads "Try again": the pinned one while a pairing is
/// stashed, otherwise the plain one.
fn faced_block<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
    label: &'static str,
    height: f64,
    face: Face,
) -> impl View<S> + use<S> {
    let busy = live.is_some_and(|live| live.controller.busy());
    let spec = live
        .and_then(|live| live.controller.failure())
        .and_then(failure_spec::<S>);
    let failed = spec.is_some();
    let pairing = pairing_chrome(live);
    let failure = spec.map(|spec| block_column::<S, _>((notice(spec), v_gap::<S>(spacing::MD))));
    let pinned = pairing.map(|pairing| {
        let on_connect_pinned = live.map(|live| Rc::clone(&live.on_connect_pinned));
        let label = if failed {
            TRY_AGAIN_LABEL
        } else {
            pairing.connect_label()
        };
        let connect_pinned = button(label, move |_state: &mut S| {
            if let Some(on_connect_pinned) = &on_connect_pinned {
                on_connect_pinned();
            }
        })
        .label_alignment(Alignment::CENTER)
        .loading(busy);
        block_column::<S, _>((
            pairing_banner(theme, colors, pairing),
            v_gap::<S>(spacing::MD),
            SizedBox::<S>(None, Some(height)).child(faced(connect_pinned, face.clone())),
            v_gap::<S>(spacing::MD),
        ))
    });
    let on_connect = live.map(|live| Rc::clone(&live.on_connect));
    let label = if failed && pinned.is_none() {
        TRY_AGAIN_LABEL
    } else {
        label
    };
    let connect = button(label, move |_state: &mut S| {
        if let Some(on_connect) = &on_connect {
            on_connect();
        }
    })
    .style(ButtonStyle::Primary)
    .label_alignment(Alignment::CENTER)
    // `busy` spans the offer's held redirect: this CTA is the only guard against a re-tap.
    .loading(busy);
    let connect = SizedBox::<S>(None, Some(height)).child(faced(connect, face));
    block_column::<S, _>((failure, pinned, connect))
}

fn failure_spec<S>(failure: ConnectFailure) -> Option<NoticeSpec<S>> {
    let (title, detail) = match (failure.step, failure.kind) {
        (ConnectStep::Reaching, _) if !failure.verifies => (
            format!("Couldn't reach {}", failure.endpoint),
            "Check the address, and that this device can see the server.",
        ),
        (ConnectStep::Reaching, _) => (
            format!("Couldn't connect to {}", failure.endpoint),
            "Check the address, and that this device can see the server. If both are right, \
             the certificate may not have been accepted: see Certificate above.",
        ),
        (ConnectStep::Verifying, _) => (
            format!("Couldn't verify {}", failure.host),
            "The certificate was not accepted.",
        ),
        (ConnectStep::SigningIn, FailureKind::Auth) => {
            ("Sign-in was refused".to_string(), "Check the token.")
        }
        (ConnectStep::SigningIn, _) => (
            format!("Couldn't sign in to {}", failure.host),
            "The connection dropped or the server did not answer. Try again.",
        ),
        (ConnectStep::Loading, _) => return None,
    };
    Some(NoticeSpec::new(NoticeTone::Danger, title).detail(detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cta_clears_the_minimum_tap_target() {
        const { assert!(CTA_HEIGHT >= 44.0) };
    }
}
