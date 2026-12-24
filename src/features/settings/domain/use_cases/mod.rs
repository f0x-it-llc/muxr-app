//! One thin use case per repository method; controllers run them through `ControllerCore::run`, never `execute` directly.

pub mod create_token;
pub mod list_tokens;
pub mod load_preferences;
pub mod revoke_token;
pub mod update_appearance;
pub mod update_hint_prefs;
pub mod update_poll_prefs;
pub mod update_theme;
pub mod update_workbench_prefs;

pub use create_token::CreateToken;
pub use list_tokens::ListTokens;
pub use load_preferences::LoadPreferences;
pub use revoke_token::RevokeToken;
pub use update_appearance::UpdateAppearance;
pub use update_hint_prefs::UpdateHintPrefs;
pub use update_poll_prefs::UpdatePollPrefs;
pub use update_theme::UpdateTheme;
pub use update_workbench_prefs::UpdateWorkbenchPrefs;
