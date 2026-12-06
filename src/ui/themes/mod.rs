//! App colour themes: the theme catalogue and the derivation of a frust `Theme` from a terminal
//! colour scheme. Nothing here installs a theme.

mod catalog;
mod derive;
mod spec;

pub use catalog::{
    DEFAULT_THEME_ID, FREE_THEME_IDS, MUXR_DARK_ID, MUXR_LIGHT_ID, ThemeInfo, all, find, is_free,
    notice,
};
pub use derive::{TerminalColors, contrast, theme_for};
pub use spec::{ThemeMode, ThemeSpec};
