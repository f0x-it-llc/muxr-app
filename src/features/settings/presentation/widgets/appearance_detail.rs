//! The app's own settings rows, shared by the phone's cards and the two-pane detail: the terminal
//! font and cursor, the theme and its brightness, the pane sizes under a live preview, and the
//! themes block the theme route shows.

use frust::{
    AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, FlexView, GestureDetector, Padding,
    SizedBox, any, button, container, flexible, inflexible, semantics, text,
};
use frust_glyph::{glyph_stepper, segmented_control};

use crate::features::settings::domain::entities::{
    AppearancePrefs, CursorStyle, FONT_SIZE_MAX_PX, FONT_SIZE_MIN_PX, PANE_GAP_MAX_PX,
    PANE_GAP_STEP_PX, PANE_INSET_MAX_PX, PANE_INSET_STEP_PX,
};
use crate::features::settings::presentation::app_pages::AppSettingsState;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::themes::{ThemeInfo, ThemeMode};

use super::groups::THEME_LABEL;
use super::pickers::PickerKind;
use super::rows::{
    self, DETAIL_GAP, DETAIL_PAD_X, HAIRLINE, PANEL_RADIUS, ROW_PAD_X, RowAction, RowHost, RowMark,
    ValueTone, caption, centered_row, control_row, settings_row, stretch_column,
};
use super::theme_row::{DARK_TAB, LIGHT_TAB, ThemeRow, theme_card, theme_switch};

const FONT_FAMILY_LABEL: &str = "font family";
const FONT_SIZE_LABEL: &str = "font size";
const CURSOR_LABEL: &str = "cursor style";
const BRIGHTNESS_LABEL: &str = "brightness";
const PINCH_CAPTION: &str = "or pinch in a pane";
const GAP_CAPTION: &str = "pane spacing";
const GAP_SUBLINE: &str = "space between pane frames; applies to the tablet layout";
const INSET_CAPTION: &str = "pane padding";
const INSET_SUBLINE: &str = "space inside each pane frame; applies to the tablet layout";
const UPGRADE_TITLE: &str = "Muxr Pro";
const UPGRADE_COPY: &str = "Every theme, more servers and the server monitor. One-time purchase.";
const UPGRADE_LABEL: &str = "Upgrade";
const CREDITS_LINK: &str = "theme credits \u{2014} open-source licences \u{2192}";
/// The segments of the brightness control, in [`BRIGHTNESSES`] order.
const BRIGHTNESS_LABELS: [&str; 2] = ["Dark", "Light"];
const BRIGHTNESSES: [ThemeMode; 2] = [ThemeMode::Dark, ThemeMode::Light];
const PREVIEW_PAD_X: f64 = spacing::XL;
const PREVIEW_PAD_Y: f64 = spacing::BASE;
const PREVIEW_GAP: f64 = 18.0;
const VALUE_WIDTH: f64 = 56.0;
const UPGRADE_PAD_X: f64 = spacing::LG;
const UPGRADE_PAD_Y: f64 = spacing::BASE;
const GRID_GAP: f64 = spacing::LG;
const LIST_WIDTH: f64 = 240.0;
const CARD_MIN_WIDTH: f64 = 72.0;
const MIN_GRID_COLUMNS: usize = 2;
const MAX_GRID_COLUMNS: usize = 4;

/// The other brightness of `current`, where its family holds exactly one theme of each.
pub(in super::super) fn counterpart(
    catalogue: &[ThemeInfo],
    current: &ThemeInfo,
) -> Option<&'static str> {
    let family = |mode: ThemeMode| {
        let mut members = catalogue
            .iter()
            .filter(move |info| info.family == current.family && info.mode == mode);
        members
            .next()
            .filter(|_| members.next().is_none())
            .map(|info| info.id)
    };
    let (dark, light) = (family(ThemeMode::Dark)?, family(ThemeMode::Light)?);
    Some(match current.mode {
        ThemeMode::Dark => light,
        ThemeMode::Light => dark,
    })
}

/// As many theme cards as the detail's width holds, between two and four.
pub(in super::super) fn grid_columns(stage_width: f64, full: bool) -> usize {
    let detail = stage_width - if full { LIST_WIDTH } else { 0.0 };
    let room = detail - 2.0 * DETAIL_PAD_X;
    let fits = ((room + GRID_GAP) / (CARD_MIN_WIDTH + GRID_GAP))
        .floor()
        .max(0.0) as usize;
    fits.clamp(MIN_GRID_COLUMNS, MAX_GRID_COLUMNS)
}

/// The terminal font preview, inset as a row is.
pub(in super::super) fn preview_block(
    prefs: &AppearancePrefs,
    colors: &Palette,
) -> AnyView<AppSettingsState> {
    inset(preview(prefs, colors), PREVIEW_GAP)
}

