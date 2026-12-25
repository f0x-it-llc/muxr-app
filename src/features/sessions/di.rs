use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clean_signals::{NoParams, UseCase};
use frust::{GetUntracked, NavigatorController, Owner, provide_context, spawn_local, use_context};

use crate::AppState;

use crate::connection::{ConnectionController, ServerBackend, expect_connection_controller};
use crate::failure::AppFailure;
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::sessions::data::repositories::{
    GrpcSessionsRepository, MockGroupCollapseRepository, MockRecencyRepository,
    MockSessionsRepository, PrefsGroupCollapseRepository, PrefsRecencyRepository,
};
use crate::features::sessions::domain::entities::SessionBackend;
use crate::features::sessions::domain::repositories::{
    GroupCollapseRepository, RecencyRepository, SessionsRepository,
};
use crate::features::sessions::domain::use_cases::{KillSession, ListSessions};
pub use crate::features::sessions::presentation::controllers::SessionsController;
use crate::features::sessions::presentation::controllers::forget_killed;
pub use crate::features::sessions::presentation::pages::{
    NavigatorActions, request_goto, resolve_poll_interval, start_shell_sessions, waiting_location,
};
use crate::ui::SheetHandle;

pub type SharedSessionsRepository = Arc<dyn SessionsRepository + Send + Sync>;

pub type SharedGroupCollapseRepository = Arc<dyn GroupCollapseRepository>;

pub type SharedRecencyRepository = Arc<dyn RecencyRepository>;

static USE_MOCK_SESSIONS_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Must run before `provide`; there is no `cfg(test)` branch because `tests/*.rs` links the normal build.
pub fn use_mock_sessions_for_tests() {
    USE_MOCK_SESSIONS_FOR_TESTS.store(true, Ordering::Relaxed);
}

static USE_MOCK_GROUP_COLLAPSE_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Must run before `provide`; every harness then starts with nothing collapsed and nothing persisted.
pub fn use_mock_group_collapse_for_tests() {
    USE_MOCK_GROUP_COLLAPSE_FOR_TESTS.store(true, Ordering::Relaxed);
}

static USE_MOCK_RECENCY_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Must run before `provide`; every harness then starts with nothing opened and nothing persisted.
pub fn use_mock_recency_for_tests() {
    USE_MOCK_RECENCY_FOR_TESTS.store(true, Ordering::Relaxed);
}

pub fn provide() {
    provide_context(platform_sessions_repository());
    provide_context(platform_group_collapse_repository());
    let recency = platform_recency_repository();
    RECENCY.with(|cell| *cell.borrow_mut() = Some(recency));
}

thread_local! {
    /// Not a context value: opens and purges also come from futures, which have no owner.
    static RECENCY: RefCell<Option<SharedRecencyRepository>> = const { RefCell::new(None) };
}

fn platform_recency_repository() -> SharedRecencyRepository {
    if USE_MOCK_RECENCY_FOR_TESTS.load(Ordering::Relaxed) {
        let mock = Arc::new(MockRecencyRepository::new());
        provide_context(Arc::clone(&mock));
        return mock;
    }
    match PrefsRecencyRepository::standard() {
        Ok(repository) => Arc::new(repository),
        Err(err) => {
            // Falls back to in-memory, so nothing persists.
            log::warn!("sessions: falling back to the in-memory recency store: {err}");
            Arc::new(MockRecencyRepository::new())
        }
    }
}

/// `None` before `provide` has run.
pub fn recency_repository() -> Option<SharedRecencyRepository> {
    RECENCY.with(|cell| cell.borrow().clone())
}

pub fn note_session_opened(endpoint: &str, session_id: &str) {
    let now_ms = u64::try_from(epoch_millis()).unwrap_or(0);
    for controller in slot_controllers() {
        controller.note_opened(endpoint, session_id, now_ms);
    }
    let Some(repository) = recency_repository() else {
        return;
    };
    let (endpoint, id) = (endpoint.to_string(), session_id.to_string());
    spawn_local(async move { repository.touch(&endpoint, &id, now_ms).await });
}

/// The kill for a caller with no list of its own: once it lands, the session's recency entry for
/// `endpoint` goes and every live list reads again.
pub async fn kill_session(
    repository: SharedSessionsRepository,
    endpoint: Option<String>,
    id: String,
) -> Result<(), AppFailure> {
    KillSession::new(repository).execute(id.clone()).await?;
    let lists = slot_controllers();
    let held: Vec<&SessionsController> = lists.iter().map(Arc::as_ref).collect();
    forget_killed(&held, endpoint, id).await;
    for list in lists {
        if !list.core().is_disposed() {
            spawn_local(async move { list.refresh_background().await });
        }
    }
    Ok(())
}

