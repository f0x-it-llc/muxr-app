//! The session inspector: a 360 px panel the frame lays over the stage's trailing edge (Overlay, so
//! the stage and a live terminal keep their size), or a side sheet on the Collapsed band. The feed
//! keeps the session's attaches and agents fresh while it is open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use frust::authoring::text::FontWeight;
use frust::{
    AnyView, ButtonStyle, Component, CrossAxisAlignment, EdgeInsets, Get, GetUntracked,
    NavigatorController, Padding, PopResult, Set, SizedBox, View, any, button, column, icons, row,
    scroll_view, spawn_local, text,
};
use frust_glyph::{
    BadgeVariant, GlyphDockMode, GlyphDockSide, GlyphDockedView, avatar, badge, glyph_docked,
    glyph_list_row, glyph_side_sheet, section_header, show_glyph_side_sheet,
};

use crate::AppState;
use crate::connection::{BackendVersion, CAP_ATTACH_VIEW_ONLY, CAP_SESSION_CLIENTS};
use crate::features::sessions::di::{NavigatorActions, SessionsController, ShellSessions};
use crate::features::sessions::domain::entities::{
    Session, SessionAgent, SessionBackend, SessionClient, TabSummary, ThirdMetric,
};
use crate::features::terminal::di::{TerminalCommand, run_terminal_command};
use crate::ui::agent_marks::status_dot;
use crate::ui::backend_mark::MarkKind;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::recency::age_label;
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::navigator::source::NavigatorSource;
use super::shell::WorkbenchUi;

pub const INSPECTOR_LABEL: &str = "Session inspector";
pub const CLOSE_LABEL: &str = "Close inspector";
pub const RENAME_LABEL: &str = "rename\u{2026}";
pub const DETACH_LABEL: &str = "detach";
pub const VIEW_ONLY_LABEL: &str = "attach view only";
pub const KILL_LABEL: &str = "kill\u{2026}";
pub const THIS_DEVICE: &str = "this device";
pub const INSPECTOR_WIDTH: f64 = 360.0;
const NO_SESSION: &str = "No session to inspect. Attach one, or pick Info on a row.";
const VIEW_ONLY: &str = "view only";
const PAD: f64 = spacing::LG;
const AVATAR: f64 = 32.0;
const MAP_HEIGHT: f64 = 110.0;
const PANE_INDENT: f64 = 20.0;
const NAME_SIZE: f32 = 14.0;
const SEPARATOR: &str = " \u{b7} ";

/// What building the inspector's views needs, cloned into the frame's build and into the side
/// sheet's page.
#[derive(Clone)]
pub struct InspectorEnv {
    pub ui: WorkbenchUi,
    pub source: Rc<NavigatorSource>,
    pub actions: NavigatorActions,
}

/// The pieces of one inspector, ready to place in the dock or the side sheet.
pub struct Parts {
    pub header: AnyView<AppState>,
    pub content: AnyView<AppState>,
    pub footer: AnyView<AppState>,
}

/// The session the panel shows with the facts around it, read tracked.
struct Inspected {
    session: Session,
    /// The terminal holds this session.
    attached: bool,
    read_only: bool,
    can_view_only: bool,
    backend_version: Option<String>,
    clients_listed: bool,
    clients: Vec<SessionClient>,
    /// `None` until the agents fetch for this session has answered.
    agents: Option<Vec<SessionAgent>>,
}

fn attached_id(source: &NavigatorSource) -> Option<String> {
    source.attached.get().map(|view| view.session_id)
}

/// The session Info chose while it is listed, else the attached one.
fn inspected_id(
    ui: &WorkbenchUi,
    controller: &SessionsController,
    source: &NavigatorSource,
) -> Option<String> {
    let listed = controller.sessions.get();
    let chosen = ui
        .inspected
        .get()
        .filter(|id| listed.iter().any(|session| session.id == *id));
    chosen.or_else(|| attached_id(source).filter(|id| listed.iter().any(|s| s.id == *id)))
}

fn version_of(versions: &[BackendVersion], backend: SessionBackend) -> Option<String> {
    versions
        .iter()
        .find(|known| MarkKind::from(known.backend) == MarkKind::from(backend))
        .map(|known| known.version.clone())
        .filter(|version| !version.is_empty())
}

