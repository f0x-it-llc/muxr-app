//! [`ConnectionController`], the app's one connection handle, and its [`ConnectionBackend`] seam.
//! The login token rides `Zeroizing` until the `Login` request is built; that request's prost
//! `String` copy is the one unscrubbed residual. Disconnect clears the shared session token first.

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use clean_signals::ControllerCore;
use clean_signals_frust::{expect_controller, provide_controller};
use frust::{GetUntracked, RwSignal, Set, Update, WithUntracked, spawn, spawn_local};
use tokio::sync::{mpsc, oneshot};
use zeroize::{Zeroize, Zeroizing};

use crate::failure::AppFailure;
use crate::net::proto::{Backend, Empty, LoginRequest, VersionInfo};
use crate::net::{MuxrClient, TrustConfig, error};

/// Server supports mouse frames in `AttachTerminal`; unknown flags carry through unchanged.
pub const CAP_MOUSE_INPUT: &str = "mouse-input";

/// `WatchAgents` delivers live agent changes; absent, a client polls `ListAgents`.
pub const CAP_AGENTS_STREAM: &str = "agents-stream";

/// Gates `WatchVitals`, `GetVitalsHistory`, `WatchProcesses` and `SignalProcess`.
pub const CAP_HOST_VITALS: &str = "host-vitals";

/// `NewPaneReq.direction` places a tiled pane right of or below the focused one.
pub const CAP_SPLIT_DIRECTION: &str = "split-direction";

/// Gates `GetPaneText`, a bounded plain-text read of one pane without attaching.
pub const CAP_PANE_TEXT: &str = "pane-text";

/// `AgentMsg` and `AgentEvent` carry `state_since_unix_s`.
pub const CAP_AGENT_STATE_SINCE: &str = "agent-state-since";

/// Gates `ListSessionClients`.
pub const CAP_SESSION_CLIENTS: &str = "session-clients";

/// `SignalProcess` accepts STOP, CONT, QUIT, USR1 and USR2.
pub const CAP_SIGNALS_EXTENDED: &str = "signals-extended";

/// `AttachReq.view_only` is honoured.
pub const CAP_ATTACH_VIEW_ONLY: &str = "attach-view-only";

/// Gates `WatchPanes`, the read-only mirrors of a tab's panes.
pub const CAP_PANE_STREAMS: &str = "pane-streams";

const UNKNOWN_VERSION: &str = "unknown";

const MISSING_PIN: &str = "a pinned connection needs a certificate fingerprint";
const DIAL_ABANDONED: &str = "the connect task ended without an answer";
const SESSION_EXPIRED: &str = "the server rejected the session token";

/// How long [`ConnectStep::Loading`] waits for [`ConnectionController::mark_loaded`].
const LOADING_CAP: Duration = Duration::from_secs(10);

/// Where a connect attempt is, in the order the steps are walked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectStep {
    Reaching,
    /// Skipped when the trust mode verifies nothing.
    Verifying,
    SigningIn,
    Loading,
}

/// Why the last failed attempt failed. A certificate rejected inside the dial reads as
/// [`FailureKind::Network`]: the transport hands this layer no type to tell it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Auth,
    Trust,
    Network,
    Other,
}

impl FailureKind {
    fn of(step: Option<ConnectStep>, failure: &AppFailure) -> Self {
        if step == Some(ConnectStep::Verifying) {
            return FailureKind::Trust;
        }
        match failure {
            AppFailure::Auth(_) => FailureKind::Auth,
            AppFailure::Network(_) => FailureKind::Network,
            AppFailure::Storage(_) | AppFailure::Internal(_) => FailureKind::Other,
        }
    }
}

enum DialEvent {
    Step(ConnectStep),
    Done(Box<ConnectOutcome>),
}

/// How a dial running off the UI thread names its step. The default reports to nobody.
#[derive(Clone, Default)]
pub struct StepReporter(Option<mpsc::UnboundedSender<DialEvent>>);

