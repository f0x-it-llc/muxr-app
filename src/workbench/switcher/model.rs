//! The Go to index. An empty query lists what needs the user, what was opened last and each
//! server's sessions; a query lists matching actions, places and settings. Framework-free; the
//! view layer executes the [`Activation`] a row yields.

use std::collections::HashMap;
use std::ops::Range;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::agents::AgentStatus;
use crate::features::attention::di::{Peek, PeekRequest, WaitingAgent, quick_replies, waiting_for};
use crate::features::sessions::domain::entities::{Session, SessionBackend};
use crate::features::sessions::domain::goto::{self, Connected, GotoServer, SectionKind};
use crate::features::sessions::domain::home::build_home;
use crate::features::settings::di::settings_sections;
use crate::routes::{
    TERMINAL_PANE_QUERY_KEY, TERMINAL_ROUTE, TERMINAL_SESSION_QUERY_KEY, TERMINAL_SPACE_QUERY_KEY,
    TERMINAL_TAB_QUERY_KEY,
};
use crate::workbench::commands::{COMMANDS, CommandContext, CommandId};

pub use crate::features::sessions::domain::goto::{NEEDS_YOU_TITLE, RECENT_TITLE};

pub const ACTIONS_TITLE: &str = "ACTIONS";
pub const PLACES_TITLE: &str = "PLACES";
pub const SETTINGS_TITLE: &str = "SETTINGS";
pub const OVERVIEW_LABEL: &str = "Overview: every session as a map";
const OVERVIEW_MARK: &str = "\u{203a}";
const PLACE_SEPARATOR: &str = " \u{b7} ";
const SETTINGS_WORD: &str = "Settings";

pub struct SwitcherInput<'a> {
    /// The connected server's label.
    pub server_label: &'a str,
    /// The connected server's sessions.
    pub sessions: &'a [Session],
    /// Who waits, over every session of the connected server.
    pub waiting: &'a [WaitingAgent],
    /// When this device last opened each session, in milliseconds.
    pub recency: &'a HashMap<String, u64>,
    /// Other saved servers' cached sessions, `host` being the label; nothing is fetched.
    pub servers: &'a [GotoServer],
    pub now_unix_s: u64,
    pub context: &'a CommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Agent {
        session: String,
        space: Option<String>,
        tab: Option<u32>,
        pane: Option<u32>,
    },
    Session {
        session: String,
    },
    Tab {
        session: String,
        tab: u32,
    },
    Pane {
        session: String,
        tab: u32,
        pane: u32,
    },
    /// A place on another saved server.
    Remote {
        endpoint: String,
        session: String,
        tab: Option<u32>,
        pane: Option<u32>,
    },
    Command(CommandId),
    Settings {
        location: String,
    },
    Overview,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub target: Target,
    pub primary: String,
    pub secondary: String,
    /// A server or multiplexer word, with the time in state on a needs-you row.
    pub trailing: Option<String>,
    pub chord: Option<&'static str>,
    pub status: Option<AgentStatus>,
    pub backend: Option<SessionBackend>,
    /// The block an agent row was made for; `None` unless its agent is blocked.
    pub blocked_at: Option<u64>,
    /// Byte ranges into `primary`, on char boundaries.
    pub match_ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

/// What the view layer carries out for an activated row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activation {
    Navigate { location: String },
    SwitchServer { endpoint: String, location: String },
    Open { location: String },
    Run(CommandId),
}

