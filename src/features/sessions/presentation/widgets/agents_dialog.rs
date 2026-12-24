//! The agents: the tablet's dialog over one session's, and the phone's sheet, which groups one
//! session's or every session's by state. Over one session they close once it is gone, and while open
//! it is the agents target; every way they close hands the target back.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use frust::authoring::text::{FontWeight, TextOverflow, TextStyle};
use frust::{
    Align, Alignment, ButtonStyle, Component, ConstrainedBox, CrossAxisAlignment, Either,
    EitherOf3, GestureDetector, Get, NavigatorController, PopResult, RwSignal, SizedBox, Update,
    View, WindowMetrics, WithUntracked, button, column, component, divider, on_cleanup, row,
    scroll_view, semantics, spawn_local, text, use_context, wrap,
};
use frust_glyph::{BadgeVariant, badge, glyph_dialog, section_header, show_glyph_dialog};

use crate::AppState;
use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::host_of;
use crate::features::sessions::domain::entities::{Session, SessionAgent};
use crate::ui::agent_marks::{kind_tile, status_dot, status_tone};
use crate::ui::backend_mark::{MarkKind, backend_mark};
use crate::ui::feedback;
use crate::ui::list_row::list_row;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;

use super::super::controllers::SessionsController;
use super::super::pages::Actions;
use super::{sheet_title, shell_responsive};

/// Design constants (Penpot 12 · Cockpit `agentPills`, `agentRows` and the dialog's title row).
const TITLE_SIZE: f32 = 15.0;
const SESSION_SIZE: f32 = 11.0;
const MARK_SIZE: f64 = 16.0;
const MARK_GAP: f64 = spacing::XS;
const TITLE_GAP: f64 = spacing::MD;
const PILL_GAP: f64 = spacing::XS;
const PILLS_GAP: f64 = spacing::LG;
const ROW_HEIGHT: f64 = 57.0;
const ROW_PITCH: f64 = ROW_HEIGHT + 1.0;
const TILE_SIZE: f64 = 28.0;
const TILE_GAP: f64 = spacing::BASE;
const NAME_SIZE: f32 = 12.5;
const NAME_MAX_WIDTH: f64 = 170.0;
const KIND_SIZE: f32 = 10.0;
const KIND_GAP: f64 = spacing::SM;
const SUB_SIZE: f32 = 9.5;
const LINE_GAP: f64 = spacing::TIGHT;
const LOADING_HEIGHT: f64 = 44.0;
/// The list scrolls past six rows, and sooner when the dialog would pass ~60% of the window.
const VISIBLE_ROWS: f64 = 6.0;
const MIN_ROWS: f64 = 2.0;
const WINDOW_SHARE: f64 = 0.6;
/// The dialog's height besides the list: padding, title, pills, gaps and the action row.
const DIALOG_CHROME: f64 = 150.0;
/// A phone's height, for a mount with no published window metrics.
const FALLBACK_HEIGHT: f64 = 844.0;
const LIST_ROW_HEIGHT: f64 = 60.0;
const LIST_NAME_SIZE: f32 = 14.0;
const STATE_SIZE: f32 = 11.5;
/// Leaves a long tab name less than half of a phone's row.
const PLACE_MAX_WIDTH: f64 = 130.0;
const CENTER_LEFT: Alignment = Alignment { x: -1.0, y: 0.0 };

const TITLE: &str = "Agents";
const CLOSE: &str = "Close";
const OPEN_SESSION: &str = "Open session";
const LOADING: &str = "loading agents\u{2026}";
const NO_AGENTS: &str = "no agents right now";

/// Bumped by every open, so a closed dialog's late cleanup never clears a newer dialog's target.
static OPENED: AtomicU64 = AtomicU64::new(0);

enum Choice {
    Session,
    Agent(Box<SessionAgent>),
}

/// The target this dialog set, handed back exactly once by whichever close path gets there first.
struct Watch {
    controller: Arc<SessionsController>,
    generation: u64,
    released: AtomicBool,
}

