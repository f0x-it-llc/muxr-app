//! The 44 px bar over a page on the stage (Overview, Monitor, Settings): the sidebar toggle, Back
//! to the terminal, the page's title and, on Overview and Monitor, its summary and controls.

use std::rc::Rc;

use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    AnyView, ConstrainedBox, CrossAxisAlignment, EdgeInsets, GestureDetector, IconSource, Padding,
    SizedBox, View, any, container, icon, row, semantics, text,
};

use crate::AppState;
use crate::connection::host_of;
use crate::features::monitor::di::{monitor_bar_controls, monitor_bar_summary};
use crate::features::servers::di::expect_servers_controller;
use crate::routes::{SETTINGS_ROUTE, TOKENS_ROUTE};
use crate::ui::palette::{active_theme, inked};
use crate::ui::spacing;

use super::super::map::view::page_controls;
use super::super::mode::{self, StageMode};
use super::super::shell::resume_target;
use super::StageEnv;
use super::tab_bar::sidebar_toggle;

pub const OVERVIEW_TITLE: &str = "Overview";
pub const MONITOR_TITLE: &str = "Monitor";
pub const SETTINGS_TITLE: &str = "Settings";
/// What Back reads with no terminal to return to.
pub const BACK_TO_SESSIONS: &str = "Sessions";
const BAR_HEIGHT: f64 = 44.0;
const BACK_HEIGHT: f64 = 32.0;
const BACK_RADIUS: f64 = 8.0;
const BACK_NAME_WIDTH: f64 = 140.0;
const BACK_SIZE: f32 = 13.0;
const CHEVRON_SIZE: f64 = 12.0;
const TITLE_SIZE: f32 = 14.0;

const CHEVRON_LEFT: IconSource = IconSource {
    d: "M 15.4 18 L 9.4 12 L 15.4 6 L 16.8 7.4 L 12.2 12 L 16.8 16.6 Z",
    design: 24.0,
};

/// Back's spoken name for the place it reads.
pub fn back_label(name: &str) -> String {
    format!("Back to {name}")
}

pub fn page_bar(env: &StageEnv<'_>, page: StageMode) -> AnyView<AppState> {
    let theme = active_theme();
    let colors = env.colors;
    let (summary, controls) = match page {
        StageMode::Map if env.mapped => {
            let (summary, controls) = page_controls(&env.source.sessions());
            (Some(summary), Some(controls))
        }
        StageMode::Monitor => {
            let server = server_name(env).unwrap_or_default();
            (
                Some(monitor_bar_summary(&server)),
                monitor_bar_controls::<AppState>(),
            )
        }
        _ => (None, None),
    };
    let title = text(title_of(env, page))
        .style(
            inked(&theme.type_scale.label_medium, colors.fg)
                .with_size(TITLE_SIZE)
                .with_weight(FontWeight::BOLD),
        )
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let summary = text(summary.unwrap_or_default())
        .style(inked(&theme.type_scale.label_small, colors.fg_dim))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let mut bar = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(sidebar_toggle(env))
        .child(back_button(env))
        .child(SizedBox::<AppState>(Some(spacing::MD), None))
        .child(title)
        .child(SizedBox::<AppState>(Some(spacing::MD), None))
        .flex(1, summary);
    if let Some(controls) = controls {
        bar = bar.child(controls);
    }
    any(bar.child(SizedBox::<AppState>(Some(spacing::SM), None)))
}

/// Server settings are named after the server they belong to.
fn title_of(env: &StageEnv<'_>, page: StageMode) -> String {
    match page {
        StageMode::Map | StageMode::Session => OVERVIEW_TITLE.to_string(),
        StageMode::Monitor => MONITOR_TITLE.to_string(),
        StageMode::Settings => {
            let path = env.nav.route_observer().path();
            let of_server = path == SETTINGS_ROUTE || path == TOKENS_ROUTE;
            of_server
                .then(|| server_name(env))
                .flatten()
                .unwrap_or_else(|| SETTINGS_TITLE.to_string())
        }
    }
}

/// The connected server's saved label, else its host.
fn server_name(env: &StageEnv<'_>) -> Option<String> {
    let info = env.source.sessions().connection.server_info;
    let endpoint = frust::Get::get(&info)?.endpoint;
    let saved = expect_servers_controller()
        .strip_faces()
        .into_iter()
        .find(|face| face.endpoint == endpoint);
    Some(saved.map_or_else(|| host_of(&endpoint).to_string(), |face| face.label))
}

fn back_button(env: &StageEnv<'_>) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let colors = env.colors;
    let target = resume_target(&env.source.sessions());
    let name = target
        .as_ref()
        .map_or_else(|| BACK_TO_SESSIONS.to_string(), |to| to.name.clone());
    let label = back_label(&name);
    let style = inked(&theme.type_scale.label_medium, colors.fg)
        .with_size(BACK_SIZE)
        .with_weight(FontWeight::MEDIUM);
    let face = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(icon(CHEVRON_LEFT).size(CHEVRON_SIZE).color(colors.fg_muted))
        .child(SizedBox::<AppState>(Some(spacing::XS), None))
        .child(
            ConstrainedBox().max_width(BACK_NAME_WIDTH).child(
                text(name)
                    .style(style)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            ),
        );
    let chip = container(
        SizedBox::<AppState>(None, Some(BACK_HEIGHT))
            .child(Padding(EdgeInsets::symmetric(spacing::MD, 0.0), face)),
    )
    .fill(colors.raised)
    .radius(BACK_RADIUS);
    let nav = env.nav.clone();
    let location = target.map(|to| to.location);
    let runner = Rc::clone(env.runner);
    let press = GestureDetector(Padding(
        EdgeInsets::symmetric(0.0, (BAR_HEIGHT - BACK_HEIGHT) / 2.0),
        chip,
    ))
    .on_tap(move |_state: &mut AppState| {
        runner.ui().close_overlay();
        mode::go(&nav, StageMode::Session, false, location.clone());
    });
    semantics(press).button().label(label)
}
