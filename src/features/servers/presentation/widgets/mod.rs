//! The servers widgets shared across layouts: [`faces`] (the last-seen wording) and [`strip_tile`] (the server strip's tile).

pub mod faces;
pub mod strip_tile;

pub use strip_tile::{STRIP_WIDTH, strip_tile, strip_tile_label};