impl Watch {
    fn start(controller: &Arc<SessionsController>, id: &str) -> Arc<Self> {
        let generation = OPENED.fetch_add(1, Ordering::SeqCst) + 1;
        controller.watch_agents_for(Some(id.to_string()));
        Arc::new(Self {
            controller: Arc::clone(controller),
            generation,
            released: AtomicBool::new(false),
        })
    }

    fn release(&self) {
        if !self.released.swap(true, Ordering::SeqCst)
            && OPENED.load(Ordering::SeqCst) == self.generation
        {
            self.controller.watch_agents_for(None);
        }
    }
}

/// Pops the dialog at most once, so a close racing another close cannot pop the page beneath.
#[derive(Clone)]
struct Closer {
    nav: NavigatorController<AppState>,
    closed: Rc<Cell<bool>>,
}

impl Closer {
    fn close(&self, choice: Option<Choice>) {
        if self.closed.replace(true) {
            return;
        }
        match choice {
            Some(choice) => self.nav.pop_with_result(PopResult::of(choice)),
            None => self.nav.pop(),
        }
    }
}

pub(in crate::features::sessions::presentation) fn open_agents_dialog(actions: &Actions, id: &str) {
    let watch = Watch::start(&actions.controller, id);
    let closer = Closer {
        nav: actions.overlays.clone(),
        closed: Rc::new(Cell::new(false)),
    };
    let (id, page_actions, page_watch) = (id.to_string(), actions.clone(), Arc::clone(&watch));
    let result_actions = actions.clone();
    let result_id = id.clone();
    show_glyph_dialog(
        &actions.overlays,
        move || {
            let (close, open) = (closer.clone(), closer.clone());
            glyph_dialog()
                .content(component(AgentsDialog {
                    actions: page_actions.clone(),
                    id: id.clone(),
                    watch: Arc::clone(&page_watch),
                    closer: closer.clone(),
                }))
                .action(
                    button(CLOSE, move |_state: &mut AppState| close.close(None))
                        .style(ButtonStyle::Ghost)
                        .small(),
                )
                .action(
                    button(OPEN_SESSION, move |_state: &mut AppState| {
                        open.close(Some(Choice::Session))
                    })
                    .style(ButtonStyle::Primary)
                    .small(),
                )
        },
        move |_state: &mut AppState, result: PopResult| {
            watch.release();
            match result.take::<Choice>() {
                Some(Choice::Session) => result_actions.attach(&result_id),
                Some(Choice::Agent(agent)) => result_actions.attach_agent(&result_id, &agent),
                None => {}
            }
        },
    );
}

struct AgentsDialog {
    actions: Actions,
    id: String,
    watch: Arc<Watch>,
    closer: Closer,
}

impl Component for AgentsDialog {
    type State = ();

    fn init(&self) {
        let watch = Arc::clone(&self.watch);
        on_cleanup(move || watch.release());
    }

    fn build(&self, _state: &mut ()) -> impl View<()> {
        let controller = &self.actions.controller;
        let shown = if controller.core().is_disposed() {
            None
        } else {
            let agents = controller.agents.get();
            controller
                .sessions
                .get()
                .into_iter()
                .find(|session| session.id == self.id && session.status.is_live())
                .map(|session| {
                    let summary = session.agents.clone().filter(|a| !a.is_empty());
                    (session, summary, agents)
                })
        };
        let Some((session, summary, agents)) = shown else {
            self.closer.close(None);
            return Either::Right(SizedBox::<()>(None, None));
        };
        let height = use_context::<WindowMetrics>().map_or(FALLBACK_HEIGHT, |m| m.size.height);
        let colors = Palette::from_theme(&active_theme());
        let body = match &summary {
            Some(summary) => Either::Left(
                column::<()>()
                    .child(roll_up_pills(summary))
                    .child(SizedBox::<()>(None, Some(PILLS_GAP)))
                    .child(self.agent_list(&agents, height, &colors))
                    .cross_axis(CrossAxisAlignment::Stretch),
            ),
            None => Either::Right(quiet_line(NO_AGENTS, &colors)),
        };
        Either::Left(
            column::<()>()
                .child(title_row(&session, &colors))
                .child(SizedBox::<()>(None, Some(TITLE_GAP)))
                .child(body)
                .cross_axis(CrossAxisAlignment::Stretch),
        )
    }
}

