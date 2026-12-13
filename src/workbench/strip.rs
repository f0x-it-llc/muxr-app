//! The strip column: a tile per saved server in the switcher's order, "Add server", and the four
//! modes below. Taps ride the servers slice's select path and gates and `mode::go`; Glyph has no
//! popover yet, so a cached tile's peek is a small dialog.

use std::rc::Rc;
use std::sync::Arc;

use frust::{
    ButtonStyle, CrossAxisAlignment, Get, GetUntracked, IconSource, NavigatorController, PopResult,
    SizedBox, View, button, column, icons, semantics, text,
};
use frust_glyph::{
    BadgeVariant, RailItem, avatar, glyph_dialog, glyph_rail, rail_item, show_glyph_dialog,
};

use crate::AppState;
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::monitor::di::expect_vitals_summary;
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::servers::di::{
    ServersSwitcherController, expect_servers_controller, last_seen_label, show_monitor_upgrade,
    strip_gate,
};
use crate::features::servers::domain::entities::{FaceKind, ServerFace, SessionGlimpse};
use crate::features::sessions::di::NavigatorActions;
use crate::features::terminal::di::terminal_facts;
use crate::routes::Nav;
use crate::ui::palette::{Palette, active_theme, inked};

use super::mode::{StageMode, go, mode_of};
use super::navigator::model::posture_text;
use super::navigator::source::NavigatorSource;
use super::state::STRIP_WIDTH;

pub const ADD_SERVER_LABEL: &str = "Add server";
pub const SESSIONS_LABEL: &str = "Sessions";
pub const MAP_LABEL: &str = "Map";
pub const MONITOR_LABEL: &str = "Monitor";
pub const SETTINGS_LABEL: &str = "Settings";
const MAX_PEEK_SESSIONS: usize = 3;
const TILE: f64 = 32.0;
const RAIL_PAD: f64 = 8.0;
const ITEM_PITCH: f64 = 48.0;
const SWITCH_LABEL_PREFIX: &str = "switch to ";
const CANCEL_LABEL: &str = "Cancel";
pub const LOCK_LABEL: &str = "Lock keyring";
pub const DISCONNECT_LABEL: &str = "Disconnect";
pub const NEW_SESSION_LABEL: &str = "New session\u{2026}";

#[derive(Clone, Copy)]
enum LiveChoice {
    NewSession,
    Lock,
    Disconnect,
}

/// The accessibility label of a server tile.
pub fn tile_label(face: &ServerFace, needs_you: u32, now_ms: i64) -> String {
    let label = &face.label;
    match &face.kind {
        FaceKind::Live => match needs_you {
            0 => format!("{label}, connected"),
            1 => format!("{label}, connected, 1 agent needs you"),
            n => format!("{label}, connected, {n} agents need you"),
        },
        FaceKind::Cached { last_seen_ms, .. } => {
            format!(
                "{label}, {}, tap to connect",
                last_seen_label(*last_seen_ms, now_ms)
            )
        }
        FaceKind::Never => format!("{label}, not connected yet, tap to connect"),
        FaceKind::Locked => format!("{label}, locked, tap to unlock"),
        FaceKind::Failed { .. } => format!("{label}, connection failed, tap to retry"),
    }
}

fn initial_of(label: &str) -> String {
    label
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string())
}

fn tile(face: &ServerFace, needs_you: u32, now_ms: i64, colors: &Palette) -> RailItem<AppState> {
    let item = rail_item(tile_label(face, needs_you, now_ms));
    let letter = initial_of(&face.label);
    match &face.kind {
        FaceKind::Live => {
            let item = item.view(avatar(letter).size(TILE).status(BadgeVariant::Success));
            if needs_you > 0 { item.badge("") } else { item }
        }
        FaceKind::Cached { .. } => {
            item.view(avatar(letter).size(TILE).status(BadgeVariant::Neutral))
        }
        FaceKind::Never => item.view(avatar(letter).size(TILE).foreground(colors.fg_faintest)),
        FaceKind::Failed { .. } => item.view(
            avatar(letter)
                .size(TILE)
                .foreground(colors.fg_faintest)
                .status(BadgeVariant::Error),
        ),
        FaceKind::Locked => item.icon(icons::LOCK),
    }
}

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
        icon: icons::FORUM,
    },
    ModeItem {
        mode: StageMode::Map,
        label: MAP_LABEL,
        icon: icons::GLOBE,
    },
    ModeItem {
        mode: StageMode::Monitor,
        label: MONITOR_LABEL,
        icon: icons::SCHEDULE,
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

/// Monitor keeps the Sessions vitals row's gate: an unentitled tap meets the upgrade sheet.
pub(super) fn open_mode(state: &mut AppState, nav: &Nav, mode: StageMode) {
    if mode == StageMode::Monitor {
        let pro = expect_pro_controller();
        let feature = ProFeature::ServerMonitor;
        if !pro.can_use_untracked(feature) {
            if !pro.is_deciding(feature) {
                show_monitor_upgrade(&state.overlays);
            }
            return;
        }
    }
    go(nav, mode, terminal_facts().is_some());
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
                FaceKind::Cached { .. } => open_peek(state, &switcher, &nav, &faces, face),
                FaceKind::Never | FaceKind::Locked | FaceKind::Failed { .. } => {
                    let gate = strip_gate(&state.overlays, &nav);
                    switcher.select_endpoint(face.endpoint.clone(), &gate);
                }
            }
        }
    };
    let rail = glyph_rail(items)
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

