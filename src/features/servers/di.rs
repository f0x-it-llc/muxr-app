//! `servers` composition-root seam: the app-scoped [`LastSeenHandle`] ([`provide_last_seen`], optional [`use_last_seen`]) and the one [`ServersSwitcherController`] ([`provide_controller`]).
//! Both are called from `crate::MuxrApp::init`; the controller also installs a [`SwitcherRenewer`] as the connection's [`SessionRenewer`].
//! Cycle-free: switcher, connection and renewer are `Arc`s and the renewer holds the switcher as a [`Weak`].

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use frust::{NavigatorController, provide_context, spawn_local, use_context};
use frust_glyph::SwitcherBack;

use super::data::{MockLastSeenStore, PrefsLastSeenStore};
use super::domain::entities::{LastSeen, SeenServer, ServerFace, SessionGlimpse, faces_for};
use super::domain::repositories::LastSeenStore;
use super::presentation::controller::install_landing;
pub use super::presentation::controller::{
    ReconnectBanner, ServersSwitcherController, SwitchGate, update_notice_text,
};
pub use super::presentation::widgets::faces::last_seen_label;
pub use super::presentation::widgets::strip_tile::{STRIP_WIDTH, strip_tile, strip_tile_label};
use crate::AppState;
use crate::connection::{SessionRenewer, expect_connection_controller};
use crate::features::connect::di::{
    expect_credential_service, expect_keyring, expect_saved_servers, saved_servers,
};
use crate::features::connect::domain::entities::{SavedServer, epoch_millis};
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::UpgradeContext;
use crate::features::pro::presentation::widgets::upgrade_sheet::show_upgrade_sheet_for;
use crate::features::sessions::di::{clear_recency, forget_server_recency};
use crate::routes::app_nav;

/// The close ramp (320 ms, 120 ms under reduced motion) keeps painting peer cards after close; the component drops any peer the next view omits at once.
pub const PEER_TAIL: Duration = Duration::from_millis(500);

static BANNER_SUCCESS_MS: AtomicU64 = AtomicU64::new(1_500);
static BANNER_FAILURE_MS: AtomicU64 = AtomicU64::new(6_000);

pub const BANNER_CONNECTING_DELAY_MS: u64 = 400;
static BANNER_CONNECTING_MS: AtomicU64 = AtomicU64::new(BANNER_CONNECTING_DELAY_MS);

pub fn banner_connecting_delay_ms() -> u64 {
    BANNER_CONNECTING_MS.load(Ordering::Relaxed)
}

pub fn set_banner_connecting_delay_for_tests(ms: u64) {
    BANNER_CONNECTING_MS.store(ms, Ordering::Relaxed);
}

pub const UPDATE_NOTICE_DEFAULT_MS: u64 = 6_000;
static UPDATE_NOTICE_MS: AtomicU64 = AtomicU64::new(UPDATE_NOTICE_DEFAULT_MS);

pub fn update_notice_ms() -> u64 {
    UPDATE_NOTICE_MS.load(Ordering::Relaxed)
}

pub fn set_update_notice_ms_for_tests(ms: u64) {
    UPDATE_NOTICE_MS.store(ms, Ordering::Relaxed);
}

pub fn banner_success_ms() -> u64 {
    BANNER_SUCCESS_MS.load(Ordering::Relaxed)
}

pub fn banner_failure_ms() -> u64 {
    BANNER_FAILURE_MS.load(Ordering::Relaxed)
}

pub fn set_banner_timings_for_tests(success_ms: u64, failure_ms: u64) {
    BANNER_SUCCESS_MS.store(success_ms, Ordering::Relaxed);
    BANNER_FAILURE_MS.store(failure_ms, Ordering::Relaxed);
}

