//! Theme catalogue, derivation and contrast floors, plus an ignored HTML gallery of every theme.

use std::collections::HashSet;
use std::fmt::Write as _;

use frust::{Brightness, Color, MonospaceFamily, NativeTypefaces, StatusPalette, Theme};
use frust_glyph::GlyphInk;

use muxr::features::terminal::presentation::term::style::terminal_palette;
use muxr::ui::palette::Palette;
use muxr::ui::themes::{
    FREE_THEME_IDS, MUXR_DARK_ID, MUXR_LIGHT_ID, TerminalColors, ThemeInfo, ThemeMode, all,
    contrast, find, is_free, notice, theme_for,
};

const LICENSES: [&str; 7] = [
    "MIT",
    "Apache-2.0",
    "CC0-1.0",
    "MIT OR Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
];
const MIN_COMMUNITY_THEMES: usize = 60;
const TEXT_MIN: f64 = 4.5;
const ROLE_MIN: f64 = 3.0;
const SELECTED_MIN: f64 = 1.06;
const WARNING_TRIGGER: f64 = 1.25;
const WARNING_TARGET: f64 = 1.6;

/// Ids excused from the floors while they wait to leave the catalogue; empty on a release branch.
const CONTRAST_SKIP: &[&str] = &[];

fn community() -> Vec<ThemeInfo> {
    all()
        .into_iter()
        .filter(|t| t.id != MUXR_DARK_ID && t.id != MUXR_LIGHT_ID)
        .collect()
}

fn themed(id: &str) -> Theme {
    theme_for(id, frust_glyph::baseline())
}

fn terminal(theme: &Theme) -> TerminalColors {
    *theme
        .extension::<TerminalColors>()
        .expect("a community theme carries TerminalColors")
}

#[test]
fn catalogue_ids_are_unique_and_each_one_is_found() {
    let themes = all();
    let ids: HashSet<&str> = themes.iter().map(|t| t.id).collect();
    assert_eq!(ids.len(), themes.len(), "duplicate theme id");
    for theme in &themes {
        assert_eq!(find(theme.id), Some(*theme), "find({})", theme.id);
    }
    assert_eq!(find("no-such-theme"), None);
    assert_eq!(
        &[themes[0].id, themes[1].id],
        &[MUXR_DARK_ID, MUXR_LIGHT_ID]
    );
}

#[test]
fn exactly_three_themes_are_free_and_gruvbox_dark_is_one_of_them() {
    assert!(find("gruvbox-dark").is_some());
    assert!(is_free("gruvbox-dark"));
    let free: Vec<&str> = all()
        .iter()
        .map(|t| t.id)
        .filter(|id| is_free(id))
        .collect();
    assert_eq!(free, FREE_THEME_IDS);
}

#[test]
fn the_catalogue_holds_enough_community_themes_with_a_light_one_among_them() {
    let themes = community();
    assert!(
        themes.len() >= MIN_COMMUNITY_THEMES,
        "{} themes",
        themes.len()
    );
    assert!(themes.iter().any(|t| t.mode == ThemeMode::Light));
}

#[test]
fn every_licence_is_permissive_and_the_notice_credits_every_family() {
    let notice = notice();
    for theme in all() {
        assert!(
            LICENSES.contains(&theme.license),
            "{}: {}",
            theme.id,
            theme.license
        );
        assert!(
            notice.contains(theme.family),
            "{}: {}",
            theme.id,
            theme.family
        );
    }
}

#[test]
fn muxr_dark_is_the_glyph_baseline_unchanged() {
    let base = frust_glyph::baseline();
    let theme = themed(MUXR_DARK_ID);
    assert_eq!(theme.brightness, Brightness::Dark);
    assert_eq!(theme.dark, base.dark);
    assert_eq!(
        theme.extension::<StatusPalette>(),
        base.extension::<StatusPalette>()
    );
    assert_eq!(theme.extension::<GlyphInk>(), base.extension::<GlyphInk>());
    assert!(theme.extension::<TerminalColors>().is_none());
    assert_eq!(themed("no-such-theme").dark, base.dark);
}

#[test]
fn muxr_light_is_the_baseline_at_light_brightness() {
    let theme = themed(MUXR_LIGHT_ID);
    assert_eq!(theme.brightness, Brightness::Light);
    assert_eq!(theme.light, frust_glyph::baseline().light);
    assert!(theme.extension::<TerminalColors>().is_none());
}

#[test]
fn a_community_theme_changes_colours_only() {
    let base = frust_glyph::baseline();
    let theme = themed("gruvbox-dark");
    assert_ne!(theme.dark, base.dark);
    assert_eq!(theme.type_scale, base.type_scale);
    assert_eq!(theme.shape, base.shape);
    assert_eq!(theme.elevation, base.elevation);
    assert_eq!(theme.motion, base.motion);
    assert_eq!(theme.glass, base.glass);
    assert_eq!(
        theme.extension::<NativeTypefaces>(),
        base.extension::<NativeTypefaces>()
    );
    assert_eq!(
        theme.extension::<MonospaceFamily>(),
        base.extension::<MonospaceFamily>()
    );
}

