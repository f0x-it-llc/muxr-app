//! [`provide`] runs once from `MuxrApp::init` and publishes the app-scoped repositories,
//! so every mount of `/settings` shares one store.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use frust::{provide_context, use_context};

use crate::connection::expect_connection_controller;
use crate::features::pro::presentation::controller::ProController;
/// A store that holds nothing between runs, for the workbench's own unit tests.
pub use crate::features::settings::data::repositories::MockPreferencesRepository;
use crate::features::settings::data::repositories::{
    GrpcAuthTokensRepository, MockAuthTokensRepository, PrefsRepository,
};
use crate::features::settings::domain::entities::Preferences;
use crate::features::settings::domain::repositories::{
    AuthTokensRepository, PreferencesRepository,
};
use crate::features::settings::presentation::controller::ThemeSelection;
pub use crate::features::settings::presentation::widgets::{
    BACK_ROW_HEIGHT as SETTINGS_BACK_ROW_HEIGHT, HEADER_HEIGHT as SETTINGS_HEADER_HEIGHT,
};
pub use crate::features::settings::presentation::workbench_prefs::{
    WorkbenchPrefsHandle, workbench_prefs, workbench_prefs_handle,
};
use crate::routes::{APP_SETTINGS_ROUTE, SETTINGS_ROUTE, TOKENS_ROUTE, settings_section_location};
use crate::ui::feedback;

/// A settings section as a search surface lists it: its title and the location that opens it.
pub struct SettingsSection {
    pub title: &'static str,
    pub location: String,
}

/// Every section the settings pages list, in their order.
pub fn settings_sections() -> [SettingsSection; 8] {
    let app = |title, key| SettingsSection {
        title,
        location: settings_section_location(APP_SETTINGS_ROUTE, key),
    };
    let server = |title, key| SettingsSection {
        title,
        location: settings_section_location(SETTINGS_ROUTE, key),
    };
    [
        app("terminal & appearance", "terminal"),
        app("behaviour", "behaviour"),
        app("muxr pro", "pro"),
        app("saved servers", "servers"),
        app("about", "about"),
        server("connection", "connection"),
        SettingsSection {
            title: "auth tokens",
            location: TOKENS_ROUTE.to_string(),
        },
        server("lock & disconnect", "lock"),
    ]
}

static USE_MOCK_AUTH_TOKENS_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Test-only; must run before `MuxrApp::init`.
pub fn use_mock_auth_tokens_for_tests() {
    USE_MOCK_AUTH_TOKENS_FOR_TESTS.store(true, Ordering::Relaxed);
}

static USE_MOCK_PREFERENCES_FOR_TESTS: AtomicBool = AtomicBool::new(false);

/// Test-only; must run before `MuxrApp::init`.
pub fn use_mock_preferences_for_tests() {
    USE_MOCK_PREFERENCES_FOR_TESTS.store(true, Ordering::Relaxed);
}

pub type SharedAuthTokensRepository = Arc<dyn AuthTokensRepository + Send + Sync>;
pub type SharedPreferencesRepository = Arc<dyn PreferencesRepository + Send + Sync>;

pub fn provide() {
    provide_context(platform_auth_tokens_repository());
    provide_context(platform_preferences_repository());
    publish_stored_feedback();
    // A phone window never reads the preference, so its load starts here, not on the first
    // tablet-class build: an unfold then finds the stored value already published.
    workbench_prefs_handle();
}

/// Runs where the Pro controller is resolved and its cached entitlement not yet refreshed, so the
/// first frame is already in the chosen theme.
pub fn provide_theme_selection(pro: Arc<ProController>) {
    provide_context(ThemeSelection::install(stored_theme_id_at_launch(), pro));
}

/// The test seam's store starts at the defaults; an unopenable store leaves the default theme.
fn stored_theme_id_at_launch() -> String {
    if USE_MOCK_PREFERENCES_FOR_TESTS.load(Ordering::Relaxed) {
        return Preferences::defaults().appearance.theme_id;
    }
    match PrefsRepository::standard() {
        Ok(repository) => repository.stored_theme_id(),
        Err(err) => {
            log::warn!("preferences: the stored theme is unreadable, keeping the default: {err}");
            Preferences::defaults().appearance.theme_id
        }
    }
}

/// The switches apply from launch, whether or not settings is ever opened.
fn publish_stored_feedback() {
    let defaults = Preferences::defaults().poll;
    let fallback = (defaults.touch_feedback, defaults.bell_notifications);
    let (touch, bell) = if USE_MOCK_PREFERENCES_FOR_TESTS.load(Ordering::Relaxed) {
        fallback
    } else {
        PrefsRepository::standard().map_or(fallback, |repository| repository.stored_feedback())
    };
    feedback::set_feedback(touch, bell);
}

fn platform_auth_tokens_repository() -> SharedAuthTokensRepository {
    if USE_MOCK_AUTH_TOKENS_FOR_TESTS.load(Ordering::Relaxed) {
        return Arc::new(MockAuthTokensRepository::seeded());
    }
    Arc::new(GrpcAuthTokensRepository::new(expect_connection_controller()))
}

fn platform_preferences_repository() -> SharedPreferencesRepository {
    if USE_MOCK_PREFERENCES_FOR_TESTS.load(Ordering::Relaxed) {
        return Arc::new(MockPreferencesRepository::seeded());
    }
    match PrefsRepository::standard() {
        Ok(repository) => Arc::new(repository),
        Err(err) => {
            // Falls back to in-memory, so nothing persists.
            log::warn!("preferences: falling back to the in-memory store: {err}");
            Arc::new(MockPreferencesRepository::first_run())
        }
    }
}

pub fn expect_auth_tokens_repository() -> SharedAuthTokensRepository {
    use_context::<SharedAuthTokensRepository>().expect(
        "expect_auth_tokens_repository: features::settings::di::provide() must run first \
         (MuxrApp::init calls it)",
    )
}

pub fn expect_theme_selection() -> Arc<ThemeSelection> {
    use_context::<Arc<ThemeSelection>>().expect(
        "expect_theme_selection: features::settings::di::provide_theme_selection() must run first \
         (MuxrApp::init calls it)",
    )
}

pub fn expect_preferences_repository() -> SharedPreferencesRepository {
    use_context::<SharedPreferencesRepository>().expect(
        "expect_preferences_repository: features::settings::di::provide() must run first \
         (MuxrApp::init calls it)",
    )
}
