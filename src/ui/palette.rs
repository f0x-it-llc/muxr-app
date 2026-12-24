use frust::authoring::Color;
use frust::authoring::text::TextStyle;
use frust::{ColorScheme, StatusPalette, Theme};

use crate::ui::themes::{TerminalColors, contrast};

const AMBER_FAINT_ALPHA: f32 = 0.12;
const AMBER_BORDER_ALPHA: f32 = 0.35;
const FG_DIM_ALPHA: f32 = 0.62;
const FG_FAINTEST_ALPHA: f32 = 0.22;
/// The workbench design's foreground-tinted separators and control borders.
const HAIRLINE_ALPHA: f32 = 0.07;
const HAIRLINE_STRONG_ALPHA: f32 = 0.12;
/// How far the Muxr themes' workbench pane well and tab bar sit from `void` towards `page`.
const WELL_TOWARDS_PAGE: f32 = 0.40;
const BAR_TOWARDS_PAGE: f32 = 0.54;
/// The least contrast that tells a selected fill from a raised one.
const SELECTED_MIN_CONTRAST: f64 = 1.06;
const SELECTED_STEP: f32 = 0.04;
const SELECTED_MAX_STEPS: u8 = 4;
/// ANSI slot 5 of a terminal colour scheme.
const ANSI_MAGENTA_SLOT: usize = 5;
/// The terminal's ANSI magenta, used when the theme has no terminal colours: Glyph has no magenta token.
const MAGENTA: Color = Color::from_rgb8(0xd9, 0x8a, 0xdf);

pub fn active_theme() -> Theme {
    frust::use_context::<Theme>().unwrap_or_else(frust_glyph::baseline)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub base: Color,
    pub page: Color,
    pub surface: Color,
    pub raised: Color,
    pub void: Color,
    pub outline: Color,
    pub rule: Color,
    /// The foreground at the workbench design's separator alpha.
    pub hairline: Color,
    /// The foreground at the workbench design's control-border alpha.
    pub hairline_strong: Color,
    /// The fill of a selected, current or latched control, always apart from [`Self::raised`].
    pub selected: Color,
    /// The border of a selected, current or latched control.
    pub selected_border: Color,
    /// The foreground on [`Self::selected`].
    pub on_selected: Color,
    /// The fill behind the attached terminal's pane area on the workbench stage.
    pub well: Color,
    /// The workbench tab bar's fill.
    pub bar: Color,
    pub amber: Color,
    pub amber_dim: Color,
    pub amber_faint: Color,
    /// [`Self::amber_faint`] composited over [`Self::surface`]: an opaque wash for a fill that
    /// must hide what is painted beneath it.
    pub amber_wash: Color,
    pub amber_border: Color,
    pub fg: Color,
    pub fg_muted: Color,
    pub fg_dim: Color,
    pub fg_faintest: Color,
    pub error: Color,
    pub success: Color,
    pub success_faint: Color,
    pub warning: Color,
    pub cyan: Color,
    pub cyan_faint: Color,
    pub magenta: Color,
}

impl Palette {
    pub fn from_theme(theme: &Theme) -> Palette {
        let scheme = theme.scheme();
        let status = theme.extension::<StatusPalette>();
        let muxr = theme.extension::<TerminalColors>().is_none();
        let (well, bar) = if muxr {
            (
                washed(
                    scheme.surface_container_lowest,
                    scheme.surface_container_low,
                    WELL_TOWARDS_PAGE,
                ),
                washed(
                    scheme.surface_container_lowest,
                    scheme.surface_container_low,
                    BAR_TOWARDS_PAGE,
                ),
            )
        } else {
            (
                scheme.surface_container_lowest,
                scheme.surface_container_low,
            )
        };
        Palette {
            base: scheme.surface_container_low,
            page: scheme.surface_container_low,
            surface: scheme.surface,
            raised: scheme.surface_container_high,
            void: scheme.surface_container_lowest,
            outline: scheme.outline,
            rule: scheme.outline_variant,
            hairline: scheme.on_surface.with_alpha(HAIRLINE_ALPHA),
            hairline_strong: scheme.on_surface.with_alpha(HAIRLINE_STRONG_ALPHA),
            selected: selected_fill(scheme),
            selected_border: scheme.on_surface.with_alpha(HAIRLINE_STRONG_ALPHA),
            on_selected: scheme.on_surface,
            well,
            bar,
            amber: scheme.primary,
            amber_dim: scheme.primary_fixed_dim,
            amber_faint: scheme.primary.with_alpha(AMBER_FAINT_ALPHA),
            amber_wash: washed(scheme.surface, scheme.primary, AMBER_FAINT_ALPHA),
            amber_border: scheme.primary.with_alpha(AMBER_BORDER_ALPHA),
            fg: scheme.on_surface,
            fg_muted: scheme.on_surface_variant,
            fg_dim: scheme.on_surface_variant.with_alpha(FG_DIM_ALPHA),
            fg_faintest: scheme.on_surface_variant.with_alpha(FG_FAINTEST_ALPHA),
            error: scheme.error,
            success: status.map_or(scheme.primary, |s| s.colors(theme.brightness).success),
            success_faint: status.map_or(scheme.surface_container_high, |s| {
                s.colors(theme.brightness).success_container
            }),
            warning: status.map_or(scheme.primary, |s| s.colors(theme.brightness).warning),

            cyan: status.map_or(scheme.tertiary, |s| s.colors(theme.brightness).info),
            cyan_faint: status.map_or(scheme.tertiary_container, |s| {
                s.colors(theme.brightness).info_container
            }),
            magenta: theme
                .extension::<TerminalColors>()
                .map_or(MAGENTA, |terminal| terminal.ansi[ANSI_MAGENTA_SLOT]),
        }
    }
}

