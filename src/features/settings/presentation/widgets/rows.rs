//! The `.set-row` primitive, the shared layout helpers and the page tone, over any [`RowHost`]
//! screen. A text mark stays in ASCII or Geometric Shapes, never an emoji, which resolves through
//! platform font fallback.

use std::rc::Rc;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult, InputEvent,
    LayoutCtx, PaintCtx, PaintScene, Point, SemanticsCtx, Size, View, Widget, build_child,
    rebuild_child, route_event_single, teardown_child,
};
use frust::icons::{CHEVRON_RIGHT, CLOSE, FORMAT_SIZE, LOCK, NOTIFICATIONS, REFRESH, SETTINGS};
use frust::{
    Align, Alignment, AnyView, Axis, ButtonStyle, CrossAxisAlignment, EdgeInsets, Either,
    FlexChild, FlexView, GestureDetector, IconSource, Padding, SizedBox, ViewSeq, any, button,
    column, container, divider, flexible, icon, inflexible, safe_area, scroll_view, text,
};
use frust_glyph::toggle;

use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::pickers::PickerKind;

pub(super) use crate::ui::paint::{HAIRLINE, RADIUS_FULL};

/// `.settings-scroll{padding:6px 0 30px}`.
pub(in super::super) const SCROLL_PAD_TOP: f64 = 6.0;
pub(in super::super) const SCROLL_PAD_BOTTOM: f64 = spacing::HERO;
/// The workbench detail pane's content inset, `padding:22px 28px`.
pub(in super::super) const DETAIL_PAD_X: f64 = 28.0;
pub(in super::super) const DETAIL_PAD_TOP: f64 = spacing::BASE;
/// The detail header's top inset, `padding:22px 28px`.
pub(in super::super) const DETAIL_HEADER_TOP: f64 = spacing::SHEET;
/// The design's button and field radius.
pub(in super::super) const CONTROL_RADIUS: f64 = 9.0;
/// The design's panel and card radius.
pub(in super::super) const PANEL_RADIUS: f64 = 12.0;
/// The gap between a detail's stacked blocks.
pub(in super::super) const DETAIL_GAP: f64 = spacing::BASE;
/// `.set-group-lbl{padding:16px 16px 8px}`.
pub(super) const GROUP_PAD_TOP: f64 = spacing::XL;
pub(super) const GROUP_PAD_BOTTOM: f64 = spacing::SM;
/// `.set-row{padding:11px 16px; gap:12px}` — also `.token-item`'s padding.
pub(in super::super) const ROW_PAD_X: f64 = spacing::XL;
pub(super) const ROW_PAD_Y: f64 = 11.0;
pub(super) const ROW_GAP: f64 = spacing::BASE;
/// `.set-ic{width:28px;height:28px}`; the vector is sized above the mock's 12px to match weight.
const MARK_BOX: f64 = 28.0;
const MARK_ICON: f64 = spacing::LG;
const SWATCH_DOT: f64 = spacing::BASE;
/// `.set-value{margin-top:2px}`.
pub(super) const ROW_LINE_GAP: f64 = spacing::MICRO;
/// `.set-chev{font-size:13px}`.
const CHEVRON: f64 = 13.0;
pub(super) const SETTINGS_CLAMP_WIDTH: f64 = 640.0;

pub(super) fn h_gap<S: 'static>(gap: f64) -> FlexChild<S> {
    inflexible(SizedBox::<S>(Some(gap), None))
}

pub(super) fn centered_row<S: 'static>(children: Vec<FlexChild<S>>) -> FlexView<S> {
    FlexView::new(Axis::Horizontal, children).cross_axis(CrossAxisAlignment::Center)
}

pub(super) fn stretch_column<S: 'static, M>(children: impl ViewSeq<S, M>) -> FlexView<S> {
    column()
        .children(children)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// `--bg-base`, which the shell's clear colour is not; zero radius keeps it a plain rect.
