//! The 28 px status line: the mode, the server with its link dot, the path, and on the trailing
//! side the shortcut hint, the grid size, the latency and the key-bar toggle.

use std::rc::Rc;

use frust::authoring::{Color, Size};
use frust::{Get, View, icons};
use frust_glyph::{BadgeVariant, glyph_status_bar, status_dot, status_segment, status_view};

use crate::AppState;
use crate::features::settings::domain::entities::RailState;
use crate::features::terminal::di::TerminalChrome;
use crate::features::terminal::domain::feed::LinkStatus;
use crate::ui::topbar::icon_button;

use super::super::commands::CommandId;
use super::super::state::STATUS_LINE_HEIGHT;
use super::super::status::{DotTone, StatusLine};
use super::super::strip::open_server_menu;
use super::StageEnv;

pub const HINT: &str = "hold \u{2318} for shortcuts";
pub const SHOW_KEYS_LABEL: &str = "Show key bar";
pub const HIDE_KEYS_LABEL: &str = "Hide key bar";
const KEYS_WIDTH: f64 = 40.0;

fn variant_of(tone: DotTone) -> BadgeVariant {
    match tone {
        DotTone::Neutral => BadgeVariant::Neutral,
        DotTone::Good => BadgeVariant::Success,
        DotTone::Warn => BadgeVariant::Warning,
        DotTone::Bad => BadgeVariant::Error,
    }
}

/// What the status line reads for this terminal.
pub fn line_of(env: &StageEnv<'_>, chrome: &TerminalChrome) -> StatusLine {
    StatusLine::build(
        chrome.read_only,
        env.server,
        &chrome.crumbs,
        chrome.pane_ordinal,
        chrome.grid,
        env.latency_ms,
        chrome.link.unwrap_or(LinkStatus::Connected),
        chrome.key_bar_visible,
    )
}

pub fn status_line(env: &StageEnv<'_>, chrome: &TerminalChrome) -> impl View<AppState> + use<> {
    let line = line_of(env, chrome);
    let mode = if chrome.read_only {
        BadgeVariant::Info
    } else {
        BadgeVariant::Accent
    };
    let mut leading = vec![status_segment::<AppState>(line.mode_text).filled(mode)];
    if !line.server.is_empty() {
        leading.push(
            status_segment::<AppState>(line.server.clone())
                .leading(status_dot(variant_of(line.dot)))
                .priority(4),
        );
    }
    if !line.path.is_empty() {
        let (runner, rail) = (Rc::clone(env.runner), env.rail);
        leading.push(
            status_segment::<AppState>(line.path.clone())
                .priority(3)
                .on_press(move |_state: &mut AppState| {
                    if rail != RailState::Expanded {
                        runner.run(CommandId::ToggleNavigator);
                    }
                }),
        );
    }
    let mut trailing = Vec::new();
    if env.runner.ui().chord_fired.get() {
        trailing.push(status_segment::<AppState>(HINT).muted(true).priority(1));
    }
    if !line.size.is_empty() {
        trailing.push(status_segment::<AppState>(line.size.clone()).priority(2));
    }
    let nav = env.nav.clone();
    trailing.push(
        status_segment::<AppState>(line.latency.clone())
            .on_press(move |state: &mut AppState| open_server_menu(state, &nav)),
    );
    trailing.push(status_view(key_toggle(env, line.key_bar_on)));
    glyph_status_bar(leading).trailing(trailing)
}

fn key_toggle(env: &StageEnv<'_>, on: bool) -> impl View<AppState> + use<> {
    let label = if on { HIDE_KEYS_LABEL } else { SHOW_KEYS_LABEL };
    let runner = Rc::clone(env.runner);
    let (ink, fill) = if on {
        (env.colors.amber, env.colors.amber_faint)
    } else {
        (env.colors.fg_dim, Color::TRANSPARENT)
    };
    icon_button(icons::EDIT, label, move |_state: &mut AppState| {
        runner.run(CommandId::ToggleKeyBar);
    })
    .ink(ink)
    .fill(fill)
    .icon_size(16.0)
    .box_size(Size::new(KEYS_WIDTH, f64::from(STATUS_LINE_HEIGHT)))
}
