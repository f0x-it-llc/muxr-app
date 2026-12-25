//! The session-info popover: stats, the tappable pane map, the attached clients and the session's
//! actions, anchored to whatever asked. It lives on the frame's own navigator, so a command or a
//! window-class change can open it as well as a press.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use frust::authoring::Rect;
use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    AnyView, Component, CrossAxisAlignment, EdgeInsets, Get, GetUntracked, NavigatorController,
    Padding, PopResult, Set, SizedBox, View, WindowMetrics, any, column, divider, row, scroll_view,
    spawn_local, text,
};
use frust_glyph::{
    GlyphPopoverHandle, OverlayAlign, OverlaySide, glyph_list_row, glyph_popover, section_header,
    show_glyph_popover, stat_card,
};

use crate::AppState;
use crate::connection::{CAP_ATTACH_VIEW_ONLY, CAP_SESSION_CLIENTS};
use crate::features::sessions::di::{NavigatorActions, ShellSessions};
use crate::features::sessions::domain::entities::{Session, SessionClient, ThirdMetric};
use crate::features::terminal::di::{TerminalCommand, run_terminal_command};
use crate::ui::list_row::list_row;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::recency::age_label;
use crate::ui::spacing;

use super::navigator::source::NavigatorSource;
use super::shell::WorkbenchUi;

pub const SESSION_INFO_LABEL: &str = "Session info";
pub const LAYOUT_HEADING: &str = "LAYOUT \u{b7} TAP A PANE TO OPEN IT";
pub const CLIENTS_HEADING: &str = "CLIENTS";
pub const VIEW_ONLY_LABEL: &str = "Attach view only";
pub const RENAME_LABEL: &str = "Rename";
pub const KILL_LABEL: &str = "Kill session";
pub const THIS_DEVICE: &str = "this device";
pub const POPOVER_WIDTH: f64 = 380.0;
/// The Glyph panel's own padding, which the body sits inside.
const PANEL_PAD: f64 = 12.0;
const BODY_WIDTH: f64 = POPOVER_WIDTH - 2.0 * PANEL_PAD;
const VIEW_ONLY: &str = "view only";
const MAP_HEIGHT: f64 = 120.0;
const NAME_SIZE: f32 = 16.0;
const STAT_SIZE: f32 = 17.0;
const STAT_PAD: f32 = 8.0;
const ROW_HEIGHT: f64 = 44.0;
const TITLE_SIZE: f32 = 13.0;
const CORNER_SIZE: f64 = 44.0;
const EN_DASH: &str = "\u{2013}";
const SEPARATOR: &str = " \u{b7} ";

/// What the popover hangs from, as a window rect where there is one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InfoAnchor {
    /// A sidebar row: the popover opens beside it.
    Row(Rect),
    /// A bar button: the popover opens below it.
    Button(Rect),
    /// Nothing was pressed: below the stage's trailing top corner.
    Corner,
}

/// The session whose popover is wanted.
#[derive(Clone, Debug, PartialEq)]
pub struct InfoRequest {
    pub session: String,
    pub anchor: InfoAnchor,
}

/// What building the popover needs.
#[derive(Clone)]
pub struct InfoEnv {
    pub ui: WorkbenchUi,
    pub source: Rc<NavigatorSource>,
    pub actions: NavigatorActions,
}

struct Shown {
    request: InfoRequest,
    handle: GlyphPopoverHandle,
    serial: u64,
}

thread_local! {
    static NAV: RefCell<Option<NavigatorController<AppState>>> = const { RefCell::new(None) };
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    static SERIAL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn navigator() -> NavigatorController<AppState> {
    NAV.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(NavigatorController::new)
            .clone()
    })
}

/// Where the frame mounts the popover's navigator: its root page is empty and takes no input.
pub fn session_info_host() -> impl View<AppState> {
    frust::navigator(&navigator(), || SizedBox::<AppState>(Some(0.0), Some(0.0)))
}

/// Opens and closes the popover as it is wanted, and keeps the session's clients fresh while it
/// is. Zero size; leaving the frame takes the popover with it.
pub struct SessionInfoSync {
    pub env: InfoEnv,
    pub window: Option<WindowMetrics>,
}

pub struct SyncGuard;

