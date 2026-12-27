//! The app's list row: transparent at rest, rounded press wash and selected fill, no check mark.
//! The one sanctioned exception to glyph-first for rows, until `glyph_list_row` gains a fill and
//! radius option (frust suggestion sug_000001a29915081diVmrFAQJ); semantics match Glyph's row.

use std::rc::Rc;

use frust::authoring::text::{FontWeight, TextOverflow, TextStyle};
use frust::authoring::{
    Action, AnyView, BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, ErasedArgCallback,
    ErasedCallback, EventCtx, EventResult, InputEvent, LayoutCtx, PaintCtx, PaintScene, Point,
    PointerButton, PointerEvent, PointerPhase, Rect, Role, SemanticsCtx, Size, View, Widget,
    build_child, erase_callback, mark_pending_result_flush, rebuild_child, route_event_single,
    teardown_child,
};
use frust::input::{LONG_PRESS_MS, TOUCH_SLOP};
use frust::{FrameTime, SecondaryTapDetails, text};

use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

const RADIUS: f64 = 8.0;
const NESTED_RADIUS: f64 = 6.0;
pub(crate) const HEIGHT: f64 = 34.0;
const NESTED_HEIGHT: f64 = 28.0;
const PAD_X: f64 = spacing::MD;
const PAD_Y: f64 = 4.0;
const TITLE_SIZE: f32 = 13.0;
const NESTED_TITLE_SIZE: f32 = 12.0;
const SUB_SIZE: f32 = 11.0;
const META_SIZE: f32 = 10.0;
const TEXT_MIN: f64 = 40.0;
const SUB_GAP: f64 = 1.0;
const FALLBACK_WIDTH: f64 = 240.0;
const DIVIDER_WIDTH: f64 = 1.0;

type OnPress<S> = Rc<dyn Fn(&mut S)>;
type OnSecondaryTap<S> = Rc<dyn Fn(&mut S, SecondaryTapDetails)>;

pub struct ListRowView<S: 'static> {
    title: String,
    sub: Option<String>,
    meta: Option<String>,
    leading: Option<AnyView<S>>,
    trailing: Option<AnyView<S>>,
    selected: Option<bool>,
    nested: bool,
    indent: f64,
    dim: bool,
    divider: bool,
    height: Option<f64>,
    title_size: Option<f32>,
    title_weight: Option<FontWeight>,
    sub_size: f32,
    sub_gap: f64,
    meta_size: f32,
    fill: Option<Color>,
    radius: Option<f64>,
    title_ink: Option<Color>,
    on_press: Option<OnPress<S>>,
    on_long_press: Option<OnPress<S>>,
    on_secondary_tap: Option<OnSecondaryTap<S>>,
}

pub fn list_row<S: 'static>(title: impl Into<String>) -> ListRowView<S> {
    ListRowView {
        title: title.into(),
        sub: None,
        meta: None,
        leading: None,
        trailing: None,
        selected: None,
        nested: false,
        indent: 0.0,
        dim: false,
        divider: false,
        height: None,
        title_size: None,
        title_weight: None,
        sub_size: SUB_SIZE,
        sub_gap: SUB_GAP,
        meta_size: META_SIZE,
        fill: None,
        radius: None,
        title_ink: None,
        on_press: None,
        on_long_press: None,
        on_secondary_tap: None,
    }
}

