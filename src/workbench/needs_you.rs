//! The needs-you cards: a sticky notice at the stage's top right for each agent that blocks out of
//! sight, over every session of the connected server. Rows are the polled attached session's plus
//! one fetch per other session whose list summary reports a block; the card plan is framework-free.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use frust::{
    Component, EdgeInsets, Get, GetUntracked, Owner, Padding, RwSignal, Set, Update, View,
    component, spawn_local, text,
};
use frust_glyph::{ToastAnchor, ToastDismiss, ToastSpec, toast_host_with, toast_spec};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::AppState;
use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::CAP_PANE_TEXT;
use crate::features::sessions::di::{SessionsController, ShellSessions, note_session_opened};
use crate::features::sessions::domain::entities::{
    Session, SessionAgent, SessionBackend, TabSummary,
};
use crate::features::terminal::di::{
    SharedTerminalRepository, TerminalCommand, expect_terminal_repository, run_terminal_command,
};
use crate::features::terminal::domain::feed::LinkStatus;
use crate::routes::{
    Nav, TERMINAL_PANE_QUERY_KEY, TERMINAL_ROUTE, TERMINAL_SESSION_QUERY_KEY,
    TERMINAL_SPACE_QUERY_KEY, TERMINAL_TAB_QUERY_KEY, app_nav,
};

use super::mode::{StageMode, mode_of};
use super::navigator::model::AttachedView;
use super::navigator::source::NavigatorSource;
use super::shell::WorkbenchUi;
use super::switcher::model::{Row, Target};
use super::switcher::view::{live_endpoint, note_reply_refused, reply_refusals};

pub const OPEN_LABEL: &str = "open pane";
pub const SEND_LABEL: &str = "send 1 \u{b7} yes";
pub const ESC_LABEL: &str = "esc";
pub const SWITCHER_LABEL: &str = "open switcher";
/// Cards shown at once; with more agents the oldest collapse into a `+N more` card.
pub const MAX_CARDS: usize = 3;
const LINE_CHARS: usize = 80;
const PANE_LINES: u32 = 8;
const MORE_KEY: &str = "needs-you-more";

static FETCHES: AtomicUsize = AtomicUsize::new(0);

