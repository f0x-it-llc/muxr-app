//! The phone home's server button and the sheet it opens: the saved servers, then the connected
//! host's monitor, settings and lock, then the app's settings. Every row closes the sheet first and
//! acts after its exit.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use frust::icons::{ADD, CHEVRON_RIGHT};
use frust::{
    Component, CrossAxisAlignment, EdgeInsets, Either, Get, NavigatorController, Padding,
    SemanticsView, SizedBox, View, WindowMetrics, any, column, component, container, divider, icon,
    row, scroll_view, semantics, text,
};
use frust_glyph::section_header;

use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller, host_of};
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
    ReconnectBanner, ServersSwitcherController, SwitchGate, expect_servers_controller, strip_gate,
};
use crate::features::servers::domain::entities::{FaceKind, ServerFace};
use crate::routes::{APP_SETTINGS_ROUTE, MONITOR_ROUTE, Nav, SETTINGS_ROUTE};
use crate::ui::feedback;
use crate::ui::list_row::{ListRowView, list_row};
use crate::ui::paint::RADIUS_FULL;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::recency;
use crate::ui::sheet::{SheetHandle, show_sheet};
use crate::ui::spacing;
use crate::ui::topbar::title_button;

use super::shell_window_metrics;

const DOT: f64 = 8.0;
const RING: f64 = 2.0;
const ROW_HEIGHT: f64 = 52.0;
const TITLE_SIZE: f32 = 15.0;
const NOTE_SIZE: f32 = 11.5;
const PLUS_SIZE: f64 = 16.0;
const CHEVRON_SIZE: f64 = 14.0;
/// A Glyph section header's height, rounded up.
const HEADER_HEIGHT: f64 = 36.0;
const RULE_HEIGHT: f64 = 1.0;
/// The sheet's height around the body: Glyph's handle strip and `ui::sheet`'s foot padding.
const SHEET_CHROME: f64 = 64.0;

const SERVERS: &str = "SERVERS";
const ADD_SERVER: &str = "Add a server";
const MONITOR: &str = "Monitor";
const SERVER_SETTINGS: &str = "Server settings";
const LOCK: &str = "Lock";
const APP_SETTINGS: &str = "App settings";
const PRO_TAG: &str = "Pro";
const LOCKED: &str = "locked";
const NEVER: &str = "not connected yet";
const FAILED: &str = "connection failed";

/// How the shown server's link reads on the button and on its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    Connected,
    Reconnecting,
    Offline,
}

impl Link {
    fn of(connected: bool, connecting: bool, banner: Option<&ReconnectBanner>) -> Self {
        match banner {
            _ if connecting => Link::Reconnecting,
            Some(ReconnectBanner::Connecting { .. }) => Link::Reconnecting,
            Some(ReconnectBanner::Failed { .. }) => Link::Offline,
            _ if connected => Link::Connected,
            _ => Link::Offline,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Link::Connected => "connected",
            Link::Reconnecting => "reconnecting",
            Link::Offline => "offline",
        }
    }
}

/// What the button and the sheet read, resolved where an owner is ambient: a press has none.
#[derive(Clone)]
pub(crate) struct ServerSheetEnv {
    overlays: NavigatorController<AppState>,
    nav: Nav,
    connection: Arc<ConnectionController>,
    switcher: Arc<ServersSwitcherController>,
    attention: Arc<AttentionController>,
    pro: Arc<ProController>,
    summary: Arc<VitalsSummaryController>,
    gate: SwitchGate,
}

impl ServerSheetEnv {
    fn resolve(overlays: &NavigatorController<AppState>, nav: &Nav) -> Self {
        let switcher = expect_servers_controller();
        Self {
            overlays: overlays.clone(),
            nav: nav.clone(),
            connection: expect_connection_controller(),
            gate: phone_gate(overlays, nav, &switcher),
            switcher,
            attention: expect_attention_controller(),
            pro: expect_pro_controller(),
            summary: expect_vitals_summary(),
        }
    }

    fn link(&self) -> Link {
        Link::of(
            self.connection.connected.get(),
            self.connection.connecting.get(),
            self.switcher.banner.get().as_ref(),
        )
    }
}

