//! The sessions data for the life of one workbench frame: the shared sessions poller, handed
//! over between the frame and the pages, and the attached terminal's view.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use frust::{GetUntracked, Owner, RwSignal, Set, Track, Update, WithUntracked, spawn_local};

use crate::features::sessions::di::{
    SessionsController, ShellSessions, enter_frame_sessions, is_shared_sessions,
    leave_frame_sessions, start_shell_sessions,
};
use crate::features::terminal::di::{
    AttachedViewEvent, AttachedViewSubscription, subscribe_attached_view,
};
use crate::features::terminal::domain::entities::AttachedView;

pub struct NavigatorSource {
    owner: Owner,
    disposed: Cell<bool>,
    sessions: RefCell<ShellSessions>,
    /// Bumped when `sessions` is re-pointed, so tracked reads of [`Self::sessions`] follow.
    handovers: RwSignal<u64>,
    pub attached: RwSignal<Option<AttachedView>>,
    /// The terminal's publications, heard for as long as the source lives.
    attached_events: RefCell<Option<AttachedViewSubscription>>,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<NavigatorSource>>> = const { RefCell::new(None) };
}

impl NavigatorSource {
    /// The mounted frame's source, started on first use under a child of the ambient owner; call
    /// it where an owner is ambient (the frame's build). A page controller the frame was polling
    /// through that has since gone is replaced by the frame's own.
    pub fn ensure() -> Rc<NavigatorSource> {
        if let Some(current) = Self::current() {
            let stale = !is_shared_sessions(&current.sessions.borrow().controller);
            if stale {
                *current.sessions.borrow_mut() = enter_frame();
                current.handovers.update(|count| *count += 1);
            }
            return current;
        }
        // Outside the source's owner: the poller outlives this frame while a page still holds it.
        let sessions = enter_frame();
        let owner = Owner::new();
        let source = Rc::new(owner.with(|| NavigatorSource {
            owner: owner.clone(),
            disposed: Cell::new(false),
            sessions: RefCell::new(sessions),
            handovers: RwSignal::new(0),
            attached: RwSignal::new(None),
            attached_events: RefCell::new(Some(subscribe_attached_view(on_attached_event))),
        }));
        CURRENT.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&source)));
        source
    }

    pub fn current() -> Option<Rc<NavigatorSource>> {
        CURRENT.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|source| !source.disposed.get())
                .cloned()
        })
    }

    /// Tracked: a handover to the frame's own poller re-runs the reader.
    pub fn sessions(&self) -> ShellSessions {
        self.handovers.track();
        self.sessions.borrow().clone()
    }

    /// Leaves the shared poller to any page still holding it and frees the signals; idempotent.
    pub fn dispose(self: &Rc<Self>) {
        if self.disposed.replace(true) {
            return;
        }
        self.attached_events.borrow_mut().take();
        leave_frame_sessions(&self.sessions.borrow().controller);
        CURRENT.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_some_and(|held| Rc::ptr_eq(held, self)) {
                *slot = None;
            }
        });
        self.owner.cleanup();
    }

    /// The terminal's view of the attached session, `None` once no terminal is mounted. The
    /// attached session becomes the selection, so its agents are the ones fetched.
    pub fn follow_attached(&self, view: Option<AttachedView>) {
        if self.disposed.get() || self.attached.get_untracked() == view {
            return;
        }
        self.attached.set(view);
        self.select_attached(&self.sessions.borrow().controller);
    }

    fn select_attached(&self, controller: &Arc<SessionsController>) {
        let Some(id) = self
            .attached
            .with_untracked(|view| view.as_ref().map(|view| view.session_id.clone()))
        else {
            return;
        };
        if controller.selected.get_untracked().as_deref() != Some(id.as_str()) {
            controller.select_and_refresh_agents(&id);
        }
    }

    /// The poller the frame took over once the page it polled through left: the attached session
    /// stays the selection, and tracked readers move to its signals.
    fn adopt(&self, sessions: ShellSessions) {
        if self.disposed.get() {
            return;
        }
        sessions.controller.set_detail_visible(true);
        self.select_attached(&sessions.controller);
        *self.sessions.borrow_mut() = sessions;
        self.handovers.update(|count| *count += 1);
    }
}

/// Deferred a tick: a signal write from inside the terminal's build would loop it.
fn on_attached_event(event: AttachedViewEvent) {
    let Some(source) = NavigatorSource::current() else {
        return;
    };
    match event {
        AttachedViewEvent::Attached(view) => {
            if source.attached.get_untracked().as_ref() == Some(&view) {
                return;
            }
            spawn_local(async move { source.follow_attached(Some(view)) });
        }
        AttachedViewEvent::Withdrawn(session_id) => {
            let ours = source.attached.get_untracked().is_some_and(|view| {
                session_id
                    .as_deref()
                    .is_some_and(|id| id == view.session_id)
            });
            if ours {
                source.follow_attached(None);
            }
        }
    }
}

fn enter_frame() -> ShellSessions {
    let sessions = enter_frame_sessions(start_shell_sessions, |sessions| {
        if let Some(source) = NavigatorSource::current() {
            source.adopt(sessions);
        }
    });
    sessions.controller.set_detail_visible(true);
    sessions
}
