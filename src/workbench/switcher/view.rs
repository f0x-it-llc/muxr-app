//! The switcher on screen: Glyph's command palette over [`super::model`], with a preview pane
//! for the highlighted agent or pane. [`PaletteSync`] pushes it on the frame's own navigator
//! while `WorkbenchUi::palette_open` is set and pops it when that clears.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use frust::{
    AnyView, ButtonStyle, Chord, Component, CrossAxisAlignment, EdgeInsets, Get, GetUntracked,
    Location, NavigatorController, Owner, Padding, PopResult, RwSignal, Set, SizedBox, Update,
    View, any, button, column, row, scroll_view, spawn_local, text,
};
use frust_glyph::{PaletteItem, command_palette, glyph_kbd, show_command_palette};

use crate::AppState;
use crate::connection::{CAP_PANE_TEXT, ConnectionController};
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::servers::di::{expect_servers_controller, strip_gate};
use crate::features::servers::domain::entities::FaceKind;
use crate::features::sessions::di::{ShellSessions, note_session_opened};
use crate::features::sessions::domain::entities::{Session, SessionBackend};
use crate::routes::{TERMINAL_SESSION_QUERY_KEY, app_nav};
use crate::ui::agent_marks::status_glyph;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::toasts::app_toasts;
use crate::workbench::commands::{CommandContext, Runner};
use crate::workbench::navigator::source::NavigatorSource;
use crate::workbench::shell::WorkbenchUi;

use super::model::{
    Activation, Peek, PeekRequest, QuickReply, Row, Section, SwitcherAgent, SwitcherAttached,
    SwitcherInput, SwitcherPane, SwitcherServer, SwitcherSession, SwitcherTab, Target, build,
};
use super::preview::{AFTER_REPLY, Preview, PreviewBody};

pub const PLACEHOLDER: &str = "tabs, panes, agents, servers, actions";
pub const PIN_LABEL: &str = "pin";
pub const UNPIN_LABEL: &str = "unpin";
pub const REPLY_CAPTION: &str = "keys go straight to that pane; you stay where you are";
pub const PEEK_HINT: &str = "highlight an agent or a pane to peek at it";
const PALETTE_WIDTH: f64 = 760.0;
const PLACE: &str = " \u{203a} ";
const SWITCH_WAIT: Duration = Duration::from_secs(30);
const SWITCH_POLL: Duration = Duration::from_millis(50);
const ESC: u8 = 0x1b;

thread_local! {
    static UI: RefCell<Option<SwitcherUi>> = const { RefCell::new(None) };
    static NAV: RefCell<Option<NavigatorController<AppState>>> = const { RefCell::new(None) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
}

/// The navigator the palette is pushed on, which the frame hosts over the stage.
pub fn palette_navigator() -> NavigatorController<AppState> {
    NAV.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(NavigatorController::new)
            .clone()
    })
}

/// Where the frame mounts [`palette_navigator`]: its root page is empty and takes no input.
pub fn palette_host() -> impl View<AppState> {
    frust::navigator(&palette_navigator(), || {
        SizedBox::<AppState>(Some(0.0), Some(0.0))
    })
}

/// What one open of the palette keeps between its builds.
#[derive(Clone)]
struct SwitcherUi {
    query: RwSignal<String>,
    highlight: RwSignal<usize>,
    pinned: RwSignal<Option<Row>>,
    /// Backends that refused a write: no reply buttons for them for the rest of the session.
    refused: RwSignal<Vec<SessionBackend>>,
    preview: Preview,
}

fn in_root_owner<T>(make: impl FnOnce() -> T) -> T {
    let Some(mut owner) = Owner::current() else {
        return make();
    };
    while let Some(parent) = owner.parent() {
        owner = parent;
    }
    owner.with(make)
}

impl SwitcherUi {
    fn ensure() -> SwitcherUi {
        UI.with(|cell| {
            if let Some(ui) = cell.borrow().as_ref()
                && ui.preview.alive()
            {
                return ui.clone();
            }
            let ui = in_root_owner(|| SwitcherUi {
                query: RwSignal::new(String::new()),
                highlight: RwSignal::new(0),
                pinned: RwSignal::new(None),
                refused: RwSignal::new(Vec::new()),
                preview: Preview::new(),
            });
            *cell.borrow_mut() = Some(ui.clone());
            ui
        })
    }

    fn fresh_open(&self) {
        self.query.set(String::new());
        self.highlight.set(0);
        self.pinned.set(None);
        self.preview.reset();
    }

