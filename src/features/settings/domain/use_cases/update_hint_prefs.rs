use std::sync::Arc;

use clean_signals::UseCase;

use crate::failure::AppFailure;
use crate::features::settings::domain::entities::HintPrefs;
use crate::features::settings::domain::repositories::PreferencesRepository;

pub struct UpdateHintPrefs {
    repo: Arc<dyn PreferencesRepository + Send + Sync>,
}

impl UpdateHintPrefs {
    pub fn new(repo: Arc<dyn PreferencesRepository + Send + Sync>) -> Self {
        Self { repo }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl UseCase for UpdateHintPrefs {
    type Params = HintPrefs;
    type Output = HintPrefs;
    type Failure = AppFailure;

    async fn execute(&self, prefs: HintPrefs) -> Result<HintPrefs, AppFailure> {
        self.repo.save_hint_prefs(prefs).await
    }
}
