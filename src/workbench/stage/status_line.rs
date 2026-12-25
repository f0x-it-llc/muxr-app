//! The 28 px status line: the mode, the server with its link dot, the path, and on the trailing
//! side the shortcut hint, the grid size, the latency and the key-bar toggle.

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::{Color, Rect, Size};
use frust::{Get, View, icons};
use frust_glyph::{BadgeVariant, glyph_status_bar, status_dot, status_segment, status_view};

use crate::AppState;
use crate::features::settings::domain::entities::RailState;
use crate::features::terminal::di::TerminalChrome;
use crate::features::terminal::domain::feed::LinkStatus;
use crate::ui::topbar::icon_button;

use super::super::commands::CommandId;
use super::super::server_menu::{ServerMenuActions, open_server_menu};
use super::super::state::STATUS_LINE_HEIGHT;
use super::super::status::{DotTone, StatusLine};
use super::{AnchorProbe, StageEnv, mirrored_panes};

pub const HINT: &str = "hold \u{2318} for shortcuts";
pub const SHOW_KEYS_LABEL: &str = "Show key bar";
pub const HIDE_KEYS_LABEL: &str = "Hide key bar";
const KEYS_WIDTH: f64 = 40.0;
/// What the menu aligns to: the latency segment, which sits just before the key-bar toggle.
const LATENCY_ANCHOR_WIDTH: f64 = 48.0;
/// A segment's minimum width that equals its natural one: it is dropped, never ellipsized.
const RIGID: f64 = 1.0e6;
/// What the path ellipsizes down to before anything else gives way.
const PATH_MIN_WIDTH: f64 = 96.0;
/// Below this stage width the shortcut hint does not fit beside the rest, so it goes first.
pub const HINT_MIN_STAGE_WIDTH: f64 = 800.0;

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
                .min_width(RIGID)
                .priority(4),
        );
    }
    if !line.path.is_empty() {
        let (runner, rail) = (Rc::clone(env.runner), env.rail);
        leading.push(
            status_segment::<AppState>(line.path.clone())
                .min_width(PATH_MIN_WIDTH)
                .priority(3)
                .on_press(move |_state: &mut AppState| {
                    if rail != RailState::Expanded {
                        runner.run(CommandId::ToggleNavigator);
                    }
                }),
        );
    }
    let pane_attached = env.runner.context().pane_attached;
    if let Some(count) = mirrored_panes(pane_attached, env.runner.prefs()) {
        leading.push(
            status_segment::<AppState>(pane_count_text(count))
                .muted(true)
                .min_width(RIGID)
                .priority(2),
        );
    }
    let mut trailing = Vec::new();
    if hint_shown(env) {
        trailing.push(
            status_segment::<AppState>(HINT)
                .muted(true)
                .min_width(RIGID)
                .priority(1),
        );
    }
    if !line.size.is_empty() {
        trailing.push(status_segment::<AppState>(line.size.clone()).min_width(RIGID));
    }
    // A segment's press carries no rect, so the bar's own is probed and the segment's derived.
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let (nav, bar) = (env.nav.clone(), Rc::clone(&anchor));
    let menu = ServerMenuActions::on_stage(env.nav);
    trailing.push(
        status_segment::<AppState>(line.latency.clone())
            .min_width(RIGID)
            .on_press(move |state: &mut AppState| {
                open_server_menu(state, &nav, latency_anchor(bar.get()), menu.clone());
            }),
    );
    trailing.push(status_view(key_toggle(env, line.key_bar_on)));
    AnchorProbe {
        child: glyph_status_bar(leading).trailing(trailing),
        anchor,
    }
}

fn latency_anchor(bar: Rect) -> Rect {
    let right = bar.x1 - KEYS_WIDTH;
    Rect::new(right - LATENCY_ANCHOR_WIDTH, bar.y0, right, bar.y1)
}

fn pane_count_text(count: usize) -> String {
    let noun = if count == 1 { "pane" } else { "panes" };
    format!("{count} {noun}")
}

/// The hint waits for a chord, and gives way first when the stage is short.
pub fn hint_shown(env: &StageEnv<'_>) -> bool {
    env.runner.ui().chord_fired.get()
        && env
            .stage_width
            .is_none_or(|width| width >= HINT_MIN_STAGE_WIDTH)
}

fn key_toggle(env: &StageEnv<'_>, on: bool) -> impl View<AppState> + use<> {
    let label = if on { HIDE_KEYS_LABEL } else { SHOW_KEYS_LABEL };
    let runner = Rc::clone(env.runner);
    let (ink, fill) = if on {
        (env.colors.on_selected, env.colors.selected)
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
