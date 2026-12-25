//! The live workbench preference the shell and app settings share: loaded once per preferences
//! store, the default until that load lands, and republished by whoever saves a change.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use clean_signals::{NoParams, UseCase};
use frust::{Get, GetUntracked, Owner, RwSignal, Set, spawn_local};

use crate::features::settings::di::{SharedPreferencesRepository, expect_preferences_repository};
use crate::features::settings::domain::entities::WorkbenchPrefs;
use crate::features::settings::domain::use_cases::{LoadPreferences, UpdateWorkbenchPrefs};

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

    /// Settles the value: a load or a save still in flight no longer overwrites it.
    pub fn publish(self, prefs: WorkbenchPrefs) {
        REVISION.set(REVISION.get() + 1);
        if self.0.get_untracked() != Some(prefs) {
            self.0.set(Some(prefs));
        }
    }

    /// The workbench's one way to save the preference: it applies at once, the store catches up,
    /// and what it answers is the live value unless something newer was published meanwhile.
    pub fn save(self, repository: SharedPreferencesRepository, next: WorkbenchPrefs) {
        self.publish(next);
        let save = UpdateWorkbenchPrefs::new(repository);
        let revision = REVISION.get();
        spawn_local(async move {
            save_workbench(
                &save,
                next,
                revision,
                || REVISION.get(),
                |stored| {
                    self.publish(stored);
                },
            )
            .await;
        });
    }

    fn is_live(self) -> bool {
        self.0.try_get_untracked().is_some()
    }
}

thread_local! {
    /// Counts publishes, so a save can tell whether its answer is still the newest word.
    static REVISION: Cell<u64> = const { Cell::new(0) };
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

async fn save_workbench(
    save: &UpdateWorkbenchPrefs,
    next: WorkbenchPrefs,
    revision: u64,
    latest: impl FnOnce() -> u64,
    publish: impl FnOnce(WorkbenchPrefs),
) {
    match save.execute(next).await {
        Ok(stored) if latest() == revision => publish(stored),
        Ok(_) => {}
        Err(err) => log::warn!("workbench: the preference was not saved: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::settings::di::MockPreferencesRepository;
    use crate::features::settings::domain::entities::{RailMemory, RailState};

    #[test]
    fn a_late_answer_to_an_older_save_never_republishes() {
        let shared: SharedPreferencesRepository = Arc::new(MockPreferencesRepository::seeded());
        let save = UpdateWorkbenchPrefs::new(shared);
        let first = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Shown, RailState::Hidden),
            ..WorkbenchPrefs::default()
        };
        let second = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
            ..WorkbenchPrefs::default()
        };
        let live = Cell::new(second);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a current-thread runtime");
        runtime.block_on(async {
            // The second change answers first; the first answers late and must not republish.
            save_workbench(&save, second, 2, || 2, |stored| live.set(stored)).await;
            save_workbench(&save, first, 1, || 2, |stored| live.set(stored)).await;
        });
        assert_eq!(live.get(), second);
    }
}
