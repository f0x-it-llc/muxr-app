use std::sync::Arc;

use clean_signals::UseCase;

use crate::failure::AppFailure;
use crate::features::settings::domain::entities::WorkbenchPrefs;
use crate::features::settings::domain::repositories::PreferencesRepository;

pub struct UpdateWorkbenchPrefs {
    repo: Arc<dyn PreferencesRepository + Send + Sync>,
}

impl UpdateWorkbenchPrefs {
    pub fn new(repo: Arc<dyn PreferencesRepository + Send + Sync>) -> Self {
        Self { repo }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl UseCase for UpdateWorkbenchPrefs {
    type Params = WorkbenchPrefs;
    type Output = WorkbenchPrefs;
    type Failure = AppFailure;

    async fn execute(&self, prefs: WorkbenchPrefs) -> Result<WorkbenchPrefs, AppFailure> {
        self.repo.save_workbench_prefs(prefs).await
    }
}
