//! The switcher's index: agents, tabs, panes, other servers' cached tabs and commands, matched
//! against a query. Framework-free; the view layer executes the [`Activation`] a row yields.

use std::ops::Range;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::agents::AgentStatus;
use crate::features::sessions::domain::entities::SessionBackend;
use crate::routes::{
    TERMINAL_PANE_QUERY_KEY, TERMINAL_ROUTE, TERMINAL_SESSION_QUERY_KEY, TERMINAL_SPACE_QUERY_KEY,
    TERMINAL_TAB_QUERY_KEY,
};
use crate::workbench::commands::{COMMANDS, CommandContext, CommandId, command};

const PLACE_SEPARATOR: &str = " \u{203a} ";
const MAX_HINTED_TABS: usize = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitcherAgent {
    pub session_id: String,
    pub session_name: String,
    pub space: Option<String>,
    pub tab: Option<u32>,
    pub tab_name: String,
    pub pane: Option<u32>,
    pub pane_label: String,
    pub kind: String,
    pub status: AgentStatus,
    /// Time in state, already formatted.
    pub in_state: Option<String>,
    pub backend: SessionBackend,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitcherPane {
    pub id: u32,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitcherTab {
    pub index: u32,
    pub name: String,
    pub panes: Vec<SwitcherPane>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitcherSession {
    pub id: String,
    pub name: String,
    pub tabs: Vec<SwitcherTab>,
}

/// The attached session: its tabs, and which one is active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitcherAttached {
    pub session: SwitcherSession,
    pub active_tab: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitcherServer {
    pub endpoint: String,
    pub label: String,
    pub kind: String,
    /// Cached sessions; nothing is fetched for a server that is not connected.
    pub sessions: Vec<SwitcherSession>,
}

pub struct SwitcherInput<'a> {
    pub server_label: &'a str,
    pub agents: &'a [SwitcherAgent],
    pub attached: Option<&'a SwitcherAttached>,
    /// The connected server's other sessions.
    pub sessions: &'a [SwitcherSession],
    pub servers: &'a [SwitcherServer],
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
    Tab {
        session: String,
        tab: u32,
    },
    Pane {
        session: String,
        tab: u32,
        pane: u32,
    },
    ServerTab {
        endpoint: String,
        session: String,
        tab: u32,
    },
    Command(CommandId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub target: Target,
    pub primary: String,
    pub secondary: String,
    /// A `Mod+n` hint, a chord, or an agent's time in state.
    pub trailing: Option<String>,
    pub group: String,
    pub status: Option<AgentStatus>,
    pub backend: Option<SessionBackend>,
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
    Run(CommandId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeekRequest {
    pub session: String,
    pub pane: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickReply {
    Text(&'static str),
    Esc,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peek {
    pub request: PeekRequest,
    pub quick_replies: Vec<QuickReply>,
}

fn place(session: &str, tab: &str) -> String {
    format!("{session}{PLACE_SEPARATOR}{tab}")
}

fn pane_count_text(count: usize) -> String {
    match count {
        1 => "1 pane".to_string(),
        count => format!("{count} panes"),
    }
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
            Target::Tab { session, tab } => Activation::Navigate {
                location: terminal_location(session, None, Some(*tab), None),
            },
            Target::Pane { session, tab, pane } => Activation::Navigate {
                location: terminal_location(session, None, Some(*tab), Some(*pane)),
            },
            Target::ServerTab {
                endpoint,
                session,
                tab,
            } => Activation::SwitchServer {
                endpoint: endpoint.clone(),
                location: terminal_location(session, None, Some(*tab), None),
            },
            Target::Command(id) => Activation::Run(*id),
        }
    }

    /// The highlighted row's peek, for an agent or pane target. Quick replies need a blocked
    /// agent, a read-write credential and a backend that has not refused writes.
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
        let replies = matches!(self.target, Target::Agent { .. })
            && self.status == Some(AgentStatus::Blocked)
            && read_write
            && self
                .backend
                .is_none_or(|backend| !replies_refused_for.contains(&backend));
        Some(Peek {
            request: PeekRequest { session, pane },
            quick_replies: if replies {
                vec![
                    QuickReply::Text("1"),
                    QuickReply::Text("2"),
                    QuickReply::Esc,
                ]
            } else {
                Vec::new()
            },
        })
    }
}

struct Candidate {
    row: Row,
}

fn candidate(
    id: String,
    target: Target,
    primary: String,
    secondary: String,
    trailing: Option<String>,
    group: &str,
) -> Candidate {
    Candidate {
        row: Row {
            id,
            target,
            primary,
            secondary,
            trailing,
            group: group.to_string(),
            status: None,
            backend: None,
            match_ranges: Vec::new(),
        },
    }
}

/// Builds the sections for `query`. Sections without a row are omitted.
pub fn build(input: &SwitcherInput<'_>, query: &str) -> Vec<Section> {
    let query = query.trim();
    let sections = [
        (
            format!("agents on {}", input.server_label),
            agent_rows(input),
        ),
        ("tabs & panes".to_string(), tab_rows(input)),
        ("actions".to_string(), action_rows(input)),
    ];
    sections
        .into_iter()
        .filter_map(|(title, candidates)| {
            let rows = rank(candidates, query);
            (!rows.is_empty()).then_some(Section { title, rows })
        })
        .collect()
}

fn agent_rows(input: &SwitcherInput<'_>) -> Vec<Candidate> {
    let mut agents: Vec<&SwitcherAgent> = input.agents.iter().collect();
    // Stable: agents that need the user first, the source order otherwise.
    agents.sort_by_key(|agent| std::cmp::Reverse(agent.status.priority()));
    agents
        .into_iter()
        .map(|agent| {
            let mut candidate = candidate(
                format!(
                    "agent:{}:{}:{}",
                    agent.session_id,
                    agent.tab.map_or(-1, i64::from),
                    agent.pane.map_or(-1, i64::from)
                ),
                Target::Agent {
                    session: agent.session_id.clone(),
                    space: agent.space.clone(),
                    tab: agent.tab,
                    pane: agent.pane,
                },
                format!(
                    "{} \u{b7} {}",
                    agent.kind,
                    place(&agent.session_name, &agent.tab_name)
                ),
                agent.pane_label.clone(),
                agent.in_state.clone(),
                "agents",
            );
            candidate.row.status = Some(agent.status);
            candidate.row.backend = Some(agent.backend);
            candidate
        })
        .collect()
}

fn tab_candidate(session: &SwitcherSession, tab: &SwitcherTab, hint: Option<String>) -> Candidate {
    candidate(
        format!("tab:{}:{}", session.id, tab.index),
        Target::Tab {
            session: session.id.clone(),
            tab: tab.index,
        },
        place(&session.name, &tab.name),
        pane_count_text(tab.panes.len()),
        hint,
        "tabs",
    )
}

fn tab_rows(input: &SwitcherInput<'_>) -> Vec<Candidate> {
    let mut rows = Vec::new();
    if let Some(attached) = input.attached {
        let session = &attached.session;
        for (position, tab) in session.tabs.iter().enumerate() {
            let hint = (position < MAX_HINTED_TABS)
                .then(|| command(CommandId::Tab(position as u8 + 1)).and_then(|c| c.chord))
                .flatten()
                .map(str::to_string);
            rows.push(tab_candidate(session, tab, hint));
        }
        if let Some(tab) = session
            .tabs
            .iter()
            .find(|tab| Some(tab.index) == attached.active_tab)
        {
            for pane in &tab.panes {
                rows.push(candidate(
                    format!("pane:{}:{}:{}", session.id, tab.index, pane.id),
                    Target::Pane {
                        session: session.id.clone(),
                        tab: tab.index,
                        pane: pane.id,
                    },
                    pane.label.clone(),
                    place(&session.name, &tab.name),
                    None,
                    "panes",
                ));
            }
        }
    }
    let attached_id = input.attached.map(|attached| attached.session.id.as_str());
    for session in input
        .sessions
        .iter()
        .filter(|session| Some(session.id.as_str()) != attached_id)
    {
        for tab in &session.tabs {
            rows.push(tab_candidate(session, tab, None));
        }
    }
    for server in input.servers {
        for session in &server.sessions {
            for tab in &session.tabs {
                rows.push(candidate(
                    format!("server:{}:{}:{}", server.endpoint, session.id, tab.index),
                    Target::ServerTab {
                        endpoint: server.endpoint.clone(),
                        session: session.id.clone(),
                        tab: tab.index,
                    },
                    place(&session.name, &tab.name),
                    format!("{} \u{b7} switches server", server.label),
                    None,
                    &server.kind,
                ));
            }
        }
    }
    rows
}

fn action_rows(input: &SwitcherInput<'_>) -> Vec<Candidate> {
    COMMANDS
        .iter()
        .filter(|command| (command.enabled)(input.context))
        .map(|command| {
            candidate(
                format!("cmd:{:?}", command.id),
                Target::Command(command.id),
                command.label.to_string(),
                command.group.name().to_string(),
                command.chord.map(str::to_string),
                command.group.name(),
            )
        })
        .collect()
}

/// An empty query keeps every candidate in order; otherwise only hits, best first (ties keep
/// their order).
fn rank(candidates: Vec<Candidate>, query: &str) -> Vec<Row> {
    if query.is_empty() {
        return candidates.into_iter().map(|c| c.row).collect();
    }
    let mut hits: Vec<(i32, Row)> = candidates
        .into_iter()
        .filter_map(|mut candidate| {
            if let Some((score, ranges)) = fuzzy(&candidate.row.primary, query) {
                candidate.row.match_ranges = ranges;
                return Some((score, candidate.row));
            }
            // A hit in the secondary text keeps the row, below every primary hit.
            fuzzy(&candidate.row.secondary, query).map(|(score, _)| (score - 1_000, candidate.row))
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
    use crate::workbench::mode::StageMode;

    fn pane(id: u32, label: &str) -> SwitcherPane {
        SwitcherPane {
            id,
            label: label.to_string(),
        }
    }

    fn tab(index: u32, name: &str, panes: Vec<SwitcherPane>) -> SwitcherTab {
        SwitcherTab {
            index,
            name: name.to_string(),
            panes,
        }
    }

    fn session(id: &str, name: &str, tabs: Vec<SwitcherTab>) -> SwitcherSession {
        SwitcherSession {
            id: id.to_string(),
            name: name.to_string(),
            tabs,
        }
    }

    fn agent(status: AgentStatus, backend: SessionBackend, pane: Option<u32>) -> SwitcherAgent {
        SwitcherAgent {
            session_id: "s1".to_string(),
            session_name: "main".to_string(),
            space: Some("sp".to_string()),
            tab: Some(1),
            tab_name: "build".to_string(),
            pane,
            pane_label: "claude".to_string(),
            kind: "claude".to_string(),
            status,
            in_state: Some("2m".to_string()),
            backend,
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
        agents: Vec<SwitcherAgent>,
        attached: SwitcherAttached,
        sessions: Vec<SwitcherSession>,
        servers: Vec<SwitcherServer>,
        context: CommandContext,
    }

    impl Fixture {
        fn new() -> Fixture {
            Fixture {
                agents: vec![
                    agent(AgentStatus::Working, SessionBackend::Herdr, Some(4)),
                    {
                        let mut blocked =
                            agent(AgentStatus::Blocked, SessionBackend::Herdr, Some(5));
                        blocked.kind = "codex".to_string();
                        blocked
                    },
                ],
                attached: SwitcherAttached {
                    session: session(
                        "s1",
                        "main",
                        vec![
                            tab(0, "shell", vec![pane(1, "zsh")]),
                            tab(1, "agent", vec![pane(4, "claude"), pane(5, "logs")]),
                        ],
                    ),
                    active_tab: Some(1),
                },
                sessions: vec![session(
                    "s2",
                    "other",
                    vec![tab(0, "staging", vec![pane(9, "zsh")])],
                )],
                servers: vec![SwitcherServer {
                    endpoint: "https://box:7000".to_string(),
                    label: "box".to_string(),
                    kind: "zellij".to_string(),
                    sessions: vec![session("r1", "remote", vec![tab(2, "deploy", vec![])])],
                }],
                context: live(),
            }
        }

        fn build(&self, query: &str) -> Vec<Section> {
            build(
                &SwitcherInput {
                    server_label: "home",
                    agents: &self.agents,
                    attached: Some(&self.attached),
                    sessions: &self.sessions,
                    servers: &self.servers,
                    context: &self.context,
                },
                query,
            )
        }
    }

    #[test]
    fn an_empty_query_lists_every_section_in_order() {
        let sections = Fixture::new().build("");
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["agents on home", "tabs & panes", "actions"]);
        // The blocked agent leads.
        assert_eq!(sections[0].rows[0].status, Some(AgentStatus::Blocked));
        assert_eq!(
            sections[0].rows[0].primary,
            "codex \u{b7} main \u{203a} build"
        );
        let tabs: Vec<(&str, Option<&str>)> = sections[1]
            .rows
            .iter()
            .map(|r| (r.primary.as_str(), r.trailing.as_deref()))
            .collect();
        assert_eq!(
            tabs,
            [
                ("main \u{203a} shell", Some("Mod+1")),
                ("main \u{203a} agent", Some("Mod+2")),
                ("claude", None),
                ("logs", None),
                ("other \u{203a} staging", None),
                ("remote \u{203a} deploy", None),
            ]
        );
        assert_eq!(sections[1].rows[1].secondary, "2 panes");
        assert_eq!(sections[1].rows[5].secondary, "box \u{b7} switches server");
        let focus = sections[2]
            .rows
            .iter()
            .find(|r| r.target == Target::Command(CommandId::Focus))
            .unwrap();
        assert_eq!(focus.trailing.as_deref(), Some("Mod+|"));
    }

    #[test]
    fn disabled_commands_are_left_out() {
        let mut fixture = Fixture::new();
        fixture.context.read_only = true;
        let sections = fixture.build("");
        assert!(
            !sections[2]
                .rows
                .iter()
                .any(|r| r.target == Target::Command(CommandId::SplitRight))
        );
    }

    #[test]
    fn prefix_and_word_start_hits_outrank_scattered_ones() {
        let fixture = Fixture::new();
        let sections = fixture.build("ag");
        let tabs = sections.iter().find(|s| s.title == "tabs & panes").unwrap();
        let names: Vec<&str> = tabs.rows.iter().map(|r| r.primary.as_str()).collect();
        let agent = names.iter().position(|n| n.ends_with("agent")).unwrap();
        let staging = names.iter().position(|n| n.ends_with("staging")).unwrap();
        assert!(agent < staging, "{names:?}");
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
    fn sections_without_a_hit_are_omitted() {
        let sections = Fixture::new().build("deploy");
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, "tabs & panes");
        assert_eq!(sections[0].rows[0].primary, "remote \u{203a} deploy");
        assert!(Fixture::new().build("qqqzzz").is_empty());
    }

    #[test]
    fn selection_wraps_and_jumps_sections() {
        let sections = Fixture::new().build("");
        let first = Selection::first(&sections).unwrap();
        let up = first.up(&sections);
        assert_eq!(up.section, 2);
        assert_eq!(up.row, sections[2].rows.len() - 1);
        assert_eq!(up.down(&sections), first);

        let last_agent = Selection { section: 0, row: 1 };
        assert_eq!(last_agent.down(&sections), Selection { section: 1, row: 0 });
        assert_eq!(Selection { section: 1, row: 0 }.up(&sections), last_agent);

        assert_eq!(
            first.next_section(&sections),
            Selection { section: 1, row: 0 }
        );
        assert_eq!(
            Selection { section: 2, row: 3 }.next_section(&sections),
            first
        );
        assert_eq!(Selection::first(&[]), None);
        assert_eq!(Selection::default().down(&[]), Selection::default());
    }

    #[test]
    fn every_target_kind_activates() {
        let sections = Fixture::new().build("");
        let find = |pred: &dyn Fn(&Target) -> bool| {
            sections
                .iter()
                .flat_map(|s| &s.rows)
                .find(|r| pred(&r.target))
                .unwrap()
                .activate()
        };
        assert_eq!(
            find(&|t| matches!(t, Target::Agent { pane: Some(5), .. })),
            Activation::Navigate {
                location: "/terminal?session=s1&space=sp&tab=1&pane=5".to_string()
            }
        );
        assert_eq!(
            find(&|t| matches!(t, Target::Tab { session, .. } if session == "s2")),
            Activation::Navigate {
                location: "/terminal?session=s2&tab=0".to_string()
            }
        );
        assert_eq!(
            find(&|t| matches!(t, Target::Pane { .. })),
            Activation::Navigate {
                location: "/terminal?session=s1&tab=1&pane=4".to_string()
            }
        );
        assert_eq!(
            find(&|t| matches!(t, Target::ServerTab { .. })),
            Activation::SwitchServer {
                endpoint: "https://box:7000".to_string(),
                location: "/terminal?session=r1&tab=2".to_string()
            }
        );
        assert_eq!(
            find(&|t| matches!(t, Target::Command(CommandId::Map))),
            Activation::Run(CommandId::Map)
        );
        let selected = Selection { section: 0, row: 0 };
        assert!(matches!(
            selected.activate(&sections),
            Some(Activation::Navigate { .. })
        ));
    }

    fn peek_of(agent: SwitcherAgent, read_write: bool, refused: &[SessionBackend]) -> Option<Peek> {
        let mut fixture = Fixture::new();
        fixture.agents = vec![agent];
        fixture
            .build("")
            .remove(0)
            .rows
            .remove(0)
            .peek(read_write, refused)
    }

    #[test]
    fn quick_replies_need_a_blocked_agent_read_write_and_an_accepting_backend() {
        let blocked = agent(AgentStatus::Blocked, SessionBackend::Herdr, Some(5));
        let peek = peek_of(blocked.clone(), true, &[]).unwrap();
        assert_eq!(
            peek.request,
            PeekRequest {
                session: "s1".to_string(),
                pane: 5
            }
        );
        assert_eq!(
            peek.quick_replies,
            [
                QuickReply::Text("1"),
                QuickReply::Text("2"),
                QuickReply::Esc
            ]
        );
        assert!(
            peek_of(blocked.clone(), false, &[])
                .unwrap()
                .quick_replies
                .is_empty()
        );
        assert!(
            peek_of(blocked.clone(), true, &[SessionBackend::Herdr])
                .unwrap()
                .quick_replies
                .is_empty()
        );
        assert!(
            !peek_of(blocked, true, &[SessionBackend::Tmux])
                .unwrap()
                .quick_replies
                .is_empty()
        );
        let working = agent(AgentStatus::Working, SessionBackend::Herdr, Some(5));
        assert!(
            peek_of(working, true, &[])
                .unwrap()
                .quick_replies
                .is_empty()
        );
        let paneless = agent(AgentStatus::Blocked, SessionBackend::Herdr, None);
        assert!(peek_of(paneless, true, &[]).is_none());
    }

    #[test]
    fn a_pane_row_peeks_without_replies_and_a_command_does_not_peek() {
        let sections = Fixture::new().build("");
        let pane_row = sections[1]
            .rows
            .iter()
            .find(|r| matches!(r.target, Target::Pane { .. }))
            .unwrap();
        let peek = pane_row.peek(true, &[]).unwrap();
        assert_eq!(peek.request.pane, 4);
        assert!(peek.quick_replies.is_empty());
        assert!(sections[2].rows[0].peek(true, &[]).is_none());
    }
}