thread_local! {
    static SWITCHER_BACK: RefCell<Option<SwitcherBack>> = const { RefCell::new(None) };
    static INSTALLED_RENEWER: RefCell<Option<Arc<dyn SessionRenewer>>> = const { RefCell::new(None) };
    static STAGE_WAS_OPEN: Cell<bool> = const { Cell::new(false) };
    static STAGE_CLOSED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    static CLOCK_OVERRIDE: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn stage_now() -> Instant {
    CLOCK_OVERRIDE.with(Cell::get).unwrap_or_else(Instant::now)
}

/// Pins the clock so a suite can step past [`PEER_TAIL`] without sleeping.
pub fn set_stage_clock_for_tests(at: Option<Instant>) {
    CLOCK_OVERRIDE.with(|cell| cell.set(at));
}

/// Nothing rebuilds at the tail's end; the peers drop at the first build after it.
pub fn keep_peers(open: bool) -> bool {
    let now = stage_now();
    if open {
        STAGE_WAS_OPEN.with(|cell| cell.set(true));
        STAGE_CLOSED_AT.with(|cell| cell.set(None));
        return true;
    }
    if STAGE_WAS_OPEN.with(|cell| cell.replace(false)) {
        STAGE_CLOSED_AT.with(|cell| cell.set(Some(now)));
    }
    STAGE_CLOSED_AT
        .with(Cell::get)
        .is_some_and(|closed| now.saturating_duration_since(closed) < PEER_TAIL)
}

/// A stage never seen open is settled.
pub fn stage_settled() -> bool {
    if STAGE_WAS_OPEN.with(Cell::get) {
        return false;
    }
    let now = stage_now();
    STAGE_CLOSED_AT
        .with(Cell::get)
        .is_none_or(|closed| now.saturating_duration_since(closed) >= PEER_TAIL)
}

/// At most one store write per endpoint in this window; the rest wait for the next record or a flush.
pub const LAST_SEEN_WRITE_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Default)]
struct WriteState {
    last_write: BTreeMap<String, Instant>,
    pending: BTreeSet<String>,
}

struct Persistence {
    store: Arc<dyn LastSeenStore>,
    writes: Mutex<WriteState>,
}

/// What each server last showed. Backed by a [`LastSeenStore`] when one is attached: loaded once,
/// written through (debounced) and purged on `retain`/`clear`, which also purge the recorded
/// session opens.
#[derive(Clone, Default)]
pub struct LastSeenHandle {
    seen: Arc<Mutex<LastSeen>>,
    persistence: Option<Arc<Persistence>>,
}

impl LastSeenHandle {
    /// In memory only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads `store` once; a snapshot for an endpoint `keep` rejects is purged from it at once.
    pub fn with_store(store: Arc<dyn LastSeenStore>, keep: impl Fn(&str) -> bool) -> Self {
        let mut loaded = store.load();
        loaded.retain(|endpoint, _| {
            let kept = keep(endpoint);
            if !kept {
                store.remove(endpoint);
            }
            kept
        });
        Self {
            seen: Arc::new(Mutex::new(loaded)),
            persistence: Some(Arc::new(Persistence {
                store,
                writes: Mutex::new(WriteState::default()),
            })),
        }
    }

    pub fn record(&self, endpoint: &str, sessions: Vec<SessionGlimpse>) {
        self.record_at(endpoint, sessions, epoch_millis());
    }

    /// Glimpses only: the face falls back to the glimpse list, there being no page state to re-render.
    pub fn record_at(&self, endpoint: &str, sessions: Vec<SessionGlimpse>, seen_at_ms: i64) {
        self.record_seen(
            endpoint,
            SeenServer {
                glimpses: sessions,
                seen_at_ms,
                page: None,
            },
        );
    }

    pub fn record_seen(&self, endpoint: &str, seen: SeenServer) {
        self.record_seen_at(endpoint, seen, Instant::now());
    }

    /// `now` is the debounce clock: a suite passes its own instants to step past the interval.
    pub fn record_seen_at(&self, endpoint: &str, seen: SeenServer, now: Instant) {
        let Some(persistence) = &self.persistence else {
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(endpoint.to_string(), seen);
            return;
        };
        // The write lock spans the memory insert and the store call: store calls are issued in the
        // order the lock is won, so a `clear` can neither miss an earlier save nor be overtaken by it.
        {
            let mut writes = persistence
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(endpoint.to_string(), seen.clone());
            let due = writes
                .last_write
                .get(endpoint)
                .is_none_or(|at| now.saturating_duration_since(*at) >= LAST_SEEN_WRITE_INTERVAL);
            if due {
                writes.last_write.insert(endpoint.to_string(), now);
                writes.pending.remove(endpoint);
            } else {
                writes.pending.insert(endpoint.to_string());
            }
            if due {
                persistence.store.save(endpoint, &seen);
            }
        }
    }