impl StepReporter {
    pub fn report(&self, step: ConnectStep) {
        if let Some(events) = &self.0 {
            let _ = events.send(DialEvent::Step(step));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServerInfo {
    pub endpoint: String,
    pub trust_mode: TrustMode,
    pub tls_label: String,
    pub version: String,
    pub latency_ms: u32,
    pub backend_versions: Vec<BackendVersion>,
    pub available_backends: Vec<ServerBackend>,
    pub capabilities: BTreeSet<String>,
    pub is_read_only: bool,
    /// The muxrd version as reported; empty when the server sent none.
    pub server_version: String,
    /// A muxrd release newer than `server_version`; the server does the comparison.
    pub latest_version: Option<String>,
}

impl ServerInfo {
    /// These facts with everything a later `GetVersion` reply states replaced by it.
    fn refreshed(self, version: &VersionInfo, latency_ms: u32) -> Self {
        let reported = ReportedFacts::of(version);
        Self {
            version: reported.version,
            latency_ms,
            backend_versions: reported.backend_versions,
            available_backends: reported.available_backends,
            capabilities: reported.capabilities,
            server_version: reported.server_version,
            latest_version: reported.latest_version,
            ..self
        }
    }

    pub fn update_available(&self) -> Option<&str> {
        self.latest_version.as_deref()
    }

    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities.contains(capability)
    }
}

/// The host half of a `host:port` endpoint.
pub fn host_of(endpoint: &str) -> &str {
    endpoint.rsplit_once(':').map_or(endpoint, |(host, _)| host)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerBackend {
    Zellij,
    Herdr,
    Tmux,
    Rex,
}

impl ServerBackend {
    pub fn label(self) -> &'static str {
        match self {
            ServerBackend::Zellij => "zellij",
            ServerBackend::Herdr => "herdr",
            ServerBackend::Tmux => "tmux",
            ServerBackend::Rex => "rex",
        }
    }

    fn from_wire(value: i32) -> Option<Self> {
        match Backend::try_from(value) {
            Ok(Backend::Zellij) => Some(ServerBackend::Zellij),
            Ok(Backend::Herdr) => Some(ServerBackend::Herdr),
            Ok(Backend::Tmux) => Some(ServerBackend::Tmux),
            Ok(Backend::Rex) => Some(ServerBackend::Rex),
            Ok(Backend::Unspecified) | Err(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendVersion {
    pub backend: ServerBackend,
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustMode {
    System,
    NoVerification,
    Pinned,
}

impl TrustMode {
    fn label(self) -> &'static str {
        match self {
            TrustMode::System => "System trust",
            TrustMode::NoVerification => "No verification",
            TrustMode::Pinned => "Pinned certificate",
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct ConnectTarget {
    pub host: String,
    pub port: u16,
    pub trust_mode: TrustMode,
    pub label: String,
    /// Eligibility only: a successful connect may offer saving this target's credential.
    pub offer_credential: bool,
    /// The one secret that crosses the wire; dropping the target scrubs it.
    pub token: Zeroizing<String>,
    pub remember: bool,
    /// 64 lowercase hex characters; a [`TrustMode::Pinned`] target without one never dials.
    pub fingerprint: Option<String>,
}
impl fmt::Debug for ConnectTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectTarget")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("trust_mode", &self.trust_mode)
            .field("label", &self.label)
            .field("offer_credential", &self.offer_credential)
            .field("token", &"<redacted>")
            .field("remember", &self.remember)
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

pub type ConnectOutcome = Result<ServerInfo, AppFailure>;

pub type ConnectFuture = Pin<Box<dyn Future<Output = ConnectOutcome> + Send>>;

pub enum ConnectRun {
    Ready(ConnectOutcome),
    Pending(ConnectFuture),
}

pub trait ConnectionBackend: Send + Sync + 'static {
    /// A dial superseded before it lands must drop what it opened rather than install it.
    fn begin_connect(&self, target: ConnectTarget) -> ConnectRun;

    /// [`Self::begin_connect`] naming its steps on the way; a backend that cannot reports none.
    fn begin_connect_reporting(&self, target: ConnectTarget, _steps: StepReporter) -> ConnectRun {
        self.begin_connect(target)
    }

    /// Idempotent.
    fn disconnect(&self);

    /// `None` under the mock or while nothing is open.
    fn client(&self) -> Option<MuxrClient> {
        None
    }

    /// Single-flight; with nothing open it succeeds without dialing.
    fn reconnect(&self) -> ReconnectFuture {
        Box::pin(async { Ok(()) })
    }
}

pub type ReconnectFuture = Pin<Box<dyn Future<Output = Result<(), AppFailure>> + Send>>;

pub trait CredentialSaver: Send + Sync {
    /// `endpoint` is `host:port`; `on_done` runs once the save settles, however it settled.
    fn save_credential(&self, endpoint: String, label: String, on_done: Box<dyn FnOnce()>);
}

pub trait SessionRenewer: Send + Sync {
    /// `true` hands the renewer every user-visible outcome; further expiries are ignored until the
    /// next dial settles or a teardown. `false` (nothing saved for `endpoint`) logs out as usual.
    fn renew(&self, endpoint: &str) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Report {
    Emit,
    Quiet,
}

/// The `connect` feature's keyring, named by contract rather than type.
pub trait KeyringLock {
    fn lock_keyring(&self);
}

const MOCK_LATENCY_MS: u32 = 36;
const MOCK_SERVER_VERSION: &str = "zellij 0.44.3";
const MOCK_ZELLIJ_VERSION: &str = "0.44.3";
pub const MOCK_MUXRD_VERSION: &str = "0.5.4";

/// Never touches a socket; fails only when scripted by [`fail_next_mock_dials_for_tests`].
pub struct MockConnectionBackend;

impl ConnectionBackend for MockConnectionBackend {
    fn begin_connect(&self, target: ConnectTarget) -> ConnectRun {
        self.begin_connect_reporting(target, StepReporter::default())
    }

    fn begin_connect_reporting(&self, target: ConnectTarget, steps: StepReporter) -> ConnectRun {
        if let Err(failure) = checked_trust(&target, &steps) {
            return ConnectRun::Ready(Err(failure));
        }
        if take_mock_dial_failure() {
            return ConnectRun::Ready(Err(AppFailure::Network(MOCK_DIAL_REFUSED.to_string())));
        }
        let info = mock_server_info(&target);
        let walk = mock_walk(target.trust_mode);
        if let Some(mut stepped) = take_mock_dial_steps() {
            return ConnectRun::Pending(Box::pin(async move {
                for step in walk {
                    mock_advance(&mut stepped).await?;
                    steps.report(step);
                }
                mock_advance(&mut stepped).await?;
                Ok(info)
            }));
        }
        if let Some(held) = take_mock_dial_hold() {
            return ConnectRun::Pending(Box::pin(async move {
                if held.await.unwrap_or(false) {
                    walk.into_iter().for_each(|step| steps.report(step));
                    Ok(info)
                } else {
                    Err(AppFailure::Network(MOCK_DIAL_REFUSED.to_string()))
                }
            }));
        }
        walk.into_iter().for_each(|step| steps.report(step));
        ConnectRun::Ready(Ok(info))
    }

    fn disconnect(&self) {}

    fn reconnect(&self) -> ReconnectFuture {
        let held = take_mock_reconnect_hold();
        Box::pin(async move {
            let released = match held {
                Some(held) => held.await.unwrap_or(false),
                None => true,
            };
            if released {
                Ok(())
            } else {
                Err(AppFailure::Network(MOCK_DIAL_REFUSED.to_string()))
            }
        })
    }
}

/// The steps a mock dial reports after [`ConnectStep::Reaching`].
fn mock_walk(trust_mode: TrustMode) -> Vec<ConnectStep> {
    match trust_mode {
        TrustMode::NoVerification => vec![ConnectStep::SigningIn],
        TrustMode::System | TrustMode::Pinned => {
            vec![ConnectStep::Verifying, ConnectStep::SigningIn]
        }
    }
}

/// `false` is a rejected token, a closed channel a refused dial.
async fn mock_advance(stepped: &mut mpsc::UnboundedReceiver<bool>) -> Result<(), AppFailure> {
    match stepped.recv().await {
        Some(true) => Ok(()),
        Some(false) => Err(AppFailure::Auth(MOCK_TOKEN_REJECTED.to_string())),
        None => Err(AppFailure::Network(MOCK_DIAL_REFUSED.to_string())),
    }
}

#[cfg(test)]
struct LiveClientBackend {
    client: MuxrClient,
    live: AtomicBool,
}

#[cfg(test)]
impl ConnectionBackend for LiveClientBackend {
    fn begin_connect(&self, target: ConnectTarget) -> ConnectRun {
        let run = MockConnectionBackend.begin_connect(target);
        if matches!(run, ConnectRun::Ready(Ok(_))) {
            self.live.store(true, Ordering::SeqCst);
        }
        run
    }

    fn disconnect(&self) {
        self.live.store(false, Ordering::SeqCst);
    }

    fn client(&self) -> Option<MuxrClient> {
        self.live
            .load(Ordering::SeqCst)
            .then(|| self.client.clone())
    }
}

fn mock_server_info(target: &ConnectTarget) -> ServerInfo {
    ServerInfo {
        endpoint: endpoint_of(target),
        trust_mode: target.trust_mode,
        tls_label: target.trust_mode.label().to_string(),
        version: MOCK_SERVER_VERSION.to_string(),
        latency_ms: MOCK_LATENCY_MS,
        backend_versions: vec![BackendVersion {
            backend: ServerBackend::Zellij,
            version: MOCK_ZELLIJ_VERSION.to_string(),
        }],
        available_backends: vec![ServerBackend::Zellij],
        capabilities: BTreeSet::from([CAP_MOUSE_INPUT.to_string()]),
        is_read_only: false,
        server_version: MOCK_MUXRD_VERSION.to_string(),
        latest_version: mock_latest_version(),
    }
}

pub struct NetConnectionBackend {
    live: Arc<Mutex<LiveSlot>>,
}

/// A dial installs its client only while its own ticket is still the newest.
#[derive(Default)]
struct LiveSlot {
    client: Option<MuxrClient>,
    ticket: u64,
}

impl NetConnectionBackend {
    pub fn new() -> Self {
        Self {
            live: Arc::new(Mutex::new(LiveSlot::default())),
        }
    }
    fn slot(&self) -> MutexGuard<'_, LiveSlot> {
        lock_slot(&self.live)
    }
}

fn lock_slot(live: &Mutex<LiveSlot>) -> MutexGuard<'_, LiveSlot> {
    live.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Default for NetConnectionBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl ConnectionBackend for NetConnectionBackend {
    fn begin_connect(&self, target: ConnectTarget) -> ConnectRun {
        self.begin_connect_reporting(target, StepReporter::default())
    }

    fn begin_connect_reporting(&self, target: ConnectTarget, steps: StepReporter) -> ConnectRun {
        let trust = match checked_trust(&target, &steps) {
            Ok(trust) => trust,
            Err(failure) => return ConnectRun::Ready(Err(failure)),
        };
        let ticket = {
            let mut slot = self.slot();
            slot.ticket += 1;
            slot.ticket
        };
        ConnectRun::Pending(Box::pin(open_session(
            Arc::clone(&self.live),
            ticket,
            target,
            trust,
            steps,
        )))
    }

    fn disconnect(&self) {
        let taken = {
            let mut slot = self.slot();
            slot.ticket += 1;
            slot.client.take()
        };
        let Some(client) = taken else {
            return;
        };
        // Clearing the shared token closes the authenticated surface for every clone, not just this one.
        client.clear_session_token();
        drop(client);
    }

    fn client(&self) -> Option<MuxrClient> {
        self.slot().client.clone()
    }

    fn reconnect(&self) -> ReconnectFuture {
        match self.client() {
            Some(client) => Box::pin(async move { client.reconnect().await }),
            None => Box::pin(async { Ok(()) }),
        }
    }
}

fn trust_config_for(target: &ConnectTarget) -> Result<TrustConfig, AppFailure> {
    match target.trust_mode {
        TrustMode::System => Ok(TrustConfig::SystemCa),
        TrustMode::NoVerification => Ok(TrustConfig::InsecureAcceptAny),
        TrustMode::Pinned => {
            let fingerprint = target
                .fingerprint
                .as_deref()
                .ok_or_else(|| AppFailure::Network(MISSING_PIN.to_string()))?;
            Ok(TrustConfig::pinned_from_hex(fingerprint)?)
        }
    }
}

/// [`trust_config_for`], naming [`ConnectStep::Verifying`] as the step a refusal stopped on.
fn checked_trust(target: &ConnectTarget, steps: &StepReporter) -> Result<TrustConfig, AppFailure> {
    trust_config_for(target).inspect_err(|_| steps.report(ConnectStep::Verifying))
}

/// Keeps the client only while `ticket` is still the newest.
async fn open_session(
    live: Arc<Mutex<LiveSlot>>,
    ticket: u64,
    mut target: ConnectTarget,
    trust: TrustConfig,
    steps: StepReporter,
) -> ConnectOutcome {
    // The TCP dial and the TLS handshake are one call, so neither is behind until it returns.
    steps.report(ConnectStep::Reaching);
    let verifies = !matches!(trust, TrustConfig::InsecureAcceptAny);
    let client = MuxrClient::connect(&target.host, target.port, trust).await?;
    if verifies {
        steps.report(ConnectStep::Verifying);
    }
    steps.report(ConnectStep::SigningIn);

    let request = LoginRequest {
        auth_token: target.token.as_str().to_owned(),
        remember_me: target.remember,
    };
    // Drop the app's own token copy as soon as the request carries it.
    drop(std::mem::take(&mut target.token));

    let mut login = client
        .unauth()
        .login(request)
        .await
        .map_err(|status| error::from_status(&status))?
        .into_inner();
    client.set_session_token(&login.session_token);
    login.session_token.zeroize();

    let started = Instant::now();
    let version = client
        .unauth()
        .get_version(Empty {})
        .await
        .map_err(|status| error::from_status(&status))?
        .into_inner();
    let latency_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);

    let info = server_info(&target, &version, login.is_read_only, latency_ms);
    let mut slot = lock_slot(&live);
    if slot.ticket == ticket {
        slot.client = Some(client);
    } else {
        // Superseded: installing would overwrite the newer connection's client.
        client.clear_session_token();
    }
    Ok(info)
}

const MAX_VERSION_LEN: usize = 32;

/// Shown verbatim in the bar and on the settings card, so anything that is not a dotted number is
/// dropped rather than displayed.
fn latest_version_of(version: &VersionInfo) -> Option<String> {
    let latest = version.latest_version.as_str();
    let dotted_number = !latest.is_empty()
        && latest.len() <= MAX_VERSION_LEN
        && latest.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    dotted_number.then(|| latest.to_string())
}

/// What one `GetVersion` reply states: read at the handshake and again by every ping.
struct ReportedFacts {
    version: String,
    backend_versions: Vec<BackendVersion>,
    available_backends: Vec<ServerBackend>,
    capabilities: BTreeSet<String>,
    server_version: String,
    latest_version: Option<String>,
}

impl ReportedFacts {
    fn of(version: &VersionInfo) -> Self {
        let backend_versions: Vec<BackendVersion> = version
            .backends
            .iter()
            .filter_map(|entry| {
                ServerBackend::from_wire(entry.backend).map(|backend| BackendVersion {
                    backend,
                    version: entry.version.clone(),
                })
            })
            .collect();
        Self {
            version: multiplexer_version(version, &backend_versions),
            available_backends: version
                .available_backends
                .iter()
                .filter_map(|value| ServerBackend::from_wire(*value))
                .collect(),
            backend_versions,
            capabilities: version.capabilities.iter().cloned().collect(),
            server_version: version.server_version.clone(),
            latest_version: latest_version_of(version),
        }
    }
}

fn server_info(
    target: &ConnectTarget,
    version: &VersionInfo,
    is_read_only: bool,
    latency_ms: u32,
) -> ServerInfo {
    let reported = ReportedFacts::of(version);
    ServerInfo {
        endpoint: endpoint_of(target),
        trust_mode: target.trust_mode,
        tls_label: target.trust_mode.label().to_string(),
        version: reported.version,
        latency_ms,
        backend_versions: reported.backend_versions,
        available_backends: reported.available_backends,
        capabilities: reported.capabilities,
        is_read_only,
        server_version: reported.server_version,
        latest_version: reported.latest_version,
    }
}

/// The first detected backend, or the wire's back-compat zellij field when none is reported.
fn multiplexer_version(version: &VersionInfo, backends: &[BackendVersion]) -> String {
    if let Some(primary) = backends.first() {
        return format!("{} {}", primary.backend.label(), primary.version);
    }
    if version.zellij_version.is_empty() {
        return UNKNOWN_VERSION.to_string();
    }
    format!(
        "{} {}",
        ServerBackend::Zellij.label(),
        version.zellij_version
    )
}

/// `host:port`, the one spelling [`ServerInfo::endpoint`] uses.
fn endpoint_of(target: &ConnectTarget) -> String {
    format!("{}:{}", target.host, target.port)
}

pub struct ConnectionController {
    core: ControllerCore<AppFailure>,
    backend: Arc<dyn ConnectionBackend>,
    /// Bumped by every connect and teardown; a coordinator whose captured value differs drops its result.
    generation: AtomicU64,

    pub connected: RwSignal<bool>,
    /// A second connect while this is set is ignored.
    pub connecting: RwSignal<bool>,
    /// The step of the dial or reconnect in flight, then [`ConnectStep::Loading`] until
    /// [`Self::mark_loaded`]; `None` otherwise.
    pub connect_step: RwSignal<Option<ConnectStep>>,
    /// The step the last failed attempt was on, kept until the next one starts.
    pub failed_step: RwSignal<Option<ConnectStep>>,
    /// Set and cleared with [`Self::failed_step`].
    pub failed_kind: RwSignal<Option<FailureKind>>,
    loading_cap: Duration,
    pub server_info: RwSignal<Option<ServerInfo>>,
    pub is_read_only: RwSignal<bool>,
    /// Bumped by every published connect and teardown; per-server screen state resets on it.
    pub connection_epoch: RwSignal<u64>,
    /// A tick mid-round-trip is dropped, not queued: a queued reading would already be stale.
    pinging: AtomicBool,
    /// Written by [`Self::settle`] before its `on_done`, so Connect can hold its redirect on it.
    pub credential_offer: RwSignal<Option<String>>,
    credential_saver: Mutex<Option<Arc<dyn CredentialSaver>>>,
    session_renewer: Mutex<Option<Arc<dyn SessionRenewer>>>,
    /// A burst of failing calls asks the renewer once; cleared by the next settled dial and teardown.
    renewing: AtomicBool,
}

impl ConnectionController {
    fn new(backend: Arc<dyn ConnectionBackend>) -> Self {
        Self {
            core: ControllerCore::new(),
            backend,
            generation: AtomicU64::new(0),
            connected: RwSignal::new(false),
            connecting: RwSignal::new(false),
            connect_step: RwSignal::new(None),
            failed_step: RwSignal::new(None),
            failed_kind: RwSignal::new(None),
            loading_cap: LOADING_CAP,
            connection_epoch: RwSignal::new(0),
            server_info: RwSignal::new(None),
            is_read_only: RwSignal::new(false),
            pinging: AtomicBool::new(false),
            credential_offer: RwSignal::new(None),
            credential_saver: Mutex::new(None),
            session_renewer: Mutex::new(None),
            renewing: AtomicBool::new(false),
        }
    }

    /// `#[cfg(test)]`-only, so [`provide_connection_controller`] stays the one production constructor.
    #[cfg(test)]
    pub(crate) fn detached() -> Self {
        Self::new(Arc::new(MockConnectionBackend))
    }

    #[cfg(test)]
    pub(crate) fn with_backend(backend: Arc<dyn ConnectionBackend>) -> Self {
        Self::new(backend)
    }

    #[cfg(test)]
    pub(crate) fn with_live_client_for_tests(client: MuxrClient) -> Arc<Self> {
        let target = ConnectTarget {
            host: client.host().to_string(),
            port: client.port(),
            trust_mode: TrustMode::NoVerification,
            label: client.host().to_string(),
            offer_credential: false,
            token: Zeroizing::new(String::new()),
            remember: false,
            fingerprint: None,
        };
        let controller = Arc::new(Self::new(Arc::new(LiveClientBackend {
            client,
            live: AtomicBool::new(false),
        })));
        controller.connect(target);
        controller
    }

    #[cfg(test)]
    pub(crate) fn set_server_info_for_tests(&self, info: ServerInfo) {
        self.server_info.set(Some(info));
    }

    /// Named rather than the [`AsRef`] impl: `Arc<ConnectionController>` has its own `as_ref`.
    pub fn core(&self) -> &ControllerCore<AppFailure> {
        &self.core
    }

    pub fn client(&self) -> Option<MuxrClient> {
        self.backend.client()
    }

    /// An untracked read, for a caller deciding once rather than a build.
    pub fn supports(&self, capability: &str) -> bool {
        self.server_info
            .try_with_untracked(|info| info.as_ref().is_some_and(|info| info.supports(capability)))
            .unwrap_or(false)
    }

    /// Single-flight, so a concurrent caller collapses into the same dial; `Ok` while disconnected.
    pub async fn reconnect(&self) -> Result<(), AppFailure> {
        let live = self.connected.try_get_untracked() == Some(true)
            && self.connecting.try_get_untracked() == Some(false);
        if !live {
            return self.backend.reconnect().await;
        }
        let steps = ReconnectSteps::begin(self);
        let result = self.backend.reconnect().await;
        steps.finish(&result);
        result
    }

    /// The first sessions list is in: ends [`ConnectStep::Loading`], and nothing else.
    pub fn mark_loaded(&self) {
        if self.connect_step.try_get_untracked() == Some(Some(ConnectStep::Loading)) {
            self.connect_step.set(None);
        }
    }

    /// Ends a [`ConnectStep::Loading`] nobody reports, unless a newer attempt owns the signal.
    async fn cap_loading(&self, generation: u64) {
        if self.connect_step.try_get_untracked() != Some(Some(ConnectStep::Loading)) {
            return;
        }
        clean_signals::time::sleep(self.loading_cap).await;
        if self.generation.load(Ordering::SeqCst) == generation {
            self.mark_loaded();
        }
    }

    /// A superseded dial never writes.
    fn report_step(&self, generation: u64, step: ConnectStep) {
        if self.generation.load(Ordering::SeqCst) == generation {
            self.connect_step.set(Some(step));
        }
    }

    pub fn connect(self: &Arc<Self>, target: ConnectTarget) {
        self.connect_with(target, |_| {});
    }

    /// `on_done` runs on the UI thread (before return under the mock) and is not the failure path:
    /// failures go to [`Self::core`]'s sink. Ignored while connecting, and logged while connected.
    pub fn connect_with(
        self: &Arc<Self>,
        target: ConnectTarget,
        on_done: impl FnOnce(Result<(), AppFailure>) + 'static,
    ) {
        if self.connecting.get_untracked() {
            return;
        }
        if self.connected.get_untracked() {
            log::warn!("connect ignored: already connected (switch servers with switch_to)");
            return;
        }
        let generation = self.next_generation();
        self.dial(generation, target, Report::Emit, on_done);
    }

    /// Tears down first, then dials under a fresh generation so an in-flight dial cannot publish over it.
    pub fn switch_to(
        self: &Arc<Self>,
        target: ConnectTarget,
        on_done: impl FnOnce(Result<(), AppFailure>) + 'static,
    ) {
        self.switch(target, Report::Emit, on_done);
    }

    /// A failure goes only to `on_done`, for a caller that reports the dial itself.
    pub fn switch_to_quiet(
        self: &Arc<Self>,
        target: ConnectTarget,
        on_done: impl FnOnce(Result<(), AppFailure>) + 'static,
    ) {
        self.switch(target, Report::Quiet, on_done);
    }

    fn switch(
        self: &Arc<Self>,
        target: ConnectTarget,
        report: Report,
        on_done: impl FnOnce(Result<(), AppFailure>) + 'static,
    ) {
        if self.connecting.get_untracked() {
            log::warn!("switch ignored: a connect is already in flight");
            return;
        }
        let generation = self.next_generation();
        if self.connected.get_untracked() {
            self.tear_down();
        }
        self.dial(generation, target, report, on_done);
    }

    /// Compared against the value read after starting a dial to learn it was superseded, since a
    /// superseded dial's `on_done` is dropped.
    pub fn dial_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn next_generation(&self) -> u64 {
        self.generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1)
    }

    fn dial(
        self: &Arc<Self>,
        generation: u64,
        target: ConnectTarget,
        report: Report,
        on_done: impl FnOnce(Result<(), AppFailure>) + 'static,
    ) {
        // Taken before the target moves into the backend.
        let offer = target.offer_credential.then(|| target.label.clone());
        self.connecting.set(true);
        self.failed_kind.set(None);
        self.failed_step.set(None);
        self.connect_step.set(Some(ConnectStep::Reaching));

        let (events, mut heard) = mpsc::unbounded_channel();
        let steps = StepReporter(Some(events.clone()));
        match self.backend.begin_connect_reporting(target, steps) {
            ConnectRun::Ready(outcome) => {
                while let Ok(DialEvent::Step(step)) = heard.try_recv() {
                    self.report_step(generation, step);
                }
                self.settle(generation, outcome, offer, report, on_done);
            }
            ConnectRun::Pending(work) => {
                // Only the UI-thread coordinator below writes a signal.
                spawn(async move {
                    let _ = events.send(DialEvent::Done(Box::new(work.await)));
                });
                let controller = Arc::clone(self);
                spawn_local(async move {
                    let outcome = loop {
                        match heard.recv().await {
                            Some(DialEvent::Step(step)) => {
                                controller.report_step(generation, step);
                            }
                            Some(DialEvent::Done(outcome)) => break *outcome,
                            None => {
                                break Err(AppFailure::Internal(DIAL_ABANDONED.to_string()));
                            }
                        }
                    };
                    controller.settle(generation, outcome, offer, report, on_done);
                    controller.cap_loading(generation).await;
                });
            }
        }
    }

    /// Runs on the UI thread, always.
    fn settle(
        &self,
        generation: u64,
        outcome: ConnectOutcome,
        offer: Option<String>,
        report: Report,
        on_done: impl FnOnce(Result<(), AppFailure>),
    ) {
        if self.generation.load(Ordering::SeqCst) != generation {
            // Superseded: the backend already declined to install it, and a teardown here would close the
            // newer connection.
            return;
        }
        self.connecting.set(false);
        self.renewing.store(false, Ordering::SeqCst);

        match outcome {
            Ok(info) => {
                let read_only = info.is_read_only;
                self.is_read_only.set(read_only);
                self.server_info.set(Some(info));
                self.connect_step.set(Some(ConnectStep::Loading));
                self.connected.set(true);
                self.bump_epoch();
                if let Some(label) = offer
                    && !read_only
                {
                    self.credential_offer.set(Some(label));
                }
                on_done(Ok(()));
            }
            Err(failure) => {
                let step = self.connect_step.get_untracked();
                let kind = FailureKind::of(step, &failure);
                self.failed_kind.set(Some(kind));
                self.failed_step.set(step);
                self.connect_step.set(None);
                match report {
                    Report::Emit => self.core.failures().emit(&failure),
                    Report::Quiet => {
                        log::warn!("dial failed at {step:?} ({kind:?}): {failure}");
                    }
                }
                on_done(Err(failure));
            }
        }
    }

    /// Single-flight, released by an RAII guard so no early return wedges the heartbeat. `None` is
    /// silent: the session list's own poll surfaces a failing connection.
    pub async fn ping(&self) -> Option<u32> {
        if self.pinging.swap(true, Ordering::SeqCst) {
            return None;
        }
        struct ReleasePingClaim<'a>(&'a AtomicBool);
        impl Drop for ReleasePingClaim<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _release = ReleasePingClaim(&self.pinging);

        let client = self.client()?;
        let epoch = self.connection_epoch.get_untracked();
        let started = Instant::now();
        let version = client
            .unauth()
            .get_version(Empty {})
            .await
            .ok()?
            .into_inner();
        let latency_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);

        // A reply that outlived its connection says nothing about the one that replaced it.
        if self.connection_epoch.get_untracked() != epoch {
            return None;
        }
        // Everything the version reply states is this call's to replace: a server restarted or
        // upgraded under a live session answers with its present backends, versions and
        // capabilities. The endpoint, the trust and the credential's scope are the handshake's.
        let info = self.server_info.get_untracked()?;
        self.server_info
            .set(Some(info.refreshed(&version, latency_ms)));
        Some(latency_ms)
    }

    /// Never touches the router; callers navigate away themselves.
    pub fn disconnect(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.backend.disconnect();
        self.connecting.set(false);
        self.clear_server_state();
    }

    pub fn lock_and_disconnect(&self, keyring: &dyn KeyringLock) {
        keyring.lock_keyring();
        self.disconnect();
    }

    /// The client goes first, so no screen sees a live connection with a dead client.
    fn tear_down(&self) {
        self.backend.disconnect();
        self.clear_server_state();
    }

    fn clear_server_state(&self) {
        self.renewing.store(false, Ordering::SeqCst);
        self.connect_step.set(None);
        self.server_info.set(None);
        self.is_read_only.set(false);
        self.credential_offer.set(None);
        self.connected.set(false);
        self.bump_epoch();
    }

    fn bump_epoch(&self) {
        self.connection_epoch.update(|epoch| *epoch += 1);
    }

    /// Fenced to the live connection: a stale `client`'s expiry is ignored. A live one goes to the
    /// [`SessionRenewer`] first, else the connection drops and the expiry is reported once, however
    /// many calls fail together.
    pub fn on_session_expired_for(&self, client: &MuxrClient) {
        if !self.connected.get_untracked()
            || !self.client().is_some_and(|live| live.is_same(client))
        {
            return;
        }
        if self.renewing.swap(true, Ordering::SeqCst) {
            return;
        }
        let renewer = self
            .session_renewer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let endpoint = self.server_info.get_untracked().map(|info| info.endpoint);
        // Raised before the renewer runs: one that settles a dial synchronously clears it, and that
        // clear must win.
        if let (Some(renewer), Some(endpoint)) = (renewer, endpoint)
            && renewer.renew(&endpoint)
        {
            return;
        }
        self.renewing.store(false, Ordering::SeqCst);
        self.expire();
    }

    /// Unfenced and never consults a [`SessionRenewer`]; prefer [`Self::on_session_expired_for`].
    pub fn on_session_expired(&self) {
        if !self.connected.get_untracked() {
            return;
        }
        self.expire();
    }

    fn expire(&self) {
        self.disconnect();
        self.core
            .failures()
            .emit(&AppFailure::Auth(SESSION_EXPIRED.to_string()));
    }

    pub fn set_session_renewer(&self, renewer: Arc<dyn SessionRenewer>) {
        *self
            .session_renewer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(renewer);
    }

    pub fn set_credential_saver(&self, saver: Arc<dyn CredentialSaver>) {
        *self
            .credential_saver
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(saver);
    }

    pub fn accept_credential_offer(&self) {
        self.accept_credential_offer_with(|| {});
    }

    /// The offer is cleared first, so a second press cannot save twice. `on_done` runs on every
    /// path, no saver included: it is Connect's held navigation and must never park the user.
    pub fn accept_credential_offer_with(&self, on_done: impl FnOnce() + 'static) {
        let offer = self.credential_offer.get_untracked();
        self.credential_offer.set(None);
        let Some(label) = offer else {
            on_done();
            return;
        };
        if self.is_read_only.get_untracked() {
            on_done();
            return;
        }
        let Some(endpoint) = self
            .server_info
            .get_untracked()
            .map(|info| info.endpoint.clone())
        else {
            on_done();
            return;
        };
        let saver = self
            .credential_saver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match saver {
            Some(saver) => saver.save_credential(endpoint, label, Box::new(on_done)),
            None => on_done(),
        }
    }

    pub fn dismiss_credential_offer(&self) {
        self.credential_offer.set(None);
    }
}

/// The steps of one rebuild of the live channel; a dropped rebuild leaves no step behind.
struct ReconnectSteps<'a> {
    controller: &'a ConnectionController,
    generation: u64,
}

impl<'a> ReconnectSteps<'a> {
    fn begin(controller: &'a ConnectionController) -> Self {
        let generation = controller.dial_generation();
        controller.failed_kind.set(None);
        controller.failed_step.set(None);
        controller.connect_step.set(Some(ConnectStep::Reaching));
        Self {
            controller,
            generation,
        }
    }

    /// The rebuild is one call, so its failure is `Reaching`'s.
    fn finish(self, result: &Result<(), AppFailure>) {
        if let Err(failure) = result
            && self.controller.dial_generation() == self.generation
        {
            let step = Some(ConnectStep::Reaching);
            let kind = FailureKind::of(step, failure);
            self.controller.failed_kind.set(Some(kind));
            self.controller.failed_step.set(step);
        }
    }
}

impl Drop for ReconnectSteps<'_> {
    fn drop(&mut self) {
        let step = self.controller.connect_step.try_get_untracked().flatten();
        if self.controller.dial_generation() == self.generation
            && step == Some(ConnectStep::Reaching)
        {
            self.controller.connect_step.set(None);
        }
    }
}

impl AsRef<ControllerCore<AppFailure>> for ConnectionController {
    fn as_ref(&self) -> &ControllerCore<AppFailure> {
        &self.core
    }
}

static USE_MOCK_CONNECTION_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Must run before `MuxrApp::init`; idempotent.
pub fn use_mock_connection_for_tests() {
    USE_MOCK_CONNECTION_FOR_TESTS.store(true, Ordering::Relaxed);
}

static MOCK_DIAL_FAILURES: AtomicUsize = AtomicUsize::new(0);

const MOCK_DIAL_REFUSED: &str = "mock dial refused";

const MOCK_TOKEN_REJECTED: &str = "mock token rejected";

static MOCK_DIAL_STEPS: Mutex<Option<mpsc::UnboundedReceiver<bool>>> = Mutex::new(None);

/// A mock dial that waits at each step. Dropping it unfinished refuses the dial where it stands.
pub struct SteppedDial {
    advance: mpsc::UnboundedSender<bool>,
}

impl SteppedDial {
    /// Reports the next step; after the last one, lands the dial.
    pub fn advance(&self) {
        let _ = self.advance.send(true);
    }

    /// Fails the dial where it stands, as a rejected token does.
    pub fn reject_token(self) {
        let _ = self.advance.send(false);
    }
}

/// For the next dial that is not scripted to fail; process-wide, like the holds below.
pub fn step_next_mock_dial_for_tests() -> SteppedDial {
    let (advance, stepped) = mpsc::unbounded_channel();
    *MOCK_DIAL_STEPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(stepped);
    SteppedDial { advance }
}

fn take_mock_dial_steps() -> Option<mpsc::UnboundedReceiver<bool>> {
    MOCK_DIAL_STEPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

static MOCK_RECONNECT_HOLD: Mutex<Option<oneshot::Receiver<bool>>> = Mutex::new(None);

/// Holds the next mock reconnect until released; process-wide.
pub fn hold_next_mock_reconnect_for_tests() -> HeldDial {
    let (release, held) = oneshot::channel();
    *MOCK_RECONNECT_HOLD
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(held);
    HeldDial { release }
}

fn take_mock_reconnect_hold() -> Option<oneshot::Receiver<bool>> {
    MOCK_RECONNECT_HOLD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

/// Process-wide, so a suite using it holds the serial guard; reset leftovers with `0`.
pub fn fail_next_mock_dials_for_tests(count: usize) {
    MOCK_DIAL_FAILURES.store(count, Ordering::SeqCst);
}

static MOCK_LATEST_VERSION: Mutex<Option<String>> = Mutex::new(None);

/// Process-wide, so a suite using it holds the serial guard; reset leftovers with `None`.
pub fn set_mock_latest_version_for_tests(latest: Option<&str>) {
    *MOCK_LATEST_VERSION
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = latest.map(str::to_string);
}

fn mock_latest_version() -> Option<String> {
    MOCK_LATEST_VERSION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

pub struct HeldDial {
    release: oneshot::Sender<bool>,
}

impl HeldDial {
    /// Dropping a `HeldDial` unreleased fails it.
    pub fn release(self, succeed: bool) {
        let _ = self.release.send(succeed);
    }
}

static MOCK_DIAL_HOLDS: Mutex<Vec<oneshot::Receiver<bool>>> = Mutex::new(Vec::new());

/// One handle per dial, in dial order; `0` drops any leftovers.
pub fn hold_next_mock_dials_for_tests(count: usize) -> Vec<HeldDial> {
    let mut holds = MOCK_DIAL_HOLDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    holds.clear();
    (0..count)
        .map(|_| {
            let (release, held) = oneshot::channel();
            holds.push(held);
            HeldDial { release }
        })
        .collect()
}

fn take_mock_dial_hold() -> Option<oneshot::Receiver<bool>> {
    let mut holds = MOCK_DIAL_HOLDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    (!holds.is_empty()).then(|| holds.remove(0))
}

fn take_mock_dial_failure() -> bool {
    MOCK_DIAL_FAILURES
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
            left.checked_sub(1)
        })
        .is_ok()
}

fn platform_backend() -> Arc<dyn ConnectionBackend> {
    if USE_MOCK_CONNECTION_FOR_TESTS.load(Ordering::Relaxed) {
        return Arc::new(MockConnectionBackend);
    }
    Arc::new(NetConnectionBackend::new())
}

/// Called exactly once, from `MuxrApp::init`; the route guard captures the returned `Arc`
/// rather than reading context at navigation time.
pub fn provide_connection_controller() -> Arc<ConnectionController> {
    let controller = Arc::new(ConnectionController::new(platform_backend()));
    provide_controller(Arc::clone(&controller));
    controller
}

/// Panics if called before `MuxrApp::init`.
pub fn expect_connection_controller() -> Arc<ConnectionController> {
    expect_controller::<Arc<ConnectionController>>()
}

/// Untracked: the endpoint of the server this app is connected to; `None` while nothing is.
pub fn connected_endpoint() -> Option<String> {
    let connection = frust::use_context::<Arc<ConnectionController>>()?;
    if !connection.connected.get_untracked() {
        return None;
    }
    connection
        .server_info
        .get_untracked()
        .map(|info| info.endpoint)
}

#[cfg(test)]
mod tests {
    use std::sync::Weak;
    use std::sync::atomic::AtomicUsize;

    use frust::GetUntracked;

    use super::*;

    fn target(offer_credential: bool) -> ConnectTarget {
        ConnectTarget {
            host: "mock.example".to_string(),
            port: 7777,
            trust_mode: TrustMode::NoVerification,
            label: "Mock rig".to_string(),
            offer_credential,
            token: Zeroizing::new("s3cr3t".to_string()),
            remember: true,
            fingerprint: None,
        }
    }

    fn controller() -> Arc<ConnectionController> {
        Arc::new(ConnectionController::new(Arc::new(MockConnectionBackend)))
    }

    #[test]
    fn connect_fills_server_info_and_flips_connected() {
        let controller = controller();
        controller.connect(target(false));

        assert!(controller.connected.get_untracked());
        assert!(
            !controller.connecting.get_untracked(),
            "a mock connect settles before `connect` returns"
        );
        let info = controller
            .server_info
            .get_untracked()
            .expect("connect fills server_info");
        assert_eq!(info.endpoint, "mock.example:7777");
        assert_eq!(
            info.trust_mode,
            TrustMode::NoVerification,
            "the target's posture rides through as a variant, not just a label"
        );
        assert_eq!(info.tls_label, "No verification");
        assert_eq!(info.latency_ms, MOCK_LATENCY_MS);
        assert_eq!(
            info.version, MOCK_SERVER_VERSION,
            "the strip's meta text reads the multiplexer version off here"
        );
    }

    #[test]
    fn every_wire_backend_maps_to_its_server_backend_and_label() {
        let known = [
            (Backend::Zellij, ServerBackend::Zellij, "zellij"),
            (Backend::Herdr, ServerBackend::Herdr, "herdr"),
            (Backend::Tmux, ServerBackend::Tmux, "tmux"),
            (Backend::Rex, ServerBackend::Rex, "rex"),
        ];
        for (wire, backend, label) in known {
            assert_eq!(ServerBackend::from_wire(wire as i32), Some(backend));
            assert_eq!(backend.label(), label);
        }
        assert_eq!(ServerBackend::from_wire(Backend::Unspecified as i32), None);
        assert_eq!(ServerBackend::from_wire(999), None, "an unknown value");
    }

    #[test]
    fn the_mock_publishes_one_read_write_zellij_backend_with_mouse_input() {
        let controller = controller();
        controller.connect(target(false));

        let info = controller
            .server_info
            .get_untracked()
            .expect("connect fills server_info");
        assert_eq!(info.available_backends, vec![ServerBackend::Zellij]);
        assert_eq!(
            info.backend_versions,
            vec![BackendVersion {
                backend: ServerBackend::Zellij,
                version: MOCK_ZELLIJ_VERSION.to_string(),
            }]
        );
        assert!(info.supports(CAP_MOUSE_INPUT));
        assert!(controller.supports(CAP_MOUSE_INPUT));
        assert!(
            !controller.supports(CAP_AGENTS_STREAM),
            "the mock advertises no agents stream, so screens poll"
        );
        assert!(!info.is_read_only);
        assert!(!controller.is_read_only.get_untracked());
    }

    #[test]
    fn connect_without_offer_credential_leaves_the_offer_none() {
        let controller = controller();
        controller.connect(target(false));

        assert_eq!(controller.credential_offer.get_untracked(), None);
    }

    #[test]
    fn connect_with_offer_credential_records_the_targets_label() {
        let controller = controller();
        controller.connect(target(true));

        assert_eq!(
            controller.credential_offer.get_untracked(),
            Some("Mock rig".to_string())
        );
    }

    #[test]
    fn a_read_only_login_is_never_offered_for_saving() {
        let controller = Arc::new(ConnectionController::new(Arc::new(CannedBackend {
            outcome: Mutex::new(Some(Ok(read_only_info()))),
        })));

        controller.connect(target(true));

        assert!(controller.is_read_only.get_untracked());
        assert_eq!(
            controller.credential_offer.get_untracked(),
            None,
            "an eligible target still loses the offer when the credential is read-only"
        );
    }

    #[test]
    fn accept_and_dismiss_credential_offer_both_clear_it() {
        let accepted = controller();
        accepted.connect(target(true));
        accepted.accept_credential_offer();
        assert_eq!(accepted.credential_offer.get_untracked(), None);

        let dismissed = controller();
        dismissed.connect(target(true));
        dismissed.dismiss_credential_offer();
        assert_eq!(dismissed.credential_offer.get_untracked(), None);
    }

    thread_local! {
        /// A `thread_local!` because a boxed `FnOnce()` is not `Send + Sync`; savers run on the accepting thread.
        static PENDING_SAVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    fn finish_pending_save() {
        let done = PENDING_SAVE.with_borrow_mut(Option::take);
        if let Some(done) = done {
            done();
        }
    }

    #[derive(Default)]
    struct RecordingSaver {
        saved: Mutex<Vec<(String, String)>>,
    }

    impl CredentialSaver for RecordingSaver {
        fn save_credential(&self, endpoint: String, label: String, on_done: Box<dyn FnOnce()>) {
            self.saved
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((endpoint, label));
            PENDING_SAVE.with_borrow_mut(|pending| *pending = Some(on_done));
        }
    }

    fn flag() -> (Arc<AtomicBool>, impl FnOnce() + 'static) {
        let flag = Arc::new(AtomicBool::new(false));
        let write = Arc::clone(&flag);
        (flag, move || write.store(true, Ordering::SeqCst))
    }

    #[test]
    fn accepting_runs_its_completion_only_once_the_save_settles() {
        let controller = controller();
        let saver = Arc::new(RecordingSaver::default());
        controller.set_credential_saver(Arc::clone(&saver) as Arc<dyn CredentialSaver>);
        controller.connect(target(true));

        let (done, on_done) = flag();
        controller.accept_credential_offer_with(on_done);

        assert_eq!(
            saver
                .saved
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_slice(),
            [("mock.example:7777".to_string(), "Mock rig".to_string())],
            "the live endpoint and the offer's own label reach the saver"
        );
        assert!(
            !done.load(Ordering::SeqCst),
            "the completion is the *settled* save's, not the accept's — a \
             caller that navigates from it must still be on Connect here"
        );

        finish_pending_save();
        assert!(done.load(Ordering::SeqCst), "…and fires when it settles");
    }

    #[test]
    fn every_refused_accept_still_runs_its_completion() {
        let no_offer = controller();
        let (done, on_done) = flag();
        no_offer.accept_credential_offer_with(on_done);
        assert!(done.load(Ordering::SeqCst), "no offer");

        let read_only = Arc::new(ConnectionController::new(Arc::new(CannedBackend {
            outcome: Mutex::new(Some(Ok(read_only_info()))),
        })));
        read_only.connect(target(true));
        read_only.credential_offer.set(Some("Mock rig".to_string()));
        let (done, on_done) = flag();
        read_only.accept_credential_offer_with(on_done);
        assert!(done.load(Ordering::SeqCst), "read-only session");

        let no_saver = controller();
        no_saver.connect(target(true));
        let (done, on_done) = flag();
        no_saver.accept_credential_offer_with(on_done);
        assert!(done.load(Ordering::SeqCst), "no saver installed");
    }

    /// The single-flight claim must come back, or one no-op tick wedges the heartbeat.
    #[tokio::test]
    async fn a_ping_with_no_live_client_is_a_silent_no_op_that_releases_its_claim() {
        let controller = controller();
        controller.connect(target(false));
        let before = controller.server_info.get_untracked();

        assert_eq!(
            controller.ping().await,
            None,
            "the mock has no wire to time"
        );
        assert!(
            !controller.pinging.load(Ordering::SeqCst),
            "the claim is released even on the path that measured nothing"
        );

        assert_eq!(
            controller.ping().await,
            None,
            "…so a later tick still gets past the claim"
        );
        assert_eq!(
            controller.server_info.get_untracked(),
            before,
            "an unmeasured ping publishes nothing"
        );
    }

    async fn dial_fixture(
        fixture: &crate::net::testing::MuxrdFixture,
    ) -> (Arc<ConnectionController>, ServerInfo) {
        use crate::net::testing;

        let backend = Arc::new(NetConnectionBackend::new());
        let controller = Arc::new(ConnectionController::new(
            Arc::clone(&backend) as Arc<dyn ConnectionBackend>
        ));
        let mut connect = target(false);
        connect.host = "127.0.0.1".to_string();
        connect.port = fixture.port();
        connect.trust_mode = TrustMode::Pinned;
        connect.token = Zeroizing::new(testing::AUTH_TOKEN.to_string());
        connect.fingerprint = Some(fixture.fingerprint_hex().to_string());

        let ConnectRun::Pending(work) = backend.begin_connect(connect) else {
            panic!("a real dial is never decided before it runs");
        };
        let info = work.await.expect("the fixture accepts its own pin + token");
        controller.server_info.set(Some(info.clone()));
        (controller, info)
    }

    /// Runs one real dial and returns the steps it named, with its outcome.
    async fn steps_of_a_dial(connect: ConnectTarget) -> (Vec<ConnectStep>, ConnectOutcome) {
        let (events, mut heard) = mpsc::unbounded_channel();
        let backend = NetConnectionBackend::new();
        let ConnectRun::Pending(work) =
            backend.begin_connect_reporting(connect, StepReporter(Some(events)))
        else {
            panic!("a real dial is never decided before it runs");
        };
        let outcome = work.await;
        let mut steps = Vec::new();
        while let Ok(DialEvent::Step(step)) = heard.try_recv() {
            steps.push(step);
        }
        (steps, outcome)
    }

    fn stepped_target(
        fixture: &crate::net::testing::MuxrdFixture,
        trust_mode: TrustMode,
        token: &str,
    ) -> ConnectTarget {
        let mut connect = target(false);
        connect.host = "127.0.0.1".to_string();
        connect.port = fixture.port();
        connect.trust_mode = trust_mode;
        connect.token = Zeroizing::new(token.to_string());
        connect.fingerprint = Some(fixture.fingerprint_hex().to_string());
        connect
    }

    #[tokio::test]
    async fn a_real_dial_names_verifying_only_when_the_trust_mode_verifies() {
        use crate::net::testing::{self, MuxrdFixture};

        let fixture = MuxrdFixture::start().await;
        let (steps, outcome) = steps_of_a_dial(stepped_target(
            &fixture,
            TrustMode::Pinned,
            testing::AUTH_TOKEN,
        ))
        .await;
        assert!(outcome.is_ok());
        assert_eq!(
            steps,
            [
                ConnectStep::Reaching,
                ConnectStep::Verifying,
                ConnectStep::SigningIn
            ]
        );

        let (steps, outcome) = steps_of_a_dial(stepped_target(
            &fixture,
            TrustMode::NoVerification,
            testing::AUTH_TOKEN,
        ))
        .await;
        assert!(outcome.is_ok());
        assert_eq!(steps, [ConnectStep::Reaching, ConnectStep::SigningIn]);
    }

    #[tokio::test]
    async fn a_real_dial_ends_on_the_step_that_failed() {
        use crate::net::testing::{self, MuxrdFixture};

        let fixture = MuxrdFixture::start().await;
        let (steps, outcome) =
            steps_of_a_dial(stepped_target(&fixture, TrustMode::Pinned, "not-the-token")).await;
        assert!(outcome.is_err());
        assert_eq!(steps.last(), Some(&ConnectStep::SigningIn));
        assert_eq!(
            settled(steps, outcome),
            (Some(ConnectStep::SigningIn), Some(FailureKind::Auth))
        );

        let mut wrong_pin = stepped_target(&fixture, TrustMode::Pinned, testing::AUTH_TOKEN);
        wrong_pin.fingerprint = Some("0".repeat(64));
        let (steps, outcome) = steps_of_a_dial(wrong_pin).await;
        assert!(outcome.is_err());
        assert_eq!(steps, [ConnectStep::Reaching]);
        assert_eq!(
            settled(steps, outcome),
            (Some(ConnectStep::Reaching), Some(FailureKind::Network)),
            "unclassified: the handshake error arrives as text, so a rejected certificate \
             cannot be told from an unreachable server"
        );
    }

    /// Where a controller records one dial's steps and failure.
    fn settled(
        steps: Vec<ConnectStep>,
        outcome: ConnectOutcome,
    ) -> (Option<ConnectStep>, Option<FailureKind>) {
        let controller = controller();
        for step in steps {
            controller.report_step(controller.dial_generation(), step);
        }
        controller.settle(
            controller.dial_generation(),
            outcome,
            None,
            Report::Quiet,
            |_| {},
        );
        (
            controller.failed_step.get_untracked(),
            controller.failed_kind.get_untracked(),
        )
    }

    #[tokio::test]
    async fn a_dial_stays_on_reaching_until_the_connect_returns() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let closed_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
            listener.local_addr().expect("a bound address").port()
        };

        for (port, answers) in [
            (silent.local_addr().expect("a bound address").port(), false),
            (closed_port, true),
        ] {
            let mut connect = target(false);
            connect.host = "127.0.0.1".to_string();
            connect.port = port;
            connect.trust_mode = TrustMode::System;

            let (events, mut heard) = mpsc::unbounded_channel();
            let ConnectRun::Pending(work) = NetConnectionBackend::new()
                .begin_connect_reporting(connect, StepReporter(Some(events)))
            else {
                panic!("a real dial is never decided before it runs");
            };
            let outcome = tokio::time::timeout(Duration::from_millis(500), work).await;
            assert_eq!(outcome.is_ok(), answers, "port {port}");

            let mut steps = Vec::new();
            while let Ok(DialEvent::Step(step)) = heard.try_recv() {
                steps.push(step);
            }
            assert_eq!(steps, [ConnectStep::Reaching], "port {port}");
        }
    }

    #[test]
    fn a_missing_or_malformed_pin_fails_verifying_as_trust() {
        for fingerprint in [None, Some("not-a-pin".to_string())] {
            let controller = Arc::new(ConnectionController::new(Arc::new(
                NetConnectionBackend::new(),
            )));
            let mut connect = target(false);
            connect.trust_mode = TrustMode::Pinned;
            connect.fingerprint = fingerprint;
            controller.switch_to_quiet(connect, |_| {});

            assert_eq!(
                controller.failed_step.get_untracked(),
                Some(ConnectStep::Verifying)
            );
            assert_eq!(
                controller.failed_kind.get_untracked(),
                Some(FailureKind::Trust)
            );
        }
    }

    #[tokio::test]
    async fn an_unreported_loading_step_ends_at_the_cap_unless_superseded() {
        let mut controller = ConnectionController::new(Arc::new(MockConnectionBackend));
        assert_eq!(controller.loading_cap, Duration::from_secs(10));
        controller.loading_cap = Duration::from_millis(1);
        let controller = Arc::new(controller);
        controller.connect(target(false));
        assert_eq!(
            controller.connect_step.get_untracked(),
            Some(ConnectStep::Loading)
        );

        controller
            .cap_loading(controller.dial_generation().wrapping_sub(1))
            .await;
        assert_eq!(
            controller.connect_step.get_untracked(),
            Some(ConnectStep::Loading),
            "an older attempt's cap leaves the newer one alone"
        );

        controller.cap_loading(controller.dial_generation()).await;
        assert_eq!(controller.connect_step.get_untracked(), None);
    }

    #[test]
    fn only_a_dotted_number_is_kept_as_the_newer_release() {
        let reported = |latest: &str| {
            latest_version_of(&VersionInfo {
                latest_version: latest.to_string(),
                ..Default::default()
            })
        };
        assert_eq!(reported("0.5.5").as_deref(), Some("0.5.5"));
        assert_eq!(reported(""), None);
        assert_eq!(reported("v0.5.5"), None);
        assert_eq!(reported("0.5.5 — tap here"), None);
        assert_eq!(reported(&"9".repeat(MAX_VERSION_LEN + 1)), None);
    }

    #[tokio::test]
    async fn a_connect_keeps_the_server_version_and_reports_no_update_by_default() {
        use crate::net::testing::{self, MuxrdFixture};

        let fixture = MuxrdFixture::start().await;
        let (_controller, info) = dial_fixture(&fixture).await;

        assert_eq!(info.server_version, testing::SERVER_VERSION);
        assert_eq!(info.latest_version, None);
        assert_eq!(info.update_available(), None);
    }

    #[tokio::test]
    async fn a_connect_reports_the_newer_release_the_server_names() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        fixture.report_latest_version("9.9.9");
        let (_controller, info) = dial_fixture(&fixture).await;

        assert_eq!(info.latest_version.as_deref(), Some("9.9.9"));
        assert_eq!(info.update_available(), Some("9.9.9"));
    }

    #[tokio::test]
    async fn a_ping_refreshes_what_the_server_reports_and_keeps_the_handshakes_own_facts() {
        use crate::net::testing::MuxrdFixture;

        // The server as it was at login: one backend, its version unreadable.
        let fixture = MuxrdFixture::start().await;
        fixture.report_backends(&[(Backend::Rex, "unknown")]);
        let (controller, info) = dial_fixture(&fixture).await;
        assert_eq!(info.version, "rex unknown");
        assert_eq!(info.available_backends, [ServerBackend::Rex]);

        // The server restarted under the live session: it now reads its version, serves a
        // second backend and advertises a capability.
        fixture.report_backends(&[(Backend::Rex, "1.0.1"), (Backend::Tmux, "tmux 3.5a")]);
        fixture.report_capabilities(&["agents"]);
        let measured = controller.ping().await.expect("a live connection is timed");
        let after = controller
            .server_info
            .get_untracked()
            .expect("the ping republished the facts");

        assert_eq!(after.version, "rex 1.0.1");
        assert_eq!(
            after.backend_versions,
            [
                BackendVersion {
                    backend: ServerBackend::Rex,
                    version: "1.0.1".to_string()
                },
                BackendVersion {
                    backend: ServerBackend::Tmux,
                    version: "tmux 3.5a".to_string()
                },
            ]
        );
        assert_eq!(
            after.available_backends,
            [ServerBackend::Rex, ServerBackend::Tmux]
        );
        assert!(after.supports("agents"));
        assert_eq!(after.latency_ms, measured);
        // The handshake's own facts are untouched.
        assert_eq!(
            (
                &after.endpoint,
                after.trust_mode,
                &after.tls_label,
                after.is_read_only
            ),
            (
                &info.endpoint,
                info.trust_mode,
                &info.tls_label,
                info.is_read_only
            )
        );
    }

    #[tokio::test]
    async fn a_ping_refreshes_the_release_notice_on_an_unchanged_server() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let (controller, info) = dial_fixture(&fixture).await;
        assert_eq!(info.latest_version, None);

        fixture.report_latest_version("9.9.9");
        let measured = controller.ping().await.expect("a live connection is timed");
        let after = controller
            .server_info
            .get_untracked()
            .expect("the ping republished the facts");
        assert_eq!(
            after,
            ServerInfo {
                latency_ms: measured,
                latest_version: Some("9.9.9".to_string()),
                ..info.clone()
            }
        );

        fixture.report_latest_version("");
        let measured = controller.ping().await.expect("a live connection is timed");
        assert_eq!(
            controller.server_info.get_untracked(),
            Some(ServerInfo {
                latency_ms: measured,
                ..info
            }),
            "a release that is no longer newer clears the notice"
        );
    }

