//! The phone's Go to index: what waits, what was opened last, then each server's sessions,
//! filtered by a query. Framework-free.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;

use crate::features::attention::domain::entities::WaitingAgent;

use super::entities::{Session, TabSummary};
use super::home::{HomeRow, build_home};

pub const NEEDS_YOU_TITLE: &str = "NEEDS YOU";
pub const RECENT_TITLE: &str = "RECENT";
const RECENT_LIMIT: usize = 3;
const SAVED: &str = "saved";

/// The server on screen: `rows` is its home list, in home order.
pub struct Connected<'a> {
    pub host: &'a str,
    pub sessions: &'a [Session],
    pub rows: &'a [HomeRow],
}

/// Another saved server, as last seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GotoServer {
    pub endpoint: String,
    pub host: String,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Waiting { key: String },
    Attach { session: String },
    Switch { endpoint: String, session: String },
}

/// A piece of text and the byte ranges of it the query matched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub matches: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub target: Target,
    pub title: Line,
    pub sub: Line,
    pub trailing: Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    NeedsYou,
    Recent,
    Server,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub kind: SectionKind,
    pub title: Line,
    pub rows: Vec<Row>,
}

/// The byte ranges of every case-insensitive occurrence of `query` in `text`.
pub fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = query.chars().map(fold).collect();
    let chars: Vec<(usize, char)> = text.char_indices().map(|(at, c)| (at, fold(c))).collect();
    let mut found = Vec::new();
    let mut at = 0;
    while !needle.is_empty() && at + needle.len() <= chars.len() {
        let end = at + needle.len();
        if chars[at..end]
            .iter()
            .map(|(_, c)| *c)
            .eq(needle.iter().copied())
        {
            let stop = chars.get(end).map_or(text.len(), |(byte, _)| *byte);
            found.push(chars[at].0..stop);
            at = end;
        } else {
            at += 1;
        }
    }
    found
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// One row before the query: `hidden` are the searchable names its lines may not print.
struct Candidate<'a> {
    target: Target,
    name: &'a str,
    hidden: Vec<&'a str>,
    pane_titles: Vec<&'a str>,
    host: &'a str,
    title: String,
    sub: String,
    trailing: String,
}

impl Candidate<'_> {
    fn row(self, query: &str) -> Option<Row> {
        let hit = |text: &str| !match_ranges(text, query).is_empty();
        let pane_title = self.pane_titles.iter().copied().find(|text| hit(text));
        let kept = query.is_empty()
            || hit(self.name)
            || hit(self.host)
            || self.hidden.iter().any(|text| hit(text))
            || pane_title.is_some()
            || [&self.title, &self.sub, &self.trailing]
                .into_iter()
                .any(|text| hit(text));
        if !kept {
            return None;
        }
        // A hit neither line prints takes the sub line, so the row says why it is there.
        // A pane often carries the host's name, which the row's server already explains.
        let unprinted = self
            .hidden
            .iter()
            .copied()
            .find(|text| hit(text))
            .or_else(|| pane_title.filter(|_| !hit(self.host)));
        let sub = match unprinted {
            Some(name) if !hit(&self.title) && !hit(&self.sub) => name.to_string(),
            _ => self.sub,
        };
        let trailing_matches = if self.trailing == self.host {
            match_ranges(&self.trailing, query)
        } else {
            Vec::new()
        };
        Some(Row {
            target: self.target,
            title: line(self.title, query),
            sub: line(sub, query),
            trailing: Line {
                text: self.trailing,
                matches: trailing_matches,
            },
        })
    }
}

fn line(text: String, query: &str) -> Line {
    let matches = match_ranges(&text, query);
    Line { text, matches }
}

/// The sections for `query`; one without a row is left out.
pub fn build_goto(
    query: &str,
    attention_items: &[WaitingAgent],
    connected: &Connected<'_>,
    recency: &HashMap<String, u64>,
    other_servers: &[GotoServer],
) -> Vec<Section> {
    let query = query.trim();
    let mut sections = Vec::new();
    let mut push = |kind, title: &str, candidates: Vec<Candidate<'_>>| {
        let rows: Vec<Row> = candidates
            .into_iter()
            .filter_map(|candidate| candidate.row(query))
            .collect();
        if !rows.is_empty() {
            sections.push(Section {
                kind,
                title: line(title.to_string(), query),
                rows,
            });
        }
    };
    let waiting = attention_items
        .iter()
        .map(|item| waiting_candidate(item, connected.host))
        .collect();
    push(SectionKind::NeedsYou, NEEDS_YOU_TITLE, waiting);
    let recent = recent(attention_items, connected, recency);
    push(SectionKind::Recent, RECENT_TITLE, recent);
    let live = connected
        .rows
        .iter()
        .filter_map(|row| connected.sessions.iter().find(|s| s.id == row.id))
        .map(|session| {
            let target = Target::Attach {
                session: session.id.clone(),
            };
            session_candidate(session, target, connected.host, attention_items)
        })
        .collect();
    push(SectionKind::Server, connected.host, live);
    for server in other_servers {
        let candidates = build_home(&server.sessions, &HashMap::new())
            .iter()
            .filter_map(|row| server.sessions.iter().find(|s| s.id == row.id))
            .map(|session| {
                let target = Target::Switch {
                    endpoint: server.endpoint.clone(),
                    session: session.id.clone(),
                };
                session_candidate(session, target, &server.host, &[])
            })
            .collect();
        push(SectionKind::Server, &server.host, candidates);
    }
    sections
}

