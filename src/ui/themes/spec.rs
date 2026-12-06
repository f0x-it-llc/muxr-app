//! A terminal colour scheme as plain data: what `build.rs` compiles out of the theme catalogue.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// Colours are `0xRRGGBB`; `accent` is an ANSI slot in `1..=14`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeSpec {
    pub id: &'static str,
    pub family: &'static str,
    pub name: &'static str,
    pub mode: ThemeMode,
    pub accent: u8,
    pub license: &'static str,
    pub source: &'static str,
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
}