/// How many other-session agent fetches were made.
pub fn fetches_for_tests() -> usize {
    FETCHES.load(Ordering::SeqCst)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocked {
    pub key: String,
    pub session_id: String,
    pub session_name: String,
    pub backend: SessionBackend,
    pub agent: SessionAgent,
}

/// What the stage shows of the attached session: the terminal's front tab, and the focus the
/// server lists for it. An agent in either place is in plain view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visible {
    pub session_id: String,
    pub tab: usize,
    pub pane: Option<u32>,
    pub listed: Option<(usize, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Agent(Box<Blocked>),
    More(usize),
}

pub fn visible_focus(view: Option<&AttachedView>, sessions: &[Session]) -> Option<Visible> {
    let view = view?;
    let tab = view.tabs.iter().position(|tab| tab.is_active)?;
    let tabs = sessions
        .iter()
        .find(|session| session.id == view.session_id)
        .map(|session| session.layout.tabs_detail.as_slice())
        .unwrap_or_default();
    let focused = |tab: &TabSummary| tab.panes.iter().find(|pane| pane.focused).map(|p| p.id);
    Some(Visible {
        session_id: view.session_id.clone(),
        tab,
        pane: tabs.get(tab).and_then(focused),
        listed: tabs
            .iter()
            .position(|tab| tab.focused)
            .and_then(|at| focused(&tabs[at]).map(|pane| (at, pane))),
    })
}

impl Visible {
    fn shows(&self, blocked: &Blocked) -> bool {
        let agent = &blocked.agent;
        if blocked.session_id != self.session_id {
            return false;
        }
        let in_front = agent
            .tab_position
            .is_none_or(|tab| tab as usize == self.tab)
            && self.pane.is_none_or(|pane| pane == agent.pane_id);
        let listed = self.listed.is_some_and(|(tab, pane)| {
            agent.tab_position.is_some_and(|at| at as usize == tab) && agent.pane_id == pane
        });
        in_front || listed
    }
}

pub fn agent_key(session_id: &str, agent: &SessionAgent) -> String {
    format!(
        "{session_id}#{}#{}#{}",
        agent.space_id.as_deref().unwrap_or(""),
        agent.tab_position.map_or(-1, i64::from),
        agent.pane_id
    )
}

/// Every blocked agent of the live sessions in `rows`, oldest block first.
pub fn blocked_agents(
    sessions: &[Session],
    rows: &HashMap<String, Vec<SessionAgent>>,
) -> Vec<Blocked> {
    let mut found: Vec<Blocked> = sessions
        .iter()
        .filter(|session| session.status.is_live())
        .flat_map(|session| {
            rows.get(&session.id)
                .into_iter()
                .flatten()
                .filter(|agent| agent.status == AgentStatus::Blocked)
                .map(|agent| Blocked {
                    key: agent_key(&session.id, agent),
                    session_id: session.id.clone(),
                    session_name: session.name.clone(),
                    backend: session.backend,
                    agent: agent.clone(),
                })
        })
        .collect();
    found.sort_by_key(|found| found.agent.change_seq);
    found
}

/// Drops what is in plain view and what the user dismissed at this or a later change.
pub fn raised(
    blocked: Vec<Blocked>,
    visible: Option<&Visible>,
    dismissed: &HashMap<String, u64>,
) -> Vec<Blocked> {
    blocked
        .into_iter()
        .filter(|found| !visible.is_some_and(|visible| visible.shows(found)))
        .filter(|found| {
            dismissed
                .get(&found.key)
                .is_none_or(|seen| found.agent.change_seq > *seen)
        })
        .collect()
}

/// Oldest first, the order the host takes: up to [`MAX_CARDS`] cards, else the two newest agents
/// and a `+N more` card for the rest, unless that count was dismissed.
pub fn plan(mut raised: Vec<Blocked>, more_dismissed: Option<usize>) -> Vec<Plan> {
    if raised.len() <= MAX_CARDS {
        return raised
            .into_iter()
            .map(|b| Plan::Agent(Box::new(b)))
            .collect();
    }
    let rest = raised.len() - (MAX_CARDS - 1);
    let newest = raised.split_off(rest);
    let mut cards = Vec::new();
    if more_dismissed.is_none_or(|seen| rest > seen) {
        cards.push(Plan::More(rest));
    }
    cards.extend(newest.into_iter().map(|b| Plan::Agent(Box::new(b))));
    cards
}

fn clip(line: &str) -> String {
    if line.chars().count() <= LINE_CHARS {
        return line.to_string();
    }
    let head: String = line.chars().take(LINE_CHARS - 1).collect();
    format!("{head}\u{2026}")
}

fn last_line(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        .map(clip)
}

fn summary_line(agent: &SessionAgent) -> Option<String> {
    agent
        .summary
        .as_deref()
        .and_then(|summary| summary.lines().map(str::trim).find(|line| !line.is_empty()))
        .map(clip)
}

fn location_for(session_id: &str, agent: &SessionAgent) -> String {
    let id = utf8_percent_encode(session_id, NON_ALPHANUMERIC);
    let mut location = format!("{TERMINAL_ROUTE}?{TERMINAL_SESSION_QUERY_KEY}={id}");
    if let Some(tab) = agent.tab_position {
        location.push_str(&format!(
            "&{TERMINAL_TAB_QUERY_KEY}={tab}&{TERMINAL_PANE_QUERY_KEY}={}",
            agent.pane_id
        ));
        if let Some(space) = &agent.space_id {
            let space = utf8_percent_encode(space, NON_ALPHANUMERIC);
            location.push_str(&format!("&{TERMINAL_SPACE_QUERY_KEY}={space}"));
        }
    }
    location
}

/// The switcher's quick-reply rule, asked of the same row type.
fn replies_allowed(blocked: &Blocked, read_write: bool, refused: &[SessionBackend]) -> bool {
    let agent = &blocked.agent;
    let row = Row {
        id: blocked.key.clone(),
        target: Target::Agent {
            session: blocked.session_id.clone(),
            space: agent.space_id.clone(),
            tab: agent.tab_position,
            pane: Some(agent.pane_id),
        },
        primary: String::new(),
        secondary: String::new(),
        trailing: None,
        group: String::new(),
        status: Some(agent.status),
        backend: Some(blocked.backend),
        match_ranges: Vec::new(),
    };
    row.peek(read_write, refused)
        .is_some_and(|peek| !peek.quick_replies.is_empty())
}

/// What outlives a frame build: dismissals, the other sessions' rows and the pane lines read.
pub struct NeedsYou {
    dismissed: RwSignal<HashMap<String, u64>>,
    more_dismissed: RwSignal<Option<usize>>,
    others: RwSignal<HashMap<String, Vec<SessionAgent>>>,
    injected: RwSignal<HashMap<String, Vec<SessionAgent>>>,
    lines: RwSignal<HashMap<String, (u64, Option<String>)>>,
    fetched: RefCell<HashMap<String, AgentSummary>>,
    in_flight: RefCell<HashSet<String>>,
    reading: RefCell<HashSet<String>>,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<NeedsYou>>> = const { RefCell::new(None) };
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

impl NeedsYou {
    pub fn ensure() -> Rc<NeedsYou> {
        CURRENT.with(|cell| {
            if let Some(current) = cell.borrow().as_ref()
                && current.dismissed.try_get_untracked().is_some()
            {
                return Rc::clone(current);
            }
            let made = in_root_owner(|| {
                Rc::new(NeedsYou {
                    dismissed: RwSignal::new(HashMap::new()),
                    more_dismissed: RwSignal::new(None),
                    others: RwSignal::new(HashMap::new()),
                    injected: RwSignal::new(HashMap::new()),
                    lines: RwSignal::new(HashMap::new()),
                    fetched: RefCell::new(HashMap::new()),
                    in_flight: RefCell::new(HashSet::new()),
                    reading: RefCell::new(HashSet::new()),
                })
            });
            *cell.borrow_mut() = Some(Rc::clone(&made));
            made
        })
    }

    /// Adds rows to a listed session as if the server had reported them.
    pub fn inject_for_tests(&self, session_id: &str, rows: Vec<SessionAgent>) {
        self.injected.update(|map| {
            map.insert(session_id.to_string(), rows);
        });
    }

    fn dismiss(&self, key: &str, seq: u64) {
        self.dismissed.update(|map| {
            map.insert(key.to_string(), seq);
        });
    }

    /// Fetches the agents of each other session whose summary reports a block and differs from
    /// the one last fetched for; at most one fetch per session is out at a time.
    fn sync_others(self: &Rc<Self>, controller: &Arc<SessionsController>) {
        let (Some(attached), Some(sessions)) = (
            controller.agents_of.try_get_untracked(),
            controller.sessions.try_get_untracked(),
        ) else {
            return;
        };
        let wanted: Vec<(String, AgentSummary)> = sessions
            .iter()
            .filter(|session| session.status.is_live() && Some(&session.id) != attached.as_ref())
            .filter_map(|session| {
                let summary = session.agents.clone().filter(AgentSummary::has_blocked)?;
                Some((session.id.clone(), summary))
            })
            .collect();
        self.fetched
            .borrow_mut()
            .retain(|id, _| wanted.iter().any(|(wanted, _)| wanted == id));
        for (id, summary) in wanted {
            if self.fetched.borrow().get(&id) == Some(&summary)
                || !self.in_flight.borrow_mut().insert(id.clone())
            {
                continue;
            }
            FETCHES.fetch_add(1, Ordering::SeqCst);
            let (this, controller) = (Rc::clone(self), Arc::clone(controller));
            spawn_local(async move {
                let rows = controller.list_agents_of(&id).await;
                this.in_flight.borrow_mut().remove(&id);
                if let Some(rows) = rows {
                    this.fetched.borrow_mut().insert(id.clone(), summary);
                    this.others.update(|map| {
                        map.insert(id, rows);
                    });
                    this.sync_others(&controller);
                }
            });
        }
    }

    /// Reads the pane's last lines once per change of the agent.
    fn read_line(self: &Rc<Self>, repo: &SharedTerminalRepository, blocked: &Blocked) {
        let seq = blocked.agent.change_seq;
        let marker = format!("{}@{seq}", blocked.key);
        let known = self
            .lines
            .get_untracked()
            .get(&blocked.key)
            .is_some_and(|(read, _)| *read == seq);
        if known || !self.reading.borrow_mut().insert(marker.clone()) {
            return;
        }
        let (this, repo) = (Rc::clone(self), Arc::clone(repo));
        let (key, session, pane) = (
            blocked.key.clone(),
            blocked.session_id.clone(),
            blocked.agent.pane_id,
        );
        spawn_local(async move {
            let answer = repo.pane_text_in(session, pane, false, PANE_LINES).await;
            let line = answer.ok().and_then(|read| last_line(&read.lines));
            this.reading.borrow_mut().remove(&marker);
            this.lines.update(|map| {
                map.insert(key, (seq, line));
            });
        });
    }

    fn rows(&self, controller: &SessionsController) -> HashMap<String, Vec<SessionAgent>> {
        let sessions = controller.sessions.get();
        let mut rows: HashMap<String, Vec<SessionAgent>> = HashMap::new();
        if let Some(of) = controller.agents_of.get() {
            rows.insert(of, controller.agents.get());
        }
        for (id, found) in self.others.get() {
            let blocking = sessions.iter().any(|session| {
                session.id == id && session.agents.as_ref().is_some_and(|a| a.has_blocked())
            });
            if blocking {
                rows.entry(id).or_insert(found);
            }
        }
        for (id, extra) in self.injected.get() {
            rows.entry(id).or_default().extend(extra);
        }
        rows
    }
}

/// Mounted over the stage, below the palette and the inspector; draws nothing of its own.
pub struct NeedsYouHost {
    pub nav: Nav,
    pub ui: WorkbenchUi,
}

/// Height of one health band (the read-only notice, the link alert) the terminal draws at the top
/// of the stage body. The cards sit below it, so the band's action stays reachable.
pub const BAND_HEIGHT: f64 = 64.0;

/// How far the cards drop below the stage's top edge: one band per notice the terminal shows.
pub fn band_reserve(read_only: bool, link: Option<LinkStatus>) -> f64 {
    let link_band = matches!(
        link,
        Some(LinkStatus::Reconnecting | LinkStatus::Disconnected | LinkStatus::Closed)
    );
    BAND_HEIGHT * (usize::from(read_only) + usize::from(link_band)) as f64
}

pub fn needs_you_host(nav: &Nav, ui: WorkbenchUi, reserve: f64) -> impl View<AppState> + use<> {
    Padding(
        EdgeInsets {
            left: 0.0,
            top: reserve,
            right: 0.0,
            bottom: 0.0,
        },
        component(NeedsYouHost {
            nav: nav.clone(),
            ui,
        }),
    )
}

pub struct HostState;

type Specs = Vec<ToastSpec<HostState>>;

impl Component for NeedsYouHost {
    type State = HostState;

    fn init(&self) -> HostState {
        HostState
    }

    fn build(&self, _state: &mut HostState) -> impl View<HostState> {
        toast_host_with(self.cards())
            .anchor(ToastAnchor::TopRight)
            .max_visible(MAX_CARDS)
    }
}

impl NeedsYouHost {
    fn cards(&self) -> Specs {
        let needs = NeedsYou::ensure();
        let palette_open = self.ui.palette_open.get();
        let Some(source) = NavigatorSource::current() else {
            return Vec::new();
        };
        let ShellSessions {
            controller,
            connection,
        } = source.sessions();
        let (info, connected) = (connection.server_info.get(), connection.connected.get());
        let sync = (Rc::clone(&needs), Arc::clone(&controller));
        spawn_local(async move { sync.0.sync_others(&sync.1) });
        let (Some(info), false) = (info, palette_open || !connected || controller.is_offline())
        else {
            return Vec::new();
        };
        let sessions = controller.sessions.get();
        let staged = mode_of(&self.nav.route_observer().path()) == Some(StageMode::Session);
        let view = if staged { source.attached.get() } else { None };
        let visible = visible_focus(view.as_ref(), &sessions);
        let found = raised(
            blocked_agents(&sessions, &needs.rows(&controller)),
            visible.as_ref(),
            &needs.dismissed.get(),
        );
        let cards = plan(found, needs.more_dismissed.get());
        let env = CardEnv {
            needs: Rc::clone(&needs),
            ui: self.ui,
            repo: expect_terminal_repository(),
            pane_text: info.supports(CAP_PANE_TEXT),
            read_write: !info.is_read_only,
            refused: reply_refusals(),
            lines: needs.lines.get(),
        };
        cards
            .iter()
            .map(|card| match card {
                Plan::Agent(blocked) => env.agent_card(blocked),
                Plan::More(rest) => env.more_card(*rest),
            })
            .collect()
    }
}

struct CardEnv {
    needs: Rc<NeedsYou>,
    ui: WorkbenchUi,
    repo: SharedTerminalRepository,
    pane_text: bool,
    read_write: bool,
    refused: Vec<SessionBackend>,
    lines: HashMap<String, (u64, Option<String>)>,
}

fn dismissed_by_user(why: ToastDismiss) -> bool {
    matches!(why, ToastDismiss::User | ToastDismiss::Action)
}

impl CardEnv {
    fn body_line(&self, blocked: &Blocked) -> Option<String> {
        let agent = &blocked.agent;
        if !self.pane_text {
            return summary_line(agent);
        }
        self.needs.read_line(&self.repo, blocked);
        match self.lines.get(&blocked.key) {
            Some((seq, line)) if *seq == agent.change_seq => {
                line.clone().or_else(|| summary_line(agent))
            }
            _ => None,
        }
    }

    fn agent_card(&self, blocked: &Blocked) -> ToastSpec<HostState> {
        let agent = &blocked.agent;
        let (needs, key, seq) = (
            Rc::clone(&self.needs),
            blocked.key.clone(),
            agent.change_seq,
        );
        let mut spec = toast_spec::<HostState>(format!(
            "{} \u{203a} {}",
            blocked.session_name, agent.tab_name
        ))
        .title(format!("\u{25c6} {} needs you", agent.kind))
        .sticky()
        .id(blocked.key.clone())
        .on_dismiss(move |_, why| {
            if dismissed_by_user(why) {
                needs.dismiss(&key, seq);
            }
        });
        if let Some(line) = self.body_line(blocked) {
            spec = spec.body(text(line).size(12.0).themed_mono_family());
        }
        let opened = blocked.clone();
        spec = spec.action(OPEN_LABEL, move |_| open_pane(&opened));
        if replies_allowed(blocked, self.read_write, &self.refused) {
            let (yes, escape) = (self.sender(blocked, b'1'), self.sender(blocked, 0x1b));
            spec = spec
                .action(SEND_LABEL, move |_| yes())
                .action(ESC_LABEL, move |_| escape());
        }
        spec
    }

    fn sender(&self, blocked: &Blocked, byte: u8) -> impl Fn() + use<> {
        let repo = Arc::clone(&self.repo);
        let (session, pane, backend) = (
            blocked.session_id.clone(),
            blocked.agent.pane_id,
            blocked.backend,
        );
        move || {
            let (repo, session) = (Arc::clone(&repo), session.clone());
            spawn_local(async move {
                if repo
                    .write_to_pane(session, pane, false, vec![byte])
                    .await
                    .is_err()
                {
                    note_reply_refused(backend);
                }
            });
        }
    }

    fn more_card(&self, rest: usize) -> ToastSpec<HostState> {
        let (needs, ui) = (Rc::clone(&self.needs), self.ui);
        toast_spec::<HostState>("more agents need you")
            .title(format!("+{rest} more"))
            .sticky()
            .id(MORE_KEY)
            .keep_open_on_action()
            .action(SWITCHER_LABEL, move |_| ui.palette_open.set(true))
            .on_dismiss(move |_, why| {
                if dismissed_by_user(why) {
                    needs.more_dismissed.set(Some(rest));
                }
            })
    }
}

fn open_pane(blocked: &Blocked) {
    let agent = &blocked.agent;
    if let Some(endpoint) = live_endpoint() {
        note_session_opened(&endpoint, &blocked.session_id);
    }
    let attached = NavigatorSource::current()
        .and_then(|source| source.attached.get_untracked())
        .is_some_and(|view| view.session_id == blocked.session_id);
    if attached
        && let Some(tab) = agent.tab_position
        && run_terminal_command(TerminalCommand::FocusPane {
            tab,
            pane: agent.pane_id,
        })
    {
        return;
    }
    app_nav().open_terminal(&location_for(&blocked.session_id, agent));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(pane: u32, seq: u64) -> SessionAgent {
        SessionAgent {
            pane_id: pane,
            tab_position: Some(0),
            space_id: None,
            space_name: None,
            tab_name: "work".to_string(),
            kind: "claude".to_string(),
            name: None,
            display_kind: None,
            status: AgentStatus::Blocked,
            title: None,
            summary: None,
            change_seq: seq,
        }
    }

    fn blocked(pane: u32, seq: u64) -> Blocked {
        let agent = agent(pane, seq);
        Blocked {
            key: agent_key("s", &agent),
            session_id: "s".to_string(),
            session_name: "s".to_string(),
            backend: SessionBackend::Herdr,
            agent,
        }
    }

    fn many(count: u32) -> Vec<Blocked> {
        (0..count).map(|n| blocked(n, u64::from(n) + 1)).collect()
    }

    #[test]
    fn up_to_three_agents_get_a_card_each() {
        assert_eq!(plan(many(3), None).len(), 3);
        assert!(
            plan(many(1), None)
                .iter()
                .all(|c| matches!(c, Plan::Agent(_)))
        );
    }

    #[test]
    fn four_agents_show_the_two_newest_and_a_more_card() {
        let cards = plan(many(4), None);
        assert_eq!(cards.len(), 3);
        assert_eq!(cards[0], Plan::More(2));
        assert_eq!(cards[1], Plan::Agent(Box::new(blocked(2, 3))));
        assert_eq!(cards[2], Plan::Agent(Box::new(blocked(3, 4))));
        assert_eq!(plan(many(4), Some(2)).len(), 2);
        assert_eq!(plan(many(5), Some(2))[0], Plan::More(3));
    }

    #[test]
    fn a_dismissal_holds_until_the_change_seq_advances() {
        let held = HashMap::from([(blocked(0, 5).key, 5)]);
        assert!(raised(vec![blocked(0, 5)], None, &held).is_empty());
        assert_eq!(raised(vec![blocked(0, 6)], None, &held).len(), 1);
    }

    #[test]
    fn the_visible_focused_pane_raises_none() {
        let visible = Visible {
            session_id: "s".to_string(),
            tab: 0,
            pane: Some(1),
            listed: None,
        };
        let found = raised(many(3), Some(&visible), &HashMap::new());
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|f| f.agent.pane_id != 1));
    }

    #[test]
    fn the_pane_line_is_the_last_non_empty_one_cut_to_80() {
        let lines = ["a".to_string(), "b".repeat(100), "  ".to_string()];
        let line = last_line(&lines).unwrap();
        assert_eq!(line.chars().count(), 80);
        assert!(last_line(&["".to_string()]).is_none());
    }
}
