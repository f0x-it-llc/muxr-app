//! The terminal card's ink ([`CardInk`]), the phone's pane titles and the `.term-body`
//! transcript. Canonical `GlyphInk` terminal tokens win over the mock's `--term-*` hex; the
//! border and expand wash have no token and stay local constants.

use frust::authoring::Color;
use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    Align, Alignment, AnyView, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, Theme, View, any,
    column, container, row, scroll_view, semantics, text,
};
use frust_glyph::GlyphInk;

use crate::features::terminal::domain::entities::{PaneEntry, TermLine};
use crate::ui::agent_marks::status_tone;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::themes::TerminalColors;

use super::super::chrome::term_body;
use super::pane_marks_view::chip_text;
use super::util::line_styles;

/// `.term-body{padding:18px 20px}`.
const BODY_PAD_X: f64 = 20.0;
const BODY_PAD_Y: f64 = 18.0;
/// `.term-body{font-size:12.5px; line-height:2}`.
pub(crate) const BODY_SIZE: f32 = 12.5;
pub(crate) const BODY_LINE_HEIGHT: f32 = 2.0;

/// `--term-border: rgba(255,238,210,0.07)`; no `GlyphInk` token carries a hairline.
const TERMINAL_BORDER_RGB: (u8, u8, u8) = (0xff, 0xee, 0xd2);
const TERMINAL_BORDER_ALPHA: f32 = 0.07;
/// `.expand-btn{background:rgba(255,238,210,0.06)}`.
const EXPAND_FILL_ALPHA: f32 = 0.06;

#[derive(Clone, Copy)]
pub(crate) struct CardInk {
    pub(crate) card: Color,
    pub(crate) head: Color,
    pub(crate) prompt: Color,
    pub(crate) out: Color,
    pub(crate) comment: Color,
    pub(crate) card_border: Color,
    pub(crate) expand_fill: Color,
}

impl CardInk {
    pub(crate) fn from_theme(theme: &Theme) -> CardInk {
        // Brightness-invariant, via the theme extension.
        let ink = theme
            .extension::<GlyphInk>()
            .copied()
            .unwrap_or_else(GlyphInk::default_ink);
        let (r, g, b) = TERMINAL_BORDER_RGB;
        // A scheme card may be light, where the cream hairline would vanish.
        let hairline = if theme.extension::<TerminalColors>().is_some() {
            ink.terminal_fg
        } else {
            Color::from_rgb8(r, g, b)
        };
        CardInk {
            card: ink.terminal_bg,
            head: ink.terminal_head,
            prompt: ink.terminal_prompt,
            out: ink.terminal_out,
            comment: ink.terminal_comment,
            card_border: hairline.with_alpha(TERMINAL_BORDER_ALPHA),
            expand_fill: hairline.with_alpha(EXPAND_FILL_ALPHA),
        }
    }
}

/// A pane's title line, its 2px hairline included.
const PANE_LINE_HEIGHT: f64 = 24.0;
const PANE_HAIRLINE: f64 = 2.0;
const PANE_LINE_PAD_X: f64 = 12.0;
const PANE_LINE_GAP: f64 = 8.0;
const PANE_LINE_SIZE: f32 = 10.5;
const PANE_RULE: f64 = 1.0;

