//! The paint-only layer over the workbench grid: each pane's rounded frame, its title, its agent
//! chip and the link-down veil. It claims no pointer event; the marks come from the grid's cells,
//! or from the mirror stage.

use std::cell::RefCell;
use std::rc::Rc;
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

use super::super::pane_marks::{PaneGap, PaneMark, pane_marks};
use super::super::term::SelectionSeam;

const CHIP_PAD_X: f64 = 8.0;
const CHIP_PAD_Y: f64 = 2.0;
const FRAME_WIDTH: f64 = 1.0;
const FRAME_RADIUS: f64 = 5.0;
const FRAME_TOLERANCE: f64 = 0.1;
/// The title's notch sits this far in from the frame's left edge, padded 6 px either side.
const TITLE_INSET: f64 = 10.0;
const TITLE_PAD_X: f64 = 6.0;
/// Room kept between the title and the chip, or the frame's right edge when there is no chip.
const TITLE_CLEARANCE: f64 = 8.0;
const ELLIPSIS: char = '\u{2026}';
const WORKING_WASH: f32 = 0.16;
const VEIL_ALPHA: f32 = 0.5;

/// What the layer shows, resolved at build; every position comes later, at layout.
#[derive(Clone, PartialEq)]
pub struct MarksSpec {
    pub panes: Vec<PaneEntry>,
    pub tab_fullscreen: bool,
    pub floating_visible: bool,
    pub pane_attached: bool,
    /// Between a frame and its cells; frames placed by a layout already carry theirs.
    pub inset: PaneGap,
    /// Draws the veil that takes the grid to half strength.
    pub dim: bool,
    pub now_unix_s: u64,
    pub ink: MarksInk,
}

#[derive(Clone, Copy, PartialEq)]
pub struct MarksInk {
    /// The focused pane's border and title: the theme's accent, never a status colour.
    pub focus: Color,
    pub frame: Color,
    pub veil: Color,
    /// Behind the title, where it breaks the border: the stage's fill.
    pub notch: Color,
    pub title: Color,
    pub blocked: Color,
    pub working: Color,
    pub done: Color,
    pub idle: Color,
    pub on_blocked: Color,
}