pub(in super::super) fn page_tone<S: 'static, B: View<S>>(
    body: B,
    colors: &Palette,
) -> impl View<S> + use<S, B> {
    rounded_fill(body, colors.base, 0.0)
}

/// The phone column. The shell's bar consumes the top inset, so the safe area skips its top edge.
pub(in super::super) fn phone_scroller<S: 'static>(
    body: Vec<AnyView<S>>,
    wide_clamp: bool,
) -> impl View<S> + use<S> {
    let scroller = safe_area(scroll_view(Padding(
        EdgeInsets {
            left: 0.0,
            top: SCROLL_PAD_TOP,
            right: 0.0,
            bottom: SCROLL_PAD_BOTTOM,
        },
        FlexView::new(Axis::Vertical, body.into_iter().map(inflexible).collect())
            .cross_axis(CrossAxisAlignment::Stretch),
    )))
    .top(false);
    if wide_clamp {
        Either::Left(Align(
            Alignment::CENTER,
            SizedBox::<S>(Some(SETTINGS_CLAMP_WIDTH), None).child(scroller),
        ))
    } else {
        Either::Right(scroller)
    }
}

/// `bleed` widens only the painted fill (frust's `Padding` clamps a negative inset). Radius 0
/// paints a plain rect, since `tests/navigation_motion.rs` tracks the largest rounded rect.
/// `bottom_rule` overlaps the last px instead of adding height, so picker rows keep one pitch.
pub(super) struct RoundedFillView<V> {
    child: V,
    fill: Color,
    radius: f64,
    bleed: f64,
    bottom_rule: Option<Color>,
}

pub(super) fn rounded_fill<V>(child: V, fill: Color, radius: f64) -> RoundedFillView<V> {
    RoundedFillView {
        child,
        fill,
        radius,
        bleed: 0.0,
        bottom_rule: None,
    }
}

impl<V> RoundedFillView<V> {
    pub(super) fn bleed(mut self, bleed: f64) -> Self {
        self.bleed = bleed;
        self
    }

    pub(super) fn bottom_rule(mut self, color: Color) -> Self {
        self.bottom_rule = Some(color);
        self
    }
}

pub(super) struct RoundedFillWidget {
    child: ChildPod,
    fill: Color,
    radius: f64,
    bleed: f64,
    bottom_rule: Option<Color>,
}

impl<State: 'static, V: View<State>> View<State> for RoundedFillView<V> {
    type Element = RoundedFillWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> RoundedFillWidget {
        RoundedFillWidget {
            child: build_child(&self.child, ctx),
            fill: self.fill,
            radius: self.radius,
            bleed: self.bleed,
            bottom_rule: self.bottom_rule,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut RoundedFillWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let mut flags = rebuild_child(&prev.child, &self.child, &mut element.child, ctx);
        if prev.fill != self.fill
            || prev.radius != self.radius
            || prev.bleed != self.bleed
            || prev.bottom_rule != self.bottom_rule
        {
            element.fill = self.fill;
            element.radius = self.radius;
            element.bleed = self.bleed;
            element.bottom_rule = self.bottom_rule;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut RoundedFillWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for RoundedFillWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        bc.constrain(size)
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let size = ctx.size();
        if self.fill != Color::TRANSPARENT {
            // The bleed widens only paint; layout is untouched, so nothing reflows on selection.
            let fill_origin = Point::new(origin.x - self.bleed, origin.y);
            let fill_size = Size::new(size.width + 2.0 * self.bleed, size.height);
            if self.radius == 0.0 {
                scene.fill_rect(fill_origin, fill_size, self.fill);
            } else {
                scene.fill_rounded_rect(fill_origin, fill_size, self.radius, self.fill);
            }
        }
        if let Some(rule) = self.bottom_rule {
            let y = origin.y + size.height - HAIRLINE / 2.0;
            scene.stroke_line(
                Point::new(origin.x, y),
                Point::new(origin.x + size.width, y),
                HAIRLINE,
                rule,
            );
        }
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }
}

/// A group caption without the row inset, for a column that sets its own.
pub(in super::super) fn caption<S: 'static>(label: &str, colors: &Palette) -> impl View<S> {
    let theme = active_theme();
    text(label.to_uppercase()).style(inked(&theme.type_scale.label_small, colors.fg_dim))
}

