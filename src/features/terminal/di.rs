//! [`provide`] runs once, from `crate::MuxrApp::init`, and publishes the app-scoped
//! [`TerminalRepository`]; a headless suite calls [`use_mock_terminal_for_tests`] before it runs.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use frust::{Owner, provide_context, spawn_local, use_context};

use crate::connection::expect_connection_controller;
use crate::features::terminal::data::feeds::grpc_pane_feed::GrpcPaneStreamFeed;
use crate::features::terminal::data::feeds::mock_pane_feed::MockPaneStreamFeed;
use crate::features::terminal::data::repositories::{
    GrpcTerminalRepository, MockTerminalRepository,
};
use crate::features::terminal::domain::entities::AttachedView;
use crate::features::terminal::domain::pane_feed::PaneStreamFeed;
use crate::features::terminal::domain::repositories::TerminalRepository;
use crate::features::terminal::presentation::controller::{LiveSession, TerminalController};

pub use crate::features::terminal::domain::entities::{
    AttachedTab, TabChip, TerminalChrome, TerminalCommand, TerminalFacts,
};
pub use crate::features::terminal::presentation::controller::FOCUS_MOVED_TOAST;
pub use crate::features::terminal::presentation::pages::{
    open_create_space_dialog, open_rename_space_dialog, run_terminal_command, switch_space,
    terminal_chrome, terminal_facts,
};

/// Context lookup is by exact type, so provide and expect share this alias.
pub type SharedTerminalRepository = Arc<dyn TerminalRepository + Send + Sync>;

pub type SharedPaneStreamFeed = Arc<dyn PaneStreamFeed + Send + Sync>;

static MOCK_PANE_STREAM_FEED: LazyLock<MockPaneStreamFeed> =
    LazyLock::new(MockPaneStreamFeed::default);

static USE_MOCK_TERMINAL_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Idempotent; takes effect only when called before [`provide`].
pub fn use_mock_terminal_for_tests() {
    USE_MOCK_TERMINAL_FOR_TESTS.store(true, Ordering::Relaxed);
}

pub fn provide() {
    provide_context(platform_terminal_repository());
    provide_context(platform_pane_stream_feed());
}

fn platform_terminal_repository() -> SharedTerminalRepository {
    if USE_MOCK_TERMINAL_FOR_TESTS.load(Ordering::Relaxed) {
        return Arc::new(MockTerminalRepository::seeded());
    }
    Arc::new(GrpcTerminalRepository::new(expect_connection_controller()))
}

fn platform_pane_stream_feed() -> SharedPaneStreamFeed {
    if USE_MOCK_TERMINAL_FOR_TESTS.load(Ordering::Relaxed) {
        return Arc::new(mock_pane_stream_feed_for_tests());
    }
    Arc::new(GrpcPaneStreamFeed::new(expect_connection_controller()))
}

/// The process-wide mock the test seam provides, for a suite to script.
#[doc(hidden)]
pub fn mock_pane_stream_feed_for_tests() -> MockPaneStreamFeed {
    MOCK_PANE_STREAM_FEED.clone()
}

/// Panics if called before `MuxrApp::init` has run.
pub fn expect_pane_stream_feed() -> SharedPaneStreamFeed {
    use_context::<SharedPaneStreamFeed>()
        .expect("expect_pane_stream_feed: features::terminal::di::provide() must run first")
}

