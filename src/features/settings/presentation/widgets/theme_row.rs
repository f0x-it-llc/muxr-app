//! One theme picker row: a swatch painted in the theme's own colours, its name, a Pro tag when
//! the entitlement cannot install it and a check on the installed one; the whole row is the tap.

use frust::icons::CHECK;
use frust::{
    Align, Alignment, Color, CrossAxisAlignment, EdgeInsets, GestureDetector, Padding, SizedBox,
    View, colored_box, column, container, divider, flexible, icon, inflexible, row, semantics,
    text,
};
use frust_glyph::{segmented_control, tag};

use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::themes::{ThemeInfo, ThemeMode};

use super::pickers::CHECK_SIZE;
use super::pro::PRO_TAG_LABEL;
use super::rows::{
    GROUP_PAD_BOTTOM, GROUP_PAD_TOP, HAIRLINE, RADIUS_FULL, ROW_GAP, ROW_PAD_X, ROW_PAD_Y,
    centered_row, group_label, stretch_column,
};

/// The row's accessible value when it is the installed theme.
pub const CURRENT_THEME_VALUE: &str = "current";
pub const DARK_TAB: &str = "dark";
pub const LIGHT_TAB: &str = "light";
/// Every platform shows both tabs, in this order.
const THEME_TABS: [(ThemeMode, &str); 2] =
    [(ThemeMode::Dark, DARK_TAB), (ThemeMode::Light, LIGHT_TAB)];

const TILE_HEIGHT: f64 = 84.0;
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
        colors.amber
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
        children.push(inflexible(icon(CHECK).size(CHECK_SIZE).color(colors.amber)));
    }
    let body = stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            centered_row(children).gap(ROW_GAP),
        ),
        divider(colors.rule),
    ));
    let node = semantics(GestureDetector(body).on_tap(on_tap))
        .button()
        .label(model.info.name);
    match model.accessible_value() {
        value if value.is_empty() => node,
        value => node.value(value),
    }
}

/// The workbench's picker cell: the swatch over the name, with the Pro tag and the check beside it.
pub(in super::super) fn theme_tile<S: 'static>(
    model: &ThemeRow,
    colors: &Palette,
    on_tap: impl Fn(&mut S) + 'static,
) -> impl View<S> {
    let theme = active_theme();
    let ink = if model.current {
        colors.amber
    } else {
        colors.fg
    };
    let mut caption = vec![flexible(
        1,
        text(model.info.name).style(inked(&theme.type_scale.label_small, ink)),
    )];
    if model.locked {
        caption.push(inflexible(tag::<S>(PRO_TAG_LABEL)));
    }
    if model.current {
        caption.push(inflexible(icon(CHECK).size(CHECK_SIZE).color(colors.amber)));
    }
    let border = if model.current {
        colors.amber
    } else {
        colors.rule
    };
    let body = SizedBox::<S>(None, Some(TILE_HEIGHT)).child(
        container(Padding(
            EdgeInsets::all(spacing::SM),
            stretch_column((
                swatch::<S>(&model.info.swatch, colors),
                centered_row(caption).gap(spacing::XS),
            ))
            .gap(spacing::SM),
        ))
        .fill(colors.raised)
        .border(border, HAIRLINE)
        .radius(theme.shape.small),
    );
    let node = semantics(GestureDetector(body).on_tap(on_tap))
        .button()
        .label(model.info.name);
    match model.accessible_value() {
        value if value.is_empty() => node,
        value => node.value(value),
    }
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