/// One read of the server's sessions, counted by the multiplexer each runs on, for a page with
/// no list of its own.
pub async fn session_counts(
    repository: SharedSessionsRepository,
) -> Result<HashMap<ServerBackend, usize>, AppFailure> {
    let sessions = ListSessions::new(repository).execute(NoParams).await?;
    let mut counts = HashMap::new();
    for session in sessions {
        let backend = match session.backend {
            SessionBackend::Zellij => ServerBackend::Zellij,
            SessionBackend::Herdr => ServerBackend::Herdr,
            SessionBackend::Tmux => ServerBackend::Tmux,
            SessionBackend::Rex => ServerBackend::Rex,
        };
        *counts.entry(backend).or_insert(0) += 1;
    }
    Ok(counts)
}

pub fn forget_server_recency(endpoint: &str) {
    purge_recency(Some(endpoint.to_string()));
}

pub fn clear_recency() {
    purge_recency(None);
}

/// Spawned like the touches, so an open noted earlier is stored first; the signals wait for the
/// task because a purge may start inside a build.
fn purge_recency(endpoint: Option<String>) {
    let Some(repository) = recency_repository() else {
        return;
    };
    spawn_local(async move {
        for controller in slot_controllers() {
            controller.purge_recency(endpoint.as_deref());
        }
        match endpoint {
            Some(endpoint) => repository.remove(&endpoint).await,
            None => repository.clear().await,
        }
    });
}

/// Panics unless `provide` ran on the mock.
pub fn expect_mock_recency_repository() -> Arc<MockRecencyRepository> {
    use_context::<Arc<MockRecencyRepository>>().expect(
        "expect_mock_recency_repository: provide() must run on the mock \
         (use_mock_recency_for_tests)",
    )
}

fn platform_group_collapse_repository() -> SharedGroupCollapseRepository {
    if USE_MOCK_GROUP_COLLAPSE_FOR_TESTS.load(Ordering::Relaxed) {
        return Arc::new(MockGroupCollapseRepository::new());
    }
    match PrefsGroupCollapseRepository::standard() {
        Ok(repository) => Arc::new(repository),
        Err(err) => {
            // Falls back to in-memory, so nothing persists.
            log::warn!("cockpit: falling back to the in-memory collapse store: {err}");
            Arc::new(MockGroupCollapseRepository::new())
        }
    }
}

/// Panics before `provide` has run.
pub fn expect_group_collapse_repository() -> SharedGroupCollapseRepository {
    use_context::<SharedGroupCollapseRepository>().expect(
        "expect_group_collapse_repository: features::sessions::di::provide() must run first \
         (MuxrApp::init calls it)",
    )
}

fn platform_sessions_repository() -> SharedSessionsRepository {
    if USE_MOCK_SESSIONS_FOR_TESTS.load(Ordering::Relaxed) {
        let mock = Arc::new(MockSessionsRepository::seeded());
        provide_context(Arc::clone(&mock));
        return mock;
    }
    Arc::new(GrpcSessionsRepository::new(expect_connection_controller()))
}

/// Panics before `provide` has run.
pub fn expect_sessions_repository() -> SharedSessionsRepository {
    use_context::<SharedSessionsRepository>().expect(
        "expect_sessions_repository: features::sessions::di::provide() must run first \
         (MuxrApp::init calls it)",
    )
}

/// Panics unless `provide` ran on the mock.
pub fn expect_mock_sessions_repository() -> Arc<MockSessionsRepository> {
    use_context::<Arc<MockSessionsRepository>>().expect(
        "expect_mock_sessions_repository: provide() must run on the mock \
         (use_mock_sessions_for_tests)",
    )
}

/// The sessions controller a workbench frame and the `/sessions` page share, and the connection
/// it polls over.
#[derive(Clone)]
pub struct ShellSessions {
    pub controller: Arc<SessionsController>,
    pub connection: Arc<ConnectionController>,
}

/// Starts a frame's own poller under a new owner, a child of the ambient one, carrying over the
/// list of the controller it replaces when there is one.
pub type StartShellSessions = fn(Option<&SessionsController>) -> (ShellSessions, Owner);

/// Who started the shared controller: a frame, whose owner lives until its last holder leaves, or
/// a page that predates the frame and keeps its own lifetime.
enum Origin {
    Frame(Owner),
    Page,
}

/// A frame holding the slot, and how it takes the list over when the page whose controller it
/// polls through leaves: start its own poller under the owner it entered with, then adopt it.
struct FrameHold {
    parent: Option<Owner>,
    start: StartShellSessions,
    adopt: Rc<dyn Fn(ShellSessions)>,
}

