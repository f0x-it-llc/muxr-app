//! The tablet server menu: one popover to switch server, add one, and reach this server's
//! monitor, settings, lock and disconnect.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use frust::authoring::Rect;
use frust::icons::{ADD, CHEVRON_RIGHT};
use frust::{
    ButtonStyle, CrossAxisAlignment, EdgeInsets, Either, Get, NavigatorController, Padding,
    PopResult, SizedBox, View, any, button, column, container, divider, icon, row, scroll_view,
    text,
};
use frust_glyph::{glyph_dialog, section_header, show_glyph_dialog, tag};

use crate::AppState;
use crate::connection::{ConnectionController, TrustMode};
use crate::features::attention::di::{AttentionController, expect_attention_controller};
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::monitor::di::{
    VitalsSummary, VitalsSummaryController, expect_vitals_summary, whole_percent,
};
use crate::features::pro::di::{
    ProController, UpgradeContext, expect_pro_controller, show_upgrade_sheet_for,
};
use crate::features::pro::domain::entities::ProFeature;
use crate::features::servers::di::{
    ServersSwitcherController, SwitchGate, expect_servers_controller, last_seen_label, strip_gate,
};
use crate::features::servers::domain::entities::{FaceKind, ServerFace, SessionGlimpse};
use crate::features::sessions::di::shell_sessions;
use crate::features::terminal::di::terminal_facts;
use crate::routes::Nav;
use crate::ui::list_row::{ListRowView, list_row};
use crate::ui::paint::RADIUS_FULL;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::popover::{SheetHandle, show_popover};
use crate::ui::recency;
use crate::ui::spacing;

use super::mode::{StageMode, go};
use super::shell::resumable_terminal;

pub const ADD_SERVER_LABEL: &str = "Add server";
pub const LOCK_LABEL: &str = "Lock keyring";
pub const DISCONNECT_LABEL: &str = "Disconnect";
pub const KEEP_RUNNING_LINE: &str = "Its sessions keep running.";
pub(super) const CANCEL_LABEL: &str = "Cancel";
const SWITCH_LABEL_PREFIX: &str = "switch to ";
const MAX_PEEK_SESSIONS: usize = 3;

const SECTION_LABEL: &str = "THIS SERVER";
const MONITOR: &str = "Monitor";
const SERVER_SETTINGS: &str = "Server settings";
const PRO_TAG: &str = "Pro";
const LOCKED: &str = "locked";
const NEVER: &str = "not connected yet";
const FAILED: &str = "connection failed";

const ROW_HEIGHT: f64 = 44.0;
const DOT: f64 = 8.0;
const RING: f64 = 2.0;
const NOTE_SIZE: f32 = 11.0;
const PLUS_SIZE: f64 = 14.0;
const CHEVRON_SIZE: f64 = 12.0;

/// Where the menu's page rows lead; the frame that mounts the menu says how.
#[derive(Clone)]
pub struct ServerMenuActions {
    open_monitor: Rc<dyn Fn()>,
    open_server_settings: Rc<dyn Fn()>,
}

impl ServerMenuActions {
    pub fn new(
        open_monitor: impl Fn() + 'static,
        open_server_settings: impl Fn() + 'static,
    ) -> Self {
        ServerMenuActions {
            open_monitor: Rc::new(open_monitor),
            open_server_settings: Rc::new(open_server_settings),
        }
    }

    /// The page rows onto the frame's own stage.
    pub(super) fn on_stage(nav: &Nav) -> Self {
        let (monitor, settings) = (nav.clone(), nav.clone());
        ServerMenuActions::new(
            move || go_to(&monitor, StageMode::Monitor),
            move || go_to(&settings, StageMode::Settings),
        )
    }

    pub fn open_monitor(&self) {
        (self.open_monitor)();
    }

    pub fn open_server_settings(&self) {
        (self.open_server_settings)();
    }
}

/// Switches the stage to `mode`'s page; only the inner navigator moves.
pub(super) fn go_to(nav: &Nav, mode: StageMode) {
    go(nav, mode, terminal_facts().is_some(), resumable_terminal());
}

/// Resolved at the press that opens the menu: a row acts after the popover's exit.
#[derive(Clone)]
struct MenuEnv {
    overlays: NavigatorController<AppState>,
    nav: Nav,
    connection: Arc<ConnectionController>,
    switcher: Arc<ServersSwitcherController>,
    attention: Arc<AttentionController>,
    pro: Arc<ProController>,
    summary: Arc<VitalsSummaryController>,
    gate: SwitchGate,
    actions: ServerMenuActions,
}

