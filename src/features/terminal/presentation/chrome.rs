//! Hand-rolled Terminal primitives: the expand button, the card body's text run, and the phone's
//! dim wrapper and immersive controls.

use std::rc::Rc;
use std::time::Duration;

use frust::authoring::TickClass;
use frust::authoring::text::{TextContext, TextLayout, TextStyle};
use frust::authoring::{
    Action, Affine, BezPath, BoxConstraints, Brush, BuildCtx, ChangeFlags, ChildPod, Color,
    ErasedCallback, EventCtx, EventResult, InputEvent, LayoutCtx, PaintCtx, PaintScene, Point,
    PointerPhase, Role, RoundedRect, SemanticsCtx, Shape, Size, Vec2, View, Widget, build_child,
    erase_callback, rebuild_child, route_event_single, teardown_child,
};
use frust::icons;
use frust::{
    Align, Alignment, AnimationController, Curve, EdgeInsets, Either, FrameTime, GestureDetector,
    IconData, Padding, SizedBox, Theme, container, icon, row, stack,
};

use crate::features::terminal::domain::entities::{TermLine, TermLineKind};
use crate::ui::palette::{Palette, active_theme};

use super::widgets::card::CardInk;
use super::widgets::status::PANES_LABEL;

use crate::ui::paint::{HAIRLINE, RADIUS_FULL};

/// The framework's own border-stroke flattening tolerance.
const BORDER_TOLERANCE: f64 = 0.1;

fn effective_radius(radius: f64, size: Size) -> f64 {
    radius.min(size.width / 2.0).min(size.height / 2.0).max(0.0)
}

fn stroke_border(scene: &mut dyn PaintScene, origin: Point, size: Size, radius: f64, color: Color) {
    let half = HAIRLINE / 2.0;
    let rr = RoundedRect::new(
        half,
        half,
        size.width - half,
        size.height - half,
        (radius - half).max(0.0),
    );
    let path: BezPath = rr.to_path(BORDER_TOLERANCE);
    scene.stroke_path(origin, &path, HAIRLINE, &Brush::Solid(color));
}

fn inside(pos: Point, size: Size) -> bool {
    pos.x >= 0.0 && pos.y >= 0.0 && pos.x < size.width && pos.y < size.height
}

struct GlyphLabel {
    content: String,
    layout: Option<TextLayout>,
    laid_out: Option<(TextStyle, String)>,
}

impl GlyphLabel {
    fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            layout: None,
            laid_out: None,
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx, style: &TextStyle, max_width: Option<f32>) -> Size {
        let key = (style.clone(), self.content.clone());
        if let Some(cached) = &self.layout
            && self.laid_out.as_ref() == Some(&key)
        {
            return cached.size();
        }
        let text_ctx = ctx.text_context::<TextContext>();
        let laid = text_ctx.layout(&self.content, style, max_width);
        let size = laid.size();
        self.layout = Some(laid);
        self.laid_out = Some(key);
        size
    }

    fn paint(&self, origin: Point, scene: &mut dyn PaintScene) {
        if let Some(layout) = &self.layout {
            for run in layout.to_scene_runs(origin) {
                scene.draw_glyph_run(run);
            }
        }
    }
}

/// `.expand-btn{width:28px;height:28px}`.
const EXPAND_SIZE: f64 = 28.0;
/// Not from the mock: a Material-weight outline at the mock's 12px reads too thin.
const EXPAND_ICON_SIZE: f64 = 15.0;
/// `.expand-btn:active{transform:scale(0.9)}`.
const PRESS_SCALE: f64 = 0.9;

/// Hand-rolled for the hairline border and the `:active` scale press `icon_button` lacks.
pub(super) struct ExpandButtonView<State: 'static> {
    mark: IconData,
    label: String,
    fill: Color,
    ink: Color,
    border: Color,
    on_press: Rc<dyn Fn(&mut State)>,
}

pub(super) fn expand_button<State: 'static, F: Fn(&mut State) + 'static>(
    mark: impl Into<IconData>,
    label: impl Into<String>,
    on_press: F,
) -> ExpandButtonView<State> {
    ExpandButtonView {
        mark: mark.into(),
        label: label.into(),
        fill: Color::TRANSPARENT,
        ink: CardInk::from_theme(&active_theme()).out,
        border: Color::TRANSPARENT,
        on_press: Rc::new(on_press),
    }
}

