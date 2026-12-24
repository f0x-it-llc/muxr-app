//! The calm home list: one flat, ordered row per session.
//! Attached first, then running by recency, then saved; ties keep the server's order.
//! Framework-free.

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::agents::AgentSummary;

use super::entities::{Session, SessionStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeStatus {
    Running,
    Saved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeRow {
    pub id: String,
    pub name: String,
    /// Plain text; the view swaps "phone" for the device's own word.
    pub sub_line: String,
    pub status: HomeStatus,
    pub attached_here: bool,
    /// `None` for a saved session.
    pub agents: Option<AgentSummary>,
    pub has_bell: bool,
}

/// `recency` maps a session id to when this device last opened it, in milliseconds.
pub fn build_home(sessions: &[Session], recency: &HashMap<String, u64>) -> Vec<HomeRow> {
    let mut ordered: Vec<&Session> = sessions.iter().collect();
    // The sort is stable, and `None` (never opened) reverses to after every time.
    ordered.sort_by_key(|session| match session.status {
        SessionStatus::Running if session.is_current => (0, Reverse(None)),
        SessionStatus::Running => (1, Reverse(recency.get(&session.id).copied())),
        SessionStatus::Resurrectible => (2, Reverse(None)),
    });
    ordered.into_iter().map(row).collect()
}

/// `(running, saved)`.
pub fn home_counts(rows: &[HomeRow]) -> (usize, usize) {
    let running = rows
        .iter()
        .filter(|row| row.status == HomeStatus::Running)
        .count();
    (running, rows.len() - running)
}

fn row(session: &Session) -> HomeRow {
    let status = match session.status {
        SessionStatus::Running => HomeStatus::Running,
        SessionStatus::Resurrectible => HomeStatus::Saved,
    };
    HomeRow {
        id: session.id.clone(),
        name: session.name.clone(),
        sub_line: sub_line(session),
        status,
        attached_here: session.is_current,
        agents: session.agents.clone().filter(|_| session.status.is_live()),
        has_bell: session.has_bell,
    }
}

fn sub_line(session: &Session) -> String {
    let backend = session.backend.label();
    if !session.status.is_live() {
        return format!("{backend} \u{b7} saved");
    }
    let mut line = backend.to_string();
    match session.layout.tabs {
        0 => {}
        1 => line.push_str(" \u{b7} 1 tab"),
        n => line.push_str(&format!(" \u{b7} {n} tabs")),
    }
    if session.is_current {
        line.push_str(" \u{b7} open on this phone");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::sessions::domain::entities::{LayoutSummary, SessionBackend, ThirdMetric};

    fn session(id: &str, status: SessionStatus) -> Session {
        Session {
            id: id.to_string(),
            name: format!("name-{id}"),
            status,
            backend: SessionBackend::Zellij,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: 2,
                panes: 0,
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: Vec::new(),
                space: None,
            },
            agents: None,
        }
    }

    fn running(id: &str) -> Session {
        session(id, SessionStatus::Running)
    }

    fn saved(id: &str) -> Session {
        session(id, SessionStatus::Resurrectible)
    }

    fn attached(id: &str) -> Session {
        Session {
            is_current: true,
            ..running(id)
        }
    }

    fn recency(entries: &[(&str, u64)]) -> HashMap<String, u64> {
        entries
            .iter()
            .map(|(id, at)| (id.to_string(), *at))
            .collect()
    }

    fn ids(rows: &[HomeRow]) -> Vec<&str> {
        rows.iter().map(|r| r.id.as_str()).collect()
    }

    fn line(session: Session) -> String {
        build_home(&[session], &HashMap::new()).remove(0).sub_line
    }

    #[test]
    fn attached_then_recent_then_never_opened_then_saved() {
        let sessions = [
            saved("s1"),
            running("never"),
            running("old"),
            saved("s2"),
            running("new"),
            attached("here"),
        ];
        let recency = recency(&[("old", 10), ("new", 20), ("here", 1), ("s2", 99)]);
        let rows = build_home(&sessions, &recency);
        assert_eq!(ids(&rows), ["here", "new", "old", "never", "s1", "s2"]);
    }

    #[test]
    fn a_session_missing_from_recency_sorts_after_ones_present() {
        let sessions = [running("missing"), running("present")];
        let rows = build_home(&sessions, &recency(&[("present", 0)]));
        assert_eq!(ids(&rows), ["present", "missing"]);
    }

    #[test]
    fn equal_keys_keep_the_server_order() {
        let sessions = [
            running("n2"),
            running("t2"),
            running("n1"),
            running("t1"),
            saved("s2"),
            saved("s1"),
        ];
        let rows = build_home(&sessions, &recency(&[("t1", 5), ("t2", 5)]));
        assert_eq!(ids(&rows), ["t2", "t1", "n2", "n1", "s2", "s1"]);
    }

    #[test]
    fn an_empty_input_gives_an_empty_list() {
        let rows = build_home(&[], &recency(&[("gone", 1)]));
        assert!(rows.is_empty());
        assert_eq!(home_counts(&rows), (0, 0));
    }

    #[test]
    fn the_tab_wording_is_singular_or_plural() {
        let mut one = running("a");
        one.layout.tabs = 1;
        one.backend = SessionBackend::Tmux;
        assert_eq!(line(one), "tmux \u{b7} 1 tab");
        assert_eq!(line(running("b")), "zellij \u{b7} 2 tabs");
    }

    #[test]
    fn a_running_session_without_tabs_omits_the_tab_part() {
        let mut bare = running("a");
        bare.layout.tabs = 0;
        bare.backend = SessionBackend::Herdr;
        assert_eq!(line(bare.clone()), "herdr");
        bare.is_current = true;
        assert_eq!(line(bare), "herdr \u{b7} open on this phone");
    }

    #[test]
    fn the_attached_session_says_it_is_open_here() {
        assert_eq!(
            line(attached("a")),
            "zellij \u{b7} 2 tabs \u{b7} open on this phone"
        );
    }

    #[test]
    fn a_saved_session_names_only_its_backend() {
        let mut old = saved("a");
        old.backend = SessionBackend::Rex;
        assert_eq!(line(old), "rex \u{b7} saved");
    }

    #[test]
    fn a_row_carries_the_session_facts() {
        let mut live = attached("a");
        live.has_bell = true;
        live.agents = Some(AgentSummary {
            total: 1,
            ..AgentSummary::default()
        });
        let rows = build_home(std::slice::from_ref(&live), &HashMap::new());
        assert_eq!(rows[0].name, "name-a");
        assert_eq!(rows[0].status, HomeStatus::Running);
        assert!(rows[0].attached_here);
        assert!(rows[0].has_bell);
        assert_eq!(rows[0].agents, live.agents);
    }

    #[test]
    fn a_saved_row_reports_no_agents() {
        let mut old = saved("a");
        old.agents = Some(AgentSummary::default());
        let rows = build_home(&[old], &HashMap::new());
        assert_eq!(rows[0].status, HomeStatus::Saved);
        assert_eq!(rows[0].agents, None);
    }

    #[test]
    fn counts_split_running_from_saved() {
        let sessions = [running("a"), saved("b"), attached("c")];
        assert_eq!(home_counts(&build_home(&sessions, &HashMap::new())), (2, 1));
    }
}
