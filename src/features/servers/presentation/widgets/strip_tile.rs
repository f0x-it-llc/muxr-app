//! The strip's server tile, shared by the workbench strip and Connect's own strip column.

use frust::icons;
use frust_glyph::{BadgeVariant, RailItem, avatar, rail_item};

use super::faces::last_seen_label;
use crate::features::servers::domain::entities::{FaceKind, ServerFace};
use crate::ui::palette::Palette;

pub const STRIP_WIDTH: f32 = 56.0;
const TILE: f64 = 32.0;

/// The accessibility label of a server tile.
pub fn strip_tile_label(face: &ServerFace, needs_you: u32, now_ms: i64) -> String {
    let label = &face.label;
    match &face.kind {
        FaceKind::Live => match needs_you {
            0 => format!("{label}, connected"),
            1 => format!("{label}, connected, 1 agent needs you"),
            n => format!("{label}, connected, {n} agents need you"),
        },
        FaceKind::Cached { last_seen_ms, .. } => {
            format!(
                "{label}, {}, tap to connect",
                last_seen_label(*last_seen_ms, now_ms)
            )
        }
        FaceKind::Never => format!("{label}, not connected yet, tap to connect"),
        FaceKind::Locked => format!("{label}, locked, tap to unlock"),
        FaceKind::Failed { .. } => format!("{label}, connection failed, tap to retry"),
    }
}

fn initial_of(label: &str) -> String {
    label
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string())
}

pub fn strip_tile<S: 'static>(
    face: &ServerFace,
    needs_you: u32,
    now_ms: i64,
    colors: &Palette,
) -> RailItem<S> {
    let item = rail_item(strip_tile_label(face, needs_you, now_ms));
    let letter = initial_of(&face.label);
    match &face.kind {
        FaceKind::Live => {
            let item = item.view(avatar(letter).size(TILE).status(BadgeVariant::Success));
            if needs_you > 0 { item.badge("") } else { item }
        }
        FaceKind::Cached { .. } => {
            item.view(avatar(letter).size(TILE).status(BadgeVariant::Neutral))
        }
        FaceKind::Never => item.view(avatar(letter).size(TILE).foreground(colors.fg_faintest)),
        FaceKind::Failed { .. } => item.view(
            avatar(letter)
                .size(TILE)
                .foreground(colors.fg_faintest)
                .status(BadgeVariant::Error),
        ),
        FaceKind::Locked => item.icon(icons::LOCK),
    }
}