    #[tokio::test]
    async fn a_ping_over_an_unchanged_server_changes_only_the_latency() {
        use crate::net::testing::{self, MuxrdFixture};

        let fixture = MuxrdFixture::start().await;
        let backend = Arc::new(NetConnectionBackend::new());
        let controller = Arc::new(ConnectionController::new(
            Arc::clone(&backend) as Arc<dyn ConnectionBackend>
        ));
        let mut connect = target(false);
        connect.host = "127.0.0.1".to_string();
        connect.port = fixture.port();
        connect.trust_mode = TrustMode::Pinned;
        connect.token = Zeroizing::new(testing::AUTH_TOKEN.to_string());
        connect.fingerprint = Some(fixture.fingerprint_hex().to_string());

        // Driven directly: `connect_with` spawns on `frust::spawn`, whose runtime a plain
        // `#[tokio::test]` lacks.
        let ConnectRun::Pending(work) = backend.begin_connect(connect) else {
            panic!("a real dial is never decided before it runs");
        };
        let info = work.await.expect("the fixture accepts its own pin + token");
        controller.server_info.set(Some(info.clone()));

        let measured = controller.ping().await.expect("a live connection is timed");
        let after = controller
            .server_info
            .get_untracked()
            .expect("the ping republished the facts");
        assert_eq!(after.latency_ms, measured);
        assert_eq!(
            after,
            ServerInfo {
                latency_ms: measured,
                ..info
            },
            "an unchanged server reports the same facts, so only the measurement moves"
        );
    }

