//! Every agent on the connected server, grouped by state, in a popover opened from the needs-you
//! popover's working row. A row goes to the agent's pane.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::Rect;
use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    Component, CrossAxisAlignment, EdgeInsets, GestureDetector, Get, GetUntracked,
    NavigatorController, Padding, PopResult, RwSignal, SizedBox, Update, View, WithUntracked, any,
    column, component, row, scroll_view, semantics, spawn_local, text,
};
use frust_glyph::{
    GlyphPopoverHandle, OverlayAlign, OverlaySide, glyph_popover, section_header,
    show_glyph_popover,
};

use crate::AppState;
use crate::agents::AgentStatus;
use crate::features::attention::di::{WaitingAgent, expect_attention_controller};
use crate::features::sessions::di::ShellSessions;
use crate::features::sessions::domain::entities::{Session, SessionAgent};
use crate::routes::Nav;
use crate::ui::agent_marks::{status_dot, status_tone};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::navigator::source::NavigatorSource;
use super::shell::{hold_popover, is_current_source};
use super::sidebar::view::open_agent_pane;

pub const ALL_AGENTS_LABEL: &str = "All agents";
pub const AGENTS_WIDTH: f64 = 430.0;
const NO_AGENTS: &str = "no agents right now";
const LOADING: &str = "loading agents\u{2026}";
const ROW_HEIGHT: f64 = 52.0;
const NAME_SIZE: f32 = 13.0;
const DETAIL_SIZE: f32 = 11.0;
const LINE_GAP: f64 = 3.0;
const GROUPS: [(Group, &str); 4] = [
    (Group::NeedsYou, "NEEDS YOU"),
    (Group::Working, "WORKING"),
    (Group::Done, "DONE"),
    (Group::Idle, "IDLE"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    NeedsYou,
    Working,
    Done,
    Idle,
}

impl Group {
    fn of(status: AgentStatus) -> Group {
        match status {
            AgentStatus::Blocked => Group::NeedsYou,
            AgentStatus::Working => Group::Working,
            AgentStatus::Done => Group::Done,
            AgentStatus::Idle | AgentStatus::Unknown => Group::Idle,
        }
    }
}

/// Opens below `anchor`, a window-coordinate rect, trailing edges flush.
pub fn open_all_agents(
    overlays: &NavigatorController<AppState>,
    anchor: Rect,
    nav: &Nav,
    source: &Rc<NavigatorSource>,
) {
    // The working row asks once the needs-you popover has left, which may be after the frame has.
    if !is_current_source(source) {
        return;
    }
    let handle: Rc<RefCell<Option<GlyphPopoverHandle>>> = Rc::default();
    let (nav, source, closing) = (nav.clone(), Rc::clone(source), Rc::clone(&handle));
    let shown = show_glyph_popover(
        overlays,
        move || {
            glyph_popover(
                anchor,
                component(AllAgents {
                    nav: nav.clone(),
                    source: Rc::clone(&source),
                    handle: Rc::clone(&closing),
                }),
            )
            .side(OverlaySide::Bottom)
            .align(OverlayAlign::End)
            .max_width(AGENTS_WIDTH)
            .semantics_label(ALL_AGENTS_LABEL)
        },
        |_: &mut AppState, _: PopResult| {},
    );
    *handle.borrow_mut() = Some(shown);
    hold_popover(move || {
        if let Some(shown) = handle.borrow().as_ref() {
            shown.close();
        }
    });
}

struct AllAgents {
    nav: Nav,
    source: Rc<NavigatorSource>,
    handle: Rc<RefCell<Option<GlyphPopoverHandle>>>,
}

/// Each session's agents under the list stamp they were asked for at, so a late answer loses.
type Found = BTreeMap<String, (u64, Vec<SessionAgent>)>;

struct AllAgentsState {
    found: RwSignal<Found>,
    asked: Option<u64>,
}

/// One row: what it shows and the pane it goes to.
#[derive(Clone)]
struct Entry {
    group: Group,
    status: AgentStatus,
    name: String,
    place: String,
    summary: Option<String>,
    target: WaitingAgent,
}

impl Component for AllAgents {
    type State = AllAgentsState;

    fn init(&self) -> AllAgentsState {
        AllAgentsState {
            found: RwSignal::new(Found::new()),
            asked: None,
        }
    }

    fn build(&self, state: &mut AllAgentsState) -> impl View<AllAgentsState> {
        if !is_current_source(&self.source) {
            return any(SizedBox::<AllAgentsState>(Some(0.0), Some(0.0)));
        }
        let sessions = self.source.sessions();
        let attention = expect_attention_controller();
        attention.refresh(&sessions.controller);
        let waiting = attention.waiting(&sessions);
        let live: Vec<Session> = sessions
            .controller
            .sessions
            .get()
            .into_iter()
            .filter(|session| session.status.is_live())
            .collect();
        ask(&sessions, &live, state);
        let found = state.found.get();
        let reporting = live
            .iter()
            .any(|session| session.agents.as_ref().is_some_and(|a| !a.is_empty()));
        let entries = entries(&live, &found, waiting);

        let colors = Palette::from_theme(&active_theme());
        let mut list = column().cross_axis(CrossAxisAlignment::Stretch);
        if entries.is_empty() {
            let line = if reporting { LOADING } else { NO_AGENTS };
            let style = inked(&active_theme().type_scale.label_small, colors.fg_dim);
            list = list.child(any(Padding(
                EdgeInsets::all(spacing::MD),
                text(line).style(style),
            )));
        }
        for (group, title) in GROUPS {
            let mut rows = entries.iter().filter(|e| e.group == group).peekable();
            if rows.peek().is_none() {
                continue;
            }
            list = list.child(any(
                section_header::<AllAgentsState>(title).padding_x(spacing::MD)
            ));
            for entry in rows {
                list = list.child(any(self.row(entry.clone(), &colors)));
            }
        }
        any(scroll_view(list).shrink_wrap(true))
    }
}

/// Reads the agents of each session that reports some, once per update of the list.
fn ask(sessions: &ShellSessions, live: &[Session], state: &mut AllAgentsState) {
    let stamp = sessions.controller.list_stamp();
    if state.asked.replace(stamp) == Some(stamp) {
        return;
    }
    let found = state.found;
    let reporting = |session: &&Session| session.agents.as_ref().is_some_and(|a| !a.is_empty());
    for session in live.iter().filter(reporting) {
        let (controller, id) = (Arc::clone(&sessions.controller), session.id.clone());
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

/// The waiting agents as attention has them, then every other agent of the live sessions.
fn entries(live: &[Session], found: &Found, waiting: Vec<WaitingAgent>) -> Vec<Entry> {
    let mut held: HashSet<(String, u32)> = HashSet::new();
    let mut entries: Vec<Entry> = waiting
        .into_iter()
        .map(|item| {
            held.insert((item.session_id.clone(), item.pane_id));
            let name = item.agent_name.clone().unwrap_or_else(|| item.kind.clone());
            Entry {
                group: Group::NeedsYou,
                status: AgentStatus::Blocked,
                name,
                place: place(&item.kind, &item.session_name, &item.tab_name),
                summary: Some(item.ask()),
                target: item,
            }
        })
        .collect();
    for session in live {
        let Some((_, agents)) = found.get(&session.id) else {
            continue;
        };
        for agent in agents {
            if held.contains(&(session.id.clone(), agent.pane_id)) {
                continue;
            }
            let home = agent.space_name.as_deref().unwrap_or(&session.name);
            entries.push(Entry {
                group: Group::of(agent.status),
                status: agent.status,
                name: agent.display_name().to_string(),
                place: place(&agent.kind, home, &agent.tab_name),
                summary: agent.subtitle().map(str::to_string),
                target: target(session, agent),
            });
        }
    }
    entries
}

fn place(kind: &str, home: &str, tab: &str) -> String {
    format!("{kind} \u{b7} {home} \u{b7} {tab}")
}

fn target(session: &Session, agent: &SessionAgent) -> WaitingAgent {
    WaitingAgent {
        key: String::new(),
        session_id: session.id.clone(),
        session_name: session.name.clone(),
        backend: session.backend,
        space_id: agent.space_id.clone(),
        tab: agent.tab_position,
        tab_name: agent.tab_name.clone(),
        pane_id: agent.pane_id,
        kind: agent.kind.clone(),
        agent_name: agent.name.clone(),
        summary: agent.summary.clone(),
        change_seq: agent.change_seq,
        state_since_unix_s: agent.state_since_unix_s,
        preview: Default::default(),
        replies: Vec::new(),
    }
}

impl AllAgents {
    fn row(&self, entry: Entry, colors: &Palette) -> impl View<AllAgentsState> + use<> {
        let theme = active_theme();
        let scale = &theme.type_scale;
        let mut name_style = inked(&scale.body_medium, colors.fg).with_size(NAME_SIZE);
        name_style.weight = FontWeight::BOLD;
        let detail = inked(&scale.label_small, colors.fg_dim).with_size(DETAIL_SIZE);
        let line = |content: String, style| {
            text(content)
                .style(style)
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis)
        };
        let headline = row::<AllAgentsState>()
            .child(line(entry.name.clone(), name_style))
            .flex(1, line(entry.place.clone(), detail.clone()))
            .gap(spacing::SM)
            .cross_axis(CrossAxisAlignment::Center);
        let summary = entry.summary.clone().map(|summary| {
            line(
                summary,
                inked(&scale.label_small, colors.fg_muted).with_size(DETAIL_SIZE),
            )
        });
        let lines = column::<AllAgentsState>()
            .child(headline)
            .children(summary)
            .gap(LINE_GAP)
            .cross_axis(CrossAxisAlignment::Stretch);
        let word = text(entry.status.label()).style(
            inked(&scale.label_small, status_tone(colors, entry.status)).with_size(DETAIL_SIZE),
        );
        let content = row::<AllAgentsState>()
            .child(status_dot(entry.status))
            .flex(1, lines)
            .child(word)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Center);
        let body = SizedBox::<AllAgentsState>(None, Some(ROW_HEIGHT)).child(Padding(
            EdgeInsets::symmetric(spacing::MD, 0.0),
            column()
                .child(content)
                .main_axis(frust::MainAxisAlignment::Center)
                .cross_axis(CrossAxisAlignment::Stretch),
        ));
        let label = format!("{}, {}", entry.name, entry.status.label());
        let hint = match &entry.summary {
            Some(summary) => format!("{summary}, {}", entry.place),
            None => entry.place.clone(),
        };
        let (nav, handle, source) = (
            self.nav.clone(),
            Rc::clone(&self.handle),
            Rc::clone(&self.source),
        );
        let target = entry.target;
        let pressable = GestureDetector(body).on_tap(move |_: &mut AllAgentsState| {
            let connection = source.sessions().connection;
            let endpoint = connection.server_info.get_untracked().map(|i| i.endpoint);
            open_agent_pane(&nav, endpoint, &target);
            if let Some(handle) = handle.borrow().as_ref() {
                handle.close();
            }
        });
        semantics(pressable)
            .button()
            .merged(true)
            .label(label)
            .hint(hint)
    }
}
