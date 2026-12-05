//! A multiplexer's logo at any size. The four marks are embedded and decoded once each, so a
//! row that repeats a mark never decodes twice; an unknown or undecodable mark falls back to a
//! lettered tile rather than failing.

use std::cell::OnceCell;

use frust::{
    Align, Alignment, Image, ImageFit, ImageSource, SizedBox, View, any, colored_box, stack, text,
};

use crate::connection::ServerBackend;
use crate::features::sessions::domain::entities::SessionBackend;
use crate::ui::palette::{Palette, active_theme};

const ZELLIJ_PNG: &[u8] = include_bytes!("../../assets/backends/zellij.png");
const HERDR_PNG: &[u8] = include_bytes!("../../assets/backends/herdr.png");
const TMUX_PNG: &[u8] = include_bytes!("../../assets/backends/tmux.png");
const REX_PNG: &[u8] = include_bytes!("../../assets/backends/rex.png");

/// Design constant: the fallback tile's corner radius as a share of its size.
const TILE_RADIUS_FRACTION: f64 = 0.28;
/// Design constant: the fallback letter's size as a share of the tile.
const LETTER_FRACTION: f64 = 0.45;
const UNKNOWN_LABEL: &str = "?";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Zellij,
    Herdr,
    Tmux,
    Rex,
    Unknown,
}

impl MarkKind {
    pub fn label(self) -> &'static str {
        match self {
            MarkKind::Zellij => "zellij",
            MarkKind::Herdr => "herdr",
            MarkKind::Tmux => "tmux",
            MarkKind::Rex => "rex",
            MarkKind::Unknown => UNKNOWN_LABEL,
        }
    }

    fn bytes(self) -> Option<&'static [u8]> {
        match self {
            MarkKind::Zellij => Some(ZELLIJ_PNG),
            MarkKind::Herdr => Some(HERDR_PNG),
            MarkKind::Tmux => Some(TMUX_PNG),
            MarkKind::Rex => Some(REX_PNG),
            MarkKind::Unknown => None,
        }
    }

    fn slot(self) -> Option<usize> {
        match self {
            MarkKind::Zellij => Some(0),
            MarkKind::Herdr => Some(1),
            MarkKind::Tmux => Some(2),
            MarkKind::Rex => Some(3),
            MarkKind::Unknown => None,
        }
    }

    /// The wire label (`zellij`, `herdr`, ...), case-insensitive; anything else is `Unknown`.
    pub fn from_label(label: &str) -> Self {
        match label.to_ascii_lowercase().as_str() {
            "zellij" => MarkKind::Zellij,
            "herdr" => MarkKind::Herdr,
            "tmux" => MarkKind::Tmux,
            "rex" => MarkKind::Rex,
            _ => MarkKind::Unknown,
        }
    }
}

impl From<ServerBackend> for MarkKind {
    fn from(backend: ServerBackend) -> Self {
        match backend {
            ServerBackend::Zellij => MarkKind::Zellij,
            ServerBackend::Herdr => MarkKind::Herdr,
            ServerBackend::Tmux => MarkKind::Tmux,
            ServerBackend::Rex => MarkKind::Rex,
        }
    }
}

impl From<SessionBackend> for MarkKind {
    fn from(backend: SessionBackend) -> Self {
        match backend {
            SessionBackend::Zellij => MarkKind::Zellij,
            SessionBackend::Herdr => MarkKind::Herdr,
            SessionBackend::Tmux => MarkKind::Tmux,
            SessionBackend::Rex => MarkKind::Rex,
        }
    }
}

/// What a mark draws: the decoded logo, or the lettered tile.
#[derive(Clone)]
enum Art {
    Logo(ImageSource),
    Tile,
}

