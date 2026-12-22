//! Which stage mode a route belongs to, and the route a mode opens.

use crate::routes::{
    APP_SETTINGS_ROUTE, MONITOR_CPU_ROUTE, MONITOR_PROCESSES_ROUTE, MONITOR_ROUTE, Nav,
    SESSIONS_ROUTE, SETTINGS_ROUTE, TERMINAL_ROUTE, THEME_CREDITS_ROUTE, THEME_ROUTE, TOKENS_ROUTE,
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
        MONITOR_ROUTE | MONITOR_CPU_ROUTE | MONITOR_PROCESSES_ROUTE => Some(StageMode::Monitor),
        SETTINGS_ROUTE | APP_SETTINGS_ROUTE | TOKENS_ROUTE | THEME_ROUTE | THEME_CREDITS_ROUTE => {
            Some(StageMode::Settings)
        }
        _ => None,
    }
}

/// A Session without an attached session has nothing to show, so it resolves to the map.
pub fn location_of(mode: StageMode, has_attached_session: bool) -> &'static str {
    match mode {
        StageMode::Session if has_attached_session => TERMINAL_ROUTE,
        StageMode::Session | StageMode::Map => SESSIONS_ROUTE,
        StageMode::Monitor => MONITOR_ROUTE,
        StageMode::Settings => SETTINGS_ROUTE,
    }
}

/// Switches the stage to `mode`: the inner stack becomes `/sessions` plus the mode's landing page,
/// and nothing happens when that page is already showing. `resume` is the terminal the stage last
/// left on this server: Session goes back to it rather than to the map.
pub fn go(nav: &Nav, mode: StageMode, has_session: bool, resume: Option<String>) {
    let location = match resume {
        Some(location) if mode == StageMode::Session && !has_session => location,
        _ => location_of(mode, has_session).to_string(),
    };
    if nav.route_observer().path() != location {
        nav.switch_leaf(&location);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_route_maps_to_its_mode() {
        let table = [
            (TERMINAL_ROUTE, StageMode::Session),
            (SESSIONS_ROUTE, StageMode::Map),
            (MONITOR_ROUTE, StageMode::Monitor),
            (MONITOR_CPU_ROUTE, StageMode::Monitor),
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
        assert_eq!(location_of(StageMode::Session, true), TERMINAL_ROUTE);
        assert_eq!(location_of(StageMode::Map, true), SESSIONS_ROUTE);
        assert_eq!(location_of(StageMode::Map, false), SESSIONS_ROUTE);
        assert_eq!(location_of(StageMode::Monitor, false), MONITOR_ROUTE);
        assert_eq!(location_of(StageMode::Settings, false), SETTINGS_ROUTE);
    }

    #[test]
    fn a_session_without_an_attached_session_falls_back_to_the_map() {
        assert_eq!(location_of(StageMode::Session, false), SESSIONS_ROUTE);
    }

    #[test]
    fn every_landing_route_maps_back_to_its_mode() {
        for mode in [
            StageMode::Session,
            StageMode::Map,
            StageMode::Monitor,
            StageMode::Settings,
        ] {
            assert_eq!(mode_of(location_of(mode, true)), Some(mode));
        }
    }
}