impl<S: 'static> ListRowView<S> {
    pub fn leading(mut self, view: impl View<S>) -> Self {
        self.leading = Some(AnyView::new(view));
        self
    }

    #[allow(clippy::should_implement_trait)]
    pub fn sub(mut self, sub: impl Into<String>) -> Self {
        self.sub = Some(sub.into());
        self
    }

    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    pub fn trailing(mut self, view: impl View<S>) -> Self {
        self.trailing = Some(AnyView::new(view));
        self
    }

    /// Makes the row selectable and sets whether it is selected.
    pub fn selected(mut self, on: bool) -> Self {
        self.selected = Some(on);
        self
    }

    /// The sub-row variant: radius 6, 28 px tall, a 12 px title.
    pub fn nested(mut self, nested: bool) -> Self {
        self.nested = nested;
        self
    }

    /// An unselected title in the dim foreground instead of the full one.
    /// Sets the content `indent` in from the row's left padding; the fill still spans the row.
    pub fn indent(mut self, indent: f64) -> Self {
        self.indent = indent;
        self
    }

    pub fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }

    /// A hairline under the row.
    pub fn divider(mut self, divider: bool) -> Self {
        self.divider = divider;
        self
    }

    pub fn height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    pub fn title_size(mut self, size: f32) -> Self {
        self.title_size = Some(size);
        self
    }

    /// The title's weight; the type scale's own when unset.
    pub fn title_weight(mut self, weight: FontWeight) -> Self {
        self.title_weight = Some(weight);
        self
    }

    pub fn sub_size(mut self, size: f32) -> Self {
        self.sub_size = size;
        self
    }

    /// The space between the title and the sub line.
    pub fn sub_gap(mut self, gap: f64) -> Self {
        self.sub_gap = gap;
        self
    }

    pub fn meta_size(mut self, size: f32) -> Self {
        self.meta_size = size;
        self
    }

    /// The resting fill of an unselected row.
    pub fn fill(mut self, fill: Color) -> Self {
        self.fill = Some(fill);
        self
    }

    /// The corner radius of the fill and the press wash.
    pub fn radius(mut self, radius: f64) -> Self {
        self.radius = Some(radius);
        self
    }

    /// Overrides the title colour whatever the selection.
    pub fn title_ink(mut self, ink: Color) -> Self {
        self.title_ink = Some(ink);
        self
    }

    pub fn on_press<F: Fn(&mut S) + 'static>(mut self, on_press: F) -> Self {
        self.on_press = Some(Rc::new(on_press));
        self
    }

    pub fn on_long_press<F: Fn(&mut S) + 'static>(mut self, on_long_press: F) -> Self {
        self.on_long_press = Some(Rc::new(on_long_press));
        self
    }

    pub fn on_secondary_tap<F: Fn(&mut S, SecondaryTapDetails) + 'static>(
        mut self,
        on_secondary_tap: F,
    ) -> Self {
        self.on_secondary_tap = Some(Rc::new(on_secondary_tap));
        self
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Metrics {
    fill: Option<Color>,
    wash: Color,
    rule: Color,
    divider: bool,
    radius: f64,
    min_height: f64,
    gap: f64,
    indent: f64,
    sub_gap: f64,
}

struct Looks {
    metrics: Metrics,
    title: TextStyle,
    sub: TextStyle,
    meta: TextStyle,
}

impl<S: 'static> ListRowView<S> {
    fn looks(&self) -> Looks {
        let theme = active_theme();
        let colors = Palette::from_theme(&theme);
        let on = self.selected == Some(true);
        let (fill, mut ink) = if on {
            (Some(colors.selected), colors.on_selected)
        } else {
            (self.fill, if self.dim { colors.fg_dim } else { colors.fg })
        };
        if let Some(own) = self.title_ink {
            ink = own;
        }
        let size = self.title_size.unwrap_or(if self.nested {
            NESTED_TITLE_SIZE
        } else {
            TITLE_SIZE
        });
        let scale = &theme.type_scale;
        Looks {
            metrics: Metrics {
                fill,
                wash: colors.hairline_strong,
                rule: colors.hairline,
                divider: self.divider,
                radius: self
                    .radius
                    .unwrap_or(if self.nested { NESTED_RADIUS } else { RADIUS }),
                min_height: self
                    .height
                    .unwrap_or(if self.nested { NESTED_HEIGHT } else { HEIGHT }),
                gap: if self.nested {
                    spacing::SM
                } else {
                    spacing::MD
                },
                indent: self.indent,
                sub_gap: self.sub_gap,
            },
            title: {
                let title = inked(&scale.body_medium, ink).with_size(size);
                match self.title_weight {
                    Some(weight) => title.with_weight(weight),
                    None => title,
                }
            },
            sub: inked(&scale.label_small, colors.fg_dim).with_size(self.sub_size),
            meta: inked(&scale.label_small, colors.fg_dim).with_size(self.meta_size),
        }
    }
}