impl<State: 'static> ExpandButtonView<State> {
    pub(super) fn tones(mut self, fill: Color, ink: Color, border: Color) -> Self {
        self.fill = fill;
        self.ink = ink;
        self.border = border;
        self
    }

    fn mark_view(&self) -> impl View<State> + use<State> {
        icon(self.mark.clone())
            .size(EXPAND_ICON_SIZE)
            .color(self.ink)
    }
}

pub(super) struct ExpandButtonWidget {
    mark: ChildPod,
    label: String,
    fill: Color,
    ink: Color,
    border: Color,
    pressed: bool,
    /// Set on `Down` with pointer capture; gates `Move`/`Up` so a hover never latches or fires.
    captured: bool,
    on_press: ErasedCallback,
}

impl<State: 'static> View<State> for ExpandButtonView<State> {
    type Element = ExpandButtonWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> ExpandButtonWidget {
        ExpandButtonWidget {
            mark: build_child(&self.mark_view(), ctx),
            label: self.label.clone(),
            fill: self.fill,
            ink: self.ink,
            border: self.border,
            pressed: false,
            captured: false,
            on_press: erase_callback(&self.on_press),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut ExpandButtonWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        // Closures aren't comparable; reinstall the adapter every time.
        element.on_press = erase_callback(&self.on_press);
        let mut flags = rebuild_child(&prev.mark_view(), &self.mark_view(), &mut element.mark, ctx);
        if prev.fill != self.fill
            || prev.ink != self.ink
            || prev.border != self.border
            || prev.label != self.label
        {
            element.fill = self.fill;
            element.ink = self.ink;
            element.border = self.border;
            element.label = self.label.clone();
            // Semantics are recomputed on paint, so a label change needs PAINT.
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut ExpandButtonWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.mark_view(), &mut element.mark, ctx);
    }
}

impl Widget for ExpandButtonWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let mark_bc = BoxConstraints::tight(Size::new(EXPAND_ICON_SIZE, EXPAND_ICON_SIZE));
        let mark = self.mark.layout_child(ctx, &mark_bc);
        let size = bc.constrain(Size::new(EXPAND_SIZE, EXPAND_SIZE));
        self.mark.set_origin(Point::new(
            (size.width - mark.width) / 2.0,
            (size.height - mark.height) / 2.0,
        ));
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let size = ctx.size();
        // Paint owns the press: a scale transform keeps hit testing on the full circle, as the CSS does.
        if self.pressed {
            let centre = Vec2::new(origin.x + size.width / 2.0, origin.y + size.height / 2.0);
            scene.push_transform(
                Affine::translate(centre) * Affine::scale(PRESS_SCALE) * Affine::translate(-centre),
            );
        }
        let radius = effective_radius(RADIUS_FULL, size);
        if self.fill != Color::TRANSPARENT {
            scene.fill_rounded_rect(origin, size, radius, self.fill);
        }
        if self.border != Color::TRANSPARENT {
            stroke_border(scene, origin, size, radius, self.border);
        }
        self.mark.paint_child(ctx, scene);
        if self.pressed {
            scene.pop_transform();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        let InputEvent::Pointer(pointer) = event else {
            return EventResult::Ignored;
        };
        match pointer.phase {
            PointerPhase::Down => {
                self.pressed = true;
                self.captured = true;
                ctx.capture_pointer();
                ctx.request_redraw();
                EventResult::Handled
            }
            PointerPhase::Move => {
                if !self.captured {
                    return EventResult::Ignored;
                }
                self.pressed = inside(pointer.position, ctx.size());
                ctx.request_redraw();
                EventResult::Handled
            }
            PointerPhase::Up => {
                if !self.captured {
                    return EventResult::Ignored;
                }
                if inside(pointer.position, ctx.size()) {
                    (self.on_press)(ctx);
                }
                self.pressed = false;
                self.captured = false;
                ctx.request_redraw();
                EventResult::Handled
            }
            PointerPhase::Cancel => {
                self.pressed = false;
                self.captured = false;
                ctx.request_redraw();
                EventResult::Handled
            }
        }
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        ctx.push_node(Role::Button, |node| {
            node.set_label(self.label.as_str());
            node.add_action(Action::Click);
        });
    }
}