struct Shared {
    sessions: ShellSessions,
    origin: Origin,
    frame: Option<FrameHold>,
    pages: usize,
    /// A second `/sessions` mount that started its own controller while a page's was shared (a
    /// shell replaced under the frame); it takes the slot over when that page leaves.
    successor: Option<ShellSessions>,
}

/// Who holds the shared slot, read without changing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellSessionsHolders {
    /// The frame started the shared controller (rather than a page lending its own).
    pub frame_started: bool,
    pub frame_holds: bool,
    pub pages: usize,
}

thread_local! {
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

/// The shared controller and the one waiting to succeed it.
fn slot_controllers() -> Vec<Arc<SessionsController>> {
    SHARED.with(|slot| {
        slot.borrow()
            .iter()
            .flat_map(|shared| std::iter::once(&shared.sessions).chain(&shared.successor))
            .map(|sessions| Arc::clone(&sessions.controller))
            .collect()
    })
}

/// `None` while nothing is shared.
pub fn shell_sessions_holders() -> Option<ShellSessionsHolders> {
    SHARED.with(|slot| {
        slot.borrow().as_ref().map(|shared| ShellSessionsHolders {
            frame_started: matches!(shared.origin, Origin::Frame(_)),
            frame_holds: shared.frame.is_some(),
            pages: shared.pages,
        })
    })
}

/// A `/sessions` mount joining a frame's controller rather than starting a second list poll;
/// pair it with [`leave_page_sessions`].
pub fn join_shell_sessions() -> Option<Arc<SessionsController>> {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        let shared = slot
            .as_mut()
            .filter(|shared| matches!(shared.origin, Origin::Frame(_)))?;
        shared.pages += 1;
        Some(Arc::clone(&shared.sessions.controller))
    })
}

/// A `/sessions` mount with its own controller, which a frame mounting later polls through. With
/// a page's controller already shared it waits as that page's successor.
pub fn offer_page_sessions(sessions: ShellSessions) {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        match slot.as_mut() {
            None => {
                *slot = Some(Shared {
                    sessions,
                    origin: Origin::Page,
                    frame: None,
                    pages: 1,
                    successor: None,
                });
            }
            Some(shared) if matches!(shared.origin, Origin::Page) => {
                shared.successor = Some(sessions);
            }
            Some(_) => {}
        }
    });
}

/// A page that started the shared controller leaving hands the list on without a gap: to its
/// successor when one mounted, else to a holding frame, which starts its own poller seeded from
/// this one. The page's own poll stops in this same cleanup, so no two pollers ever run.
pub fn leave_page_sessions(controller: &Arc<SessionsController>) {
    if drop_successor(controller) {
        return;
    }
    let ended = take_if(controller, |shared| {
        shared.pages = shared.pages.saturating_sub(1);
        matches!(shared.origin, Origin::Page) || (shared.pages == 0 && shared.frame.is_none())
    });
    let Some(ended) = ended else {
        return;
    };
    match ended.origin {
        Origin::Frame(owner) => owner.cleanup(),
        Origin::Page => hand_over(controller, ended.successor, ended.frame),
    }
}

fn drop_successor(controller: &Arc<SessionsController>) -> bool {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(shared) = slot.as_mut() else {
            return false;
        };
        let waiting = shared
            .successor
            .as_ref()
            .is_some_and(|successor| Arc::ptr_eq(&successor.controller, controller));
        if waiting {
            shared.successor = None;
        }
        waiting
    })
}

fn hand_over(
    from: &SessionsController,
    successor: Option<ShellSessions>,
    frame: Option<FrameHold>,
) {
    let (sessions, origin) = match (successor, &frame) {
        (Some(successor), _) => (successor, Origin::Page),
        (None, Some(hold)) => {
            let start = hold.start;
            let (sessions, owner) = match &hold.parent {
                Some(parent) => parent.with(|| start(Some(from))),
                None => start(Some(from)),
            };
            (sessions, Origin::Frame(owner))
        }
        (None, None) => return,
    };
    let adopt = frame.as_ref().map(|hold| Rc::clone(&hold.adopt));
    if adopt.is_some() {
        sessions.controller.set_poll_while_covered(true);
    }
    let pages = usize::from(matches!(origin, Origin::Page));
    SHARED.with(|slot| {
        *slot.borrow_mut() = Some(Shared {
            sessions: sessions.clone(),
            origin,
            frame,
            pages,
            successor: None,
        })
    });
    if let Some(adopt) = adopt {
        adopt(sessions);
    }
}

