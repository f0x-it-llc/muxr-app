//! What a mounted workbench frame lends its stage pages: whether the navigator is out, and a way
//! to ask for it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use frust::{Get, RwSignal};

thread_local! {
    static STAGE_HOST: RefCell<Option<StageHost>> = const { RefCell::new(None) };
}

static NEXT_HOST_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct StageHost {
    id: u64,
    pub expanded: RwSignal<bool>,
    pub reveal: Rc<dyn Fn()>,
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

pub fn register_stage_host(expanded: RwSignal<bool>, reveal: Rc<dyn Fn()>) -> StageHostGuard {
    let id = NEXT_HOST_ID.fetch_add(1, Ordering::Relaxed);
    STAGE_HOST.with(|cell| {
        *cell.borrow_mut() = Some(StageHost {
            id,
            expanded,
            reveal,
        });
    });
    StageHostGuard(id)
}

pub fn stage_host() -> Option<StageHost> {
    STAGE_HOST.with(|cell| cell.borrow().clone())
}

/// Tracked: the reveal while the navigator is not out.
pub fn navigator_reveal() -> Option<Rc<dyn Fn()>> {
    stage_host()
        .filter(|host| !host.rail_expanded())
        .map(|host| host.reveal)
}

impl StageHost {
    /// Tracked: false once the frame has gone.
    pub fn rail_expanded(&self) -> bool {
        self.expanded.try_get().unwrap_or(false)
    }
}
