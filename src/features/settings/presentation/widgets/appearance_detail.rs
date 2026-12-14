//! The terminal and appearance section of the workbench's settings: a live preview, the font
//! family as an inline list, the size stepper, the cursor control and the theme picker.

use std::rc::Rc;

use frust::{
    AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, FlexView, Padding, SizedBox, any, button,
    container, flexible, inflexible, text,
};
use frust_glyph::{glyph_card, glyph_stepper, segmented_control};

use crate::features::settings::domain::entities::{
    AppearancePrefs, CursorStyle, FONT_SIZE_MAX_PX, FONT_SIZE_MIN_PX, font_size_label,
};
use crate::features::settings::presentation::app_pages::AppSettingsState;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::themes::{ThemeInfo, ThemeMode};

use super::font_picker::{FontPicker, inline_font_list};
use super::pickers::PickerKind;
use super::rows::{HAIRLINE, ROW_PAD_X, ROW_PAD_Y, centered_row, group_label, stretch_column};
use super::theme_row::{ThemeRow, family_header, theme_tabs, theme_tile};

const PINCH_CAPTION: &str = "or pinch in a pane";
const UPGRADE_TITLE: &str = "Muxr Pro";
const UPGRADE_COPY: &str = "Every theme, more servers and the server monitor. One-time purchase.";
const UPGRADE_LABEL: &str = "Upgrade";
const GRID_COLUMNS: usize = 3;
const PREVIEW_PAD: f64 = spacing::XL;

/// Everything the section reads, as the build resolved it.
pub(in super::super) struct TerminalDetail<'a> {
    pub prefs: &'a AppearancePrefs,
    pub fonts: &'a FontPicker,
    pub tab: ThemeMode,
    pub current_theme: &'static str,
    pub families: Vec<(&'static str, Vec<ThemeInfo>)>,
    /// Themes outside the free set cannot be installed yet.
    pub locked: bool,
    pub pro: bool,
}

pub(in super::super) fn terminal_rows(
    detail: &TerminalDetail<'_>,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    let mut rows: Vec<AnyView<AppSettingsState>> = vec![preview(detail.prefs, colors)]; // erasure: keep accumulator into Vec<AnyView>
    rows.push(any(group_label("font family", colors)));
    rows.push(inline_font_list::<AppSettingsState>(
        detail.fonts,
        colors,
        Rc::new(|state: &mut AppSettingsState, family| state.actions.pick_font_family(family)),
        Rc::new(|state: &mut AppSettingsState, family| state.actions.download_font(&family)),
    ));
    rows.push(any(group_label("font size", colors)));
    rows.push(size_row(detail.prefs, colors));
    rows.push(any(group_label("cursor", colors)));
    rows.push(cursor_row(detail.prefs.cursor_style));
    rows.push(any(group_label("theme", colors)));
    rows.push(any(theme_tabs(
        detail.tab,
        |state: &mut AppSettingsState, mode| state.theme_tab = mode,
    )));
    for (family, members) in &detail.families {
        rows.push(any(family_header(family, colors)));
        rows.extend(theme_grid(members, detail, colors));
    }
    if !detail.pro {
        rows.push(upgrade_card(colors));
    }
    rows
}

fn preview(prefs: &AppearancePrefs, colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    let family = crate::fonts::resolve_terminal_family(&prefs.font_family);
    let size = prefs.font_size_px as f32;
    let line = |content: String, ink| {
        text(content).style(
            inked(&theme.type_scale.body_small, ink)
                .with_family(family.clone())
                .with_size(size),
        )
    };
    let summary = format!(
        "# {} \u{b7} {} \u{b7} {} cursor",
        crate::fonts::display_name(&prefs.font_family),
        prefs.font_size_label(),
        prefs.cursor_style.label()
    );
    let lines = stretch_column((
        line(
            "\u{276f} cargo test --test term_widget".to_string(),
            colors.fg,
        ),
        line("   Compiling muxr".to_string(), colors.fg_dim),
        line(summary, colors.fg_dim),
        line(
            "test result: ok. 23 passed; 0 failed".to_string(),
            colors.success,
        ),
    ));
    any(Padding(
        EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
        container(Padding(EdgeInsets::all(PREVIEW_PAD), lines))
            .fill(colors.void)
            .border(colors.rule, HAIRLINE)
            .radius(theme.shape.small),
    ))
}

fn size_row(prefs: &AppearancePrefs, colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    let stepper = glyph_stepper::<AppSettingsState>(f64::from(prefs.font_size_px))
        .range(f64::from(FONT_SIZE_MIN_PX), f64::from(FONT_SIZE_MAX_PX))
        .step(1.0)
        .format(|value| font_size_label(value as u32))
        .on_change(|state: &mut AppSettingsState, value| state.actions.set_font_size(value as u32));
    any(Padding(
        EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
        centered_row(vec![
            inflexible(stepper),
            flexible(
                1,
                text(PINCH_CAPTION).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
            ),
        ])
        .gap(spacing::XL),
    ))
}

fn cursor_row(current: CursorStyle) -> AnyView<AppSettingsState> {
    let labels = CursorStyle::ALL
        .iter()
        .map(|style| style.label().to_string())
        .collect();
    let selected = CursorStyle::ALL
        .iter()
        .position(|style| *style == current)
        .unwrap_or(0);
    any(Padding(
        EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
        frust::Align(
            frust::Alignment::new(-1.0, 0.0),
            segmented_control(
                labels,
                selected,
                |state: &mut AppSettingsState, index: usize| {
                    state.actions.pick(PickerKind::CursorStyle, index)
                },
            ),
        ),
    ))
}

fn theme_grid(
    members: &[ThemeInfo],
    detail: &TerminalDetail<'_>,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    members
        .chunks(GRID_COLUMNS)
        .map(|chunk| {
            let mut cells: Vec<_> = chunk
                .iter()
                .map(|info| {
                    let id = info.id;
                    let model = ThemeRow {
                        current: id == detail.current_theme,
                        locked: !crate::ui::themes::is_free(id) && detail.locked,
                        info: *info,
                    };
                    flexible(
                        1,
                        theme_tile(&model, colors, move |state: &mut AppSettingsState| {
                            state.pick_theme(id)
                        }),
                    )
                })
                .collect();
            while cells.len() < GRID_COLUMNS {
                cells.push(flexible(1, SizedBox::<AppSettingsState>(None, Some(0.0))));
            }
            any(Padding(
                EdgeInsets::symmetric(ROW_PAD_X, spacing::TIGHT),
                FlexView::new(frust::Axis::Horizontal, cells)
                    .cross_axis(CrossAxisAlignment::Start)
                    .gap(spacing::SM),
            ))
        })
        .collect()
}

fn upgrade_card(colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    any(Padding(
        EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
        glyph_card::<AppSettingsState>()
            .title(text(UPGRADE_TITLE).style(inked(&theme.type_scale.label_large, colors.fg)))
            .desc(
                stretch_column((
                    text(UPGRADE_COPY).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
                    button(UPGRADE_LABEL, |state: &mut AppSettingsState| {
                        state.actions.open_upgrade_sheet()
                    })
                    .style(ButtonStyle::Primary)
                    .small(),
                ))
                .gap(spacing::BASE),
            ),
    ))
}
