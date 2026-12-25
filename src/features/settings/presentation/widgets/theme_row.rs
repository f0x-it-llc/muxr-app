//! One theme picker entry, a row or a card: a strip of the theme's own colours, its name, a Pro
//! tag when the entitlement cannot install it and a mark on the installed one; all of it is the tap.

use frust::authoring::text::TextOverflow;
use frust::icons::CHECK;
use frust::{
    Align, Alignment, Color, EdgeInsets, GestureDetector, Padding, SizedBox, View, colored_box,
    container, divider, flexible, icon, inflexible, row, semantics, text,
};
use frust_glyph::{segmented_control, tag};

use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::themes::{ThemeInfo, ThemeMode};

use super::pickers::CHECK_SIZE;
use super::pro::PRO_TAG_LABEL;
use super::rows::{
    CONTROL_RADIUS, GROUP_PAD_BOTTOM, GROUP_PAD_TOP, HAIRLINE, ROW_GAP, ROW_PAD_X, ROW_PAD_Y,
    centered_row, group_label, rounded_fill, stretch_column,
};

/// The row's accessible value when it is the installed theme.
pub const CURRENT_THEME_VALUE: &str = "current";
pub const DARK_TAB: &str = "dark";
pub const LIGHT_TAB: &str = "light";
/// Every platform shows both tabs, in this order.
const THEME_TABS: [(ThemeMode, &str); 2] =
    [(ThemeMode::Dark, DARK_TAB), (ThemeMode::Light, LIGHT_TAB)];

const CARD_PAD: f64 = spacing::SM;
const CARD_STRIP_HEIGHT: f64 = 44.0;
/// Tall enough for the Pro tag, so a locked card stands no taller than its neighbours.
const CARD_LINE_HEIGHT: f64 = 22.0;
const CARD_NAME_SIZE: f32 = 12.0;
const SWATCH_WIDTH: f64 = 44.0;
const SWATCH_HEIGHT: f64 = 30.0;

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
        inflexible(
            SizedBox::<S>(Some(SWATCH_WIDTH), None).child(swatch_strip::<S>(
                &model.info.swatch,
                SWATCH_HEIGHT,
                colors,
            )),
        ),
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

/// The tablet's picker cell: the strip over the name, the selection border on the installed one.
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
    let mut line = vec![flexible(1, name)];
    if model.locked {
        line.push(inflexible(tag::<S>(PRO_TAG_LABEL)));
    }
    let body = stretch_column((
        swatch_strip::<S>(&model.info.swatch, CARD_STRIP_HEIGHT, colors),
        SizedBox::<S>(None, Some(CARD_LINE_HEIGHT)).child(centered_row(line).gap(spacing::TIGHT)),
    ))
    .gap(CARD_PAD);
    let border = if model.current {
        colors.on_selected
    } else {
        colors.rule
    };
    let face = container(Padding(EdgeInsets::all(CARD_PAD), body))
        .fill(colors.surface)
        .border(border, HAIRLINE)
        .radius(CONTROL_RADIUS);
    let node = semantics(GestureDetector(face).on_tap(on_tap))
        .button()
        .label(model.info.name);
    match model.accessible_value() {
        value if value.is_empty() => node,
        value => node.value(value),
    }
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

/// Background, foreground, success (ANSI 2) and info (ANSI 6), side by side.
fn swatch_strip<S: 'static>(
    swatch: &[Color; 8],
    height: f64,
    palette: &Palette,
) -> impl View<S> + use<S> {
    let [background, foreground, _, success, _, _, _, info] = *swatch;
    let strip =
        [background, foreground, success, info]
            .into_iter()
            .fold(row::<S>(), |strip, ink| {
                strip.flex(
                    1,
                    SizedBox::<S>(None, Some(height - 2.0 * HAIRLINE))
                        .child(colored_box::<S>().fill(ink).expand()),
                )
            });
    container(Padding(EdgeInsets::all(HAIRLINE), strip)).border(palette.rule, HAIRLINE)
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
