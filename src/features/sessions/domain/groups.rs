//! Sessions grouped by multiplexer backend, the cockpit's section model.

use crate::agents::AgentSummary;

use super::entities::{Session, SessionBackend};

/// Fixed display order of the backends.
const ORDER: [SessionBackend; 4] = [
    SessionBackend::Zellij,
    SessionBackend::Herdr,
    SessionBackend::Tmux,
    SessionBackend::Rex,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendGroup {
    pub backend: SessionBackend,
    pub sessions: Vec<Session>,
    /// Sum over the live sessions; `None` when none of them reports agents.
    pub agents: Option<AgentSummary>,
}

impl BackendGroup {
    /// Herdr runs one session, so it offers no create.
    pub fn can_create(&self) -> bool {
        self.backend != SessionBackend::Herdr
    }
}

/// One group per available backend and per backend present in `sessions`, in a fixed order.
pub fn group_by_backend(sessions: &[Session], available: &[SessionBackend]) -> Vec<BackendGroup> {
    ORDER
        .iter()
        .copied()
        .filter(|backend| {
            available.contains(backend) || sessions.iter().any(|s| s.backend == *backend)
        })
        .map(|backend| {
            let sessions: Vec<Session> = sessions
                .iter()
                .filter(|s| s.backend == backend)
                .cloned()
                .collect();
            let agents = sum_agents(&sessions);
            BackendGroup {
                backend,
                sessions,
                agents,
            }
        })
        .collect()
}

fn sum_agents(sessions: &[Session]) -> Option<AgentSummary> {
    let mut sum: Option<AgentSummary> = None;
    for agents in sessions
        .iter()
        .filter(|s| s.status.is_live())
        .filter_map(|s| s.agents.as_ref())
    {
        let total = sum.get_or_insert_with(AgentSummary::default);
        total.total += agents.total;
        total.blocked += agents.blocked;
        total.done += agents.done;
        total.working += agents.working;
        total.idle += agents.idle;
        total.unknown += agents.unknown;
        for kind in &agents.kinds {
            if !total.kinds.contains(kind) {
                total.kinds.push(kind.clone());
            }
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::sessions::domain::entities::{LayoutSummary, SessionStatus, ThirdMetric};

    fn session(
        name: &str,
        backend: SessionBackend,
        status: SessionStatus,
        agents: Option<AgentSummary>,
    ) -> Session {
        Session {
            id: format!("{}:{name}", backend.label()),
            name: name.to_string(),
            status,
            backend,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: 0,
                panes: 0,
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: Vec::new(),
                space: None,
            },
            agents,
        }
    }

    fn agents(working: u32, blocked: u32, kinds: &[&str]) -> AgentSummary {
        AgentSummary {
            total: working + blocked,
            working,
            blocked,
            kinds: kinds.iter().map(|k| k.to_string()).collect(),
            ..AgentSummary::default()
        }
    }

    fn running(name: &str, backend: SessionBackend, a: Option<AgentSummary>) -> Session {
        session(name, backend, SessionStatus::Running, a)
    }

    #[test]
    fn an_available_backend_without_sessions_yields_an_empty_group() {
        let groups = group_by_backend(&[], &[SessionBackend::Tmux]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].backend, SessionBackend::Tmux);
        assert!(groups[0].sessions.is_empty());
        assert_eq!(groups[0].agents, None);
    }

    #[test]
    fn a_session_whose_backend_is_not_available_still_gets_a_group() {
        let sessions = [running("a", SessionBackend::Rex, None)];
        let groups = group_by_backend(&sessions, &[SessionBackend::Zellij]);
        let backends: Vec<_> = groups.iter().map(|g| g.backend).collect();
        assert_eq!(backends, vec![SessionBackend::Zellij, SessionBackend::Rex]);
        assert_eq!(groups[1].sessions.len(), 1);
    }

    #[test]
    fn order_is_fixed_and_sessions_keep_their_incoming_order() {
        let sessions = [
            running("t", SessionBackend::Tmux, None),
            running("z2", SessionBackend::Zellij, None),
            running("h", SessionBackend::Herdr, None),
            running("z1", SessionBackend::Zellij, None),
        ];
        let available = [SessionBackend::Rex, SessionBackend::Tmux];
        let groups = group_by_backend(&sessions, &available);
        let backends: Vec<_> = groups.iter().map(|g| g.backend).collect();
        assert_eq!(
            backends,
            vec![
                SessionBackend::Zellij,
                SessionBackend::Herdr,
                SessionBackend::Tmux,
                SessionBackend::Rex
            ]
        );
        let names: Vec<_> = groups[0].sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["z2", "z1"]);
    }

    #[test]
    fn agents_sum_by_status_with_deduplicated_kinds() {
        let sessions = [
            running("a", SessionBackend::Tmux, Some(agents(2, 1, &["claude"]))),
            running(
                "b",
                SessionBackend::Tmux,
                Some(agents(1, 0, &["claude", "codex"])),
            ),
            running("c", SessionBackend::Tmux, None),
        ];
        let sum = group_by_backend(&sessions, &[])[0]
            .agents
            .clone()
            .expect("a sum");
        assert_eq!((sum.total, sum.working, sum.blocked), (4, 3, 1));
        assert_eq!(sum.kinds, vec!["claude".to_string(), "codex".to_string()]);
    }

    #[test]
    fn agents_are_none_when_nothing_reports_them() {
        let sessions = [running("a", SessionBackend::Zellij, None)];
        assert_eq!(group_by_backend(&sessions, &[])[0].agents, None);
    }

    #[test]
    fn resurrectible_sessions_are_grouped_but_not_summed() {
        let sessions = [
            session(
                "old",
                SessionBackend::Zellij,
                SessionStatus::Resurrectible,
                Some(agents(5, 0, &["claude"])),
            ),
            running("live", SessionBackend::Zellij, None),
        ];
        let groups = group_by_backend(&sessions, &[]);
        assert_eq!(groups[0].sessions.len(), 2);
        assert_eq!(groups[0].agents, None);
    }

    #[test]
    fn only_herdr_cannot_create() {
        let groups = group_by_backend(&[], &ORDER);
        let flags: Vec<_> = groups.iter().map(BackendGroup::can_create).collect();
        assert_eq!(flags, vec![true, false, true, true]);
    }
}