fn label<S: 'static>(content: &str, style: TextStyle) -> impl View<S> + use<S> {
    text(content.to_string())
        .style(style)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    Idle,
    Timing(FrameTime, Point),
    Queued,
    Delivered,
}

pub struct ListRowWidget {
    title: ChildPod,
    sub: Option<ChildPod>,
    meta: Option<ChildPod>,
    leading: Option<ChildPod>,
    trailing: Option<ChildPod>,
    title_text: String,
    sub_text: Option<String>,
    selected: Option<bool>,
    metrics: Metrics,
    on_press: Option<ErasedCallback>,
    on_long_press: Option<ErasedCallback>,
    on_secondary_tap: Option<ErasedArgCallback<SecondaryTapDetails>>,
    pressed: bool,
    captured: bool,
    hold: Hold,
    secondary_seq: Option<u64>,
    size: Size,
}

fn erase_secondary<S: 'static>(f: &OnSecondaryTap<S>) -> ErasedArgCallback<SecondaryTapDetails> {
    let f = Rc::clone(f);
    Box::new(move |ctx: &mut EventCtx, details: SecondaryTapDetails| {
        f(ctx.state_mut::<S>(), details);
    })
}

impl<S: 'static> View<S> for ListRowView<S> {
    type Element = ListRowWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> ListRowWidget {
        let looks = self.looks();
        ListRowWidget {
            title: build_child(&label::<S>(&self.title, looks.title), ctx),
            sub: self
                .sub
                .as_ref()
                .map(|sub| build_child(&label::<S>(sub, looks.sub), ctx)),
            meta: self
                .meta
                .as_ref()
                .map(|meta| build_child(&label::<S>(meta, looks.meta), ctx)),
            leading: self.leading.as_ref().map(|view| build_child(view, ctx)),
            trailing: self.trailing.as_ref().map(|view| build_child(view, ctx)),
            title_text: self.title.clone(),
            sub_text: self.sub.clone(),
            selected: self.selected,
            metrics: looks.metrics,
            on_press: self.on_press.as_ref().map(erase_callback),
            on_long_press: self.on_long_press.as_ref().map(erase_callback),
            on_secondary_tap: self.on_secondary_tap.as_ref().map(erase_secondary),
            pressed: false,
            captured: false,
            hold: Hold::Idle,
            secondary_seq: None,
            size: Size::ZERO,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut ListRowWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let (was, now) = (prev.looks(), self.looks());
        let mut flags = rebuild_child(
            &label::<S>(&prev.title, was.title),
            &label::<S>(&self.title, now.title.clone()),
            &mut element.title,
            ctx,
        );
        flags |= rebuild_text::<S>(
            (prev.sub.as_deref(), was.sub),
            (self.sub.as_deref(), now.sub),
            &mut element.sub,
            ctx,
        );
        flags |= rebuild_text::<S>(
            (prev.meta.as_deref(), was.meta),
            (self.meta.as_deref(), now.meta),
            &mut element.meta,
            ctx,
        );
        flags |= rebuild_slot(
            prev.leading.as_ref(),
            self.leading.as_ref(),
            &mut element.leading,
            ctx,
        );
        flags |= rebuild_slot(
            prev.trailing.as_ref(),
            self.trailing.as_ref(),
            &mut element.trailing,
            ctx,
        );
        if element.metrics != now.metrics || element.selected != self.selected {
            element.metrics = now.metrics;
            element.selected = self.selected;
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        if prev.title != self.title || prev.sub != self.sub {
            element.title_text = self.title.clone();
            element.sub_text = self.sub.clone();
            flags |= ChangeFlags::PAINT;
        }
        if self.on_press.is_none() && self.on_long_press.is_none() && element.captured {
            element.captured = false;
            element.pressed = false;
            element.hold = Hold::Idle;
            flags |= ChangeFlags::PAINT;
        }
        if self.on_long_press.is_none() {
            element.hold = Hold::Idle;
        }
        if self.on_secondary_tap.is_none() {
            element.secondary_seq = None;
        }
        element.on_press = self.on_press.as_ref().map(erase_callback);
        element.on_long_press = self.on_long_press.as_ref().map(erase_callback);
        element.on_secondary_tap = self.on_secondary_tap.as_ref().map(erase_secondary);
        flags
    }

    fn teardown(&self, element: &mut ListRowWidget, ctx: &mut BuildCtx<'_>) {
        let looks = self.looks();
        teardown_child(
            &label::<S>(&self.title, looks.title),
            &mut element.title,
            ctx,
        );
        if let (Some(sub), Some(pod)) = (&self.sub, element.sub.as_mut()) {
            teardown_child(&label::<S>(sub, looks.sub), pod, ctx);
        }
        if let (Some(meta), Some(pod)) = (&self.meta, element.meta.as_mut()) {
            teardown_child(&label::<S>(meta, looks.meta), pod, ctx);
        }
        if let (Some(view), Some(pod)) = (&self.leading, element.leading.as_mut()) {
            teardown_child(view, pod, ctx);
        }
        if let (Some(view), Some(pod)) = (&self.trailing, element.trailing.as_mut()) {
            teardown_child(view, pod, ctx);
        }
    }
}

fn rebuild_text<S: 'static>(
    prev: (Option<&str>, TextStyle),
    next: (Option<&str>, TextStyle),
    pod: &mut Option<ChildPod>,
    ctx: &mut BuildCtx<'_>,
) -> ChangeFlags {
    match (prev.0, next.0, pod.as_mut()) {
        (Some(was), Some(now), Some(pod)) => {
            rebuild_child(&label::<S>(was, prev.1), &label::<S>(now, next.1), pod, ctx)
        }
        (was, Some(now), _) => {
            if let (Some(was), Some(old)) = (was, pod.as_mut()) {
                teardown_child(&label::<S>(was, prev.1), old, ctx);
            }
            *pod = Some(build_child(&label::<S>(now, next.1), ctx));
            ChangeFlags::LAYOUT | ChangeFlags::PAINT
        }
        (Some(was), None, Some(old)) => {
            teardown_child(&label::<S>(was, prev.1), old, ctx);
            *pod = None;
            ChangeFlags::LAYOUT | ChangeFlags::PAINT
        }
        (_, None, _) => {
            *pod = None;
            ChangeFlags::NONE
        }
    }
}

