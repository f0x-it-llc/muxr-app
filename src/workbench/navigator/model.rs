//! What the workbench navigator shows, built from plain data: the server header, the backend
//! sections with the attached session's tabs and the vitals footer.

use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::{ServerBackend, ServerInfo, TrustMode, host_of};
use crate::features::sessions::domain::entities::{
    Session, SessionAgent, SessionBackend, TabSummary,
};
use crate::features::sessions::domain::groups::group_by_backend;
pub use crate::features::terminal::domain::entities::{AttachedTab, AttachedView};

pub const NEW_TAB_LABEL: &str = "+ new tab";
const NO_READING: &str = "\u{2014}";
const UNKNOWN_VERSION: &str = "?";

/// What a tab row needs of an agent: where it sits and how it is doing.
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

    fn sits_in(&self, session_id: &str, index: u32, name: &str) -> bool {
        self.session_id == session_id
            && match self.tab_position {
                Some(position) => position == index,
                None => self.tab_name == name,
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
pub struct BackendChip {
    pub backend: ServerBackend,
    pub label: &'static str,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavHeader {
    pub label: String,
    pub posture: &'static str,
    pub version: String,
    pub latency: String,
    pub chips: Vec<BackendChip>,
    pub agents: Option<AgentSummary>,
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    pub name: String,
    pub initial: String,
    pub has_bell: bool,
    pub is_current: bool,
    pub is_attached: bool,
    pub agents: Option<AgentSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabRow {
    pub session_id: String,
    pub index: u32,
    pub name: String,
    pub panes: usize,
    pub agent: Option<AgentStatus>,
    pub has_bell: bool,
    pub is_active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavRow {
    Session(SessionRow),
    Saved(SessionRow),
    Tab(TabRow),
    NewTab { session_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavSection {
    pub backend: SessionBackend,
    pub label: &'static str,
    pub can_create: bool,
    pub rows: Vec<NavRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VitalsFooter {
    Readings {
        cpu: String,
        memory: String,
        disk: String,
    },
    Waiting,
    Teaser,
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigatorModel {
    pub header: NavHeader,
    pub sections: Vec<NavSection>,
    pub footer: VitalsFooter,
}

impl NavigatorModel {
    pub fn build(
        sessions: &[Session],
        agents: &[NavAgent],
        attached: Option<&AttachedView>,
        server: &ServerInfo,
        vitals: NavVitals,
        filter: &str,
    ) -> NavigatorModel {
        let filter = filter.trim().to_lowercase();
        NavigatorModel {
            header: header(sessions, server),
            sections: sections(sessions, agents, attached, server, &filter),
            footer: footer(vitals),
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

fn header(sessions: &[Session], server: &ServerInfo) -> NavHeader {
    let version = match server.server_version.trim() {
        "" => UNKNOWN_VERSION,
        reported => reported,
    };
    let live_agents: Vec<&AgentSummary> = sessions
        .iter()
        .filter(|session| session.status.is_live())
        .filter_map(|session| session.agents.as_ref())
        .collect();
    NavHeader {
        label: host_of(&server.endpoint).to_string(),
        posture: posture_text(server.trust_mode),
        version: format!("muxrd {version}"),
        latency: format!("{}ms", server.latency_ms),
        chips: server
            .backend_versions
            .iter()
            .map(|entry| BackendChip {
                backend: entry.backend,
                label: entry.backend.label(),
                version: chip_version(entry.backend, &entry.version),
            })
            .collect(),
        read_only: server.is_read_only,
        agents: (!live_agents.is_empty()).then(|| summed(&live_agents)),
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

/// Trimmed, without a leading backend label or a trailing `-wire-v<digits>`; `?` when empty.
fn chip_version(backend: ServerBackend, raw: &str) -> String {
    let mut version = raw.trim();
    let label = backend.label();
    if let Some(head) = version.get(..label.len())
        && head.eq_ignore_ascii_case(label)
        && let Some(rest) = version[label.len()..].strip_prefix([' ', '-'])
    {
        version = rest.trim_start();
    }
    if let Some(at) = version.rfind("-wire-v") {
        let digits = &version[at + "-wire-v".len()..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            version = &version[..at];
        }
    }
    if version.is_empty() || version.eq_ignore_ascii_case("unknown") {
        UNKNOWN_VERSION.to_string()
    } else {
        version.to_string()
    }
}

fn available_backends(server: &ServerInfo) -> Vec<SessionBackend> {
    server
        .available_backends
        .iter()
        .map(|backend| match backend {
            ServerBackend::Zellij => SessionBackend::Zellij,
            ServerBackend::Herdr => SessionBackend::Herdr,
            ServerBackend::Tmux => SessionBackend::Tmux,
            ServerBackend::Rex => SessionBackend::Rex,
        })
        .collect()
}

/// A tab as the navigator sees it, from the terminal when attached, else from the polled layout.
struct TabFacts<'a> {
    index: u32,
    name: &'a str,
    panes: Vec<&'a str>,
    has_bell: bool,
    is_active: bool,
}

impl TabFacts<'_> {
    fn matches(&self, filter: &str) -> bool {
        contains(self.name, filter) || self.panes.iter().any(|title| contains(title, filter))
    }
}

fn polled_tab(tab: &TabSummary) -> TabFacts<'_> {
    TabFacts {
        index: tab.index,
        name: &tab.name,
        panes: tab.panes.iter().map(|pane| pane.title.as_str()).collect(),
        has_bell: tab.has_bell,
        is_active: tab.focused,
    }
}

fn attached_tab(tab: &AttachedTab) -> TabFacts<'_> {
    TabFacts {
        index: tab.index,
        name: &tab.name,
        panes: tab.pane_titles.iter().map(String::as_str).collect(),
        has_bell: tab.has_bell,
        is_active: tab.is_active,
    }
}

fn contains(haystack: &str, lowered_needle: &str) -> bool {
    haystack.to_lowercase().contains(lowered_needle)
}

fn sections(
    sessions: &[Session],
    agents: &[NavAgent],
    attached: Option<&AttachedView>,
    server: &ServerInfo,
    filter: &str,
) -> Vec<NavSection> {
    let filtering = !filter.is_empty();
    group_by_backend(sessions, &available_backends(server))
        .into_iter()
        .filter_map(|group| {
            let (live, saved): (Vec<&Session>, Vec<&Session>) = group
                .sessions
                .iter()
                .partition(|session| session.status.is_live());
            let mut rows = Vec::new();
            for session in live.into_iter().chain(saved) {
                rows.extend(session_rows(
                    session,
                    agents,
                    attached,
                    server.is_read_only,
                    filter,
                ));
            }
            if filtering && rows.is_empty() {
                return None;
            }
            Some(NavSection {
                backend: group.backend,
                label: group.backend.label(),
                can_create: group.can_create(),
                rows,
            })
        })
        .collect()
}

fn session_rows(
    session: &Session,
    agents: &[NavAgent],
    attached: Option<&AttachedView>,
    read_only: bool,
    filter: &str,
) -> Vec<NavRow> {
    let attached = attached.filter(|view| view.session_id == session.id);
    let tabs: Vec<TabFacts<'_>> = match attached {
        Some(view) => view.tabs.iter().map(attached_tab).collect(),
        None => session.layout.tabs_detail.iter().map(polled_tab).collect(),
    };
    let filtering = !filter.is_empty();
    let name_hit = filtering && contains(&session.name, filter);
    let shown: Vec<&TabFacts<'_>> = if !filtering {
        if attached.is_some() {
            tabs.iter().collect()
        } else {
            Vec::new()
        }
    } else if name_hit && attached.is_some() {
        tabs.iter().collect()
    } else {
        tabs.iter().filter(|tab| tab.matches(filter)).collect()
    };
    if filtering && !name_hit && shown.is_empty() {
        return Vec::new();
    }
    let row = SessionRow {
        id: session.id.clone(),
        name: session.name.clone(),
        initial: session.initial(),
        has_bell: session.has_bell,
        is_current: session.is_current,
        is_attached: attached.is_some(),
        agents: session.agents.clone(),
    };
    let mut rows = vec![if session.status.is_live() {
        NavRow::Session(row)
    } else {
        NavRow::Saved(row)
    }];
    rows.extend(shown.into_iter().map(|tab| {
        NavRow::Tab(TabRow {
            session_id: session.id.clone(),
            index: tab.index,
            name: tab.name.to_string(),
            panes: tab.panes.len(),
            agent: worst_status(agents, &session.id, tab.index, tab.name),
            has_bell: tab.has_bell,
            is_active: tab.is_active,
        })
    }));
    if attached.is_some() && !read_only && !filtering {
        rows.push(NavRow::NewTab {
            session_id: session.id.clone(),
        });
    }
    rows
}

fn worst_status(
    agents: &[NavAgent],
    session_id: &str,
    index: u32,
    name: &str,
) -> Option<AgentStatus> {
    agents
        .iter()
        .filter(|agent| agent.sits_in(session_id, index, name))
        .map(|agent| agent.status)
        .max_by_key(|status| status.priority())
}

fn footer(vitals: NavVitals) -> VitalsFooter {
    match vitals {
        NavVitals::Entitled(Some(reading)) => VitalsFooter::Readings {
            cpu: percent(reading.cpu_percent),
            memory: percent(reading.memory_percent),
            disk: reading
                .disk_percent
                .map_or_else(|| NO_READING.to_string(), percent),
        },
        NavVitals::Entitled(None) => VitalsFooter::Waiting,
        NavVitals::Teaser => VitalsFooter::Teaser,
        NavVitals::Unavailable => VitalsFooter::Hidden,
    }
}

fn percent(value: f32) -> String {
    format!("{}%", value.round() as i64)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::connection::BackendVersion;
    use crate::features::sessions::domain::entities::{
        LayoutSummary, PaneSummary, SessionStatus, ThirdMetric,
    };

    fn pane(title: &str) -> PaneSummary {
        PaneSummary {
            id: 0,
            title: title.to_string(),
            cwd: None,
            focused: false,
            floating: false,
            exited: false,
            rect: None,
        }
    }

    fn tab(index: u32, name: &str, panes: &[&str]) -> TabSummary {
        TabSummary {
            index,
            name: name.to_string(),
            focused: index == 0,
            has_bell: false,
            panes: panes.iter().map(|title| pane(title)).collect(),
        }
    }

    fn session(name: &str, backend: SessionBackend, tabs: Vec<TabSummary>) -> Session {
        Session {
            id: format!("{}:{name}", backend.label()),
            name: name.to_string(),
            status: SessionStatus::Running,
            backend,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: tabs.len() as u32,
                panes: tabs.iter().map(|t| t.panes.len() as u32).sum(),
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: tabs,
                space: None,
            },
            agents: None,
        }
    }

    fn saved(name: &str, backend: SessionBackend) -> Session {
        Session {
            status: SessionStatus::Resurrectible,
            ..session(name, backend, Vec::new())
        }
    }

    fn server(mode: TrustMode, read_only: bool) -> ServerInfo {
        ServerInfo {
            endpoint: "precision:50051".to_string(),
            trust_mode: mode,
            tls_label: String::new(),
            version: String::new(),
            latency_ms: 32,
            backend_versions: vec![
                BackendVersion {
                    backend: ServerBackend::Zellij,
                    version: "zellij 0.45.1".to_string(),
                },
                BackendVersion {
                    backend: ServerBackend::Herdr,
                    version: "herdr-0.9.5-wire-v3".to_string(),
                },
                BackendVersion {
                    backend: ServerBackend::Rex,
                    version: String::new(),
                },
            ],
            available_backends: vec![
                ServerBackend::Zellij,
                ServerBackend::Herdr,
                ServerBackend::Tmux,
                ServerBackend::Rex,
            ],
            capabilities: BTreeSet::new(),
            is_read_only: read_only,
            server_version: "0.5.7".to_string(),
            latest_version: None,
        }
    }

    fn attached(session_id: &str, tabs: &[(&str, &[&str])]) -> AttachedView {
        AttachedView {
            session_id: session_id.to_string(),
            tabs: tabs
                .iter()
                .enumerate()
                .map(|(index, (name, panes))| AttachedTab {
                    index: index as u32,
                    name: name.to_string(),
                    pane_titles: panes.iter().map(|p| p.to_string()).collect(),
                    has_bell: index == 3,
                    is_active: index == 0,
                })
                .collect(),
        }
    }

    fn agent(status: AgentStatus, tab: u32) -> NavAgent {
        NavAgent {
            session_id: "zellij:dev".to_string(),
            tab_position: Some(tab),
            tab_name: format!("tab{tab}"),
            status,
        }
    }

    fn rig() -> Vec<Session> {
        vec![
            session(
                "dev",
                SessionBackend::Zellij,
                vec![tab(0, "editor", &["nvim", "cargo watch"])],
            ),
            saved("jumping-peach", SessionBackend::Zellij),
            session("herdr", SessionBackend::Herdr, Vec::new()),
            session(
                "dev-work",
                SessionBackend::Tmux,
                vec![tab(0, "logs", &["journalctl"])],
            ),
            session("session-1", SessionBackend::Rex, Vec::new()),
        ]
    }

    fn build_with(
        sessions: &[Session],
        agents: &[NavAgent],
        attached: Option<&AttachedView>,
        server: &ServerInfo,
        filter: &str,
    ) -> NavigatorModel {
        NavigatorModel::build(
            sessions,
            agents,
            attached,
            server,
            NavVitals::Unavailable,
            filter,
        )
    }

    fn rows_of(model: &NavigatorModel, backend: SessionBackend) -> Vec<NavRow> {
        model
            .sections
            .iter()
            .find(|section| section.backend == backend)
            .map(|section| section.rows.clone())
            .unwrap_or_default()
    }

    fn names(rows: &[NavRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                NavRow::Session(s) => s.name.clone(),
                NavRow::Saved(s) => format!("saved {}", s.name),
                NavRow::Tab(t) => format!("tab {}", t.name),
                NavRow::NewTab { .. } => NEW_TAB_LABEL.to_string(),
            })
            .collect()
    }

    #[test]
    fn sections_follow_the_backend_order_and_only_herdr_cannot_create() {
        let model = build_with(&rig(), &[], None, &server(TrustMode::System, false), "");
        let order: Vec<(&str, bool)> = model
            .sections
            .iter()
            .map(|s| (s.label, s.can_create))
            .collect();
        assert_eq!(
            order,
            vec![
                ("zellij", true),
                ("herdr", false),
                ("tmux", true),
                ("rex", true)
            ]
        );
    }

    #[test]
    fn the_attached_session_expands_into_its_tabs_and_a_new_tab_row() {
        let view = attached(
            "zellij:dev",
            &[
                ("editor", &["nvim", "a", "b"]),
                ("agent", &["claude"]),
                ("tests", &["cargo"]),
                ("logs", &["tail"]),
            ],
        );
        let agents = [
            agent(AgentStatus::Working, 1),
            agent(AgentStatus::Blocked, 1),
            agent(AgentStatus::Working, 2),
        ];
        let model = build_with(
            &rig(),
            &agents,
            Some(&view),
            &server(TrustMode::System, false),
            "",
        );
        let rows = rows_of(&model, SessionBackend::Zellij);
        assert_eq!(
            names(&rows),
            vec![
                "dev",
                "tab editor",
                "tab agent",
                "tab tests",
                "tab logs",
                NEW_TAB_LABEL,
                "saved jumping-peach"
            ]
        );
        let NavRow::Session(head) = &rows[0] else {
            panic!("a session row first: {rows:?}");
        };
        assert!(head.is_attached);
        let tabs: Vec<&TabRow> = rows
            .iter()
            .filter_map(|row| match row {
                NavRow::Tab(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(
            tabs.iter().map(|t| (t.index, t.panes)).collect::<Vec<_>>(),
            vec![(0, 3), (1, 1), (2, 1), (3, 1)]
        );
        assert_eq!(
            tabs.iter().map(|t| t.agent).collect::<Vec<_>>(),
            vec![
                None,
                Some(AgentStatus::Blocked),
                Some(AgentStatus::Working),
                None
            ]
        );
        assert!(tabs[0].is_active && !tabs[1].is_active);
        assert!(tabs[3].has_bell && !tabs[0].has_bell);
        let tmux = rows_of(&model, SessionBackend::Tmux);
        assert_eq!(names(&tmux), vec!["dev-work"], "only the attached expands");
    }

    #[test]
    fn a_read_only_server_offers_no_new_tab_row() {
        let view = attached("zellij:dev", &[("editor", &["nvim"])]);
        let model = build_with(
            &rig(),
            &[],
            Some(&view),
            &server(TrustMode::System, true),
            "",
        );
        let rows = rows_of(&model, SessionBackend::Zellij);
        assert!(
            !rows.iter().any(|r| matches!(r, NavRow::NewTab { .. })),
            "{rows:?}"
        );
        assert_eq!(names(&rows)[..2], ["dev", "tab editor"]);
    }

    #[test]
    fn a_resurrectable_session_is_a_saved_row_after_the_live_ones() {
        let sessions = vec![
            saved("update", SessionBackend::Zellij),
            session("dev", SessionBackend::Zellij, Vec::new()),
        ];
        let model = build_with(&sessions, &[], None, &server(TrustMode::System, false), "");
        assert_eq!(
            names(&rows_of(&model, SessionBackend::Zellij)),
            vec!["dev", "saved update"]
        );
    }

    #[test]
    fn a_filter_keeps_the_ancestors_of_session_tab_and_pane_hits_and_drops_empty_groups() {
        let s = server(TrustMode::System, false);
        let none: [NavAgent; 0] = [];

        let by_session = build_with(&rig(), &none, None, &s, "PEACH");
        assert_eq!(
            by_session
                .sections
                .iter()
                .map(|x| x.label)
                .collect::<Vec<_>>(),
            vec!["zellij"]
        );
        assert_eq!(
            names(&rows_of(&by_session, SessionBackend::Zellij)),
            vec!["saved jumping-peach"]
        );

        let by_tab = build_with(&rig(), &none, None, &s, "Logs");
        assert_eq!(
            by_tab.sections.iter().map(|x| x.label).collect::<Vec<_>>(),
            vec!["tmux"]
        );
        assert_eq!(
            names(&rows_of(&by_tab, SessionBackend::Tmux)),
            vec!["dev-work", "tab logs"]
        );

        let by_pane = build_with(&rig(), &none, None, &s, "cargo w");
        assert_eq!(
            by_pane.sections.iter().map(|x| x.label).collect::<Vec<_>>(),
            vec!["zellij"]
        );
        assert_eq!(
            names(&rows_of(&by_pane, SessionBackend::Zellij)),
            vec!["dev", "tab editor"]
        );

        let view = attached("zellij:dev", &[("one", &["htop"]), ("two", &["vim"])]);
        let attached_pane = build_with(&rig(), &none, Some(&view), &s, "VIM");
        assert_eq!(
            names(&rows_of(&attached_pane, SessionBackend::Zellij)),
            vec!["dev", "tab two"],
            "the attached terminal's tabs are what a filter searches"
        );

        let nothing = build_with(&rig(), &none, None, &s, "zzz");
        assert!(nothing.sections.is_empty());
    }

    #[test]
    fn the_header_reads_label_posture_versions_and_latency() {
        for (mode, posture) in [
            (TrustMode::System, "tls"),
            (TrustMode::Pinned, "pinned"),
            (TrustMode::NoVerification, "insecure"),
        ] {
            let header = build_with(&rig(), &[], None, &server(mode, false), "").header;
            assert_eq!(header.posture, posture);
            assert_eq!(header.label, "precision");
            assert_eq!(header.version, "muxrd 0.5.7");
            assert_eq!(header.latency, "32ms");
            assert_eq!(
                header
                    .chips
                    .iter()
                    .map(|c| format!("{} {}", c.label, c.version))
                    .collect::<Vec<_>>(),
                vec!["zellij 0.45.1", "herdr 0.9.5", "rex ?"],
                "served order, cleaned versions"
            );
        }
        let mut silent = server(TrustMode::System, false);
        silent.server_version = String::new();
        let header = build_with(&[], &[], None, &silent, "").header;
        assert_eq!(header.version, "muxrd ?");
    }

    #[test]
    fn the_vitals_footer_reads_entitled_waiting_teaser_and_unavailable() {
        let footer_of = |vitals| {
            NavigatorModel::build(
                &[],
                &[],
                None,
                &server(TrustMode::System, false),
                vitals,
                "",
            )
            .footer
        };
        let reading = VitalsReading {
            cpu_percent: 4.6,
            memory_percent: 13.2,
            disk_percent: Some(60.0),
        };
        assert_eq!(
            footer_of(NavVitals::Entitled(Some(reading))),
            VitalsFooter::Readings {
                cpu: "5%".to_string(),
                memory: "13%".to_string(),
                disk: "60%".to_string(),
            }
        );
        assert_eq!(
            footer_of(NavVitals::Entitled(Some(VitalsReading {
                disk_percent: None,
                ..reading
            }))),
            VitalsFooter::Readings {
                cpu: "5%".to_string(),
                memory: "13%".to_string(),
                disk: NO_READING.to_string(),
            }
        );
        assert_eq!(footer_of(NavVitals::Entitled(None)), VitalsFooter::Waiting);
        assert_eq!(footer_of(NavVitals::Teaser), VitalsFooter::Teaser);
        assert_eq!(footer_of(NavVitals::Unavailable), VitalsFooter::Hidden);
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
