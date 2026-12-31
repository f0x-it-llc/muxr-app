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

pub const KEY: IconSource = IconSource {
    d: "M 8 10.1 C 10.71 10.1 12.9 12.29 12.9 15 C 12.9 17.71 10.71 19.9 8 19.9 \
        C 5.29 19.9 3.1 17.71 3.1 15 C 3.1 12.29 5.29 10.1 8 10.1 Z \
        M 8 11.9 C 6.29 11.9 4.9 13.29 4.9 15 C 4.9 16.71 6.29 18.1 8 18.1 \
        C 9.71 18.1 11.1 16.71 11.1 15 C 11.1 13.29 9.71 11.9 8 11.9 Z \
        M 10.36 11.36 L 19.36 2.36 L 20.64 3.64 L 11.64 12.64 Z \
        M 16.64 6.36 L 19.64 9.36 L 18.36 10.64 L 15.36 7.64 Z",
    design: 24.0,
};

/// A heartbeat line: flat, a spike up, a spike down, flat.
pub const PULSE: IconSource = IconSource {
    d: "M 2 11 H 6.36 L 10.19 2.71 L 14.19 15.71 L 16.36 11 H 22 V 13 H 17.64 L 13.81 21.29 \
        L 9.81 8.29 L 7.64 13 H 2 Z",
    design: 24.0,
};

/// Two stacked units of a rack, each with its light.
pub const SERVER_RACK: IconSource = IconSource {
    d: "M 5 4 H 19 Q 21 4 21 6 V 18 Q 21 20 19 20 H 5 Q 3 20 3 18 V 6 Q 3 4 5 4 Z \
        M 5 6 V 11 H 19 V 6 Z M 5 13 V 18 H 19 V 13 Z \
        M 7 7.5 H 9 V 9.5 H 7 Z M 7 14.5 H 9 V 16.5 H 7 Z",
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