fn rebuild_slot<S: 'static>(
    prev: Option<&AnyView<S>>,
    next: Option<&AnyView<S>>,
    pod: &mut Option<ChildPod>,
    ctx: &mut BuildCtx<'_>,
) -> ChangeFlags {
    if let (Some(was), Some(now), Some(pod)) = (prev, next, pod.as_mut()) {
        return rebuild_child(was, now, pod, ctx);
    }
    match (prev, next) {
        (_, Some(view)) => {
            *pod = Some(build_child(view, ctx));
            ChangeFlags::LAYOUT | ChangeFlags::PAINT
        }
        (Some(view), None) => {
            if let Some(old) = pod.as_mut() {
                teardown_child(view, old, ctx);
            }
            *pod = None;
            ChangeFlags::LAYOUT | ChangeFlags::PAINT
        }
        (None, None) => ChangeFlags::NONE,
    }
}

impl ListRowWidget {
    fn contains(&self, pos: Point) -> bool {
        Rect::from_origin_size(Point::ORIGIN, self.size).contains(pos)
    }

    fn pods(&mut self) -> [Option<&mut ChildPod>; 2] {
        [self.trailing.as_mut(), self.leading.as_mut()]
    }

    fn route_to_slots(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        if !event.is_broadcast()
            && !event.is_focus_routed()
            && let Some(pod) = self
                .pods()
                .into_iter()
                .flatten()
                .find(|pod| pod.is_active())
        {
            return route_event_single(pod, ctx, event);
        }
        for pod in self.pods().into_iter().flatten() {
            if route_event_single(pod, ctx, event) == EventResult::Handled {
                return EventResult::Handled;
            }
        }
        EventResult::Ignored
    }