/// Panics if called before `MuxrApp::init` has run.
pub fn expect_terminal_repository() -> SharedTerminalRepository {
    use_context::<SharedTerminalRepository>().expect(
        "expect_terminal_repository: features::terminal::di::provide() must run first \
         (MuxrApp::init calls it)",
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachedViewEvent {
    Attached(AttachedView),
    /// A terminal unmounted from this session; a successor may already have published.
    Withdrawn(Option<String>),
}

type AttachedListener = Rc<dyn Fn(AttachedViewEvent)>;

thread_local! {
    static ATTACHED_LISTENERS: RefCell<Vec<(u64, AttachedListener)>> =
        const { RefCell::new(Vec::new()) };
    static NEXT_LISTENER_ID: RefCell<u64> = const { RefCell::new(1) };
}

pub struct AttachedViewSubscription(u64);

impl Drop for AttachedViewSubscription {
    fn drop(&mut self) {
        // At thread exit the list may be gone already.
        let _ = ATTACHED_LISTENERS
            .try_with(|listeners| listeners.borrow_mut().retain(|(id, _)| *id != self.0));
    }
}

pub fn subscribe_attached_view(
    listener: impl Fn(AttachedViewEvent) + 'static,
) -> AttachedViewSubscription {
    let id = NEXT_LISTENER_ID.with(|next| {
        let mut next = next.borrow_mut();
        let id = *next;
        *next += 1;
        id
    });
    ATTACHED_LISTENERS.with(|listeners| listeners.borrow_mut().push((id, Rc::new(listener))));
    AttachedViewSubscription(id)
}

fn notify_attached(event: AttachedViewEvent) {
    let listeners: Vec<AttachedListener> = ATTACHED_LISTENERS.with(|listeners| {
        listeners
            .borrow()
            .iter()
            .map(|(_, listener)| Rc::clone(listener))
            .collect()
    });
    for listener in listeners {
        listener(event.clone());
    }
}

pub(crate) fn publish_attached_view(view: AttachedView) {
    notify_attached(AttachedViewEvent::Attached(view));
}

pub(crate) fn withdraw_attached_view(session_id: Option<&str>) {
    notify_attached(AttachedViewEvent::Withdrawn(session_id.map(str::to_string)));
}

/// How long a parked terminal waits for the remounted page before it is stopped.
const PARK_BOUND: Duration = Duration::from_secs(2);

/// What one mounted terminal page owns: the owner holds the controller's signals, the pump and
/// the polls, so handing it to the next page keeps all of them running.
pub(crate) struct Holding {
    pub session: Option<String>,
    /// The shell placement the page mounted under; a park from another one is never adopted.
    pub placement: u64,
    pub owner: RefCell<Option<Owner>>,
    pub controller: Arc<TerminalController>,
    pub live: RefCell<Option<Rc<LiveSession>>>,
    /// The swap epoch it mounted in: only a page mounted before the latest announced swap may be
    /// taken over, so a page that itself adopted one never hands it on a second time.
    pub born: Cell<u64>,
}

thread_local! {
    static SWAPPING: Cell<bool> = const { Cell::new(false) };
    static SWAP_EPOCH: Cell<u64> = const { Cell::new(0) };
    static MOUNTED: RefCell<Vec<Weak<Holding>>> = const { RefCell::new(Vec::new()) };
    static PARKED: RefCell<Vec<(u64, Rc<Holding>)>> = const { RefCell::new(Vec::new()) };
    static NEXT_PARK: Cell<u64> = const { Cell::new(1) };
}

pub(crate) fn register_mounted(holding: &Rc<Holding>) {
    holding.born.set(SWAP_EPOCH.with(Cell::get));
    MOUNTED.with(|mounted| {
        let mut mounted = mounted.borrow_mut();
        mounted.retain(|held| held.strong_count() > 0);
        mounted.push(Rc::downgrade(holding));
    });
}

/// Called by the shell page when it swaps arrangement: until the executor next polls, a terminal
/// unmounting parks instead of stopping, and one mounting takes over the unmounting page's state.
pub fn announce_arrangement_swap() {
    SWAPPING.with(|swapping| swapping.set(true));
    SWAP_EPOCH.with(|epoch| epoch.set(epoch.get() + 1));
    spawn_local(async {
        let _ = SWAPPING.try_with(|swapping| swapping.set(false));
    });
}

pub(crate) fn arrangement_swap_announced() -> bool {
    SWAPPING.try_with(Cell::get).unwrap_or(false)
}

/// Each unmounting page parks its own state, so stacked pages of one session keep one state per
/// page; a park is adopted by the next terminal for its session or stopped after [`PARK_BOUND`].
pub(crate) fn park_terminal(parked: Rc<Holding>) {
    let token = NEXT_PARK.with(|next| {
        let token = next.get();
        next.set(token + 1);
        token
    });
    PARKED.with(|slot| slot.borrow_mut().push((token, parked)));
    spawn_local(async move {
        clean_signals::time::sleep(PARK_BOUND).await;
        let expired = PARKED.try_with(|slot| {
            let mut slot = slot.borrow_mut();
            let at = slot.iter().position(|(held, _)| *held == token)?;
            Some(slot.remove(at))
        });
        if let Ok(Some((_, parked))) = expired {
            stop_parked(&parked);
        }
    });
}

/// The state of this session's terminal, from the park slot or from the page still unmounting
/// when a swap is announced; the page it came from no longer stops it.
pub(crate) fn adopt_terminal(
    session: &Option<String>,
    placement: u64,
) -> Option<(Owner, Rc<Holding>)> {
    let parked = PARKED.with(|slot| {
        let mut slot = slot.borrow_mut();
        let at = slot.iter().position(|(_, held)| held.session == *session)?;
        Some(slot.remove(at).1)
    });
    // A park from another shell is stale however well the session matches.
    let parked = match parked {
        Some(held) if held.placement != placement => {
            stop_parked(&held);
            None
        }
        other => other,
    };
    let held = parked.or_else(|| {
        if !arrangement_swap_announced() {
            return None;
        }
        MOUNTED.with(|mounted| {
            mounted
                .borrow()
                .iter()
                .filter_map(Weak::upgrade)
                .find(|held| {
                    held.session == *session
                        && held.placement == placement
                        && held.born.get() < SWAP_EPOCH.with(Cell::get)
                        && held.owner.borrow().is_some()
                })
        })
    })?;
    let owner = held.owner.borrow_mut().take()?;
    Some((owner, held))
}

/// Stops every parked terminal the way an unmount does.
pub fn discard_parked_terminal() {
    let parked = PARKED.try_with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    for (_, parked) in parked.unwrap_or_default() {
        stop_parked(&parked);
    }
}

pub(crate) fn stop_parked(held: &Holding) {
    if let Some(owner) = held.owner.borrow_mut().take() {
        owner.cleanup();
    }
    held.live.borrow_mut().take();
}

static LIVE_OPENED: AtomicUsize = AtomicUsize::new(0);
static LIVE_CLOSED: AtomicUsize = AtomicUsize::new(0);
static LIVE_STOPPED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn note_live_opened() {
    LIVE_OPENED.fetch_add(1, Ordering::Relaxed);
}

/// A live session's feed and pump were dropped.
pub(crate) fn note_live_closed() {
    LIVE_CLOSED.fetch_add(1, Ordering::Relaxed);
}

/// A live session's owner was cleaned up, which sets its pump's stop flag.
pub(crate) fn note_live_stopped() {
    LIVE_STOPPED.fetch_add(1, Ordering::Relaxed);
}

/// Process-wide `(opened, closed, stopped)` counts of live sessions: feeds opened, feeds dropped,
/// pumps stopped.
#[doc(hidden)]
pub fn live_counts_for_tests() -> (usize, usize, usize) {
    (
        LIVE_OPENED.load(Ordering::Relaxed),
        LIVE_CLOSED.load(Ordering::Relaxed),
        LIVE_STOPPED.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::features::sessions::data::repositories::MockSessionsRepository;
    use crate::features::settings::data::repositories::MockPreferencesRepository;

    fn holding(session: &str, placement: u64) -> Rc<Holding> {
        let controller = Arc::new(TerminalController::new(
            Arc::new(MockTerminalRepository::seeded()),
            Arc::new(MockSessionsRepository::seeded()),
            Arc::new(MockPreferencesRepository::seeded()),
            Some(session.to_string()),
        ));
        Rc::new(Holding {
            session: Some(session.to_string()),
            placement,
            owner: RefCell::new(Some(Owner::new())),
            controller,
            live: RefCell::new(None),
            born: Cell::new(0),
        })
    }

    fn park(held: &Rc<Holding>, token: u64) {
        PARKED.with(|slot| slot.borrow_mut().push((token, Rc::clone(held))));
    }

    #[test]
    fn a_park_from_another_shell_placement_is_stopped_not_adopted() {
        let parked = holding("zellij:dev", 1);
        park(&parked, 99);

        let session = Some("zellij:dev".to_string());
        assert!(adopt_terminal(&session, 2).is_none(), "refused");
        assert!(parked.owner.borrow().is_none(), "and stopped");
        assert!(PARKED.with(|slot| slot.borrow().is_empty()), "slot emptied");
    }

    #[test]
    fn a_park_from_the_same_shell_placement_is_adopted() {
        let parked = holding("zellij:dev", 3);
        park(&parked, 100);

        let session = Some("zellij:dev".to_string());
        let (_, held) = adopt_terminal(&session, 3).expect("adopted");
        assert!(Rc::ptr_eq(&held, &parked));
    }

    #[test]
    fn stacked_pages_of_one_session_each_take_their_own_park() {
        let (first, second) = (holding("zellij:dev", 1), holding("zellij:dev", 1));
        park(&first, 1);
        park(&second, 2);

        let session = Some("zellij:dev".to_string());
        let (_, one) = adopt_terminal(&session, 1).expect("first adopted");
        let (_, two) = adopt_terminal(&session, 1).expect("second adopted");
        assert!(!Rc::ptr_eq(&one, &two), "one park per page");
        assert!(
            adopt_terminal(&session, 1).is_none(),
            "nothing left to share"
        );
    }

    #[test]
    fn a_page_that_adopted_in_a_swap_is_not_adopted_from_in_the_same_swap() {
        let session = Some("zellij:dev".to_string());
        let old = holding("zellij:dev", 4);
        register_mounted(&old);
        SWAPPING.with(|swapping| swapping.set(true));
        SWAP_EPOCH.with(|epoch| epoch.set(epoch.get() + 1));

        let adopter = holding("zellij:dev", 4);
        let (owner, _) = adopt_terminal(&session, 4).expect("the old page's state");
        *adopter.owner.borrow_mut() = Some(owner);
        register_mounted(&adopter);

        assert!(
            adopt_terminal(&session, 4).is_none(),
            "a second page of the swap gets its own state, never the first one's"
        );
        assert!(
            adopter.owner.borrow().is_some(),
            "and the first keeps its owner"
        );
        SWAPPING.with(|swapping| swapping.set(false));
    }
}