    /// Writes every snapshot still waiting out its debounce; the background hook calls it.
    pub fn flush(&self) {
        let Some(persistence) = &self.persistence else {
            return;
        };
        let now = Instant::now();
        let mut writes = persistence
            .writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let pending: Vec<String> = std::mem::take(&mut writes.pending).into_iter().collect();
        for endpoint in &pending {
            writes.last_write.insert(endpoint.clone(), now);
        }
        // Snapshot under the write lock: a concurrent `clear` empties it before or after, never between.
        let latest = self.snapshot();
        for endpoint in pending {
            if let Some(seen) = latest.get(&endpoint) {
                persistence.store.save(&endpoint, seen);
            }
        }
    }

    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        let mut dropped = Vec::new();
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|endpoint, _| {
                let kept = keep(endpoint);
                if !kept {
                    dropped.push(endpoint.clone());
                }
                kept
            });
        for endpoint in &dropped {
            forget_server_recency(endpoint);
        }
        let Some(persistence) = &self.persistence else {
            return;
        };
        let mut writes = persistence
            .writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for endpoint in dropped {
            writes.pending.remove(&endpoint);
            writes.last_write.remove(&endpoint);
            persistence.store.remove(&endpoint);
        }
    }

    pub fn clear(&self) {
        clear_recency();
        let Some(persistence) = &self.persistence else {
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            return;
        };
        let mut writes = persistence
            .writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        *writes = WriteState::default();
        persistence.store.clear();
    }

    pub fn snapshot(&self) -> LastSeen {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

static USE_MOCK_LAST_SEEN_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Swaps the preferences store for a fresh [`MockLastSeenStore`] per `provide_last_seen`, reachable through [`mock_last_seen_store`].
pub fn use_mock_last_seen_for_tests() {
    USE_MOCK_LAST_SEEN_FOR_TESTS.store(true, Ordering::Relaxed);
}

pub fn mock_last_seen_store() -> Option<Arc<MockLastSeenStore>> {
    use_context::<Arc<MockLastSeenStore>>()
}

fn platform_store() -> Option<Arc<dyn LastSeenStore>> {
    if USE_MOCK_LAST_SEEN_FOR_TESTS.load(Ordering::Relaxed) {
        let mock = Arc::new(MockLastSeenStore::new());
        provide_context(Arc::clone(&mock));
        return Some(mock);
    }
    match PrefsLastSeenStore::standard() {
        Ok(store) => Some(Arc::new(store)),
        Err(err) => {
            log::warn!("last seen: keeping snapshots in memory only: {err}");
            None
        }
    }
}

thread_local! {
    static BACKGROUND_FLUSH: RefCell<Option<frust::AppLifecycleListener>> = const { RefCell::new(None) };
}

/// Needs `connect`'s saved servers published first: a snapshot for an endpoint no longer saved is purged at load
/// (skipped when the list is not the device's persisted one).
pub fn provide_last_seen() -> LastSeenHandle {
    let handle = match platform_store() {
        Some(store) => {
            let saved: Option<Vec<String>> = saved_servers()
                .filter(|saved| saved.is_persistent())
                .and_then(|saved| saved.list().ok())
                .map(|rows| rows.iter().map(|row| row.endpoint()).collect());
            LastSeenHandle::with_store(store, |endpoint| {
                let kept = saved
                    .as_ref()
                    .is_none_or(|rows| rows.iter().any(|row| row == endpoint));
                if !kept {
                    // The sessions feature is provided after this one, so the purge waits a turn.
                    let endpoint = endpoint.to_string();
                    spawn_local(async move { forget_server_recency(&endpoint) });
                }
                kept
            })
        }
        None => LastSeenHandle::new(),
    };
    if handle.persistence.is_some() {
        let flushing = handle.clone();
        let listener = frust::AppLifecycleListener::new().on_pause(move || flushing.flush());
        BACKGROUND_FLUSH.with(|cell| *cell.borrow_mut() = Some(listener));
    }
    provide_context(handle.clone());
    handle
}

pub fn use_last_seen() -> Option<LastSeenHandle> {
    use_context::<LastSeenHandle>()
}

/// Needs [`provide_last_seen`] and the `connect`, `pro` and connection singletons published first.
pub fn provide_controller() -> Arc<ServersSwitcherController> {
    let last_seen = use_last_seen().unwrap_or_else(provide_last_seen);
    let connection = expect_connection_controller();
    let controller = Arc::new(ServersSwitcherController::new(
        expect_saved_servers(),
        expect_credential_service(),
        Arc::clone(&connection),
        expect_pro_controller(),
        expect_keyring(),
        last_seen,
    ));
    provide_context(Arc::clone(&controller));
    let renewer: Arc<dyn SessionRenewer> = Arc::new(SwitcherRenewer::new(&controller));
    connection.set_session_renewer(Arc::clone(&renewer));
    INSTALLED_RENEWER.with(|cell| *cell.borrow_mut() = Some(renewer));
    install_landing(Rc::new(|location| app_nav().go(location)));
    // `Rc`-based, so it cannot go through `provide_context` (`Send + Sync`); kept thread-local like `routes::app_nav`.
    let closing = Arc::clone(&controller);
    SWITCHER_BACK
        .with(|cell| *cell.borrow_mut() = Some(SwitcherBack::new(move || closing.close())));
    controller
}

pub struct SwitcherRenewer {
    switcher: Weak<ServersSwitcherController>,
}

impl SwitcherRenewer {
    pub fn new(switcher: &Arc<ServersSwitcherController>) -> Self {
        Self {
            switcher: Arc::downgrade(switcher),
        }
    }
}

impl SessionRenewer for SwitcherRenewer {
    fn renew(&self, endpoint: &str) -> bool {
        let Some(switcher) = self.switcher.upgrade() else {
            return false;
        };
        switcher.live_endpoint().as_deref() == Some(endpoint) && switcher.reconnect_live()
    }
}

/// A whole-app test's seam: the mock backend's missing client keeps `on_session_expired_for` off it.
pub fn installed_session_renewer_for_tests() -> Option<Arc<dyn SessionRenewer>> {
    INSTALLED_RENEWER.with(|cell| cell.borrow().clone())
}

pub fn expect_switcher_back() -> SwitcherBack {
    SWITCHER_BACK.with(|cell| cell.borrow().clone()).expect(
        "expect_switcher_back: features::servers::di::provide_controller() must run first \
         (the shell wiring calls it from MuxrApp::init)",
    )
}

pub fn use_servers_controller() -> Option<Arc<ServersSwitcherController>> {
    use_context::<Arc<ServersSwitcherController>>()
}

/// The select path's gates for a tap from the workbench strip: unverified confirm aside, the
/// paywall and the add-server hand-off the phone switcher uses.
pub fn strip_gate(
    overlays: &NavigatorController<AppState>,
    nav: &crate::routes::Nav,
) -> SwitchGate {
    SwitchGate::standard(overlays, &expect_pro_controller(), nav)
}

/// [`strip_gate`] for the phone home's list and server sheet, which are no stage: an unlock's
/// retry runs while `/sessions` is still the phone's page.
pub fn phone_gate(
    overlays: &NavigatorController<AppState>,
    nav: &crate::routes::Nav,
) -> SwitchGate {
    let home = nav.clone();
    SwitchGate {
        home_here: Some(Rc::new(move || home.on_sessions())),
        ..strip_gate(overlays, nav)
    }
}

/// The free tier's Monitor mode opens the same upgrade sheet the vitals teaser does.
pub fn show_monitor_upgrade(overlays: &NavigatorController<AppState>) {
    show_upgrade_sheet_for(
        overlays,
        expect_pro_controller(),
        ProFeature::ServerMonitor,
        UpgradeContext {
            on_unlocked: std::rc::Rc::new(|| {}),
            server_limit: None,
        },
    );
}

/// The faces Connect's strip draws, for the route and the splash alike: the switcher's when it is provided, else `saved` as never-connected tiles.
pub fn connect_strip_faces(saved: &[SavedServer]) -> Vec<ServerFace> {
    match use_context::<Arc<ServersSwitcherController>>() {
        Some(switcher) => switcher.strip_faces(),
        None => faces_for(saved, &[], None, false, &LastSeen::new(), &BTreeMap::new()),
    }
}

pub fn expect_servers_controller() -> Arc<ServersSwitcherController> {
    use_context::<Arc<ServersSwitcherController>>().expect(
        "expect_servers_controller: features::servers::di::provide_controller() must run first \
         (the shell wiring calls it from MuxrApp::init)",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::servers::domain::entities::PageSnapshot;

    fn seen(at: i64) -> SeenServer {
        SeenServer {
            glimpses: Vec::new(),
            seen_at_ms: at,
            page: Some(Arc::new(PageSnapshot {
                sessions: Vec::new(),
                info: None,
                read_only: false,
            })),
        }
    }

    fn handle() -> (LastSeenHandle, Arc<MockLastSeenStore>) {
        let store = Arc::new(MockLastSeenStore::new());
        let handle = LastSeenHandle::with_store(store.clone(), |_| true);
        (handle, store)
    }

    #[test]
    fn a_record_writes_through_at_most_once_per_interval() {
        let (handle, store) = handle();
        let t0 = Instant::now();
        handle.record_seen_at("a:1", seen(1), t0);
        handle.record_seen_at("a:1", seen(2), t0 + Duration::from_secs(3));
        handle.record_seen_at("a:1", seen(3), t0 + Duration::from_secs(9));
        assert_eq!(store.saves(), 1);
        assert_eq!(store.stored()["a:1"].seen_at_ms, 1);
        handle.record_seen_at("a:1", seen(4), t0 + LAST_SEEN_WRITE_INTERVAL);
        assert_eq!(store.saves(), 2);
        assert_eq!(store.stored()["a:1"].seen_at_ms, 4);
        handle.record_seen_at("b:1", seen(5), t0 + Duration::from_secs(1));
        assert_eq!(store.saves(), 3, "the interval is per endpoint");
    }

    #[test]
    fn the_background_flush_writes_pending_data_once() {
        let (handle, store) = handle();
        let t0 = Instant::now();
        handle.record_seen_at("a:1", seen(1), t0);
        handle.record_seen_at("a:1", seen(2), t0 + Duration::from_secs(1));
        assert_eq!(store.saves(), 1);
        handle.flush();
        assert_eq!(store.saves(), 2);
        assert_eq!(store.stored()["a:1"].seen_at_ms, 2);
        handle.flush();
        assert_eq!(store.saves(), 2, "nothing pending the second time");
    }

    #[test]
    fn a_stored_snapshot_loads_into_a_new_handle() {
        let (handle, store) = handle();
        handle.record_seen("a:1", seen(7));
        let reloaded = LastSeenHandle::with_store(store, |_| true);
        assert_eq!(reloaded.snapshot()["a:1"].seen_at_ms, 7);
    }

    #[test]
    fn retain_and_clear_purge_the_store() {
        let (handle, store) = handle();
        handle.record_seen("a:1", seen(1));
        handle.record_seen("b:1", seen(2));
        handle.retain(|endpoint| endpoint == "a:1");
        assert_eq!(store.stored().keys().collect::<Vec<_>>(), ["a:1"]);
        handle.clear();
        assert!(store.stored().is_empty());
        assert!(handle.snapshot().is_empty());
    }

    #[test]
    fn a_save_before_clear_leaves_nothing_behind() {
        let (handle, store) = handle();
        let t0 = Instant::now();
        handle.record_seen_at("a:1", seen(1), t0);
        handle.record_seen_at("a:1", seen(2), t0 + Duration::from_secs(1));
        handle.clear();
        handle.flush();
        assert!(store.stored().is_empty());
        handle.record_seen_at("b:1", seen(3), t0 + Duration::from_secs(2));
        assert_eq!(store.stored().keys().collect::<Vec<_>>(), ["b:1"]);
    }

    #[test]
    fn an_endpoint_no_longer_saved_is_purged_at_load() {
        let store = Arc::new(MockLastSeenStore::new());
        store.save("a:1", &seen(1));
        store.save("gone:1", &seen(2));
        let handle = LastSeenHandle::with_store(store.clone(), |endpoint| endpoint == "a:1");
        assert_eq!(handle.snapshot().keys().collect::<Vec<_>>(), ["a:1"]);
        assert_eq!(store.stored().keys().collect::<Vec<_>>(), ["a:1"]);
    }
}
