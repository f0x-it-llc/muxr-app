use std::sync::Arc;

use clean_signals::UseCase;

use crate::failure::AppFailure;
use crate::features::settings::domain::repositories::PreferencesRepository;

pub struct UpdateTheme {
    repo: Arc<dyn PreferencesRepository + Send + Sync>,
}

impl UpdateTheme {
    pub fn new(repo: Arc<dyn PreferencesRepository + Send + Sync>) -> Self {
        Self { repo }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl UseCase for UpdateTheme {
    type Params = String;
    type Output = String;
    type Failure = AppFailure;

    async fn execute(&self, id: String) -> Result<String, AppFailure> {
        self.repo.save_theme_id(id).await
    }
}