/// Opens the menu below `anchor`, a window-coordinate rect; nothing without the frame's shared
/// session list, whose connection the rows read.
pub fn open_server_menu(
    state: &mut AppState,
    nav: &Nav,
    anchor: Rect,
    actions: ServerMenuActions,
) -> Option<SheetHandle> {
    let env = MenuEnv {
        overlays: state.overlays.clone(),
        nav: nav.clone(),
        connection: shell_sessions()?.connection,
        switcher: expect_servers_controller(),
        attention: expect_attention_controller(),
        pro: expect_pro_controller(),
        summary: expect_vitals_summary(),
        gate: strip_gate(&state.overlays, nav),
        actions,
    };
    Some(show_popover(&state.overlays, anchor, move |popover| {
        env.body(popover)
    }))
}

impl MenuEnv {
    fn body(&self, popover: &SheetHandle) -> impl View<AppState> + use<> {
        let colors = Palette::from_theme(&active_theme());
        let faces = self.switcher.strip_faces();
        let elsewhere = self.attention.elsewhere();
        let now_ms = epoch_millis();
        let live = faces
            .iter()
            .find(|face| face.kind == FaceKind::Live)
            .map(|face| face.label.clone());

        // erasure: rows of differing types into one column
        let mut rows = Vec::new();
        for face in &faces {
            rows.push(if face.kind == FaceKind::Live {
                any(self.live_row(popover, face, &colors))
            } else {
                let blocked = elsewhere
                    .iter()
                    .find(|server| server.endpoint == face.endpoint)
                    .map_or(0, |server| server.blocked);
                any(self.saved_row(popover, face, live.as_deref(), blocked, now_ms, &colors))
            });
        }
        rows.push(any(self.add_row(popover, &colors)));
        rows.push(any(Padding(
            EdgeInsets::symmetric(spacing::SM, spacing::XS),
            divider(colors.rule),
        )));
        rows.push(any(
            section_header::<AppState>(SECTION_LABEL).padding_x(spacing::MD)
        ));
        rows.push(any(self.monitor_row(popover, &colors)));
        rows.push(any(self.settings_row(popover, &colors)));
        rows.push(any(self.lock_row(popover, live.clone())));
        if live.is_some() {
            rows.push(any(self.disconnect_row(popover, live)));
        }
        scroll_view(
            column::<AppState>()
                .children(rows)
                .cross_axis(CrossAxisAlignment::Stretch),
        )
        .shrink_wrap(true)
    }

    fn live_row(
        &self,
        popover: &SheetHandle,
        face: &ServerFace,
        colors: &Palette,
    ) -> impl View<AppState> + use<> {
        let connected = self.connection.connected.get();
        let note = if self.connection.connecting.get() {
            "reconnecting".to_string()
        } else if !connected {
            "offline".to_string()
        } else {
            match self.connection.server_info.get() {
                Some(info) if info.latency_ms > 0 => {
                    format!("connected \u{b7} {}ms", info.latency_ms)
                }
                _ => "connected".to_string(),
            }
        };
        menu_row(face.label.clone())
            .selected(true)
            .leading(link_dot(connected, colors))
            .trailing(note_text(note, colors))
            .on_press(closing(popover, || {}))
    }

    fn saved_row(
        &self,
        popover: &SheetHandle,
        face: &ServerFace,
        current: Option<&str>,
        blocked: u32,
        now_ms: i64,
        colors: &Palette,
    ) -> impl View<AppState> + use<> {
        let seen = match &face.kind {
            FaceKind::Cached { last_seen_ms, .. } => {
                let elapsed = now_ms.saturating_sub(*last_seen_ms).max(0).unsigned_abs();
                recency::age_label(Duration::from_millis(elapsed))
            }
            FaceKind::Locked => LOCKED.to_string(),
            FaceKind::Failed { .. } => FAILED.to_string(),
            FaceKind::Never | FaceKind::Live => NEVER.to_string(),
        };
        let trailing = if blocked > 0 {
            let style = inked(&active_theme().type_scale.label_small, colors.warning);
            Either::Left(
                row()
                    .child(text(format!("{blocked} waiting")).style(style.with_size(NOTE_SIZE)))
                    .child(note_text(seen, colors))
                    .gap(spacing::SM)
                    .cross_axis(CrossAxisAlignment::Center),
            )
        } else {
            Either::Right(note_text(seen, colors))
        };
        // A cached server peeks first; the others switch at once.
        let peek = matches!(face.kind, FaceKind::Cached { .. });
        let env = self.clone();
        let (face_then, current) = (face.clone(), current.map(str::to_string));
        menu_row(face.label.clone())
            .leading(link_dot(false, colors))
            .dim(matches!(face.kind, FaceKind::Locked))
            .trailing(trailing)
            .on_press(closing(popover, move || {
                if peek {
                    open_peek(
                        &env.overlays,
                        &env.switcher,
                        &env.nav,
                        current.as_deref(),
                        &face_then,
                    );
                } else {
                    env.switcher
                        .select_endpoint(face_then.endpoint.clone(), &env.gate);
                }
            }))
    }

