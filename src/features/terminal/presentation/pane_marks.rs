//! Where each pane sits on the composited screen, in pixels, where its frame is drawn and where
//! its chip hangs.
//! Framework-free: the view layer paints what [`pane_marks`] returns.

use super::term::geometry::CellGeometry;
use crate::features::terminal::domain::entities::{AgentMark, PaneEntry};

/// The inset between a pane's frame and its terminal content, by side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneGap {
    pub side: f64,
    pub top: f64,
    pub bottom: f64,
}

/// The least inset at the top: a title notch and an agent chip are centred on the frame's top edge
/// and about 20 px tall, so this keeps both off the first row.
pub const TOP_CLEARANCE_PX: u32 = 10;

impl PaneGap {
    pub const NONE: PaneGap = PaneGap {
        side: 0.0,
        top: 0.0,
        bottom: 0.0,
    };

    /// The inset a padding preference of `px` asks for: whole at the sides, two thirds below.
    pub fn of(px: u32) -> Self {
        PaneGap {
            side: f64::from(px),
            top: f64::from(px.max(TOP_CLEARANCE_PX)),
            bottom: f64::from(px.saturating_mul(2) / 3),
        }
    }
}

/// The chip hangs this far in from the frame's right edge, as the design's `right:10px`.
pub const CHIP_INSET_PX: f64 = 10.0;

/// A pane narrower or shorter than this has no room for a chip.
pub const MIN_CHIP_COLS: u32 = 6;
pub const MIN_CHIP_ROWS: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaneMark {
    pub pane_id: u32,
    /// The pane's cells.
    pub rect: PixelRect,
    /// Where the border is drawn: the cells grown by the gap, half of it between two panes.
    pub frame: PixelRect,
    /// The chip's right end and vertical centre, on the frame's top border; `None` for a pane
    /// too small.
    pub chip_anchor: Option<PixelPoint>,
    pub focused: bool,
    pub agent: Option<AgentMark>,
    pub title: Option<String>,
}

pub fn pane_marks(
    panes: &[PaneEntry],
    geo: CellGeometry,
    tab_fullscreen: bool,
    floating_visible: bool,
    pane_attached: bool,
    gap: PaneGap,
) -> Vec<PaneMark> {
    if pane_attached {
        // One stream, one pane: the one the server pointed the attach at.
        let Some(pane) = panes
            .iter()
            .find(|pane| pane.focused)
            .or_else(|| panes.first())
        else {
            return Vec::new();
        };
        // The stream is this pane's, so it is the focused one.
        let mut whole = mark(
            pane,
            geo,
            gap,
            (0, 0),
            (u32::from(geo.rows), u32::from(geo.cols)),
        );
        whole.focused = true;
        return vec![whole];
    }
    if tab_fullscreen {
        return panes
            .iter()
            .find(|pane| pane.focused && pane.is_fullscreen)
            .or_else(|| panes.iter().find(|pane| pane.focused))
            .map(|pane| {
                vec![mark(
                    pane,
                    geo,
                    gap,
                    (pane.x, pane.y),
                    (pane.rows, pane.cols),
                )]
            })
            .unwrap_or_default();
    }
    panes
        .iter()
        .filter(|pane| !pane.floating || floating_visible)
        .map(|pane| mark(pane, geo, gap, (pane.x, pane.y), (pane.rows, pane.cols)))
        .collect()
}

fn mark(
    pane: &PaneEntry,
    geo: CellGeometry,
    gap: PaneGap,
    (x, y): (u32, u32),
    (rows, cols): (u32, u32),
) -> PaneMark {
    let (cell_w, cell_h) = (geo.width.max(0.0), geo.height.max(0.0));
    let rect = PixelRect {
        x: f64::from(x) * cell_w,
        y: f64::from(y) * cell_h,
        width: f64::from(cols) * cell_w,
        height: f64::from(rows) * cell_h,
    };
    // An edge on the grid's own border takes the whole gap; one shared with a neighbour, half.
    let grow = |on_border: bool, full: f64| if on_border { full } else { full / 2.0 };
    let left = grow(x == 0, gap.side);
    let top = grow(y == 0, gap.top);
    let right = grow(x.saturating_add(cols) >= u32::from(geo.cols), gap.side);
    let bottom = grow(y.saturating_add(rows) >= u32::from(geo.rows), gap.bottom);
    let frame = PixelRect {
        x: rect.x - left,
        y: rect.y - top,
        width: rect.width + left + right,
        height: rect.height + top + bottom,
    };
    let roomy = cols >= MIN_CHIP_COLS && rows >= MIN_CHIP_ROWS;
    PaneMark {
        pane_id: pane.id,
        rect,
        frame,
        chip_anchor: roomy.then_some(PixelPoint {
            x: frame.x + frame.width - CHIP_INSET_PX,
            y: frame.y,
        }),
        focused: pane.focused,
        agent: pane.agent.clone(),
        title: Some(pane.title.clone()).filter(|title| !title.is_empty()),
    }
}