impl AgentsDialog {
    /// Empty while the first read is in flight: the summary already said there are agents.
    fn agent_list(&self, agents: &[SessionAgent], height: f64, colors: &Palette) -> impl View<()> {
        if agents.is_empty() {
            return EitherOf3::A(quiet_line(LOADING, colors));
        }
        let mut list = column::<()>().cross_axis(CrossAxisAlignment::Stretch);
        for agent in agents {
            list = list.child(agent_row(agent, &self.closer, colors));
        }
        match scroll_height(agents.len(), height) {
            Some(cap) => EitherOf3::B(SizedBox::<()>(None, Some(cap)).child(scroll_view(list))),
            None => EitherOf3::C(list),
        }
    }
}

/// `Some(height)` when the list must scroll inside that height.
fn scroll_height(rows: usize, window_height: f64) -> Option<f64> {
    let cap = (window_height * WINDOW_SHARE - DIALOG_CHROME)
        .clamp(ROW_PITCH * MIN_ROWS, ROW_PITCH * VISIBLE_ROWS);
    (rows as f64 * ROW_PITCH > cap).then_some(cap)
}

fn sized_style(base: &TextStyle, ink: frust::authoring::Color, size: f32) -> TextStyle {
    let mut style = inked(base, ink);
    style.size = size;
    style
}

fn title_row(session: &Session, colors: &Palette) -> impl View<()> {
    let theme = active_theme();
    let mut title_style = sized_style(&theme.type_scale.headline_small, colors.fg, TITLE_SIZE);
    title_style.weight = FontWeight::BOLD;
    let name = text(session.name.clone())
        .style(sized_style(
            &theme.type_scale.label_small,
            colors.fg_dim,
            SESSION_SIZE,
        ))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    row::<()>()
        .flex(1, text(TITLE).style(title_style))
        .child(backend_mark::<()>(
            MarkKind::from(session.backend),
            MARK_SIZE,
        ))
        .child(SizedBox::<()>(Some(MARK_GAP), None))
        .child(name)
        .cross_axis(CrossAxisAlignment::Center)
}

/// Most urgent first; unknown has no pill, as everywhere else.
fn roll_up_pills(summary: &AgentSummary) -> impl View<()> {
    let mut pills = wrap::<()>().spacing(PILL_GAP).run_spacing(PILL_GAP);
    for (status, count, variant) in [
        (AgentStatus::Blocked, summary.blocked, BadgeVariant::Warning),
        (AgentStatus::Done, summary.done, BadgeVariant::Info),
        (AgentStatus::Working, summary.working, BadgeVariant::Success),
        (AgentStatus::Idle, summary.idle, BadgeVariant::Neutral),
    ] {
        if count > 0 {
            pills = pills.child(badge(format!("{count} {}", status.label()), variant));
        }
    }
    pills
}

fn quiet_line<S: 'static>(line: &'static str, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    SizedBox::<S>(None, Some(LOADING_HEIGHT)).child(Align(
        CENTER_LEFT,
        text(line).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
    ))
}

fn sub_line(agent: &SessionAgent) -> String {
    match agent.subtitle() {
        Some(subtitle) => format!("{} \u{b7} {subtitle}", agent.tab_name),
        None => agent.tab_name.clone(),
    }
}

fn row_label(agent: &SessionAgent) -> String {
    format!("{}, {}", agent.display_name(), agent.status.label())
}