/// A mounting frame: the shared controller, or the one `start` makes when none is shared. The
/// list then polls whatever covers the page. `adopt` hears of the poller the frame takes over
/// when the page it polls through leaves.
pub fn enter_frame_sessions(
    start: StartShellSessions,
    adopt: impl Fn(ShellSessions) + 'static,
) -> ShellSessions {
    let mut hold = Some(FrameHold {
        parent: Owner::current(),
        start,
        adopt: Rc::new(adopt),
    });
    let joined = SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        let shared = slot.as_mut()?;
        shared.frame = hold.take();
        Some(shared.sessions.clone())
    });
    let sessions = match joined {
        Some(sessions) => sessions,
        None => {
            let (sessions, owner) = start(None);
            SHARED.with(|slot| {
                *slot.borrow_mut() = Some(Shared {
                    sessions: sessions.clone(),
                    origin: Origin::Frame(owner),
                    frame: hold.take(),
                    pages: 0,
                    successor: None,
                })
            });
            sessions
        }
    };
    sessions.controller.set_poll_while_covered(true);
    sessions
}

/// The frame going away hands the poll back to the page's own pause, ending it with no page left.
pub fn leave_frame_sessions(controller: &Arc<SessionsController>) {
    let ended = take_if(controller, |shared| {
        shared.frame = None;
        shared.sessions.controller.set_poll_while_covered(false);
        matches!(shared.origin, Origin::Frame(_)) && shared.pages == 0
    });
    if let Some(Shared {
        origin: Origin::Frame(owner),
        ..
    }) = ended
    {
        owner.cleanup();
    }
}

/// The sessions the shell holds, for a page with no list of its own.
pub fn shell_sessions() -> Option<ShellSessions> {
    SHARED.with(|slot| slot.borrow().as_ref().map(|shared| shared.sessions.clone()))
}

/// One list poll for a page that covers the list: the list's own poll holds while covered.
pub async fn refresh_covered_sessions(sessions: &ShellSessions) {
    let controller = &sessions.controller;
    if controller.core().is_disposed()
        || controller.list_may_poll()
        || controller.is_offline()
        || !sessions.connection.connected.get_untracked()
    {
        return;
    }
    // `refresh_from_poll` releases the poll claim whoever holds it, so take it as a poll would.
    controller.set_poll_while_covered(true);
    let claimed = controller.take_poll_tick();
    controller.set_poll_while_covered(false);
    if claimed {
        controller.refresh_from_poll().await;
    }
}

/// The grouped list of every session's agents on `overlays`. Call where an owner is ambient; the
/// returned opener needs none. `None` without shell sessions.
pub fn all_agents_opener(overlays: &NavigatorController<AppState>) -> Option<Rc<dyn Fn()>> {
    let actions = NavigatorActions::new(overlays, shell_sessions()?.controller);
    let overlays = overlays.clone();
    Some(Rc::new(move || actions.open_all_agents(&overlays)))
}

/// Whether `controller` is still the shared one.
pub fn is_shared_sessions(controller: &Arc<SessionsController>) -> bool {
    SHARED.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|shared| Arc::ptr_eq(&shared.sessions.controller, controller))
    })
}

/// Applies `update` to the slot when it holds `controller`, emptying it when `update` says the
/// last holder left; the caller finishes with what was taken, outside the borrow.
fn take_if(
    controller: &Arc<SessionsController>,
    update: impl FnOnce(&mut Shared) -> bool,
) -> Option<Shared> {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        let shared = slot
            .as_mut()
            .filter(|shared| Arc::ptr_eq(&shared.sessions.controller, controller))?;
        if update(shared) { slot.take() } else { None }
    })
}

thread_local! {
    /// The info sheet a Compact page last opened; it outlives a class change, so only a close ends it.
    static INFO_SHEET: RefCell<Option<(SheetHandle, String)>> = const { RefCell::new(None) };
    static INFO_SHEET_REOPEN: Cell<bool> = const { Cell::new(false) };
}

pub(in crate::features::sessions) fn track_info_sheet(sheet: SheetHandle, session_id: &str) {
    INFO_SHEET.with(|cell| *cell.borrow_mut() = Some((sheet, session_id.to_string())));
}

/// Closes the info sheet when one is still open, and names the session it was about.
pub fn close_info_sheet() -> Option<String> {
    let (sheet, session_id) = INFO_SHEET.with(|cell| cell.borrow().clone())?;
    sheet.close().then_some(session_id)
}

pub fn request_info_sheet_reopen() {
    INFO_SHEET_REOPEN.with(|flag| flag.set(true));
}

/// Taken once: the next Compact build gets `true`, the one after `false`.
pub fn take_info_sheet_reopen() -> bool {
    INFO_SHEET_REOPEN.with(|flag| flag.replace(false))
}