impl Drop for SyncGuard {
    fn drop(&mut self) {
        if SHOWN.with(|cell| cell.borrow_mut().take()).is_some() {
            navigator().pop();
        }
    }
}

impl Component for SessionInfoSync {
    type State = SyncGuard;

    fn init(&self) -> SyncGuard {
        SyncGuard
    }

    fn build(&self, _state: &mut SyncGuard) -> impl View<SyncGuard> {
        let ui = self.env.ui;
        if let Some(request) = ui.session_info.get() {
            refresh(&self.env, request.session);
        }
        let (env, window) = (self.env.clone(), self.window);
        // A task: the push must not run inside a build.
        spawn_local(async move { sync(&env, window) });
        SizedBox::<SyncGuard>(Some(0.0), Some(0.0))
    }
}

/// A session that left the list takes its popover with it; a listed one gets its clients read.
fn refresh(env: &InfoEnv, id: String) {
    let ShellSessions {
        controller,
        connection,
    } = env.source.sessions();
    let ui = env.ui;
    if !controller.sessions.get().iter().any(|s| s.id == id) {
        if controller.loaded.get() {
            spawn_local(async move { ui.session_info.set(None) });
        }
        return;
    }
    if !connection
        .server_info
        .get()
        .is_some_and(|info| info.supports(CAP_SESSION_CLIENTS))
    {
        return;
    }
    spawn_local(async move {
        let Some(rows) = controller.list_clients(&id).await else {
            return;
        };
        let next = Some((id, rows));
        if ui.session_clients.get_untracked() != next {
            ui.session_clients.set(next);
        }
    });
}

fn sync(env: &InfoEnv, window: Option<WindowMetrics>) {
    let want = env.ui.session_info.get_untracked();
    let stale = SHOWN.with(|cell| {
        let mut shown = cell.borrow_mut();
        let stale = shown
            .as_ref()
            .is_some_and(|shown| want.as_ref() != Some(&shown.request));
        if stale { shown.take() } else { None }
    });
    if let Some(stale) = stale {
        stale.handle.close();
    }
    let Some(request) = want else {
        return;
    };
    if SHOWN.with(|cell| cell.borrow().is_some()) || !navigator().is_mounted() {
        return;
    }
    open(env, request, window);
}

fn corner(window: Option<WindowMetrics>) -> Rect {
    let (width, top) = window.map_or((0.0, 0.0), |window| {
        (window.size.width, window.insets.view_padding.top)
    });
    let right = (width - spacing::SM).max(0.0);
    Rect::new(
        (right - CORNER_SIZE).max(0.0),
        top,
        right,
        top + CORNER_SIZE,
    )
}

fn open(env: &InfoEnv, request: InfoRequest, window: Option<WindowMetrics>) {
    let (anchor, side, align) = match request.anchor {
        InfoAnchor::Row(rect) => (rect, OverlaySide::Right, OverlayAlign::Start),
        InfoAnchor::Button(rect) => (rect, OverlaySide::Bottom, OverlayAlign::End),
        InfoAnchor::Corner => (corner(window), OverlaySide::Bottom, OverlayAlign::End),
    };
    let serial = SERIAL.with(|cell| {
        cell.set(cell.get() + 1);
        cell.get()
    });
    let (page, id, ui) = (env.clone(), request.session.clone(), env.ui);
    let handle = show_glyph_popover(
        &navigator(),
        move || {
            glyph_popover(anchor, body(&page, &id))
                .side(side)
                .align(align)
                .max_width(POPOVER_WIDTH)
                .semantics_label(SESSION_INFO_LABEL)
        },
        // Only the user's own dismissal still finds itself shown here.
        move |_state: &mut AppState, _result: PopResult| {
            let mine = SHOWN.with(|cell| {
                let mut shown = cell.borrow_mut();
                let mine = shown.as_ref().is_some_and(|shown| shown.serial == serial);
                if mine {
                    shown.take();
                }
                mine
            });
            if mine {
                ui.session_info.set(None);
            }
        },
    );
    SHOWN.with(|cell| {
        *cell.borrow_mut() = Some(Shown {
            request,
            handle,
            serial,
        })
    });
}

/// Closes the popover for a chosen action; false when an earlier choice already did.
fn choose(ui: WorkbenchUi) -> bool {
    let open = ui.session_info.get_untracked().is_some();
    if open {
        ui.session_info.set(None);
    }
    open
}

