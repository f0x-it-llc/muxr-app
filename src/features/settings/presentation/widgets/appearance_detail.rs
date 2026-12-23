//! The terminal and appearance section of the workbench settings: preview, size, cursor, pane
//! spacing and padding, the Muxr Pro card on a free account, then the font list and themes. A wide stage puts
//! the controls and fonts on the left, the card and themes on the right.

use std::rc::Rc;

use frust::{
    AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, FlexView, GestureDetector, Padding,
    SizedBox, any, button, container, flexible, inflexible, text,
};
use frust_glyph::{glyph_stepper, segmented_control};

use crate::features::settings::domain::entities::{
    AppearancePrefs, CursorStyle, FONT_SIZE_MAX_PX, FONT_SIZE_MIN_PX, PANE_GAP_MAX_PX,
    PANE_GAP_STEP_PX, PANE_INSET_MAX_PX, PANE_INSET_STEP_PX, font_size_label,
};
use crate::features::settings::presentation::app_pages::AppSettingsState;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::themes::{ThemeInfo, ThemeMode};

use super::font_picker::{FontPicker, inline_font_buttons};
use super::pickers::PickerKind;
use super::rows::{
    DETAIL_GAP, DETAIL_PAD_X, HAIRLINE, PANEL_RADIUS, ROW_PAD_X, RowAction, RowHost, caption,
    centered_row, h_gap, stretch_column,
};
use super::theme_row::{ThemeRow, theme_card, theme_switch};

const PINCH_CAPTION: &str = "or pinch in a pane";
const GAP_CAPTION: &str = "pane spacing";
const GAP_SUBLINE: &str = "space between pane frames; applies to the tablet layout";
const INSET_CAPTION: &str = "pane padding";
const INSET_SUBLINE: &str = "space inside each pane frame; applies to the tablet layout";
const UPGRADE_TITLE: &str = "Muxr Pro";
const UPGRADE_COPY: &str = "Every theme, more servers and the server monitor. One-time purchase.";
const UPGRADE_LABEL: &str = "Upgrade";
const CREDITS_LINK: &str = "theme credits \u{2014} open-source licences \u{2192}";
const PREVIEW_PAD_X: f64 = spacing::XL;
const PREVIEW_PAD_Y: f64 = spacing::BASE;
const PREVIEW_GAP: f64 = 18.0;
const LEFT_COLUMN_WIDTH: f64 = 360.0;
const COLUMN_GAP: f64 = 28.0;
const GRID_GAP: f64 = spacing::LG;
const VALUE_WIDTH: f64 = 56.0;
const UPGRADE_PAD_X: f64 = spacing::LG;
const UPGRADE_PAD_Y: f64 = spacing::BASE;

const LIST_WIDTH: f64 = 240.0;
const CARD_MIN_WIDTH: f64 = 72.0;
const MIN_GRID_COLUMNS: usize = 2;
const MAX_GRID_COLUMNS: usize = 4;

/// Everything the section reads, as the build resolved it.
pub(in super::super) struct TerminalDetail<'a> {
    pub prefs: &'a AppearancePrefs,
    pub fonts: &'a FontPicker,
    pub current_theme: &'static str,
    pub tab: ThemeMode,
    /// The selected brightness's themes, every family in one run.
    pub themes: Vec<ThemeInfo>,
    /// Themes outside the free set cannot be installed yet.
    pub locked: bool,
    pub pro: bool,
    pub layout: TerminalLayout,
}

/// How the section arranges itself in the stage it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct TerminalLayout {
    /// The controls and font list beside the themes rather than above them.
    pub side_by_side: bool,
    pub grid_columns: usize,
}

impl TerminalLayout {
    /// From the stage's width and whether it is in the Full band: the controls go beside the
    /// themes when the room left holds two cards, and the grid takes as many cards as fit.
    pub(in super::super) fn of(stage_width: f64, full: bool) -> Self {
        let detail = stage_width - if full { LIST_WIDTH } else { 0.0 };
        let room = detail - 2.0 * DETAIL_PAD_X;
        let beside = room - LEFT_COLUMN_WIDTH - COLUMN_GAP;
        let side_by_side = full && beside >= 2.0 * CARD_MIN_WIDTH + GRID_GAP;
        let room = if side_by_side { beside } else { room };
        let fits = ((room + GRID_GAP) / (CARD_MIN_WIDTH + GRID_GAP))
            .floor()
            .max(0.0) as usize;
        TerminalLayout {
            side_by_side,
            grid_columns: fits.clamp(MIN_GRID_COLUMNS, MAX_GRID_COLUMNS),
        }
    }
}

pub(in super::super) fn terminal_rows(
    detail: &TerminalDetail<'_>,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    let inset = |view: AnyView<AppSettingsState>, bottom: f64| {
        any(Padding(
            EdgeInsets {
                left: ROW_PAD_X,
                top: 0.0,
                right: ROW_PAD_X,
                bottom,
            },
            view,
        ))
    };
    let mut controls = control_blocks(detail, colors);
    let upgrade = (!detail.pro).then(|| upgrade_card(colors));
    let body = if detail.layout.side_by_side {
        controls.extend(font_blocks(detail, colors));
        let mut themes: Vec<AnyView<AppSettingsState>> = upgrade.into_iter().collect(); // erasure: keep accumulator into Vec<AnyView>
        themes.extend(theme_blocks(detail, colors));
        any(FlexView::new(
            frust::Axis::Horizontal,
            vec![
                inflexible(
                    SizedBox::<AppSettingsState>(Some(LEFT_COLUMN_WIDTH), None)
                        .child(stretch_column(controls).gap(DETAIL_GAP)),
                ),
                h_gap(COLUMN_GAP),
                flexible(1, stretch_column(themes).gap(DETAIL_GAP)),
            ],
        )
        .cross_axis(CrossAxisAlignment::Start))
    } else {
        controls.extend(upgrade);
        controls.extend(font_blocks(detail, colors));
        any(stretch_column((
            stretch_column(controls).gap(DETAIL_GAP),
            stretch_column(theme_blocks(detail, colors)).gap(DETAIL_GAP),
        ))
        .gap(COLUMN_GAP))
    };
    vec![
        inset(preview(detail.prefs, colors), PREVIEW_GAP),
        inset(body, 0.0),
    ]
}