fn inspect(env: &InspectorEnv) -> Option<Inspected> {
    let ShellSessions {
        controller,
        connection,
    } = env.source.sessions();
    let id = inspected_id(&env.ui, &controller, &env.source)?;
    let session = controller.sessions.get().into_iter().find(|s| s.id == id)?;
    let info = connection.server_info.get();
    let clients = match env.ui.inspector_clients.get() {
        Some((of, rows)) if of == id => rows,
        _ => Vec::new(),
    };
    let agents = (controller.agents_of.get().as_deref() == Some(id.as_str()))
        .then(|| controller.agents.get());
    Some(Inspected {
        attached: attached_id(&env.source).as_deref() == Some(id.as_str()),
        read_only: info.as_ref().is_some_and(|info| info.is_read_only),
        can_view_only: info
            .as_ref()
            .is_some_and(|info| !info.is_read_only && info.supports(CAP_ATTACH_VIEW_ONLY)),
        backend_version: info
            .as_ref()
            .and_then(|info| version_of(&info.backend_versions, session.backend)),
        clients_listed: info
            .as_ref()
            .is_some_and(|info| info.supports(CAP_SESSION_CLIENTS)),
        clients,
        agents,
        session,
    })
}

/// The header, content and footer for the session being inspected; `with_close` adds the close
/// button the side sheet brings itself.
pub fn parts(env: &InspectorEnv, with_close: bool) -> Parts {
    let colors = Palette::from_theme(&active_theme());
    let Some(found) = inspect(env) else {
        let theme = active_theme();
        return Parts {
            header: any(header_empty(env, with_close, &colors)),
            content: any(Padding(
                EdgeInsets::all(PAD),
                text(NO_SESSION).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
            )),
            footer: any(SizedBox::<AppState>(Some(0.0), Some(0.0))),
        };
    };
    Parts {
        header: any(header(env, &found, with_close, &colors)),
        content: any(content(env, &found, &colors)),
        footer: any(footer(env, &found)),
    }
}

fn close_button(env: &InspectorEnv, colors: &Palette) -> impl View<AppState> + use<> {
    let open = env.ui.inspector_open;
    icon_button(icons::CLOSE, CLOSE_LABEL, move |_state: &mut AppState| {
        open.set(false)
    })
    .ink(colors.fg_dim)
}

fn header_empty(
    env: &InspectorEnv,
    with_close: bool,
    colors: &Palette,
) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let mut line = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .flex(
            1,
            text(INSPECTOR_LABEL).style(inked(&theme.type_scale.title_small, colors.fg)),
        );
    if with_close {
        line = line.child(close_button(env, colors));
    }
    line
}

fn meta_line(found: &Inspected) -> String {
    let session = &found.session;
    let backend = match &found.backend_version {
        Some(version) => format!("{} {version}", session.backend.label()),
        None => session.backend.label().to_string(),
    };
    if session.status.is_live() {
        format!("{backend}{SEPARATOR}started {}", session.age_label())
    } else {
        format!("{backend}{SEPARATOR}saved")
    }
}

fn state_tag(session: &Session) -> (&'static str, BadgeVariant) {
    if session.status.is_live() {
        (session.status.label(), BadgeVariant::Success)
    } else {
        ("saved", BadgeVariant::Neutral)
    }
}

fn header(
    env: &InspectorEnv,
    found: &Inspected,
    with_close: bool,
    colors: &Palette,
) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let session = &found.session;
    let tile = if session.status.is_live() {
        avatar(session.initial())
            .size(AVATAR)
            .accent(colors.success)
    } else {
        avatar(session.initial())
            .size(AVATAR)
            .foreground(colors.fg_faintest)
    };
    let mut name_style = inked(&theme.type_scale.body_small, colors.fg);
    name_style.size = NAME_SIZE;
    name_style.weight = FontWeight::BOLD;
    let names = column::<AppState>()
        .cross_axis(CrossAxisAlignment::Start)
        .child(text(session.name.clone()).style(name_style).max_lines(1))
        .child(
            text(meta_line(found))
                .style(inked(&theme.type_scale.label_small, colors.fg_dim))
                .max_lines(1),
        );
    let (word, variant) = state_tag(session);
    let mut line = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .gap(spacing::SM)
        .child(tile)
        .flex(1, names)
        .child(badge(word, variant));
    if with_close {
        line = line.child(close_button(env, colors));
    }
    line
}

fn titled(label: String) -> impl View<AppState> + use<> {
    section_header::<AppState>(label)
        .uppercase(false)
        .padding_x(PAD)
}