pub(in super::super) fn group_label<S: 'static>(label: &str, colors: &Palette) -> impl View<S> {
    let theme = active_theme();
    Padding(
        EdgeInsets {
            left: ROW_PAD_X,
            top: GROUP_PAD_TOP,
            right: ROW_PAD_X,
            bottom: GROUP_PAD_BOTTOM,
        },
        text(label.to_uppercase()).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
    )
}

#[derive(Clone, Copy)]
pub(super) enum RowMark {
    Vector(IconSource),
    Text(&'static str),
    /// A theme's background with its accent in the middle.
    Swatch(Color, Color),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ValueTone {
    Plain,
    Ok,
    Warn,
}

#[derive(Clone, Copy)]
pub(in super::super) enum RowAction {
    Static,
    Picker(PickerKind),
    UpgradeSheet,
    AppSettings,
    GettingStarted,
    /// Server settings' `auth tokens` row, which pushes the tokens page.
    AuthTokens,
    /// App settings' `theme` row, which pushes the theme page.
    Theme,
    /// App settings' `theme credits` row, which pushes the notices page.
    ThemeCredits,
}

/// A settings screen whose rows answer a tap; each matches every [`RowAction`] it can host.
pub(in super::super) trait RowHost: 'static {
    fn row_tapped(&mut self, action: RowAction);

    /// Reached through the host, the one row vocabulary the screens import.
    fn switch_row(
        mark: IconSource,
        label: &'static str,
        value: &'static str,
        on: bool,
        colors: &Palette,
        on_toggle: impl Fn(&mut Self) + 'static,
    ) -> AnyView<Self>
    where
        Self: Sized,
    {
        switch_row(RowMark::Vector(mark), label, value, on, colors, on_toggle)
    }
}

/// The whole row is the tap target: a 28px chevron alone is unreachable on a phone.
pub(super) fn settings_row<S: RowHost>(
    mark: RowMark,
    label: &'static str,
    value: impl Into<String>,
    tone: ValueTone,
    action: RowAction,
    colors: &Palette,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let value_ink = match tone {
        ValueTone::Plain => colors.fg_dim,
        ValueTone::Ok => colors.success,
        ValueTone::Warn => colors.warning,
    };
    let body = stretch_column((
        text(label).style(inked(&theme.type_scale.label_large, colors.fg)),
        text(value.into()).style(inked(&theme.type_scale.body_small, value_ink)),
    ))
    .gap(ROW_LINE_GAP);

    let mut children = vec![inflexible(mark_tile(mark, colors)), flexible(1, body)];
    if let Some(trailing) = trailing_slot(action, colors) {
        children.push(inflexible(trailing));
    }

    let box_ = stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            centered_row(children).gap(ROW_GAP),
        ),
        divider(colors.rule),
    ));

    match action {
        RowAction::Static => any(box_),
        _ => any(GestureDetector(box_).on_tap(move |state: &mut S| state.row_tapped(action))),
    }
}

/// The switch owns its own tap target, so the row has no outer `GestureDetector`.
pub(super) fn switch_row<S: 'static>(
    mark: RowMark,
    label: &'static str,
    value: &'static str,
    on: bool,
    colors: &Palette,
    on_toggle: impl Fn(&mut S) + 'static,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let switch =
        toggle::<S, _>(on, move |state: &mut S, _requested: bool| on_toggle(state)).label(label);
    let body = stretch_column((
        text(label).style(inked(&theme.type_scale.label_large, colors.fg)),
        text(value).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
    ))
    .gap(ROW_LINE_GAP);
    any(stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            centered_row(vec![
                inflexible(mark_tile(mark, colors)),
                flexible(1, body),
                inflexible(switch),
            ])
            .gap(ROW_GAP),
        ),
        divider(colors.rule),
    )))
}

