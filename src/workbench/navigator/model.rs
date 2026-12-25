//! The framework-free summary the frame's source keeps beside the poll: live agent counts, the
//! vitals rule and the trust posture's wording.

use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::{ServerInfo, TrustMode};
use crate::features::sessions::domain::entities::{Session, SessionAgent};
pub use crate::features::terminal::domain::entities::{AttachedTab, AttachedView};

/// What the source keeps of an agent: where it sits and how it is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavAgent {
    pub session_id: String,
    pub tab_position: Option<u32>,
    pub tab_name: String,
    pub status: AgentStatus,
}

impl NavAgent {
    pub fn from_session_agent(session_id: &str, agent: &SessionAgent) -> NavAgent {
        NavAgent {
            session_id: session_id.to_string(),
            tab_position: agent.tab_position,
            tab_name: agent.tab_name.clone(),
            status: agent.status,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VitalsReading {
    pub cpu_percent: f32,
    pub memory_percent: f32,
    pub disk_percent: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NavVitals {
    Entitled(Option<VitalsReading>),
    Teaser,
    Unavailable,
}

impl NavVitals {
    /// The sessions vitals row's rule: hidden while the entitlement is undecided or the teaser was
    /// dismissed.
    pub fn decide(
        available: bool,
        entitled: bool,
        deciding: bool,
        dismissed: bool,
        reading: Option<VitalsReading>,
    ) -> NavVitals {
        if !available {
            NavVitals::Unavailable
        } else if entitled {
            NavVitals::Entitled(reading)
        } else if deciding || dismissed {
            NavVitals::Unavailable
        } else {
            NavVitals::Teaser
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavHeader {
    /// The live sessions' agents summed, `None` when none reports any.
    pub agents: Option<AgentSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigatorModel {
    pub header: NavHeader,
}

impl NavigatorModel {
    pub fn build(
        sessions: &[Session],
        _agents: &[NavAgent],
        _attached: Option<&AttachedView>,
        _server: &ServerInfo,
        _vitals: NavVitals,
        _filter: &str,
    ) -> NavigatorModel {
        let live: Vec<&AgentSummary> = sessions
            .iter()
            .filter(|session| session.status.is_live())
            .filter_map(|session| session.agents.as_ref())
            .collect();
        NavigatorModel {
            header: NavHeader {
                agents: (!live.is_empty()).then(|| summed(&live)),
            },
        }
    }
}

pub fn posture_text(mode: TrustMode) -> &'static str {
    match mode {
        TrustMode::System => "tls",
        TrustMode::Pinned => "pinned",
        TrustMode::NoVerification => "insecure",
    }
}

fn summed(summaries: &[&AgentSummary]) -> AgentSummary {
    let mut sum = AgentSummary::default();
    for agents in summaries {
        sum.total += agents.total;
        sum.blocked += agents.blocked;
        sum.done += agents.done;
        sum.working += agents.working;
        sum.idle += agents.idle;
        sum.unknown += agents.unknown;
        for kind in &agents.kinds {
            if !sum.kinds.contains(kind) {
                sum.kinds.push(kind.clone());
            }
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_posture_reads_how_the_server_is_trusted() {
        assert_eq!(posture_text(TrustMode::System), "tls");
        assert_eq!(posture_text(TrustMode::Pinned), "pinned");
        assert_eq!(posture_text(TrustMode::NoVerification), "insecure");
    }

    #[test]
    fn the_vitals_decision_mirrors_the_sessions_row() {
        let r = None;
        assert_eq!(
            NavVitals::decide(false, true, false, false, r),
            NavVitals::Unavailable
        );
        assert_eq!(
            NavVitals::decide(true, true, false, true, r),
            NavVitals::Entitled(None)
        );
        assert_eq!(
            NavVitals::decide(true, false, false, false, r),
            NavVitals::Teaser
        );
        assert_eq!(
            NavVitals::decide(true, false, true, false, r),
            NavVitals::Unavailable
        );
        assert_eq!(
            NavVitals::decide(true, false, false, true, r),
            NavVitals::Unavailable
        );
    }
}