/// Draws its child at `alpha`; an inert one also hands it no event.
pub(super) struct DimView<V> {
    child: V,
    alpha: f32,
    inert: bool,
}

pub(super) fn dimmed<V>(child: V, alpha: f32, inert: bool) -> DimView<V> {
    DimView {
        child,
        alpha,
        inert,
    }
}

pub(super) struct DimWidget {
    child: ChildPod,
    alpha: f32,
    inert: bool,
}

impl<State: 'static, V: View<State>> View<State> for DimView<V> {
    type Element = DimWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> DimWidget {
        DimWidget {
            child: build_child(&self.child, ctx),
            alpha: self.alpha,
            inert: self.inert,
        }
    }

    fn rebuild(&self, prev: &Self, element: &mut DimWidget, ctx: &mut BuildCtx<'_>) -> ChangeFlags {
        let mut flags = rebuild_child(&prev.child, &self.child, &mut element.child, ctx);
        element.inert = self.inert;
        if prev.alpha != self.alpha {
            element.alpha = self.alpha;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut DimWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for DimWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ORIGIN);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let faded = self.alpha < 1.0;
        if faded {
            scene.push_layer(ctx.origin(), ctx.size(), self.alpha);
        }
        self.child.paint_child(ctx, scene);
        if faded {
            scene.pop_layer();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        if self.inert {
            return EventResult::Ignored;
        }
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }

    fn visit_children(&self, visitor: &mut dyn FnMut(&ChildPod)) {
        visitor(&self.child);
    }

    fn hit_test_self(&self) -> bool {
        false
    }
}

const IMMERSIVE_TARGET: f64 = 44.0;
const IMMERSIVE_INSET: f64 = 8.0;
const IMMERSIVE_EXIT_LABEL: &str = "Exit fullscreen";
const ATTENTION_DOT: f64 = 8.0;

/// What floats over an immersive phone terminal: the app bar and its title are gone, so these are
/// the way back and the way to the session sheet. `attention` marks the latter.
pub(super) fn immersive_controls<State: 'static>(
    attention: bool,
    on_panes: impl Fn(&mut State) + 'static,
    on_exit: impl Fn(&mut State) + 'static,
) -> impl View<State> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let ink = CardInk::from_theme(&theme);
    let dot = if attention {
        Either::Left(
            SizedBox::<State>(Some(IMMERSIVE_TARGET), Some(IMMERSIVE_TARGET)).child(Align(
                Alignment::TOP_RIGHT,
                container(SizedBox::<State>(Some(ATTENTION_DOT), Some(ATTENTION_DOT)))
                    .fill(colors.warning)
                    .radius(RADIUS_FULL),
            )),
        )
    } else {
        Either::Right(SizedBox::<State>(Some(0.0), Some(0.0)))
    };
    let panes = stack()
        .child(floating_button(
            icons::MORE_VERT,
            PANES_LABEL,
            &colors,
            &ink,
            on_panes,
        ))
        .child(dot);
    let exit = floating_button(
        icons::FULLSCREEN_EXIT,
        IMMERSIVE_EXIT_LABEL,
        &colors,
        &ink,
        on_exit,
    );
    Align(
        Alignment::TOP_RIGHT,
        Padding(
            EdgeInsets::all(IMMERSIVE_INSET),
            row().gap(IMMERSIVE_INSET).child(panes).child(exit),
        ),
    )
}

/// A 44px press target around the 28px button, each press firing once.
fn floating_button<State: 'static>(
    mark: impl Into<IconData>,
    label: &str,
    colors: &Palette,
    ink: &CardInk,
    on_press: impl Fn(&mut State) + 'static,
) -> impl View<State> {
    let on_press = Rc::new(on_press);
    let on_button = Rc::clone(&on_press);
    let button = expand_button(mark, label, move |state: &mut State| on_button(state)).tones(
        colors.raised,
        colors.fg,
        ink.card_border,
    );
    let target = SizedBox::<State>(Some(IMMERSIVE_TARGET), Some(IMMERSIVE_TARGET));
    stack()
        .child(
            GestureDetector(SizedBox::<State>(
                Some(IMMERSIVE_TARGET),
                Some(IMMERSIVE_TARGET),
            ))
            .on_tap(move |state: &mut State| on_press(state)),
        )
        .child(target.child(Align(Alignment::CENTER, button)))
}