/// A row whose control, a stepper or a segmented control, sits under its name at the row's full
/// width.
pub(super) fn control_row<S: 'static>(
    mark: RowMark,
    label: &'static str,
    sub: Option<&'static str>,
    control: AnyView<S>,
    colors: &Palette,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let name = text(label).style(inked(&theme.type_scale.label_large, colors.fg));
    let sub = sub.map(|sub| text(sub).style(inked(&theme.type_scale.body_small, colors.fg_dim)));
    let body = column::<S>()
        .cross_axis(CrossAxisAlignment::Start)
        .gap(ROW_LINE_GAP)
        .child(name)
        .children(sub);
    let head =
        centered_row(vec![inflexible(mark_tile(mark, colors)), flexible(1, body)]).gap(ROW_GAP);
    any(stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            stretch_column((head, Align(Alignment::new(-1.0, 0.0), control))).gap(ROW_GAP),
        ),
        divider(colors.rule),
    )))
}

pub(super) type TapAction<S> = Rc<dyn Fn(&mut S)>;

/// A row whose trailing control is its own (a button, a chevron). `on_tap` makes the whole row
/// the press target; a trailing button keeps its own tap, so give that row no `on_tap`.
pub(super) fn action_row<S: 'static>(
    mark: RowMark,
    label: &'static str,
    value: impl Into<String>,
    danger: bool,
    trailing: AnyView<S>,
    on_tap: Option<TapAction<S>>,
    colors: &Palette,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let (mark_ink, label_ink) = if danger {
        (colors.error, colors.error)
    } else {
        (colors.fg_muted, colors.fg)
    };
    let body = stretch_column((
        text(label).style(inked(&theme.type_scale.label_large, label_ink)),
        text(value.into()).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
    ))
    .gap(ROW_LINE_GAP);
    let box_ = stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            centered_row(vec![
                inflexible(toned_mark_tile(mark, mark_ink, colors)),
                flexible(1, body),
                inflexible(trailing),
            ])
            .gap(ROW_GAP),
        ),
        divider(colors.rule),
    ));
    match on_tap {
        Some(on_tap) => any(GestureDetector(box_).on_tap(move |state: &mut S| on_tap(state))),
        None => any(box_),
    }
}

pub(super) fn chevron<S: 'static>(colors: &Palette) -> AnyView<S> {
    any(icon(CHEVRON_RIGHT).size(CHEVRON).color(colors.fg_faintest))
}

pub(super) fn button_row<S: 'static>(
    mark: RowMark,
    label: &'static str,
    subtitle: &'static str,
    action_label: &'static str,
    on_tap: impl Fn(&mut S) + 'static,
    colors: &Palette,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let body = stretch_column((
        text(label).style(inked(&theme.type_scale.label_large, colors.fg)),
        text(subtitle).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
    ))
    .gap(ROW_LINE_GAP);
    let children = vec![
        inflexible(mark_tile(mark, colors)),
        flexible(1, body),
        inflexible(button(action_label, on_tap).style(ButtonStyle::Ghost)),
    ];
    any(stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            centered_row(children).gap(ROW_GAP),
        ),
        divider(colors.rule),
    )))
}

pub(super) fn mark_tile<S: 'static>(mark: RowMark, colors: &Palette) -> impl View<S> {
    toned_mark_tile(mark, colors.fg_muted, colors)
}

pub(super) fn toned_mark_tile<S: 'static>(
    mark: RowMark,
    ink: Color,
    colors: &Palette,
) -> impl View<S> {
    let theme = active_theme();
    let (fill, border) = match mark {
        RowMark::Swatch(background, _) => (background, colors.rule),
        _ => (colors.raised, Color::TRANSPARENT),
    };
    let content = match mark {
        RowMark::Vector(source) => any(icon(source).size(MARK_ICON).color(ink)),
        RowMark::Text(glyph) => any(text(glyph).style(inked(&theme.type_scale.label_small, ink))),
        RowMark::Swatch(_, accent) => any(container(SizedBox::<S>(None, None))
            .fill(accent)
            .radius(RADIUS_FULL)
            .size_centered(SWATCH_DOT, SWATCH_DOT)),
    };
    container(content)
        .fill(fill)
        .border(border, HAIRLINE)
        .radius(theme.shape.extra_small)
        .size_centered(MARK_BOX, MARK_BOX)
}

