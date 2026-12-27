//! The bar above the page: the tab bar while the stage shows the session, reading the mounted
//! terminal only through `terminal::di` (immersive hides it), and the page bar over every page.
//! With no session attached the frame draws a reduced bar and the body offering the next step.

pub mod page_bar;
pub mod tab_bar;

use std::collections::HashMap;
use std::rc::Rc;

use frust::authoring::Rect;
use frust::authoring::text::{FontWeight, LineHeight};
use frust::{
    Align, Alignment, AnyView, CrossAxisAlignment, EdgeInsets, Get, GetUntracked,
    MainAxisAlignment, NavigatorController, Padding, SizedBox, View, any, button, colored_box,
    column, container, stack, text,
};

use crate::AppState;
use crate::connection::{CAP_PANE_STREAMS, host_of};
use crate::features::attention::di::waiting_for;
use crate::features::sessions::domain::entities::{Session, SessionStatus};
use crate::features::settings::domain::entities::{RailState, WorkbenchPrefs};
use crate::features::terminal::di::{TerminalChrome, terminal_chrome};
use crate::routes::Nav;
pub(super) use crate::ui::anchor::AnchorProbe;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};

use super::commands::Runner;
use super::mode::StageMode;
use super::navigator::source::NavigatorSource;
use super::state::TAB_BAR_HEIGHT;

/// The mounted terminal's chrome while the stage shows the session. Tracked: mounting and leaving
/// wake the reader through the navigator's attached view, the rest through the terminal's signals.
pub fn session_chrome(mode: Option<StageMode>) -> Option<TerminalChrome> {
    if mode != Some(StageMode::Session) {
        return None;
    }
    if let Some(source) = NavigatorSource::current() {
        let _ = source.attached.get();
    }
    terminal_chrome()
}

/// The server's label; empty before it has reported.
pub fn server_label(source: &NavigatorSource) -> String {
    match source.sessions().connection.server_info.get() {
        Some(info) => host_of(&info.endpoint).to_string(),
        None => String::new(),
    }
}

/// The attached tab's pane count while the stage mirrors its panes; `None` otherwise.
pub fn mirrored_panes(pane_attached: bool, prefs: WorkbenchPrefs) -> Option<usize> {
    if !(pane_attached && prefs.show_all_panes) {
        return None;
    }
    let source = NavigatorSource::current()?;
    let server = source.sessions().connection.server_info.get_untracked()?;
    if !server.supports(CAP_PANE_STREAMS) {
        return None;
    }
    let view = source.attached.get_untracked()?;
    let tab = view.tabs.iter().find(|tab| tab.is_active)?;
    Some(tab.pane_titles.len())
}

/// A press handler that opens something anchored to the pressed control's window rect.
pub type OpenAnchored = Rc<dyn Fn(&mut AppState, Rect)>;

pub struct StageEnv<'a> {
    pub nav: &'a Nav,
    pub runner: &'a Rc<Runner>,
    pub colors: &'a Palette,
    pub rail: RailState,
    pub server: &'a str,
    pub inner: &'a NavigatorController<AppState>,
    pub source: &'a Rc<NavigatorSource>,
    /// Agents that need the user; counted only while the sidebar is hidden.
    pub waiting: usize,
    /// Opens the waiting agents anchored to the pill's window rect.
    pub open_needs_you: OpenAnchored,
    /// The stage is wide enough that `/sessions` shows the map rather than the phone's list.
    pub mapped: bool,
}

fn none() -> AnyView<AppState> {
    any(SizedBox::<AppState>(Some(0.0), Some(0.0)))
}

/// A bar over the stage, its bottom rule drawn over the last pixel so the page keeps its size.
fn banded(height: f64, colors: &Palette, content: impl View<AppState>) -> AnyView<AppState> {
    let rule = SizedBox::<AppState>(None, Some(HAIRLINE))
        .child(colored_box::<AppState>().fill(colors.hairline));
    let under = column::<AppState>()
        .flex(1, SizedBox::<AppState>(Some(0.0), None))
        .child(rule)
        .cross_axis(CrossAxisAlignment::Stretch);
    any(SizedBox::<AppState>(None, Some(height)).child(
        stack()
            .child(container(content).fill(colors.bar).expand())
            .child(under),
    ))
}

/// The bar over the stage with no session attached: the sidebar toggle and Go to.
pub fn empty_bar(env: &StageEnv<'_>) -> AnyView<AppState> {
    banded(
        f64::from(TAB_BAR_HEIGHT),
        env.colors,
        tab_bar::empty_tab_bar(env),
    )
}

const WELCOME_TITLE: &str = "Welcome back";
const WELCOME_HINT: &str = "or pick a session on the left";
const PICK_TITLE: &str = "Pick a session";
const PICK_LINE: &str = "Choose one on the left, or start a new one.";
const TITLE_SIZE: f32 = 22.0;
const LINE_SIZE: f32 = 13.0;
const LINE_HEIGHT: f32 = 20.0;
const HINT_SIZE: f32 = 12.0;
const BODY_GAP: f64 = 14.0;
const BODY_PADDING: f64 = 40.0;
const RESUME_HEIGHT: f64 = 48.0;

