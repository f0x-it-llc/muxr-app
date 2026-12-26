//! What the tablet sidebar shows, built from plain data: the server row, at most one notice, the
//! waiting agents and one entry per session in the phone home's order. Framework-free.

use std::collections::HashMap;

use crate::connection::TrustMode;
use crate::features::attention::di::{WaitingAgent, WaitingElsewhere};
use crate::features::monitor::di::{LoadTone, VitalsSummary, load_tone, whole_percent};
use crate::features::servers::di::{ReconnectBanner, update_notice_text};
use crate::features::sessions::domain::entities::{Session, SessionBackend};
use crate::features::sessions::domain::home::{HomeStatus, build_home};
use crate::features::sessions::domain::{can_create, served_backends};

pub const SAVED_TAG: &str = "saved";

const UNVERIFIED: &str = "Connection is not verified";
const UNVERIFIED_DETAIL: &str = "Trust anyway is on for this server";
const VIEW_ONLY: &str = "View only";
const VIEW_ONLY_DETAIL: &str = "This token can watch but not type";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    Reconnecting,
    Offline,
}

impl LinkState {
    pub fn word(self) -> &'static str {
        match self {
            LinkState::Connected => "connected",
            LinkState::Reconnecting => "reconnecting",
            LinkState::Offline => "offline",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerRow {
    pub label: String,
    pub link: LinkState,
}

impl ServerRow {
    pub fn accessibility_label(&self) -> String {
        format!("{}, {}. Switch server", self.label, self.link.word())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Link,
    Security,
    Access,
    Health,
    Update,
}

/// Where a notice's action leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeTarget {
    Servers,
    Settings,
    Monitor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarNotice {
    pub kind: NoticeKind,
    pub title: String,
    pub detail: Option<String>,
    pub action: Option<(&'static str, NoticeTarget)>,
}

impl SidebarNotice {
    fn new(kind: NoticeKind, title: impl Into<String>) -> SidebarNotice {
        SidebarNotice {
            kind,
            title: title.into(),
            detail: None,
            action: None,
        }
    }

    fn detail(mut self, detail: impl Into<String>) -> SidebarNotice {
        self.detail = Some(detail.into());
        self
    }

    fn action(mut self, label: &'static str, target: NoticeTarget) -> SidebarNotice {
        self.action = Some((label, target));
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEntry {
    pub id: String,
    pub name: String,
    /// The multiplexer, or [`SAVED_TAG`].
    pub tag: &'static str,
    pub saved: bool,
    /// The working agents to count; zero while one waits.
    pub working: u32,
    pub bell: bool,
    pub selected: bool,
}

pub struct SidebarInputs<'a> {
    /// The server's host.
    pub label: &'a str,
    pub connected: bool,
    pub banner: Option<ReconnectBanner>,
    /// The host of a cached page shown while its link is down and no dial is out.
    pub offline: Option<String>,
    /// Something is under way to bring the link back.
    pub reconnecting: bool,
    pub trust: Option<TrustMode>,
    pub read_only: bool,
    /// The host's summary, `None` unless the Pro monitor is usable.
    pub health: Option<&'a VitalsSummary>,
    pub update: Option<String>,
    pub backends: &'a [SessionBackend],
    pub sessions: &'a [Session],
    pub loaded: bool,
    pub recency: &'a HashMap<String, u64>,
    /// The session the terminal shows.
    pub attached: Option<&'a str>,
    pub needs_you: Vec<WaitingAgent>,
    pub elsewhere: Vec<WaitingElsewhere>,
}

#[derive(Clone, Debug)]
pub struct SidebarModel {
    pub server: ServerRow,
    pub notice: Option<SidebarNotice>,
    pub needs_you: Vec<WaitingAgent>,
    pub elsewhere: Vec<WaitingElsewhere>,
    pub sessions: Vec<SessionEntry>,
    pub loaded: bool,
    /// Whether a new session can be asked for.
    pub can_create: bool,
}

impl SidebarModel {
    pub fn build(inputs: SidebarInputs<'_>) -> SidebarModel {
        let link = if inputs.reconnecting {
            LinkState::Reconnecting
        } else if inputs.connected {
            LinkState::Connected
        } else {
            LinkState::Offline
        };
        let creatable = !inputs.read_only
            && served_backends(inputs.sessions, inputs.backends)
                .into_iter()
                .any(can_create);
        SidebarModel {
            server: ServerRow {
                label: inputs.label.to_string(),
                link,
            },
            notice: notice(&inputs),
            sessions: entries(inputs.sessions, inputs.recency, inputs.attached),
            needs_you: inputs.needs_you,
            elsewhere: inputs.elsewhere,
            loaded: inputs.loaded,
            can_create: creatable,
        }
    }
}

fn entries(
    sessions: &[Session],
    recency: &HashMap<String, u64>,
    attached: Option<&str>,
) -> Vec<SessionEntry> {
    let backends: HashMap<&str, SessionBackend> = sessions
        .iter()
        .map(|session| (session.id.as_str(), session.backend))
        .collect();
    build_home(sessions, recency)
        .into_iter()
        .map(|row| {
            let saved = row.status == HomeStatus::Saved;
            let tag = match backends.get(row.id.as_str()) {
                Some(backend) if !saved => backend.label(),
                _ => SAVED_TAG,
            };
            let working = row
                .agents
                .as_ref()
                .filter(|agents| !agents.has_blocked())
                .map_or(0, |agents| agents.working);
            SessionEntry {
                selected: attached == Some(row.id.as_str()),
                id: row.id,
                name: row.name,
                tag,
                saved,
                working,
                bell: row.has_bell,
            }
        })
        .collect()
}

/// The phone's priority: the link, security, access, health, then an update.
fn notice(inputs: &SidebarInputs<'_>) -> Option<SidebarNotice> {
    link_notice(
        inputs.banner.as_ref(),
        inputs.offline.as_deref(),
        inputs.reconnecting,
    )
    .or_else(|| {
        (inputs.trust == Some(TrustMode::NoVerification)).then(|| {
            SidebarNotice::new(NoticeKind::Security, UNVERIFIED)
                .detail(UNVERIFIED_DETAIL)
                .action("Details", NoticeTarget::Settings)
        })
    })
    .or_else(|| {
        inputs
            .read_only
            .then(|| SidebarNotice::new(NoticeKind::Access, VIEW_ONLY).detail(VIEW_ONLY_DETAIL))
    })
    .or_else(|| {
        inputs.health.and_then(health_text).map(|title| {
            SidebarNotice::new(NoticeKind::Health, title).action("Monitor", NoticeTarget::Monitor)
        })
    })
    .or_else(|| {
        inputs.update.as_deref().map(|version| {
            SidebarNotice::new(NoticeKind::Update, update_notice_text(version))
                .action("How", NoticeTarget::Settings)
        })
    })
}

fn link_notice(
    banner: Option<&ReconnectBanner>,
    offline: Option<&str>,
    reconnecting: bool,
) -> Option<SidebarNotice> {
    let (host, failed) = match banner {
        Some(ReconnectBanner::Connected) => return None,
        Some(ReconnectBanner::Connecting { host }) => (host.as_str(), false),
        Some(ReconnectBanner::Failed { host }) => (host.as_str(), true),
        None => (offline?, false),
    };
    let lost = ReconnectBanner::Failed {
        host: host.to_string(),
    }
    .text();
    if !reconnecting {
        return Some(
            SidebarNotice::new(NoticeKind::Link, lost).action("Servers", NoticeTarget::Servers),
        );
    }
    let notice = SidebarNotice::new(NoticeKind::Link, format!("Reconnecting to {host}"));
    Some(if failed { notice.detail(lost) } else { notice })
}

/// The fullest volume, then memory, then cpu: the first one the monitor calls critical.
fn health_text(summary: &VitalsSummary) -> Option<String> {
    let critical = |percent: f32| load_tone(percent) == LoadTone::Critical;
    let memory = summary.memory_used_fraction * 100.0;
    let disk = summary
        .fullest_disk
        .as_ref()
        .map(|disk| (&disk.mount, disk.used_fraction * 100.0))
        .filter(|(_, percent)| critical(*percent));
    if let Some((mount, percent)) = disk {
        return Some(format!("{mount} is {}% full", whole_percent(percent)));
    }
    if critical(memory) {
        return Some(format!("Memory is {}% used", whole_percent(memory)));
    }
    critical(summary.cpu_percent)
        .then(|| format!("CPU is at {}%", whole_percent(summary.cpu_percent)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentSummary;
    use crate::features::monitor::di::DiskFill;
    use crate::features::sessions::domain::entities::{LayoutSummary, SessionStatus, ThirdMetric};

    fn session(id: &str, backend: SessionBackend, status: SessionStatus) -> Session {
        Session {
            id: id.to_string(),
            name: id.to_string(),
            status,
            backend,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: 1,
                panes: 1,
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: Vec::new(),
                space: None,
            },
            agents: None,
        }
    }

    fn inputs<'a>(sessions: &'a [Session], recency: &'a HashMap<String, u64>) -> SidebarInputs<'a> {
        SidebarInputs {
            label: "precision",
            connected: true,
            banner: None,
            offline: None,
            reconnecting: false,
            trust: Some(TrustMode::Pinned),
            read_only: false,
            health: None,
            update: None,
            backends: &[SessionBackend::Zellij],
            sessions,
            loaded: true,
            recency,
            attached: None,
            needs_you: Vec::new(),
            elsewhere: Vec::new(),
        }
    }

    #[test]
    fn an_empty_server_has_a_row_and_nothing_under_it() {
        let recency = HashMap::new();
        let model = SidebarModel::build(inputs(&[], &recency));
        assert_eq!(
            model.server.accessibility_label(),
            "precision, connected. Switch server"
        );
        assert!(model.sessions.is_empty() && model.notice.is_none());
        assert!(model.needs_you.is_empty() && model.elsewhere.is_empty());
        assert!(model.can_create, "the server's multiplexer takes a session");
    }

    #[test]
    fn a_server_without_a_creating_multiplexer_or_a_writing_token_offers_no_new_session() {
        let recency = HashMap::new();
        let herdr = SidebarModel::build(SidebarInputs {
            backends: &[SessionBackend::Herdr],
            ..inputs(&[], &recency)
        });
        assert!(!herdr.can_create);
        let watcher = SidebarModel::build(SidebarInputs {
            read_only: true,
            ..inputs(&[], &recency)
        });
        assert!(!watcher.can_create);
    }

    #[test]
    fn many_sessions_keep_the_home_order_with_their_tags_and_marks() {
        let working = |blocked| AgentSummary {
            total: 2 + blocked,
            working: 2,
            blocked,
            ..AgentSummary::default()
        };
        let mut sessions = [
            session("old", SessionBackend::Zellij, SessionStatus::Resurrectible),
            session("work", SessionBackend::Herdr, SessionStatus::Running),
            session("stuck", SessionBackend::Tmux, SessionStatus::Running),
            session("here", SessionBackend::Rex, SessionStatus::Running),
        ];
        sessions[1].agents = Some(working(0));
        sessions[2].agents = Some(working(1));
        sessions[2].has_bell = true;
        sessions[3].is_current = true;
        let recency = HashMap::from([("stuck".to_string(), 5)]);
        let model = SidebarModel::build(SidebarInputs {
            attached: Some("work"),
            ..inputs(&sessions, &recency)
        });
        let shown: Vec<_> = model
            .sessions
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.tag,
                    entry.working,
                    entry.selected,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("here", "rex", 0, false),
                ("stuck", "tmux", 0, false),
                ("work", "herdr", 2, true),
                ("old", SAVED_TAG, 0, false),
            ]
        );
        assert!(model.sessions[1].bell);
        assert!(model.sessions[3].saved);
    }

    #[test]
    fn one_notice_shows_in_the_phone_priority() {
        let recency = HashMap::new();
        let strained = VitalsSummary {
            cpu_percent: 1.0,
            memory_used_fraction: 0.1,
            fullest_disk: Some(DiskFill {
                mount: "/data".to_string(),
                used_fraction: 0.87,
            }),
        };
        let mut given = SidebarInputs {
            banner: Some(ReconnectBanner::Failed {
                host: "precision".to_string(),
            }),
            trust: Some(TrustMode::NoVerification),
            read_only: true,
            health: Some(&strained),
            update: Some("9.9.9".to_string()),
            ..inputs(&[], &recency)
        };
        let kind = |given: &SidebarInputs<'_>| notice(given).map(|notice| notice.kind);
        assert_eq!(kind(&given), Some(NoticeKind::Link));
        given.banner = None;
        assert_eq!(kind(&given), Some(NoticeKind::Security));
        given.trust = Some(TrustMode::System);
        assert_eq!(kind(&given), Some(NoticeKind::Access));
        given.read_only = false;
        assert_eq!(
            notice(&given).map(|notice| notice.title).as_deref(),
            Some("/data is 87% full")
        );
        given.health = None;
        assert_eq!(kind(&given), Some(NoticeKind::Update));
        given.update = None;
        assert_eq!(kind(&given), None);
    }

    #[test]
    fn the_link_reads_reconnecting_only_while_something_brings_it_back() {
        let recency = HashMap::new();
        let down = |reconnecting| {
            SidebarModel::build(SidebarInputs {
                connected: false,
                offline: Some("precision".to_string()),
                reconnecting,
                ..inputs(&[], &recency)
            })
        };
        let trying = down(true);
        assert_eq!(trying.server.link, LinkState::Reconnecting);
        assert_eq!(trying.notice.and_then(|notice| notice.action), None);
        let lost = down(false);
        assert_eq!(lost.server.link, LinkState::Offline);
        assert_eq!(
            lost.notice.and_then(|notice| notice.action),
            Some(("Servers", NoticeTarget::Servers))
        );
    }
}