fn trailing_slot<S: 'static>(action: RowAction, colors: &Palette) -> Option<impl View<S>> {
    match action {
        RowAction::Static => None,
        _ => Some(icon(CHEVRON_RIGHT).size(CHEVRON).color(colors.fg_faintest)),
    }
}

/// The row's value carries the TLS posture, so the tile is not state-dependent.
pub(super) const MARK_TOKENS: RowMark = RowMark::Text("#");
pub(super) const MARK_CREDENTIAL: RowMark = RowMark::Vector(LOCK);
pub(super) const MARK_FORGET: RowMark = RowMark::Vector(CLOSE);
pub(super) const MARK_FONT_FAMILY: RowMark = RowMark::Text("abc");
/// Not the mock's literal `12`, which would go stale when the size changes.
pub(super) const MARK_FONT_SIZE: RowMark = RowMark::Vector(FORMAT_SIZE);
pub(super) const MARK_CURSOR: RowMark = RowMark::Text("\u{25ae}");
pub(super) const MARK_REFRESH: RowMark = RowMark::Vector(REFRESH);
pub(super) const MARK_BRIGHTNESS: RowMark = RowMark::Text("\u{25d0}");
pub(super) const MARK_GAP: RowMark = RowMark::Text("\u{25eb}");
pub(super) const MARK_INSET: RowMark = RowMark::Text("\u{25a3}");
pub(super) const MARK_PLAN: RowMark = RowMark::Text("\u{25c6}");
pub(super) const MARK_BELL: RowMark = RowMark::Vector(NOTIFICATIONS);
pub(super) const MARK_TOUCH: RowMark = RowMark::Text("\u{25cf}");
pub(super) const MARK_APP_SETTINGS: RowMark = RowMark::Vector(SETTINGS);
pub(super) const MARK_VERSION: RowMark = RowMark::Text("i");
pub(super) const MARK_GETTING_STARTED: RowMark = RowMark::Text("?");
pub(super) const MARK_THEME_CREDITS: RowMark = RowMark::Text("c");

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecScene {
        rects: Vec<(Point, Size)>,
        rounded: Vec<(Point, Size, f64)>,
        lines: Vec<(Point, Point)>,
    }

    impl PaintScene for RecScene {
        fn fill_rect(&mut self, origin: Point, size: Size, _color: Color) {
            self.rects.push((origin, size));
        }
        fn fill_rounded_rect(&mut self, origin: Point, size: Size, radius: f64, _color: Color) {
            self.rounded.push((origin, size, radius));
        }
        fn stroke_line(&mut self, p0: Point, p1: Point, _width: f64, _color: Color) {
            self.lines.push((p0, p1));
        }
        fn draw_text(&mut self, _origin: Point, _text: &str) {}
    }

    struct StandIn(Size);

    impl Widget for StandIn {
        fn layout(&mut self, _ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
            bc.constrain(self.0)
        }
        fn paint(&mut self, _ctx: &mut PaintCtx, _scene: &mut dyn PaintScene) {}
    }

    fn empty_fill(fill: Color, radius: f64, bleed: f64) -> RoundedFillWidget {
        RoundedFillWidget {
            child: ChildPod::new(Box::new(StandIn(Size::ZERO))),
            fill,
            radius,
            bleed,
            bottom_rule: None,
        }
    }

    #[test]
    fn a_zero_radius_fill_paints_a_plain_rect_not_a_rounded_one() {
        // `tests/navigation_motion.rs` tracks the largest rounded rect; the page tone is never one.
        let mut widget = empty_fill(Color::from_rgb8(0x10, 0x13, 0x1a), 0.0, 0.0);
        let mut scene = RecScene::default();
        let mut ctx = PaintCtx::new(Point::ZERO, Size::new(800.0, 1700.0));
        widget.paint(&mut ctx, &mut scene);

        assert_eq!(scene.rects, vec![(Point::ZERO, Size::new(800.0, 1700.0))]);
        assert!(scene.rounded.is_empty(), "{:?}", scene.rounded);
    }

    #[test]
    fn a_nonzero_radius_fill_paints_a_rounded_rect() {
        let mut widget = empty_fill(Color::from_rgb8(0xff, 0xb6, 0x27), 6.0, 0.0);
        let mut scene = RecScene::default();
        let mut ctx = PaintCtx::new(Point::new(20.0, 100.0), Size::new(300.0, 44.0));
        widget.paint(&mut ctx, &mut scene);

        assert!(scene.rects.is_empty(), "{:?}", scene.rects);
        assert_eq!(
            scene.rounded,
            vec![(Point::new(20.0, 100.0), Size::new(300.0, 44.0), 6.0)]
        );
    }

    #[test]
    fn a_bleeding_fill_paints_wider_than_it_measures() {
        let mut widget = empty_fill(Color::from_rgb8(0xff, 0xb6, 0x27), 6.0, 20.0);
        let mut scene = RecScene::default();
        let mut ctx = PaintCtx::new(Point::new(20.0, 100.0), Size::new(300.0, 44.0));
        widget.paint(&mut ctx, &mut scene);

        assert_eq!(scene.rounded.len(), 1, "one fill: {:?}", scene.rounded);
        assert_eq!(scene.rounded[0].0, Point::new(0.0, 100.0), "20px left");
        assert_eq!(scene.rounded[0].1, Size::new(340.0, 44.0), "…and right");
    }

    #[test]
    fn an_unbled_fill_paints_exactly_its_own_box() {
        let mut widget = empty_fill(Color::from_rgb8(0x1e, 0x23, 0x30), 6.0, 0.0);
        let mut scene = RecScene::default();
        let mut ctx = PaintCtx::new(Point::new(20.0, 100.0), Size::new(300.0, 44.0));
        widget.paint(&mut ctx, &mut scene);

        assert_eq!(scene.rounded[0].0, Point::new(20.0, 100.0));
        assert_eq!(scene.rounded[0].1, Size::new(300.0, 44.0));
    }

    #[test]
    fn a_transparent_fill_paints_only_its_bottom_rule() {
        let mut widget = empty_fill(Color::TRANSPARENT, 0.0, 0.0);
        widget.bottom_rule = Some(Color::WHITE);
        let mut scene = RecScene::default();
        let mut ctx = PaintCtx::new(Point::ZERO, Size::new(300.0, 44.0));
        widget.paint(&mut ctx, &mut scene);

        assert!(scene.rects.is_empty(), "{:?}", scene.rects);
        assert!(scene.rounded.is_empty(), "{:?}", scene.rounded);
        assert_eq!(scene.lines.len(), 1, "just the rule");
        assert_eq!(scene.lines[0].0.y, scene.lines[0].1.y, "…and it is level");
    }

    #[test]
    fn no_mark_is_an_emoji() {
        for mark in [
            MARK_TOKENS,
            MARK_FONT_FAMILY,
            MARK_FONT_SIZE,
            MARK_CURSOR,
            MARK_REFRESH,
            MARK_BELL,
            MARK_APP_SETTINGS,
            MARK_VERSION,
            MARK_GETTING_STARTED,
            MARK_THEME_CREDITS,
            MARK_BRIGHTNESS,
            MARK_GAP,
            MARK_INSET,
            MARK_PLAN,
        ] {
            let RowMark::Text(glyph) = mark else {
                continue;
            };
            for c in glyph.chars() {
                let cp = c as u32;
                assert!(
                    c.is_ascii() || (0x25A0..=0x25FF).contains(&cp),
                    "{glyph:?} carries U+{cp:04X}, outside ASCII/Geometric Shapes"
                );
            }
        }
    }
}
