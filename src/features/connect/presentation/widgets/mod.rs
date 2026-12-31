//! The phone form's pieces, drawn by the page and by the cold-start splash. Without a [`Live`]
//! they only paint, at rest, exactly what the page's first frame does.

pub mod badge;
pub mod connecting;
pub mod credential_dialogs;
pub mod cta;
pub mod fields;
pub mod getting_started;
pub mod keyring_dock;
pub mod layout;
pub mod mark;
pub mod pairing;
pub mod pro_gate;
pub mod qr_affordance;
pub mod qr_sheet;
pub mod saved;
pub mod tablet;
pub mod tablet_form;
pub mod trust;
pub mod unlock;

use std::rc::Rc;
use std::sync::Arc;

use frust::{
    AnyView, Axis, CrossAxisAlignment, FlexView, SizedBox, Theme, View, ViewSeq, any, column,
    container,
};

use super::controller::ConnectController;
use crate::ui::palette::Palette;

/// Actions are `Rc<dyn Fn(..)>`: they navigate or raise an overlay, so cannot live on the
/// `Send + Sync` controller.
pub struct Live {
    pub controller: Arc<ConnectController>,
    pub on_connect: Rc<dyn Fn()>,
    /// Reached only from the pinned CTA, which renders only while a pairing is stashed.
    pub on_connect_pinned: Rc<dyn Fn()>,
    /// Wired only while the dock is unavailable.
    pub on_saved_tap: Rc<dyn Fn(usize)>,
    /// Drops this device's copy only; nothing is deleted on the server.
    pub on_saved_delete: Rc<dyn Fn(usize)>,
    pub on_unlock: Rc<dyn Fn()>,
    pub on_reset_credentials: Rc<dyn Fn()>,
    pub on_scan: Rc<dyn Fn()>,
    pub on_certificate: Rc<dyn Fn()>,
    pub on_getting_started: Rc<dyn Fn()>,
    pub on_app_settings: Rc<dyn Fn()>,
    /// Leaves the add-server page for the page under it.
    pub on_back: Rc<dyn Fn()>,
}

fn v_gap<S: 'static>(gap: f64) -> impl View<S> {
    SizedBox::<S>(None, Some(gap))
}

fn h_gap<S: 'static>(gap: f64) -> impl View<S> {
    SizedBox::<S>(Some(gap), None)
}

/// The CSS block flow the mock's blocks assume.
fn block_column<S: 'static, M>(children: impl ViewSeq<S, M>) -> FlexView<S> {
    column()
        .children(children)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// Shrink-wraps: stretching would turn the mark's tile into a full-width bar.
fn hugging_column<S: 'static, M>(children: impl ViewSeq<S, M>) -> FlexView<S> {
    column()
        .children(children)
        .cross_axis(CrossAxisAlignment::Center)
}

fn centered_row<S: 'static>(children: Vec<frust::FlexChild<S>>) -> FlexView<S> {
    FlexView::new(Axis::Horizontal, children).cross_axis(CrossAxisAlignment::Center)
}

/// Invisible over the backdrop, but opaque behind the splash's assembling text.
fn backed<S: 'static, V: View<S>>(child: V, colors: &Palette) -> impl View<S> + use<S, V> {
    container(child).fill(colors.page)
}

/// The first-run page, one piece per stagger of the splash; the foot comes last.
pub fn first_run_pieces<S: 'static>(theme: &Theme, live: Option<&Live>) -> Vec<AnyView<S>> // erasure: keep accumulator into Vec<AnyView>
{
    let mut pieces = phone_pieces(theme, badge::PHONE_TITLE, badge::PHONE_LINE, live);
    pieces.push(any(getting_started::footer(live)));
    pieces
}

pub(crate) fn phone_pieces<S: 'static>(
    theme: &Theme,
    title: &str,
    line: &str,
    live: Option<&Live>,
) -> Vec<AnyView<S>> // erasure: keep accumulator into Vec<AnyView>
{
    let colors = Palette::from_theme(theme);
    vec![
        any(badge::phone_heading(theme, &colors, title, line)),
        any(qr_affordance::phone_scan_block(theme, &colors, live)),
        any(fields::phone_address_field(theme, &colors, live)),
        any(fields::phone_token_field(theme, &colors, live)),
        any(trust::phone_remember_row(theme, &colors, live)),
        any(trust::phone_certificate_row(theme, &colors, live)),
        any(cta::phone_connect_button(theme, &colors, live)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::ui::splash::spec;

    #[test]
    fn there_is_one_piece_per_source_stagger() {
        let theme = frust_glyph::baseline();
        assert_eq!(
            first_run_pieces::<AppState>(&theme, None).len(),
            spec::PIECE_DELAYS_MS.len(),
            "the piece list and the `data-delay` table are the same eight \
             elements, in the same order"
        );
    }
}
