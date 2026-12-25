//! Which stage mode a route belongs to, and the route a mode opens.

use crate::routes::{
    APP_SETTINGS_ROUTE, MONITOR_CPU_ROUTE, MONITOR_DISKS_ROUTE, MONITOR_MEMORY_ROUTE,
    MONITOR_NETWORK_ROUTE, MONITOR_PROCESSES_ROUTE, MONITOR_ROUTE, Nav, SESSIONS_ROUTE,
    SETTINGS_ROUTE, TERMINAL_ROUTE, THEME_CREDITS_ROUTE, THEME_ROUTE, TOKENS_ROUTE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageMode {
    Session,
    Map,
    Monitor,
    Settings,
}

/// The query string is ignored; a route outside the shell (connect, `/`) is `None`.
pub fn mode_of(path: &str) -> Option<StageMode> {
    let path = path.split(['?', '#']).next().unwrap_or(path);
    match path {
        TERMINAL_ROUTE => Some(StageMode::Session),
        SESSIONS_ROUTE => Some(StageMode::Map),
        MONITOR_ROUTE
        | MONITOR_CPU_ROUTE
        | MONITOR_MEMORY_ROUTE
        | MONITOR_DISKS_ROUTE
        | MONITOR_NETWORK_ROUTE
        | MONITOR_PROCESSES_ROUTE => Some(StageMode::Monitor),
        SETTINGS_ROUTE | APP_SETTINGS_ROUTE | TOKENS_ROUTE | THEME_ROUTE | THEME_CREDITS_ROUTE => {
            Some(StageMode::Settings)
        }
        _ => None,
    }
}

/// Session is the bare terminal route, which shows the empty stage.
pub fn location_of(mode: StageMode) -> &'static str {
    match mode {
        StageMode::Session => TERMINAL_ROUTE,
        StageMode::Map => SESSIONS_ROUTE,
        StageMode::Monitor => MONITOR_ROUTE,
        StageMode::Settings => SETTINGS_ROUTE,
    }
}

/// Switches the stage to `mode`: the inner stack becomes `/sessions` plus the mode's landing page,
/// and nothing happens when that page is already showing, the empty stage included. `resume` is the
/// terminal the stage last left on this server: Session goes back to it rather than to the empty
/// stage.
pub fn go(nav: &Nav, mode: StageMode, has_session: bool, resume: Option<String>) {
    let here = nav.route_observer().path();
    let location = match resume {
        Some(location) if mode == StageMode::Session && !has_session => location,
        _ => location_of(mode).to_string(),
    };
    let on_stage = mode == StageMode::Session && mode_of(&here) == Some(StageMode::Session);
    if !on_stage && here != location {
        nav.switch_leaf(&location);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::is_empty_stage;
    use frust::Location;

    #[test]
    fn every_shell_route_maps_to_its_mode() {
        let table = [
            (TERMINAL_ROUTE, StageMode::Session),
            (SESSIONS_ROUTE, StageMode::Map),
            (MONITOR_ROUTE, StageMode::Monitor),
            (MONITOR_CPU_ROUTE, StageMode::Monitor),
            (MONITOR_MEMORY_ROUTE, StageMode::Monitor),
            (MONITOR_DISKS_ROUTE, StageMode::Monitor),
            (MONITOR_NETWORK_ROUTE, StageMode::Monitor),
            (MONITOR_PROCESSES_ROUTE, StageMode::Monitor),
            (SETTINGS_ROUTE, StageMode::Settings),
            (APP_SETTINGS_ROUTE, StageMode::Settings),
            (TOKENS_ROUTE, StageMode::Settings),
            (THEME_ROUTE, StageMode::Settings),
            (THEME_CREDITS_ROUTE, StageMode::Settings),
        ];
        for (path, mode) in table {
            assert_eq!(mode_of(path), Some(mode), "{path}");
        }
    }

    #[test]
    fn the_connect_route_and_unknown_paths_have_no_mode() {
        assert_eq!(mode_of("/"), None);
        assert_eq!(mode_of("/nowhere"), None);
        assert_eq!(mode_of(""), None);
    }

    #[test]
    fn a_query_string_does_not_change_the_mode() {
        assert_eq!(
            mode_of("/terminal?session=a&tab=1"),
            Some(StageMode::Session)
        );
        assert_eq!(mode_of("/?mode=add"), None);
    }

    #[test]
    fn a_mode_opens_its_landing_route() {
        assert_eq!(location_of(StageMode::Map), SESSIONS_ROUTE);
        assert_eq!(location_of(StageMode::Monitor), MONITOR_ROUTE);
        assert_eq!(location_of(StageMode::Settings), SETTINGS_ROUTE);
    }

    #[test]
    fn a_session_without_an_attached_session_opens_the_empty_stage() {
        let location = Location::parse(location_of(StageMode::Session));
        assert!(is_empty_stage(&location));
        assert!(!is_empty_stage(&Location::parse("/terminal?session=a")));
        assert!(!is_empty_stage(&Location::parse(SESSIONS_ROUTE)));
    }

    #[test]
    fn every_landing_route_maps_back_to_its_mode() {
        for mode in [
            StageMode::Session,
            StageMode::Map,
            StageMode::Monitor,
            StageMode::Settings,
        ] {
            assert_eq!(mode_of(location_of(mode)), Some(mode));
        }
    }
}
