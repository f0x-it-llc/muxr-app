//! The app's one runtime theme install. Pinned, so a light theme stays light on every platform.

use frust::{Theme, set_app_theme};

use super::derive::theme_for;
use crate::fonts::base_theme;

/// An unknown id is Muxr Dark.
pub fn installed_theme(id: &str) -> Theme {
    theme_for(id, base_theme())
}

pub fn apply(id: &str) {
    set_app_theme(installed_theme(id));
}

#[cfg(test)]
mod tests {
    use frust::Brightness;

    use super::*;
    use crate::ui::themes::{MUXR_DARK_ID, MUXR_LIGHT_ID};

    #[test]
    fn an_unknown_id_installs_muxr_dark() {
        assert_eq!(
            installed_theme("no-such-theme"),
            installed_theme(MUXR_DARK_ID)
        );
    }

    #[test]
    fn a_light_theme_installs_light() {
        for id in [MUXR_LIGHT_ID, "gruvbox-light", "catppuccin-latte"] {
            assert_eq!(installed_theme(id).brightness, Brightness::Light, "{id}");
        }
        assert_eq!(installed_theme(MUXR_DARK_ID).brightness, Brightness::Dark);
    }

    #[test]
    fn the_installed_theme_keeps_the_app_type_scale() {
        assert_eq!(
            installed_theme("dracula").type_scale,
            base_theme().type_scale
        );
    }
}
