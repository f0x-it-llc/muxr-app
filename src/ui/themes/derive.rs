//! A terminal colour scheme turned into a complete theme: only colour tokens change, every other
//! token group and extension stays the base's.

use frust::{Brightness, Color, ColorScheme, StatusColors, StatusPalette, Theme};
use frust_glyph::GlyphInk;

use super::catalog::{COMMUNITY, MUXR_LIGHT_ID};
use super::spec::{ThemeMode, ThemeSpec};

const DARK_LOWEST_TO_BLACK: f32 = 0.30;
const DARK_PAGE_TO_BLACK: f32 = 0.15;
const DARK_SURFACE: f32 = 0.04;
const DARK_CONTAINER: f32 = 0.07;
const DARK_CONTAINER_HIGH: f32 = 0.11;
const DARK_CONTAINER_HIGHEST: f32 = 0.15;
const DARK_BRIGHT: f32 = 0.18;

const LIGHT_PAGE: f32 = 0.05;
const LIGHT_DIM: f32 = 0.08;
const LIGHT_LOWEST_TO_WHITE: f32 = 0.50;
const LIGHT_SURFACE_TO_WHITE: f32 = 0.25;
const LIGHT_CONTAINER: f32 = 0.03;
const LIGHT_CONTAINER_HIGH: f32 = 0.09;
const LIGHT_CONTAINER_HIGHEST: f32 = 0.13;
const LIGHT_BRIGHT_TO_WHITE: f32 = 0.50;

const ON_SURFACE_VARIANT_TO_BG: f32 = 0.25;
const OUTLINE: f32 = 0.30;
const OUTLINE_VARIANT: f32 = 0.14;

const ROLE_MIN_CONTRAST: f64 = 3.0;
const WARNING_TRIGGER_CONTRAST: f64 = 1.25;
const WARNING_TARGET_CONTRAST: f64 = 1.6;
const WARNING_TO_ERROR: f32 = 0.35;
const FLOOR_STEPS: u8 = 10;
const FLOOR_STEP: f32 = 1.0 / FLOOR_STEPS as f32;
const FIXED_DIM_TO_PAGE: f32 = 0.35;
const CONTAINER_TINT: f32 = 0.16;
const SELECTION_MIN_CONTRAST: f64 = 1.3;

const INK_OUT_MIN_CONTRAST: f64 = 4.5;
const INK_OUT_TO_BG: f32 = 0.25;
const INK_COMMENT_MIN_CONTRAST: f64 = 3.0;
const INK_COMMENT_TO_BG: f32 = 0.45;
const INK_HEAD: f32 = 0.05;
const INK_BORDER: f32 = 0.10;
const INK_OUTLINE: f32 = 0.18;
const TOOLTIP_BORDER_ALPHA: f32 = 0.10;

/// The terminal's own colours as the scheme states them; a selection too faint to see falls back to the accent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalColors {
    pub background: Color,
    pub foreground: Color,
    pub cursor: Color,
    pub selection: Color,
    pub ansi: [Color; 16],
}

pub fn theme_for(id: &str, base: Theme) -> Theme {
    if id == MUXR_LIGHT_ID {
        return base.with_brightness(Brightness::Light);
    }
    match COMMUNITY.iter().find(|spec| spec.id == id) {
        Some(spec) => community_theme(spec, base),
        None => base.with_brightness(Brightness::Dark),
    }
}