/// A row the layout could not place (no tab position) is drawn dim and takes no tap.
fn agent_row(agent: &SessionAgent, closer: &Closer, colors: &Palette) -> impl View<()> {
    let theme = active_theme();
    let placed = agent.tab_position.is_some();
    let (name_ink, sub_ink) = if placed {
        (colors.fg, colors.fg_dim)
    } else {
        (colors.fg_dim, colors.fg_faintest)
    };
    let mut name_style = sized_style(&theme.type_scale.body_small, name_ink, NAME_SIZE);
    name_style.weight = FontWeight::MEDIUM;
    let name = text(agent.display_name().to_string())
        .style(name_style)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let headline = row::<()>()
        .child(ConstrainedBox().max_width(NAME_MAX_WIDTH).child(name))
        .child(text(agent.kind.clone()).style(sized_style(
            &theme.type_scale.label_small,
            colors.fg_dim,
            KIND_SIZE,
        )))
        .gap(KIND_GAP)
        .cross_axis(CrossAxisAlignment::Center);
    let sub = text(sub_line(agent))
        .style(sized_style(
            &theme.type_scale.label_small,
            sub_ink,
            SUB_SIZE,
        ))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let lines = column::<()>()
        .child(headline)
        .child(sub)
        .gap(LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    let content = row::<()>()
        .child(kind_tile::<()>(&agent.kind, TILE_SIZE))
        .child(SizedBox::<()>(Some(TILE_GAP), None))
        .flex(1, lines)
        .child(status_dot::<()>(agent.status))
        .cross_axis(CrossAxisAlignment::Center);
    let body = column::<()>()
        .child(divider(colors.rule))
        .child(SizedBox::<()>(None, Some(ROW_HEIGHT)).child(content))
        .cross_axis(CrossAxisAlignment::Stretch);
    let label = row_label(agent);
    if !placed {
        return Either::Right(semantics(body).merged(false).label(label));
    }
    let (closer, agent) = (closer.clone(), agent.clone());
    let pressable = GestureDetector(body)
        .on_tap(move |_state: &mut ()| closer.close(Some(Choice::Agent(Box::new(agent.clone())))));
    Either::Left(semantics(pressable).button().merged(false).label(label))
}

/// Whose agents the phone's list holds.
#[derive(Clone)]
enum Scope {
    Session { id: String, watch: Arc<Watch> },
    Server,
}

/// The phone's list over the session `id`.
pub(in crate::features::sessions::presentation) fn open_agents_list(actions: &Actions, id: &str) {
    let watch = Watch::start(&actions.controller, id);
    let id = id.to_string();
    open_list(actions, Scope::Session { id, watch });
}

/// The phone's list over every live session of the server.
pub(in crate::features::sessions::presentation) fn open_all_agents(actions: &Actions) {
    open_list(actions, Scope::Server);
}

fn open_list(actions: &Actions, scope: Scope) {
    let actions = actions.clone();
    show_scroll_sheet(&actions.overlays.clone(), move |sheet| {
        component(AgentsList {
            actions: actions.clone(),
            sheet: sheet.clone(),
            scope: scope.clone(),
        })
    });
}

struct AgentsList {
    actions: Actions,
    sheet: SheetHandle,
    scope: Scope,
}

/// Each session's agents under the list stamp they were asked for at, so a late answer loses.
type Found = BTreeMap<String, (u64, Vec<SessionAgent>)>;

struct AgentsListState {
    found: RwSignal<Found>,
    asked: Option<u64>,
}

/// An agent and the session it runs in.
struct Placed {
    session_id: String,
    place: String,
    agent: SessionAgent,
}

impl Component for AgentsList {
    type State = AgentsListState;

    fn init(&self) -> AgentsListState {
        if let Scope::Session { watch, .. } = &self.scope {
            let watch = Arc::clone(watch);
            on_cleanup(move || watch.release());
        }
        AgentsListState {
            found: RwSignal::new(Found::new()),
            asked: None,
        }
    }

    fn build(&self, state: &mut AgentsListState) -> impl View<AgentsListState> {
        // The other window class lists a session's agents on its own surfaces.
        if shell_responsive().is_tablet() {
            self.sheet.close();
        }
        let Some(sessions) = self.sessions() else {
            self.sheet.close();
            return Either::Right(SizedBox::<AgentsListState>(None, None));
        };
        let total: u32 = sessions
            .iter()
            .filter_map(|session| session.agents.as_ref())
            .map(|agents| agents.total)
            .sum();
        let agents = if total == 0 {
            Vec::new()
        } else {
            self.placed(&sessions, state)
        };
        let title = sheet_title(TITLE, self.count_line(&sessions, total));
        let colors = Palette::from_theme(&active_theme());
        let body = if agents.is_empty() {
            let line = if total == 0 { NO_AGENTS } else { LOADING };
            Either::Left(quiet_line(line, &colors))
        } else {
            Either::Right(self.groups(agents, &colors))
        };
        Either::Left(
            column()
                .child(title)
                .child(body)
                .gap(spacing::SM)
                .cross_axis(CrossAxisAlignment::Stretch),
        )
    }
}

impl AgentsList {
    /// The live sessions in scope; `None` once there is nothing left to list.
    fn sessions(&self) -> Option<Vec<Session>> {
        let controller = &self.actions.controller;
        if controller.core().is_disposed() {
            return None;
        }
        let live = controller.sessions.get().into_iter();
        let live = live.filter(|session| session.status.is_live());
        match &self.scope {
            Scope::Session { id, .. } => {
                let shown: Vec<Session> = live.filter(|session| session.id == *id).collect();
                (!shown.is_empty()).then_some(shown)
            }
            Scope::Server => Some(live.collect()),
        }
    }

    fn count_line(&self, sessions: &[Session], total: u32) -> Option<String> {
        match &self.scope {
            Scope::Session { .. } => {
                let session = sessions.first()?;
                Some(format!("{total} in {}", session.name))
            }
            Scope::Server => {
                let endpoint = self.actions.controller.recency_endpoint()?;
                Some(format!("{total} on {}", host_of(&endpoint)))
            }
        }
    }

    /// Empty while the first read is in flight.
    fn placed(&self, sessions: &[Session], state: &mut AgentsListState) -> Vec<Placed> {
        let controller = &self.actions.controller;
        let found = match &self.scope {
            Scope::Session { id, .. } => Found::from([(id.clone(), (0, controller.agents.get()))]),
            Scope::Server => {
                self.ask(sessions, state);
                state.found.get()
            }
        };
        sessions
            .iter()
            .filter_map(|session| Some((session, found.get(&session.id)?)))
            .flat_map(|(session, (_, agents))| {
                agents.iter().map(|agent| Placed {
                    session_id: session.id.clone(),
                    place: place(session, agent),
                    agent: agent.clone(),
                })
            })
            .collect()
    }

    /// Reads the agents of each session that reports some, once per update of the list.
    fn ask(&self, sessions: &[Session], state: &mut AgentsListState) {
        let stamp = self.actions.controller.list_stamp();
        if state.asked.replace(stamp) == Some(stamp) {
            return;
        }
        let found = state.found;
        let reporting = |session: &&Session| session.agents.as_ref().is_some_and(|a| !a.is_empty());
        for session in sessions.iter().filter(reporting) {
            let (controller, id) = (Arc::clone(&self.actions.controller), session.id.clone());
            spawn_local(async move {
                let Some(agents) = controller.list_agents_of(&id).await else {
                    return;
                };
                let late = |found: &Found| found.get(&id).is_some_and(|(at, _)| *at > stamp);
                if found.try_with_untracked(late) == Some(false) {
                    found.try_update(|found| found.insert(id, (stamp, agents)));
                }
            });
        }
    }

    fn groups(&self, agents: Vec<Placed>, colors: &Palette) -> impl View<AgentsListState> + use<> {
        let mut agents: Vec<(Group, Placed)> = agents
            .into_iter()
            .map(|placed| (Group::of(placed.agent.status), placed))
            .collect();
        agents.sort_by_key(|(group, _)| *group);
        let mut list = column().cross_axis(CrossAxisAlignment::Stretch);
        let mut shown = None;
        for (group, placed) in agents {
            if shown.replace(group) != Some(group) {
                list = list.child(section_header::<AgentsListState>(group.title()).padding_x(0.0));
            }
            list = list.child(self.list_row(placed, colors));
        }
        list
    }

    /// An agent the layout could not place is drawn dim and takes no tap.
    fn list_row(&self, placed: Placed, colors: &Palette) -> impl View<AgentsListState> + use<> {
        let agent = placed.agent;
        let reachable = agent.tab_position.is_some();
        let label = row_label(&agent);
        let hint = match agent.subtitle() {
            Some(subtitle) => format!("{subtitle}, {}", placed.place),
            None => placed.place.clone(),
        };
        let mut row = list_row(name_and_kind(&agent))
            .leading(kind_tile::<AgentsListState>(&agent.kind, TILE_SIZE))
            .trailing(state_and_place(&agent, placed.place, colors))
            .dim(!reachable)
            .height(LIST_ROW_HEIGHT)
            .title_size(LIST_NAME_SIZE);
        if let Some(subtitle) = agent.subtitle() {
            row = row.sub(subtitle);
        }
        if !reachable {
            let row = semantics(row).merged(true).label(label).hint(hint);
            return Either::Right(row);
        }
        let (actions, sheet) = (self.actions.clone(), self.sheet.clone());
        let (session_id, agent) = (placed.session_id, Rc::new(agent));
        let row = row.on_press(move |_: &mut AgentsListState| {
            let (actions, id, agent) = (actions.clone(), session_id.clone(), Rc::clone(&agent));
            if sheet.close_then(move || {
                if !actions.page_left() {
                    actions.attach_agent(&id, &agent);
                }
            }) {
                feedback::tick();
            }
        });
        Either::Left(semantics(row).button().merged(true).label(label).hint(hint))
    }
}

/// The phone list's sections, in the order they are drawn; an agent of unknown state sits idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    NeedsYou,
    Working,
    Done,
    Idle,
}

