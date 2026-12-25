//! The bar above the page: the tab bar while the stage shows the session, reading the mounted
//! terminal only through `terminal::di` (immersive hides it), and the page bar over every page.

pub mod page_bar;
pub mod tab_bar;

use std::rc::Rc;

use frust::authoring::Rect;
use frust::{AnyView, Get, GetUntracked, NavigatorController, SizedBox, View, any, container};

use crate::AppState;
use crate::connection::{CAP_PANE_STREAMS, host_of};
use crate::features::settings::domain::entities::{RailState, WorkbenchPrefs};
use crate::features::terminal::di::{TerminalChrome, terminal_chrome};
use crate::routes::Nav;
pub(super) use crate::ui::anchor::AnchorProbe;
use crate::ui::palette::Palette;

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
    if !(pane_attached && prefs.enabled && prefs.show_all_panes) {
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

fn banded(
    height: f64,
    fill: frust::authoring::Color,
    content: impl View<AppState>,
) -> AnyView<AppState> {
    any(SizedBox::<AppState>(None, Some(height)).child(container(content).fill(fill).expand()))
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
            env.colors.bar,
            page_bar::page_bar(env, page),
        );
    }
    let Some(chrome) = chrome.filter(|chrome| !chrome.immersive) else {
        return none();
    };
    banded(
        f64::from(TAB_BAR_HEIGHT),
        env.colors.bar,
        tab_bar::tab_bar(env, chrome),
    )
}