/// The popover's content, read tracked; nothing once the session is gone.
fn body(env: &InfoEnv, id: &str) -> AnyView<AppState> {
    let gone = || any(SizedBox::<AppState>(Some(BODY_WIDTH), Some(0.0)));
    // The page can be built once more while its frame is being torn down.
    if !NavigatorSource::current().is_some_and(|current| Rc::ptr_eq(&current, &env.source)) {
        return gone();
    }
    let ShellSessions {
        controller,
        connection,
    } = env.source.sessions();
    let Some(session) = controller.sessions.get().into_iter().find(|s| s.id == id) else {
        return gone();
    };
    let colors = Palette::from_theme(&active_theme());
    let info = connection.server_info.get();
    let read_only = info.as_ref().is_some_and(|info| info.is_read_only);
    let supports = |capability: &str| info.as_ref().is_some_and(|info| info.supports(capability));
    let attached = env
        .source
        .attached
        .get()
        .is_some_and(|view| view.session_id == id);
    let live = session.status.is_live();

    let mut parts = column::<AppState>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .child(header(&session, &colors))
        .child(stats(&session, &colors));
    if live && let Some(map) = layout_map(env, &session, attached, &colors) {
        parts = parts.child(heading(LAYOUT_HEADING)).child(map);
    }
    if live
        && matches!(session.layout.third, ThirdMetric::Clients(_))
        && supports(CAP_SESSION_CLIENTS)
    {
        let clients = match env.ui.session_clients.get() {
            Some((of, rows)) if of == id => rows,
            _ => Vec::new(),
        };
        parts = parts.child(heading(CLIENTS_HEADING));
        for view in client_rows(&clients) {
            parts = parts.child(view);
        }
    }
    let view_only = !read_only && supports(CAP_ATTACH_VIEW_ONLY);
    let actions = action_rows(env, &session, view_only, read_only, &colors);
    if !actions.is_empty() {
        parts = parts.child(Padding(
            EdgeInsets::symmetric(spacing::XS, spacing::XS),
            divider(colors.rule),
        ));
        for view in actions {
            parts = parts.child(view);
        }
    }
    any(SizedBox::<AppState>(Some(BODY_WIDTH), None).child(scroll_view(parts).shrink_wrap(true)))
}

fn meta_line(session: &Session) -> String {
    let backend = session.backend.label();
    if session.status.is_live() {
        format!("{backend}{SEPARATOR}started {}", session.age_label())
    } else {
        format!("{backend}{SEPARATOR}saved")
    }
}

fn header(session: &Session, colors: &Palette) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let name = inked(&theme.type_scale.title_small, colors.fg)
        .with_size(NAME_SIZE)
        .with_weight(FontWeight::BOLD);
    let line = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .gap(spacing::SM)
        .child(text(session.name.clone()).style(name).max_lines(1))
        .flex(
            1,
            text(meta_line(session))
                .style(inked(&theme.type_scale.label_small, colors.fg_dim))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        );
    Padding(EdgeInsets::symmetric(spacing::MD, spacing::XS), line)
}

fn stats(session: &Session, colors: &Palette) -> impl View<AppState> + use<> {
    let layout = &session.layout;
    let live = session.status.is_live();
    let counted = |count: Option<u32>| {
        count
            .filter(|_| live)
            .map_or_else(|| EN_DASH.to_string(), |count| count.to_string())
    };
    let clients = match layout.third {
        ThirdMetric::Clients(count) => Some(count),
        ThirdMetric::Spaces(_) | ThirdMetric::TabsSaved(_) => None,
    };
    let agents = session.agents.as_ref().map(|agents| agents.total);
    let tile = |label: &'static str, value: String| {
        stat_card(label, value)
            .value_size(STAT_SIZE)
            .padding(STAT_PAD)
            .background(colors.base)
    };
    row::<AppState>()
        .gap(spacing::XS)
        .flex(1, tile("tabs", counted(Some(layout.tabs))))
        .flex(1, tile("panes", counted(Some(layout.panes))))
        .flex(1, tile("clients", counted(clients)))
        .flex(1, tile("agents", counted(agents)))
}

fn heading(label: &'static str) -> impl View<AppState> + use<> {
    section_header::<AppState>(label)
        .uppercase(false)
        .padding_x(spacing::MD)
}