fn selected_fill(scheme: &ColorScheme) -> Color {
    let raised = scheme.surface_container_high;
    let apart = |fill: &Color| contrast(*fill, raised) >= SELECTED_MIN_CONTRAST;
    let stepped = |step: u8| washed(raised, scheme.on_surface, f32::from(step) * SELECTED_STEP);
    Some(scheme.surface_container_highest)
        .filter(apart)
        .or_else(|| (1..SELECTED_MAX_STEPS).map(stepped).find(apart))
        .unwrap_or_else(|| stepped(SELECTED_MAX_STEPS))
}

pub fn inked(style: &TextStyle, color: Color) -> TextStyle {
    let mut style = style.clone();
    style.color = color;
    style
}

/// `tint` at `alpha` composited over the opaque `base`, as one opaque fill.
pub(crate) fn washed(base: Color, tint: Color, alpha: f32) -> Color {
    let (b, t) = (base.components, tint.components);
    let mix = |i: usize| b[i] * (1.0 - alpha) + t[i] * alpha;
    Color::new([mix(0), mix(1), mix(2), 1.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use frust::ThemeExtensions;

    #[test]
    fn fg_dim_derives_from_on_surface_variant_by_the_documented_alpha() {
        let theme = frust_glyph::baseline();
        let palette = Palette::from_theme(&theme);
        assert_eq!(
            palette.fg_dim,
            theme.scheme().on_surface_variant.with_alpha(FG_DIM_ALPHA)
        );
    }

    #[test]
    fn fg_faintest_derives_from_on_surface_variant_by_the_documented_alpha() {
        let theme = frust_glyph::baseline();
        let palette = Palette::from_theme(&theme);
        assert_eq!(
            palette.fg_faintest,
            theme
                .scheme()
                .on_surface_variant
                .with_alpha(FG_FAINTEST_ALPHA)
        );
    }

    #[test]
    fn amber_unifies_on_scheme_primary_for_every_screen() {
        let theme = frust_glyph::baseline();
        let palette = Palette::from_theme(&theme);
        assert_eq!(palette.amber, theme.scheme().primary);
    }

    /// `amber` unification relies on `primary == primary_container` in the baseline dark scheme.
    #[test]
    fn glyph_baseline_dark_scheme_keeps_primary_and_primary_container_equal() {
        let theme = frust_glyph::baseline();
        assert_eq!(theme.brightness, frust::Brightness::Dark);
        let scheme = theme.scheme();
        assert_eq!(scheme.primary, scheme.primary_container);
    }

    /// Literal hex from the design system's dark `:root` block.
    #[test]
    fn canonical_field_values_match_the_glyph_dark_source() {
        let theme = frust_glyph::baseline();
        let palette = Palette::from_theme(&theme);
        assert_eq!(palette.page, Color::from_rgb8(0x10, 0x13, 0x1a)); // --bg-base
        assert_eq!(palette.success, Color::from_rgb8(0x5f, 0xd8, 0x8f)); // --success
        assert_eq!(palette.amber, Color::from_rgb8(0xff, 0xb6, 0x27)); // --amber
    }

    #[test]
    fn base_and_page_are_the_same_bg_base_role_under_two_names() {
        let theme = frust_glyph::baseline();
        let palette = Palette::from_theme(&theme);
        assert_eq!(palette.base, palette.page);
        assert_eq!(palette.base, theme.scheme().surface_container_low);
    }

    #[test]
    fn success_warning_and_cyan_resolve_status_palette_when_attached() {
        let theme = frust_glyph::baseline();
        let status = theme
            .extension::<StatusPalette>()
            .expect("glyph baseline attaches a StatusPalette");
        let colors = status.colors(theme.brightness);
        let palette = Palette::from_theme(&theme);
        assert_eq!(palette.success, colors.success);
        assert_eq!(palette.success_faint, colors.success_container);
        assert_eq!(palette.warning, colors.warning);
        assert_eq!(palette.cyan, colors.info);
        assert_eq!(palette.cyan_faint, colors.info_container);
    }

    #[test]
    fn success_warning_and_cyan_fall_back_to_scheme_roles_with_no_status_palette() {
        let mut theme = frust_glyph::baseline();
        theme.extensions = ThemeExtensions::new();
        let scheme = *theme.scheme();
        let palette = Palette::from_theme(&theme);
        assert_eq!(palette.success, scheme.primary);
        assert_eq!(palette.success_faint, scheme.surface_container_high);
        assert_eq!(palette.warning, scheme.primary);
        assert_eq!(palette.cyan, scheme.tertiary);
        assert_eq!(palette.cyan_faint, scheme.tertiary_container);
    }

    #[test]
    fn magenta_is_the_terminals_ansi_magenta() {
        let palette = Palette::from_theme(&frust_glyph::baseline());
        assert_eq!(
            palette.magenta,
            crate::features::terminal::presentation::term::style::ANSI_MAGENTA
        );
    }

    #[test]
    fn a_light_community_theme_has_a_page_lighter_than_its_text() {
        let theme = crate::ui::themes::theme_for("gruvbox-light", frust_glyph::baseline());
        let palette = Palette::from_theme(&theme);
        let lightness = |c: Color| c.components[0] + c.components[1] + c.components[2];
        assert!(lightness(palette.page) > lightness(palette.fg));
    }

    #[test]
    fn a_theme_with_terminal_colours_takes_its_magenta_from_ansi_slot_five() {
        let theme = crate::ui::themes::theme_for("gruvbox-dark", frust_glyph::baseline());
        let terminal = theme
            .extension::<TerminalColors>()
            .expect("a community theme carries its terminal colours");
        let palette = Palette::from_theme(&theme);
        assert_eq!(palette.magenta, terminal.ansi[5]);
        assert_ne!(palette.magenta, MAGENTA);
    }

    #[test]
    fn selection_roles_are_neutral_scheme_roles() {
        let glyph = frust_glyph::baseline;
        let cases = [
            (glyph(), frust::Brightness::Dark),
            (
                crate::ui::themes::theme_for(crate::ui::themes::MUXR_LIGHT_ID, glyph()),
                frust::Brightness::Light,
            ),
            (
                crate::ui::themes::theme_for("dracula", glyph()),
                frust::Brightness::Dark,
            ),
        ];
        for (theme, brightness) in cases {
            assert_eq!(theme.brightness, brightness);
            let scheme = theme.scheme();
            let palette = Palette::from_theme(&theme);
            assert_eq!(palette.selected, scheme.surface_container_highest);
            assert_eq!(
                palette.selected_border,
                scheme.on_surface.with_alpha(HAIRLINE_STRONG_ALPHA)
            );
            assert_eq!(palette.on_selected, scheme.on_surface);
        }
    }

    #[test]
    fn the_selected_fill_is_the_highest_surface_unless_that_reads_as_raised() {
        let mut scheme = *frust_glyph::baseline().scheme();
        scheme.surface_container_high = Color::from_rgb8(0x20, 0x20, 0x20);
        scheme.surface_container_highest = Color::from_rgb8(0x30, 0x30, 0x30);
        assert_eq!(selected_fill(&scheme), scheme.surface_container_highest);

        scheme.surface_container_highest = scheme.surface_container_high;
        let derived = selected_fill(&scheme);
        assert!(contrast(derived, scheme.surface_container_high) >= SELECTED_MIN_CONTRAST);

        scheme.on_surface = scheme.surface_container_high;
        assert_eq!(selected_fill(&scheme), scheme.surface_container_high);
    }

    #[test]
    fn every_catalog_theme_keeps_selected_apart_from_raised() {
        for info in crate::ui::themes::all() {
            let theme = crate::ui::themes::theme_for(info.id, frust_glyph::baseline());
            let palette = Palette::from_theme(&theme);
            let ratio = contrast(palette.selected, palette.raised);
            assert!(ratio >= SELECTED_MIN_CONTRAST, "{}: {ratio:.3}", info.id);
        }
    }

    #[test]
    fn inked_overrides_only_the_colour() {
        let style = TextStyle::default();
        let recolored = inked(&style, Color::from_rgb8(1, 2, 3));
        assert_eq!(recolored.color, Color::from_rgb8(1, 2, 3));
        assert_eq!(recolored.size, style.size);
        assert_eq!(recolored.family, style.family);
    }

    #[test]
    fn amber_wash_is_the_faint_amber_folded_opaquely_over_the_surface() {
        let theme = frust_glyph::baseline();
        let palette = Palette::from_theme(&theme);
        let (s, a) = (
            theme.scheme().surface.components,
            theme.scheme().primary.components,
        );
        for i in 0..3 {
            let expected = s[i] * (1.0 - AMBER_FAINT_ALPHA) + a[i] * AMBER_FAINT_ALPHA;
            assert!((palette.amber_wash.components[i] - expected).abs() < 1e-6);
        }
        assert_eq!(palette.amber_wash.components[3], 1.0, "opaque");
        assert_ne!(
            palette.amber_wash, palette.amber,
            "a wash, not the solid accent"
        );
    }
}