/// What the peek shows beside its title, from the cached face.
pub struct Peek {
    pub title: String,
    pub posture: &'static str,
    pub seen: String,
    pub sessions: Vec<SessionGlimpse>,
    pub switch_label: String,
    pub note: String,
}

pub fn peek_of(face: &ServerFace, current: Option<&str>, now_ms: i64) -> Option<Peek> {
    let FaceKind::Cached {
        sessions,
        last_seen_ms,
        page,
    } = &face.kind
    else {
        return None;
    };
    let version = page
        .as_ref()
        .and_then(|page| page.info.as_ref())
        .map(|info| info.server_version.trim())
        .filter(|version| !version.is_empty())
        .unwrap_or("?");
    let note = match current {
        Some(current) => {
            format!("{current} disconnects; its sessions keep running.")
        }
        None => "Its sessions keep running.".to_string(),
    };
    Some(Peek {
        title: face.label.clone(),
        posture: posture_text(face.trust_mode),
        seen: format!(
            "{} \u{b7} muxrd {version}",
            last_seen_label(*last_seen_ms, now_ms)
        ),
        sessions: sessions.iter().take(MAX_PEEK_SESSIONS).cloned().collect(),
        switch_label: format!("{SWITCH_LABEL_PREFIX}{}", face.label),
        note,
    })
}

fn open_peek(
    state: &mut AppState,
    switcher: &Arc<ServersSwitcherController>,
    nav: &Nav,
    faces: &[ServerFace],
    face: &ServerFace,
) {
    let current = faces
        .iter()
        .find(|face| face.kind == FaceKind::Live)
        .map(|face| face.label.as_str());
    let Some(peek) = peek_of(face, current, epoch_millis()) else {
        return;
    };
    let peek = Rc::new(peek);
    let page = state.overlays.clone();
    let (switcher, nav) = (Arc::clone(switcher), nav.clone());
    let endpoint = face.endpoint.clone();
    show_glyph_dialog(
        &state.overlays,
        move || peek_dialog(&peek, &page),
        move |state: &mut AppState, result: PopResult| {
            if result.take::<bool>().unwrap_or(false) {
                let gate = strip_gate(&state.overlays, &nav);
                switcher.select_endpoint(endpoint.clone(), &gate);
            }
        },
    );
}

fn peek_dialog(
    peek: &Peek,
    page: &NavigatorController<AppState>,
) -> frust_glyph::GlyphDialogView<AppState> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let small = &theme.type_scale.body_small;
    let mut lines = column()
        .child(text(peek.posture).style(inked(small, colors.fg_dim)))
        .child(text(peek.seen.clone()).style(inked(small, colors.fg_dim)));
    for glimpse in &peek.sessions {
        let line = format!("{} \u{b7} {}", glimpse.name, glimpse.backend);
        lines = lines.child(text(line).style(inked(small, colors.fg)));
    }
    lines = lines.child(text(peek.note.clone()).style(inked(small, colors.fg_faintest)));
    let (cancel, confirm) = (page.clone(), page.clone());
    glyph_dialog()
        .title(peek.title.clone())
        .content(lines.cross_axis(CrossAxisAlignment::Stretch))
        .action(
            button(CANCEL_LABEL, move |_state: &mut AppState| cancel.pop())
                .style(ButtonStyle::Ghost)
                .small(),
        )
        .action(
            button(peek.switch_label.clone(), move |_state: &mut AppState| {
                confirm.pop_with_result(PopResult::of(true))
            })
            .style(ButtonStyle::Primary)
            .small(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::TrustMode;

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
    fn the_peek_names_the_current_server_and_caps_the_sessions() {
        let glimpse = |name: &str| SessionGlimpse {
            name: name.to_string(),
            backend: "zellij".to_string(),
            running: true,
            meta_line: String::new(),
        };
        let mut kind = cached(300_000);
        if let FaceKind::Cached { sessions, .. } = &mut kind {
            *sessions = ["a", "b", "c", "d"].map(glimpse).to_vec();
        }
        let peek = peek_of(&face(kind), Some("precision"), 1_000_000).expect("cached");
        assert_eq!(peek.sessions.len(), 3);
        assert_eq!(peek.seen, "last seen 5 minutes ago \u{b7} muxrd ?");
        assert_eq!(peek.switch_label, "switch to backend");
        assert!(peek.note.starts_with("precision disconnects"));
        assert!(peek_of(&face(FaceKind::Locked), None, 0).is_none());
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
