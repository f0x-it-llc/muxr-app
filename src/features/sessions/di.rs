use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use frust::{Owner, provide_context, use_context};

use crate::connection::{ConnectionController, expect_connection_controller};
use crate::features::sessions::data::repositories::{
    GrpcSessionsRepository, MockGroupCollapseRepository, MockSessionsRepository,
    PrefsGroupCollapseRepository,
};
use crate::features::sessions::domain::repositories::{
    GroupCollapseRepository, SessionsRepository,
};
use crate::features::sessions::presentation::controllers::SessionsController;

pub type SharedSessionsRepository = Arc<dyn SessionsRepository + Send + Sync>;

pub type SharedGroupCollapseRepository = Arc<dyn GroupCollapseRepository>;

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

pub fn provide() {
    provide_context(platform_sessions_repository());
    provide_context(platform_group_collapse_repository());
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

/// Who started the shared controller: a frame, whose owner lives until its last holder leaves, or
/// a page that predates the frame and keeps its own lifetime.
enum Origin {
    Frame(Owner),
    Page,
}

struct Shared {
    sessions: ShellSessions,
    origin: Origin,
    frame: bool,
    pages: usize,
}

thread_local! {
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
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

/// A `/sessions` mount with its own controller, which a frame mounting later polls through.
pub fn offer_page_sessions(sessions: ShellSessions) {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = Some(Shared {
                sessions,
                origin: Origin::Page,
                frame: false,
                pages: 1,
            });
        }
    });
}

pub fn leave_page_sessions(controller: &Arc<SessionsController>) {
    let ended = take_if(controller, |shared| {
        shared.pages = shared.pages.saturating_sub(1);
        matches!(shared.origin, Origin::Page) || (shared.pages == 0 && !shared.frame)
    });
    if let Some(Origin::Frame(owner)) = ended {
        owner.cleanup();
    }
}

/// A mounting frame: the shared controller, or the one `start` makes when none is shared. The
/// list then polls whatever covers the page.
pub fn enter_frame_sessions(start: impl FnOnce() -> (ShellSessions, Owner)) -> ShellSessions {
    let joined = SHARED.with(|slot| {
        slot.borrow_mut().as_mut().map(|shared| {
            shared.frame = true;
            shared.sessions.clone()
        })
    });
    let sessions = match joined {
        Some(sessions) => sessions,
        None => {
            let (sessions, owner) = start();
            SHARED.with(|slot| {
                *slot.borrow_mut() = Some(Shared {
                    sessions: sessions.clone(),
                    origin: Origin::Frame(owner),
                    frame: true,
                    pages: 0,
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
        shared.frame = false;
        shared.sessions.controller.set_poll_while_covered(false);
        matches!(shared.origin, Origin::Frame(_)) && shared.pages == 0
    });
    if let Some(Origin::Frame(owner)) = ended {
        owner.cleanup();
    }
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
/// last holder left; the owner is cleaned up by the caller, outside the borrow.
fn take_if(
    controller: &Arc<SessionsController>,
    update: impl FnOnce(&mut Shared) -> bool,
) -> Option<Origin> {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        let shared = slot
            .as_mut()
            .filter(|shared| Arc::ptr_eq(&shared.sessions.controller, controller))?;
        if update(shared) {
            slot.take().map(|shared| shared.origin)
        } else {
            None
        }
    })
}
