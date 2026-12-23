//! One theme picker row: a swatch painted in the theme's own colours, its name, a Pro tag when
//! the entitlement cannot install it and a check on the installed one; the whole row is the tap.

use frust::authoring::text::TextOverflow;
use frust::icons::CHECK;
use frust::{
    Align, Alignment, Color, CrossAxisAlignment, EdgeInsets, GestureDetector, Padding, SizedBox,
    View, colored_box, column, container, divider, flexible, icon, inflexible, row, semantics,
    stack, text,
};
use frust_glyph::{segmented_control, tag};

use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::themes::{ThemeInfo, ThemeMode};

use super::pickers::CHECK_SIZE;
use super::pro::PRO_TAG_LABEL;
use super::rows::{
    CONTROL_RADIUS, GROUP_PAD_BOTTOM, GROUP_PAD_TOP, HAIRLINE, RADIUS_FULL, ROW_GAP, ROW_PAD_X,
    ROW_PAD_Y, centered_row, group_label, rounded_fill, stretch_column,
};

/// The row's accessible value when it is the installed theme.
pub const CURRENT_THEME_VALUE: &str = "current";
pub const DARK_TAB: &str = "dark";
pub const LIGHT_TAB: &str = "light";
/// Every platform shows both tabs, in this order.
const THEME_TABS: [(ThemeMode, &str); 2] =
    [(ThemeMode::Dark, DARK_TAB), (ThemeMode::Light, LIGHT_TAB)];

const CARD_HEIGHT: f64 = 58.0;
const CARD_PAD: f64 = 10.0;
const CARD_BAR_HEIGHT: f64 = 4.0;
const CARD_BAR_RADIUS: f64 = 2.0;
const CARD_BAR_GAP: f64 = 5.0;
const CARD_DOT: f64 = 6.0;
const CARD_DOTS: usize = 5;
const CARD_CURRENT_BORDER: f64 = 2.0;
const CARD_NAME_SIZE: f32 = 11.0;
const SWATCH_WIDTH: f64 = 44.0;
const SWATCH_HEIGHT: f64 = 30.0;
const SWATCH_BAR_HEIGHT: f64 = 3.0;
const SWATCH_BARS: [f64; 2] = [20.0, 12.0];
const SWATCH_DOT: f64 = 4.0;

pub(in super::super) struct ThemeRow {
    pub(in super::super) info: ThemeInfo,
    pub(in super::super) current: bool,
    pub(in super::super) locked: bool,
}

impl ThemeRow {
    fn accessible_value(&self) -> String {
        let marks: Vec<&str> = [
            (self.current, CURRENT_THEME_VALUE),
            (self.locked, PRO_TAG_LABEL),
        ]
        .into_iter()
        .filter_map(|(shown, mark)| shown.then_some(mark))
        .collect();
        marks.join(", ")
    }
}

pub(in super::super) fn theme_row<S: 'static>(
    model: &ThemeRow,
    colors: &Palette,
    on_tap: impl Fn(&mut S) + 'static,
) -> impl View<S> {
    let theme = active_theme();
    let ink = if model.current {
        colors.on_selected
    } else {
        colors.fg
    };
    let mut children = vec![
        inflexible(swatch(&model.info.swatch, colors)),
        flexible(
            1,
            text(model.info.name).style(inked(&theme.type_scale.label_large, ink)),
        ),
    ];
    if model.locked {
        children.push(inflexible(tag::<S>(PRO_TAG_LABEL)));
    }
    if model.current {
        children.push(inflexible(
            icon(CHECK).size(CHECK_SIZE).color(colors.on_selected),
        ));
    }
    let body = stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            centered_row(children).gap(ROW_GAP),
        ),
        divider(colors.rule),
    ));
    let fill = if model.current {
        colors.selected
    } else {
        Color::TRANSPARENT
    };
    let node = semantics(GestureDetector(rounded_fill(body, fill, 0.0)).on_tap(on_tap))
        .button()
        .label(model.info.name);
    match model.accessible_value() {
        value if value.is_empty() => node,
        value => node.value(value),
    }
}

/// The workbench's picker cell: a swatch painted in the theme's colours with the name under it,
/// the Pro tag on the swatch of a locked theme and the selection border on the installed one.
pub(in super::super) fn theme_card<S: 'static>(
    model: &ThemeRow,
    colors: &Palette,
    on_tap: impl Fn(&mut S) + 'static,
) -> impl View<S> {
    let theme = active_theme();
    let name = text(model.info.name)
        .style(inked(&theme.type_scale.body_small, colors.fg).with_size(CARD_NAME_SIZE))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let body = stretch_column((card_swatch::<S>(model, colors), name)).gap(spacing::XS);
    let node = semantics(GestureDetector(body).on_tap(on_tap))
        .button()
        .label(model.info.name);
    match model.accessible_value() {
        value if value.is_empty() => node,
        value => node.value(value),
    }
}