/// Pure selection: a mark with bytes that decode draws the logo, every other case the tile.
fn select_art(kind: MarkKind, bytes: Option<&[u8]>) -> Art {
    let Some(bytes) = bytes else {
        return Art::Tile;
    };
    match ImageSource::decode(bytes) {
        Ok(source) => Art::Logo(source),
        Err(error) => {
            log::warn!(
                "{} mark failed to decode ({error}); drawing the tile",
                kind.label()
            );
            Art::Tile
        }
    }
}

thread_local! {
    static CACHE: [OnceCell<Art>; 4] = const {
        [OnceCell::new(), OnceCell::new(), OnceCell::new(), OnceCell::new()]
    };
}

fn art(kind: MarkKind) -> Art {
    let Some(slot) = kind.slot() else {
        return Art::Tile;
    };
    CACHE.with(|cache| {
        cache[slot]
            .get_or_init(|| select_art(kind, kind.bytes()))
            .clone()
    })
}

pub fn backend_mark<S: 'static>(backend: MarkKind, size: f64) -> impl View<S> {
    let body = match art(backend) {
        Art::Logo(source) => any(Image(source)
            .fit(ImageFit::Contain)
            .label(format!("{} logo", backend.label()))),
        Art::Tile => any(fallback_tile::<S>(backend, size)),
    };
    SizedBox::<S>(Some(size), Some(size)).child(body)
}

fn fallback_tile<S: 'static>(backend: MarkKind, size: f64) -> impl View<S> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let mut style = theme.type_scale.label_large.clone();
    style.size = (size * LETTER_FRACTION) as f32;
    style.color = colors.fg_muted;
    let letter = backend
        .label()
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_default();
    let tile = colored_box::<S>()
        .size(size, size)
        .radius(size * TILE_RADIUS_FRACTION)
        .fill(colors.raised);
    stack()
        .child(tile)
        .child(Align(Alignment::CENTER, text(letter).style(style)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [MarkKind; 4] = [
        MarkKind::Zellij,
        MarkKind::Herdr,
        MarkKind::Tmux,
        MarkKind::Rex,
    ];

    #[test]
    fn each_embedded_mark_decodes_to_96_square() {
        for kind in KINDS {
            let bytes = kind.bytes().expect("embedded");
            let source = ImageSource::decode(bytes).expect("decodes");
            let size = source.natural_size();
            assert_eq!((size.width, size.height), (96.0, 96.0), "{}", kind.label());
            assert!(matches!(select_art(kind, Some(bytes)), Art::Logo(_)));
        }
    }

    #[test]
    fn server_backend_maps_every_variant() {
        assert_eq!(MarkKind::from(ServerBackend::Zellij), MarkKind::Zellij);
        assert_eq!(MarkKind::from(ServerBackend::Herdr), MarkKind::Herdr);
        assert_eq!(MarkKind::from(ServerBackend::Tmux), MarkKind::Tmux);
        assert_eq!(MarkKind::from(ServerBackend::Rex), MarkKind::Rex);
    }

    #[test]
    fn session_backend_maps_every_variant() {
        assert_eq!(MarkKind::from(SessionBackend::Zellij), MarkKind::Zellij);
        assert_eq!(MarkKind::from(SessionBackend::Herdr), MarkKind::Herdr);
        assert_eq!(MarkKind::from(SessionBackend::Tmux), MarkKind::Tmux);
        assert_eq!(MarkKind::from(SessionBackend::Rex), MarkKind::Rex);
    }

    #[test]
    fn labels_round_trip_and_unknown_is_the_catch_all() {
        for kind in KINDS {
            assert_eq!(MarkKind::from_label(kind.label()), kind);
        }
        assert_eq!(MarkKind::from_label("ZELLIJ"), MarkKind::Zellij);
        assert_eq!(MarkKind::from_label("screen"), MarkKind::Unknown);
    }

    #[test]
    fn unknown_and_broken_bytes_take_the_tile() {
        assert!(matches!(select_art(MarkKind::Unknown, None), Art::Tile));
        assert!(matches!(
            select_art(MarkKind::Tmux, Some(b"not a png")),
            Art::Tile
        ));
    }
}
