//! What a mounted workbench frame lends its stage pages: whether the navigator is out, and a way
//! to show or hide it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use frust::{Get, RwSignal};

thread_local! {
    static STAGE_HOST: RefCell<Option<StageHost>> = const { RefCell::new(None) };
}

static NEXT_HOST_ID: AtomicU64 = AtomicU64::new(1);

pub const SHOW_NAVIGATOR: &str = "Show navigator";
pub const HIDE_NAVIGATOR: &str = "Hide navigator";

#[derive(Clone)]
pub struct StageHost {
    id: u64,
    pub expanded: RwSignal<bool>,
    pub reveal: Rc<dyn Fn()>,
    pub hide: Rc<dyn Fn()>,
}

/// Withdraws its registration when dropped, unless a newer frame has replaced it.
pub struct StageHostGuard(u64);

impl Drop for StageHostGuard {
    fn drop(&mut self) {
        STAGE_HOST.with(|cell| {
            let mut host = cell.borrow_mut();
            if host.as_ref().is_some_and(|host| host.id == self.0) {
                *host = None;
            }
        });
    }
}

pub fn register_stage_host(
    expanded: RwSignal<bool>,
    reveal: Rc<dyn Fn()>,
    hide: Rc<dyn Fn()>,
) -> StageHostGuard {
    let id = NEXT_HOST_ID.fetch_add(1, Ordering::Relaxed);
    STAGE_HOST.with(|cell| {
        *cell.borrow_mut() = Some(StageHost {
            id,
            expanded,
            reveal,
            hide,
        });
    });
    StageHostGuard(id)
}

pub fn stage_host() -> Option<StageHost> {
    STAGE_HOST.with(|cell| cell.borrow().clone())
}

/// The stage header's navigator button: it shows the column, or hides the one it showed.
#[derive(Clone)]
pub struct NavigatorToggle {
    pub shown: bool,
    pub press: Rc<dyn Fn()>,
}

impl NavigatorToggle {
    pub fn label(&self) -> &'static str {
        if self.shown {
            HIDE_NAVIGATOR
        } else {
            SHOW_NAVIGATOR
        }
    }
}

/// Tracked: `None` while no frame is mounted.
pub fn navigator_toggle() -> Option<NavigatorToggle> {
    stage_host().map(|host| {
        let shown = host.rail_expanded();
        NavigatorToggle {
            shown,
            press: if shown { host.hide } else { host.reveal },
        }
    })
}

impl StageHost {
    /// Tracked: false once the frame has gone.
    pub fn rail_expanded(&self) -> bool {
        self.expanded.try_get().unwrap_or(false)
    }
}