#[test]
fn a_community_theme_replaces_the_glyph_ink() {
    let ink = *themed("gruvbox-dark").extension::<GlyphInk>().unwrap();
    let default = GlyphInk::default_ink();
    assert_ne!(ink.terminal_bg, default.terminal_bg);
    assert_ne!(ink.terminal_fg, default.terminal_fg);
    assert_ne!(ink.terminal_outline, default.terminal_outline);
    assert_ne!(ink.tooltip_bg, default.tooltip_bg);
    assert_ne!(ink.tooltip_fg, default.tooltip_fg);
}

fn contrast_failures(id: &str) -> Vec<String> {
    let theme = themed(id);
    let p = Palette::from_theme(&theme);
    let scheme = theme.scheme();
    let term = terminal(&theme);
    let checks = [
        ("fg on page", p.fg, p.page, TEXT_MIN),
        ("fg on surface", p.fg, p.surface, TEXT_MIN),
        ("fg on raised", p.fg, p.raised, TEXT_MIN),
        ("fg_muted on page", p.fg_muted, p.page, ROLE_MIN),
        ("amber on page", p.amber, p.page, ROLE_MIN),
        (
            "on_primary on primary",
            scheme.on_primary,
            scheme.primary,
            TEXT_MIN,
        ),
        ("error on page", p.error, p.page, ROLE_MIN),
        ("success on page", p.success, p.page, ROLE_MIN),
        ("warning on page", p.warning, p.page, ROLE_MIN),
        ("cyan on page", p.cyan, p.page, ROLE_MIN),
        (
            "terminal fg on bg",
            term.foreground,
            term.background,
            TEXT_MIN,
        ),
    ];
    checks
        .into_iter()
        .filter_map(|(what, a, b, min)| {
            let ratio = contrast(a, b);
            (ratio < min).then(|| format!("{id}: {what} {ratio:.2} < {min}"))
        })
        .collect()
}