    #[test]
    fn disconnect_clears_every_connection_scoped_signal() {
        let controller = controller();
        controller.connect(target(true));

        controller.disconnect();

        assert!(!controller.connected.get_untracked());
        assert!(!controller.connecting.get_untracked());
        assert_eq!(controller.server_info.get_untracked(), None);
        assert_eq!(controller.credential_offer.get_untracked(), None);
        assert!(!controller.is_read_only.get_untracked());
    }

    #[test]
    fn the_backend_tears_down_before_the_signals_reset() {
        let backend = Arc::new(OrderedBackend::new());
        let controller = Arc::new(ConnectionController::new(backend.clone()));
        backend.watch(&controller);
        controller.connect(target(false));

        controller.disconnect();

        assert_eq!(
            backend.connected_at_teardown(),
            Some(true),
            "the client is let go first, while the app still reads as connected"
        );
    }

    #[test]
    fn a_session_expiry_logs_out_once_however_many_times_it_is_reported() {
        let controller = controller();
        controller.connect(target(false));

        let raised = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&raised);
        let _subscription = controller
            .core()
            .failures()
            .subscribe(move |_failure: &AppFailure| {
                counter.fetch_add(1, Ordering::SeqCst);
            });

        controller.on_session_expired();
        controller.on_session_expired();
        controller.on_session_expired();

