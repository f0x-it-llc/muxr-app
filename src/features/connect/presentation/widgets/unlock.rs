//! The Home route while saved servers sit behind a locked keyring: one button, with the form
//! one tap away. Under `None` for actions (the splash) the pieces paint the same pixels.

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::text::{FontWeight, TextAlign};
use frust::{
    Align, Alignment, AnyView, ButtonStyle, ButtonView, CrossAxisAlignment, EdgeInsets,
    MainAxisAlignment, Padding, SizedBox, Stack, Theme, View, any, button, column, container,
    inflexible, safe_area, scroll_view, text,
};

use super::super::controller::{
    ConnectController, DockState, MANUAL_RESET_MESSAGE, SAVED_LIST_UNAVAILABLE_MESSAGE,
    VAULT_RESET_MESSAGE, unlock_title,
};
use super::keyring_dock::{RESET_LABEL, TRY_AGAIN_LABEL, UNLOCKING_LABEL, mono};
use super::layout::{CONNECT_CLAMP_WIDTH, gapped};
use super::mark::workbench_mark;
use super::{block_column, centered_row, v_gap};
use crate::features::connect::domain::entities::SavedServer;
use crate::ui::backdrop::page_backdrop;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;

pub const UNLOCK_HEADLINE: &str = "Welcome back";
pub const ADD_A_SERVER_LABEL: &str = "Add a server";
pub const TOKEN_INSTEAD_LABEL: &str = "Connect with a token instead";
pub const TOKEN_LABEL: &str = "Connect with a token";

const MARK_CELL: f64 = 12.0;
const MARK_GAP: f64 = 4.0;
const MARK_RADIUS: f64 = 3.0;
const HEADLINE_TEXT: f32 = 24.0;
const LINE_TEXT: f32 = 13.5;
const NAME_TEXT: f32 = 13.0;
const BUTTON_HEIGHT: f64 = 54.0;
const LINK_HEIGHT: f64 = 44.0;
const TABLET_WIDTH: f64 = 400.0;
const LIST_RADIUS: f64 = 14.0;
const LIST_ROW: f64 = 44.0;
const LIST_ROWS: usize = 5;

/// What the buttons do; the splash passes none.
pub struct UnlockActions {
    pub on_unlock: Rc<dyn Fn()>,
    pub on_add: Rc<dyn Fn()>,
    /// Gives way to the connect form.
    pub on_token: Rc<dyn Fn()>,
    pub on_reset: Rc<dyn Fn()>,
}

/// The controller's side of what the screen reads.
#[derive(Clone)]
pub struct UnlockStatus {
    pub state: DockState,
    pub canceled: bool,
    pub busy: bool,
}

impl UnlockStatus {
    pub fn idle() -> Self {
        Self {
            state: DockState::Idle,
            canceled: false,
            busy: false,
        }
    }
}

/// Which of the two Home screens shows. The answer holds while a dial or prompt is in flight
/// and while connected, so the screen never changes under a connect it started.
#[derive(Default)]
pub struct UnlockGate {
    showing: Option<bool>,
    dismissed: Rc<Cell<bool>>,
}

impl UnlockGate {
    pub fn shows(
        &mut self,
        controller: &ConnectController,
        saved: &[SavedServer],
        connected: bool,
    ) -> bool {
        let state = controller.dock_state();
        let unlocked = controller.keyring_unlocked();
        let busy = controller.busy();
        let showing = !self.dismissed.get()
            && match self.showing {
                Some(previous) if connected || busy => previous,
                previous => {
                    let failed = matches!(state, DockState::Failed(_));
                    controller.biometrics_available()
                        && !unlocked
                        && !saved.is_empty()
                        && (saved.iter().any(|row| row.has_credential)
                            || (previous == Some(true) && failed))
                }
            };
        self.showing = Some(showing);
        showing
    }

    pub fn dismiss_action(&self) -> Rc<dyn Fn()> {
        let dismissed = Rc::clone(&self.dismissed);
        Rc::new(move || dismissed.set(true))
    }