impl Group {
    fn of(status: AgentStatus) -> Self {
        match status {
            AgentStatus::Blocked => Group::NeedsYou,
            AgentStatus::Working => Group::Working,
            AgentStatus::Done => Group::Done,
            AgentStatus::Idle | AgentStatus::Unknown => Group::Idle,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Group::NeedsYou => "NEEDS YOU",
            Group::Working => "WORKING",
            Group::Done => "DONE",
            Group::Idle => "IDLE",
        }
    }
}

fn name_and_kind(agent: &SessionAgent) -> String {
    match agent.name.as_deref() {
        Some(name) => {
            let kind = agent.display_kind.as_deref().unwrap_or(&agent.kind);
            format!("{name} \u{b7} {kind}")
        }
        None => agent.display_name().to_string(),
    }
}

/// The agent's space, or its session where there are none, and its tab.
fn place(session: &Session, agent: &SessionAgent) -> String {
    let home = agent.space_name.as_deref().unwrap_or(&session.name);
    format!("{home} \u{b7} {}", agent.tab_name)
}

fn state_and_place(
    agent: &SessionAgent,
    place: String,
    colors: &Palette,
) -> impl View<AgentsListState> + use<> {
    let theme = active_theme();
    let base = &theme.type_scale.label_small;
    let tone = status_tone(colors, agent.status);
    let place = text(place)
        .style(sized_style(base, colors.fg_dim, STATE_SIZE))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    column::<AgentsListState>()
        .child(text(agent.status.label()).style(sized_style(base, tone, STATE_SIZE)))
        .child(ConstrainedBox().max_width(PLACE_MAX_WIDTH).child(place))
        .gap(LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_groups_run_from_the_most_urgent_and_an_unknown_state_sits_idle() {
        let titles = [
            AgentStatus::Blocked,
            AgentStatus::Working,
            AgentStatus::Done,
            AgentStatus::Unknown,
        ]
        .map(Group::of);
        assert!(titles.is_sorted());
        assert_eq!(
            titles.map(Group::title),
            ["NEEDS YOU", "WORKING", "DONE", "IDLE"]
        );
        assert_eq!(Group::of(AgentStatus::Idle), Group::Idle);
    }

    #[test]
    fn six_rows_fit_a_phone_and_a_seventh_scrolls() {
        assert_eq!(scroll_height(6, FALLBACK_HEIGHT), None);
        assert_eq!(
            scroll_height(7, FALLBACK_HEIGHT),
            Some(ROW_PITCH * VISIBLE_ROWS)
        );
    }

    #[test]
    fn a_short_window_scrolls_sooner_but_keeps_two_rows() {
        assert_eq!(scroll_height(3, 390.0), Some(ROW_PITCH * MIN_ROWS));
        assert_eq!(scroll_height(2, 390.0), None);
    }
}