fn content(env: &InspectorEnv, found: &Inspected, colors: &Palette) -> impl View<AppState> + use<> {
    let session = &found.session;
    let mut body = column::<AppState>().cross_axis(CrossAxisAlignment::Stretch);
    let live = session.status.is_live();
    let layout = &session.layout;
    body = body.child(titled(format!(
        "layout{SEPARATOR}{} tabs{SEPARATOR}{} panes",
        layout.tabs, layout.panes
    )));
    if live {
        body = body.child(layout_rows(env, found, colors));
    }
    let agent_rows = agent_rows(env, found);
    if !agent_rows.is_empty()
        || session
            .agents
            .as_ref()
            .is_some_and(|a| live && !a.is_empty())
    {
        let count = found.agents.as_ref().map_or_else(
            || {
                session
                    .agents
                    .as_ref()
                    .map_or(0, |summary| summary.total as usize)
            },
            Vec::len,
        );
        body = body.child(titled(format!("agents{SEPARATOR}{count}")));
        for view in agent_rows {
            body = body.child(view);
        }
    }
    if live && let ThirdMetric::Clients(count) = layout.third {
        body = body.child(titled(format!("clients{SEPARATOR}{count}")));
        if found.clients_listed {
            for view in client_rows(found, colors) {
                body = body.child(view);
            }
        }
    }
    scroll_view(body)
}

fn layout_rows(
    env: &InspectorEnv,
    found: &Inspected,
    colors: &Palette,
) -> impl View<AppState> + use<> {
    let session = &found.session;
    let tabs = &session.layout.tabs_detail;
    let mut rows = column::<AppState>().cross_axis(CrossAxisAlignment::Stretch);
    if let Some(focused) = tabs.iter().find(|tab| tab.focused) {
        rows = rows.child(Padding(
            EdgeInsets::symmetric(PAD, spacing::XS),
            NavigatorActions::pane_map::<AppState>(
                &focused.panes,
                INSPECTOR_WIDTH - 2.0 * PAD,
                MAP_HEIGHT,
                colors,
            ),
        ));
    }
    for tab in tabs {
        rows = rows.child(tab_row(env, found, tab, colors));
        if tab.focused {
            for pane in &tab.panes {
                let (actions, id) = (env.actions.clone(), session.id.clone());
                let (attached, position, pane_id) = (found.attached, tab.index, pane.id);
                let mut view = glyph_list_row::<AppState>(pane.title.clone())
                    .selected(pane.focused)
                    .divider(false)
                    .on_press(move |state: &mut AppState| {
                        if attached
                            && run_terminal_command(TerminalCommand::FocusPane {
                                tab: position,
                                pane: pane_id,
                            })
                        {
                            return;
                        }
                        actions.attach_pane(state, &id, position, pane_id);
                    });
                if let Some(cwd) = &pane.cwd {
                    view = view.sub(cwd.clone());
                }
                rows = rows.child(Padding(
                    EdgeInsets {
                        left: PANE_INDENT,
                        top: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                    },
                    view,
                ));
            }
        }
    }
    rows
}

fn tab_row(
    env: &InspectorEnv,
    found: &Inspected,
    tab: &TabSummary,
    colors: &Palette,
) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let (actions, id) = (env.actions.clone(), found.session.id.clone());
    let (attached, position) = (found.attached, tab.index);
    let meta = match tab.panes.len() {
        1 => "1 pane".to_string(),
        n => format!("{n} panes"),
    };
    glyph_list_row::<AppState>(tab.name.clone())
        .leading(
            text((tab.index + 1).to_string())
                .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        )
        .meta(meta)
        .selected(tab.focused)
        .divider(false)
        .on_press(move |state: &mut AppState| {
            if attached && run_terminal_command(TerminalCommand::GoToTab(position as usize + 1)) {
                return;
            }
            actions.attach_tab(state, &id, position);
        })
}

