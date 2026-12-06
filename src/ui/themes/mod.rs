//! App colour themes: the theme catalogue, the derivation of a frust `Theme` from a terminal
//! colour scheme, and [`apply`], the one place a theme is installed at runtime.

mod apply;
mod catalog;
mod derive;
mod spec;

pub use apply::{apply, installed_theme};
pub use catalog::{
    DEFAULT_THEME_ID, FREE_THEME_IDS, MUXR_DARK_ID, MUXR_LIGHT_ID, ThemeInfo, all, find, is_free,
    notice,
};
pub use derive::{TerminalColors, contrast, theme_for};
pub use spec::{ThemeMode, ThemeSpec};
