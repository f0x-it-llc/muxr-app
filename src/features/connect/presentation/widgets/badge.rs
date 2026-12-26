//! The form's `.heading` piece.

use frust::authoring::text::TextAlign;
use frust::{Align, Alignment, AnyView, Theme, any, text};

use super::{backed, block_column, v_gap};
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;

/// `pub`: `tests/connect.rs` reads the very lines this string wraps into.
pub const SUBTITLE: &str = "Enter credentials to attach to a zellij, herdr, tmux or rex session.";

pub fn heading<S: 'static>(theme: &Theme, colors: &Palette) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    any(backed(
        block_column::<S, _>((
            Align(
                Alignment::CENTER,
                text("Connect to server").style(inked(&theme.type_scale.title_medium, colors.fg)),
            ),
            v_gap::<S>(spacing::XS),
            text(SUBTITLE)
                .style(inked(&theme.type_scale.body_small, colors.fg_muted))
                .align(TextAlign::Center),
        )),
        colors,
    ))
}
