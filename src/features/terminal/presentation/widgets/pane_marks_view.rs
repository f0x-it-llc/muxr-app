//! The paint-only layer over the workbench grid: agent chips, a ring on the focused pane and a
//! veil while the link is down. It claims no pointer event, and it places every mark at layout
//! from the grid's measured cells, so a resize or font change moves them with no rebuild.

use std::time::{SystemTime, UNIX_EPOCH};

use frust::authoring::text::{TextContext, TextLayout, TextStyle};
use frust::authoring::{
    BezPath, BoxConstraints, Brush, BuildCtx, ChangeFlags, Color, EventCtx, EventResult,
    InputEvent, LayoutCtx, PaintCtx, PaintScene, Point, Rect, Role, RoundedRect, SemanticsCtx,
    Shape, Size, View, Widget,
};

use crate::agents::AgentStatus;
use crate::features::terminal::domain::entities::{AgentMark, PaneEntry};
use crate::ui::agent_marks::status_tone;
use crate::ui::palette::{Palette, active_theme, inked};

use super::super::pane_marks::{PaneMark, pane_marks};
use super::super::term::SelectionSeam;

const CHIP_PAD_X: f64 = 8.0;
const CHIP_PAD_Y: f64 = 2.0;
const RING_WIDTH: f64 = 1.0;
const RING_TOLERANCE: f64 = 0.1;
const WORKING_WASH: f32 = 0.16;
const VEIL_ALPHA: f32 = 0.5;

/// What the layer shows, resolved at build; every position comes later, at layout.
#[derive(Clone, PartialEq)]
pub struct MarksSpec {
    pub panes: Vec<PaneEntry>,
    pub tab_fullscreen: bool,
    pub floating_visible: bool,
    pub pane_attached: bool,
    /// Draws the veil that takes the grid to half strength.
    pub dim: bool,
    pub now_unix_s: u64,
    pub ink: MarksInk,
}

#[derive(Clone, Copy, PartialEq)]
pub struct MarksInk {
    pub ring: Color,
    pub veil: Color,
    pub label_fill: Color,
    pub label_ink: Color,
    pub blocked: Color,
    pub working: Color,
    pub done: Color,
    pub idle: Color,
    pub on_blocked: Color,
}

impl MarksInk {
    pub fn from_palette(colors: &Palette) -> Self {
        Self {
            ring: colors.success,
            veil: colors.void,
            label_fill: colors.surface,
            label_ink: colors.fg_muted,
            blocked: status_tone(colors, AgentStatus::Blocked),
            working: status_tone(colors, AgentStatus::Working),
            done: status_tone(colors, AgentStatus::Done),
            idle: status_tone(colors, AgentStatus::Idle),
            on_blocked: colors.void,
        }
    }

    fn chip(&self, status: AgentStatus) -> (Color, Color) {
        match status {
            AgentStatus::Blocked => (self.blocked, self.on_blocked),
            AgentStatus::Working => (self.working.with_alpha(WORKING_WASH), self.working),
            AgentStatus::Done => (self.done.with_alpha(WORKING_WASH), self.done),
            AgentStatus::Idle | AgentStatus::Unknown => {
                (self.idle.with_alpha(WORKING_WASH), self.idle)
            }
        }
    }
}

pub fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn status_glyph(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Blocked => "\u{25c6}",
        AgentStatus::Working => "\u{25cf}",
        AgentStatus::Done => "\u{2713}",
        AgentStatus::Idle => "\u{25cb}",
        AgentStatus::Unknown => "\u{b7}",
    }
}

fn elapsed(secs: u64) -> String {
    match secs {
        secs if secs < 60 => format!("{secs}s"),
        secs if secs < 3_600 => format!("{}m", secs / 60),
        secs if secs < 86_400 => format!("{}h", secs / 3_600),
        secs => format!("{}d", secs / 86_400),
    }
}

/// `\u{25c6} needs you \u{b7} 2m`; the duration only when the server sent when the state began.
pub fn chip_text(agent: &AgentMark, now_unix_s: u64) -> String {
    let head = format!("{} {}", status_glyph(agent.status), agent.status.label());
    match agent.state_since_unix_s {
        Some(since) => format!(
            "{head} \u{b7} {}",
            elapsed(now_unix_s.saturating_sub(since))
        ),
        None => head,
    }
}

/// A pane-attached backend streams one pane, so one frame label stands in for the chips.
fn frame_label(mark: &PaneMark) -> Option<String> {
    mark.title
        .clone()
        .or_else(|| mark.agent.as_ref().map(|agent| agent.kind.clone()))
}

pub struct PaneMarksView {
    pub seam: SelectionSeam,
    pub spec: MarksSpec,
}

struct Chip {
    pane_id: u32,
    text: String,
    fill: Color,
    ink: Color,
}

pub struct PaneMarksWidget {
    seam: SelectionSeam,
    spec: MarksSpec,
    marks: Vec<PaneMark>,
    chips: Vec<Chip>,
    laid: Vec<Option<(Rect, TextLayout)>>,
    area: Size,
}

impl PaneMarksWidget {
    fn new(view: &PaneMarksView) -> Self {
        let mut widget = Self {
            seam: view.seam.clone(),
            spec: view.spec.clone(),
            marks: Vec::new(),
            chips: Vec::new(),
            laid: Vec::new(),
            area: Size::ZERO,
        };
        widget.chips = widget.chips_of();
        widget
    }

