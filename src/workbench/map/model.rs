//! The map's picture: one region per server (the live one first, then cached, locked and
//! never-seen ones), each holding session cards with a thumbnail per tab. Framework-free; the
//! view layer carries out the [`MapTarget`] a tap yields and offers a long-press's [`MapAction`]s.

use std::time::Duration;

use crate::agents::AgentStatus;
use crate::connection::{ServerInfo, host_of};
use crate::features::servers::domain::entities::{FaceKind, PageSnapshot, ServerFace};
use crate::features::sessions::domain::entities::{
    PaneRect, Session, SessionAgent, SessionBackend, TabSummary, ThirdMetric,
};
use crate::ui::recency;

const SEPARATOR: &str = " \u{b7} ";
pub const ALL_SERVERS_LABEL: &str = "All servers";
pub const RESURRECT_CAPTION: &str = "attach to resurrect";

/// Which servers the map shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    AllServers,
    /// One server, by endpoint.
    Server(String),
}

impl Scope {
    /// The scope in effect: a server that is no longer saved falls back to every server.
    pub fn resolved(&self, faces: &[ServerFace]) -> Scope {
        match self {
            Scope::Server(endpoint) if faces.iter().any(|face| face.endpoint == *endpoint) => {
                self.clone()
            }
            _ => Scope::AllServers,
        }
    }

    fn includes(&self, endpoint: &str) -> bool {
        match self {
            Scope::AllServers => true,
            Scope::Server(only) => only == endpoint,
        }
    }
}

/// The server filter's choices in menu order: every server first, then each saved one.
pub fn scope_choices(input: &MapInput) -> Vec<(Scope, String)> {
    std::iter::once((Scope::AllServers, ALL_SERVERS_LABEL.to_string()))
        .chain(input.faces.iter().map(|face| {
            (
                Scope::Server(face.endpoint.clone()),
                input.name_of(&face.endpoint),
            )
        }))
        .collect()
}

/// Zoom steps of the map, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ZoomLevel {
    P50,
    #[default]
    P64,
    P80,
    P100,
    P125,
    P150,
    P200,
}

impl ZoomLevel {
    pub const STEPS: [ZoomLevel; 7] = [
        ZoomLevel::P50,
        ZoomLevel::P64,
        ZoomLevel::P80,
        ZoomLevel::P100,
        ZoomLevel::P125,
        ZoomLevel::P150,
        ZoomLevel::P200,
    ];
    pub const MIN: ZoomLevel = Self::STEPS[0];
    pub const MAX: ZoomLevel = Self::STEPS[Self::STEPS.len() - 1];

    pub fn percent(self) -> u32 {
        match self {
            ZoomLevel::P50 => 50,
            ZoomLevel::P64 => 64,
            ZoomLevel::P80 => 80,
            ZoomLevel::P100 => 100,
            ZoomLevel::P125 => 125,
            ZoomLevel::P150 => 150,
            ZoomLevel::P200 => 200,
        }
    }

    pub fn label(self) -> String {
        format!("{}%", self.percent())
    }

    pub fn scale(self) -> f64 {
        f64::from(self.percent()) / 100.0
    }

    fn position(self) -> usize {
        Self::STEPS
            .iter()
            .position(|step| *step == self)
            .unwrap_or(0)
    }

    /// The next step up; the largest stays put.
    pub fn zoomed_in(self) -> ZoomLevel {
        Self::STEPS[(self.position() + 1).min(Self::STEPS.len() - 1)]
    }

    /// The next step down; the smallest stays put.
    pub fn zoomed_out(self) -> ZoomLevel {
        Self::STEPS[self.position().saturating_sub(1)]
    }

    pub fn can_zoom_in(self) -> bool {
        self != Self::MAX
    }

    pub fn can_zoom_out(self) -> bool {
        self != Self::MIN
    }

    /// The step nearest a free percentage, e.g. after a pinch; ties go to the smaller step.
    pub fn nearest(percent: f64) -> ZoomLevel {
        let mut best = Self::MIN;
        let mut gap = f64::MAX;
        for step in Self::STEPS {
            let distance = (f64::from(step.percent()) - percent).abs();
            if distance < gap {
                gap = distance;
                best = step;
            }
        }
        best
    }
}

/// The connected server and what it listed.
#[derive(Clone, Copy)]
pub struct MapLive<'a> {
    pub info: &'a ServerInfo,
    pub sessions: &'a [Session],
    /// The session `agents` belong to: agent rows carry no session id of their own.
    pub agents_of: Option<&'a str>,
    /// Per-agent rows; they put a status mark on the tab they sit in.
    pub agents: &'a [SessionAgent],
}