fn agent_rows(env: &InspectorEnv, found: &Inspected) -> Vec<AnyView<AppState>> {
    let Some(agents) = found
        .agents
        .as_ref()
        .filter(|_| found.session.status.is_live())
    else {
        return Vec::new();
    };
    agents
        .iter()
        .map(|agent| {
            let (actions, id) = (env.actions.clone(), found.session.id.clone());
            let (attached, pane, tab) = (found.attached, agent.pane_id, agent.tab_position);
            let mut view = glyph_list_row::<AppState>(agent.display_name().to_string())
                .leading(status_dot::<AppState>(agent.status))
                .meta(agent.status.label())
                .divider(false)
                .on_press(move |state: &mut AppState| {
                    if attached
                        && let Some(tab) = tab
                        && run_terminal_command(TerminalCommand::FocusPane { tab, pane })
                    {
                        return;
                    }
                    actions.attach_agent(state, &id, pane);
                });
            if let Some(sub) = agent.subtitle() {
                view = view.sub(sub.to_string());
            }
            any(view)
        })
        .collect()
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

fn client_rows(found: &Inspected, _colors: &Palette) -> Vec<AnyView<AppState>> {
    let mut ordered: Vec<&SessionClient> = found.clients.iter().collect();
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

fn footer(env: &InspectorEnv, found: &Inspected) -> impl View<AppState> + use<> {
    let session = &found.session;
    let id = session.id.clone();
    let mut actions = row::<AppState>().gap(spacing::SM);
    if NavigatorActions::can_change(session, found.read_only) {
        let (rename, at) = (env.actions.clone(), id.clone());
        actions = actions.flex(
            1,
            button(RENAME_LABEL, move |state: &mut AppState| {
                rename.open_rename_dialog(state, &at)
            })
            .style(ButtonStyle::Secondary),
        );
    }
    if found.attached {
        actions = actions.flex(
            1,
            button(DETACH_LABEL, |_state: &mut AppState| {
                run_terminal_command(TerminalCommand::Detach);
            })
            .style(ButtonStyle::Secondary),
        );
    }
    if NavigatorActions::can_change(session, found.read_only) {
        let kill = env.actions.clone();
        actions = actions.flex(
            1,
            button(KILL_LABEL, move |state: &mut AppState| {
                kill.open_kill_dialog(state, &id)
            })
            .style(ButtonStyle::Danger),
        );
    }
    let mut footer = column::<AppState>()
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Stretch);
    if found.can_view_only {
        let (watch, at) = (env.actions.clone(), session.id.clone());
        footer = footer.child(
            button(VIEW_ONLY_LABEL, move |state: &mut AppState| {
                watch.attach_view_only(state, &at)
            })
            .style(ButtonStyle::Secondary),
        );
    }
    Padding(EdgeInsets::all(PAD), footer.child(actions))
}

/// The dock around `stage`: closed it is the stage alone; open, the panel lies over its trailing
/// edge (Overlay, so the stage keeps its width) with `parts` inside.
pub fn dock(
    stage: impl View<AppState>,
    env: &InspectorEnv,
    open: bool,
) -> GlyphDockedView<AppState> {
    let close = env.ui.inspector_open;
    let docked = if open {
        let parts = parts(env, true);
        let panel = column::<AppState>()
            .cross_axis(CrossAxisAlignment::Stretch)
            .flex(1, parts.content)
            .child(parts.footer);
        glyph_docked(stage, panel).header(parts.header)
    } else {
        glyph_docked(stage, SizedBox::<AppState>(Some(0.0), Some(0.0)))
    };
    docked
        .side(GlyphDockSide::Trailing)
        .mode(GlyphDockMode::Overlay)
        .width(INSPECTOR_WIDTH)
        .open(open)
        .animate(false)
        .semantics_label(INSPECTOR_LABEL)
        .on_request_close(move |_state: &mut AppState| close.set(false))
}

thread_local! {
    static NAV: RefCell<Option<NavigatorController<AppState>>> = const { RefCell::new(None) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
    /// The sheet is being popped by the frame, not dismissed by the user.
    static POPPING: Cell<bool> = const { Cell::new(false) };
}

/// The navigator the Collapsed band's side sheet is pushed on, which the frame hosts.
pub fn inspector_navigator() -> NavigatorController<AppState> {
    NAV.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(NavigatorController::new)
            .clone()
    })
}

/// Where the frame mounts [`inspector_navigator`]: its root page is empty and takes no input.
pub fn inspector_host() -> impl View<AppState> {
    frust::navigator(&inspector_navigator(), || {
        SizedBox::<AppState>(Some(0.0), Some(0.0))
    })
}

/// Opens the side sheet while the inspector is wanted on the Collapsed band, and pops it when
/// that stops. Zero size; leaving the frame pops the sheet with it.
pub struct InspectorSync {
    pub env: InspectorEnv,
    /// The stage is Collapsed-band and not immersive.
    pub sheet_form: bool,
}