/// `--radius-xl` (22px), the terminal card's corner.
#[cfg(test)]
pub(super) const CARD_RADIUS: f64 = 22.0;

/// `.term-line` stagger step (`setTimeout(.., i*140 + 60)`).
pub(super) const REVEAL_STEP_MS: f64 = 140.0;
pub(super) const REVEAL_LEAD_MS: f64 = 60.0;
/// `.term-line{transition:opacity .18s, transform .18s}`.
pub(super) const REVEAL_DURATION_MS: f64 = 180.0;
/// `.term-line{transform:translateY(4px)}`.
pub(super) const REVEAL_RISE: f64 = 4.0;
/// `.cur{animation:blink 1.1s steps(1) infinite}` — one full on/off cycle.
pub(super) const BLINK_PERIOD_MS: f64 = 1100.0;
/// `.cur{width:7px;height:13px}`.
pub(super) const CURSOR_WIDTH: f64 = 7.0;
pub(super) const CURSOR_HEIGHT: f64 = 13.0;
/// `.cur{vertical-align:-2px}`.
const CURSOR_DROP: f64 = 2.0;

/// Glyph's `effects` easing; it never overshoots.
const FALLBACK_EFFECTS: Curve = Curve::Cubic(0.16, 1.0, 0.3, 1.0);

#[derive(Clone, PartialEq)]
pub(super) struct LineStyles {
    pub(super) prompt: TextStyle,
    pub(super) output: TextStyle,
    pub(super) comment: TextStyle,
}

impl LineStyles {
    fn of(&self, kind: TermLineKind) -> &TextStyle {
        match kind {
            TermLineKind::Prompt => &self.prompt,
            TermLineKind::Output => &self.output,
            TermLineKind::Comment => &self.comment,
        }
    }
}

/// The reveal replays whenever the lines or `epoch` change; `epoch` is the controller's replay
/// token, since per-frame progress is not a signal.
pub(super) struct TermBodyView {
    lines: Vec<TermLine>,
    epoch: u64,
    styles: LineStyles,
    cursor: Color,
}

pub(super) fn term_body(
    lines: Vec<TermLine>,
    epoch: u64,
    styles: LineStyles,
    cursor: Color,
) -> TermBodyView {
    TermBodyView {
        lines,
        epoch,
        styles,
        cursor,
    }
}

struct LineRun {
    kind: TermLineKind,
    text: String,
    cursor: bool,
    run: GlyphLabel,
    size: Size,
}

impl LineRun {
    fn new(line: &TermLine) -> Self {
        Self {
            kind: line.kind,
            text: line.text.clone(),
            cursor: line.cursor,
            run: GlyphLabel::new(line.text.clone()),
            size: Size::ZERO,
        }
    }
}

pub(super) struct TermBodyWidget {
    lines: Vec<LineRun>,
    epoch: u64,
    styles: LineStyles,
    cursor: Color,
    reveal: Option<AnimationController>,
    replay: bool,
    /// Seeded on the first paint that draws a caret, so it is lit the instant a tab appears.
    blink_from: Option<FrameTime>,
}

fn reveal_total_ms(n: usize) -> f64 {
    if n == 0 {
        return 0.0;
    }
    (n as f64 - 1.0) * REVEAL_STEP_MS + REVEAL_LEAD_MS + REVEAL_DURATION_MS
}

fn line_progress(index: usize, elapsed_ms: f64) -> f64 {
    let start = index as f64 * REVEAL_STEP_MS + REVEAL_LEAD_MS;
    ((elapsed_ms - start) / REVEAL_DURATION_MS).clamp(0.0, 1.0)
}

fn caret_lit(elapsed_ms: f64) -> bool {
    (elapsed_ms % BLINK_PERIOD_MS) < BLINK_PERIOD_MS / 2.0
}

