//! A tab's panes drawn at their reported places, the focused one in amber; panes with no place
//! are counted in a caption under the map, and a tab with no geometry at all falls back to one row.

use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    Align, Alignment, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, column, container,
    stack, text,
};

use crate::features::sessions::domain::entities::{PaneRect, PaneSummary};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

/// Design constants (Penpot 12 · Cockpit `paneMap`).
const MAP_RADIUS: f64 = 10.0;
const MAP_PAD: f64 = spacing::XS;
const GUTTER: f64 = spacing::TIGHT;
const TILE_RADIUS: f64 = 6.0;
const TILE_PAD_X: f64 = spacing::SM;
const TILE_PAD_TOP: f64 = 7.0;
const LINE_GAP: f64 = 3.0;
const TITLE_SIZE: f32 = 9.5;
const CWD_SIZE: f32 = 9.0;
const MIN_TEXT_WIDTH: f64 = 28.0;
const MIN_TEXT_HEIGHT: f64 = 18.0;
const MIN_CWD_HEIGHT: f64 = 34.0;
const CAPTION_GAP: f64 = spacing::XS;
/// A fraction this close to either end of an axis sits on the box's edge, so that side takes no gutter.
const EDGE: f32 = 0.01;
const CENTER_LEFT: Alignment = Alignment { x: -1.0, y: 0.0 };

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub pane: usize,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Frames inside a `w` x `h` box for every placed pane, or one equal row of the tiled ones when none is placed.
pub(super) fn tile_frames(panes: &[PaneSummary], w: f64, h: f64) -> Vec<Frame> {
    if !panes.iter().any(|pane| pane.rect.is_some()) {
        return equal_row(panes, w, h);
    }
    panes
        .iter()
        .enumerate()
        .filter_map(|(index, pane)| pane.rect.map(|rect| placed(index, rect, w, h)))
        .collect()
}

fn placed(pane: usize, rect: PaneRect, w: f64, h: f64) -> Frame {
    let (x, width) = span(rect.x, rect.w, w);
    let (y, height) = span(rect.y, rect.h, h);
    Frame {
        pane,
        x,
        y,
        w: width,
        h: height,
    }
}

fn span(start: f32, size: f32, extent: f64) -> (f64, f64) {
    let start = start.clamp(0.0, 1.0);
    let size = size.clamp(0.0, 1.0 - start);
    let half = GUTTER / 2.0;
    let lead = if start > EDGE { half } else { 0.0 };
    let trail = if start + size < 1.0 - EDGE { half } else { 0.0 };
    let from = f64::from(start) * extent + lead;
    (from, (f64::from(size) * extent - lead - trail).max(0.0))
}

fn equal_row(panes: &[PaneSummary], w: f64, h: f64) -> Vec<Frame> {
    let tiled: Vec<usize> = panes
        .iter()
        .enumerate()
        .filter(|(_, pane)| !pane.floating)
        .map(|(index, _)| index)
        .collect();
    let count = tiled.len() as f64;
    let width = ((w - GUTTER * (count - 1.0)) / count).max(0.0);
    tiled
        .into_iter()
        .enumerate()
        .map(|(slot, pane)| Frame {
            pane,
            x: slot as f64 * (width + GUTTER),
            y: 0.0,
            w: width,
            h,
        })
        .collect()
}

/// `+n floating` and/or `+n other` for the panes [`tile_frames`] leaves out.
pub(super) fn hidden_caption(panes: &[PaneSummary]) -> Option<String> {
    let any_placed = panes.iter().any(|pane| pane.rect.is_some());
    let unplaced = || panes.iter().filter(|pane| pane.rect.is_none());
    let floating = unplaced().filter(|pane| pane.floating).count();
    let other = if any_placed {
        unplaced().filter(|pane| !pane.floating).count()
    } else {
        0
    };
    let parts: Vec<String> = [(floating, "floating"), (other, "other")]
        .into_iter()
        .filter(|&(count, _)| count > 0)
        .map(|(count, word)| format!("+{count} {word}"))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

pub(super) fn pane_map<S: 'static>(
    panes: &[PaneSummary],
    width: f64,
    height: f64,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let inner_w = (width - 2.0 * MAP_PAD).max(0.0);
    let inner_h = (height - 2.0 * MAP_PAD).max(0.0);
    let mut tiles = stack::<S>();
    for frame in tile_frames(panes, inner_w, inner_h) {
        let offset = EdgeInsets {
            left: frame.x,
            top: frame.y,
            right: 0.0,
            bottom: 0.0,
        };
        let placed = SizedBox::<S>(Some(frame.w), Some(frame.h)).child(tile::<S>(
            &panes[frame.pane],
            frame,
            colors,
        ));
        tiles = tiles.child(Padding(offset, placed));
    }
    let map = container(Padding(
        EdgeInsets::all(MAP_PAD),
        SizedBox::<S>(Some(inner_w), Some(inner_h)).child(tiles),
    ))
    .fill(colors.page)
    .border(colors.rule, HAIRLINE)
    .radius(MAP_RADIUS);
    let mut parts = column::<S>()
        .child(SizedBox::<S>(Some(width), Some(height)).child(map))
        .gap(CAPTION_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    if let Some(caption) = hidden_caption(panes) {
        let theme = active_theme();
        parts =
            parts.child(text(caption).style(inked(&theme.type_scale.label_small, colors.fg_dim)));
    }
    parts
}

fn tile<S: 'static>(pane: &PaneSummary, frame: Frame, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let (fill, border, ink) = if pane.focused {
        (colors.amber_faint, colors.amber_border, colors.amber)
    } else {
        (colors.raised, colors.outline, colors.fg)
    };
    let shows_text = frame.w >= MIN_TEXT_WIDTH && frame.h >= MIN_TEXT_HEIGHT;
    let tall = frame.h >= MIN_CWD_HEIGHT;
    let mut lines = column::<S>()
        .gap(LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    if shows_text {
        let mut title = inked(&theme.type_scale.label_small, ink);
        title.size = TITLE_SIZE;
        title.weight = FontWeight::MEDIUM;
        lines = lines.child(one_line(pane.title.clone(), title));
        if let Some(cwd) = pane.cwd.as_ref().filter(|_| tall) {
            let mut dim = inked(&theme.type_scale.label_small, colors.fg_dim);
            dim.size = CWD_SIZE;
            lines = lines.child(one_line(cwd.clone(), dim));
        }
    }
    let (top, alignment) = if tall {
        (TILE_PAD_TOP, Alignment::TOP_LEFT)
    } else {
        (0.0, CENTER_LEFT)
    };
    container(Padding(
        EdgeInsets {
            left: TILE_PAD_X,
            top,
            right: TILE_PAD_X,
            bottom: 0.0,
        },
        Align(alignment, lines),
    ))
    .fill(fill)
    .border(border, HAIRLINE)
    .radius(TILE_RADIUS)
}