/// The card's swatch: two text bars over a row of ANSI dots, on the theme's background.
fn card_swatch<S: 'static>(model: &ThemeRow, colors: &Palette) -> impl View<S> {
    let [background, foreground, ansi @ ..] = model.info.swatch;
    let accent = ansi[2];
    let bar = |ink: Color, filled: u32, empty: u32| {
        row::<S>()
            .flex(
                filled,
                SizedBox::<S>(None, Some(CARD_BAR_HEIGHT)).child(
                    colored_box::<S>()
                        .fill(ink)
                        .radius(CARD_BAR_RADIUS)
                        .expand(),
                ),
            )
            .flex(empty, SizedBox::<S>(None, Some(CARD_BAR_HEIGHT)))
    };
    let dots =
        ansi.into_iter()
            .take(CARD_DOTS)
            .fold(row::<S>().gap(spacing::TIGHT), |dots, ink| {
                dots.child(
                    colored_box::<S>()
                        .fill(ink)
                        .radius(RADIUS_FULL)
                        .size(CARD_DOT, CARD_DOT),
                )
            });
    let inner = column::<S>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .gap(CARD_BAR_GAP)
        .child(bar(foreground, 3, 2))
        .child(bar(accent, 3, 5))
        .flex(1, SizedBox::<S>(None, None))
        .child(dots);
    let border = if model.current {
        (colors.on_selected, CARD_CURRENT_BORDER)
    } else {
        (colors.rule, HAIRLINE)
    };
    let face = container(Padding(EdgeInsets::all(CARD_PAD), inner))
        .fill(background)
        .border(border.0, border.1)
        .radius(CONTROL_RADIUS);
    let swatch = SizedBox::<S>(None, Some(CARD_HEIGHT)).child(face);
    let tag = model.locked.then(|| {
        Align(
            Alignment::new(1.0, -1.0),
            Padding(EdgeInsets::all(spacing::XS), tag::<S>(PRO_TAG_LABEL)),
        )
    });
    stack().child(swatch).children(tag)
}

/// The dark and light switch on its own, for a caption row of the workbench's theme picker.
pub(in super::super) fn theme_switch<S: 'static>(
    tab: ThemeMode,
    on_select: impl Fn(&mut S, ThemeMode) + 'static,
) -> impl View<S> {
    let selected = THEME_TABS
        .iter()
        .position(|(mode, _)| *mode == tab)
        .unwrap_or(0);
    let labels = THEME_TABS
        .iter()
        .map(|(_, label)| (*label).to_string())
        .collect();
    segmented_control(labels, selected, move |state: &mut S, index: usize| {
        if let Some((mode, _)) = THEME_TABS.get(index) {
            on_select(state, *mode);
        }
    })
}

pub(in super::super) fn theme_tabs<S: 'static>(
    tab: ThemeMode,
    on_select: impl Fn(&mut S, ThemeMode) + 'static,
) -> impl View<S> {
    let selected = THEME_TABS
        .iter()
        .position(|(mode, _)| *mode == tab)
        .unwrap_or(0);
    let labels = THEME_TABS
        .iter()
        .map(|(_, label)| (*label).to_string())
        .collect();
    Padding(
        EdgeInsets {
            left: ROW_PAD_X,
            top: GROUP_PAD_TOP,
            right: ROW_PAD_X,
            bottom: GROUP_PAD_BOTTOM,
        },
        Align(
            Alignment::new(-1.0, 0.0),
            segmented_control(labels, selected, move |state: &mut S, index: usize| {
                if let Some((mode, _)) = THEME_TABS.get(index) {
                    on_select(state, *mode);
                }
            }),
        ),
    )
}

/// Painted upper-case like every settings group, announced as a heading in the family's own case.
pub(in super::super) fn family_header<S: 'static>(family: &str, colors: &Palette) -> impl View<S> {
    semantics(group_label::<S>(family, colors))
        .heading(2)
        .label(family)
}

/// Background, two foreground text bars, then ANSI 1 to 6 as dots.
fn swatch<S: 'static>(colors: &[Color; 8], palette: &Palette) -> impl View<S> {
    let [background, foreground, ansi @ ..] = *colors;
    let dots = ansi.iter().fold(row().gap(spacing::MICRO), |dots, ink| {
        dots.child(
            colored_box::<S>()
                .fill(*ink)
                .radius(RADIUS_FULL)
                .size(SWATCH_DOT, SWATCH_DOT),
        )
    });
    let bars = SWATCH_BARS.iter().fold(
        column()
            .gap(spacing::MICRO)
            .cross_axis(CrossAxisAlignment::Start),
        |bars, width| {
            bars.child(
                colored_box::<S>()
                    .fill(foreground)
                    .radius(RADIUS_FULL)
                    .size(*width, SWATCH_BAR_HEIGHT),
            )
        },
    );
    container(bars.child(dots))
        .fill(background)
        .border(palette.rule, HAIRLINE)
        .radius(active_theme().shape.extra_small)
        .size_centered(SWATCH_WIDTH, SWATCH_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::themes::{MUXR_DARK_ID, find};

    fn row_for(current: bool, locked: bool) -> ThemeRow {
        ThemeRow {
            info: find(MUXR_DARK_ID).expect("Muxr Dark is in the catalogue"),
            current,
            locked,
        }
    }

    #[test]
    fn the_accessible_value_names_each_mark_the_row_paints() {
        assert_eq!(row_for(false, false).accessible_value(), "");
        assert_eq!(row_for(true, false).accessible_value(), CURRENT_THEME_VALUE);
        assert_eq!(row_for(false, true).accessible_value(), PRO_TAG_LABEL);
        assert_eq!(row_for(true, true).accessible_value(), "current, Pro");
    }
}
