//! The bands that say a live session is unhealthy or view-only, and the body that stands in for
//! the grid while no pane is open.

use frust::authoring::Role;
use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    Align, Alignment, AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, Padding, SizedBox,
    View, any, button, column, container, row, semantics,
};
use frust::{Color, text};
use frust_glyph::empty_state;

use crate::features::terminal::domain::feed::{LinkStatus, Reconnect};
use crate::routes::{SESSIONS_ROUTE, SETTINGS_ROUTE};
use crate::ui::palette::{Palette, active_theme, inked};

use super::super::chrome::status_strip;
use super::super::pages::TerminalState;
use super::card::CardInk;

const LINK_RECONNECTING: &str = "reconnecting\u{2026}";
const LINK_DISCONNECTED: &str = "disconnected";
const LINK_CLOSED: &str = "session ended";
const LINK_RETRY: &str = "Retry";
const LINK_LEAVE: &str = "Back to sessions";

const BAND_RECONNECTING: &str = "Reconnecting";
const BAND_DISCONNECTED: &str = "Disconnected";
const BAND_ENDED: &str = "This session has ended";
const BAND_ENDED_LINE: &str = "It was closed on the server.";
const BAND_TITLE_SIZE: f32 = 12.5;
const BAND_DETAIL_SIZE: f32 = 11.5;
const BAND_PAD_X: f64 = 16.0;
const BAND_PAD_Y: f64 = 9.0;
const BAND_GAP: f64 = 10.0;
const BAND_LINE_GAP: f64 = 3.0;
const BAND_WASH_ALPHA: f32 = 0.1;
const BAND_RULE_ALPHA: f32 = 0.3;
/// The workbench band's whole height, its rule included.
const LINE_BAND_HEIGHT: f64 = 40.0;
const LINE_BAND_ACTION_HEIGHT: f64 = 36.0;

const VIEW_ONLY_LEAD: &str = "View only";
const VIEW_ONLY_LINE: &str = "This token can watch but not type or change the layout.";

const PICK_TAB_LABEL: &str = "Pick a tab";
const NO_PANE_TITLE: &str = "No pane open";
const NO_PANE_LINE: &str = "Pick a pane to continue.";
const EMPTY_STAGE_TITLE: &str = "No tab open";
const EMPTY_STAGE_LINE: &str = "Select a tab to open it.";

/// Reconnecting offers no button, since one would invite interrupting it; disconnected offers the
/// retry, and a server-ended session the way back to the list. A gone pane is no link problem.
pub(crate) fn link_strip(
    link: Option<LinkStatus>,
    colors: &Palette,
    ink: &CardInk,
) -> Option<impl View<TerminalState>> {
    let (message, action) = match link? {
        LinkStatus::Idle | LinkStatus::Connected | LinkStatus::PaneGone => return None,
        LinkStatus::Reconnecting => (LINK_RECONNECTING, None),
        LinkStatus::Disconnected => (
            LINK_DISCONNECTED,
            Some(button(LINK_RETRY, |state: &mut TerminalState| {
                if let Some(session) = state.live.as_ref() {
                    session.retry();
                }
            })),
        ),
        LinkStatus::Closed => (
            LINK_CLOSED,
            Some(button(LINK_LEAVE, |state: &mut TerminalState| {
                state.actions.app_nav.pop();
            })),
        ),
    };
    let style = inked(&active_theme().type_scale.label_medium, colors.fg_muted);
    Some(status_strip(message, style, ink.head, action))
}

