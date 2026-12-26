//! The app's mark on the tablet connect and unlock screens.

use frust::{View, colored_box, inflexible};

use super::{centered_row, h_gap, hugging_column, v_gap};
use crate::ui::palette::Palette;

/// The bare mark: four solid accent squares, no surrounding tile.
pub fn tablet_mark<S: 'static>(
    colors: &Palette,
    cell: f64,
    gap: f64,
    radius: f64,
) -> impl View<S> + use<S> {
    let square = || {
        colored_box::<S>()
            .size(cell, cell)
            .fill(colors.amber)
            .radius(radius)
    };
    let line = || {
        centered_row::<S>(vec![
            inflexible(square()),
            inflexible(h_gap::<S>(gap)),
            inflexible(square()),
        ])
    };
    hugging_column::<S, _>((line(), v_gap::<S>(gap), line()))
}