pub(in super::super) fn terminal_rows(
    prefs: &AppearancePrefs,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    vec![
        settings_row(
            rows::MARK_FONT_FAMILY,
            FONT_FAMILY_LABEL,
            // The display name, not the persisted family.
            crate::fonts::display_name(&prefs.font_family),
            ValueTone::Plain,
            RowAction::Picker(PickerKind::FontFamily),
            colors,
        ),
        control_row(
            rows::MARK_FONT_SIZE,
            FONT_SIZE_LABEL,
            Some(PINCH_CAPTION),
            stepper_control(
                FONT_SIZE_LABEL,
                prefs.font_size_px,
                (FONT_SIZE_MIN_PX, FONT_SIZE_MAX_PX, 1),
                |state, value| state.actions.set_font_size(value as u32),
            ),
            colors,
        ),
        control_row(
            rows::MARK_CURSOR,
            CURSOR_LABEL,
            None,
            cursor_control(prefs.cursor_style),
            colors,
        ),
    ]
}

/// `current` is the effective theme, which a lapsed entitlement may hold below the stored one.
pub(in super::super) fn appearance_rows(
    current: &ThemeInfo,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    let selected = BRIGHTNESSES
        .iter()
        .position(|mode| *mode == current.mode)
        .unwrap_or(0);
    let labels = BRIGHTNESS_LABELS
        .iter()
        .map(|label| (*label).to_string())
        .collect();
    let brightness = segmented_control(
        labels,
        selected,
        |state: &mut AppSettingsState, index: usize| {
            if let Some(mode) = BRIGHTNESSES.get(index) {
                state.choose_brightness(*mode);
            }
        },
    );
    let [background, _, accents @ ..] = current.swatch;
    vec![
        settings_row(
            RowMark::Swatch(background, accents[2]),
            THEME_LABEL,
            current.name,
            ValueTone::Plain,
            RowAction::Theme,
            colors,
        ),
        control_row(
            rows::MARK_BRIGHTNESS,
            BRIGHTNESS_LABEL,
            None,
            any(semantics(brightness).label(BRIGHTNESS_LABEL)),
            colors,
        ),
    ]
}

/// The brightness a theme route names in its query.
pub(in super::super) fn brightness_key(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => DARK_TAB,
        ThemeMode::Light => LIGHT_TAB,
    }
}

/// The live two-pane preview, then the spacing and padding steppers.
pub(in super::super) fn spacing_rows(
    prefs: &AppearancePrefs,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    vec![
        inset(pane_preview(prefs, colors), 0.0),
        control_row(
            rows::MARK_GAP,
            GAP_CAPTION,
            Some(GAP_SUBLINE),
            stepper_control(
                GAP_CAPTION,
                prefs.pane_gap_px,
                (0, PANE_GAP_MAX_PX, PANE_GAP_STEP_PX),
                |state, value| state.actions.set_pane_gap(value as u32),
            ),
            colors,
        ),
        control_row(
            rows::MARK_INSET,
            INSET_CAPTION,
            Some(INSET_SUBLINE),
            stepper_control(
                INSET_CAPTION,
                prefs.pane_inset_px,
                (0, PANE_INSET_MAX_PX, PANE_INSET_STEP_PX),
                |state, value| state.actions.set_pane_inset(value as u32),
            ),
            colors,
        ),
    ]
}

/// Everything the themes block reads, as the build resolved it.
pub(in super::super) struct ThemesDetail {
    pub current_theme: &'static str,
    pub tab: ThemeMode,
    /// The selected brightness's themes, every family in one run.
    pub themes: Vec<ThemeInfo>,
    /// Themes outside the free set cannot be installed yet.
    pub locked: bool,
    pub pro: bool,
    pub grid_columns: usize,
}

/// The theme picker: its caption with the brightness switch, the Muxr Pro card on a free account,
/// the grid and the credits link.
pub(in super::super) fn themes_rows(
    detail: &ThemesDetail,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    let header = centered_row(vec![
        inflexible(caption::<AppSettingsState>(THEME_LABEL, colors)),
        flexible(1, SizedBox::<AppSettingsState>(None, Some(0.0))),
        inflexible(theme_switch(
            detail.tab,
            |state: &mut AppSettingsState, mode| state.theme_tab = mode,
        )),
    ]);
    let mut blocks = vec![any(header)];
    blocks.extend((!detail.pro).then(|| upgrade_card(colors)));
    blocks.push(theme_grid(detail, colors));
    blocks.push(credits_link(colors));
    vec![inset(any(stretch_column(blocks).gap(DETAIL_GAP)), 0.0)]
}

fn inset(view: AnyView<AppSettingsState>, bottom: f64) -> AnyView<AppSettingsState> {
    any(Padding(
        EdgeInsets {
            left: ROW_PAD_X,
            top: 0.0,
            right: ROW_PAD_X,
            bottom,
        },
        view,
    ))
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
    any(container(Padding(
        EdgeInsets::symmetric(PREVIEW_PAD_X, PREVIEW_PAD_Y),
        lines,
    ))
    .fill(colors.void)
    .border(colors.rule, HAIRLINE)
    .radius(PANEL_RADIUS))
}