impl MarksInk {
    pub fn from_palette(colors: &Palette) -> Self {
        Self {
            focus: colors.amber,
            frame: colors.outline,
            veil: colors.void,
            notch: colors.well,
            title: colors.fg_muted,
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

impl MarksInk {
    /// Only focus picks the border: an agent's status never colours it.
    fn border(&self, mark: &PaneMark) -> Color {
        if mark.focused { self.focus } else { self.frame }
    }

    fn title_ink(&self, mark: &PaneMark) -> Color {
        if mark.focused { self.focus } else { self.title }
    }
}

/// The title's backing: it breaks the top border `TITLE_INSET` from the frame's left edge, centred
/// on the border line.
fn notch_of(frame_x: f64, frame_y: f64, text: Size) -> Rect {
    let left = frame_x + TITLE_INSET;
    Rect::new(
        left,
        frame_y - text.height / 2.0,
        left + text.width + TITLE_PAD_X * 2.0,
        frame_y + text.height / 2.0,
    )
}

/// Marks placed by a host that gives each pane its own rectangle.
pub type PlacedMarks = Rc<RefCell<Vec<PaneMark>>>;

pub struct PaneMarksView {
    pub seam: SelectionSeam,
    pub spec: MarksSpec,
    /// `Some` takes these instead of laying marks out over the one grid.
    pub placed: Option<PlacedMarks>,
}

struct Chip {
    pane_id: u32,
    text: String,
    fill: Color,
    ink: Color,
}

struct Title {
    notch: Rect,
    layout: TextLayout,
}

pub struct PaneMarksWidget {
    seam: SelectionSeam,
    spec: MarksSpec,
    placed: Option<PlacedMarks>,
    marks: Vec<PaneMark>,
    chips: Vec<Chip>,
    laid: Vec<Option<(Rect, TextLayout)>>,
    titles: Vec<Option<Title>>,
    area: Size,
}

impl PaneMarksWidget {
    fn new(view: &PaneMarksView) -> Self {
        let mut widget = Self {
            seam: view.seam.clone(),
            spec: view.spec.clone(),
            placed: view.placed.clone(),
            marks: Vec::new(),
            chips: Vec::new(),
            laid: Vec::new(),
            titles: Vec::new(),
            area: Size::ZERO,
        };
        widget.chips = widget.chips_of();
        widget
    }

    /// Every pane with an agent has one; a pane-attached grid lays out only its own pane's.
    fn chips_of(&self) -> Vec<Chip> {
        let spec = &self.spec;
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

    fn style(ink: Color) -> TextStyle {
        inked(&active_theme().type_scale.label_small, ink)
    }

    /// The title cut with an ellipsis until it fits `room`, `None` when nothing of it would.
    fn fitted_title(
        text_ctx: &mut TextContext,
        style: &TextStyle,
        title: &str,
        room: f64,
    ) -> Option<TextLayout> {
        let mut text = title.to_string();
        loop {
            let layout = text_ctx.layout(&text, style, None);
            if layout.size().width <= room {
                return Some(layout);
            }
            text.pop()?;
            while text.ends_with(ELLIPSIS) {
                text.pop();
            }
            if text.is_empty() {
                return None;
            }
            text.push(ELLIPSIS);
        }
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
        if prev.spec == self.spec && prev.placed.is_some() == self.placed.is_some() {
            return ChangeFlags::NONE;
        }
        element.placed = self.placed.clone();
        element.spec = self.spec.clone();
        element.chips = element.chips_of();
        ChangeFlags::LAYOUT | ChangeFlags::PAINT
    }
}

impl Widget for PaneMarksWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let spec = &self.spec;
        let area = if let Some(placed) = &self.placed {
            self.marks = placed.borrow().clone();
            bc.max()
        } else {
            let Some(geometry) = self.seam.metrics() else {
                self.marks.clear();
                self.laid.clear();
                self.titles.clear();
                self.area = Size::ZERO;
                return bc.constrain(Size::ZERO);
            };
            self.marks = pane_marks(
                &spec.panes,
                geometry,
                spec.tab_fullscreen,
                spec.floating_visible,
                spec.pane_attached,
                spec.inset,
            );
            geometry.grid_size()
        };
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
                let left = (anchor.x - width).max(mark.frame.x);
                let rect = Rect::new(
                    left,
                    anchor.y - height / 2.0,
                    left + width,
                    anchor.y + height / 2.0,
                );
                Some((rect, layout))
            })
            .collect();
        self.titles = self
            .marks
            .iter()
            .zip(&self.laid)
            .map(|(mark, chip)| {
                let text = mark.title.as_deref()?;
                let title_style = Self::style(spec.ink.title_ink(mark));
                let right = chip
                    .as_ref()
                    .map_or(mark.frame.x + mark.frame.width, |c| c.0.x0)
                    - TITLE_CLEARANCE;
                let room = right - (mark.frame.x + TITLE_INSET) - TITLE_PAD_X * 2.0;
                let layout = Self::fitted_title(text_ctx, &title_style, text, room)?;
                let size = layout.size();
                let notch = notch_of(mark.frame.x, mark.frame.y, size);
                Some(Title { notch, layout })
            })
            .collect();
        self.area = area;
        bc.constrain(self.area)
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let ink = self.spec.ink;
        if self.spec.dim {
            scene.fill_rect(origin, self.area, ink.veil.with_alpha(VEIL_ALPHA));
        }
        for mark in &self.marks {
            let frame = mark.frame;
            let half = FRAME_WIDTH / 2.0;
            let outline = RoundedRect::new(
                half,
                half,
                (frame.width - half).max(FRAME_WIDTH),
                (frame.height - half).max(FRAME_WIDTH),
                FRAME_RADIUS,
            );
            let path: BezPath = outline.to_path(FRAME_TOLERANCE);
            let at = Point::new(origin.x + frame.x, origin.y + frame.y);
            scene.stroke_path(at, &path, FRAME_WIDTH, &Brush::Solid(ink.border(mark)));
        }
        for title in self.titles.iter().flatten() {
            let at = Point::new(origin.x + title.notch.x0, origin.y + title.notch.y0);
            scene.fill_rect(at, title.notch.size(), ink.notch);
            let text_at = Point::new(at.x + TITLE_PAD_X, at.y);
            for run in title.layout.to_scene_runs(text_at) {
                scene.draw_glyph_run(run);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::terminal::presentation::pane_marks::PixelRect;

    fn ink() -> MarksInk {
        MarksInk::from_palette(&Palette::from_theme(&active_theme()))
    }

    fn mark(focused: bool, status: Option<AgentStatus>) -> PaneMark {
        let rect = PixelRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
        };
        PaneMark {
            pane_id: 1,
            rect,
            frame: rect,
            chip_anchor: None,
            focused,
            agent: status.map(|status| AgentMark {
                kind: "claude".into(),
                name: None,
                status,
                state_since_unix_s: None,
            }),
            title: Some("shell".into()),
        }
    }

    #[test]
    fn the_focused_frame_takes_the_accent_and_the_rest_the_outline() {
        let ink = ink();
        let colors = Palette::from_theme(&active_theme());
        assert_eq!(ink.border(&mark(true, None)), colors.amber);
        assert_eq!(ink.border(&mark(false, None)), colors.outline);
        assert_eq!(ink.title_ink(&mark(true, None)), colors.amber);
        assert_eq!(ink.title_ink(&mark(false, None)), colors.fg_muted);
    }

    #[test]
    fn no_agent_status_colours_a_border() {
        let ink = ink();
        for status in [
            AgentStatus::Blocked,
            AgentStatus::Working,
            AgentStatus::Done,
            AgentStatus::Idle,
        ] {
            assert_eq!(ink.border(&mark(true, Some(status))), ink.focus);
            assert_eq!(ink.border(&mark(false, Some(status))), ink.frame);
        }
    }

    #[test]
    fn no_title_notch_reaches_the_first_grid_row() {
        use crate::features::terminal::domain::entities::PaneEntry;
        use crate::features::terminal::presentation::term::geometry::CellGeometry;
        let geo = CellGeometry {
            font_size: 12.0,
            width: 8.0,
            height: 16.0,
            cols: 100,
            rows: 40,
        };
        let pane = PaneEntry {
            id: 1,
            title: "shell".into(),
            cwd: String::new(),
            focused: true,
            floating: false,
            exited: false,
            is_plugin: false,
            is_fullscreen: false,
            x: 0,
            y: 0,
            rows: 40,
            cols: 100,
            agent: None,
        };
        for px in [0, 6, 12] {
            let marks = pane_marks(
                std::slice::from_ref(&pane),
                geo,
                false,
                false,
                false,
                PaneGap::of(px),
            );
            let notch = notch_of(marks[0].frame.x, marks[0].frame.y, Size::new(30.0, 16.0));
            assert!(notch.y1 <= marks[0].rect.y, "{notch:?}");
        }
    }

    #[test]
    fn the_title_notch_starts_ten_in_and_is_centred_on_the_border() {
        let notch = notch_of(20.0, 40.0, Size::new(30.0, 16.0));
        assert_eq!(notch, Rect::new(30.0, 32.0, 72.0, 48.0));
    }
}