/// The attached session and tab, on the live server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapAttached {
    pub session_id: String,
    pub tab: Option<u32>,
}

#[derive(Clone, Copy)]
pub struct MapInput<'a> {
    pub live: Option<MapLive<'a>>,
    pub attached: Option<&'a MapAttached>,
    /// Every saved server in order; the filter's choices, and what a server's name must differ from.
    pub faces: &'a [ServerFace],
    pub scope: &'a Scope,
    /// `pro` reports the multiple-servers feature blocked: other servers cannot be switched to.
    pub servers_blocked: bool,
    pub now_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapTarget {
    /// A tab of the connected server.
    OpenTab {
        session: String,
        tab: u32,
    },
    /// Another server, then one of its tabs.
    SwitchOpen {
        endpoint: String,
        session: String,
        tab: u32,
    },
    /// A saved session: bring it back and attach; `endpoint` is `None` on the connected server.
    Resurrect {
        endpoint: Option<String>,
        session: String,
    },
    Unlock {
        endpoint: String,
    },
    /// Switching servers needs Pro.
    Paywall,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapAction {
    Open,
    Rename,
    Close,
    Kill,
    Detach,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabThumb {
    pub index: u32,
    pub name: String,
    pub panes: Vec<PaneRect>,
    pub mark: Option<AgentStatus>,
    pub bell: bool,
    pub is_here: bool,
    pub target: MapTarget,
    pub actions: Vec<MapAction>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionCard {
    pub id: String,
    pub name: String,
    pub backend: Option<SessionBackend>,
    pub backend_label: String,
    pub subtitle: String,
    pub tabs: Vec<TabThumb>,
    pub saved: bool,
    /// `attach to resurrect` for a saved session.
    pub caption: Option<String>,
    pub live: bool,
    pub is_attached: bool,
    pub target: MapTarget,
    pub actions: Vec<MapAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionState {
    Live,
    Cached,
    Locked,
    Never,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServerRegion {
    pub endpoint: String,
    pub title: String,
    pub state: RegionState,
    pub sessions: Vec<SessionCard>,
    /// Unlock, on a locked region.
    pub action: Option<MapTarget>,
}

pub fn build(input: &MapInput) -> Vec<ServerRegion> {
    let scope = input.scope.resolved(input.faces);
    let mut others: Vec<ServerRegion> = input
        .faces
        .iter()
        .filter(|face| scope.includes(&face.endpoint))
        .filter_map(|face| face_region(input, face))
        .collect();
    // Stable: the saved order survives inside each state group.
    others.sort_by_key(|region| region.state.rank());
    input
        .live
        .filter(|live| scope.includes(&live.info.endpoint))
        .map(|live| live_region(input, &live))
        .into_iter()
        .chain(others)
        .collect()
}

impl RegionState {
    /// Display order: live, cached, unreachable, locked, never seen.
    fn rank(self) -> u8 {
        match self {
            RegionState::Live => 0,
            RegionState::Cached => 1,
            RegionState::Failed => 2,
            RegionState::Locked => 3,
            RegionState::Never => 4,
        }
    }
}

impl MapInput<'_> {
    fn is_attached(&self, session: &str) -> bool {
        self.attached.is_some_and(|here| here.session_id == session)
    }

    /// How the map names a server: its host, since labels repeat between servers, with the port
    /// only when another server, saved or connected, has the same host.
    fn name_of(&self, endpoint: &str) -> String {
        let host = host_of(endpoint);
        let saved = self.faces.iter().map(|face| face.endpoint.as_str());
        let live = self.live.map(|live| live.info.endpoint.as_str());
        let clash = saved
            .chain(live)
            .any(|other| other != endpoint && host_of(other) == host);
        if clash { endpoint } else { host }.to_string()
    }
}

fn live_region(input: &MapInput, live: &MapLive) -> ServerRegion {
    let name = input.name_of(&live.info.endpoint);
    let mutable_server = !live.info.is_read_only;
    let sessions = live
        .sessions
        .iter()
        .map(|session| {
            let agents: Vec<&SessionAgent> = live
                .agents
                .iter()
                .filter(|_| live.agents_of == Some(session.id.as_str()))
                .collect();
            card(input, session, &agents, Placement::Live, mutable_server)
        })
        .collect();
    ServerRegion {
        endpoint: live.info.endpoint.clone(),
        title: format!("{name}{SEPARATOR}live{SEPARATOR}{}ms", live.info.latency_ms),
        state: RegionState::Live,
        sessions,
        action: None,
    }
}

fn face_region(input: &MapInput, face: &ServerFace) -> Option<ServerRegion> {
    let (state, suffix, sessions) = match &face.kind {
        FaceKind::Live => return None,
        FaceKind::Cached {
            sessions,
            last_seen_ms,
            page,
        } => {
            let elapsed = Duration::from_millis((input.now_ms - last_seen_ms).max(0) as u64);
            let cards = match page {
                Some(page) => cards_of_page(input, face, page),
                None => glimpse_cards(input, face, sessions),
            };
            (
                RegionState::Cached,
                format!("last seen {}", recency::age_label(elapsed)),
                cards,
            )
        }
        FaceKind::Locked => (RegionState::Locked, "locked".to_string(), Vec::new()),
        FaceKind::Never => (RegionState::Never, "never seen".to_string(), Vec::new()),
        FaceKind::Failed { .. } => (RegionState::Failed, "unreachable".to_string(), Vec::new()),
    };
    let action = (state == RegionState::Locked).then(|| MapTarget::Unlock {
        endpoint: face.endpoint.clone(),
    });
    Some(ServerRegion {
        endpoint: face.endpoint.clone(),
        title: format!("{}{SEPARATOR}{suffix}", input.name_of(&face.endpoint)),
        state,
        sessions,
        action,
    })
}

fn cards_of_page(input: &MapInput, face: &ServerFace, page: &PageSnapshot) -> Vec<SessionCard> {
    page.sessions
        .iter()
        .map(|session| card(input, session, &[], Placement::Other(&face.endpoint), false))
        .collect()
}

fn glimpse_cards(
    input: &MapInput,
    face: &ServerFace,
    glimpses: &[crate::features::servers::domain::entities::SessionGlimpse],
) -> Vec<SessionCard> {
    glimpses
        .iter()
        .map(|glimpse| {
            let saved = !glimpse.running;
            let target = switch_target(
                input,
                MapTarget::SwitchOpen {
                    endpoint: face.endpoint.clone(),
                    session: glimpse.name.clone(),
                    tab: 0,
                },
                saved.then(|| MapTarget::Resurrect {
                    endpoint: Some(face.endpoint.clone()),
                    session: glimpse.name.clone(),
                }),
            );
            SessionCard {
                id: glimpse.name.clone(),
                name: glimpse.name.clone(),
                backend: backend_named(&glimpse.backend),
                backend_label: glimpse.backend.clone(),
                subtitle: format!("{}{SEPARATOR}{}", glimpse.backend, glimpse.meta_line),
                tabs: Vec::new(),
                saved,
                caption: saved.then(|| RESURRECT_CAPTION.to_string()),
                live: false,
                is_attached: false,
                target,
                actions: Vec::new(),
            }
        })
        .collect()
}

fn backend_named(label: &str) -> Option<SessionBackend> {
    [
        SessionBackend::Zellij,
        SessionBackend::Herdr,
        SessionBackend::Tmux,
        SessionBackend::Rex,
    ]
    .into_iter()
    .find(|backend| backend.label() == label)
}

#[derive(Clone, Copy)]
enum Placement<'a> {
    Live,
    Other(&'a str),
}

/// Another server's target is the paywall when Pro blocks switching; `resurrect` replaces `open`
/// for a saved session.
fn switch_target(input: &MapInput, open: MapTarget, resurrect: Option<MapTarget>) -> MapTarget {
    if input.servers_blocked {
        return MapTarget::Paywall;
    }
    resurrect.unwrap_or(open)
}

fn card(
    input: &MapInput,
    session: &Session,
    agents: &[&SessionAgent],
    placement: Placement,
    mutable_server: bool,
) -> SessionCard {
    let live_here = matches!(placement, Placement::Live);
    let saved = !session.status.is_live();
    let attached = live_here && input.is_attached(&session.id);
    let mutable = live_here && mutable_server && session.backend != SessionBackend::Herdr;
    let tabs: Vec<TabThumb> = if saved {
        Vec::new()
    } else {
        session
            .layout
            .tabs_detail
            .iter()
            .map(|tab| thumb(input, session, tab, agents, placement, mutable, attached))
            .collect()
    };
    let first_tab = session
        .layout
        .focused_tab()
        .or(session.layout.tabs_detail.first())
        .map_or(0, |tab| tab.index);
    let open_tab = |tab: u32| match placement {
        Placement::Live => MapTarget::OpenTab {
            session: session.id.clone(),
            tab,
        },
        Placement::Other(endpoint) => switch_target(
            input,
            MapTarget::SwitchOpen {
                endpoint: endpoint.to_string(),
                session: session.id.clone(),
                tab,
            },
            None,
        ),
    };
    let target = if saved {
        match placement {
            Placement::Live => MapTarget::Resurrect {
                endpoint: None,
                session: session.id.clone(),
            },
            Placement::Other(endpoint) => switch_target(
                input,
                open_tab(0),
                Some(MapTarget::Resurrect {
                    endpoint: Some(endpoint.to_string()),
                    session: session.id.clone(),
                }),
            ),
        }
    } else {
        open_tab(first_tab)
    };
    let mut actions = Vec::new();
    if mutable {
        actions.extend([MapAction::Rename, MapAction::Kill]);
    }
    if attached {
        actions.push(MapAction::Detach);
    }
    SessionCard {
        id: session.id.clone(),
        name: session.name.clone(),
        backend: Some(session.backend),
        backend_label: session.backend.label().to_string(),
        subtitle: subtitle(session),
        tabs,
        saved,
        caption: saved.then(|| RESURRECT_CAPTION.to_string()),
        live: live_here,
        is_attached: attached,
        target,
        actions,
    }
}

fn thumb(
    input: &MapInput,
    session: &Session,
    tab: &TabSummary,
    agents: &[&SessionAgent],
    placement: Placement,
    mutable: bool,
    attached: bool,
) -> TabThumb {
    let mark = agents
        .iter()
        .filter(|agent| match agent.tab_position {
            Some(position) => position == tab.index,
            None => agent.tab_name == tab.name,
        })
        .map(|agent| agent.status)
        .max_by_key(|status| status.priority());
    let is_here = attached && input.attached.and_then(|here| here.tab) == Some(tab.index);
    let (target, actions) = match placement {
        Placement::Live => {
            let mut actions = vec![MapAction::Open];
            if mutable {
                actions.extend([MapAction::Rename, MapAction::Close]);
            }
            (
                MapTarget::OpenTab {
                    session: session.id.clone(),
                    tab: tab.index,
                },
                actions,
            )
        }
        Placement::Other(endpoint) => (
            switch_target(
                input,
                MapTarget::SwitchOpen {
                    endpoint: endpoint.to_string(),
                    session: session.id.clone(),
                    tab: tab.index,
                },
                None,
            ),
            vec![MapAction::Open],
        ),
    };
    TabThumb {
        index: tab.index,
        name: tab.name.clone(),
        panes: tab
            .panes
            .iter()
            .filter(|pane| !pane.floating)
            .filter_map(|pane| pane.rect)
            .collect(),
        mark,
        bell: tab.has_bell,
        is_here,
        target,
        actions,
    }
}

fn plural(count: u32, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// `zellij · 4 tabs · 2 clients`, `herdr · 2 spaces · 3 tabs`, or `tmux · 3 tabs saved`.
fn subtitle(session: &Session) -> String {
    let backend = session.backend.label();
    let tabs = plural(session.layout.tabs, "tab");
    match session.layout.third {
        ThirdMetric::Clients(n) => {
            format!(
                "{backend}{SEPARATOR}{tabs}{SEPARATOR}{}",
                plural(n, "client")
            )
        }
        ThirdMetric::Spaces(n) => {
            format!(
                "{backend}{SEPARATOR}{}{SEPARATOR}{tabs}",
                plural(n, "space")
            )
        }
        ThirdMetric::TabsSaved(n) => {
            format!("{backend}{SEPARATOR}{} saved", plural(n, "tab"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use super::*;
    use crate::connection::TrustMode;
    use crate::features::servers::domain::entities::SessionGlimpse;
    use crate::features::sessions::domain::entities::{LayoutSummary, PaneSummary, SessionStatus};

    const NOW_MS: i64 = 10_000_000;

    fn info(read_only: bool) -> ServerInfo {
        ServerInfo {
            endpoint: "live:7777".to_string(),
            trust_mode: TrustMode::System,
            tls_label: String::new(),
            version: String::new(),
            latency_ms: 32,
            backend_versions: Vec::new(),
            available_backends: Vec::new(),
            capabilities: BTreeSet::new(),
            is_read_only: read_only,
            server_version: String::new(),
            latest_version: None,
        }
    }

    fn pane(id: u32, rect: Option<PaneRect>, floating: bool) -> PaneSummary {
        PaneSummary {
            id,
            title: String::new(),
            cwd: None,
            focused: false,
            floating,
            exited: false,
            rect,
        }
    }

    fn rect(x: f32, w: f32) -> PaneRect {
        PaneRect {
            x,
            y: 0.0,
            w,
            h: 1.0,
        }
    }

    fn tab(index: u32, name: &str, bell: bool) -> TabSummary {
        TabSummary {
            index,
            name: name.to_string(),
            focused: index == 0,
            has_bell: bell,
            panes: vec![
                pane(1, Some(rect(0.0, 0.5)), false),
                pane(2, Some(rect(0.5, 0.5)), false),
                pane(3, Some(rect(0.2, 0.2)), true),
                pane(4, None, false),
            ],
        }
    }

    fn session(id: &str, backend: SessionBackend, status: SessionStatus) -> Session {
        let live = status.is_live();
        Session {
            id: id.to_string(),
            name: id.to_string(),
            status,
            backend,
            age_secs: 60,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: 2,
                panes: 4,
                third: if live {
                    ThirdMetric::Clients(2)
                } else {
                    ThirdMetric::TabsSaved(2)
                },
                preview: Vec::new(),
                tabs_detail: if live {
                    vec![tab(0, "main", false), tab(1, "logs", true)]
                } else {
                    Vec::new()
                },
                space: None,
            },
            agents: None,
        }
    }

    fn agent(tab: u32, status: AgentStatus) -> SessionAgent {
        SessionAgent {
            pane_id: 1,
            tab_position: Some(tab),
            space_id: None,
            space_name: None,
            tab_name: String::new(),
            kind: "claude".to_string(),
            name: None,
            display_kind: None,
            status,
            title: None,
            summary: None,
            change_seq: 0,
            state_since_unix_s: None,
        }
    }

    fn face(endpoint: &str, kind: FaceKind) -> ServerFace {
        ServerFace {
            endpoint: endpoint.to_string(),
            label: "muxrd".to_string(),
            trust_mode: TrustMode::System,
            read_only: false,
            kind,
        }
    }

    fn cached(sessions: Vec<Session>) -> FaceKind {
        FaceKind::Cached {
            sessions: Vec::new(),
            last_seen_ms: NOW_MS - 3 * 3_600_000,
            page: Some(Arc::new(PageSnapshot {
                sessions,
                info: None,
                read_only: false,
            })),
        }
    }

    struct Rig {
        info: ServerInfo,
        sessions: Vec<Session>,
        agents: Vec<SessionAgent>,
        faces: Vec<ServerFace>,
        attached: Option<MapAttached>,
        scope: Scope,
        blocked: bool,
    }

    impl Rig {
        fn new() -> Rig {
            Rig {
                info: info(false),
                sessions: vec![
                    session("dev", SessionBackend::Zellij, SessionStatus::Running),
                    session("old", SessionBackend::Tmux, SessionStatus::Resurrectible),
                ],
                agents: vec![
                    agent(1, AgentStatus::Blocked),
                    agent(0, AgentStatus::Working),
                ],
                faces: vec![
                    face("live:7777", FaceKind::Live),
                    face(
                        "cache:7777",
                        cached(vec![session(
                            "remote",
                            SessionBackend::Zellij,
                            SessionStatus::Running,
                        )]),
                    ),
                    face("lock:7777", FaceKind::Locked),
                    face("new:7777", FaceKind::Never),
                ],
                attached: Some(MapAttached {
                    session_id: "dev".to_string(),
                    tab: Some(1),
                }),
                scope: Scope::AllServers,
                blocked: false,
            }
        }

        fn regions(&self) -> Vec<ServerRegion> {
            build(&self.input())
        }

        fn input(&self) -> MapInput<'_> {
            MapInput {
                live: Some(MapLive {
                    info: &self.info,
                    sessions: &self.sessions,
                    agents_of: Some("dev"),
                    agents: &self.agents,
                }),
                attached: self.attached.as_ref(),
                faces: &self.faces,
                scope: &self.scope,
                servers_blocked: self.blocked,
                now_ms: NOW_MS,
            }
        }
    }

    #[test]
    fn regions_run_live_then_cached_then_locked_then_never_seen() {
        let regions = Rig::new().regions();
        let titles: Vec<&str> = regions.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "live \u{b7} live \u{b7} 32ms",
                "cache \u{b7} last seen 3 hours ago",
                "lock \u{b7} locked",
                "new \u{b7} never seen",
            ]
        );
        let states: Vec<RegionState> = regions.iter().map(|r| r.state).collect();
        assert_eq!(
            states,
            [
                RegionState::Live,
                RegionState::Cached,
                RegionState::Locked,
                RegionState::Never
            ]
        );
    }

    #[test]
    fn interleaved_faces_are_grouped_by_state_keeping_saved_order() {
        let mut rig = Rig::new();
        let remote = |name: &str| {
            cached(vec![session(
                name,
                SessionBackend::Zellij,
                SessionStatus::Running,
            )])
        };
        rig.faces = vec![
            face("live:7777", FaceKind::Live),
            face("never-a:7777", FaceKind::Never),
            face("cache-a:7777", remote("a")),
            face("lock-a:7777", FaceKind::Locked),
            face("cache-b:7777", remote("b")),
            face(
                "failed-a:7777",
                FaceKind::Failed {
                    message: "down".to_string(),
                },
            ),
            face("lock-b:7777", FaceKind::Locked),
            face("never-b:7777", FaceKind::Never),
            face(
                "failed-b:7777",
                FaceKind::Failed {
                    message: "down".to_string(),
                },
            ),
        ];
        let regions = rig.regions();
        let endpoints: Vec<&str> = regions.iter().map(|r| r.endpoint.as_str()).collect();
        assert_eq!(
            endpoints,
            [
                "live:7777",
                "cache-a:7777",
                "cache-b:7777",
                "failed-a:7777",
                "failed-b:7777",
                "lock-a:7777",
                "lock-b:7777",
                "never-a:7777",
                "never-b:7777",
            ]
        );
        assert_eq!(regions[0].state, RegionState::Live);
        assert_eq!(regions[3].state, RegionState::Failed);
    }

    #[test]
    fn a_server_scope_shows_only_that_servers_region_connected_or_not() {
        let mut rig = Rig::new();
        for (endpoint, state) in [
            ("live:7777", RegionState::Live),
            ("cache:7777", RegionState::Cached),
            ("lock:7777", RegionState::Locked),
            ("new:7777", RegionState::Never),
        ] {
            rig.scope = Scope::Server(endpoint.to_string());
            let regions = rig.regions();
            assert_eq!(regions.len(), 1, "{endpoint}");
            assert_eq!(regions[0].endpoint, endpoint);
            assert_eq!(regions[0].state, state);
        }
    }

    #[test]
    fn a_scope_whose_server_is_no_longer_saved_shows_every_server() {
        let mut rig = Rig::new();
        rig.scope = Scope::Server("cache:7777".to_string());
        rig.faces.remove(1);
        assert_eq!(rig.scope.resolved(&rig.faces), Scope::AllServers);
        assert_eq!(rig.regions().len(), 3);
    }

    #[test]
    fn the_choices_are_every_server_then_each_saved_one_by_host() {
        let choices = scope_choices(&Rig::new().input());
        let names: Vec<&str> = choices.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, ["All servers", "live", "cache", "lock", "new"]);
        assert_eq!(choices[0].0, Scope::AllServers);
        assert_eq!(choices[2].0, Scope::Server("cache:7777".to_string()));
    }

    #[test]
    fn a_port_shows_only_on_servers_that_share_a_host() {
        let mut rig = Rig::new();
        rig.faces[1].endpoint = "live:8888".to_string();
        let names: Vec<String> = scope_choices(&rig.input())
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(
            names,
            ["All servers", "live:7777", "live:8888", "lock", "new"]
        );
        let regions = rig.regions();
        assert!(regions[0].title.starts_with("live:7777 "));
        assert!(regions[1].title.starts_with("live:8888 "));
        assert!(regions[2].title.starts_with("lock "));
    }

    #[test]
    fn an_unsaved_connected_server_still_clashes_with_a_saved_host() {
        let mut rig = Rig::new();
        rig.faces = vec![face("live:8888", FaceKind::Never)];
        assert_eq!(scope_choices(&rig.input())[1].1, "live:8888");
        let regions = rig.regions();
        assert!(regions[0].title.starts_with("live:7777 "));
        assert!(regions[1].title.starts_with("live:8888 "));
    }

    #[test]
    fn a_cached_servers_cards_come_from_its_snapshot_and_are_not_live() {
        let regions = Rig::new().regions();
        let cache = &regions[1];
        assert_eq!(cache.sessions.len(), 1);
        let card = &cache.sessions[0];
        assert_eq!(card.name, "remote");
        assert!(!card.live);
        assert_eq!(card.tabs.len(), 2);
        assert!(card.tabs.iter().all(|t| !t.is_here && t.mark.is_none()));
        assert_eq!(
            card.tabs[1].target,
            MapTarget::SwitchOpen {
                endpoint: "cache:7777".to_string(),
                session: "remote".to_string(),
                tab: 1
            }
        );
        assert_eq!(card.tabs[1].actions, [MapAction::Open]);
        assert!(card.actions.is_empty());
    }

    #[test]
    fn a_cached_server_without_a_snapshot_falls_back_to_its_glimpses() {
        let mut rig = Rig::new();
        rig.faces[1].kind = FaceKind::Cached {
            sessions: vec![
                SessionGlimpse {
                    name: "a".to_string(),
                    backend: "tmux".to_string(),
                    running: true,
                    meta_line: "1h \u{b7} 2 tabs".to_string(),
                },
                SessionGlimpse {
                    name: "b".to_string(),
                    backend: "rex".to_string(),
                    running: false,
                    meta_line: "2d".to_string(),
                },
            ],
            last_seen_ms: NOW_MS,
            page: None,
        };
        let regions = rig.regions();
        let cards = &regions[1].sessions;
        assert_eq!(regions[1].title, "cache \u{b7} last seen just now");
        assert_eq!(cards[0].backend, Some(SessionBackend::Tmux));
        assert!(cards[0].tabs.is_empty() && !cards[0].saved);
        assert!(cards[1].saved);
        assert_eq!(
            cards[1].target,
            MapTarget::Resurrect {
                endpoint: Some("cache:7777".to_string()),
                session: "b".to_string()
            }
        );
    }

    #[test]
    fn locked_and_never_seen_regions_hold_no_sessions() {
        let regions = Rig::new().regions();
        assert!(regions[2].sessions.is_empty() && regions[3].sessions.is_empty());
        assert_eq!(
            regions[2].action,
            Some(MapTarget::Unlock {
                endpoint: "lock:7777".to_string()
            })
        );
        assert_eq!(regions[3].action, None);
    }

    #[test]
    fn the_card_subtitle_names_backend_tabs_and_clients() {
        let regions = Rig::new().regions();
        assert_eq!(
            regions[0].sessions[0].subtitle,
            "zellij \u{b7} 2 tabs \u{b7} 2 clients"
        );
        assert_eq!(regions[0].sessions[1].subtitle, "tmux \u{b7} 2 tabs saved");
    }

    #[test]
    fn a_saved_session_has_no_thumbnails_and_a_resurrect_caption() {
        let regions = Rig::new().regions();
        let old = &regions[0].sessions[1];
        assert!(old.saved && old.tabs.is_empty());
        assert_eq!(old.caption.as_deref(), Some("attach to resurrect"));
        assert_eq!(
            old.target,
            MapTarget::Resurrect {
                endpoint: None,
                session: "old".to_string()
            }
        );
    }

    #[test]
    fn thumbnails_keep_tiled_pane_rects_and_the_agent_mark() {
        let regions = Rig::new().regions();
        let tabs = &regions[0].sessions[0].tabs;
        assert_eq!(tabs[0].panes, [rect(0.0, 0.5), rect(0.5, 0.5)]);
        assert_eq!(tabs[0].mark, Some(AgentStatus::Working));
        assert_eq!(tabs[1].mark, Some(AgentStatus::Blocked));
        assert!(tabs[1].bell && !tabs[0].bell);
    }

    #[test]
    fn is_here_marks_exactly_the_attached_tab() {
        let rig = Rig::new();
        let regions = rig.regions();
        let here: Vec<(&str, u32)> = regions
            .iter()
            .flat_map(|r| &r.sessions)
            .flat_map(|c| c.tabs.iter().map(move |t| (c.id.as_str(), t)))
            .filter(|(_, t)| t.is_here)
            .map(|(id, t)| (id, t.index))
            .collect();
        assert_eq!(here, [("dev", 1)]);
        assert!(regions[0].sessions[0].is_attached);
    }

    #[test]
    fn nothing_is_here_without_an_attachment() {
        let mut rig = Rig::new();
        rig.attached = None;
        let regions = rig.regions();
        assert!(regions[0].sessions[0].tabs.iter().all(|t| !t.is_here));
    }

    #[test]
    fn tab_and_session_actions_follow_the_info_sheet_rule() {
        let regions = Rig::new().regions();
        let dev = &regions[0].sessions[0];
        assert_eq!(
            dev.tabs[0].actions,
            [MapAction::Open, MapAction::Rename, MapAction::Close]
        );
        assert_eq!(
            dev.actions,
            [MapAction::Rename, MapAction::Kill, MapAction::Detach]
        );
        assert_eq!(
            regions[0].sessions[1].actions,
            [MapAction::Rename, MapAction::Kill]
        );
    }

    #[test]
    fn read_only_drops_every_mutating_action_but_keeps_detach() {
        let mut rig = Rig::new();
        rig.info = info(true);
        let regions = rig.regions();
        let dev = &regions[0].sessions[0];
        assert_eq!(dev.tabs[0].actions, [MapAction::Open]);
        assert_eq!(dev.actions, [MapAction::Detach]);
        assert!(regions[0].sessions[1].actions.is_empty());
    }

    #[test]
    fn herdr_sessions_are_never_mutable() {
        let mut rig = Rig::new();
        rig.sessions[0].backend = SessionBackend::Herdr;
        let regions = rig.regions();
        let dev = &regions[0].sessions[0];
        assert_eq!(dev.tabs[0].actions, [MapAction::Open]);
        assert_eq!(dev.actions, [MapAction::Detach]);
    }

    #[test]
    fn a_blocked_servers_feature_turns_other_servers_targets_into_the_paywall() {
        let mut rig = Rig::new();
        rig.blocked = true;
        let regions = rig.regions();
        assert_eq!(regions[1].sessions[0].target, MapTarget::Paywall);
        assert!(
            regions[1].sessions[0]
                .tabs
                .iter()
                .all(|t| t.target == MapTarget::Paywall)
        );
        // The connected server and unlocking stay open.
        assert!(matches!(
            regions[0].sessions[0].target,
            MapTarget::OpenTab { .. }
        ));
        assert!(matches!(regions[2].action, Some(MapTarget::Unlock { .. })));
    }

    #[test]
    fn free_tier_action_lists_keep_the_live_server_and_lock_the_others() {
        let mut rig = Rig::new();
        rig.blocked = true;
        rig.faces[1] = face(
            "cache:7777",
            cached(vec![
                session("remote", SessionBackend::Zellij, SessionStatus::Running),
                session("gone", SessionBackend::Tmux, SessionStatus::Resurrectible),
            ]),
        );
        let regions = rig.regions();
        // Live server: unchanged by the block.
        let dev = &regions[0].sessions[0];
        assert_eq!(
            dev.tabs[0].actions,
            [MapAction::Open, MapAction::Rename, MapAction::Close]
        );
        assert_eq!(
            dev.actions,
            [MapAction::Rename, MapAction::Kill, MapAction::Detach]
        );
        assert!(matches!(dev.tabs[0].target, MapTarget::OpenTab { .. }));
        assert_eq!(
            regions[0].sessions[1].actions,
            [MapAction::Rename, MapAction::Kill]
        );
        assert!(matches!(
            regions[0].sessions[1].target,
            MapTarget::Resurrect { endpoint: None, .. }
        ));
        // Another server: tabs only open (to the paywall); sessions carry no actions.
        let remote = &regions[1].sessions[0];
        assert!(!remote.tabs.is_empty());
        for tab in &remote.tabs {
            assert_eq!(tab.actions, [MapAction::Open]);
            assert_eq!(tab.target, MapTarget::Paywall);
        }
        assert!(remote.actions.is_empty());
        assert_eq!(remote.target, MapTarget::Paywall);
        let gone = &regions[1].sessions[1];
        assert!(gone.saved);
        assert!(gone.actions.is_empty());
        assert_eq!(gone.target, MapTarget::Paywall);
    }

    #[test]
    fn a_card_opens_its_focused_tab() {
        let regions = Rig::new().regions();
        assert_eq!(
            regions[0].sessions[0].target,
            MapTarget::OpenTab {
                session: "dev".to_string(),
                tab: 0
            }
        );
    }

    #[test]
    fn zoom_steps_clamp_at_both_ends() {
        assert_eq!(ZoomLevel::P200.zoomed_in(), ZoomLevel::P200);
        assert_eq!(ZoomLevel::P100.zoomed_in(), ZoomLevel::P125);
        assert_eq!(ZoomLevel::P50.zoomed_out(), ZoomLevel::P50);
        assert_eq!(ZoomLevel::P64.zoomed_in(), ZoomLevel::P80);
        assert_eq!(ZoomLevel::P64.zoomed_out(), ZoomLevel::P50);
        assert!(!ZoomLevel::P200.can_zoom_in() && ZoomLevel::P150.can_zoom_in());
        assert!(!ZoomLevel::P50.can_zoom_out() && ZoomLevel::P64.can_zoom_out());
    }

    #[test]
    fn zoom_labels_and_nearest_step() {
        let labels: Vec<String> = ZoomLevel::STEPS.iter().map(|z| z.label()).collect();
        assert_eq!(
            labels,
            ["50%", "64%", "80%", "100%", "125%", "150%", "200%"]
        );
        assert_eq!(ZoomLevel::default(), ZoomLevel::P64);
        assert_eq!(ZoomLevel::nearest(10.0), ZoomLevel::P50);
        assert_eq!(ZoomLevel::nearest(75.0), ZoomLevel::P80);
        assert_eq!(ZoomLevel::nearest(400.0), ZoomLevel::P200);
        assert!((ZoomLevel::P64.scale() - 0.64).abs() < f64::EPSILON);
    }
}
