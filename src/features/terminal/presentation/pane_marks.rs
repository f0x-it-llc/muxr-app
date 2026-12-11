//! Where each pane sits on the composited screen, in pixels, and where its chip hangs.
//! Framework-free: the view layer paints what [`pane_marks`] returns.

use super::term::geometry::CellGeometry;
use crate::features::terminal::domain::entities::{AgentMark, PaneEntry};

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
    pub rect: PixelRect,
    /// The chip's top-right corner, inset one cell from the pane's; `None` for a pane too small.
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
        return vec![mark(
            pane,
            geo,
            0,
            0,
            u32::from(geo.rows),
            u32::from(geo.cols),
        )];
    }
    if tab_fullscreen {
        return panes
            .iter()
            .find(|pane| pane.focused && pane.is_fullscreen)
            .or_else(|| panes.iter().find(|pane| pane.focused))
            .map(|pane| vec![mark(pane, geo, pane.x, pane.y, pane.rows, pane.cols)])
            .unwrap_or_default();
    }
    panes
        .iter()
        .filter(|pane| !pane.floating || floating_visible)
        .map(|pane| mark(pane, geo, pane.x, pane.y, pane.rows, pane.cols))
        .collect()
}

fn mark(pane: &PaneEntry, geo: CellGeometry, x: u32, y: u32, rows: u32, cols: u32) -> PaneMark {
    let (cell_w, cell_h) = (geo.width.max(0.0), geo.height.max(0.0));
    let rect = PixelRect {
        x: f64::from(x) * cell_w,
        y: f64::from(y) * cell_h,
        width: f64::from(cols) * cell_w,
        height: f64::from(rows) * cell_h,
    };
    let roomy = cols >= MIN_CHIP_COLS && rows >= MIN_CHIP_ROWS;
    PaneMark {
        pane_id: pane.id,
        rect,
        chip_anchor: roomy.then_some(PixelPoint {
            x: rect.x + rect.width - cell_w,
            y: rect.y + cell_h,
        }),
        focused: pane.focused,
        agent: pane.agent.clone(),
        title: Some(pane.title.clone()).filter(|title| !title.is_empty()),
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
        let marks = pane_marks(&three(), geo(), false, false, false);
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
        assert_eq!(marks[1].chip_anchor, Some(PixelPoint { x: 792.0, y: 16.0 }));
        assert!(marks[1].focused && !marks[0].focused);
        assert_eq!(marks[0].title.as_deref(), Some("p1"));
    }

    #[test]
    fn floating_panes_show_only_while_their_layer_is() {
        let mut panes = three();
        panes.push(pane(4, 10, 5, 10, 30));
        panes[3].floating = true;
        assert_eq!(pane_marks(&panes, geo(), false, false, false).len(), 3);
        assert_eq!(pane_marks(&panes, geo(), false, true, false).len(), 4);
    }

    #[test]
    fn a_fullscreen_tab_yields_only_the_focused_pane() {
        let mut panes = three();
        panes[1].is_fullscreen = true;
        let marks = pane_marks(&panes, geo(), true, true, false);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].pane_id, 2);
        let none = pane_marks(&[pane(1, 0, 0, 5, 5)], geo(), true, true, false);
        assert!(none.is_empty());
    }

    #[test]
    fn a_tiny_pane_has_a_rect_but_no_chip() {
        let panes = [
            pane(1, 0, 0, 10, 5),
            pane(2, 5, 0, 1, 40),
            pane(3, 5, 1, 2, 6),
        ];
        let marks = pane_marks(&panes, geo(), false, false, false);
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
        let marks = pane_marks(&panes, geo(), false, false, true);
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
        assert!(pane_marks(&[], geo(), false, false, true).is_empty());
    }

    #[test]
    fn huge_cell_counts_do_not_overflow() {
        let panes = [pane(1, u32::MAX, u32::MAX, u32::MAX, u32::MAX)];
        let marks = pane_marks(&panes, geo(), false, false, false);
        assert!(marks[0].rect.width.is_finite() && marks[0].rect.x.is_finite());
    }
}