pub struct SyncGuard;

impl Drop for SyncGuard {
    fn drop(&mut self) {
        pop_sheet();
    }
}

impl Component for InspectorSync {
    type State = SyncGuard;

    fn init(&self) -> SyncGuard {
        SyncGuard
    }

    fn build(&self, _state: &mut SyncGuard) -> impl View<SyncGuard> {
        let want = self.sheet_form && self.env.ui.inspector_open.get();
        let env = self.env.clone();
        // A task: the push must not run inside a build.
        spawn_local(async move { sync(&env, want) });
        SizedBox::<SyncGuard>(Some(0.0), Some(0.0))
    }
}

fn pop_sheet() {
    if SHOWN.with(Cell::get) {
        POPPING.with(|cell| cell.set(true));
        inspector_navigator().pop();
    }
}

fn sync(env: &InspectorEnv, want: bool) {
    let shown = SHOWN.with(Cell::get);
    if want && !shown {
        let nav = inspector_navigator();
        if !nav.is_mounted() {
            return;
        }
        SHOWN.with(|cell| cell.set(true));
        open_sheet(env, &nav);
    } else if !want && shown {
        pop_sheet();
    }
}

fn open_sheet(env: &InspectorEnv, nav: &NavigatorController<AppState>) {
    let page = env.clone();
    let ui = env.ui;
    show_glyph_side_sheet(
        nav,
        move || {
            let parts = parts(&page, false);
            let body = column::<AppState>()
                .cross_axis(CrossAxisAlignment::Stretch)
                .child(Padding(
                    EdgeInsets::symmetric(PAD, spacing::SM),
                    parts.header,
                ))
                .child(parts.content);
            glyph_side_sheet(INSPECTOR_LABEL, body).footer(parts.footer)
        },
        move |_state: &mut AppState, _result: PopResult| {
            SHOWN.with(|cell| cell.set(false));
            let by_frame = POPPING.with(|cell| cell.replace(false));
            if !by_frame && ui.inspector_open.get_untracked() {
                ui.inspector_open.set(false);
            }
        },
    );
}

/// Keeps what the panel reads beyond the poll fresh while it is open: the session's attaches
/// each time the list refreshes, and its agents through the sessions controller. Zero size.
pub struct InspectorFeed {
    pub ui: WorkbenchUi,
    pub source: Rc<NavigatorSource>,
}

pub struct FeedState {
    watching: Option<String>,
    controller: Option<Arc<SessionsController>>,
}

impl Drop for FeedState {
    fn drop(&mut self) {
        if self.watching.is_some()
            && let Some(controller) = self.controller.take()
        {
            controller.watch_agents_for(None);
        }
    }
}

impl Component for InspectorFeed {
    type State = FeedState;

    fn init(&self) -> FeedState {
        FeedState {
            watching: None,
            controller: None,
        }
    }

    fn build(&self, state: &mut FeedState) -> impl View<FeedState> {
        let ui = self.ui;
        let open = ui.inspector_open.get();
        let ShellSessions {
            controller,
            connection,
        } = self.source.sessions();
        let id = if open {
            inspected_id(&ui, &controller, &self.source)
        } else {
            None
        };
        if !open && ui.inspected.get_untracked().is_some() {
            spawn_local(async move { ui.inspected.set(None) });
        }
        if state.watching != id
            || state
                .controller
                .as_ref()
                .is_none_or(|held| !Arc::ptr_eq(held, &controller))
        {
            if let Some(old) = state.controller.take()
                && !Arc::ptr_eq(&old, &controller)
            {
                old.watch_agents_for(None);
            }
            state.watching = id.clone();
            state.controller = Some(Arc::clone(&controller));
            let (watch, target) = (Arc::clone(&controller), id.clone());
            spawn_local(async move { watch.watch_agents_for(target) });
        }
        let listed = connection
            .server_info
            .get()
            .is_some_and(|info| info.supports(CAP_SESSION_CLIENTS));
        if let Some(id) = id.filter(|_| listed) {
            spawn_local(async move {
                let Some(rows) = controller.list_clients(&id).await else {
                    return;
                };
                let next = Some((id, rows));
                if ui.inspector_clients.get_untracked() != next {
                    ui.inspector_clients.set(next);
                }
            });
        }
        SizedBox::<FeedState>(Some(0.0), Some(0.0))
    }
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