    /// A session ended: a dismissal does not outlive it.
    pub fn reopen(&mut self) {
        self.dismissed.set(false);
    }
}

fn device_word(tablet: bool) -> &'static str {
    match (tablet, cfg!(target_os = "ios")) {
        (false, _) => "phone",
        (true, true) => "iPad",
        (true, false) => "tablet",
    }
}

fn summary(saved: &[SavedServer], tablet: bool) -> String {
    let Some(first) = saved
        .iter()
        .find(|row| row.has_credential)
        .or_else(|| saved.first())
    else {
        return String::new();
    };
    let device = device_word(tablet);
    match saved.len() {
        1 => format!("{} is saved on this {device}.", first.label),
        rows => format!(
            "{rows} servers are saved on this {device}. {} opens first.",
            first.label
        ),
    }
}

/// The message that leaves only a token as the way in.
fn token_only(state: &DockState) -> bool {
    matches!(state, DockState::Failed(failure) if [
        VAULT_RESET_MESSAGE,
        MANUAL_RESET_MESSAGE,
        SAVED_LIST_UNAVAILABLE_MESSAGE,
    ]
    .contains(&failure.message.as_str()))
}

/// Mark, headline, line, the tablet's list, button, link, and last the foot: the splash's
/// stagger order.
pub fn unlock_pieces<S: 'static>(
    theme: &Theme,
    saved: &[SavedServer],
    tablet: bool,
    status: &UnlockStatus,
    actions: Option<&UnlockActions>,
) -> Vec<AnyView<S>> // erasure: keep accumulator into Vec<AnyView>
{
    let colors = Palette::from_theme(theme);
    let token_only = token_only(&status.state);
    let retry = !token_only
        && (status.canceled && status.state == DockState::Idle
            || matches!(status.state, DockState::Failed(_)));
    let line = match &status.state {
        DockState::Failed(failure) => failure.message.clone(),
        _ => summary(saved, tablet),
    };
    let headline = mono(theme, HEADLINE_TEXT, colors.fg).with_weight(FontWeight::BOLD);
    let mark = workbench_mark::<S>(&colors, MARK_CELL, MARK_GAP, MARK_RADIUS);
    let mut pieces: Vec<AnyView<S>> = vec![
        any(centered_row::<S>(vec![inflexible(mark)]).main_axis(MainAxisAlignment::Center)),
        any(text(UNLOCK_HEADLINE)
            .style(headline)
            .align(TextAlign::Center)),
        any(text(line)
            .style(mono(theme, LINE_TEXT, colors.fg_muted))
            .align(TextAlign::Center)),
    ];
    if tablet && !token_only {
        pieces.push(any(server_list(theme, &colors, saved)));
    }
    let (label, press) = if token_only {
        (TOKEN_LABEL.to_string(), actions.map(|a| &a.on_token))
    } else {
        let label = match status.state {
            DockState::Unlocking => UNLOCKING_LABEL.to_string(),
            _ if retry => TRY_AGAIN_LABEL.to_string(),
            _ => unlock_title(saved),
        };
        (label, actions.map(|a| &a.on_unlock))
    };
    let unlocking = status.state == DockState::Unlocking;
    pieces.push(any(SizedBox::<S>(None, Some(BUTTON_HEIGHT)).child(
        action(label, press)
            .label_alignment(Alignment::CENTER)
            .disabled(unlocking)
            .loading(status.busy && !unlocking),
    )));
    if !token_only {
        let (label, press) = if retry {
            (TOKEN_INSTEAD_LABEL, actions.map(|a| &a.on_token))
        } else {
            (ADD_A_SERVER_LABEL, actions.map(|a| &a.on_add))
        };
        pieces.push(any(link(label, press)));
    }
    let reset = saved
        .iter()
        .any(|row| row.has_credential)
        .then(|| link(RESET_LABEL, actions.map(|a| &a.on_reset)));
    pieces.push(any(block_column::<S, _>((reset, v_gap::<S>(spacing::XL)))));
    pieces
}