/// An edge-to-edge band: the title in `tone`, one detail line and at most one button.
fn tone_band(
    title: String,
    detail: String,
    tone: Color,
    colors: &Palette,
    action: Option<AnyView<TerminalState>>,
) -> AnyView<TerminalState> {
    let theme = active_theme();
    let base = &theme.type_scale.body_medium;
    let lines = column()
        .child(
            text(title).style(
                inked(base, tone)
                    .with_size(BAND_TITLE_SIZE)
                    .with_weight(FontWeight::BOLD),
            ),
        )
        .child(text(detail).style(inked(base, colors.fg_dim).with_size(BAND_DETAIL_SIZE)))
        .gap(BAND_LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    let content = row()
        .gap(BAND_GAP)
        .flex(1, lines)
        .children(action)
        .cross_axis(CrossAxisAlignment::Center);
    ruled(
        any(Padding(
            EdgeInsets::symmetric(BAND_PAD_X, BAND_PAD_Y),
            content,
        )),
        tone,
    )
}

/// `content` washed in `tone` over a rule of the same tone.
fn ruled(content: AnyView<TerminalState>, tone: Color) -> AnyView<TerminalState> {
    let face = container(content).fill(tone.with_alpha(BAND_WASH_ALPHA));
    let rule = container(SizedBox::<TerminalState>(Some(f64::INFINITY), Some(1.0)))
        .fill(tone.with_alpha(BAND_RULE_ALPHA));
    any(column()
        .child(face)
        .child(rule)
        .cross_axis(CrossAxisAlignment::Stretch))
}

/// The phone's link band, directly under the bar; `host` is empty when no server is known.
pub(crate) fn phone_link_band(
    link: Option<LinkStatus>,
    schedule: Option<Reconnect>,
    host: &str,
    colors: &Palette,
) -> Option<AnyView<TerminalState>> {
    let named = |lead: &str, preposition: &str| {
        if host.is_empty() {
            lead.to_string()
        } else {
            format!("{lead} {preposition} {host}")
        }
    };
    let band = match link? {
        LinkStatus::Idle | LinkStatus::Connected | LinkStatus::PaneGone => return None,
        LinkStatus::Reconnecting => tone_band(
            named(BAND_RECONNECTING, "to"),
            reconnect_detail(schedule),
            colors.warning,
            colors,
            None,
        ),
        LinkStatus::Disconnected => tone_band(
            named(BAND_DISCONNECTED, "from"),
            reconnect_detail(schedule),
            colors.error,
            colors,
            Some(any(button(LINK_RETRY, |state: &mut TerminalState| {
                if let Some(session) = state.live.as_ref() {
                    session.retry();
                }
            }))),
        ),
        LinkStatus::Closed => tone_band(
            BAND_ENDED.to_string(),
            BAND_ENDED_LINE.to_string(),
            colors.fg_muted,
            colors,
            Some(any(button(LINK_LEAVE, |state: &mut TerminalState| {
                state.actions.app_nav.pop();
            }))),
        ),
    };
    Some(band)
}

pub(crate) fn phone_read_only_band(colors: &Palette) -> AnyView<TerminalState> {
    tone_band(
        READ_ONLY_TITLE.to_string(),
        READ_ONLY_BANNER.to_string(),
        colors.cyan,
        colors,
        None,
    )
}

pub(crate) const READ_ONLY_BANNER: &str =
    "Read-only session \u{2014} reconnect with a read-write token to change this";
pub(crate) const SERVER_SETTINGS_LABEL: &str = "server settings";
const READ_ONLY_TITLE: &str = "view only";

/// `HH:MM:SS` of a Unix second, in UTC: the app has no local-offset source.
pub(crate) fn clock_hms(unix_s: u64) -> String {
    let of_day = unix_s % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        of_day / 3_600,
        of_day % 3_600 / 60,
        of_day % 60
    )
}

/// What the reconnecting band says under its title.
pub(crate) fn reconnect_detail(schedule: Option<Reconnect>) -> String {
    let mut parts = Vec::new();
    if let Some(schedule) = schedule {
        parts.push(format!("attempt {}", schedule.attempt));
        if let Some(next) = schedule.next_in {
            parts.push(format!("next in {}s", next.as_secs()));
        }
    }
    parts.push("the last frame stays readable".to_string());
    if let Some(at) = schedule.and_then(|schedule| schedule.last_frame_unix_s) {
        parts.push(format!("last frame {}", clock_hms(at)));
    }
    parts.join(" \u{b7} ")
}

/// One [`LINE_BAND_HEIGHT`] line under the top bar: the lead in `tone`, a detail that gives way
/// first and at most one button.
fn line_band(
    lead: &str,
    detail: String,
    tone: Color,
    colors: &Palette,
    action: Option<AnyView<TerminalState>>,
) -> AnyView<TerminalState> {
    let theme = active_theme();
    let base = &theme.type_scale.body_medium;
    let title = text(lead.to_string()).style(
        inked(base, tone)
            .with_size(BAND_TITLE_SIZE)
            .with_weight(FontWeight::BOLD),
    );
    let line = text(detail.clone())
        .style(inked(base, colors.fg_dim).with_size(BAND_TITLE_SIZE))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let action = action
        .map(|action| SizedBox::<TerminalState>(None, Some(LINE_BAND_ACTION_HEIGHT)).child(action));
    let content = row()
        .gap(BAND_GAP)
        .child(title)
        .flex(1, line)
        .children(action)
        .cross_axis(CrossAxisAlignment::Center);
    let face = SizedBox::<TerminalState>(None, Some(LINE_BAND_HEIGHT - 1.0)).child(Align(
        Alignment::CENTER,
        Padding(EdgeInsets::symmetric(BAND_PAD_X, 0.0), content),
    ));
    any(semantics(ruled(any(face), tone))
        .role(Role::Alert)
        .label(lead.to_string())
        .value(detail))
}

