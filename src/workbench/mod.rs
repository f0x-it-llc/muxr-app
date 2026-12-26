//! The tablet workbench: a sidebar beside a stage with a top bar or page bar. `mode` and `state`
//! are framework-free, `shell` is the frame `shell_page` mounts and `stage` holds the session's
//! bar; the other modules feed the sidebar, the switcher and the map.

pub mod agents;
pub mod commands;
pub mod icons;
pub mod map;
pub mod mode;
pub mod navigator;
pub mod presentation;
pub mod rail;
pub mod server_menu;
pub mod session_info;
pub mod shell;
pub mod shortcuts;
pub mod sidebar;
pub mod stage;
pub mod state;
pub mod switcher;