/// [`strip_gate`] for the phone home, whose sheet is gone before the paywall answers: an unlock's
/// retry runs as one from a surface still on screen, which holds only while the home is.
pub(in crate::features::sessions::presentation) fn phone_gate(
    overlays: &NavigatorController<AppState>,
    nav: &Nav,
    switcher: &Arc<ServersSwitcherController>,
) -> SwitchGate {
    let SwitchGate {
        paywall,
        add_server,
    } = strip_gate(overlays, nav);
    let (switcher, nav) = (Arc::clone(switcher), nav.clone());
    SwitchGate {
        paywall: Rc::new(move |retry| {
            let (switcher, nav) = (Arc::clone(&switcher), nav.clone());
            paywall(Rc::new(move || {
                if !nav.on_sessions() {
                    return;
                }
                switcher.set_strip_mounted(true);
                retry();
                switcher.set_strip_mounted(false);
            }));
        }),
        add_server,
    }
}

/// The host a switch is dialing with the old server already gone and no saved page to show.
pub(crate) fn dialing_host(
    switcher: &ServersSwitcherController,
    connection: &ConnectionController,
) -> Option<String> {
    let endpoint = switcher.busy.get()?;
    (!connection.connected.get()).then(|| host_of(&endpoint).to_string())
}

/// The phone home's bar title: the server's dot, `host` and a chevron, one button.
pub(crate) fn server_title(
    overlays: &NavigatorController<AppState>,
    nav: &Nav,
    host: String,
) -> impl View<AppState> + use<> {
    let env = ServerSheetEnv::resolve(overlays, nav);
    let link = env.link();
    let label = format!("{host}, {}. Servers and settings", link.word());
    let colors = Palette::from_theme(&active_theme());
    title_button(
        link_dot::<AppState>(link == Link::Connected, &colors),
        host,
        label,
        shell_window_metrics(),
        move |_state: &mut AppState| open_server_sheet(&env),
    )
}

fn open_server_sheet(env: &ServerSheetEnv) {
    let env = env.clone();
    show_sheet(&env.overlays.clone(), move |sheet| {
        component(ServerSheet {
            env: env.clone(),
            sheet: sheet.clone(),
        })
    });
}

struct ServerSheet {
    env: ServerSheetEnv,
    sheet: SheetHandle,
}

impl Component for ServerSheet {
    type State = ();

    fn init(&self) {}

    fn build(&self, _state: &mut ()) -> impl View<()> {
        let metrics = shell_window_metrics();
        // The other window class has its own servers surface.
        if super::shell_responsive().is_tablet() {
            self.sheet.close();
        }
        let (body, height) = self.body();
        match metrics.map(body_room).filter(|room| height > *room) {
            Some(room) => Either::Left(SizedBox::<()>(None, Some(room)).child(scroll_view(body))),
            None => Either::Right(body),
        }
    }
}

impl ServerSheet {
    /// The rows and their height, estimated a little high; past the window's room they scroll.
    fn body(&self) -> (impl View<()> + use<>, f64) {
        let colors = Palette::from_theme(&active_theme());
        let faces = self.env.switcher.strip_faces();
        let waiting: HashMap<String, u32> = self
            .env
            .attention
            .elsewhere()
            .into_iter()
            .map(|server| (server.endpoint, server.blocked))
            .collect();
        let now_ms = epoch_millis();
        let (live, others): (Vec<_>, Vec<_>) = faces
            .iter()
            .partition(|face| matches!(face.kind, FaceKind::Live));

        // erasure: keep accumulator into Vec<AnyView>
        let mut children = vec![any(header(SERVERS.to_string()))];
        children.extend(
            live.into_iter()
                .map(|face| any(self.live_row(face, &colors))),
        );
        children.extend(others.into_iter().map(|face| {
            let blocked = waiting.get(&face.endpoint).copied().unwrap_or(0);
            any(self.saved_row(face, blocked, now_ms, &colors))
        }));
        children.push(any(self.add_row(&colors)));
        children.push(any(rule(&colors)));
        let mut rows = faces.len() + 1;
        let mut headers = 1;
        if let Some(host) = self.shown_host() {
            children.push(any(header(host)));
            headers += 1;
            rows += 2;
            children.push(any(self.monitor_row(&colors)));
            children.push(any(self.settings_row(&colors)));
        }
        children.push(any(self.lock_row()));
        children.push(any(rule(&colors)));
        children.push(any(self.app_settings_row(&colors)));
        rows += 2;
        let height = rows as f64 * ROW_HEIGHT
            + f64::from(headers) * HEADER_HEIGHT
            + 2.0 * (RULE_HEIGHT + 2.0 * spacing::XS);
        let body = column::<()>()
            .children(children)
            .cross_axis(CrossAxisAlignment::Stretch);
        (body, height)
    }