    fn secondary_pointer(&mut self, ctx: &mut EventCtx, p: &PointerEvent) -> EventResult {
        if self.on_secondary_tap.is_none() {
            return EventResult::Ignored;
        }
        let seq = ctx.pointer_press_seq();
        match p.phase {
            PointerPhase::Down => {
                self.secondary_seq = self.contains(p.position).then_some(seq);
                if self.secondary_seq.is_some() {
                    EventResult::Handled
                } else {
                    EventResult::Ignored
                }
            }
            PointerPhase::Up => {
                let armed = self.secondary_seq.take() == Some(seq);
                if !armed {
                    return EventResult::Ignored;
                }
                if self.contains(p.position) {
                    let details = SecondaryTapDetails::new(p.position, ctx.modifiers());
                    if let Some(cb) = self.on_secondary_tap.as_mut() {
                        cb(ctx, details);
                    }
                }
                EventResult::Handled
            }
            PointerPhase::Cancel => {
                self.secondary_seq = None;
                EventResult::Ignored
            }
            PointerPhase::Move => EventResult::Ignored,
        }
    }

    fn captured_pointer(&mut self, ctx: &mut EventCtx, p: &PointerEvent) -> EventResult {
        let chorded = matches!(p.phase, PointerPhase::Down | PointerPhase::Up)
            && p.button != PointerButton::Primary;
        if chorded {
            if p.button == PointerButton::Secondary {
                self.release(false);
                self.secondary_seq = None;
                ctx.request_redraw();
                return EventResult::Handled;
            }
            return EventResult::Ignored;
        }
        match p.phase {
            PointerPhase::Down => {}
            PointerPhase::Move => {
                let inside = self.contains(p.position);
                if let Hold::Timing(_, origin) = self.hold
                    && (!inside || (p.position - origin).hypot() > TOUCH_SLOP)
                {
                    self.hold = Hold::Idle;
                }
                if inside != self.pressed {
                    self.pressed = inside;
                    ctx.request_redraw();
                }
            }
            PointerPhase::Up => {
                let inside = self.contains(p.position);
                let hold = self.hold;
                self.release(false);
                if hold == Hold::Queued {
                    if let Some(cb) = self.on_long_press.as_mut() {
                        cb(ctx);
                    }
                } else if hold != Hold::Delivered
                    && inside
                    && let Some(cb) = self.on_press.as_mut()
                {
                    cb(ctx);
                }
                ctx.request_redraw();
            }
            PointerPhase::Cancel => {
                self.release(false);
                ctx.request_redraw();
            }
        }
        EventResult::Handled
    }

    fn release(&mut self, captured: bool) {
        self.captured = captured;
        self.pressed = captured;
        self.hold = Hold::Idle;
    }
}

