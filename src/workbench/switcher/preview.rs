//! The switcher's preview fetch: the highlighted (or pinned) pane's last lines, read once the
//! highlight has settled. One request is ever in flight, and an answer for a pane the highlight
//! has left is dropped.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use frust::{GetUntracked, RwSignal, Set, spawn_local};

use crate::features::terminal::di::{SharedTerminalRepository, expect_terminal_repository};

use super::model::PeekRequest;

/// The highlight must rest this long before its pane is read.
pub const SETTLE: Duration = Duration::from_millis(150);
/// After a reply the pane is read once more, once the program has had time to answer.
pub const AFTER_REPLY: Duration = Duration::from_millis(600);
pub const PREVIEW_LINES: u32 = 40;
const IN_FLIGHT_POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewBody {
    /// Nothing is read: no target, or the server cannot serve pane text.
    Idle,
    Loading,
    Lines(Vec<String>),
    Failed(String),
}

#[derive(Clone)]
pub struct Preview {
    pub body: RwSignal<PreviewBody>,
    target: Rc<RefCell<Option<PeekRequest>>>,
    generation: Rc<Cell<u64>>,
    in_flight: Rc<Cell<bool>>,
    /// Resolved up front: a task has no owner to look it up under.
    repository: SharedTerminalRepository,
}

impl Preview {
    /// Call under the owner that should keep `body` alive.
    pub fn new() -> Preview {
        Preview {
            body: RwSignal::new(PreviewBody::Idle),
            target: Rc::new(RefCell::new(None)),
            generation: Rc::new(Cell::new(0)),
            in_flight: Rc::new(Cell::new(false)),
            repository: expect_terminal_repository(),
        }
    }

    pub fn repository(&self) -> SharedTerminalRepository {
        Arc::clone(&self.repository)
    }

    pub fn alive(&self) -> bool {
        self.body.try_get_untracked().is_some()
    }

    /// Forgets the target and drops whatever is pending.
    pub fn reset(&self) {
        self.generation.set(self.generation.get() + 1);
        self.target.borrow_mut().take();
        if self.alive() {
            self.body.set(PreviewBody::Idle);
        }
    }

    /// Points the preview at `target`: a repeat of the current one does nothing. The read waits
    /// for the highlight to settle; a later call before then drops it. Without `fetch` nothing
    /// is read. Writes only from a task, so a build may call it.
    pub fn follow(&self, target: Option<PeekRequest>, fetch: bool) {
        let wanted = if fetch { target } else { None };
        if *self.target.borrow() == wanted {
            return;
        }
        *self.target.borrow_mut() = wanted.clone();
        let mine = self.generation.get() + 1;
        self.generation.set(mine);
        let this = self.clone();
        spawn_local(async move {
            let Some(request) = wanted else {
                if this.alive() {
                    this.body.set(PreviewBody::Idle);
                }
                return;
            };
            if this.alive() {
                this.body.set(PreviewBody::Loading);
            }
            clean_signals::time::sleep(SETTLE).await;
            this.read(&request, mine).await;
        });
    }

    /// One more read of the current target after `delay`, unless the highlight moved on.
    pub fn refresh_after(&self, request: PeekRequest, delay: Duration) {
        let mine = self.generation.get();
        let this = self.clone();
        spawn_local(async move {
            clean_signals::time::sleep(delay).await;
            if this.target.borrow().as_ref() == Some(&request) {
                this.read(&request, mine).await;
            }
        });
    }

    async fn read(&self, request: &PeekRequest, mine: u64) {
        while self.in_flight.get() {
            clean_signals::time::sleep(IN_FLIGHT_POLL).await;
        }
        if self.generation.get() != mine {
            return;
        }
        self.in_flight.set(true);
        let answer = self
            .repository
            .pane_text_in(request.session.clone(), request.pane, false, PREVIEW_LINES)
            .await;
        self.in_flight.set(false);
        if self.generation.get() != mine || !self.alive() {
            return;
        }
        self.body.set(match answer {
            Ok(text) => PreviewBody::Lines(text.lines),
            Err(failure) => PreviewBody::Failed(failure.to_string()),
        });
    }
}

impl Default for Preview {
    fn default() -> Self {
        Preview::new()
    }
}