/// One 24px title line per pane, a 1px rule before every one but the first, or before all of them
/// when they follow the grid (`rule_first`). `focused` is the pane in front.
pub(crate) fn pane_lines<State: 'static>(
    panes: &[PaneEntry],
    focused: Option<(u32, bool)>,
    rule_first: bool,
    now_unix_s: u64,
) -> impl View<State> + use<State> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let ink = CardInk::from_theme(&theme);
    let base = theme.type_scale.label_medium.clone();
    let mut lines: Vec<AnyView<State>> = Vec::new();
    for (at, pane) in panes.iter().enumerate() {
        if rule_first || at > 0 {
            lines.push(any(container(SizedBox::<State>(
                Some(f64::INFINITY),
                Some(PANE_RULE),
            ))
            .fill(colors.rule)));
        }
        let front = focused == Some((pane.id, pane.is_plugin));
        let title_ink = if front { colors.fg } else { colors.fg_dim };
        let title = text(pane.title.clone())
            .style(inked(&base, title_ink).with_size(PANE_LINE_SIZE))
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis);
        let agent = pane.agent.as_ref().map(|agent| {
            (
                chip_text(agent, now_unix_s),
                status_tone(&colors, agent.status),
            )
        });
        let mut spoken = format!("Pane {}", pane.title);
        if front {
            spoken.push_str(", focused");
        }
        if let Some((state, _)) = &agent {
            spoken.push_str(", ");
            spoken.push_str(state);
        }
        let face = row()
            .gap(PANE_LINE_GAP)
            .flex(1, title)
            .children(agent.map(|(state, tone)| {
                text(state).style(
                    inked(&base, tone)
                        .with_size(PANE_LINE_SIZE)
                        .with_weight(FontWeight::BOLD),
                )
            }))
            .cross_axis(CrossAxisAlignment::Center);
        let hairline = if front { colors.fg } else { Color::TRANSPARENT };
        let line = column()
            .child(
                container(SizedBox::<State>(Some(f64::INFINITY), Some(PANE_HAIRLINE)))
                    .fill(hairline),
            )
            .child(
                SizedBox::<State>(None, Some(PANE_LINE_HEIGHT - PANE_HAIRLINE)).child(Align(
                    Alignment { x: -1.0, y: 0.0 },
                    Padding(EdgeInsets::symmetric(PANE_LINE_PAD_X, 0.0), face),
                )),
            )
            .cross_axis(CrossAxisAlignment::Stretch);
        lines.push(any(semantics(container(line).fill(ink.card)).label(spoken)));
    }
    column()
        .children(lines)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// A change to `epoch` (a tab switch) replays the reveal from the top.
pub(crate) fn card_body<State: 'static>(
    lines: Vec<TermLine>,
    epoch: u64,
    ink: &CardInk,
) -> impl View<State> {
    let theme = active_theme();
    scroll_view(Padding(
        EdgeInsets::symmetric(BODY_PAD_X, BODY_PAD_Y),
        term_body(lines, epoch, line_styles(&theme, ink), ink.prompt),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::super::chrome::CARD_RADIUS;
    use super::*;

    #[test]
    fn the_card_takes_its_ink_from_glyph_and_not_from_the_mocks_hexes() {
        let theme = frust_glyph::baseline();
        let ink = theme
            .extension::<GlyphInk>()
            .copied()
            .expect("the Glyph baseline carries GlyphInk");
        let colors = CardInk::from_theme(&theme);

        assert_eq!(colors.card, ink.terminal_bg);
        assert_eq!(colors.head, ink.terminal_head);
        assert_eq!(colors.prompt, ink.terminal_prompt);
        assert_eq!(colors.out, ink.terminal_out);
        assert_eq!(colors.comment, ink.terminal_comment);
        assert_ne!(colors.card, Color::from_rgb8(0x1b, 0x18, 0x11));
        assert_ne!(colors.out, Color::from_rgb8(0x9b, 0x91, 0x7a));
    }

    #[test]
    fn the_cards_hairline_is_the_mocks_own_since_no_token_carries_it() {
        let colors = CardInk::from_theme(&frust_glyph::baseline());
        let (r, g, b) = TERMINAL_BORDER_RGB;
        assert_eq!((r, g, b), (0xff, 0xee, 0xd2));
        assert_eq!(colors.card_border.components[3], TERMINAL_BORDER_ALPHA);
        assert_eq!(colors.expand_fill.components[3], EXPAND_FILL_ALPHA);
    }

    #[test]
    fn a_light_community_theme_draws_its_hairline_from_the_ink_foreground() {
        use crate::ui::themes::theme_for;
        let theme = theme_for("gruvbox-light", frust_glyph::baseline());
        let ink = theme.extension::<GlyphInk>().copied().expect("GlyphInk");
        let colors = CardInk::from_theme(&theme);
        assert_eq!(
            colors.card_border,
            ink.terminal_fg.with_alpha(TERMINAL_BORDER_ALPHA)
        );
        assert_eq!(
            colors.expand_fill,
            ink.terminal_fg.with_alpha(EXPAND_FILL_ALPHA)
        );
    }

    #[test]
    fn the_transcribed_body_geometry_is_the_mocks() {
        assert_eq!((BODY_PAD_X, BODY_PAD_Y), (20.0, 18.0));
        assert_eq!(CARD_RADIUS, 22.0);
    }
}
