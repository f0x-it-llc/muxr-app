//! The strip column: a tile per saved server in the switcher's order, "Add server", and the four
//! modes below. Taps ride the servers slice's select path and gates and `mode::go`; Glyph has no
//! popover yet, so a cached tile's peek is a small dialog.

use std::sync::Arc;

use frust::{
    ButtonStyle, Get, GetUntracked, IconSource, PopResult, SizedBox, View, button, icons, semantics,
};
use frust_glyph::{RailItem, glyph_dialog, glyph_rail, rail_item, show_glyph_dialog};

use crate::AppState;
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::monitor::di::expect_vitals_summary;
use crate::features::pro::di::expect_pro_controller;
use crate::features::servers::di::{
    STRIP_WIDTH, ServersSwitcherController, expect_servers_controller, strip_gate,
    strip_tile as tile,
};
use crate::features::servers::domain::entities::{FaceKind, ServerFace};
use crate::features::sessions::di::NavigatorActions;
use crate::features::terminal::di::terminal_facts;
use crate::routes::Nav;
use crate::ui::palette::{Palette, active_theme};

use super::icons::{MAP_MARK, MONITOR_MARK, SESSION_MARK};
use super::mode::{StageMode, go, mode_of};
use super::navigator::model::posture_text;
use super::navigator::source::NavigatorSource;
use super::server_menu::{CANCEL_LABEL, monitor_allowed, open_peek};
use super::shell::resumable_terminal;

pub use super::server_menu::{ADD_SERVER_LABEL, DISCONNECT_LABEL, LOCK_LABEL};
pub const SESSIONS_LABEL: &str = "Sessions";
pub const MAP_LABEL: &str = "Map";
pub const MONITOR_LABEL: &str = "Monitor";
pub const SETTINGS_LABEL: &str = "Settings";
const RAIL_PAD: f64 = 8.0;
const ITEM_PITCH: f64 = 48.0;
pub const NEW_SESSION_LABEL: &str = "New session\u{2026}";

#[derive(Clone, Copy)]
enum LiveChoice {
    NewSession,
    Lock,
    Disconnect,
}

/// Corner radius of a strip tile (design: 10).
pub const TILE_RADIUS: f64 = 10.0;

fn blocked_agents() -> u32 {
    NavigatorSource::current()
        .and_then(|source| source.model())
        .and_then(|model| model.header.agents)
        .map_or(0, |agents| agents.blocked)
}

struct ModeItem {
    mode: StageMode,
    label: &'static str,
    icon: IconSource,
}

const MODES: [ModeItem; 4] = [
    ModeItem {
        mode: StageMode::Session,
        label: SESSIONS_LABEL,
        icon: SESSION_MARK,
    },
    ModeItem {
        mode: StageMode::Map,
        label: MAP_LABEL,
        icon: MAP_MARK,
    },
    ModeItem {
        mode: StageMode::Monitor,
        label: MONITOR_LABEL,
        icon: MONITOR_MARK,
    },
    ModeItem {
        mode: StageMode::Settings,
        label: SETTINGS_LABEL,
        icon: icons::SETTINGS,
    },
];

/// The modes shown: Monitor only when the server offers vitals, as the Sessions vitals row.
fn visible_modes(vitals_available: bool) -> Vec<&'static ModeItem> {
    MODES
        .iter()
        .filter(|item| item.mode != StageMode::Monitor || vitals_available)
        .collect()
}

fn mode_rail(nav: &Nav) -> impl View<AppState> + use<> {
    let modes = visible_modes(expect_vitals_summary().available.get());
    let current = mode_of(&nav.route_observer().path());
    let selected = modes.iter().position(|item| Some(item.mode) == current);
    let items: Vec<RailItem<AppState>> = modes
        .iter()
        .map(|item| rail_item(item.label).icon(item.icon))
        .collect();
    let chosen: Vec<StageMode> = modes.iter().map(|item| item.mode).collect();
    let nav = nav.clone();
    let height = items.len() as f64 * ITEM_PITCH + 2.0 * RAIL_PAD;
    SizedBox::<AppState>(Some(f64::from(STRIP_WIDTH)), Some(height)).child(
        glyph_rail(items)
            .selected(selected)
            .on_select(move |state: &mut AppState, index| {
                if let Some(mode) = chosen.get(index) {
                    open_mode(state, &nav, *mode);
                }
            }),
    )
}

pub(super) fn open_mode(state: &mut AppState, nav: &Nav, mode: StageMode) {
    if mode == StageMode::Monitor && !monitor_allowed(&expect_pro_controller(), &state.overlays) {
        return;
    }
    go(nav, mode, terminal_facts().is_some(), resumable_terminal());
}