fn one_line<S: 'static>(
    content: String,
    style: frust::authoring::text::TextStyle,
) -> impl View<S> + use<S> {
    text(content)
        .style(style)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(title: &str, rect: Option<(f32, f32, f32, f32)>, floating: bool) -> PaneSummary {
        PaneSummary {
            id: 0,
            title: title.to_string(),
            cwd: None,
            focused: false,
            floating,
            exited: false,
            rect: rect.map(|(x, y, w, h)| PaneRect { x, y, w, h }),
        }
    }

    fn close(frame: Frame, expected: (f64, f64, f64, f64)) {
        let got = (frame.x, frame.y, frame.w, frame.h);
        let near = |a: f64, b: f64| (a - b).abs() <= 1.0;
        assert!(
            near(got.0, expected.0)
                && near(got.1, expected.1)
                && near(got.2, expected.2)
                && near(got.3, expected.3),
            "{got:?} vs {expected:?}"
        );
    }

    #[test]
    fn a_sixty_forty_split_with_a_stacked_right_half_keeps_its_gutters() {
        let panes = [
            pane("hx", Some((0.0, 0.0, 0.6, 1.0)), false),
            pane("shell", Some((0.6, 0.0, 0.4, 0.5)), false),
            pane("tests", Some((0.6, 0.5, 0.4, 0.5)), false),
        ];
        let frames = tile_frames(&panes, 200.0, 100.0);
        assert_eq!(frames.len(), 3);
        close(frames[0], (0.0, 0.0, 118.0, 100.0));
        close(frames[1], (122.0, 0.0, 78.0, 48.0));
        close(frames[2], (122.0, 52.0, 78.0, 48.0));
        let column_gap = frames[1].x - (frames[0].x + frames[0].w);
        let row_gap = frames[2].y - (frames[1].y + frames[1].h);
        assert!((column_gap - GUTTER).abs() < 0.01, "{column_gap}");
        assert!((row_gap - GUTTER).abs() < 0.01, "{row_gap}");
    }

    #[test]
    fn a_single_pane_fills_the_box() {
        let frames = tile_frames(
            &[pane("btop", Some((0.0, 0.0, 1.0, 1.0)), false)],
            300.0,
            120.0,
        );
        assert_eq!(frames.len(), 1);
        close(frames[0], (0.0, 0.0, 300.0, 120.0));
    }

    #[test]
    fn a_layout_without_geometry_falls_back_to_equal_tiles_in_one_row() {
        let panes = [
            pane("a", None, false),
            pane("b", None, false),
            pane("c", None, false),
        ];
        let frames = tile_frames(&panes, 308.0, 100.0);
        let widths: Vec<f64> = frames.iter().map(|f| f.w).collect();
        assert_eq!(widths, [100.0, 100.0, 100.0]);
        let xs: Vec<f64> = frames.iter().map(|f| f.x).collect();
        assert_eq!(xs, [0.0, 104.0, 208.0]);
        assert!(frames.iter().all(|f| f.y == 0.0 && f.h == 100.0));
        assert_eq!(hidden_caption(&panes), None);
    }

    #[test]
    fn floating_panes_are_left_out_of_the_map_and_counted() {
        let panes = [
            pane("btop", Some((0.0, 0.0, 0.6, 1.0)), false),
            pane("shell", Some((0.6, 0.0, 0.4, 1.0)), false),
            pane("scratch", None, true),
            pane("plugin", None, false),
        ];
        let frames = tile_frames(&panes, 200.0, 100.0);
        let drawn: Vec<usize> = frames.iter().map(|f| f.pane).collect();
        assert_eq!(drawn, [0, 1]);
        assert_eq!(
            hidden_caption(&panes).as_deref(),
            Some("+1 floating \u{b7} +1 other")
        );

        let old = [pane("a", None, false), pane("float", None, true)];
        let frames = tile_frames(&old, 100.0, 50.0);
        assert_eq!(frames.iter().map(|f| f.pane).collect::<Vec<_>>(), [0]);
        assert_eq!(hidden_caption(&old).as_deref(), Some("+1 floating"));
    }
}