/// The WCAG 2.1 contrast ratio of two opaque colours.
pub fn contrast(a: Color, b: Color) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn luminance(color: Color) -> f64 {
    let linear = |c: f32| {
        let c = f64::from(c);
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let [r, g, b, _] = color.components;
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (a.components, b.components);
    Color::new(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

pub(super) fn rgb(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();
    Color::from_rgb8(r, g, b)
}

struct Role {
    color: Color,
    on: Color,
    container: Color,
    on_container: Color,
    fixed_dim: Color,
}

struct Derivation {
    bg: Color,
    fg: Color,
    page: Color,
    surface: Color,
    ansi: [Color; 16],
    mode: ThemeMode,
}

impl Derivation {
    fn floor(&self, slot: usize) -> Color {
        let color = self.ansi[slot];
        if contrast(color, self.page) >= ROLE_MIN_CONTRAST {
            return color;
        }
        let sibling = self.ansi[if slot < 8 { slot + 8 } else { slot - 8 }];
        if contrast(sibling, self.page) >= ROLE_MIN_CONTRAST {
            return sibling;
        }
        (1..=FLOOR_STEPS)
            .map(|step| mix(color, self.fg, f32::from(step) * FLOOR_STEP))
            .find(|mixed| contrast(*mixed, self.page) >= ROLE_MIN_CONTRAST)
            .unwrap_or(self.fg)
    }

    /// Slot 3, re-derived only when it would read as one colour with `primary`. Every candidate
    /// keeps the page floor; if none reaches the target, the farthest one wins.
    fn warning(&self, primary: Color) -> Color {
        let preferred = self.floor(3);
        let mut best = (preferred, contrast(preferred, primary));
        if best.1 >= WARNING_TRIGGER_CONTRAST {
            return preferred;
        }
        let yellow = self.ansi[3];
        let deeper = match self.mode {
            ThemeMode::Dark => Color::BLACK,
            ThemeMode::Light => Color::WHITE,
        };
        let ladder = |end: Color| {
            (1..=FLOOR_STEPS).map(move |step| mix(yellow, end, f32::from(step) * FLOOR_STEP))
        };
        let candidates = [self.ansi[11], mix(yellow, self.floor(1), WARNING_TO_ERROR)]
            .into_iter()
            .chain(ladder(self.fg))
            .chain(ladder(deeper));
        for candidate in candidates.filter(|c| contrast(*c, self.page) >= ROLE_MIN_CONTRAST) {
            let ratio = contrast(candidate, primary);
            if ratio >= WARNING_TARGET_CONTRAST {
                return candidate;
            }
            if ratio > best.1 {
                best = (candidate, ratio);
            }
        }
        best.0
    }

    fn on(&self, color: Color) -> Color {
        [self.bg, self.fg, Color::BLACK, Color::WHITE]
            .into_iter()
            .fold((self.bg, 0.0), |best, ink| {
                let ratio = contrast(ink, color);
                if ratio > best.1 { (ink, ratio) } else { best }
            })
            .0
    }

    fn role(&self, color: Color) -> Role {
        Role {
            color,
            on: self.on(color),
            container: mix(self.surface, color, CONTAINER_TINT),
            on_container: self.fg,
            fixed_dim: mix(color, self.page, FIXED_DIM_TO_PAGE),
        }
    }
}

struct Surfaces {
    lowest: Color,
    low: Color,
    dim: Color,
    surface: Color,
    container: Color,
    high: Color,
    highest: Color,
    bright: Color,
}

fn surfaces(mode: ThemeMode, bg: Color, fg: Color) -> Surfaces {
    match mode {
        ThemeMode::Dark => {
            let page = mix(bg, Color::BLACK, DARK_PAGE_TO_BLACK);
            Surfaces {
                lowest: mix(bg, Color::BLACK, DARK_LOWEST_TO_BLACK),
                low: page,
                dim: page,
                surface: mix(bg, fg, DARK_SURFACE),
                container: mix(bg, fg, DARK_CONTAINER),
                high: mix(bg, fg, DARK_CONTAINER_HIGH),
                highest: mix(bg, fg, DARK_CONTAINER_HIGHEST),
                bright: mix(bg, fg, DARK_BRIGHT),
            }
        }
        ThemeMode::Light => Surfaces {
            lowest: mix(bg, Color::WHITE, LIGHT_LOWEST_TO_WHITE),
            low: mix(bg, fg, LIGHT_PAGE),
            dim: mix(bg, fg, LIGHT_DIM),
            surface: mix(bg, Color::WHITE, LIGHT_SURFACE_TO_WHITE),
            container: mix(bg, fg, LIGHT_CONTAINER),
            high: mix(bg, fg, LIGHT_CONTAINER_HIGH),
            highest: mix(bg, fg, LIGHT_CONTAINER_HIGHEST),
            bright: mix(bg, Color::WHITE, LIGHT_BRIGHT_TO_WHITE),
        },
    }
}

fn status_colors(d: &Derivation, primary: Color) -> StatusColors {
    let success = d.role(d.floor(2));
    let warning = d.role(d.warning(primary));
    let info = d.role(d.floor(6));
    StatusColors {
        success: success.color,
        on_success: success.on,
        success_container: success.container,
        on_success_container: success.on_container,
        warning: warning.color,
        on_warning: warning.on,
        warning_container: warning.container,
        on_warning_container: warning.on_container,
        info: info.color,
        on_info: info.on,
        info_container: info.container,
        on_info_container: info.on_container,
    }
}

fn color_scheme(d: &Derivation, s: &Surfaces, primary: Color) -> ColorScheme {
    let on_primary = d.on(primary);
    let on_surface_variant = mix(d.fg, d.bg, ON_SURFACE_VARIANT_TO_BG);
    let secondary = d.role(on_surface_variant);
    let tertiary = d.role(d.floor(6));
    let error = d.role(d.floor(1));
    ColorScheme {
        primary,
        on_primary,
        primary_container: primary,
        on_primary_container: on_primary,
        primary_fixed: primary,
        primary_fixed_dim: mix(primary, d.page, FIXED_DIM_TO_PAGE),
        on_primary_fixed: on_primary,
        on_primary_fixed_variant: on_primary,

        secondary: secondary.color,
        on_secondary: secondary.on,
        secondary_container: secondary.container,
        on_secondary_container: secondary.on_container,
        secondary_fixed: secondary.color,
        secondary_fixed_dim: secondary.fixed_dim,
        on_secondary_fixed: secondary.on,
        on_secondary_fixed_variant: secondary.on,

        tertiary: tertiary.color,
        on_tertiary: tertiary.on,
        tertiary_container: tertiary.container,
        on_tertiary_container: tertiary.on_container,
        tertiary_fixed: tertiary.color,
        tertiary_fixed_dim: tertiary.fixed_dim,
        on_tertiary_fixed: tertiary.on,
        on_tertiary_fixed_variant: tertiary.on,

        error: error.color,
        on_error: error.on,
        error_container: error.container,
        on_error_container: error.on_container,

        surface: s.surface,
        on_surface: d.fg,
        on_surface_variant,
        surface_dim: s.dim,
        surface_bright: s.bright,
        surface_container_lowest: s.lowest,
        surface_container_low: s.low,
        surface_container: s.container,
        surface_container_high: s.high,
        surface_container_highest: s.highest,

        outline: mix(d.bg, d.fg, OUTLINE),
        outline_variant: mix(d.bg, d.fg, OUTLINE_VARIANT),
        shadow: Color::BLACK,
        scrim: Color::BLACK,
        inverse_surface: d.fg,
        inverse_on_surface: d.bg,
        inverse_primary: primary,
        surface_tint: primary,
    }
}

fn glyph_ink(d: &Derivation, scheme: &ColorScheme, status: &StatusColors) -> GlyphInk {
    let (bg, fg) = (d.bg, d.fg);
    let mut ink = GlyphInk::default_ink();
    ink.terminal_bg = bg;
    ink.terminal_fg = fg;
    ink.terminal_out = if contrast(d.ansi[7], bg) >= INK_OUT_MIN_CONTRAST {
        d.ansi[7]
    } else {
        mix(fg, bg, INK_OUT_TO_BG)
    };
    ink.terminal_comment = if contrast(d.ansi[8], bg) >= INK_COMMENT_MIN_CONTRAST {
        d.ansi[8]
    } else {
        mix(fg, bg, INK_COMMENT_TO_BG)
    };
    ink.terminal_prompt = scheme.primary;
    ink.terminal_head = mix(bg, fg, INK_HEAD);
    ink.terminal_border = mix(bg, fg, INK_BORDER);
    ink.terminal_outline = mix(bg, fg, INK_OUTLINE);
    ink.terminal_dot_error = scheme.error;
    ink.terminal_dot_warning = status.warning;
    ink.terminal_dot_success = status.success;
    ink.tooltip_bg = fg;
    ink.tooltip_fg = bg;
    ink.tooltip_border = bg.with_alpha(TOOLTIP_BORDER_ALPHA);
    ink.tooltip_shadow = Color::BLACK;
    ink
}

fn terminal_colors(spec: &ThemeSpec, d: &Derivation) -> TerminalColors {
    let accent = d.ansi[usize::from(spec.accent)];
    let selection = rgb(spec.selection);
    TerminalColors {
        background: d.bg,
        foreground: d.fg,
        cursor: rgb(spec.cursor),
        selection: if contrast(selection, d.bg) < SELECTION_MIN_CONTRAST {
            accent
        } else {
            selection
        },
        ansi: d.ansi,
    }
}

fn community_theme(spec: &ThemeSpec, base: Theme) -> Theme {
    let (bg, fg) = (rgb(spec.background), rgb(spec.foreground));
    let s = surfaces(spec.mode, bg, fg);
    let d = Derivation {
        bg,
        fg,
        page: s.low,
        surface: s.surface,
        ansi: spec.ansi.map(rgb),
        mode: spec.mode,
    };
    let scheme = color_scheme(&d, &s, d.floor(usize::from(spec.accent)));
    let status = status_colors(&d, scheme.primary);
    let brightness = match spec.mode {
        ThemeMode::Dark => Brightness::Dark,
        ThemeMode::Light => Brightness::Light,
    };
    Theme::builder(base)
        .colors_light(scheme)
        .colors_dark(scheme)
        .extension(StatusPalette {
            light: status,
            dark: status,
        })
        .extension(glyph_ink(&d, &scheme, &status))
        .extension(terminal_colors(spec, &d))
        .brightness(brightness)
        .build()
}