    /// The live server, or the one a cached switch still shows while its dial is out.
    fn shown_host(&self) -> Option<String> {
        self.env.switcher.offline_host().or_else(|| {
            let info = self.env.connection.server_info.get()?;
            Some(host_of(&info.endpoint).to_string())
        })
    }

    fn live_row(&self, face: &ServerFace, colors: &Palette) -> impl View<()> + use<> {
        let link = self.env.link();
        let latency = self
            .env
            .connection
            .server_info
            .get()
            .filter(|info| link == Link::Connected && info.latency_ms > 0)
            .map(|info| info.latency_ms);
        let note = match latency {
            Some(ms) => format!("{} \u{b7} {ms}ms", link.word()),
            None => link.word().to_string(),
        };
        let sheet = self.sheet.clone();
        let row = sheet_row(face.label.clone())
            .leading(link_dot::<()>(link == Link::Connected, colors))
            .trailing(note_text(note.clone(), colors))
            .on_press(move |_: &mut ()| {
                sheet.close();
            });
        labelled(row, &face.label, &note, true)
    }

    fn saved_row(
        &self,
        face: &ServerFace,
        blocked: u32,
        now_ms: i64,
        colors: &Palette,
    ) -> impl View<()> + use<> {
        let state = match &face.kind {
            FaceKind::Cached { last_seen_ms, .. } => {
                let elapsed = now_ms.saturating_sub(*last_seen_ms).max(0).unsigned_abs();
                recency::age_label(Duration::from_millis(elapsed))
            }
            FaceKind::Locked => LOCKED.to_string(),
            FaceKind::Failed { .. } => FAILED.to_string(),
            FaceKind::Never | FaceKind::Live => NEVER.to_string(),
        };
        let (trailing, said) = if blocked > 0 {
            let count = format!("{blocked} waiting");
            let said = format!("{count} \u{b7} {state}");
            let style = inked(&active_theme().type_scale.label_small, colors.warning);
            let notes = row()
                .child(text(count).style(style.with_size(NOTE_SIZE)))
                .child(note_text(format!(" \u{b7} {state}"), colors));
            (Either::Left(notes), said)
        } else {
            (Either::Right(note_text(state.clone(), colors)), state)
        };
        let (switcher, gate) = (Arc::clone(&self.env.switcher), self.env.gate.clone());
        let endpoint = face.endpoint.clone();
        let row = sheet_row(face.label.clone())
            .leading(link_dot::<()>(false, colors))
            .dim(matches!(face.kind, FaceKind::Locked))
            .trailing(trailing)
            .on_press(self.closing(move || switcher.select_endpoint(endpoint.clone(), &gate)));
        labelled(row, &face.label, &said, true)
    }

    fn add_row(&self, colors: &Palette) -> impl View<()> + use<> {
        let env = self.env.clone();
        sheet_row(ADD_SERVER)
            .leading(icon(ADD).size(PLUS_SIZE).color(colors.fg_muted))
            .title_ink(colors.fg_muted)
            .on_press(self.closing(move || env.switcher.add(&env.gate, &env.nav)))
    }

    fn monitor_row(&self, colors: &Palette) -> impl View<()> + use<> {
        let feature = ProFeature::ServerMonitor;
        let usable = self.env.pro.can_use(feature);
        let sample = self.env.summary.summary.get().filter(|_| usable);
        let note = sample
            .as_ref()
            .map_or_else(|| PRO_TAG.to_string(), summary_text);
        // An unresolved purchase is the monitor's own page to wait out.
        let opens = usable || self.env.pro.is_deciding(feature);
        let env = self.env.clone();
        let act = self.closing(move || {
            if opens {
                env.nav.push(MONITOR_ROUTE);
                return;
            }
            show_upgrade_sheet_for(
                &env.overlays,
                Arc::clone(&env.pro),
                feature,
                UpgradeContext {
                    on_unlocked: Rc::new(|| {}),
                    server_limit: None,
                },
            );
        });
        self.host_row(MONITOR, note, act, colors)
    }

    fn settings_row(&self, colors: &Palette) -> impl View<()> + use<> {
        let note = self
            .env
            .connection
            .server_info
            .get()
            .filter(|info| !info.server_version.is_empty())
            .map(|info| format!("muxrd {}", info.server_version))
            .unwrap_or_default();
        let nav = self.env.nav.clone();
        let act = self.closing(move || nav.push(SETTINGS_ROUTE));
        self.host_row(SERVER_SETTINGS, note, act, colors)
    }