/// Two pane frames the stored spacing apart, each padded by the stored padding.
fn pane_preview(prefs: &AppearancePrefs, colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    let family = crate::fonts::resolve_terminal_family(&prefs.font_family);
    let pane = |content: &'static str| {
        let line = text(content)
            .style(inked(&theme.type_scale.body_small, colors.fg_dim).with_family(family.clone()));
        flexible(
            1,
            container(Padding(
                EdgeInsets::all(f64::from(prefs.pane_inset_px)),
                line,
            ))
            .fill(colors.void)
            .border(colors.rule, HAIRLINE)
            .radius(theme.shape.extra_small),
        )
    };
    any(FlexView::new(
        frust::Axis::Horizontal,
        vec![pane("\u{276f} cargo test"), pane("htop")],
    )
    .cross_axis(CrossAxisAlignment::Start)
    .gap(f64::from(prefs.pane_gap_px)))
}

/// A Glyph stepper over `(min, max, step)` pixels, announced under its row's name.
fn stepper_control(
    label: &'static str,
    px: u32,
    (min, max, step): (u32, u32, u32),
    on_change: fn(&mut AppSettingsState, f64),
) -> AnyView<AppSettingsState> {
    let stepper = glyph_stepper::<AppSettingsState>(f64::from(px))
        .range(f64::from(min), f64::from(max))
        .step(f64::from(step))
        .width(VALUE_WIDTH)
        .format(|value| format!("{value:.0} px"))
        .on_change(on_change);
    any(semantics(stepper).label(label))
}

fn cursor_control(current: CursorStyle) -> AnyView<AppSettingsState> {
    let labels = CursorStyle::ALL
        .iter()
        .map(|style| style.option_label().to_string())
        .collect();
    let selected = CursorStyle::ALL
        .iter()
        .position(|style| *style == current)
        .unwrap_or(0);
    let control = segmented_control(
        labels,
        selected,
        |state: &mut AppSettingsState, index: usize| state.actions.set_cursor_style(index),
    );
    any(semantics(control).label(CURSOR_LABEL))
}

fn theme_grid(detail: &ThemesDetail, colors: &Palette) -> AnyView<AppSettingsState> {
    let columns = detail.grid_columns.max(1);
    let rows: Vec<AnyView<AppSettingsState>> = detail
        .themes
        .chunks(columns)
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
                        theme_card(&model, colors, move |state: &mut AppSettingsState| {
                            state.pick_theme(id)
                        }),
                    )
                })
                .collect();
            while cells.len() < columns {
                cells.push(flexible(1, SizedBox::<AppSettingsState>(None, Some(0.0))));
            }
            any(FlexView::new(frust::Axis::Horizontal, cells)
                .cross_axis(CrossAxisAlignment::Start)
                .gap(GRID_GAP))
        })
        .collect();
    any(stretch_column(rows).gap(GRID_GAP))
}

fn credits_link(colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    any(GestureDetector(
        text(CREDITS_LINK).style(inked(&theme.type_scale.body_small, colors.amber)),
    )
    .on_tap(|state: &mut AppSettingsState| state.row_tapped(RowAction::ThemeCredits)))
}

fn upgrade_card(colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    let body = centered_row(vec![
        inflexible(text(UPGRADE_TITLE).style(inked(
            &theme.type_scale.label_large_emphasized,
            colors.amber,
        ))),
        flexible(
            1,
            text(UPGRADE_COPY).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        ),
        inflexible(
            button(UPGRADE_LABEL, |state: &mut AppSettingsState| {
                state.actions.open_upgrade_sheet()
            })
            .style(ButtonStyle::Primary)
            .small(),
        ),
    ])
    .gap(spacing::BASE);
    any(container(Padding(
        EdgeInsets::symmetric(UPGRADE_PAD_X, UPGRADE_PAD_Y),
        body,
    ))
    .fill(colors.amber_faint)
    .border(colors.amber_border, HAIRLINE)
    .radius(PANEL_RADIUS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::themes::{MUXR_DARK_ID, MUXR_LIGHT_ID, all, find};

    #[test]
    fn the_muxr_themes_are_each_others_counterpart() {
        let catalogue = all();
        let of = |id| counterpart(&catalogue, &find(id).expect("in the catalogue"));
        assert_eq!(of(MUXR_DARK_ID), Some(MUXR_LIGHT_ID));
        assert_eq!(of(MUXR_LIGHT_ID), Some(MUXR_DARK_ID));
    }

    #[test]
    fn a_family_without_one_of_each_brightness_has_no_counterpart() {
        let catalogue = all();
        for info in &catalogue {
            let count = |mode| {
                catalogue
                    .iter()
                    .filter(|other| other.family == info.family && other.mode == mode)
                    .count()
            };
            let paired = count(ThemeMode::Dark) == 1 && count(ThemeMode::Light) == 1;
            assert_eq!(
                counterpart(&catalogue, info).is_some(),
                paired,
                "{}",
                info.id
            );
        }
    }

    #[test]
    fn the_grid_holds_two_to_four_cards() {
        assert_eq!(grid_columns(200.0, false), MIN_GRID_COLUMNS);
        assert_eq!(grid_columns(1366.0, true), MAX_GRID_COLUMNS);
    }
}