fn encode(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

fn terminal_location(
    session: &str,
    space: Option<&str>,
    tab: Option<u32>,
    pane: Option<u32>,
) -> String {
    let mut location = format!(
        "{TERMINAL_ROUTE}?{TERMINAL_SESSION_QUERY_KEY}={}",
        encode(session)
    );
    if let Some(space) = space {
        location.push_str(&format!("&{TERMINAL_SPACE_QUERY_KEY}={}", encode(space)));
    }
    if let Some(tab) = tab {
        location.push_str(&format!("&{TERMINAL_TAB_QUERY_KEY}={tab}"));
    }
    if let Some(pane) = pane {
        location.push_str(&format!("&{TERMINAL_PANE_QUERY_KEY}={pane}"));
    }
    location
}

impl Row {
    fn new(target: Target, primary: impl Into<String>, secondary: impl Into<String>) -> Row {
        Row {
            target,
            primary: primary.into(),
            secondary: secondary.into(),
            trailing: None,
            chord: None,
            status: None,
            backend: None,
            blocked_at: None,
            match_ranges: Vec::new(),
        }
    }

    pub fn activate(&self) -> Activation {
        match &self.target {
            Target::Agent {
                session,
                space,
                tab,
                pane,
            } => Activation::Navigate {
                location: terminal_location(session, space.as_deref(), *tab, *pane),
            },
            Target::Session { session } => Activation::Navigate {
                location: terminal_location(session, None, None, None),
            },
            Target::Tab { session, tab } => Activation::Navigate {
                location: terminal_location(session, None, Some(*tab), None),
            },
            Target::Pane { session, tab, pane } => Activation::Navigate {
                location: terminal_location(session, None, Some(*tab), Some(*pane)),
            },
            Target::Remote {
                endpoint,
                session,
                tab,
                pane,
            } => Activation::SwitchServer {
                endpoint: endpoint.clone(),
                location: terminal_location(session, None, *tab, *pane),
            },
            Target::Command(id) => Activation::Run(*id),
            Target::Settings { location } => Activation::Open {
                location: location.clone(),
            },
            Target::Overview => Activation::Run(CommandId::Map),
        }
    }

    /// The highlighted row's peek, for an agent or pane target; only an agent takes replies.
    pub fn peek(&self, read_write: bool, replies_refused_for: &[SessionBackend]) -> Option<Peek> {
        let (session, pane) = match &self.target {
            Target::Agent {
                session,
                pane: Some(pane),
                ..
            }
            | Target::Pane { session, pane, .. } => (session.clone(), *pane),
            _ => return None,
        };
        let replies = match (&self.target, self.status) {
            (Target::Agent { .. }, Some(status)) => {
                quick_replies(status, self.backend, read_write, replies_refused_for)
            }
            _ => Vec::new(),
        };
        Some(Peek {
            request: PeekRequest {
                session,
                pane,
                change_seq: self.blocked_at,
            },
            quick_replies: replies,
        })
    }
}

struct Candidate {
    row: Row,
    /// Searchable text the row's title does not print.
    hidden: Vec<String>,
}

/// Builds the sections for `query`. Sections without a row are omitted.
pub fn build(input: &SwitcherInput<'_>, query: &str) -> Vec<Section> {
    let query = query.trim();
    if query.is_empty() {
        return resting(input);
    }
    [
        (ACTIONS_TITLE, action_rows(input)),
        (PLACES_TITLE, place_rows(input)),
        (SETTINGS_TITLE, settings_rows()),
    ]
    .into_iter()
    .filter_map(|(title, candidates)| {
        let rows = rank(candidates, query);
        (!rows.is_empty()).then(|| Section {
            title: title.to_string(),
            rows,
        })
    })
    .collect()
}

/// The empty query: needs you, recent, each server, and the way to the Overview page last.
fn resting(input: &SwitcherInput<'_>) -> Vec<Section> {
    let mut sections = Vec::new();
    if !input.waiting.is_empty() {
        sections.push(Section {
            title: NEEDS_YOU_TITLE.to_string(),
            rows: input
                .waiting
                .iter()
                .map(|item| waiting_row(input, item))
                .collect(),
        });
    }
    // Recency and each server's order are the sessions feature's own.
    let home = build_home(input.sessions, input.recency);
    let connected = Connected {
        host: input.server_label,
        sessions: input.sessions,
        rows: &home,
    };
    let found = goto::build_goto("", input.waiting, &connected, input.recency, input.servers);
    for section in found {
        if section.kind == SectionKind::NeedsYou {
            continue;
        }
        sections.push(Section {
            title: section.title.text,
            rows: section.rows.into_iter().filter_map(session_row).collect(),
        });
    }
    let overview = Row {
        trailing: Some(OVERVIEW_MARK.to_string()),
        ..Row::new(Target::Overview, OVERVIEW_LABEL, "")
    };
    match sections.last_mut() {
        Some(last) => last.rows.push(overview),
        None => sections.push(Section {
            title: String::new(),
            rows: vec![overview],
        }),
    }
    sections
}

fn waiting_row(input: &SwitcherInput<'_>, item: &WaitingAgent) -> Row {
    let trailing = match waiting_for(item.state_since_unix_s, input.now_unix_s) {
        Some(age) => format!("{}{PLACE_SEPARATOR}{age}", input.server_label),
        None => input.server_label.to_string(),
    };
    Row {
        trailing: Some(trailing),
        status: Some(AgentStatus::Blocked),
        backend: Some(item.backend),
        blocked_at: Some(item.change_seq),
        ..Row::new(
            Target::Agent {
                session: item.session_id.clone(),
                space: item.space_id.clone(),
                tab: item.tab,
                pane: Some(item.pane_id),
            },
            item.title(),
            item.ask(),
        )
    }
}

fn session_row(row: goto::Row) -> Option<Row> {
    let target = match row.target {
        goto::Target::Attach { session } => Target::Session { session },
        goto::Target::Switch { endpoint, session } => Target::Remote {
            endpoint,
            session,
            tab: None,
            pane: None,
        },
        goto::Target::Waiting { .. } => return None,
    };
    Some(Row {
        trailing: Some(row.trailing.text).filter(|text| !text.is_empty()),
        ..Row::new(target, row.title.text, row.sub.text)
    })
}

/// Every session, tab and pane: the connected server's in home order, then the others'.
fn place_rows(input: &SwitcherInput<'_>) -> Vec<Candidate> {
    let mut rows = Vec::new();
    push_places(&mut rows, input, None, input.server_label, input.sessions);
    for server in input.servers {
        push_places(
            &mut rows,
            input,
            Some(&server.endpoint),
            &server.host,
            &server.sessions,
        );
    }
    rows
}

fn push_places(
    rows: &mut Vec<Candidate>,
    input: &SwitcherInput<'_>,
    endpoint: Option<&str>,
    label: &str,
    sessions: &[Session],
) {
    let place = |target: Target, title: String, kind: &str, mut hidden: Vec<String>| {
        hidden.push(label.to_string());
        Candidate {
            row: Row {
                trailing: Some(label.to_string()),
                ..Row::new(target, title, kind)
            },
            hidden,
        }
    };
    let remote = |session: &str, tab: Option<u32>, pane: Option<u32>| {
        endpoint.map(|endpoint| Target::Remote {
            endpoint: endpoint.to_string(),
            session: session.to_string(),
            tab,
            pane,
        })
    };
    let order = build_home(sessions, input.recency);
    for session in order
        .iter()
        .filter_map(|row| sessions.iter().find(|session| session.id == row.id))
    {
        let target = remote(&session.id, None, None).unwrap_or_else(|| Target::Session {
            session: session.id.clone(),
        });
        rows.push(place(target, session.name.clone(), "session", Vec::new()));
        for tab in &session.layout.tabs_detail {
            let target =
                remote(&session.id, Some(tab.index), None).unwrap_or_else(|| Target::Tab {
                    session: session.id.clone(),
                    tab: tab.index,
                });
            let title = format!("{}{PLACE_SEPARATOR}{}", session.name, tab.name);
            rows.push(place(target, title.clone(), "tab", Vec::new()));
            for pane in &tab.panes {
                let target =
                    remote(&session.id, Some(tab.index), Some(pane.id)).unwrap_or_else(|| {
                        Target::Pane {
                            session: session.id.clone(),
                            tab: tab.index,
                            pane: pane.id,
                        }
                    });
                // A waiting agent is also found by its own name in the pane it waits in.
                let agents = input
                    .waiting
                    .iter()
                    .filter(|item| {
                        endpoint.is_none()
                            && item.session_id == session.id
                            && item.pane_id == pane.id
                    })
                    .flat_map(|item| {
                        item.agent_name
                            .iter()
                            .chain(std::iter::once(&item.kind))
                            .cloned()
                    })
                    .collect();
                let title = format!("{title}{PLACE_SEPARATOR}{}", pane.title);
                rows.push(place(target, title, "pane", agents));
            }
        }
    }
}

fn action_rows(input: &SwitcherInput<'_>) -> Vec<Candidate> {
    COMMANDS
        .iter()
        .filter(|command| (command.enabled)(input.context))
        .map(|command| Candidate {
            row: Row {
                chord: command.chord,
                ..Row::new(
                    Target::Command(command.id),
                    command.label,
                    command.group.name(),
                )
            },
            hidden: vec![command.group.name().to_string()],
        })
        .collect()
}

fn settings_rows() -> Vec<Candidate> {
    settings_sections()
        .into_iter()
        .map(|section| Candidate {
            row: Row::new(
                Target::Settings {
                    location: section.location,
                },
                section.title,
                SETTINGS_WORD,
            ),
            hidden: Vec::new(),
        })
        .collect()
}

/// Only hits, best first (ties keep their order).
fn rank(candidates: Vec<Candidate>, query: &str) -> Vec<Row> {
    let mut hits: Vec<(i32, Row)> = candidates
        .into_iter()
        .filter_map(|mut candidate| {
            if let Some((score, ranges)) = fuzzy(&candidate.row.primary, query) {
                candidate.row.match_ranges = ranges;
                return Some((score, candidate.row));
            }
            // A hit in the hidden text keeps the row, below every title hit.
            let score = candidate
                .hidden
                .iter()
                .filter_map(|text| fuzzy(text, query).map(|(score, _)| score))
                .max()?;
            Some((score - 1_000, candidate.row))
        })
        .collect();
    hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    hits.into_iter().map(|(_, row)| row).collect()
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The best case-insensitive subsequence match of `query` in `text`: its score and the matched
/// byte ranges.
fn fuzzy(text: &str, query: &str) -> Option<(i32, Vec<Range<usize>>)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let folded: Vec<char> = chars.iter().map(|(_, c)| fold(*c)).collect();
    let needle: Vec<char> = query.chars().map(fold).collect();
    let first = *needle.first()?;
    let mut best: Option<(i32, Vec<usize>)> = None;
    for start in (0..folded.len()).filter(|&i| folded[i] == first) {
        let mut positions = vec![start];
        let mut cursor = start + 1;
        for wanted in &needle[1..] {
            match (cursor..folded.len()).find(|&i| folded[i] == *wanted) {
                Some(found) => {
                    positions.push(found);
                    cursor = found + 1;
                }
                None => break,
            }
        }
        if positions.len() != needle.len() {
            // Later starts only have less text left.
            break;
        }
        let score = score(&chars, &positions);
        if best.as_ref().is_none_or(|(top, _)| score > *top) {
            best = Some((score, positions));
        }
    }
    let (score, positions) = best?;
    Some((score, ranges(&chars, text.len(), &positions)))
}

fn score(chars: &[(usize, char)], positions: &[usize]) -> i32 {
    let mut total = 0;
    let mut previous: Option<usize> = None;
    for &position in positions {
        total += 10;
        if position == 0 {
            total += 60;
        } else if !chars[position - 1].1.is_alphanumeric() {
            total += 40;
        }
        match previous {
            Some(before) if position == before + 1 => total += 25,
            Some(before) => total -= ((position - before - 1) as i32).min(10),
            None => total -= (position as i32).min(20),
        }
        previous = Some(position);
    }
    total
}

fn ranges(chars: &[(usize, char)], len: usize, positions: &[usize]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for &position in positions {
        let start = chars[position].0;
        let end = chars.get(position + 1).map_or(len, |(next, _)| *next);
        match out.last_mut() {
            Some(last) if last.end == start => last.end = end,
            _ => out.push(start..end),
        }
    }
    out
}

/// A row in the section list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub section: usize,
    pub row: usize,
}