    /// A row onto one of the server's own pages, inert while no server answers.
    fn host_row(
        &self,
        title: &'static str,
        note: String,
        act: impl Fn(&mut ()) + 'static,
        colors: &Palette,
    ) -> SemanticsView<()> {
        let connected = self.env.connection.connected.get();
        let mut row = sheet_row(title)
            .dim(!connected)
            .trailing(onward(note.clone(), colors));
        if connected {
            row = row.on_press(act);
        }
        labelled(row, title, &note, connected)
    }

    fn lock_row(&self) -> impl View<()> + use<> {
        let env = self.env.clone();
        sheet_row(LOCK).on_press(self.closing(move || env.switcher.lock(&env.nav)))
    }

    fn app_settings_row(&self, colors: &Palette) -> impl View<()> + use<> {
        let nav = self.env.nav.clone();
        sheet_row(APP_SETTINGS)
            .trailing(onward(String::new(), colors))
            .on_press(self.closing(move || nav.push(APP_SETTINGS_ROUTE)))
    }

    fn closing(&self, then: impl Fn() + 'static) -> impl Fn(&mut ()) + 'static {
        let (sheet, then) = (self.sheet.clone(), Rc::new(then));
        move |_: &mut ()| {
            let then = Rc::clone(&then);
            if sheet.close_then(move || then()) {
                feedback::tick();
            }
        }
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

fn link_dot<S: 'static>(connected: bool, colors: &Palette) -> impl View<S> + use<S> {
    let dot = container(SizedBox::<S>(Some(DOT), Some(DOT))).radius(RADIUS_FULL);
    if connected {
        dot.fill(colors.success)
    } else {
        dot.border(colors.outline, RING)
    }
}

fn header(title: String) -> impl View<()> + use<> {
    section_header::<()>(title).padding_x(spacing::MD)
}

fn rule(colors: &Palette) -> impl View<()> + use<> {
    Padding(
        EdgeInsets::symmetric(spacing::MD, spacing::XS),
        divider(colors.rule),
    )
}

fn sheet_row(title: impl Into<String>) -> ListRowView<()> {
    list_row(title).height(ROW_HEIGHT).title_size(TITLE_SIZE)
}

fn note_text(note: String, colors: &Palette) -> impl View<()> + use<> {
    let style = inked(&active_theme().type_scale.label_small, colors.fg_dim);
    text(note).style(style.with_size(NOTE_SIZE)).max_lines(1)
}

fn onward(note: String, colors: &Palette) -> impl View<()> + use<> {
    row()
        .child(note_text(note, colors))
        .child(icon(CHEVRON_RIGHT).size(CHEVRON_SIZE).color(colors.fg_dim))
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Center)
}

/// One node named by the row's title and note; a row with nothing to press is no button.
fn labelled(row: ListRowView<()>, title: &str, note: &str, pressable: bool) -> SemanticsView<()> {
    let label = if note.is_empty() {
        title.to_string()
    } else {
        format!("{title}, {note}")
    };
    let row = semantics(row).merged(true).label(label);
    if pressable { row.button() } else { row }
}

fn body_room(metrics: WindowMetrics) -> f64 {
    let bars = metrics.insets.view_padding.top + metrics.insets.view_padding.bottom;
    (metrics.size.height - bars - SHEET_CHROME).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::monitor::di::DiskFill;

    #[test]
    fn the_link_follows_the_dial_then_the_banner_then_the_connection() {
        let host = || "bravo".to_string();
        let connecting = ReconnectBanner::Connecting { host: host() };
        let failed = ReconnectBanner::Failed { host: host() };
        assert_eq!(Link::of(true, false, None), Link::Connected);
        assert_eq!(
            Link::of(true, false, Some(&ReconnectBanner::Connected)),
            Link::Connected
        );
        assert_eq!(Link::of(true, false, Some(&connecting)), Link::Reconnecting);
        assert_eq!(Link::of(false, true, Some(&failed)), Link::Reconnecting);
        assert_eq!(Link::of(true, false, Some(&failed)), Link::Offline);
        assert_eq!(Link::of(false, false, None), Link::Offline);
    }

    #[test]
    fn the_monitor_summary_leaves_a_missing_disk_out() {
        let mut summary = VitalsSummary {
            cpu_percent: 62.6,
            memory_used_fraction: 0.61,
            fullest_disk: Some(DiskFill {
                mount: "/data".to_string(),
                used_fraction: 0.87,
            }),
        };
        assert_eq!(summary_text(&summary), "cpu 63% · mem 61% · disk 87%");
        summary.fullest_disk = None;
        assert_eq!(summary_text(&summary), "cpu 63% · mem 61%");
    }
}