/// The workbench's band over the grid: reconnecting has no button, disconnected the retry, an
/// ended session the way back to the map.
pub(crate) fn workbench_link_band(
    link: Option<LinkStatus>,
    schedule: Option<Reconnect>,
    colors: &Palette,
) -> Option<AnyView<TerminalState>> {
    let band = match link? {
        LinkStatus::Idle | LinkStatus::Connected | LinkStatus::PaneGone => return None,
        LinkStatus::Reconnecting => line_band(
            LINK_RECONNECTING,
            reconnect_detail(schedule),
            colors.warning,
            colors,
            None,
        ),
        LinkStatus::Disconnected => line_band(
            LINK_DISCONNECTED,
            reconnect_detail(schedule),
            colors.error,
            colors,
            Some(any(button(LINK_RETRY, |state: &mut TerminalState| {
                if let Some(session) = state.live.as_ref() {
                    session.retry();
                }
            }))),
        ),
        LinkStatus::Closed => line_band(
            LINK_CLOSED,
            String::new(),
            colors.fg_muted,
            colors,
            Some(any(button(LINK_LEAVE, |state: &mut TerminalState| {
                state.actions.app_nav.switch_leaf(SESSIONS_ROUTE)
            }))),
        ),
    };
    Some(band)
}

pub(crate) fn read_only_band(colors: &Palette) -> AnyView<TerminalState> {
    line_band(
        VIEW_ONLY_LEAD,
        VIEW_ONLY_LINE.to_string(),
        colors.cyan,
        colors,
        Some(any(button(
            SERVER_SETTINGS_LABEL,
            |state: &mut TerminalState| {
                state.actions.app_nav.push(SETTINGS_ROUTE);
            },
        ))),
    )
}

/// The workbench stage before a tab is picked: the navigator beside it offers them.
pub(crate) fn empty_stage_body() -> impl View<TerminalState> {
    Align(
        Alignment::CENTER,
        empty_state(EMPTY_STAGE_TITLE, EMPTY_STAGE_LINE),
    )
}

/// The phone's only way to the tree is the sheet, so it gets the button; a docked rail or the
/// workbench's navigator is the tree.
pub(crate) fn no_pane_body(open_tree: bool) -> impl View<TerminalState> {
    let mut state = empty_state(NO_PANE_TITLE, NO_PANE_LINE);
    if open_tree {
        state = state.action(
            button(PICK_TAB_LABEL, |state: &mut TerminalState| {
                state.actions.open_sheet();
            })
            .style(ButtonStyle::Primary),
        );
    }
    Align(Alignment::CENTER, state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::terminal::presentation::widgets::status::PANES_LABEL;

    #[test]
    fn the_reconnect_detail_reads_attempt_countdown_and_last_frame() {
        let schedule = Reconnect {
            attempt: 3,
            next_in: Some(std::time::Duration::from_secs(4)),
            last_frame_unix_s: Some(45_672),
        };
        assert_eq!(
            reconnect_detail(Some(schedule)),
            "attempt 3 \u{b7} next in 4s \u{b7} the last frame stays readable \u{b7} last frame 12:41:12"
        );
        assert_eq!(reconnect_detail(None), "the last frame stays readable");
    }

    #[test]
    fn the_no_pane_state_reads_exactly_as_specified() {
        assert_eq!(NO_PANE_TITLE, "No pane open");
        assert_eq!(NO_PANE_LINE, "Pick a pane to continue.");
        assert_eq!(PICK_TAB_LABEL, "Pick a tab");
        assert_eq!(PANES_LABEL, "Panes & tabs");
    }

    #[test]
    fn the_empty_stage_reads_exactly_as_specified() {
        assert_eq!(EMPTY_STAGE_TITLE, "No tab open");
        assert_eq!(EMPTY_STAGE_LINE, "Select a tab to open it.");
    }
}
