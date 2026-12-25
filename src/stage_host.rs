//! What a mounted workbench frame lends its stage pages: whether the sidebar is docked.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

use frust::{Get, RwSignal};

thread_local! {
    static STAGE_HOST: RefCell<Option<StageHost>> = const { RefCell::new(None) };
}

static NEXT_HOST_ID: AtomicU64 = AtomicU64::new(1);

pub const SHOW_SIDEBAR: &str = "Show sidebar";
pub const HIDE_SIDEBAR: &str = "Hide sidebar";

#[derive(Clone)]
pub struct StageHost {
    id: u64,
    pub docked: RwSignal<bool>,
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

pub fn register_stage_host(docked: RwSignal<bool>) -> StageHostGuard {
    let id = NEXT_HOST_ID.fetch_add(1, Ordering::Relaxed);
    STAGE_HOST.with(|cell| {
        *cell.borrow_mut() = Some(StageHost { id, docked });
    });
    StageHostGuard(id)
}

pub fn stage_host() -> Option<StageHost> {
    STAGE_HOST.with(|cell| cell.borrow().clone())
}

impl StageHost {
    /// Tracked: false once the frame has gone.
    pub fn sidebar_docked(&self) -> bool {
        self.docked.try_get().unwrap_or(false)
    }
}