impl Widget for ListRowWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let width = if bc.max().width.is_finite() {
            bc.max().width
        } else {
            FALLBACK_WIDTH
        };
        let gap = self.metrics.gap;
        let inner = (width - PAD_X * 2.0).max(0.0);
        let side = BoxConstraints::loose(Size::new(inner / 2.0, f64::INFINITY));
        let leading = self
            .leading
            .as_mut()
            .map(|pod| pod.layout_child(ctx, &side));
        let left = PAD_X + self.metrics.indent;
        let text_x = left + leading.map_or(0.0, |size| size.width + gap);
        let meta = self.meta.as_mut().map(|pod| pod.layout_child(ctx, &side));
        let meta_w = meta.map_or(0.0, |size| size.width + gap);
        let trailing_max = (width - text_x - PAD_X - meta_w - TEXT_MIN).max(0.0);
        let trailing_bc = BoxConstraints::loose(Size::new(trailing_max, f64::INFINITY));
        let trailing = self
            .trailing
            .as_mut()
            .map(|pod| pod.layout_child(ctx, &trailing_bc));
        let trailing_w = trailing.map_or(0.0, |size| size.width + gap);
        let text_max = (width - text_x - PAD_X - meta_w - trailing_w).max(TEXT_MIN);
        let text_bc = BoxConstraints::loose(Size::new(text_max, f64::INFINITY));
        let title = self.title.layout_child(ctx, &text_bc);
        let sub = self.sub.as_mut().map(|pod| pod.layout_child(ctx, &text_bc));
        let column = title.height + sub.map_or(0.0, |size| size.height + self.metrics.sub_gap);
        let content = column
            .max(leading.map_or(0.0, |size| size.height))
            .max(trailing.map_or(0.0, |size| size.height));
        let size = bc.constrain(Size::new(
            width,
            self.metrics.min_height.max(content + PAD_Y * 2.0),
        ));
        self.size = size;

        let centred = |inner: Size| (size.height - inner.height) / 2.0;
        if let (Some(pod), Some(at)) = (self.leading.as_mut(), leading) {
            pod.set_origin(Point::new(left, centred(at)));
        }
        let right = size.width - PAD_X;
        if let (Some(pod), Some(at)) = (self.trailing.as_mut(), trailing) {
            pod.set_origin(Point::new(right - at.width, centred(at)));
        }
        if let (Some(pod), Some(at)) = (self.meta.as_mut(), meta) {
            pod.set_origin(Point::new(right - trailing_w - at.width, centred(at)));
        }
        let top = (size.height - column) / 2.0;
        self.title.set_origin(Point::new(text_x, top));
        if let (Some(pod), Some(_)) = (self.sub.as_mut(), sub) {
            pod.set_origin(Point::new(
                text_x,
                top + title.height + self.metrics.sub_gap,
            ));
        }
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let size = ctx.size();
        if let Hold::Timing(start, _) = self.hold {
            let held = ctx.input_time().saturating_sub(start).as_secs_f64() * 1000.0;
            if held >= LONG_PRESS_MS {
                self.hold = Hold::Queued;
                mark_pending_result_flush();
            }
            ctx.request_frame();
        }
        let radius = self.metrics.radius;
        if let Some(fill) = self.metrics.fill {
            scene.fill_rounded_rect(origin, size, radius, fill);
        }
        if self.pressed && matches!(self.hold, Hold::Idle | Hold::Timing(..)) {
            scene.fill_rounded_rect(origin, size, radius, self.metrics.wash);
        }
        for pod in [self.leading.as_mut(), Some(&mut self.title)]
            .into_iter()
            .chain([
                self.sub.as_mut(),
                self.meta.as_mut(),
                self.trailing.as_mut(),
            ])
            .flatten()
        {
            pod.paint_child(ctx, scene);
        }
        if self.metrics.divider {
            let y = origin.y + size.height - DIVIDER_WIDTH / 2.0;
            scene.stroke_line(
                Point::new(origin.x, y),
                Point::new(origin.x + size.width, y),
                DIVIDER_WIDTH,
                self.metrics.rule,
            );
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        if matches!(event, InputEvent::Housekeeping) && self.hold == Hold::Queued {
            self.hold = Hold::Delivered;
            if let Some(cb) = self.on_long_press.as_mut() {
                cb(ctx);
            }
            ctx.request_redraw();
        }
        let InputEvent::Pointer(p) = event else {
            return self.route_to_slots(ctx, event);
        };
        if self.captured {
            return self.captured_pointer(ctx, p);
        }
        if self.route_to_slots(ctx, event) == EventResult::Handled {
            return EventResult::Handled;
        }
        if p.button == PointerButton::Secondary && p.phase != PointerPhase::Move {
            return self.secondary_pointer(ctx, p);
        }
        let takes = self.on_press.is_some() || self.on_long_press.is_some();
        if p.phase == PointerPhase::Down
            && p.button == PointerButton::Primary
            && takes
            && self.contains(p.position)
        {
            self.release(true);
            self.secondary_seq = None;
            if self.on_long_press.is_some() {
                self.hold = Hold::Timing(ctx.input_time(), p.position);
            }
            ctx.capture_pointer();
            ctx.request_redraw();
            return EventResult::Handled;
        }
        EventResult::Ignored
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        let interactive = self.on_press.is_some();
        let role = if interactive {
            Role::Button
        } else {
            Role::ListItem
        };
        ctx.push_container(
            role,
            |node| {
                node.set_label(self.title_text.as_str());
                if let Some(sub) = &self.sub_text {
                    node.set_description(sub.as_str());
                }
                if interactive {
                    node.add_action(Action::Click);
                }
                if let Some(on) = self.selected {
                    node.set_selected(on);
                }
            },
            |ctx| {
                for pod in [self.leading.as_ref(), self.trailing.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    pod.semantics_child(ctx);
                }
            },
        );
    }

    frust::authoring::visit_children!(title, sub, meta, leading, trailing);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::themes::theme_for;
    use frust::authoring::text::TextContext;
    use frust_core::{DiscardScene, PointerButton, RenderRoot};
    use frust_scene::GlyphRun;
    use kurbo::BezPath;
    use peniko::Brush;
    use std::any::Any;

    const WIDTH: f64 = 272.0;

    #[derive(Default)]
    struct Taps {
        press: u32,
        long: u32,
        context: u32,
    }

    #[derive(Default)]
    struct Fills {
        squares: Vec<Color>,
        rounded: Vec<(Size, f64, Color)>,
        text: Vec<Color>,
        lines: Vec<Color>,
    }

    impl PaintScene for Fills {
        fn fill_rect(&mut self, _o: Point, _s: Size, c: Color) {
            self.squares.push(c);
        }
        fn fill_rounded_rect(&mut self, _o: Point, s: Size, r: f64, c: Color) {
            self.rounded.push((s, r, c));
        }
        fn draw_text(&mut self, _o: Point, _t: &str) {}
        fn draw_glyph_run(&mut self, run: GlyphRun) {
            if let Brush::Solid(c) = run.brush {
                self.text.push(c);
            }
        }
        fn stroke_line(&mut self, _a: Point, _b: Point, _w: f64, c: Color) {
            self.lines.push(c);
        }
        fn stroke_path(&mut self, _o: Point, _p: &BezPath, _w: f64, _b: &Brush) {}
    }

    fn at(ms: f64) -> FrameTime {
        FrameTime::from_nanos((ms * 1_000_000.0) as u64)
    }

    fn input(phase: PointerPhase, button: PointerButton, position: Point) -> InputEvent {
        InputEvent::Pointer(PointerEvent {
            phase,
            position,
            button,
        })
    }

    fn mount(
        row: impl Fn() -> ListRowView<Taps>,
        theme: Option<frust::Theme>,
    ) -> (RenderRoot<Taps, ListRowView<Taps>>, Taps, Point) {
        let mut root: RenderRoot<Taps, ListRowView<Taps>> = RenderRoot::new();
        if let Some(theme) = theme {
            frust::provide_context(theme.clone());
            root.set_theme(Box::new(theme));
        }
        let mut state = Taps::default();
        root.rebuild(&mut |_: &mut Taps| row(), &mut state);
        let mut tcx = TextContext::new();
        let size = root.layout_with_text(Size::new(WIDTH, 400.0), &mut tcx as &mut dyn Any);
        (root, state, Point::new(20.0, size.height / 2.0))
    }

    fn painted(root: &mut RenderRoot<Taps, ListRowView<Taps>>) -> Fills {
        let mut scene = Fills::default();
        root.paint(&mut scene, FrameTime::ZERO);
        scene
    }

    fn deploy() -> ListRowView<Taps> {
        list_row("deploy").on_press(|s: &mut Taps| s.press += 1)
    }

    #[test]
    fn a_row_at_rest_paints_no_fill() {
        let (mut root, _, _) = mount(|| deploy().selected(false), None);
        let scene = painted(&mut root);
        assert!(scene.squares.is_empty() && scene.rounded.is_empty());
    }

    #[test]
    fn a_selected_row_paints_one_rounded_neutral_fill() {
        let colors = Palette::from_theme(&frust_glyph::baseline());
        for (nested, radius) in [(false, RADIUS), (true, NESTED_RADIUS)] {
            let (mut root, _, _) = mount(move || deploy().selected(true).nested(nested), None);
            let scene = painted(&mut root);
            assert!(scene.squares.is_empty());
            assert_eq!(scene.rounded.len(), 1);
            let (size, got_radius, got) = scene.rounded[0];
            assert_eq!((got, got_radius), (colors.selected, radius));
            assert_eq!(size.width, WIDTH);
        }
    }

    #[test]
    fn a_neutral_selection_paints_no_accent() {
        let colors = Palette::from_theme(&frust_glyph::baseline());
        let (mut root, _, _) = mount(|| deploy().selected(true).divider(true), None);
        let scene = painted(&mut root);
        assert_eq!(scene.rounded.len(), 1);
        assert_eq!(scene.rounded[0].2, colors.selected);
        assert!(!scene.text.is_empty());
        assert!(scene.text.iter().all(|c| *c == colors.on_selected));
        let rgb = |c: Color| c.components[..3].to_vec();
        let mut all = scene.squares.iter().chain(&scene.text).chain(&scene.lines);
        assert!(all.all(|c| rgb(*c) != rgb(colors.amber)));
        assert_ne!(rgb(scene.rounded[0].2), rgb(colors.amber));
    }

    #[test]
    fn a_row_in_any_theme_is_transparent_at_rest_and_selects_in_its_neutral_role() {
        let owner = reactive_graph::owner::Owner::new();
        owner.set();
        for id in ["muxr-dark", "muxr-light", "dracula"] {
            let theme = theme_for(id, frust_glyph::baseline());
            let colors = Palette::from_theme(&theme);
            assert_ne!(colors.selected, colors.base, "{id}");
            assert_ne!(colors.selected, colors.surface, "{id}");
            let (mut root, _, _) = mount(deploy, Some(theme.clone()));
            let rest = painted(&mut root);
            assert!(rest.squares.is_empty() && rest.rounded.is_empty(), "{id}");
            let (mut root, _, _) = mount(|| deploy().selected(true), Some(theme));
            let scene = painted(&mut root);
            assert_eq!(scene.rounded[0].2, colors.selected, "{id}");
            assert!(scene.text.iter().all(|c| *c == colors.on_selected), "{id}");
        }
    }

    #[test]
    fn a_press_washes_rounded_and_fires_on_release() {
        let (mut root, mut state, p) = mount(deploy, None);
        let primary = PointerButton::Primary;
        root.event(&mut state, &input(PointerPhase::Down, primary, p));
        assert_eq!(painted(&mut root).rounded.len(), 1);
        root.event(&mut state, &input(PointerPhase::Up, primary, p));
        assert_eq!(state.press, 1);
        assert!(painted(&mut root).rounded.is_empty());
    }

    #[test]
    fn a_held_press_fires_long_press_once_and_no_press() {
        let row = || deploy().on_long_press(|s: &mut Taps| s.long += 1);
        let (mut root, mut state, p) = mount(row, None);
        let primary = PointerButton::Primary;
        root.event(&mut state, &input(PointerPhase::Down, primary, p));
        root.paint(&mut DiscardScene, at(100.0));
        root.event(&mut state, &InputEvent::Housekeeping);
        assert_eq!(state.long, 0);
        root.paint(&mut DiscardScene, at(LONG_PRESS_MS + 50.0));
        root.event(&mut state, &InputEvent::Housekeeping);
        root.event(&mut state, &input(PointerPhase::Up, primary, p));
        root.event(&mut state, &InputEvent::Housekeeping);
        assert_eq!((state.long, state.press), (1, 0));
    }

    #[test]
    fn a_secondary_click_fires_the_context_tap_without_a_press() {
        let row = || deploy().on_secondary_tap(|s: &mut Taps, _| s.context += 1);
        let (mut root, mut state, p) = mount(row, None);
        let secondary = PointerButton::Secondary;
        root.event(&mut state, &input(PointerPhase::Down, secondary, p));
        root.event(&mut state, &input(PointerPhase::Up, secondary, p));
        assert_eq!((state.context, state.press), (1, 0));
    }

    #[test]
    fn semantics_publish_the_title_sub_and_selected_state() {
        let (root, _, _) = mount(|| deploy().sub("prod").selected(true), None);
        let tree = root.semantics();
        let node = tree
            .nodes
            .iter()
            .map(|(_, node)| node)
            .find(|node| node.label() == Some("deploy"))
            .expect("the row node");
        assert_eq!(node.role(), Role::Button);
        assert_eq!(node.description(), Some("prod"));
        assert_eq!(node.is_selected(), Some(true));
    }
}
