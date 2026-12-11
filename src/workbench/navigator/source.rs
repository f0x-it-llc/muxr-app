//! The navigator's data for the life of one workbench frame: the shared sessions poller, the
//! attached terminal's tabs, the filter and the view, read back as a [`NavigatorModel`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use frust::{Get, GetUntracked, Owner, RwSignal, Set, Track, Update, WithUntracked, spawn_local};

use crate::features::monitor::di::{VitalsSummaryController, expect_vitals_summary};
use crate::features::pro::di::{
    ProController, SharedMonitorTeaserStore, expect_monitor_teaser_store, expect_pro_controller,
};
use crate::features::pro::domain::entities::ProFeature;
use crate::features::sessions::di::{
    SessionsController, ShellSessions, enter_frame_sessions, is_shared_sessions,
    leave_frame_sessions, start_shell_sessions,
};
use crate::features::terminal::di::{
    AttachedViewEvent, AttachedViewSubscription, subscribe_attached_view,
};

use super::model::{
    AttachedView, NavAgent, NavAgents, NavView, NavVitals, NavigatorModel, VitalsReading,
};

pub struct NavigatorSource {
    owner: Owner,
    disposed: Cell<bool>,
    sessions: RefCell<ShellSessions>,
    /// Bumped whenever `sessions` is re-pointed (the frame taking the list over from a page that
    /// left), so a tracked read of [`Self::sessions`] moves to the new poller's signals.
    handovers: RwSignal<u64>,
    pub attached: RwSignal<Option<AttachedView>>,
    pub filter: RwSignal<String>,
    pub view: RwSignal<NavView>,
    summary: Arc<VitalsSummaryController>,
    pro: Arc<ProController>,
    teaser: SharedMonitorTeaserStore,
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
            filter: RwSignal::new(String::new()),
            view: RwSignal::new(NavView::Sessions),
            summary: expect_vitals_summary(),
            pro: expect_pro_controller(),
            teaser: expect_monitor_teaser_store(),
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

    /// Tracked; `None` before the connection has reported its server.
    pub fn model(&self) -> Option<NavigatorModel> {
        let ShellSessions {
            controller,
            connection,
        } = self.sessions();
        let server = connection.server_info.get()?;
        let sessions = controller.sessions.get();
        let rows = match controller.agents_of.get() {
            Some(of) => controller
                .agents
                .get()
                .iter()
                .map(|agent| NavAgent::from_session_agent(&of, agent))
                .collect(),
            None => Vec::new(),
        };
        let agents = NavAgents {
            rows,
            now_unix_s: now_unix_s(),
        };
        let attached = self.attached.get();
        Some(NavigatorModel::build(
            &sessions,
            &agents,
            attached.as_ref(),
            &server,
            self.vitals(),
            &self.filter.get(),
            self.view.get(),
        ))
    }

    fn vitals(&self) -> NavVitals {
        let feature = ProFeature::ServerMonitor;
        let reading = self.summary.summary.get().map(|summary| VitalsReading {
            cpu_percent: summary.cpu_percent,
            memory_percent: summary.memory_used_fraction * 100.0,
            disk_percent: summary
                .fullest_disk
                .as_ref()
                .map(|disk| disk.used_fraction * 100.0),
        });
        NavVitals::decide(
            self.summary.available.get(),
            self.pro.can_use(feature),
            self.pro.is_deciding(feature),
            self.teaser.is_dismissed(),
            reading,
        )
    }
}

/// Deferred a tick: a write to the navigator's signals from inside the terminal's build would
/// loop it.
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

fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