/// A pane's place in its tab's area, in the remote layout's cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AreaCells {
    pub x: u32,
    pub y: u32,
    pub cols: u32,
    pub rows: u32,
}

/// The frame of the pane at `at`, its share of `stage` in proportion to an `area` of (cols, rows).
/// An area smaller than the pane's own extent is widened to it, so no frame leaves the stage.
pub fn proportional_frame(area: (u32, u32), at: AreaCells, stage: (f64, f64)) -> PixelRect {
    let span = |from: u32, len: u32, whole: u32, px: f64| {
        let end = from.saturating_add(len);
        let whole = f64::from(whole.max(end).max(1));
        let start = f64::from(from) / whole * px;
        (start, f64::from(end) / whole * px - start)
    };
    let (x, width) = span(at.x, at.cols, area.0, stage.0);
    let (y, height) = span(at.y, at.rows, area.1, stage.1);
    PixelRect {
        x,
        y,
        width,
        height,
    }
}

/// `frame` less the gap on every side: the box a pane's cells are drawn in.
pub fn content_box(frame: PixelRect, gap: PaneGap) -> PixelRect {
    PixelRect {
        x: frame.x + gap.side,
        y: frame.y + gap.top,
        width: (frame.width - gap.side * 2.0).max(0.0),
        height: (frame.height - gap.top - gap.bottom).max(0.0),
    }
}

