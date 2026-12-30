//! The leading marks of action rows and grid cells, and the app's own icon sources for them.

use frust::authoring::Color;
use frust::{EdgeInsets, IconData, IconSource, Padding, View, icon};

use crate::ui::palette::{Palette, active_theme};
use crate::ui::spacing;

const ROW_MARK: f64 = 18.0;
const CELL_MARK: f64 = 16.0;

pub const TERMINAL_PROMPT: IconSource = IconSource {
    d: "M 5 4 H 19 Q 21 4 21 6 V 18 Q 21 20 19 20 H 5 Q 3 20 3 18 V 6 Q 3 4 5 4 Z \
        M 5 6 V 18 H 19 V 6 Z M 6.3 9.4 L 7.7 8 L 11.7 12 L 7.7 16 L 6.3 14.6 L 8.9 12 Z \
        M 12.5 14 H 17 V 16 H 12.5 Z",
    design: 24.0,
};

pub const EYE: IconSource = IconSource {
    d: "M 1 12 Q 5 4.5 12 4.5 Q 19 4.5 23 12 Q 19 19.5 12 19.5 Q 5 19.5 1 12 Z \
        M 3.3 12 Q 6.5 17.5 12 17.5 Q 17.5 17.5 20.7 12 Q 17.5 6.5 12 6.5 Q 6.5 6.5 3.3 12 Z \
        M 12 8.5 Q 15.5 8.5 15.5 12 Q 15.5 15.5 12 15.5 Q 8.5 15.5 8.5 12 Q 8.5 8.5 12 8.5 Z",
    design: 24.0,
};

/// The mark ahead of a list row's label, in the danger colour when the row destroys something.
pub fn row_mark<S: 'static>(data: impl Into<IconData>, danger: bool) -> impl View<S> {
    mark(data.into(), ROW_MARK, danger)
}

pub fn cell_mark<S: 'static>(data: impl Into<IconData>, danger: bool) -> impl View<S> {
    mark(data.into(), CELL_MARK, danger)
}

/// The right padding widens the row's own gap to the label to `spacing::BASE`.
fn mark<S: 'static>(data: IconData, size: f64, danger: bool) -> impl View<S> {
    let colors = Palette::from_theme(&active_theme());
    let ink: Color = if danger {
        colors.error
    } else {
        colors.fg_muted
    };
    Padding(
        EdgeInsets {
            left: 0.0,
            top: 0.0,
            right: spacing::BASE - spacing::MD,
            bottom: 0.0,
        },
        icon(data).size(size).color(ink),
    )
}