    fn chips_of(&self) -> Vec<Chip> {
        let spec = &self.spec;
        if spec.pane_attached {
            let marks = pane_marks(&spec.panes, self.geometry_or_unit(), false, false, true);
            return marks
                .first()
                .and_then(|mark| {
                    frame_label(mark).map(|text| Chip {
                        pane_id: mark.pane_id,
                        text,
                        fill: spec.ink.label_fill,
                        ink: spec.ink.label_ink,
                    })
                })
                .into_iter()
                .collect();
        }
        spec.panes
            .iter()
            .filter_map(|pane| {
                let agent = pane.agent.as_ref()?;
                let (fill, ink) = spec.ink.chip(agent.status);
                Some(Chip {
                    pane_id: pane.id,
                    text: chip_text(agent, spec.now_unix_s),
                    fill,
                    ink,
                })
            })
            .collect()
    }

    fn geometry_or_unit(&self) -> super::super::term::geometry::CellGeometry {
        self.seam
            .metrics()
            .unwrap_or(super::super::term::geometry::CellGeometry {
                font_size: 1.0,
                width: 1.0,
                height: 1.0,
                cols: 1,
                rows: 1,
            })
    }

    fn style(ink: Color) -> TextStyle {
        inked(&active_theme().type_scale.label_small, ink)
    }
}

impl<State: 'static> View<State> for PaneMarksView {
    type Element = PaneMarksWidget;

    fn build(&self, _ctx: &mut BuildCtx<'_>) -> PaneMarksWidget {
        PaneMarksWidget::new(self)
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut PaneMarksWidget,
        _ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        if prev.spec == self.spec {
            return ChangeFlags::NONE;
        }
        element.spec = self.spec.clone();
        element.chips = element.chips_of();
        ChangeFlags::LAYOUT | ChangeFlags::PAINT
    }
}

impl Widget for PaneMarksWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let Some(geometry) = self.seam.metrics() else {
            self.marks.clear();
            self.laid.clear();
            self.area = Size::ZERO;
            return bc.constrain(Size::ZERO);
        };
        let spec = &self.spec;
        self.marks = pane_marks(
            &spec.panes,
            geometry,
            spec.tab_fullscreen,
            spec.floating_visible,
            spec.pane_attached,
        );
        if spec.pane_attached {
            self.chips = self.chips_of();
        }
        let text_ctx = ctx.text_context::<TextContext>();
        self.laid = self
            .marks
            .iter()
            .map(|mark| {
                let chip = self
                    .chips
                    .iter()
                    .find(|chip| chip.pane_id == mark.pane_id)?;
                let anchor = mark.chip_anchor?;
                let layout = text_ctx.layout(&chip.text, &Self::style(chip.ink), None);
                let size = layout.size();
                let (width, height) = (
                    size.width + CHIP_PAD_X * 2.0,
                    size.height + CHIP_PAD_Y * 2.0,
                );
                let rect = Rect::new(
                    (anchor.x - width).max(mark.rect.x),
                    anchor.y - height / 2.0,
                    (anchor.x - width).max(mark.rect.x) + width,
                    anchor.y + height / 2.0,
                );
                Some((rect, layout))
            })
            .collect();
        self.area = geometry.grid_size();
        bc.constrain(self.area)
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let ink = self.spec.ink;
        if self.spec.dim {
            scene.fill_rect(origin, self.area, ink.veil.with_alpha(VEIL_ALPHA));
        }
        if !self.spec.pane_attached {
            for mark in self.marks.iter().filter(|mark| mark.focused) {
                let rect = RoundedRect::new(
                    RING_WIDTH / 2.0,
                    RING_WIDTH / 2.0,
                    (mark.rect.width - RING_WIDTH / 2.0).max(RING_WIDTH),
                    (mark.rect.height - RING_WIDTH / 2.0).max(RING_WIDTH),
                    0.0,
                );
                let path: BezPath = rect.to_path(RING_TOLERANCE);
                let at = Point::new(origin.x + mark.rect.x, origin.y + mark.rect.y);
                scene.stroke_path(at, &path, RING_WIDTH, &Brush::Solid(ink.ring));
            }
        }
        for (mark, laid) in self.marks.iter().zip(&self.laid) {
            let (Some((rect, layout)), Some(chip)) = (
                laid.as_ref(),
                self.chips.iter().find(|chip| chip.pane_id == mark.pane_id),
            ) else {
                continue;
            };
            let at = Point::new(origin.x + rect.x0, origin.y + rect.y0);
            scene.fill_rounded_rect(at, rect.size(), rect.height() / 2.0, chip.fill);
            let text_at = Point::new(at.x + CHIP_PAD_X, at.y + CHIP_PAD_Y);
            for run in layout.to_scene_runs(text_at) {
                scene.draw_glyph_run(run);
            }
        }
    }

    /// Never claims an event: the pane under a chip keeps every tap, drag and scroll.
    fn event(&mut self, _ctx: &mut EventCtx, _event: &InputEvent) -> EventResult {
        EventResult::Ignored
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        for (mark, laid) in self.marks.iter().zip(&self.laid) {
            let (Some(_), Some(chip)) = (
                laid.as_ref(),
                self.chips.iter().find(|chip| chip.pane_id == mark.pane_id),
            ) else {
                continue;
            };
            ctx.push_node(Role::Label, |node| node.set_label(chip.text.as_str()));
        }
    }

    fn hit_test_self(&self) -> bool {
        false
    }
}