/// The mark of a pane that has a frame of its own rather than a share of one composited grid.
pub fn placed_mark(
    pane_id: u32,
    frame: PixelRect,
    gap: PaneGap,
    at: AreaCells,
    focused: bool,
    agent: Option<AgentMark>,
    title: &str,
) -> PaneMark {
    let roomy = at.cols >= MIN_CHIP_COLS && at.rows >= MIN_CHIP_ROWS;
    PaneMark {
        pane_id,
        rect: content_box(frame, gap),
        frame,
        chip_anchor: roomy.then_some(PixelPoint {
            x: frame.x + frame.width - CHIP_INSET_PX,
            y: frame.y,
        }),
        focused,
        agent,
        title: Some(title.to_string()).filter(|title| !title.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentStatus;

    fn geo() -> CellGeometry {
        CellGeometry {
            font_size: 12.0,
            width: 8.0,
            height: 16.0,
            cols: 100,
            rows: 40,
        }
    }

    fn pane(id: u32, x: u32, y: u32, rows: u32, cols: u32) -> PaneEntry {
        PaneEntry {
            id,
            title: format!("p{id}"),
            cwd: String::new(),
            focused: false,
            floating: false,
            exited: false,
            is_plugin: false,
            is_fullscreen: false,
            x,
            y,
            rows,
            cols,
            agent: None,
        }
    }

    fn three() -> Vec<PaneEntry> {
        let mut panes = vec![
            pane(1, 0, 0, 40, 50),
            pane(2, 50, 0, 20, 50),
            pane(3, 50, 20, 20, 50),
        ];
        panes[1].focused = true;
        panes
    }

    #[test]
    fn a_three_pane_layout_maps_to_hand_computed_pixels() {
        let marks = pane_marks(&three(), geo(), false, false, false, PaneGap::NONE);
        let rects: Vec<_> = marks.iter().map(|m| m.rect).collect();
        assert_eq!(
            rects,
            vec![
                PixelRect {
                    x: 0.0,
                    y: 0.0,
                    width: 400.0,
                    height: 640.0
                },
                PixelRect {
                    x: 400.0,
                    y: 0.0,
                    width: 400.0,
                    height: 320.0
                },
                PixelRect {
                    x: 400.0,
                    y: 320.0,
                    width: 400.0,
                    height: 320.0
                },
            ]
        );
        assert_eq!(marks[1].chip_anchor, Some(PixelPoint { x: 790.0, y: 0.0 }));
        assert!(marks[1].focused && !marks[0].focused);
        assert_eq!(marks[0].title.as_deref(), Some("p1"));
    }

    #[test]
    fn floating_panes_show_only_while_their_layer_is() {
        let mut panes = three();
        panes.push(pane(4, 10, 5, 10, 30));
        panes[3].floating = true;
        assert_eq!(
            pane_marks(&panes, geo(), false, false, false, PaneGap::NONE).len(),
            3
        );
        assert_eq!(
            pane_marks(&panes, geo(), false, true, false, PaneGap::NONE).len(),
            4
        );
    }

    #[test]
    fn a_fullscreen_tab_yields_only_the_focused_pane() {
        let mut panes = three();
        panes[1].is_fullscreen = true;
        let marks = pane_marks(&panes, geo(), true, true, false, PaneGap::NONE);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].pane_id, 2);
        let none = pane_marks(
            &[pane(1, 0, 0, 5, 5)],
            geo(),
            true,
            true,
            false,
            PaneGap::NONE,
        );
        assert!(none.is_empty());
    }

    #[test]
    fn a_tiny_pane_has_a_rect_but_no_chip() {
        let panes = [
            pane(1, 0, 0, 10, 5),
            pane(2, 5, 0, 1, 40),
            pane(3, 5, 1, 2, 6),
        ];
        let marks = pane_marks(&panes, geo(), false, false, false, PaneGap::NONE);
        assert_eq!(marks[0].chip_anchor, None);
        assert_eq!(marks[1].chip_anchor, None);
        assert!(marks[2].chip_anchor.is_some());
        assert_eq!(marks[0].rect.width, 40.0);
    }

    #[test]
    fn a_pane_attached_backend_yields_one_mark_over_the_grid() {
        let mut panes = three();
        panes[2].focused = true;
        panes[1].focused = false;
        panes[2].agent = Some(AgentMark {
            kind: "claude".into(),
            name: None,
            status: AgentStatus::Working,
            state_since_unix_s: None,
        });
        let marks = pane_marks(&panes, geo(), false, false, true, PaneGap::NONE);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].pane_id, 3);
        assert_eq!(
            marks[0].rect,
            PixelRect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 640.0
            }
        );
        assert!(marks[0].agent.is_some());
        assert!(pane_marks(&[], geo(), false, false, true, PaneGap::NONE).is_empty());
    }

    #[test]
    fn an_inset_keeps_the_top_clear_and_two_thirds_below() {
        let of = |px| {
            let gap = PaneGap::of(px);
            (gap.side, gap.top, gap.bottom)
        };
        assert_eq!(of(0), (0.0, 10.0, 0.0));
        assert_eq!(of(6), (6.0, 10.0, 4.0));
        assert_eq!(of(12), (12.0, 12.0, 8.0));
        assert_eq!(of(32), (32.0, 32.0, 21.0));
    }

    #[test]
    fn content_sits_twelve_in_at_the_sides_and_top_and_eight_above_the_bottom() {
        let frame = PixelRect {
            x: 100.0,
            y: 50.0,
            width: 400.0,
            height: 300.0,
        };
        assert_eq!(
            content_box(frame, PaneGap::of(12)),
            PixelRect {
                x: 112.0,
                y: 62.0,
                width: 376.0,
                height: 280.0
            }
        );
    }

    #[test]
    fn the_frame_top_clears_the_grid_by_the_notch_half() {
        const NOTCH_HALF_PX: f64 = 10.0;
        for px in [0, 6, 12, 32] {
            let marks = pane_marks(&three(), geo(), false, false, false, PaneGap::of(px));
            for mark in marks.iter().filter(|mark| mark.rect.y == 0.0) {
                assert!(mark.frame.y + NOTCH_HALF_PX <= mark.rect.y, "{mark:?}");
            }
        }
    }

    #[test]
    fn with_no_gap_each_frame_sits_on_its_cell_edges() {
        let marks = pane_marks(&three(), geo(), false, false, false, PaneGap::NONE);
        assert!(marks.iter().all(|mark| mark.frame == mark.rect));
    }

    #[test]
    fn the_gap_grows_the_frame_fully_on_the_grid_border_and_by_half_between_panes() {
        let marks = pane_marks(&three(), geo(), false, false, false, PaneGap::of(12));
        assert_eq!(
            marks[0].frame,
            PixelRect {
                x: -12.0,
                y: -12.0,
                width: 400.0 + 12.0 + 6.0,
                height: 640.0 + 12.0 + 8.0
            }
        );
        assert_eq!(
            marks[1].frame,
            PixelRect {
                x: 394.0,
                y: -12.0,
                width: 400.0 + 6.0 + 12.0,
                height: 320.0 + 12.0 + 4.0
            }
        );
        assert_eq!(
            marks[1].chip_anchor,
            Some(PixelPoint {
                x: 800.0 + 12.0 - 10.0,
                y: -12.0
            })
        );
    }

    #[test]
    fn a_pane_attached_frame_wraps_the_whole_grid_and_counts_as_focused() {
        let mut panes = three();
        panes[2].focused = false;
        let marks = pane_marks(&panes, geo(), false, false, true, PaneGap::of(12));
        assert!(marks[0].focused);
        assert_eq!(
            marks[0].frame,
            PixelRect {
                x: -12.0,
                y: -12.0,
                width: 824.0,
                height: 660.0
            }
        );
    }

    #[test]
    fn huge_cell_counts_do_not_overflow() {
        let panes = [pane(1, u32::MAX, u32::MAX, u32::MAX, u32::MAX)];
        let marks = pane_marks(&panes, geo(), false, false, false, PaneGap::NONE);
        assert!(marks[0].rect.width.is_finite() && marks[0].rect.x.is_finite());
    }
}