impl<State: 'static> View<State> for TermBodyView {
    type Element = TermBodyWidget;

    fn build(&self, _ctx: &mut BuildCtx<'_>) -> TermBodyWidget {
        TermBodyWidget {
            lines: self.lines.iter().map(LineRun::new).collect(),
            epoch: self.epoch,
            styles: self.styles.clone(),
            cursor: self.cursor,
            reveal: None,
            replay: true,
            blink_from: None,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut TermBodyWidget,
        _ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let mut flags = ChangeFlags::NONE;
        if prev.lines != self.lines {
            element.lines = self.lines.iter().map(LineRun::new).collect();
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        if prev.epoch != self.epoch || flags.contains(ChangeFlags::LAYOUT) {
            element.epoch = self.epoch;
            element.replay = true;
            element.blink_from = None;
            flags |= ChangeFlags::PAINT;
        }
        if prev.styles != self.styles || prev.cursor != self.cursor {
            element.styles = self.styles.clone();
            element.cursor = self.cursor;
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        flags
    }
}

impl Widget for TermBodyWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let max_width = bc.max().width;
        let mut width = 0.0f64;
        let mut height = 0.0f64;
        for line in &mut self.lines {
            let reserved = if line.cursor { CURSOR_WIDTH } else { 0.0 };
            let wrap_at = if max_width.is_finite() {
                Some(((max_width - reserved).max(0.0)) as f32)
            } else {
                None
            };
            let style = self.styles.of(line.kind).clone();
            line.size = line.run.layout(ctx, &style, wrap_at);
            width = width.max(line.size.width + reserved);
            height += line.size.height;
        }
        bc.constrain(Size::new(
            if max_width.is_finite() {
                max_width
            } else {
                width
            },
            height,
        ))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let theme = Theme::from_paint_ctx(ctx);
        let reduce_motion = theme.is_some_and(|theme| theme.motion.reduce_motion);
        let easing = theme.map_or(FALLBACK_EFFECTS, |theme| theme.motion.easing.effects);

        // Armed at paint, where a theme is in scope; reduced motion shows every line at once.
        if self.replay {
            self.replay = false;
            self.reveal = (!reduce_motion).then(|| {
                let total = reveal_total_ms(self.lines.len());
                let mut driver = AnimationController::new(Duration::from_secs_f64(total / 1000.0))
                    .with_curve(Curve::Linear);
                driver.forward();
                driver
            });
        }
        let total_ms = reveal_total_ms(self.lines.len());
        let elapsed_ms = match self.reveal.as_mut() {
            None => f64::INFINITY,
            Some(driver) => {
                let animating = driver.advance(ctx.frame_time());
                let elapsed = driver.value_clamped() * total_ms;
                if animating {
                    ctx.request_frame();
                } else {
                    self.reveal = None;
                }
                elapsed
            }
        };

        // `reduce_motion` freezes the caret lit: it is a position cue.
        let lit = if reduce_motion {
            true
        } else {
            let from = *self.blink_from.get_or_insert(ctx.frame_time());
            let since = ctx.frame_time().saturating_sub(from).as_secs_f64() * 1000.0;
            // A cosmetic loop the frame gate may throttle: the one paint-only exception to LAYOUT|PAINT.
            ctx.request_frame_class(TickClass::CosmeticLoop);
            caret_lit(since)
        };

        let origin = ctx.origin();
        let mut y = origin.y;
        for (index, line) in self.lines.iter().enumerate() {
            let progress = easing
                .transform(line_progress(index, elapsed_ms))
                .clamp(0.0, 1.0);
            if progress > 0.0 {
                let dy = (1.0 - progress) * REVEAL_RISE;
                let faded = progress < 1.0;
                if faded {
                    scene.push_layer(
                        Point::new(origin.x, y),
                        Size::new(ctx.size().width, line.size.height),
                        progress as f32,
                    );
                }
                let at = Point::new(origin.x, y + dy);
                line.run.paint(at, scene);
                if line.cursor && lit {
                    scene.fill_rect(
                        Point::new(
                            at.x + line.size.width,
                            at.y + (line.size.height - CURSOR_HEIGHT) / 2.0 + CURSOR_DROP,
                        ),
                        Size::new(CURSOR_WIDTH, CURSOR_HEIGHT),
                        self.cursor,
                    );
                }
                if faded {
                    scene.pop_layer();
                }
            }
            y += line.size.height;
        }
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        // One label for the whole body: separate runs would lose that they are one transcript.
        let text = self
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        ctx.push_node(Role::Label, |node| {
            node.set_value(text.as_str());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layer alphas a dimmed filled box pushes, and whether a press reaches it.
    fn dimmed_box(alpha: f32, inert: bool) -> (Vec<f32>, bool) {
        use frust::authoring::{PointerButton, PointerEvent};
        use frust_core::{PaintScene, RenderRoot};

        #[derive(Default)]
        struct Layers(Vec<f32>);
        impl PaintScene for Layers {
            fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
            fn draw_text(&mut self, _origin: Point, _text: &str) {}
            fn push_layer(&mut self, _origin: Point, _size: Size, alpha: f32) {
                self.0.push(alpha);
            }
        }

        let mut logic = |_state: &mut bool| {
            let press = GestureDetector(SizedBox::<bool>(Some(40.0), Some(40.0)))
                .on_tap(|pressed: &mut bool| *pressed = true);
            dimmed(press, alpha, inert)
        };
        let mut pressed = false;
        let mut root = RenderRoot::new();
        root.rebuild(&mut logic, &mut pressed);
        let mut tcx = frust_text::TextContext::new();
        let tcx_any: &mut dyn std::any::Any = &mut tcx;
        root.layout_with_text(Size::new(40.0, 40.0), tcx_any);
        let mut layers = Layers::default();
        root.paint(&mut layers, FrameTime::from_nanos(0));
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            let event = InputEvent::Pointer(PointerEvent {
                phase,
                position: Point::new(20.0, 20.0),
                button: PointerButton::Primary,
            });
            root.event(&mut pressed, &event);
        }
        (layers.0, pressed)
    }

    #[test]
    fn a_dimmed_child_paints_in_a_layer_and_an_inert_one_takes_no_press() {
        assert_eq!(dimmed_box(1.0, false), (vec![], true));
        assert_eq!(dimmed_box(0.45, false), (vec![0.45], true));
        assert_eq!(dimmed_box(0.4, true), (vec![0.4], false));
    }

    #[test]
    fn the_expand_button_is_the_mocks_28px() {
        assert_eq!(EXPAND_SIZE, 28.0);
    }

    #[test]
    fn a_full_radius_collapses_to_a_pill_rather_than_overshooting() {
        let pill = Size::new(60.0, 18.0);
        assert_eq!(effective_radius(RADIUS_FULL, pill), 9.0);
        assert_eq!(effective_radius(CARD_RADIUS, Size::new(340.0, 600.0)), 22.0);
    }

    #[test]
    fn the_reveal_window_is_the_mocks_stagger() {
        // `i*140 + 60` then 180ms: line 0 spans 60..240ms, line 3 opens at 480ms.
        assert_eq!(line_progress(0, 0.0), 0.0);
        assert_eq!(line_progress(0, 60.0), 0.0);
        assert_eq!(line_progress(0, 150.0), 0.5);
        assert_eq!(line_progress(0, 240.0), 1.0);
        assert_eq!(line_progress(3, 400.0), 0.0, "line 3 has not started");
        assert_eq!(line_progress(3, 660.0), 1.0);
    }

    #[test]
    fn the_whole_reveal_ends_when_its_last_line_does() {
        assert_eq!(reveal_total_ms(0), 0.0);
        assert_eq!(reveal_total_ms(1), REVEAL_LEAD_MS + REVEAL_DURATION_MS);
        // 3*140 + 60 + 180.
        assert_eq!(reveal_total_ms(4), 660.0);
        for index in 0..4 {
            assert_eq!(line_progress(index, reveal_total_ms(4)), 1.0);
        }
    }

    #[test]
    fn the_caret_is_lit_for_half_of_each_cycle() {
        assert!(caret_lit(0.0), "a fresh caret is on");
        assert!(caret_lit(500.0));
        assert!(!caret_lit(600.0));
        assert!(!caret_lit(1_099.0));
        assert!(caret_lit(1_101.0), "and the cycle repeats");
    }

    #[test]
    fn the_unthemed_fallbacks_are_the_glyph_tokens_they_stand_in_for() {
        let motion = frust_glyph::baseline().motion;
        assert_eq!(FALLBACK_EFFECTS, motion.easing.effects);
    }
}
