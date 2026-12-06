//! Every theme the app offers: the two Muxr themes, then the community schemes compiled in from
//! `assets/themes/catalog.toml`, with which of them are free.

use frust::Color;

use super::derive::{rgb, theme_for};
use super::spec::{ThemeMode, ThemeSpec};
use crate::ui::palette::Palette;

include!(concat!(env!("OUT_DIR"), "/theme_catalog.rs"));

pub const MUXR_DARK_ID: &str = "muxr-dark";
pub const MUXR_LIGHT_ID: &str = "muxr-light";
pub const DEFAULT_THEME_ID: &str = MUXR_DARK_ID;
pub const FREE_THEME_IDS: [&str; 3] = [MUXR_DARK_ID, MUXR_LIGHT_ID, "gruvbox-dark"];

const MUXR_FAMILY: &str = "Muxr";
const MUXR_LICENSE: &str = "MIT OR Apache-2.0";
const MUXR_SOURCE: &str = "https://muxr.app";

/// `swatch` is background, foreground, then ANSI slots 1 to 6.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeInfo {
    pub id: &'static str,
    pub family: &'static str,
    pub name: &'static str,
    pub mode: ThemeMode,
    pub license: &'static str,
    pub source: &'static str,
    pub swatch: [Color; 8],
}

fn muxr_info(id: &'static str, name: &'static str, mode: ThemeMode) -> ThemeInfo {
    let theme = theme_for(id, frust_glyph::baseline());
    let p = Palette::from_theme(&theme);
    let swatch = [
        p.page, p.fg, p.error, p.success, p.warning, p.amber, p.magenta, p.cyan,
    ];
    ThemeInfo {
        id,
        family: MUXR_FAMILY,
        name,
        mode,
        license: MUXR_LICENSE,
        source: MUXR_SOURCE,
        swatch,
    }
}

fn community_info(spec: &ThemeSpec) -> ThemeInfo {
    let swatch = std::array::from_fn(|i| match i {
        0 => rgb(spec.background),
        1 => rgb(spec.foreground),
        slot => rgb(spec.ansi[slot - 1]),
    });
    ThemeInfo {
        id: spec.id,
        family: spec.family,
        name: spec.name,
        mode: spec.mode,
        license: spec.license,
        source: spec.source,
        swatch,
    }
}

pub fn all() -> Vec<ThemeInfo> {
    let mut themes = vec![
        muxr_info(MUXR_DARK_ID, "Muxr Dark", ThemeMode::Dark),
        muxr_info(MUXR_LIGHT_ID, "Muxr Light", ThemeMode::Light),
    ];
    themes.extend(COMMUNITY.iter().map(community_info));
    themes
}

pub fn find(id: &str) -> Option<ThemeInfo> {
    match id {
        MUXR_DARK_ID => Some(muxr_info(MUXR_DARK_ID, "Muxr Dark", ThemeMode::Dark)),
        MUXR_LIGHT_ID => Some(muxr_info(MUXR_LIGHT_ID, "Muxr Light", ThemeMode::Light)),
        _ => COMMUNITY
            .iter()
            .find(|spec| spec.id == id)
            .map(community_info),
    }
}

pub fn is_free(id: &str) -> bool {
    FREE_THEME_IDS.contains(&id)
}

pub fn notice() -> &'static str {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/themes/NOTICE.md"
    ))
}