fn action<S: 'static>(label: impl Into<String>, press: Option<&Rc<dyn Fn()>>) -> ButtonView<S> {
    let press = press.map(Rc::clone);
    button(label, move |_state: &mut S| {
        if let Some(press) = &press {
            press();
        }
    })
}

/// A text button that hugs its label.
fn link<S: 'static>(label: &str, press: Option<&Rc<dyn Fn()>>) -> impl View<S> + use<S> {
    Align(
        Alignment::CENTER,
        SizedBox::<S>(None, Some(LINK_HEIGHT)).child(
            action::<S>(label, press)
                .style(ButtonStyle::Ghost)
                .label_alignment(Alignment::CENTER),
        ),
    )
}

fn server_list<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    saved: &[SavedServer],
) -> impl View<S> + use<S> {
    let row = |label: String, ink| {
        SizedBox::<S>(None, Some(LIST_ROW)).child(Align(
            Alignment { x: -1.0, y: 0.0 },
            Padding(
                EdgeInsets::symmetric(spacing::LG, 0.0),
                text(label).style(mono(theme, NAME_TEXT, ink)),
            ),
        ))
    };
    let mut rows: Vec<_> = saved
        .iter()
        .take(LIST_ROWS)
        .map(|server| row(server.label.clone(), colors.fg))
        .collect();
    if saved.len() > LIST_ROWS {
        let more = format!("+{} more", saved.len() - LIST_ROWS);
        rows.push(row(more, colors.fg_muted));
    }
    container(Padding(
        EdgeInsets::symmetric(0.0, spacing::TIGHT),
        column()
            .children(rows)
            .cross_axis(CrossAxisAlignment::Stretch),
    ))
    .fill(colors.surface)
    .radius(LIST_RADIUS)
    .border(colors.hairline, HAIRLINE)
}

/// The pieces centred over the foot; a short window scrolls the middle.
pub fn unlock_layout<S: 'static>(
    mut pieces: Vec<AnyView<S>>,
    tablet: bool,
    wide_clamp: bool,
) -> AnyView<S> // erasure: keep stored view table/registry
{
    let foot = pieces.pop();
    let body = Padding(
        EdgeInsets::symmetric(spacing::SHEET, spacing::HERO),
        gapped(pieces, spacing::XL),
    );
    let body = if tablet {
        any(SizedBox::<S>(Some(TABLET_WIDTH + 2.0 * spacing::SHEET), None).child(body))
    } else if wide_clamp {
        any(SizedBox::<S>(Some(CONNECT_CLAMP_WIDTH), None).child(body))
    } else {
        any(body)
    };
    let mut screen = column()
        .flex(
            1,
            Align(Alignment::CENTER, scroll_view(body).shrink_wrap(true)),
        )
        .cross_axis(CrossAxisAlignment::Stretch);
    if let Some(foot) = foot {
        screen = screen.child(foot);
    }
    any(safe_area(screen))
}

pub fn unlock_screen<S: 'static>(
    theme: &Theme,
    saved: &[SavedServer],
    tablet: bool,
    wide_clamp: bool,
    status: &UnlockStatus,
    actions: &UnlockActions,
) -> impl View<S> + use<S> {
    let pieces = unlock_pieces(theme, saved, tablet, status, Some(actions));
    Stack(vec![
        any(page_backdrop::<S>()),
        unlock_layout(pieces, tablet, wide_clamp),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::TrustMode;

    fn row(label: &str, has_credential: bool) -> SavedServer {
        SavedServer {
            host: label.to_string(),
            port: 1,
            trust_mode: TrustMode::System,
            label: label.to_string(),
            last_used_ms: 0,
            read_only: false,
            has_credential,
            token_name: None,
            fingerprint: None,
        }
    }

    #[test]
    fn the_line_names_the_row_that_opens_first() {
        assert_eq!(
            summary(&[row("devbox", true)], false),
            "devbox is saved on this phone."
        );
        assert_eq!(
            summary(&[row("a", false), row("b", true)], false),
            "2 servers are saved on this phone. b opens first."
        );
        assert!(summary(&[row("devbox", true)], true).contains(device_word(true)));
    }
}