impl Selection {
    pub fn first(sections: &[Section]) -> Option<Selection> {
        (!sections.is_empty()).then_some(Selection::default())
    }

    /// The next row, into the next section, wrapping to the first.
    pub fn down(self, sections: &[Section]) -> Selection {
        if sections.is_empty() {
            return Selection::default();
        }
        let section = self.section.min(sections.len() - 1);
        if self.row + 1 < sections[section].rows.len() {
            Selection {
                section,
                row: self.row + 1,
            }
        } else {
            Selection {
                section: (section + 1) % sections.len(),
                row: 0,
            }
        }
    }

    /// The previous row, into the previous section's last, wrapping to the very last.
    pub fn up(self, sections: &[Section]) -> Selection {
        if sections.is_empty() {
            return Selection::default();
        }
        let section = self.section.min(sections.len() - 1);
        if self.row > 0 {
            Selection {
                section,
                row: (self.row - 1).min(sections[section].rows.len() - 1),
            }
        } else {
            let previous = (section + sections.len() - 1) % sections.len();
            Selection {
                section: previous,
                row: sections[previous].rows.len() - 1,
            }
        }
    }

    /// The first row of the next section, wrapping.
    pub fn next_section(self, sections: &[Section]) -> Selection {
        if sections.is_empty() {
            return Selection::default();
        }
        Selection {
            section: (self.section + 1) % sections.len(),
            row: 0,
        }
    }