    fn toggle_pin(&self, row: &Row) {
        if self.pinned.get_untracked().is_some() {
            self.pinned.set(None);
        } else if row.peek(true, &[]).is_some() {
            self.pinned.set(Some(row.clone()));
        }
    }
}

/// Opens and closes the palette as `palette_open` moves. Zero size; closing the frame closes the
/// palette with it.
pub struct PaletteSync {
    pub ui: WorkbenchUi,
    pub runner: Rc<Runner>,
}

pub struct PaletteGuard(WorkbenchUi);

impl Drop for PaletteGuard {
    fn drop(&mut self) {
        if SHOWN.with(Cell::get) {
            palette_navigator().pop();
        }
        if self.0.palette_open.try_get_untracked() == Some(true) {
            self.0.palette_open.set(false);
        }
    }
}

impl Component for PaletteSync {
    type State = PaletteGuard;

    fn init(&self) -> PaletteGuard {
        PaletteGuard(self.ui)
    }

    fn build(&self, _state: &mut PaletteGuard) -> impl View<PaletteGuard> {
        let open = self.ui.palette_open.get();
        let (ui, runner) = (self.ui, Rc::clone(&self.runner));
        // A task: the push must not run inside a build.
        spawn_local(async move { sync(ui, &runner, open) });
        SizedBox::<PaletteGuard>(Some(0.0), Some(0.0))
    }
}

fn sync(ui: WorkbenchUi, runner: &Rc<Runner>, open: bool) {
    let nav = palette_navigator();
    let shown = SHOWN.with(Cell::get);
    if open && !shown {
        if !nav.is_mounted() {
            ui.palette_open.set(false);
            return;
        }
        SHOWN.with(|cell| cell.set(true));
        open_palette(ui, Rc::clone(runner), &nav);
    } else if !open && shown {
        nav.pop();
    }
}

fn open_palette(ui: WorkbenchUi, runner: Rc<Runner>, nav: &NavigatorController<AppState>) {
    let switcher = SwitcherUi::ensure();
    switcher.fresh_open();
    let page_nav = nav.clone();
    let (page_switcher, page_runner) = (switcher.clone(), Rc::clone(&runner));
    show_command_palette(
        nav,
        move || palette(&page_switcher, &page_runner, &page_nav),
        move |state: &mut AppState, result: PopResult| {
            SHOWN.with(|cell| cell.set(false));
            switcher.preview.reset();
            if ui.palette_open.get_untracked() {
                ui.palette_open.set(false);
            }
            if let Some(activation) = result.take::<Activation>() {
                carry_out(state, &runner, activation);
            }
        },
    );
}

type NoteKey = (String, Option<u32>, u32);

/// Everything the model indexes, read from the frame's own sources.
struct Gathered {
    server_label: String,
    agents: Vec<SwitcherAgent>,
    attached: Option<SwitcherAttached>,
    sessions: Vec<SwitcherSession>,
    servers: Vec<SwitcherServer>,
    /// An agent's title and summary by `(session, tab, pane)`, for a preview without pane text.
    notes: HashMap<NoteKey, (Option<String>, Option<String>)>,
    read_write: bool,
    pane_text: bool,
}

