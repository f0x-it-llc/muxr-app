//! The navigator's data for the life of one workbench frame: the shared sessions poller, the
//! attached terminal's tabs, the filter and the view, read back as a [`NavigatorModel`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use frust::{Get, GetUntracked, Owner, RwSignal, Set};

use crate::features::monitor::di::{VitalsSummaryController, expect_vitals_summary};
use crate::features::pro::di::{
    SharedMonitorTeaserStore, expect_monitor_teaser_store, expect_pro_controller,
};
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::controller::ProController;
use crate::features::sessions::di::{
    ShellSessions, enter_frame_sessions, is_shared_sessions, leave_frame_sessions,
};
use crate::features::sessions::presentation::pages::start_shell_sessions;

use super::model::{
    AttachedView, NavAgent, NavAgents, NavView, NavVitals, NavigatorModel, VitalsReading,
};

pub struct NavigatorSource {
    owner: Owner,
    disposed: Cell<bool>,
    sessions: RefCell<ShellSessions>,
    pub attached: RwSignal<Option<AttachedView>>,
    pub filter: RwSignal<String>,
    pub view: RwSignal<NavView>,
    summary: Arc<VitalsSummaryController>,
    pro: Arc<ProController>,
    teaser: SharedMonitorTeaserStore,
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
            attached: RwSignal::new(None),
            filter: RwSignal::new(String::new()),
            view: RwSignal::new(NavView::Sessions),
            summary: expect_vitals_summary(),
            pro: expect_pro_controller(),
            teaser: expect_monitor_teaser_store(),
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

    pub fn sessions(&self) -> ShellSessions {
        self.sessions.borrow().clone()
    }

    /// Leaves the shared poller to any page still holding it and frees the signals; idempotent.
    pub fn dispose(self: &Rc<Self>) {
        if self.disposed.replace(true) {
            return;
        }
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
        let session = view.as_ref().map(|view| view.session_id.clone());
        self.attached.set(view);
        let controller = &self.sessions.borrow().controller;
        if let Some(id) = session
            && controller.selected.get_untracked().as_deref() != Some(id.as_str())
        {
            controller.select_and_refresh_agents(&id);
        }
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

fn enter_frame() -> ShellSessions {
    let sessions = enter_frame_sessions(start_shell_sessions);
    sessions.controller.set_detail_visible(true);
    sessions
}

fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
