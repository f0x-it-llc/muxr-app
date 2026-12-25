//! The tablet workbench: a persistent rail beside a stage. `mode` and `state` are framework-free,
//! `shell` is the frame `shell_page` mounts, and `stage` holds the session's tab bar and status
//! line; the other modules feed the navigator column, the switcher and the map.

pub mod commands;
pub mod icons;
pub mod inspector;
pub mod map;
pub mod mode;
pub mod navigator;
pub mod needs_you;
pub mod presentation;
pub mod rail;
pub mod server_menu;
pub mod shell;
pub mod sidebar;
pub mod stage;
pub mod state;
pub mod status;
pub mod strip;
pub mod switcher;

/// The workbench needs both the preference and a tablet-class window.
pub fn workbench_enabled(prefs_enabled: bool, is_tablet: bool) -> bool {
    prefs_enabled && is_tablet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workbench_needs_the_preference_and_a_tablet() {
        assert!(workbench_enabled(true, true));
        assert!(!workbench_enabled(true, false));
        assert!(!workbench_enabled(false, true));
        assert!(!workbench_enabled(false, false));
    }
}