fn switcher_session(session: &Session) -> SwitcherSession {
    SwitcherSession {
        id: session.id.clone(),
        name: session.name.clone(),
        tabs: session
            .layout
            .tabs_detail
            .iter()
            .map(|tab| SwitcherTab {
                index: tab.index,
                name: tab.name.clone(),
                panes: tab
                    .panes
                    .iter()
                    .map(|pane| SwitcherPane {
                        id: pane.id,
                        label: pane.title.clone(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn live_sessions<'a>(sessions: impl IntoIterator<Item = &'a Session>) -> Vec<SwitcherSession> {
    sessions
        .into_iter()
        .filter(|session| session.status.is_live())
        .map(switcher_session)
        .collect()
}

fn gather() -> Gathered {
    let mut gathered = Gathered {
        server_label: String::new(),
        agents: Vec::new(),
        attached: None,
        sessions: Vec::new(),
        servers: Vec::new(),
        notes: HashMap::new(),
        read_write: false,
        pane_text: false,
    };
    let Some(source) = NavigatorSource::current() else {
        return gathered;
    };
    let ShellSessions {
        controller,
        connection,
    } = source.sessions();
    let info = connection.server_info.get();
    gathered.read_write = info.as_ref().is_some_and(|info| !info.is_read_only);
    gathered.pane_text = info
        .as_ref()
        .is_some_and(|info| info.supports(CAP_PANE_TEXT));
    let sessions = controller.sessions.get();
    let faces = expect_servers_controller().strip_faces();
    gathered.server_label = faces
        .iter()
        .find(|face| face.kind == FaceKind::Live)
        .map(|face| face.label.clone())
        .or_else(|| info.map(|info| info.endpoint))
        .unwrap_or_default();
    gathered.sessions = live_sessions(&sessions);
    if let Some(view) = source.attached.get() {
        let session = gathered
            .sessions
            .iter()
            .find(|session| session.id == view.session_id)
            .cloned();
        gathered.attached = session.map(|session| SwitcherAttached {
            active_tab: view.tabs.iter().find(|tab| tab.is_active).map(|t| t.index),
            session,
        });
    }
    if let Some(of) = controller.agents_of.get()
        && let Some(session) = sessions.iter().find(|session| session.id == of)
    {
        for agent in controller.agents.get() {
            let tab = agent.tab_position;
            let label = session
                .layout
                .tabs_detail
                .iter()
                .flat_map(|tab| &tab.panes)
                .find(|pane| pane.id == agent.pane_id)
                .map_or_else(|| format!("pane {}", agent.pane_id), |p| p.title.clone());
            gathered.notes.insert(
                (of.clone(), tab, agent.pane_id),
                (agent.title.clone(), agent.summary.clone()),
            );
            gathered.agents.push(SwitcherAgent {
                session_id: of.clone(),
                session_name: session.name.clone(),
                space: agent.space_id.clone(),
                tab,
                tab_name: agent.tab_name.clone(),
                pane: Some(agent.pane_id),
                pane_label: label,
                kind: agent.kind.clone(),
                status: agent.status,
                in_state: None,
                backend: session.backend,
            });
        }
    }
    if expect_pro_controller().can_use(ProFeature::MultipleServers) {
        for face in &faces {
            if let FaceKind::Cached {
                page: Some(page), ..
            } = &face.kind
            {
                gathered.servers.push(SwitcherServer {
                    endpoint: face.endpoint.clone(),
                    label: face.label.clone(),
                    kind: "servers".to_string(),
                    sessions: live_sessions(&page.sessions),
                });
            }
        }
    }
    gathered
}

fn palette_items(sections: &[Section]) -> Vec<PaletteItem> {
    sections
        .iter()
        .flat_map(|section| {
            section.rows.iter().map(|row| {
                let mut item = PaletteItem::new(row.primary.clone())
                    .group(section.title.clone())
                    .detail(row.secondary.clone())
                    .matches(row.match_ranges.clone());
                if let Some(status) = row.status {
                    item = item.glyph(status_glyph(status));
                }
                match (&row.target, &row.trailing) {
                    (Target::Agent { .. }, Some(trailing)) => item.hint(trailing.clone()),
                    (_, Some(trailing)) => match Chord::parse(trailing) {
                        Ok(chord) => item.hint_keys(vec![chord.display()]),
                        Err(_) => item.hint(trailing.clone()),
                    },
                    _ => item,
                }
            })
        })
        .collect()
}

fn palette(
    ui: &SwitcherUi,
    runner: &Rc<Runner>,
    nav: &NavigatorController<AppState>,
) -> frust_glyph::CommandPaletteView<AppState> {
    let data = gather();
    let query = ui.query.get();
    let context: CommandContext = runner.context();
    let input = SwitcherInput {
        server_label: &data.server_label,
        agents: &data.agents,
        attached: data.attached.as_ref(),
        sessions: &data.sessions,
        servers: &data.servers,
        context: &context,
    };
    let sections = build(&input, &query);
    let rows: Rc<Vec<Row>> = Rc::new(
        sections
            .iter()
            .flat_map(|section| section.rows.clone())
            .collect(),
    );
    let items = palette_items(&sections);
    let highlight = ui.highlight.get().min(rows.len().saturating_sub(1));
    let refused = ui.refused.get();
    let pinned = ui.pinned.get();
    let shown = pinned.clone().or_else(|| rows.get(highlight).cloned());
    let peek = shown
        .as_ref()
        .and_then(|row| row.peek(data.read_write, &refused));
    ui.preview.follow(
        peek.as_ref().map(|peek| peek.request.clone()),
        data.pane_text,
    );
    let body = ui.preview.body.get();
    let pane = preview_view(
        ui,
        shown.as_ref(),
        peek.as_ref(),
        &body,
        pinned.is_some(),
        &data,
    );
    let (typed, moved, picked, select_nav) = (ui.clone(), ui.clone(), ui.clone(), nav.clone());
    command_palette(
        items,
        move |_: &mut AppState, next: String| {
            typed.highlight.set(0);
            typed.query.set(next);
        },
        |_: &mut AppState, _: usize| {},
    )
    .query(query)
    .placeholder(PLACEHOLDER)
    .highlighted(highlight)
    .on_highlight(move |_: &mut AppState, index: usize| moved.highlight.set(index))
    .on_select_with(move |_: &mut AppState, index, modifiers| {
        let Some(row) = rows.get(index) else {
            return;
        };
        if modifiers.alt {
            picked.toggle_pin(row);
        } else {
            select_nav.pop_with_result(PopResult::of(row.activate()));
        }
    })
    .max_width(PALETTE_WIDTH)
    .footer(footer())
    .empty(text("nothing matches"))
    .preview(pane)
}

fn footer() -> impl View<AppState> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let style = inked(&theme.type_scale.label_small, colors.fg_dim);
    let mut keys = row::<AppState>().cross_axis(CrossAxisAlignment::Center);
    for (cap, label) in [
        ("\u{2191}\u{2193}", "move"),
        ("\u{21e5}", "section"),
        ("\u{21b5}", "open"),
        ("\u{2325}\u{21b5}", "pin"),
        ("esc", "close"),
    ] {
        keys = keys
            .child(glyph_kbd(cap))
            .child(SizedBox::<AppState>(Some(spacing::XS), None))
            .child(text(label).style(style.clone()))
            .child(SizedBox::<AppState>(Some(spacing::MD), None));
    }
    keys
}

/// What follows a row's place in the preview header: `session > tab > pane`.
fn place_of(row: &Row) -> String {
    match &row.target {
        Target::Agent { .. } => {
            let place = row
                .primary
                .split_once(" \u{b7} ")
                .map_or(&*row.primary, |p| p.1);
            format!("{place}{PLACE}{}", row.secondary)
        }
        _ => format!("{}{PLACE}{}", row.secondary, row.primary),
    }
}

fn preview_view(
    ui: &SwitcherUi,
    shown: Option<&Row>,
    peek: Option<&Peek>,
    body: &PreviewBody,
    pinned: bool,
    data: &Gathered,
) -> AnyView<AppState> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let small = inked(&theme.type_scale.label_small, colors.fg_dim);
    let (Some(item), Some(peek)) = (shown, peek) else {
        return any(Padding(
            EdgeInsets::all(spacing::MD),
            text(PEEK_HINT).style(small),
        ));
    };
    let mark = item.status.map_or("", status_glyph);
    let pin = {
        let ui = ui.clone();
        let item = item.clone();
        button(
            if pinned { UNPIN_LABEL } else { PIN_LABEL },
            move |_: &mut AppState| ui.toggle_pin(&item),
        )
        .style(ButtonStyle::Ghost)
        .small()
    };
    let header = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(text(mark).style(small.clone()))
        .child(SizedBox::<AppState>(Some(spacing::XS), None))
        .flex(1, text(place_of(item)).style(small.clone()))
        .child(pin);
    let mut lines = column::<AppState>().cross_axis(CrossAxisAlignment::Start);
    if data.pane_text {
        match body {
            PreviewBody::Lines(rows) => {
                for line in rows {
                    let shown = if line.is_empty() { " " } else { line.as_str() };
                    lines = lines.child(text(shown).size(12.0).themed_mono_family());
                }
            }
            PreviewBody::Failed(message) => {
                lines = lines.child(text(message.clone()).style(small.clone()));
            }
            PreviewBody::Loading | PreviewBody::Idle => {}
        }
    } else if let Target::Agent {
        session,
        tab,
        pane: Some(pane),
        ..
    } = &item.target
        && let Some((title, summary)) = data.notes.get(&(session.clone(), *tab, *pane))
    {
        for note in [title, summary].into_iter().flatten() {
            lines = lines.child(text(note.clone()));
        }
    }
    let mut pane = column::<AppState>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .child(header)
        .flex(1, scroll_view(lines));
    if !peek.quick_replies.is_empty() {
        pane = pane.child(replies(ui, item, peek, &small));
    }
    any(Padding(EdgeInsets::all(spacing::SM), pane))
}

fn replies(
    ui: &SwitcherUi,
    item: &Row,
    peek: &Peek,
    caption: &frust::authoring::text::TextStyle,
) -> impl View<AppState> + use<> {
    let mut buttons = row::<AppState>().cross_axis(CrossAxisAlignment::Center);
    for reply in &peek.quick_replies {
        let (label, bytes) = match reply {
            QuickReply::Text(typed) => (format!("send {typed}"), typed.as_bytes().to_vec()),
            QuickReply::Esc => ("send esc".to_string(), vec![ESC]),
        };
        let (ui, request, backend) = (ui.clone(), peek.request.clone(), item.backend);
        buttons = buttons
            .child(
                button(label, move |_: &mut AppState| {
                    send(&ui, request.clone(), backend, bytes.clone());
                })
                .style(ButtonStyle::Ghost)
                .small(),
            )
            .child(SizedBox::<AppState>(Some(spacing::XS), None));
    }
    column::<AppState>()
        .cross_axis(CrossAxisAlignment::Start)
        .child(buttons)
        .child(text(REPLY_CAPTION).style(caption.clone()))
}

/// Writes to the pane without leaving the palette; a refusal takes the buttons away for that
/// backend and says why once.
fn send(ui: &SwitcherUi, request: PeekRequest, backend: Option<SessionBackend>, bytes: Vec<u8>) {
    let (ui, repository) = (ui.clone(), ui.preview.repository());
    spawn_local(async move {
        let sent = repository
            .write_to_pane(request.session.clone(), request.pane, false, bytes)
            .await;
        match sent {
            Ok(()) => ui.preview.refresh_after(request, AFTER_REPLY),
            Err(_) => refuse(&ui, backend),
        }
    });
}

/// The backends that refused a write, shared with every other quick-reply surface. Tracked.
pub fn reply_refusals() -> Vec<SessionBackend> {
    SwitcherUi::ensure().refused.get()
}

/// Takes the reply buttons away for `backend` everywhere and says why once.
pub fn note_reply_refused(backend: SessionBackend) {
    refuse(&SwitcherUi::ensure(), Some(backend));
}

fn refuse(ui: &SwitcherUi, backend: Option<SessionBackend>) {
    let Some(backend) = backend else {
        return;
    };
    if ui.refused.get_untracked().contains(&backend) {
        return;
    }
    ui.refused.update(|refused| refused.push(backend));
    app_toasts().show(format!(
        "{} takes no quick replies; open the pane to answer",
        backend.label()
    ));
}

/// The server the frame is connected to.
pub(in crate::workbench) fn live_endpoint() -> Option<String> {
    let connection = NavigatorSource::current()?.sessions().connection;
    connection
        .server_info
        .get_untracked()
        .map(|info| info.endpoint)
}

fn open_on(endpoint: Option<&str>, location: &str) {
    if let Some(endpoint) = endpoint
        && let Some(session) = Location::parse(location)
            .query
            .get(TERMINAL_SESSION_QUERY_KEY)
    {
        note_session_opened(endpoint, session);
    }
    app_nav().open_terminal(location);
}

fn carry_out(state: &mut AppState, runner: &Rc<Runner>, activation: Activation) {
    match activation {
        Activation::Navigate { location } => open_on(live_endpoint().as_deref(), &location),
        Activation::Run(id) => {
            runner.run(id);
        }
        Activation::SwitchServer { endpoint, location } => {
            let switcher = expect_servers_controller();
            let gate = strip_gate(&state.overlays, &app_nav());
            switcher.select_endpoint(endpoint.clone(), &gate);
            let Some(source) = NavigatorSource::current() else {
                return;
            };
            let ShellSessions {
                controller,
                connection,
            } = source.sessions();
            spawn_local(async move {
                let deadline = Instant::now() + SWITCH_WAIT;
                while !landed(&connection, &endpoint) || controller.is_offline() {
                    if Instant::now() >= deadline {
                        return;
                    }
                    clean_signals::time::sleep(SWITCH_POLL).await;
                }
                open_on(Some(&endpoint), &location);
            });
        }
    }
}

fn landed(connection: &ConnectionController, endpoint: &str) -> bool {
    connection.connected.get_untracked()
        && connection
            .server_info
            .get_untracked()
            .is_some_and(|info| info.endpoint == endpoint)
}
