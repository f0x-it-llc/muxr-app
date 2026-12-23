//! The live workbench preference the shell and app settings share: loaded once per preferences
//! store, the default until that load lands, and republished by whoever saves a change.

use std::cell::RefCell;
use std::sync::Arc;

use clean_signals::{NoParams, UseCase};
use frust::{Get, GetUntracked, Owner, RwSignal, Set, spawn_local};

use crate::features::settings::di::{SharedPreferencesRepository, expect_preferences_repository};
use crate::features::settings::domain::entities::WorkbenchPrefs;
use crate::features::settings::domain::use_cases::LoadPreferences;

#[derive(Clone, Copy)]
pub struct WorkbenchPrefsHandle(RwSignal<Option<WorkbenchPrefs>>);

impl WorkbenchPrefsHandle {
    /// Tracked, so a load or a publish rebuilds the reader.
    pub fn get(self) -> WorkbenchPrefs {
        self.0.get().unwrap_or_default()
    }

    pub fn get_untracked(self) -> WorkbenchPrefs {
        self.0.get_untracked().unwrap_or_default()
    }

    /// Settles the value: a load still in flight no longer overwrites it.
    pub fn publish(self, prefs: WorkbenchPrefs) {
        if self.0.get_untracked() != Some(prefs) {
            self.0.set(Some(prefs));
        }
    }

    fn is_live(self) -> bool {
        self.0.try_get_untracked().is_some()
    }
}

thread_local! {
    static STORE: RefCell<Option<(SharedPreferencesRepository, WorkbenchPrefsHandle)>> =
        const { RefCell::new(None) };
}

/// The default while the preferences are still loading.
pub fn workbench_prefs() -> WorkbenchPrefs {
    workbench_prefs_handle().get()
}

/// Resolve it where a reactive owner is ambient (a build, `Component::init`); the handle itself
/// is safe anywhere. A new preferences store, as a fresh app instance has, starts a fresh load.
pub fn workbench_prefs_handle() -> WorkbenchPrefsHandle {
    let repository = expect_preferences_repository();
    STORE.with(|cell| {
        if let Some((held, handle)) = cell.borrow().as_ref()
            && Arc::ptr_eq(held, &repository)
            && handle.is_live()
        {
            return *handle;
        }
        let handle = WorkbenchPrefsHandle(in_root_owner(|| RwSignal::new(None)));
        *cell.borrow_mut() = Some((Arc::clone(&repository), handle));
        load(repository, handle);
        handle
    })
}

/// Under the root owner, so the value outlives the page that first asked for it.
fn in_root_owner<T>(make: impl FnOnce() -> T) -> T {
    let Some(mut owner) = Owner::current() else {
        return make();
    };
    while let Some(parent) = owner.parent() {
        owner = parent;
    }
    owner.with(make)
}

fn load(repository: SharedPreferencesRepository, handle: WorkbenchPrefsHandle) {
    let load_preferences = LoadPreferences::new(repository);
    spawn_local(async move {
        match load_preferences.execute(NoParams).await {
            Ok(prefs) if handle.0.get_untracked().is_none() => handle.publish(prefs.workbench),
            Ok(_) => {}
            Err(err) => {
                log::warn!("workbench: the preference is unreadable, keeping it off: {err}")
            }
        }
    });
}
