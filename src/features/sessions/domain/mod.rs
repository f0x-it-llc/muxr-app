pub mod entities;
pub mod goto;
pub mod home;
pub mod repositories;
pub mod use_cases;

use entities::{Session, SessionBackend};

/// Fixed display order of the backends.
const BACKEND_ORDER: [SessionBackend; 4] = [
    SessionBackend::Zellij,
    SessionBackend::Herdr,
    SessionBackend::Tmux,
    SessionBackend::Rex,
];

/// Every available backend and every backend present in `sessions`, in display order.
pub fn served_backends(sessions: &[Session], available: &[SessionBackend]) -> Vec<SessionBackend> {
    BACKEND_ORDER
        .into_iter()
        .filter(|backend| {
            available.contains(backend) || sessions.iter().any(|s| s.backend == *backend)
        })
        .collect()
}

/// Herdr runs one session, so it offers no create.
pub fn can_create(backend: SessionBackend) -> bool {
    backend != SessionBackend::Herdr
}

#[cfg(test)]
mod tests {
    use super::*;
    use entities::{LayoutSummary, SessionStatus, ThirdMetric};

    fn running(backend: SessionBackend) -> Session {
        Session {
            id: backend.label().to_string(),
            name: backend.label().to_string(),
            status: SessionStatus::Running,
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
            agents: None,
        }
    }

    #[test]
    fn an_available_backend_without_sessions_is_served() {
        assert_eq!(
            served_backends(&[], &[SessionBackend::Tmux]),
            vec![SessionBackend::Tmux]
        );
    }

    #[test]
    fn a_session_whose_backend_is_not_available_still_lists_it() {
        assert_eq!(
            served_backends(&[running(SessionBackend::Rex)], &[SessionBackend::Zellij]),
            vec![SessionBackend::Zellij, SessionBackend::Rex]
        );
    }

    #[test]
    fn the_order_is_fixed_whatever_order_the_server_reports() {
        let sessions = [
            running(SessionBackend::Tmux),
            running(SessionBackend::Herdr),
            running(SessionBackend::Zellij),
        ];
        let available = [SessionBackend::Rex, SessionBackend::Tmux];
        assert_eq!(served_backends(&sessions, &available), BACKEND_ORDER);
    }

    #[test]
    fn only_herdr_cannot_create() {
        assert_eq!(BACKEND_ORDER.map(can_create), [true, false, true, true]);
    }
}