fn waiting_candidate<'a>(item: &'a WaitingAgent, host: &'a str) -> Candidate<'a> {
    let agent = item.agent_name.as_deref().unwrap_or(&item.kind);
    Candidate {
        target: Target::Waiting {
            key: item.key.clone(),
        },
        name: &item.session_name,
        hidden: vec![&item.tab_name, agent, &item.kind],
        pane_titles: Vec::new(),
        host,
        title: item.title(),
        sub: item.ask(),
        trailing: item.backend.label().to_string(),
    }
}

/// The running sessions this device opened last, the waiting ones left to their own section.
fn recent<'a>(
    attention_items: &'a [WaitingAgent],
    connected: &Connected<'a>,
    recency: &HashMap<String, u64>,
) -> Vec<Candidate<'a>> {
    let mut opened: Vec<(u64, &'a Session)> = connected
        .sessions
        .iter()
        .filter(|session| session.status.is_live())
        .filter(|session| !attention_items.iter().any(|w| w.session_id == session.id))
        .filter_map(|session| recency.get(&session.id).map(|at| (*at, session)))
        .collect();
    opened.sort_by_key(|(at, _)| Reverse(*at));
    opened
        .into_iter()
        .take(RECENT_LIMIT)
        .map(|(_, session)| {
            let target = Target::Attach {
                session: session.id.clone(),
            };
            let mut candidate = session_candidate(session, target, connected.host, attention_items);
            let tab = session.layout.focused_tab();
            if let Some(tab) = tab.filter(|tab| !tab.name.is_empty()) {
                candidate.title = format!("{} \u{b7} {}", session.name, tab.name);
            }
            candidate.sub = tab
                .and_then(focused_pane_title)
                .map_or_else(|| candidate.sub.clone(), str::to_string);
            candidate.trailing = connected.host.to_string();
            candidate
        })
        .collect()
}

fn focused_pane_title(tab: &TabSummary) -> Option<&str> {
    tab.panes
        .iter()
        .find(|pane| pane.focused && !pane.title.is_empty())
        .map(|pane| pane.title.as_str())
}

fn session_candidate<'a>(
    session: &'a Session,
    target: Target,
    host: &'a str,
    waiting: &'a [WaitingAgent],
) -> Candidate<'a> {
    let tabs = session
        .layout
        .tabs_detail
        .iter()
        .map(|tab| tab.name.as_str());
    let kinds = session
        .agents
        .iter()
        .filter(|_| session.status.is_live())
        .flat_map(|agents| agents.kinds.iter().map(String::as_str));
    let named = waiting
        .iter()
        .filter(|item| item.session_id == session.id)
        .filter_map(|item| item.agent_name.as_deref());
    Candidate {
        target,
        name: &session.name,
        hidden: tabs.chain(kinds).chain(named).collect(),
        pane_titles: session
            .layout
            .tabs_detail
            .iter()
            .flat_map(|tab| tab.panes.iter().map(|pane| pane.title.as_str()))
            .collect(),
        host,
        title: session.name.clone(),
        sub: tabs_line(session),
        trailing: session.backend.label().to_string(),
    }
}