    pub fn row(self, sections: &[Section]) -> Option<&Row> {
        sections.get(self.section)?.rows.get(self.row)
    }

    pub fn activate(self, sections: &[Section]) -> Option<Activation> {
        self.row(sections).map(Row::activate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::attention::di::{PanePreview, QuickReply};
    use crate::features::sessions::domain::entities::{
        LayoutSummary, PaneSummary, SessionStatus, TabSummary, ThirdMetric,
    };
    use crate::workbench::mode::StageMode;

    const NOW: u64 = 1_000;

    fn pane(id: u32, title: &str) -> PaneSummary {
        PaneSummary {
            id,
            title: title.to_string(),
            cwd: None,
            focused: false,
            floating: false,
            exited: false,
            rect: None,
        }
    }

    fn tab(index: u32, name: &str, panes: Vec<PaneSummary>) -> TabSummary {
        TabSummary {
            index,
            name: name.to_string(),
            focused: index == 0,
            has_bell: false,
            panes,
        }
    }

    fn session(id: &str, name: &str, tabs: Vec<TabSummary>) -> Session {
        Session {
            id: id.to_string(),
            name: name.to_string(),
            status: SessionStatus::Running,
            backend: SessionBackend::Tmux,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: tabs.len() as u32,
                panes: 1,
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: tabs,
                space: None,
            },
            agents: None,
        }
    }

    fn waiting(session: &str, pane: u32, agent: &str) -> WaitingAgent {
        WaitingAgent {
            key: format!("{session}:{pane}"),
            session_id: session.to_string(),
            session_name: format!("name-{session}"),
            backend: SessionBackend::Herdr,
            space_id: Some("sp".to_string()),
            tab: Some(1),
            tab_name: "build".to_string(),
            pane_id: pane,
            kind: "claude".to_string(),
            agent_name: Some(agent.to_string()),
            summary: Some("asks y / n".to_string()),
            change_seq: 9,
            state_since_unix_s: Some(NOW - 120),
            preview: PanePreview::Unsupported,
            replies: Vec::new(),
        }
    }

    fn live() -> CommandContext {
        CommandContext {
            mode: Some(StageMode::Session),
            has_session: true,
            read_only: false,
            pane_attached: false,
            has_pane: true,
        }
    }

    struct Fixture {
        sessions: Vec<Session>,
        waiting: Vec<WaitingAgent>,
        recency: HashMap<String, u64>,
        servers: Vec<GotoServer>,
        context: CommandContext,
    }

    impl Fixture {
        fn new() -> Fixture {
            Fixture {
                sessions: vec![
                    session(
                        "s1",
                        "main",
                        vec![
                            tab(0, "shell", vec![pane(1, "zsh")]),
                            tab(1, "agent", vec![pane(4, "claude"), pane(5, "logs")]),
                        ],
                    ),
                    session("s2", "other", vec![tab(0, "staging", vec![pane(9, "zsh")])]),
                    session("s3", "third", vec![]),
                    session("s4", "fourth", vec![]),
                    session("s5", "fifth", vec![]),
                ],
                waiting: vec![waiting("s2", 9, "reviewer")],
                recency: [("s2", 50), ("s1", 40), ("s3", 30), ("s4", 20), ("s5", 10)]
                    .map(|(id, at)| (id.to_string(), at))
                    .into(),
                servers: vec![GotoServer {
                    endpoint: "https://box:7000".to_string(),
                    host: "box".to_string(),
                    sessions: vec![session(
                        "r1",
                        "remote",
                        vec![tab(2, "deploy", vec![pane(7, "htop")])],
                    )],
                }],
                context: live(),
            }
        }

        fn build(&self, query: &str) -> Vec<Section> {
            build(
                &SwitcherInput {
                    server_label: "home",
                    sessions: &self.sessions,
                    waiting: &self.waiting,
                    recency: &self.recency,
                    servers: &self.servers,
                    now_unix_s: NOW,
                    context: &self.context,
                },
                query,
            )
        }
    }

    fn titles(sections: &[Section]) -> Vec<&str> {
        sections.iter().map(|s| s.title.as_str()).collect()
    }

    fn names(section: &Section) -> Vec<&str> {
        section.rows.iter().map(|r| r.primary.as_str()).collect()
    }

    fn section<'a>(sections: &'a [Section], title: &str) -> &'a Section {
        sections
            .iter()
            .find(|s| s.title == title)
            .unwrap_or_else(|| panic!("no {title} in {:?}", titles(sections)))
    }

    #[test]
    fn an_empty_query_runs_needs_you_recent_each_server_and_the_overview() {
        let sections = Fixture::new().build("");
        assert_eq!(
            titles(&sections),
            [NEEDS_YOU_TITLE, RECENT_TITLE, "home", "box"]
        );
        assert_eq!(names(&sections[3]), ["remote", OVERVIEW_LABEL]);
        let first = &sections[2].rows[0];
        assert_eq!(first.primary, "other");
        assert_eq!(first.secondary, "1 tab");
        assert_eq!(first.trailing.as_deref(), Some("tmux"));
        assert_eq!(
            sections[3].rows[1].activate(),
            Activation::Run(CommandId::Map)
        );
    }

    #[test]
    fn needs_you_lists_a_blocked_agent_of_any_session_with_its_age() {
        let sections = Fixture::new().build("");
        let row = &sections[0].rows[0];
        assert_eq!(row.primary, "name-s2 \u{b7} reviewer");
        assert_eq!(row.secondary, "asks y / n");
        assert_eq!(row.trailing.as_deref(), Some("home \u{b7} 2m"));
        assert_eq!(row.status, Some(AgentStatus::Blocked));
        assert_eq!(
            row.activate(),
            Activation::Navigate {
                location: "/terminal?session=s2&space=sp&tab=1&pane=9".to_string()
            }
        );
        let mut fixture = Fixture::new();
        fixture.waiting[0].state_since_unix_s = None;
        assert_eq!(
            fixture.build("")[0].rows[0].trailing.as_deref(),
            Some("home")
        );
    }

    #[test]
    fn recent_is_three_sessions_and_leaves_out_those_needing_you() {
        let sections = Fixture::new().build("");
        let recent = section(&sections, RECENT_TITLE);
        assert_eq!(
            names(recent),
            ["main \u{b7} shell", "third", "fourth"],
            "s2 is listed above"
        );
        assert_eq!(recent.rows[0].trailing.as_deref(), Some("home"));
        assert!(names(section(&sections, "home")).contains(&"other"));
    }

    #[test]
    fn with_nothing_to_list_only_the_overview_is_left() {
        let mut fixture = Fixture::new();
        fixture.sessions.clear();
        fixture.waiting.clear();
        fixture.servers.clear();
        let sections = fixture.build("");
        assert_eq!(titles(&sections), [""]);
        assert_eq!(sections[0].rows[0].target, Target::Overview);
    }

    #[test]
    fn a_query_yields_actions_places_and_settings_with_match_ranges() {
        let sections = Fixture::new().build("se");
        assert_eq!(
            titles(&sections),
            [ACTIONS_TITLE, PLACES_TITLE, SETTINGS_TITLE]
        );
        for found in &sections {
            let row = &found.rows[0];
            let matched: String = row
                .match_ranges
                .iter()
                .map(|r| &row.primary[r.clone()])
                .collect();
            assert_eq!(matched.to_lowercase(), "se", "{}", row.primary);
        }
        let places = section(&sections, PLACES_TITLE);
        let shell = places
            .rows
            .iter()
            .find(|r| r.primary == "main \u{b7} shell")
            .unwrap();
        assert_eq!(shell.secondary, "tab");
        assert_eq!(shell.trailing.as_deref(), Some("home"));
        let settings = section(&sections, SETTINGS_TITLE);
        assert!(settings.rows.iter().all(|r| r.secondary == "Settings"));

        let actions = Fixture::new().build("split right");
        let split = &section(&actions, ACTIONS_TITLE).rows[0];
        assert_eq!(split.chord, Some("Mod+D"));
        assert_eq!(split.activate(), Activation::Run(CommandId::SplitRight));
    }

    #[test]
    fn a_settings_hit_opens_its_section() {
        let sections = Fixture::new().build("behaviour");
        assert_eq!(titles(&sections), [SETTINGS_TITLE]);
        assert_eq!(
            sections[0].rows[0].activate(),
            Activation::Open {
                location: "/settings/app?section=behaviour".to_string()
            }
        );
    }

    #[test]
    fn places_reach_panes_and_agents_of_every_server() {
        let fixture = Fixture::new();
        let found = fixture.build("htop");
        assert_eq!(names(&found[0]), ["remote \u{b7} deploy \u{b7} htop"]);
        assert_eq!(
            found[0].rows[0].activate(),
            Activation::SwitchServer {
                endpoint: "https://box:7000".to_string(),
                location: "/terminal?session=r1&tab=2&pane=7".to_string()
            }
        );
        let found = fixture.build("reviewer");
        assert_eq!(names(&found[0]), ["other \u{b7} staging \u{b7} zsh"]);
    }

    #[test]
    fn sections_without_a_hit_are_omitted() {
        let sections = Fixture::new().build("deploy");
        assert_eq!(titles(&sections), [PLACES_TITLE]);
        assert!(Fixture::new().build("qqqzzz").is_empty());
    }

    #[test]
    fn disabled_commands_are_left_out() {
        let mut fixture = Fixture::new();
        fixture.context.read_only = true;
        assert!(fixture.build("split").iter().all(|s| {
            s.rows
                .iter()
                .all(|r| r.target != Target::Command(CommandId::SplitRight))
        }));
    }

    #[test]
    fn prefix_and_word_start_hits_outrank_scattered_ones() {
        let sections = Fixture::new().build("ag");
        let places = names(section(&sections, PLACES_TITLE));
        let agent = places.iter().position(|n| n.ends_with("agent")).unwrap();
        let staging = places.iter().position(|n| n.ends_with("staging")).unwrap();
        assert!(agent < staging, "{places:?}");
    }

    #[test]
    fn matching_is_case_insensitive_and_contiguous_runs_win() {
        let (run, _) = fuzzy("xxagent", "AGE").unwrap();
        let (scattered, _) = fuzzy("xxa1g1e", "age").unwrap();
        assert!(run > scattered);
        assert!(fuzzy("abc", "abd").is_none());
    }

    #[test]
    fn ranges_are_byte_ranges_on_char_boundaries() {
        let text = "caf\u{e9} \u{65e5}\u{672c} agent";
        let (_, ranges) = fuzzy(text, "\u{e9}\u{65e5}").unwrap();
        assert_eq!(ranges.len(), 2);
        for range in &ranges {
            assert!(text.is_char_boundary(range.start));
            assert!(text.is_char_boundary(range.end));
        }
        assert_eq!(&text[ranges[0].clone()], "\u{e9}");
        assert_eq!(&text[ranges[1].clone()], "\u{65e5}");

        let (_, ranges) = fuzzy(text, "\u{65e5}\u{672c}").unwrap();
        assert_eq!(ranges.len(), 1);
        assert_eq!(&text[ranges[0].clone()], "\u{65e5}\u{672c}");
    }

    #[test]
    fn selection_wraps_and_jumps_sections() {
        let sections = Fixture::new().build("");
        let last = sections.len() - 1;
        let first = Selection::first(&sections).unwrap();
        let up = first.up(&sections);
        assert_eq!(up.section, last);
        assert_eq!(up.row, sections[last].rows.len() - 1);
        assert_eq!(up.down(&sections), first);

        let only_waiting = Selection { section: 0, row: 0 };
        assert_eq!(
            only_waiting.down(&sections),
            Selection { section: 1, row: 0 }
        );
        assert_eq!(Selection { section: 1, row: 0 }.up(&sections), only_waiting);
        assert_eq!(
            first.next_section(&sections),
            Selection { section: 1, row: 0 }
        );
        assert_eq!(
            Selection {
                section: last,
                row: 1
            }
            .next_section(&sections),
            first
        );
        assert!(matches!(
            first.activate(&sections),
            Some(Activation::Navigate { .. })
        ));
        assert_eq!(Selection::first(&[]), None);
        assert_eq!(Selection::default().down(&[]), Selection::default());
    }

    #[test]
    fn every_place_activates() {
        let fixture = Fixture::new();
        let location = |query: &str| fixture.build(query)[0].rows[0].activate();
        let to = |location: &str| Activation::Navigate {
            location: location.to_string(),
        };
        assert_eq!(location("third"), to("/terminal?session=s3"));
        assert_eq!(location("staging"), to("/terminal?session=s2&tab=0"));
        assert_eq!(location("logs"), to("/terminal?session=s1&tab=1&pane=5"));
        assert_eq!(
            fixture.build("")[3].rows[0].activate(),
            Activation::SwitchServer {
                endpoint: "https://box:7000".to_string(),
                location: "/terminal?session=r1".to_string()
            }
        );
    }

    #[test]
    fn quick_replies_need_a_waiting_agent_read_write_and_an_accepting_backend() {
        let row = Fixture::new().build("").remove(0).rows.remove(0);
        let peek = row.peek(true, &[]).unwrap();
        assert_eq!(
            peek.request,
            PeekRequest {
                session: "s2".to_string(),
                pane: 9,
                change_seq: Some(9),
            }
        );
        assert_eq!(
            peek.quick_replies,
            [QuickReply::ONE, QuickReply::TWO, QuickReply::ESC]
        );
        assert!(row.peek(false, &[]).unwrap().quick_replies.is_empty());
        let refused = row.peek(true, &[SessionBackend::Herdr]).unwrap();
        assert!(refused.quick_replies.is_empty());
    }

    #[test]
    fn a_pane_row_peeks_without_replies_and_other_rows_do_not_peek() {
        let fixture = Fixture::new();
        let pane_row = &fixture.build("logs")[0].rows[0];
        let peek = pane_row.peek(true, &[]).unwrap();
        assert_eq!(peek.request.pane, 5);
        assert_eq!(peek.request.change_seq, None);
        assert!(peek.quick_replies.is_empty());
        let sections = fixture.build("");
        for found in &section(&sections, "home").rows {
            assert!(found.peek(true, &[]).is_none());
        }
    }
}