        assert!(!controller.connected.get_untracked());
        assert_eq!(
            raised.load(Ordering::SeqCst),
            1,
            "several calls failing at once must not raise several toasts"
        );
    }

    fn emitted(
        controller: &ConnectionController,
    ) -> (Arc<AtomicUsize>, clean_signals::Subscription) {
        let raised = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&raised);
        let subscription = controller
            .core()
            .failures()
            .subscribe(move |_failure: &AppFailure| {
                counter.fetch_add(1, Ordering::SeqCst);
            });
        (raised, subscription)
    }

    struct ScriptedRenewer {
        accept: bool,
        asked: Mutex<Vec<String>>,
    }

    impl ScriptedRenewer {
        fn installed(controller: &ConnectionController, accept: bool) -> Arc<Self> {
            let renewer = Arc::new(Self {
                accept,
                asked: Mutex::new(Vec::new()),
            });
            controller.set_session_renewer(Arc::clone(&renewer) as Arc<dyn SessionRenewer>);
            renewer
        }

        fn asked(&self) -> Vec<String> {
            self.asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    impl SessionRenewer for ScriptedRenewer {
        fn renew(&self, endpoint: &str) -> bool {
            self.asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(endpoint.to_string());
            self.accept
        }
    }

    #[tokio::test]
    async fn an_expiry_reported_by_a_superseded_client_is_a_no_op() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let controller =
            ConnectionController::with_live_client_for_tests(fixture.connect_pinned().await);
        let stale = fixture.connect_pinned().await;
        let renewer = ScriptedRenewer::installed(&controller, true);
        let (raised, _subscription) = emitted(&controller);

        controller.on_session_expired_for(&stale);

        assert!(controller.connected.get_untracked());
        assert_eq!(raised.load(Ordering::SeqCst), 0);
        assert!(renewer.asked().is_empty(), "a stale expiry renews nothing");
    }

    #[tokio::test]
    async fn a_live_expiry_a_renewer_takes_over_stays_connected_and_reports_nothing() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let live = fixture.connect_pinned().await;
        let controller = ConnectionController::with_live_client_for_tests(live.clone());
        let renewer = ScriptedRenewer::installed(&controller, true);
        let (raised, _subscription) = emitted(&controller);

        for _ in 0..3 {
            controller.on_session_expired_for(&live);
        }

        assert!(controller.connected.get_untracked());
        assert_eq!(raised.load(Ordering::SeqCst), 0);
        assert_eq!(
            renewer.asked(),
            [format!("127.0.0.1:{}", fixture.port())],
            "a burst of failing calls asks for one renewal, of the live endpoint"
        );
    }

    #[tokio::test]
    async fn a_live_expiry_the_renewer_declines_logs_out_once() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let live = fixture.connect_pinned().await;
        let controller = ConnectionController::with_live_client_for_tests(live.clone());
        let renewer = ScriptedRenewer::installed(&controller, false);
        let (raised, _subscription) = emitted(&controller);

        for _ in 0..3 {
            controller.on_session_expired_for(&live);
        }

        assert!(!controller.connected.get_untracked());
        assert_eq!(raised.load(Ordering::SeqCst), 1);
        assert_eq!(renewer.asked().len(), 1);
    }

    #[tokio::test]
    async fn a_live_expiry_with_no_renewer_installed_logs_out_once() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let live = fixture.connect_pinned().await;
        let controller = ConnectionController::with_live_client_for_tests(live.clone());
        let (raised, _subscription) = emitted(&controller);

        for _ in 0..3 {
            controller.on_session_expired_for(&live.clone());
        }

        assert!(!controller.connected.get_untracked());
        assert!(controller.client().is_none());
        assert_eq!(
            raised.load(Ordering::SeqCst),
            1,
            "several calls failing at once must not raise several toasts"
        );
    }

    #[tokio::test]
    async fn a_settled_dial_ends_the_renewal_so_a_later_expiry_is_offered_again() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let live = fixture.connect_pinned().await;
        let controller = ConnectionController::with_live_client_for_tests(live.clone());
        let renewer = ScriptedRenewer::installed(&controller, true);

        controller.on_session_expired_for(&live);
        controller.switch_to(target_at("127.0.0.1"), |_| {});
        controller.on_session_expired_for(&live);

        assert_eq!(renewer.asked().len(), 2);
        assert!(controller.connected.get_untracked());
    }

    fn failing_dial() -> Arc<ConnectionController> {
        Arc::new(ConnectionController::new(Arc::new(CannedBackend {
            outcome: Mutex::new(Some(Err(AppFailure::Network("down".to_string())))),
        })))
    }

    type OutcomeSlot = Arc<Mutex<Option<Result<(), AppFailure>>>>;

    fn outcome_slot() -> (OutcomeSlot, impl FnOnce(Result<(), AppFailure>) + 'static) {
        let slot = Arc::new(Mutex::new(None));
        let write = Arc::clone(&slot);
        (slot, move |outcome| {
            *write.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
        })
    }

    #[test]
    fn a_quiet_dial_hands_its_failure_to_on_done_and_emits_nothing() {
        let controller = failing_dial();
        let (raised, _subscription) = emitted(&controller);
        let (outcome, on_done) = outcome_slot();

        controller.switch_to_quiet(target(false), on_done);

        assert!(matches!(
            *outcome.lock().unwrap_or_else(PoisonError::into_inner),
            Some(Err(AppFailure::Network(_)))
        ));
        assert_eq!(raised.load(Ordering::SeqCst), 0);
        assert!(!controller.connected.get_untracked());
        assert!(!controller.connecting.get_untracked());
    }

    #[test]
    fn a_failed_switch_to_still_emits_its_failure() {
        let controller = failing_dial();
        let (raised, _subscription) = emitted(&controller);
        let (outcome, on_done) = outcome_slot();

        controller.switch_to(target(false), on_done);

        assert!(matches!(
            *outcome.lock().unwrap_or_else(PoisonError::into_inner),
            Some(Err(AppFailure::Network(_)))
        ));
        assert_eq!(raised.load(Ordering::SeqCst), 1);
    }

    fn target_at(host: &str) -> ConnectTarget {
        ConnectTarget {
            host: host.to_string(),
            ..target(false)
        }
    }

    fn recorded() -> (Arc<RecordingBackend>, Arc<ConnectionController>) {
        let backend = Arc::new(RecordingBackend::default());
        let controller = Arc::new(ConnectionController::new(
            Arc::clone(&backend) as Arc<dyn ConnectionBackend>
        ));
        (backend, controller)
    }

    fn connected_endpoint(controller: &ConnectionController) -> Option<String> {
        controller
            .server_info
            .get_untracked()
            .map(|info| info.endpoint)
    }

    fn settled_flag() -> (
        Arc<AtomicBool>,
        impl FnOnce(Result<(), AppFailure>) + 'static,
    ) {
        let (flag, set) = flag();
        (flag, move |_outcome| set())
    }

    #[test]
    fn switch_to_while_connected_disconnects_first_then_connects_the_new_host() {
        let (backend, controller) = recorded();
        controller.connect(target_at("a.example"));
        backend.clear();
        let epoch = controller.connection_epoch.get_untracked();

        let (done, on_done) = settled_flag();
        controller.switch_to(target_at("b.example"), on_done);

        assert_eq!(backend.events(), ["disconnect", "connect b.example:7777"]);
        assert!(controller.connected.get_untracked());
        assert_eq!(
            connected_endpoint(&controller).as_deref(),
            Some("b.example:7777")
        );
        assert_eq!(
            controller.connection_epoch.get_untracked(),
            epoch + 2,
            "one bump for the teardown, one for the new connection"
        );
        assert!(done.load(Ordering::SeqCst));
    }

    #[test]
    fn switch_to_while_disconnected_only_connects() {
        let (backend, controller) = recorded();
        controller.switch_to(target_at("b.example"), |_| {});

        assert_eq!(backend.events(), ["connect b.example:7777"]);
        assert_eq!(controller.connection_epoch.get_untracked(), 1);
    }

    #[test]
    fn a_dial_started_before_switch_to_settles_after_it_and_is_dropped() {
        let (backend, controller) = recorded();
        let stale = controller.next_generation();
        controller.connecting.set(true);
        controller.disconnect();
        controller.switch_to(target_at("b.example"), |_| {});
        let epoch = controller.connection_epoch.get_untracked();
        backend.clear();

        let (done, on_done) = settled_flag();
        let late = MockConnectionBackend.begin_connect(target_at("x.example"));
        let ConnectRun::Ready(outcome) = late else {
            unreachable!("the mock always answers on the spot");
        };
        controller.settle(stale, outcome, Some("X".to_string()), Report::Emit, on_done);

        assert_eq!(
            connected_endpoint(&controller).as_deref(),
            Some("b.example:7777"),
            "the late result never publishes over the switch"
        );
        assert!(controller.connected.get_untracked());
        assert_eq!(controller.connection_epoch.get_untracked(), epoch);
        assert_eq!(controller.credential_offer.get_untracked(), None);
        assert!(
            !done.load(Ordering::SeqCst),
            "a dropped dial reports nothing"
        );
        assert!(
            backend.events().is_empty(),
            "dropping it tears nothing down — the live connection is the switch's"
        );
    }

    #[test]
    fn connect_with_while_connected_is_ignored() {
        let (backend, controller) = recorded();
        controller.connect(target_at("a.example"));

        let (done, on_done) = settled_flag();
        controller.connect_with(target_at("b.example"), on_done);

        assert_eq!(backend.events(), ["connect a.example:7777"]);
        assert_eq!(
            connected_endpoint(&controller).as_deref(),
            Some("a.example:7777")
        );
        assert!(!done.load(Ordering::SeqCst));
    }

    #[test]
    fn switch_to_while_a_connect_is_in_flight_is_ignored() {
        let (backend, controller) = recorded();
        controller.connecting.set(true);

        controller.switch_to(target_at("b.example"), |_| {});

        assert!(backend.events().is_empty());
        assert!(!controller.connected.get_untracked());
    }

    #[test]
    fn the_epoch_moves_on_a_published_connect_and_on_every_disconnect() {
        let failing = Arc::new(ConnectionController::new(Arc::new(CannedBackend {
            outcome: Mutex::new(Some(Err(AppFailure::Network("down".to_string())))),
        })));
        failing.connect(target(false));
        assert_eq!(failing.connection_epoch.get_untracked(), 0, "a failure");

        let controller = controller();
        controller.connect(target(false));
        assert_eq!(controller.connection_epoch.get_untracked(), 1);
        controller.disconnect();
        assert_eq!(controller.connection_epoch.get_untracked(), 2);
    }

    #[test]
    fn lock_and_disconnect_locks_the_keyring_and_drops_the_connection() {
        use crate::features::connect::di::KeyringHandle;
        use crate::features::connect::domain::keyring::Keyring;

        let keyring = KeyringHandle::new();
        let mut unlocked = Keyring::new();
        unlocked.insert("a.example:7777", Zeroizing::new("tok".to_string()));
        keyring.publish(unlocked);
        let (backend, controller) = recorded();
        controller.connect(target_at("a.example"));

        controller.lock_and_disconnect(&keyring);

        assert!(!keyring.unlocked.get_untracked());
        assert!(keyring.endpoints().is_empty());
        assert!(!controller.connected.get_untracked());
        assert_eq!(
            backend.events().last().map(String::as_str),
            Some("disconnect")
        );
    }

    #[test]
    fn each_trust_mode_maps_onto_its_verifier() {
        let mut system = target(false);
        system.trust_mode = TrustMode::System;
        assert_eq!(trust_config_for(&system), Ok(TrustConfig::SystemCa));

        let unverified = target(false);
        assert_eq!(
            trust_config_for(&unverified),
            Ok(TrustConfig::InsecureAcceptAny),
            "no verification means no pin is ever checked"
        );

        let mut pinned = target(false);
        pinned.trust_mode = TrustMode::Pinned;
        pinned.fingerprint = Some("ab".repeat(32));
        assert_eq!(
            trust_config_for(&pinned),
            Ok(TrustConfig::PinnedSha256([0xAB; 32]))
        );
    }

    #[test]
    fn a_pinned_target_without_a_usable_pin_fails_before_dialing() {
        let backend = NetConnectionBackend::new();

        for fingerprint in [None, Some("not-hex".to_string()), Some("ab".repeat(31))] {
            let mut pinned = target(false);
            pinned.trust_mode = TrustMode::Pinned;
            pinned.fingerprint = fingerprint.clone();

            match backend.begin_connect(pinned) {
                ConnectRun::Ready(Err(AppFailure::Network(_))) => {}
                _ => panic!("a pin that cannot be parsed must never dial: {fingerprint:?}"),
            }
        }
        assert!(
            backend.client().is_none(),
            "nothing was opened, so nothing is held"
        );
    }

    #[tokio::test]
    async fn the_net_backend_logs_in_and_publishes_the_handshake() {
        use crate::net::testing::{self, MuxrdFixture};

        let fixture = MuxrdFixture::start().await;
        let backend = NetConnectionBackend::new();
        let target = ConnectTarget {
            host: "127.0.0.1".to_string(),
            port: fixture.port(),
            trust_mode: TrustMode::Pinned,
            label: "Fixture".to_string(),
            offer_credential: false,
            token: Zeroizing::new(testing::AUTH_TOKEN.to_string()),
            remember: false,
            fingerprint: Some(fixture.fingerprint_hex().to_string()),
        };

        let ConnectRun::Pending(work) = backend.begin_connect(target) else {
            panic!("a real dial is never decided before it runs");
        };
        let info = work.await.expect("the fixture accepts its own pin + token");

        assert_eq!(info.endpoint, format!("127.0.0.1:{}", fixture.port()));
        assert_eq!(info.trust_mode, TrustMode::Pinned);
        assert!(!info.is_read_only);
        assert_eq!(
            info.version, UNKNOWN_VERSION,
            "the fixture names no multiplexer, and a version is never invented"
        );
        assert!(
            backend
                .client()
                .expect("the connected client is held for the repositories")
                .has_session_token(),
            "the minted session token is installed by the flow, not by a caller"
        );

        backend.disconnect();
        assert!(backend.client().is_none());
    }

    #[tokio::test]
    async fn a_rejected_auth_token_fails_the_connect_as_an_auth_failure() {
        use clean_signals::Failure;

        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let backend = NetConnectionBackend::new();
        let target = ConnectTarget {
            host: "127.0.0.1".to_string(),
            port: fixture.port(),
            trust_mode: TrustMode::Pinned,
            label: "Fixture".to_string(),
            offer_credential: false,
            token: Zeroizing::new("not-the-fixtures-token".to_string()),
            remember: false,
            fingerprint: Some(fixture.fingerprint_hex().to_string()),
        };

        let ConnectRun::Pending(work) = backend.begin_connect(target) else {
            panic!("a real dial is never decided before it runs");
        };
        let failure = work.await.expect_err("an unknown auth token is refused");

        assert!(matches!(failure, AppFailure::Auth(_)));
        assert!(!failure.is_retryable());
        assert!(
            backend.client().is_none(),
            "a failed login leaves no connection behind"
        );
    }

    fn fixture_target(fixture: &crate::net::testing::MuxrdFixture) -> ConnectTarget {
        ConnectTarget {
            host: "127.0.0.1".to_string(),
            port: fixture.port(),
            trust_mode: TrustMode::Pinned,
            token: Zeroizing::new(crate::net::testing::AUTH_TOKEN.to_string()),
            fingerprint: Some(fixture.fingerprint_hex().to_string()),
            ..target(false)
        }
    }

    fn pending(run: ConnectRun) -> ConnectFuture {
        match run {
            ConnectRun::Pending(work) => work,
            ConnectRun::Ready(_) => panic!("a real dial is never decided before it runs"),
        }
    }

    #[tokio::test]
    async fn a_superseded_dial_never_installs_its_client() {
        use crate::net::testing::MuxrdFixture;

        let fixture = MuxrdFixture::start().await;
        let backend = NetConnectionBackend::new();

        let orphan = pending(backend.begin_connect(fixture_target(&fixture)));
        backend.disconnect();
        orphan.await.expect("the dial itself succeeds");
        assert!(backend.client().is_none(), "a teardown outranks the dial");

        let older = pending(backend.begin_connect(fixture_target(&fixture)));
        let newer = pending(backend.begin_connect(fixture_target(&fixture)));
        newer.await.expect("the newer dial lands first");
        older.await.expect("the older dial lands second");
        assert!(
            backend
                .client()
                .expect("the newer dial's client stays installed")
                .has_session_token(),
            "the older dial scrubbed only its own client, never the installed one"
        );
    }

    #[derive(Default)]
    struct RecordingBackend {
        events: Mutex<Vec<String>>,
    }

    impl RecordingBackend {
        fn log(&self) -> MutexGuard<'_, Vec<String>> {
            self.events.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn events(&self) -> Vec<String> {
            self.log().clone()
        }

        fn clear(&self) {
            self.log().clear();
        }
    }

    impl ConnectionBackend for RecordingBackend {
        fn begin_connect(&self, target: ConnectTarget) -> ConnectRun {
            self.log().push(format!("connect {}", endpoint_of(&target)));
            MockConnectionBackend.begin_connect(target)
        }

        fn disconnect(&self) {
            self.log().push("disconnect".to_string());
        }
    }

    fn read_only_info() -> ServerInfo {
        ServerInfo {
            endpoint: "mock.example:7777".to_string(),
            trust_mode: TrustMode::NoVerification,
            tls_label: TrustMode::NoVerification.label().to_string(),
            version: MOCK_SERVER_VERSION.to_string(),
            latency_ms: MOCK_LATENCY_MS,
            backend_versions: Vec::new(),
            available_backends: Vec::new(),
            capabilities: BTreeSet::new(),
            is_read_only: true,
            server_version: MOCK_MUXRD_VERSION.to_string(),
            latest_version: None,
        }
    }

    /// For the facts the mock backend never produces.
    struct CannedBackend {
        outcome: Mutex<Option<ConnectOutcome>>,
    }

    impl ConnectionBackend for CannedBackend {
        fn begin_connect(&self, _target: ConnectTarget) -> ConnectRun {
            let outcome = self
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .expect("a canned backend answers one connect");
            ConnectRun::Ready(outcome)
        }

        fn disconnect(&self) {}
    }

    /// `Weak`, so the double cannot keep the controller that owns it alive.
    struct OrderedBackend {
        controller: Mutex<Option<Weak<ConnectionController>>>,
        connected_at_teardown: Mutex<Option<bool>>,
    }

    impl OrderedBackend {
        fn new() -> Self {
            Self {
                controller: Mutex::new(None),
                connected_at_teardown: Mutex::new(None),
            }
        }

        fn watch(&self, controller: &Arc<ConnectionController>) {
            *self
                .controller
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(Arc::downgrade(controller));
        }

        fn connected_at_teardown(&self) -> Option<bool> {
            *self
                .connected_at_teardown
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        }
    }

    impl ConnectionBackend for OrderedBackend {
        fn begin_connect(&self, target: ConnectTarget) -> ConnectRun {
            MockConnectionBackend.begin_connect(target)
        }

        fn disconnect(&self) {
            let observed = self
                .controller
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .and_then(Weak::upgrade)
                .map(|controller| controller.connected.get_untracked());
            *self
                .connected_at_teardown
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = observed;
        }
    }
}
