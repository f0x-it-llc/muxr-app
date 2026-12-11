//! [`provide`] runs once, from `crate::MuxrApp::init`, and publishes the app-scoped
//! [`TerminalRepository`]; a headless suite calls [`use_mock_terminal_for_tests`] before it runs.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use frust::{provide_context, use_context};

use crate::connection::expect_connection_controller;
use crate::features::terminal::data::repositories::{
    GrpcTerminalRepository, MockTerminalRepository,
};
use crate::features::terminal::domain::entities::AttachedView;
use crate::features::terminal::domain::repositories::TerminalRepository;

pub use crate::features::terminal::domain::entities::{
    AttachedTab, TerminalCommand, TerminalFacts,
};
pub use crate::features::terminal::presentation::pages::{run_terminal_command, terminal_facts};

/// Context lookup is by exact type, so provide and expect share this alias.
pub type SharedTerminalRepository = Arc<dyn TerminalRepository + Send + Sync>;

static USE_MOCK_TERMINAL_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Idempotent; takes effect only when called before [`provide`].
pub fn use_mock_terminal_for_tests() {
    USE_MOCK_TERMINAL_FOR_TESTS.store(true, Ordering::Relaxed);
}

pub fn provide() {
    provide_context(platform_terminal_repository());
}

fn platform_terminal_repository() -> SharedTerminalRepository {
    if USE_MOCK_TERMINAL_FOR_TESTS.load(Ordering::Relaxed) {
        return Arc::new(MockTerminalRepository::seeded());
    }
    Arc::new(GrpcTerminalRepository::new(expect_connection_controller()))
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