fn tabs_line(session: &Session) -> String {
    match session.layout.tabs {
        _ if !session.status.is_live() => SAVED.to_string(),
        0 => String::new(),
        1 => "1 tab".to_string(),
        n => format!("{n} tabs"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentSummary;
    use crate::features::attention::domain::entities::PanePreview;
    use crate::features::sessions::domain::entities::{
        LayoutSummary, PaneSummary, SessionBackend, SessionStatus, ThirdMetric,
    };

    fn ranges(one: Range<usize>) -> Vec<Range<usize>> {
        std::iter::once(one).collect()
    }

    fn session(id: &str, name: &str) -> Session {
        Session {
            id: id.to_string(),
            name: name.to_string(),
            status: SessionStatus::Running,
            backend: SessionBackend::Tmux,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: 1,
                panes: 1,
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: vec![TabSummary {
                    index: 0,
                    name: format!("tab-{id}"),
                    focused: true,
                    has_bell: false,
                    panes: Vec::new(),
                }],
                space: None,
            },
            agents: None,
        }
    }

    fn with_panes(mut session: Session, titles: &[&str]) -> Session {
        session.layout.tabs_detail[0].panes = (0..)
            .zip(titles)
            .map(|(id, title)| PaneSummary {
                id,
                title: title.to_string(),
                cwd: None,
                focused: id == 0,
                floating: false,
                exited: false,
                rect: None,
            })
            .collect();
        session
    }

    fn waiting(session: &str, agent: &str) -> WaitingAgent {
        WaitingAgent {
            key: format!("{session}-key"),
            session_id: session.to_string(),
            session_name: format!("name-{session}"),
            backend: SessionBackend::Herdr,
            space_id: None,
            tab: Some(0),
            tab_name: "review".to_string(),
            pane_id: 1,
            kind: "claude".to_string(),
            agent_name: Some(agent.to_string()),
            summary: None,
            change_seq: 1,
            state_since_unix_s: None,
            preview: PanePreview::Unsupported,
            replies: Vec::new(),
        }
    }

    fn other(sessions: Vec<Session>) -> Vec<GotoServer> {
        vec![GotoServer {
            endpoint: "studio.lan:7777".to_string(),
            host: "studio.lan".to_string(),
            sessions,
        }]
    }

    fn build(
        query: &str,
        items: &[WaitingAgent],
        sessions: &[Session],
        opened: &[(&str, u64)],
        others: &[GotoServer],
    ) -> Vec<Section> {
        let rows = build_home(sessions, &HashMap::new());
        let connected = Connected {
            host: "devbox.lan",
            sessions,
            rows: &rows,
        };
        let recency = opened
            .iter()
            .map(|(id, at)| (id.to_string(), *at))
            .collect();
        build_goto(query, items, &connected, &recency, others)
    }

    fn titles(sections: &[Section]) -> Vec<&str> {
        sections.iter().map(|s| s.title.text.as_str()).collect()
    }

    fn row_titles(section: &Section) -> Vec<&str> {
        section.rows.iter().map(|r| r.title.text.as_str()).collect()
    }

    #[test]
    fn the_sections_run_needs_you_recent_then_each_server() {
        let sessions = [session("a", "alpha"), session("b", "beta")];
        let others = other(vec![session("c", "api")]);
        let sections = build(
            "",
            &[waiting("a", "reviewer")],
            &sessions,
            &[("b", 1)],
            &others,
        );
        assert_eq!(
            titles(&sections),
            [NEEDS_YOU_TITLE, RECENT_TITLE, "devbox.lan", "studio.lan"]
        );
        assert_eq!(row_titles(&sections[2]), ["alpha", "beta"]);
        assert_eq!(
            sections[3].rows[0].target,
            Target::Switch {
                endpoint: "studio.lan:7777".to_string(),
                session: "c".to_string()
            }
        );
    }

    #[test]
    fn recent_is_the_last_three_opened_and_never_a_waiting_or_saved_session() {
        let mut sessions: Vec<Session> = ["w", "a", "b", "c", "d", "s", "n"]
            .map(|id| session(id, id))
            .to_vec();
        sessions[5].status = SessionStatus::Resurrectible;
        let opened = [("w", 99), ("s", 98), ("a", 1), ("b", 4), ("c", 3), ("d", 2)];
        let sections = build("", &[waiting("w", "x")], &sessions, &opened, &[]);
        assert_eq!(
            row_titles(&sections[1]),
            ["b \u{b7} tab-b", "c \u{b7} tab-c", "d \u{b7} tab-d"]
        );
        assert_eq!(sections[1].rows[0].trailing.text, "devbox.lan");
    }

    #[test]
    fn a_query_matches_the_session_tab_agent_and_host() {
        let mut with_agent = session("b", "beta");
        with_agent.agents = Some(AgentSummary {
            total: 1,
            kinds: vec!["codex".to_string()],
            ..AgentSummary::default()
        });
        let sessions = [session("a", "alpha"), with_agent];
        let others = other(vec![session("c", "api")]);
        let find = |query| build(query, &[], &sessions, &[], &others);
        assert_eq!(row_titles(&find("ALPH")[0]), ["alpha"]);
        let by_tab = find("tab-b");
        assert_eq!(row_titles(&by_tab[0]), ["beta"]);
        assert_eq!(by_tab[0].rows[0].sub.text, "tab-b");
        assert_eq!(row_titles(&find("codex")[0]), ["beta"]);
        let by_host = find("studio");
        assert_eq!(titles(&by_host), ["studio.lan"]);
        assert_eq!(by_host[0].title.matches, ranges(0..6));
        let by_named = build("revie", &[waiting("a", "reviewer")], &sessions, &[], &[]);
        assert_eq!(titles(&by_named), [NEEDS_YOU_TITLE, "devbox.lan"]);
    }

    #[test]
    fn a_section_the_query_empties_is_dropped() {
        let sessions = [session("a", "alpha")];
        let others = other(vec![session("c", "api")]);
        let sections = build("api", &[], &sessions, &[("a", 1)], &others);
        assert_eq!(titles(&sections), ["studio.lan"]);
        assert!(build("nothing", &[], &sessions, &[("a", 1)], &others).is_empty());
    }

    #[test]
    fn match_ranges_are_byte_ranges_on_character_boundaries() {
        assert_eq!(match_ranges("Überwachung über", "über"), [0..5, 13..18]);
        assert_eq!(match_ranges("日本語ログ", "ログ"), ranges(9..15));
        assert_eq!(match_ranges("aaa", "aa"), ranges(0..2));
        assert!(match_ranges("alpha", "").is_empty());
        let sections = build("ß", &[], &[session("a", "groß")], &[], &[]);
        assert_eq!(sections[0].rows[0].title.matches, ranges(3..5));
    }

    #[test]
    fn a_pane_title_keeps_its_session_in_every_section_it_appears_in() {
        let sessions = [
            with_panes(session("a", "alpha"), &["htop", "cargo watch"]),
            session("b", "beta"),
        ];
        let others = other(vec![
            with_panes(session("c", "api"), &["cargo watch"]),
            session("d", "web"),
        ]);
        let sections = build("Cargo Watch", &[], &sessions, &[("a", 1)], &others);
        assert_eq!(
            titles(&sections),
            [RECENT_TITLE, "devbox.lan", "studio.lan"]
        );
        assert_eq!(row_titles(&sections[0]), ["alpha \u{b7} tab-a"]);
        assert_eq!(row_titles(&sections[1]), ["alpha"]);
        assert_eq!(row_titles(&sections[2]), ["api"]);
        for section in &sections {
            assert_eq!(section.rows[0].sub.text, "cargo watch");
            assert_eq!(section.rows[0].sub.matches, ranges(0..11));
        }
    }

    #[test]
    fn the_text_printed_on_a_row_never_filters_it_out() {
        let sessions = [
            with_panes(session("a", "alpha"), &["nvim notes"]),
            session("b", "beta"),
        ];
        let find = |query| build(query, &[], &sessions, &[("a", 2), ("b", 1)], &[]);
        let by_pane = find("nvim notes");
        assert_eq!(by_pane[0].title.text, RECENT_TITLE);
        assert_eq!(by_pane[0].rows[0].sub.text, "nvim notes");
        let by_count = find("1 tab");
        assert_eq!(row_titles(&by_count[0]), ["beta \u{b7} tab-b"]);
        assert_eq!(row_titles(&by_count[1]), ["alpha", "beta"]);
        let by_joined = find("beta \u{b7} tab");
        assert_eq!(row_titles(&by_joined[0]), ["beta \u{b7} tab-b"]);
        let by_word = find("tmux");
        assert_eq!(row_titles(&by_word[0]), ["alpha", "beta"]);
    }

    #[test]
    fn a_multi_byte_pane_title_matches_on_character_boundaries() {
        let sessions = [with_panes(session("a", "alpha"), &["\u{dc}ber 日本語"])];
        let sections = build("日本", &[], &sessions, &[], &[]);
        assert_eq!(sections[0].rows[0].sub.text, "\u{dc}ber 日本語");
        assert_eq!(sections[0].rows[0].sub.matches, ranges(6..12));
        let folded = build("\u{fc}ber", &[], &sessions, &[], &[]);
        assert_eq!(folded[0].rows[0].sub.matches, ranges(0..5));
    }

    #[test]
    fn a_host_query_keeps_the_sub_line_over_a_pane_title_naming_the_host() {
        let sessions = [with_panes(session("a", "alpha"), &["zsh", "ed@devbox.lan"])];
        let by_host = build("devbox", &[], &sessions, &[], &[]);
        assert_eq!(by_host[0].rows[0].sub.text, "1 tab");
        let by_pane = build("ed@devbox", &[], &sessions, &[], &[]);
        assert_eq!(by_pane[0].rows[0].sub.text, "ed@devbox.lan");
    }
}
