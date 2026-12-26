//! The primary button, the pinned pairing button above it, and the failure notice above both.

use std::rc::Rc;

use frust::{Alignment, ButtonStyle, SizedBox, Theme, View, button};

use super::super::controller::ConnectFailure;
use super::keyring_dock::TRY_AGAIN_LABEL;
use super::pairing::{pairing_banner, pairing_chrome};
use super::{Live, block_column, v_gap};
use crate::connection::{ConnectStep, FailureKind};
use crate::ui::notice::{NoticeSpec, NoticeTone, notice};
use crate::ui::palette::Palette;
use crate::ui::spacing;

/// `pub`: `tests/connect.rs` locates the CTA by this accessibility label.
pub const CONNECT_LABEL: &str = "→ connect";

/// `ButtonWidget`'s own padding lands short of the platform minimum tap target here.
const CTA_HEIGHT: f64 = 44.0;

/// `ButtonView` has no per-instance color/text-style override, so the label shapes at
/// `TextStyle::default()` rather than the mock's role. The notice and pairing rows live here
/// because the stagger table has exactly eight slots.
pub fn connect_button<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
) -> impl View<S> {
    connect_block(theme, colors, live, CONNECT_LABEL, CTA_HEIGHT)
}

/// After a failure the button that dialed reads "Try again": the pinned one while a pairing is
/// stashed, otherwise the plain one.
pub(super) fn connect_block<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
    label: &'static str,
    height: f64,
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
        block_column::<S, _>((
            pairing_banner(theme, colors, pairing),
            v_gap::<S>(spacing::MD),
            SizedBox::<S>(None, Some(height)).child(
                button(label, move |_state: &mut S| {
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
    let on_connect = live.map(|live| Rc::clone(&live.on_connect));
    let label = if failed && pinned.is_none() {
        TRY_AGAIN_LABEL
    } else {
        label
    };
    let connect = SizedBox::<S>(None, Some(height)).child(
        button(label, move |_state: &mut S| {
            if let Some(on_connect) = &on_connect {
                on_connect();
            }
        })
        .style(ButtonStyle::Primary)
        .label_alignment(Alignment::CENTER)
        // `busy` spans the offer's held redirect: this CTA is the only guard against a re-tap.
        .loading(busy),
    );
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
