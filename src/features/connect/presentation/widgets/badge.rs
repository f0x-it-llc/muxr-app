//! The phone form's heading, and the tablet card's line.

use frust::authoring::text::{FontWeight, LineHeight};
use frust::{Theme, View, text};

use super::keyring_dock::mono;
use super::{block_column, v_gap};
use crate::ui::palette::Palette;
use crate::ui::spacing;

pub const SUBTITLE: &str = "Enter credentials to attach to a zellij, herdr, tmux or rex session.";

pub const PHONE_TITLE: &str = "Connect to your server";
pub const PHONE_LINE: &str = "Muxr attaches to the terminal sessions on a machine you run.";

const PHONE_TITLE_TEXT: f32 = 22.0;
const PHONE_LINE_TEXT: f32 = 13.5;
const PHONE_LINE_HEIGHT: f32 = 21.0;

pub(super) fn phone_heading<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    title: &str,
    line: &str,
) -> impl View<S> + use<S> {
    let title_style = mono(theme, PHONE_TITLE_TEXT, colors.fg).with_weight(FontWeight::BOLD);
    let line_style = mono(theme, PHONE_LINE_TEXT, colors.fg_muted)
        .with_line_height(LineHeight::Absolute(PHONE_LINE_HEIGHT));
    block_column::<S, _>((
        text(title).style(title_style),
        v_gap::<S>(spacing::MD),
        text(line).style(line_style),
    ))
}