#[test]
fn every_community_theme_meets_the_contrast_floors() {
    let failures: Vec<String> = community()
        .iter()
        .filter(|t| !CONTRAST_SKIP.contains(&t.id))
        .flat_map(|t| contrast_failures(t.id))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_theme_dark_and_light_fills_a_selection_apart_from_a_raised_surface() {
    let failures: Vec<String> = all()
        .iter()
        .filter_map(|info| {
            let p = Palette::from_theme(&themed(info.id));
            let apart = contrast(p.selected, p.raised);
            (p.selected == p.raised || apart < SELECTED_MIN)
                .then(|| format!("{}: {apart:.3}", info.id))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The theme's own yellow held to the page floor, before any move away from the accent.
fn own_yellow(theme: &Theme) -> Color {
    let term = terminal(theme);
    let page = Palette::from_theme(theme).page;
    let readable = |c: &Color| contrast(*c, page) >= ROLE_MIN;
    let (yellow, fg) = (term.ansi[3], term.foreground);
    [yellow, term.ansi[11]]
        .into_iter()
        .chain((1..=10u8).map(|step| {
            let t = f32::from(step) * 0.1;
            let (a, b) = (yellow.components, fg.components);
            Color::new(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
        }))
        .find(readable)
        .unwrap_or(fg)
}

#[test]
fn every_community_theme_keeps_its_warning_apart_from_its_accent() {
    let mut moved = Vec::new();
    let mut under_target = Vec::new();
    let mut failures = Vec::new();
    for info in community() {
        let theme = themed(info.id);
        let p = Palette::from_theme(&theme);
        let own = own_yellow(&theme);
        let before = contrast(own, p.amber);
        let apart = contrast(p.warning, p.amber);
        let on_page = contrast(p.warning, p.page);
        if p.warning == p.amber || apart < WARNING_TRIGGER || on_page < ROLE_MIN {
            failures.push(format!(
                "{}: apart {apart:.2}, on page {on_page:.2}",
                info.id
            ));
        }
        if before >= WARNING_TRIGGER {
            if p.warning != own {
                failures.push(format!("{}: moved although {before:.2} apart", info.id));
            }
        } else {
            moved.push(format!("{} {before:.2} -> {apart:.2}", info.id));
        }
        if apart < WARNING_TARGET {
            under_target.push(format!("{} {apart:.2}", info.id));
        }
    }
    println!("{} themes re-derived: {}", moved.len(), moved.join(", "));
    println!(
        "{} themes below {WARNING_TARGET}: {}",
        under_target.len(),
        under_target.join(", ")
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_theme_whose_yellow_is_already_apart_from_its_accent_keeps_it() {
    let theme = themed("nord");
    let p = Palette::from_theme(&theme);
    let own = own_yellow(&theme);
    assert!((WARNING_TRIGGER..WARNING_TARGET).contains(&contrast(own, p.amber)));
    assert_eq!(p.warning, own);
}

#[test]
fn a_light_theme_has_a_lighter_page_than_its_text_and_light_brightness() {
    for info in community().iter().filter(|t| t.mode == ThemeMode::Light) {
        let theme = themed(info.id);
        let p = Palette::from_theme(&theme);
        assert_eq!(theme.brightness, Brightness::Light, "{}", info.id);
        assert!(
            contrast(p.page, Color::WHITE) < contrast(p.fg, Color::WHITE),
            "{}",
            info.id
        );
    }
}

fn hex(color: Color) -> String {
    let [r, g, b, _] = color.to_rgba8().to_u8_array();
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn gallery_tile(info: &ThemeInfo) -> Result<String, std::fmt::Error> {
    let theme = themed(info.id);
    let p = Palette::from_theme(&theme);
    let term = theme
        .extension::<TerminalColors>()
        .copied()
        .unwrap_or_else(|| {
            let t = terminal_palette(&theme);
            TerminalColors {
                background: t.background,
                foreground: t.foreground,
                cursor: t.cursor,
                selection: t.selection,
                ansi: t.ansi,
            }
        });
    let mode = match info.mode {
        ThemeMode::Dark => "dark",
        ThemeMode::Light => "light",
    };
    let mut out = String::new();
    write!(
        out,
        "<div class=\"tile\" style=\"background:{};color:{}\">",
        hex(p.page),
        hex(p.fg)
    )?;
    write!(
        out,
        "<div class=\"card\" style=\"background:{};border-color:{}\"><b>{}</b><br><span style=\"color:{}\">{} &middot; {mode} &middot; {}</span></div>",
        hex(p.surface),
        hex(p.outline),
        escape(info.name),
        hex(p.fg_muted),
        info.id,
        escape(info.license)
    )?;
    write!(
        out,
        "<pre class=\"term\" style=\"background:{};color:{}\">",
        hex(term.background),
        hex(term.foreground)
    )?;
    for (slot, color) in term.ansi.iter().enumerate() {
        write!(
            out,
            "<span style=\"color:{}\">{slot:>2}&#9608;</span>",
            hex(*color)
        )?;
        if slot == 7 {
            out.push('\n');
        }
    }
    write!(
        out,
        "\n<span style=\"color:{}\">$</span> ls <span style=\"background:{};color:{}\"> </span></pre>",
        hex(p.amber),
        hex(term.cursor),
        hex(term.background)
    )?;
    out.push_str("<div class=\"chips\">");
    for (label, color) in [
        ("accent", p.amber),
        ("success", p.success),
        ("warning", p.warning),
        ("error", p.error),
        ("info", p.cyan),
    ] {
        write!(
            out,
            "<span class=\"chip\" style=\"color:{};border-color:{}\">{label}</span>",
            hex(color),
            hex(color)
        )?;
    }
    out.push_str("</div></div>\n");
    Ok(out)
}

#[test]
#[ignore = "writes build/themes-gallery.html for a visual check"]
fn themes_gallery() {
    let mut html = String::from(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Muxr themes</title><style>\
         body{margin:0;padding:16px;background:#888;font-family:monospace;display:grid;\
         grid-template-columns:repeat(auto-fill,minmax(340px,1fr));gap:16px}\
         .tile{padding:12px;border-radius:12px}.card{padding:10px;border:1px solid;border-radius:8px}\
         .term{padding:10px;border-radius:8px;margin:10px 0;line-height:1.4}\
         .chips{display:flex;gap:6px;flex-wrap:wrap}.chip{border:1px solid;border-radius:99px;padding:2px 8px}\
         </style></head><body>\n",
    );
    for info in all() {
        html.push_str(&gallery_tile(&info).expect("formatting into a String"));
    }
    html.push_str("</body></html>\n");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("build");
    std::fs::create_dir_all(&dir).expect("create build/");
    let path = dir.join("themes-gallery.html");
    std::fs::write(&path, html).expect("write the gallery");
    assert!(path.is_file());
}

#[test]
fn a_community_theme_keeps_its_own_accent_and_surfaces_while_hairlines_follow_its_foreground() {
    let theme = themed("gruvbox-dark");
    let scheme = theme.scheme();
    let p = Palette::from_theme(&theme);
    assert_eq!(p.amber, scheme.primary);
    assert_eq!(p.well, scheme.surface_container_lowest);
    assert_eq!(p.bar, scheme.surface_container_low);
    assert_eq!(p.hairline, scheme.on_surface.with_alpha(0.07));
    let dark = Palette::from_theme(&frust_glyph::baseline());
    assert_eq!(dark.hairline.components[..3], dark.fg.components[..3]);
    assert_ne!(p.amber, dark.amber);
}