    fn add_row(&self, popover: &SheetHandle, colors: &Palette) -> impl View<AppState> + use<> {
        let env = self.clone();
        menu_row(ADD_SERVER_LABEL)
            .leading(icon(ADD).size(PLUS_SIZE).color(colors.fg_muted))
            .title_ink(colors.fg_muted)
            .on_press(closing(popover, move || {
                env.switcher.add(&env.gate, &env.nav)
            }))
    }

    fn monitor_row(&self, popover: &SheetHandle, colors: &Palette) -> impl View<AppState> + use<> {
        let usable = self.pro.can_use(ProFeature::ServerMonitor);
        let note = match self.summary.summary.get().filter(|_| usable) {
            Some(sample) => Either::Left(note_text(summary_text(&sample), colors)),
            None => Either::Right(tag::<AppState>(PRO_TAG)),
        };
        let env = self.clone();
        self.page_row(popover, MONITOR, note, colors, move || {
            if monitor_allowed(&env.pro, &env.overlays) {
                env.actions.open_monitor();
            }
        })
    }

    fn settings_row(&self, popover: &SheetHandle, colors: &Palette) -> impl View<AppState> + use<> {
        let version = self
            .connection
            .server_info
            .get()
            .filter(|info| !info.server_version.is_empty())
            .map(|info| format!("muxrd {}", info.server_version))
            .unwrap_or_default();
        let actions = self.actions.clone();
        let note = note_text(version, colors);
        self.page_row(popover, SERVER_SETTINGS, note, colors, move || {
            actions.open_server_settings()
        })
    }

    /// A row onto one of the server's own pages, inert while no server answers.
    fn page_row(
        &self,
        popover: &SheetHandle,
        title: &'static str,
        note: impl View<AppState>,
        colors: &Palette,
        then: impl Fn() + 'static,
    ) -> ListRowView<AppState> {
        let connected = self.connection.connected.get();
        let trailing = row()
            .child(note)
            .child(icon(CHEVRON_RIGHT).size(CHEVRON_SIZE).color(colors.fg_dim))
            .gap(spacing::TIGHT)
            .cross_axis(CrossAxisAlignment::Center);
        let row = menu_row(title).dim(!connected).trailing(trailing);
        if connected {
            row.on_press(closing(popover, then))
        } else {
            row
        }
    }

    fn lock_row(&self, popover: &SheetHandle, live: Option<String>) -> impl View<AppState> + use<> {
        let env = self.clone();
        menu_row(LOCK_LABEL).on_press(closing(popover, move || {
            let (switcher, nav) = (Arc::clone(&env.switcher), env.nav.clone());
            confirm(
                &env.overlays,
                live.clone(),
                LOCK_LABEL,
                ButtonStyle::Danger,
                move || switcher.lock(&nav),
            );
        }))
    }

    fn disconnect_row(
        &self,
        popover: &SheetHandle,
        live: Option<String>,
    ) -> impl View<AppState> + use<> {
        let env = self.clone();
        menu_row(DISCONNECT_LABEL).on_press(closing(popover, move || {
            let (switcher, nav) = (Arc::clone(&env.switcher), env.nav.clone());
            confirm(
                &env.overlays,
                live.clone(),
                DISCONNECT_LABEL,
                ButtonStyle::Ghost,
                move || switcher.disconnect_live(&nav),
            );
        }))
    }
}