/// A caption that opens a further group within a column.
fn group_caption(label: &str, colors: &Palette) -> AnyView<AppSettingsState> {
    any(Padding(
        EdgeInsets {
            left: 0.0,
            top: spacing::XS,
            right: 0.0,
            bottom: 0.0,
        },
        caption::<AppSettingsState>(label, colors),
    ))
}

/// Font size, cursor, pane spacing and pane padding, each under its caption.
fn control_blocks(detail: &TerminalDetail<'_>, colors: &Palette) -> Vec<AnyView<AppSettingsState>> {
    vec![
        any(caption("font size", colors)),
        size_row(detail.prefs, colors),
        group_caption("cursor", colors),
        cursor_row(detail.prefs.cursor_style),
        group_caption(GAP_CAPTION, colors),
        gap_row(detail.prefs.pane_gap_px, colors),
        group_caption(INSET_CAPTION, colors),
        inset_row(detail.prefs.pane_inset_px, colors),
    ]
}

/// The font family caption and the font list.
fn font_blocks(detail: &TerminalDetail<'_>, colors: &Palette) -> Vec<AnyView<AppSettingsState>> {
    let mut blocks = vec![group_caption("font family", colors)];
    blocks.extend(inline_font_buttons::<AppSettingsState>(
        detail.fonts,
        colors,
        Rc::new(|state: &mut AppSettingsState, family| state.actions.pick_font_family(family)),
        Rc::new(|state: &mut AppSettingsState, family| state.actions.download_font(&family)),
    ));
    blocks
}

/// The theme picker: its caption with the brightness switch, the grid and the credits link.
fn theme_blocks(detail: &TerminalDetail<'_>, colors: &Palette) -> Vec<AnyView<AppSettingsState>> {
    let header = centered_row(vec![
        inflexible(caption::<AppSettingsState>("theme", colors)),
        flexible(1, SizedBox::<AppSettingsState>(None, Some(0.0))),
        inflexible(theme_switch(
            detail.tab,
            |state: &mut AppSettingsState, mode| state.theme_tab = mode,
        )),
    ]);
    vec![
        any(header),
        theme_grid(detail, colors),
        credits_link(colors),
    ]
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

fn size_row(prefs: &AppearancePrefs, colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    let stepper = glyph_stepper::<AppSettingsState>(f64::from(prefs.font_size_px))
        .range(f64::from(FONT_SIZE_MIN_PX), f64::from(FONT_SIZE_MAX_PX))
        .step(1.0)
        .width(VALUE_WIDTH)
        .format(|value| font_size_label(value as u32))
        .on_change(|state: &mut AppSettingsState, value| state.actions.set_font_size(value as u32));
    any(centered_row(vec![
        inflexible(stepper),
        flexible(
            1,
            text(PINCH_CAPTION).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        ),
    ])
    .gap(spacing::BASE))
}

fn gap_row(gap_px: u32, colors: &Palette) -> AnyView<AppSettingsState> {
    pane_px_row(
        gap_px,
        (PANE_GAP_MAX_PX, PANE_GAP_STEP_PX),
        GAP_SUBLINE,
        colors,
        |state, value| state.actions.set_pane_gap(value as u32),
    )
}

fn inset_row(inset_px: u32, colors: &Palette) -> AnyView<AppSettingsState> {
    pane_px_row(
        inset_px,
        (PANE_INSET_MAX_PX, PANE_INSET_STEP_PX),
        INSET_SUBLINE,
        colors,
        |state, value| state.actions.set_pane_inset(value as u32),
    )
}

/// A stepper from zero to `max` in `step`s beside its subline.
fn pane_px_row(
    px: u32,
    (max, step): (u32, u32),
    subline: &'static str,
    colors: &Palette,
    on_change: fn(&mut AppSettingsState, f64),
) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    let stepper = glyph_stepper::<AppSettingsState>(f64::from(px))
        .range(0.0, f64::from(max))
        .step(f64::from(step))
        .width(VALUE_WIDTH)
        .format(|value| font_size_label(value as u32))
        .on_change(on_change);
    any(centered_row(vec![
        inflexible(stepper),
        flexible(
            1,
            text(subline).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        ),
    ])
    .gap(spacing::BASE))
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
    any(frust::Align(
        frust::Alignment::new(-1.0, 0.0),
        segmented_control(
            labels,
            selected,
            |state: &mut AppSettingsState, index: usize| {
                state.actions.pick(PickerKind::CursorStyle, index)
            },
        ),
    ))
}

fn theme_grid(detail: &TerminalDetail<'_>, colors: &Palette) -> AnyView<AppSettingsState> {
    let columns = detail.layout.grid_columns.max(1);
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