/// The session the empty stage offers to go back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastSession {
    pub id: String,
    pub name: String,
    /// When this device last opened it, in milliseconds.
    pub opened_ms: u64,
}

/// The running session this device opened most recently; `recency` is the connected server's.
pub fn last_session(sessions: &[Session], recency: &HashMap<String, u64>) -> Option<LastSession> {
    sessions
        .iter()
        .filter(|session| session.status == SessionStatus::Running)
        .filter_map(|session| {
            Some(LastSession {
                id: session.id.clone(),
                name: session.name.clone(),
                opened_ms: *recency.get(&session.id)?,
            })
        })
        .max_by_key(|target| target.opened_ms)
}

/// Under a minute, and a stamp ahead of the clock, read `just now`.
fn last_seen_line(name: &str, opened_ms: u64, now_ms: u64) -> String {
    match waiting_for(Some(opened_ms / 1000), now_ms / 1000).as_deref() {
        None | Some("now") => format!("You were in {name} just now."),
        Some(age) => format!("You were in {name} {age} ago."),
    }
}

/// Attaches the session with this id.
pub type Attach = Rc<dyn Fn(&mut AppState, &str)>;

/// The stage's body with no session attached; `attach` is a sidebar row's press.
pub fn empty_body(
    colors: &Palette,
    target: Option<LastSession>,
    now_ms: u64,
    attach: Attach,
) -> AnyView<AppState> {
    let theme = active_theme();
    let title = inked(&theme.type_scale.title_large, colors.fg)
        .with_size(TITLE_SIZE)
        .with_weight(FontWeight::BOLD);
    let line = inked(&theme.type_scale.body_medium, colors.fg_muted)
        .with_size(LINE_SIZE)
        .with_line_height(LineHeight::Absolute(LINE_HEIGHT));
    let hint = inked(&theme.type_scale.body_small, colors.fg_dim).with_size(HINT_SIZE);
    let children = match target {
        Some(target) => {
            let seen = last_seen_line(&target.name, target.opened_ms, now_ms);
            let id = target.id;
            let resume = SizedBox::<AppState>(None, Some(RESUME_HEIGHT)).child(
                button(
                    format!("Resume {}", target.name),
                    move |state: &mut AppState| attach(state, &id),
                )
                .label_alignment(Alignment::CENTER),
            );
            vec![
                any(text(WELCOME_TITLE).style(title)),
                any(text(seen).style(line)),
                any(resume),
                any(text(WELCOME_HINT).style(hint)),
            ]
        }
        None => vec![
            any(text(PICK_TITLE).style(title)),
            any(text(PICK_LINE).style(line)),
        ],
    };
    let body = column::<AppState>()
        .children(children)
        .gap(BODY_GAP)
        .main_axis(MainAxisAlignment::Center)
        .cross_axis(CrossAxisAlignment::Center);
    any(Align(
        Alignment::CENTER,
        Padding(EdgeInsets::all(BODY_PADDING), body),
    ))
}

/// `page` is the page on the stage, if one is; `chrome` the mounted terminal's otherwise.
pub fn bars(
    env: &StageEnv<'_>,
    page: Option<StageMode>,
    chrome: Option<&TerminalChrome>,
) -> AnyView<AppState> {
    if let Some(page) = page {
        return banded(
            f64::from(TAB_BAR_HEIGHT),
            env.colors,
            page_bar::page_bar(env, page),
        );
    }
    let Some(chrome) = chrome.filter(|chrome| !chrome.immersive) else {
        return none();
    };
    banded(
        f64::from(TAB_BAR_HEIGHT),
        env.colors,
        tab_bar::tab_bar(env, chrome),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_empty_stage_reads_exactly_as_specified() {
        assert_eq!(WELCOME_TITLE, "Welcome back");
        assert_eq!(WELCOME_HINT, "or pick a session on the left");
        assert_eq!(PICK_TITLE, "Pick a session");
        assert_eq!(PICK_LINE, "Choose one on the left, or start a new one.");
    }

    #[test]
    fn the_last_seen_line_ages_in_the_needs_you_wording() {
        let now = 1_000_000_000;
        let line = |ago_s: u64| last_seen_line("dev", now - ago_s * 1000, now);
        assert_eq!(line(0), "You were in dev just now.");
        assert_eq!(line(59), "You were in dev just now.");
        assert_eq!(line(12 * 60), "You were in dev 12m ago.");
        assert_eq!(line(3 * 3600), "You were in dev 3h ago.");
        assert_eq!(line(2 * 86_400), "You were in dev 2d ago.");
        assert_eq!(
            last_seen_line("dev", now + 5_000, now),
            "You were in dev just now."
        );
    }
}