/// Closes the popover once; `then` runs when its exit lands, so what it opens is not popped.
fn closing(popover: &SheetHandle, then: impl Fn() + 'static) -> impl Fn(&mut AppState) + 'static {
    let (popover, then) = (popover.clone(), Rc::new(then));
    move |_: &mut AppState| {
        let then = Rc::clone(&then);
        popover.close_then(move || then());
    }
}

fn confirm(
    overlays: &NavigatorController<AppState>,
    server: Option<String>,
    label: &'static str,
    style: ButtonStyle,
    then: impl Fn() + 'static,
) {
    let title = server.unwrap_or_else(|| label.to_string());
    let page = overlays.clone();
    show_glyph_dialog(
        overlays,
        move || {
            let (cancel, accept) = (page.clone(), page.clone());
            glyph_dialog()
                .title(title.clone())
                .body(KEEP_RUNNING_LINE)
                .action(
                    button(CANCEL_LABEL, move |_: &mut AppState| cancel.pop())
                        .style(ButtonStyle::Ghost)
                        .small(),
                )
                .action(
                    button(label, move |_: &mut AppState| {
                        accept.pop_with_result(PopResult::of(true))
                    })
                    .style(style)
                    .small(),
                )
        },
        move |_: &mut AppState, result: PopResult| {
            if result.take::<bool>().unwrap_or(false) {
                then();
            }
        },
    );
}

/// Monitor keeps the Sessions vitals row's gate: an unentitled tap meets the upgrade sheet.
pub(super) fn monitor_allowed(
    pro: &Arc<ProController>,
    overlays: &NavigatorController<AppState>,
) -> bool {
    let feature = ProFeature::ServerMonitor;
    if pro.can_use_untracked(feature) {
        return true;
    }
    if !pro.is_deciding(feature) {
        show_upgrade_sheet_for(
            overlays,
            Arc::clone(pro),
            feature,
            UpgradeContext {
                on_unlocked: Rc::new(|| {}),
                server_limit: None,
            },
        );
    }
    false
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
        None => KEEP_RUNNING_LINE.to_string(),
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

/// The cached server's peek, whose confirm runs the switch; `current` names the live server.
fn open_peek(
    overlays: &NavigatorController<AppState>,
    switcher: &Arc<ServersSwitcherController>,
    nav: &Nav,
    current: Option<&str>,
    face: &ServerFace,
) {
    let Some(peek) = peek_of(face, current, epoch_millis()) else {
        return;
    };
    let peek = Rc::new(peek);
    let page = overlays.clone();
    let (switcher, nav) = (Arc::clone(switcher), nav.clone());
    let endpoint = face.endpoint.clone();
    show_glyph_dialog(
        overlays,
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

fn posture_text(mode: TrustMode) -> &'static str {
    match mode {
        TrustMode::System => "tls",
        TrustMode::Pinned => "pinned",
        TrustMode::NoVerification => "insecure",
    }
}

fn summary_text(summary: &VitalsSummary) -> String {
    let mut text = format!(
        "cpu {}% \u{b7} mem {}%",
        whole_percent(summary.cpu_percent),
        whole_percent(summary.memory_used_fraction * 100.0)
    );
    if let Some(disk) = &summary.fullest_disk {
        let used = whole_percent(disk.used_fraction * 100.0);
        text.push_str(&format!(" \u{b7} disk {used}%"));
    }
    text
}

fn menu_row(title: impl Into<String>) -> ListRowView<AppState> {
    list_row(title).height(ROW_HEIGHT)
}

fn link_dot(connected: bool, colors: &Palette) -> impl View<AppState> + use<> {
    let dot = container(SizedBox::<AppState>(Some(DOT), Some(DOT))).radius(RADIUS_FULL);
    if connected {
        dot.fill(colors.success)
    } else {
        dot.border(colors.outline, RING)
    }
}

fn note_text(note: String, colors: &Palette) -> impl View<AppState> + use<> {
    let style = inked(&active_theme().type_scale.label_small, colors.fg_dim);
    text(note).style(style.with_size(NOTE_SIZE)).max_lines(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(kind: FaceKind) -> ServerFace {
        ServerFace {
            endpoint: "backend:50051".to_string(),
            label: "backend".to_string(),
            trust_mode: TrustMode::System,
            read_only: false,
            kind,
        }
    }

    #[test]
    fn the_posture_reads_how_the_server_is_trusted() {
        assert_eq!(posture_text(TrustMode::System), "tls");
        assert_eq!(posture_text(TrustMode::Pinned), "pinned");
        assert_eq!(posture_text(TrustMode::NoVerification), "insecure");
    }

    #[test]
    fn the_peek_names_the_current_server_and_caps_the_sessions() {
        let glimpse = |name: &str| SessionGlimpse {
            name: name.to_string(),
            backend: "zellij".to_string(),
            running: true,
            meta_line: String::new(),
        };
        let kind = FaceKind::Cached {
            sessions: ["a", "b", "c", "d"].map(glimpse).to_vec(),
            last_seen_ms: 700_000,
            page: None,
        };
        let peek = peek_of(&face(kind), Some("precision"), 1_000_000).expect("cached");
        assert_eq!(peek.sessions.len(), 3);
        assert_eq!(peek.seen, "last seen 5 minutes ago \u{b7} muxrd ?");
        assert_eq!(peek.switch_label, "switch to backend");
        assert!(peek.note.starts_with("precision disconnects"));
        assert!(peek_of(&face(FaceKind::Locked), None, 0).is_none());
    }
}