/// The focused tab's panes at their places; a tap on a tile opens that pane.
fn layout_map(
    env: &InfoEnv,
    session: &Session,
    attached: bool,
    colors: &Palette,
) -> Option<impl View<AppState> + use<>> {
    let focused = session.layout.tabs_detail.iter().find(|tab| tab.focused)?;
    let (actions, id, ui) = (env.actions.clone(), session.id.clone(), env.ui);
    let position = focused.index;
    Some(NavigatorActions::tappable_pane_map::<AppState, _>(
        &focused.panes,
        BODY_WIDTH,
        MAP_HEIGHT,
        move |state: &mut AppState, pane| {
            if !choose(ui)
                || (attached
                    && run_terminal_command(TerminalCommand::FocusPane {
                        tab: position,
                        pane,
                    }))
            {
                return;
            }
            actions.attach_pane(state, &id, position, pane);
        },
        colors,
    ))
}

fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// `this device` for the caller's own attach, `client N` by attach order for the rest.
pub fn client_title(client: &SessionClient, order: usize) -> String {
    if client.is_caller {
        THIS_DEVICE.to_string()
    } else {
        format!("client {order}")
    }
}

pub fn client_detail(client: &SessionClient, now_unix_s: u64) -> String {
    let mut parts = vec![format!("{}\u{d7}{}", client.cols, client.rows)];
    if client.read_only {
        parts.push(VIEW_ONLY.to_string());
    }
    let age = Duration::from_secs(now_unix_s.saturating_sub(client.attached_unix_s));
    parts.push(age_label(age));
    parts.join(SEPARATOR)
}

fn client_rows(clients: &[SessionClient]) -> Vec<AnyView<AppState>> {
    let mut ordered: Vec<&SessionClient> = clients.iter().collect();
    ordered.sort_by_key(|client| client.attached_unix_s);
    let now = now_unix_s();
    ordered
        .iter()
        .enumerate()
        .map(|(at, client)| {
            any(glyph_list_row::<AppState>(client_title(client, at + 1))
                .sub(client_detail(client, now))
                .divider(false))
        })
        .collect()
}

fn action_row<F: Fn(&mut AppState) + 'static>(
    label: &'static str,
    ui: WorkbenchUi,
    then: F,
) -> crate::ui::list_row::ListRowView<AppState> {
    list_row(label)
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .on_press(move |state: &mut AppState| {
            if choose(ui) {
                then(state);
            }
        })
}

fn action_rows(
    env: &InfoEnv,
    session: &Session,
    view_only: bool,
    read_only: bool,
    colors: &Palette,
) -> Vec<AnyView<AppState>> {
    let mut rows = Vec::new();
    let ui = env.ui;
    if view_only {
        let (actions, id) = (env.actions.clone(), session.id.clone());
        rows.push(any(action_row(VIEW_ONLY_LABEL, ui, move |state| {
            actions.attach_view_only(state, &id)
        })));
    }
    if NavigatorActions::can_change(session, read_only) {
        let (actions, id) = (env.actions.clone(), session.id.clone());
        rows.push(any(action_row(RENAME_LABEL, ui, move |state| {
            actions.open_rename_dialog(state, &id)
        })));
        let (actions, id) = (env.actions.clone(), session.id.clone());
        rows.push(any(action_row(KILL_LABEL, ui, move |state| {
            actions.open_kill_dialog(state, &id)
        })
        .title_ink(colors.error)));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(is_caller: bool, read_only: bool) -> SessionClient {
        SessionClient {
            cols: 120,
            rows: 40,
            read_only,
            is_caller,
            attached_unix_s: 1_000,
        }
    }

    #[test]
    fn the_callers_own_attach_reads_this_device_and_the_rest_by_attach_order() {
        assert_eq!(client_title(&client(true, false), 1), "this device");
        assert_eq!(client_title(&client(false, false), 2), "client 2");
    }

    #[test]
    fn a_client_line_gives_its_grid_a_view_only_mark_and_its_age() {
        assert_eq!(
            client_detail(&client(false, false), 1_000 + 300),
            "120\u{d7}40 \u{b7} 5 minutes ago"
        );
        assert_eq!(
            client_detail(&client(false, true), 1_000),
            "120\u{d7}40 \u{b7} view only \u{b7} just now"
        );
    }
}