/// The strip's content, rebuilt with the frame whenever the faces, the route or the agents move.
pub fn strip_view(nav: &Nav) -> impl View<AppState> + use<> {
    let switcher = expect_servers_controller();
    let faces = switcher.strip_faces();
    let colors = Palette::from_theme(&active_theme());
    let now_ms = epoch_millis();
    let needs_you = blocked_agents();
    let live = faces.iter().position(|face| face.kind == FaceKind::Live);
    let mut items: Vec<RailItem<AppState>> = faces
        .iter()
        .map(|face| {
            let blocked = if face.kind == FaceKind::Live {
                needs_you
            } else {
                0
            };
            tile(face, blocked, now_ms, &colors)
        })
        .collect();
    items.push(rail_item(ADD_SERVER_LABEL).icon(icons::ADD));
    let nav = nav.clone();
    let on_tile = {
        let (switcher, faces, nav) = (Arc::clone(&switcher), faces.clone(), nav.clone());
        move |state: &mut AppState, index: usize| {
            let Some(face) = faces.get(index) else {
                switcher.add(&strip_gate(&state.overlays, &nav), &nav);
                return;
            };
            match &face.kind {
                FaceKind::Live => open_live_menu(state, &switcher, &nav, face),
                FaceKind::Cached { .. } => {
                    let current = faces
                        .iter()
                        .find(|face| face.kind == FaceKind::Live)
                        .map(|face| face.label.as_str());
                    open_peek(&state.overlays, &switcher, &nav, current, face);
                }
                FaceKind::Never | FaceKind::Locked | FaceKind::Failed { .. } => {
                    let gate = strip_gate(&state.overlays, &nav);
                    switcher.select_endpoint(face.endpoint.clone(), &gate);
                }
            }
        }
    };
    let rail = glyph_rail(items)
        .item_radius(TILE_RADIUS)
        .selected(live)
        .on_select(on_tile)
        .trailing(mode_rail(&nav));
    semantics(rail).label(super::shell::STRIP_LABEL)
}

/// The live server's menu, as the header of the navigator opens it; nothing when no server is live.
pub(super) fn open_server_menu(state: &mut AppState, nav: &Nav) {
    let switcher = expect_servers_controller();
    let Some(face) = switcher
        .strip_faces()
        .into_iter()
        .find(|face| face.kind == FaceKind::Live)
    else {
        return;
    };
    open_live_menu(state, &switcher, nav, &face);
}

fn open_live_menu(
    state: &mut AppState,
    switcher: &Arc<ServersSwitcherController>,
    nav: &Nav,
    face: &ServerFace,
) {
    let (title, posture) = (face.label.clone(), posture_text(face.trust_mode));
    let can_create = !face.read_only
        && NavigatorSource::current().is_some_and(|source| {
            let connection = source.sessions().connection;
            !connection.is_read_only.get_untracked()
                && !connection
                    .server_info
                    .get_untracked()
                    .is_some_and(|info| info.is_read_only)
        });
    let page = state.overlays.clone();
    let (switcher, nav) = (Arc::clone(switcher), nav.clone());
    show_glyph_dialog(
        &state.overlays,
        move || {
            let choose = |choice: LiveChoice| {
                let page = page.clone();
                move |_state: &mut AppState| page.pop_with_result(PopResult::of(choice))
            };
            let cancel = page.clone();
            let mut dialog = glyph_dialog().title(title.clone()).body(posture).action(
                button(CANCEL_LABEL, move |_state: &mut AppState| cancel.pop())
                    .style(ButtonStyle::Ghost)
                    .small(),
            );
            if can_create {
                dialog = dialog.action(
                    button(NEW_SESSION_LABEL, choose(LiveChoice::NewSession))
                        .style(ButtonStyle::Secondary)
                        .small(),
                );
            }
            dialog
                .action(
                    button(DISCONNECT_LABEL, choose(LiveChoice::Disconnect))
                        .style(ButtonStyle::Ghost)
                        .small(),
                )
                .action(
                    button(LOCK_LABEL, choose(LiveChoice::Lock))
                        .style(ButtonStyle::Danger)
                        .small(),
                )
        },
        move |state: &mut AppState, result: PopResult| match result.take::<LiveChoice>() {
            Some(LiveChoice::NewSession) => open_new_session(state, &nav),
            Some(LiveChoice::Lock) => switcher.lock(&nav),
            Some(LiveChoice::Disconnect) => switcher.disconnect_live(&nav),
            None => {}
        },
    );
}

/// The live server's new-session dialog with its multiplexer choice; nothing without a frame's
/// session list to create into.
fn open_new_session(state: &mut AppState, nav: &Nav) {
    let Some(source) = NavigatorSource::current() else {
        return;
    };
    NavigatorActions::new(&nav.inner_navigator(), source.sessions().controller)
        .open_new_session_dialog(state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::TrustMode;
    use crate::features::servers::di::strip_tile_label as tile_label;

    fn face(kind: FaceKind) -> ServerFace {
        ServerFace {
            endpoint: "backend:50051".to_string(),
            label: "backend".to_string(),
            trust_mode: TrustMode::System,
            read_only: false,
            kind,
        }
    }

    fn cached(ago_ms: i64) -> FaceKind {
        FaceKind::Cached {
            sessions: Vec::new(),
            last_seen_ms: 1_000_000 - ago_ms,
            page: None,
        }
    }

    #[test]
    fn tiles_are_labelled_by_state() {
        assert_eq!(
            tile_label(&face(FaceKind::Live), 1, 0),
            "backend, connected, 1 agent needs you"
        );
        assert_eq!(
            tile_label(&face(FaceKind::Live), 0, 0),
            "backend, connected"
        );
        assert_eq!(
            tile_label(&face(cached(300_000)), 0, 1_000_000),
            "backend, last seen 5 minutes ago, tap to connect"
        );
        assert_eq!(
            tile_label(&face(FaceKind::Locked), 0, 0),
            "backend, locked, tap to unlock"
        );
    }

    #[test]
    fn monitor_shows_only_with_vitals() {
        assert_eq!(visible_modes(true).len(), 4);
        assert!(
            visible_modes(false)
                .iter()
                .all(|item| item.mode != StageMode::Monitor)
        );
    }
}
