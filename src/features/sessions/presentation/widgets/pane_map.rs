//! A tab's panes drawn at their reported places, the focused one filled, and the tab chip that picks
//! the tab; panes with no place are counted in a caption under the map, and a tab with no geometry at
//! all falls back to one row.

use std::rc::Rc;

use frust::authoring::Color;
use frust::authoring::text::{FontWeight, TextOverflow, TextStyle};
use frust::{
    Align, Alignment, Axis, CrossAxisAlignment, EdgeInsets, Either, FlexChild, FlexView,
    GestureDetector, Padding, SizedBox, View, column, container, flexible, row, semantics, stack,
    text,
};

use crate::features::sessions::domain::entities::{PaneRect, PaneSummary, TabSummary};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::super::pages::NavigatorActions;

/// Design constants (Penpot 12 · Cockpit `paneMap`, `tabChips`).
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
/// Flex shares per axis: a placed pane's fractions become integer flex factors.
const SHARES: f32 = 10_000.0;
/// The narrowest width a filling map is drawn at, used only to decide which tiles have room for text.
const FILL_WIDTH_FLOOR: f64 = 280.0;
/// The share of the smaller tile two tiles may cover in common before one of them is left out.
const OVERLAP_LIMIT: f64 = 0.2;
const CENTER_LEFT: Alignment = Alignment { x: -1.0, y: 0.0 };
pub(super) const CHIP_HEIGHT: f64 = 30.0;
const CHIP_RADIUS: f64 = 8.0;
const CHIP_PAD_LEFT: f64 = spacing::MD;
const CHIP_PAD_RIGHT: f64 = spacing::BASE;
const INDEX_SIZE: f64 = 16.0;
const INDEX_RADIUS: f64 = 4.0;
const INDEX_GAP: f64 = spacing::SM;
const INDEX_TEXT_SIZE: f32 = 10.0;
const CHIP_TEXT_SIZE: f32 = 11.0;
/// A chip name's width per character, a little over the measured 11 px label average.
const CHIP_CHAR_WIDTH: f64 = 7.5;

/// A tile tap, handed the pane's wire id.
pub(super) type PaneTap<S> = Rc<dyn Fn(&mut S, u32)>;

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
    if !panes.iter().any(|pane| place_of(pane).is_some()) {
        return equal_row(panes, w, h);
    }
    let mut frames: Vec<Frame> = panes
        .iter()
        .enumerate()
        .filter_map(|(index, pane)| place_of(pane).map(|rect| placed(index, rect, w, h)))
        .collect();
    frames.sort_by_key(|frame| !panes[frame.pane].focused);
    let mut kept: Vec<Frame> = Vec::with_capacity(frames.len());
    for frame in frames {
        if !kept.iter().any(|other| covers(other, &frame)) {
            kept.push(frame);
        }
    }
    kept.sort_by_key(|frame| frame.pane);
    kept
}

/// Whether two frames share more than a fifth of the smaller one: a fullscreen or stacked pane lying over its
/// neighbours. The focused pane is placed first, so it is the one that stays.
fn covers(a: &Frame, b: &Frame) -> bool {
    let overlap = |a0: f64, a1: f64, b0: f64, b1: f64| (a1.min(b1) - a0.max(b0)).max(0.0);
    let shared = overlap(a.x, a.x + a.w, b.x, b.x + b.w) * overlap(a.y, a.y + a.h, b.y, b.y + b.h);
    let smaller = (a.w * a.h).min(b.w * b.h);
    smaller > 0.0 && shared > smaller * OVERLAP_LIMIT
}

/// The pane's rect when every fraction is finite; any other rect counts as no place at all.
fn place_of(pane: &PaneSummary) -> Option<PaneRect> {
    pane.rect.filter(|rect| {
        [rect.x, rect.y, rect.w, rect.h]
            .iter()
            .all(|v| v.is_finite())
    })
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

fn clamped(start: f32, size: f32) -> (f32, f32) {
    let start = start.clamp(0.0, 1.0);
    (start, size.clamp(0.0, 1.0 - start))
}

/// The half gutters a span gives up on its sides away from the box's edges.
fn gutters(start: f32, size: f32) -> (f64, f64) {
    let half = GUTTER / 2.0;
    let lead = if start > EDGE { half } else { 0.0 };
    let trail = if start + size < 1.0 - EDGE { half } else { 0.0 };
    (lead, trail)
}

fn span(start: f32, size: f32, extent: f64) -> (f64, f64) {
    let (start, size) = clamped(start, size);
    let (lead, trail) = gutters(start, size);
    let from = f64::from(start) * extent + lead;
    (from, (f64::from(size) * extent - lead - trail).max(0.0))
}

/// Flex factors before, across and after a span; the span keeps at least one share.
fn shares(start: f32, size: f32) -> (u32, u32, u32) {
    let (start, size) = clamped(start, size);
    let total = SHARES as u32;
    let before = ((start * SHARES).round() as u32).min(total - 1);
    let across = ((size * SHARES).round() as u32).clamp(1, total - before);
    (before, across, total - before - across)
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
    let any_placed = panes.iter().any(|pane| place_of(pane).is_some());
    let unplaced = || panes.iter().filter(|pane| place_of(pane).is_none());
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

/// A `width` x `height` map whose tiles take no tap.
pub(in crate::features::sessions::presentation) fn pane_map<S: 'static>(
    panes: &[PaneSummary],
    width: f64,
    height: f64,
    colors: &Palette,
) -> impl View<S> + use<S> {
    map_view(panes, Some(width), height, None, colors)
}

/// A map `height` tall filling the width it is laid out in; each tile is a button running `on_tap`.
pub(super) fn tappable_pane_map<S: 'static>(
    panes: &[PaneSummary],
    height: f64,
    on_tap: PaneTap<S>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    map_view(panes, None, height, Some(on_tap), colors)
}

impl NavigatorActions {
    /// [`Self::pane_map`] with each tile a button, handed the pane's wire id.
    pub fn tappable_pane_map<S: 'static, F: Fn(&mut S, u32) + 'static>(
        panes: &[PaneSummary],
        width: f64,
        height: f64,
        on_tap: F,
        colors: &Palette,
    ) -> impl View<S> + use<S, F> {
        map_view(panes, Some(width), height, Some(Rc::new(on_tap)), colors)
    }
}

fn map_view<S: 'static>(
    panes: &[PaneSummary],
    width: Option<f64>,
    height: f64,
    tap: Option<PaneTap<S>>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let inner = |extent: f64| (extent - 2.0 * MAP_PAD).max(0.0);
    let inner_h = inner(height);
    let frames = tile_frames(panes, inner(width.unwrap_or(FILL_WIDTH_FLOOR)), inner_h);
    let tiles = if panes.iter().any(|pane| place_of(pane).is_some()) {
        let mut placed = stack::<S>();
        for frame in frames {
            let pane = &panes[frame.pane];
            if let Some(rect) = place_of(pane) {
                placed = placed.child(slot(rect, tile(pane, frame, tap.clone(), colors)));
            }
        }
        Either::Left(placed)
    } else {
        let tiled = frames
            .into_iter()
            .map(|frame| flexible(1, tile(&panes[frame.pane], frame, tap.clone(), colors)))
            .collect();
        Either::Right(
            FlexView::new(Axis::Horizontal, tiled)
                .gap(GUTTER)
                .cross_axis(CrossAxisAlignment::Stretch),
        )
    };
    let map = container(Padding(
        EdgeInsets::all(MAP_PAD),
        SizedBox::<S>(width.map(inner), Some(inner_h)).child(tiles),
    ))
    .fill(colors.page)
    .border(colors.rule, HAIRLINE)
    .radius(MAP_RADIUS);
    let mut parts = column::<S>()
        .child(SizedBox::<S>(width, Some(height)).child(map))
        .gap(CAPTION_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    if let Some(caption) = hidden_caption(panes) {
        let theme = active_theme();
        parts =
            parts.child(text(caption).style(inked(&theme.type_scale.label_small, colors.fg_dim)));
    }
    parts
}

/// `rect` placed by flex shares, so the tile follows whatever size the map is laid out at.
fn slot<S: 'static, V: View<S>>(rect: PaneRect, tile: V) -> FlexView<S> {
    let (start_x, size_x) = clamped(rect.x, rect.w);
    let (start_y, size_y) = clamped(rect.y, rect.h);
    let (left, right) = gutters(start_x, size_x);
    let (top, bottom) = gutters(start_y, size_y);
    let inset = EdgeInsets {
        left,
        top,
        right,
        bottom,
    };
    let (before, across, after) = shares(rect.x, rect.w);
    let line = spaced(
        Axis::Horizontal,
        before,
        flexible(across, Padding(inset, tile)),
        after,
    );
    let (before, down, after) = shares(rect.y, rect.h);
    spaced(Axis::Vertical, before, flexible(down, line), after)
}

fn spaced<S: 'static>(axis: Axis, before: u32, child: FlexChild<S>, after: u32) -> FlexView<S> {
    let gap = |share: u32| (share > 0).then(|| flexible(share, SizedBox::<S>(None, None)));
    let children = [gap(before), Some(child), gap(after)]
        .into_iter()
        .flatten()
        .collect();
    FlexView::new(axis, children).cross_axis(CrossAxisAlignment::Stretch)
}

fn tile<S: 'static>(
    pane: &PaneSummary,
    frame: Frame,
    tap: Option<PaneTap<S>>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let (fill, border, ink) = if pane.focused {
        (colors.selected, colors.selected_border, colors.on_selected)
    } else {
        (colors.surface, colors.outline, colors.fg_muted)
    };
    let shows_text = frame.w >= MIN_TEXT_WIDTH && frame.h >= MIN_TEXT_HEIGHT;
    let tall = frame.h >= MIN_CWD_HEIGHT;
    let mut lines = column::<S>()
        .gap(LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    if shows_text {
        let title = sized_style(&theme.type_scale.label_small, ink, TITLE_SIZE);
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
    let boxed = container(Padding(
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
    .radius(TILE_RADIUS);
    let Some(tap) = tap else {
        return Either::Right(boxed);
    };
    let id = pane.id;
    let pressable = GestureDetector(boxed).on_tap(move |state: &mut S| tap(state, id));
    Either::Left(
        semantics(pressable)
            .button()
            .merged(false)
            .label(format!("Pane {}", pane.title)),
    )
}

fn sized_style(base: &TextStyle, ink: Color, size: f32) -> TextStyle {
    let mut style = inked(base, ink);
    style.size = size;
    style.weight = FontWeight::MEDIUM;
    style
}

fn one_line<S: 'static>(content: String, style: TextStyle) -> impl View<S> + use<S> {
    text(content)
        .style(style)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

/// How many rows the tab chips wrap into across `width`, estimated from the names' lengths.
pub(super) fn chip_rows(tabs: &[TabSummary], width: f64, gap: f64) -> usize {
    let chip = |tab: &TabSummary| {
        CHIP_PAD_LEFT
            + INDEX_SIZE
            + INDEX_GAP
            + tab.name.chars().count() as f64 * CHIP_CHAR_WIDTH
            + CHIP_PAD_RIGHT
    };
    let mut rows = usize::from(!tabs.is_empty());
    let mut used = 0.0;
    for tab in tabs {
        let w = chip(tab);
        if used > 0.0 && used + gap + w > width {
            rows += 1;
            used = w;
        } else {
            used += if used > 0.0 { gap + w } else { w };
        }
    }
    rows
}

/// One tab as a chip: its 1-based position badge and its name, filled while `on`; a tap runs `choose`.
pub(super) fn tab_chip<S: 'static, F: Fn(&mut S) + 'static>(
    tab: &TabSummary,
    on: bool,
    choose: F,
    colors: &Palette,
) -> impl View<S> + use<S, F> {
    let theme = active_theme();
    let (fill, border, index_fill, index_ink, name_ink) = if on {
        (
            colors.selected,
            colors.selected_border,
            colors.on_selected,
            colors.selected,
            colors.on_selected,
        )
    } else {
        (
            colors.base,
            colors.outline,
            colors.raised,
            colors.fg_dim,
            colors.fg_dim,
        )
    };
    let index = container(
        SizedBox::<S>(Some(INDEX_SIZE), Some(INDEX_SIZE)).child(Align(
            Alignment::CENTER,
            text((tab.index + 1).to_string()).style(sized_style(
                &theme.type_scale.label_small,
                index_ink,
                INDEX_TEXT_SIZE,
            )),
        )),
    )
    .fill(index_fill)
    .radius(INDEX_RADIUS);
    let name = text(tab.name.clone()).style(sized_style(
        &theme.type_scale.label_small,
        name_ink,
        CHIP_TEXT_SIZE,
    ));
    // A zero-width strut gives the row the chip's height, so its content centres without filling the wrap's width.
    let content = row::<S>()
        .child(SizedBox::<S>(Some(0.0), Some(CHIP_HEIGHT)))
        .child(index)
        .child(name)
        .gap(INDEX_GAP)
        .cross_axis(CrossAxisAlignment::Center);
    let chip = container(Padding(
        EdgeInsets {
            left: CHIP_PAD_LEFT - INDEX_GAP,
            top: 0.0,
            right: CHIP_PAD_RIGHT,
            bottom: 0.0,
        },
        content,
    ))
    .fill(fill)
    .border(border, HAIRLINE)
    .radius(CHIP_RADIUS);
    semantics(GestureDetector(chip).on_tap(choose))
        .button()
        .merged(false)
        .label(format!("Tab {}", tab.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::themes::theme_for;
    use frust::FrameTime;
    use frust::authoring::text::TextContext;
    use frust::authoring::{Point, Size};
    use frust_core::RenderRoot;
    use std::any::Any;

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
    fn a_tile_lying_over_another_is_left_out_and_the_focused_one_stays() {
        let mut over = pane("zoomed", Some((0.0, 0.0, 1.0, 1.0)), false);
        over.focused = true;
        let under = pane("under", Some((0.0, 0.0, 0.5, 0.9)), false);
        let frames = tile_frames(&[under.clone(), over], 300.0, 100.0);
        assert_eq!(frames.iter().map(|f| f.pane).collect::<Vec<_>>(), vec![1]);
        let beside = pane("beside", Some((0.5, 0.0, 0.5, 1.0)), false);
        let left = pane("left", Some((0.0, 0.0, 0.5, 1.0)), false);
        assert_eq!(tile_frames(&[left, beside], 300.0, 100.0).len(), 2);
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
    fn flex_shares_split_an_axis_like_the_frames_and_keep_a_slim_span() {
        assert_eq!(shares(0.0, 0.6), (0, 6_000, 4_000));
        assert_eq!(shares(0.6, 0.4), (6_000, 4_000, 0));
        assert_eq!(shares(0.25, 0.5), (2_500, 5_000, 2_500));
        assert_eq!(shares(0.5, 0.0), (5_000, 1, 4_999));
        assert_eq!(shares(1.2, 0.3), (9_999, 1, 0));
        assert_eq!(gutters(0.0, 0.6), (0.0, GUTTER / 2.0));
        assert_eq!(gutters(0.6, 0.4), (GUTTER / 2.0, 0.0));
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

    #[derive(Default)]
    struct Fills(Vec<frust::authoring::Color>);

    impl frust::authoring::PaintScene for Fills {
        fn fill_rect(&mut self, _o: Point, _s: Size, c: frust::authoring::Color) {
            self.0.push(c);
        }
        fn fill_rounded_rect(&mut self, _o: Point, _s: Size, _r: f64, c: frust::authoring::Color) {
            self.0.push(c);
        }
        fn draw_text(&mut self, _o: Point, _t: &str) {}
    }

    fn fills<V: View<()>>(build: impl Fn() -> V) -> Vec<frust::authoring::Color> {
        let mut root = RenderRoot::new();
        root.rebuild(&mut |_: &mut ()| build(), &mut ());
        let mut tcx = TextContext::new();
        root.layout_with_text(Size::new(300.0, 100.0), &mut tcx as &mut dyn Any);
        let mut scene = Fills::default();
        root.paint(&mut scene, FrameTime::ZERO);
        scene.0
    }

    #[test]
    fn a_focused_tile_and_a_chosen_chip_fill_with_the_neutral_selection_in_both_muxr_themes() {
        let owner = reactive_graph::owner::Owner::new();
        owner.set();
        for id in ["muxr-dark", "muxr-light"] {
            let theme = theme_for(id, frust_glyph::baseline());
            frust::provide_context(theme.clone());
            let colors = Palette::from_theme(&theme);
            let frame = Frame {
                pane: 0,
                x: 0.0,
                y: 0.0,
                w: 200.0,
                h: 100.0,
            };
            let painted = |focused: bool| {
                let pane = pane("btop", None, false);
                let pane = PaneSummary { focused, ..pane };
                fills(|| tile::<()>(&pane, frame, None, &colors))
            };
            assert_eq!(painted(true), [colors.selected], "{id}");
            assert_eq!(painted(false), [colors.surface], "{id}");
            assert_ne!(colors.selected, colors.surface, "{id}");

            let tab = TabSummary {
                index: 0,
                name: "main".to_string(),
                focused: false,
                has_bell: false,
                panes: Vec::new(),
            };
            let chip = |on: bool| fills(|| tab_chip::<(), _>(&tab, on, |_| {}, &colors));
            assert_eq!(chip(true), [colors.selected, colors.on_selected], "{id}");
            assert_eq!(chip(false), [colors.base, colors.raised], "{id}");
        }
    }

    #[test]
    fn chip_rows_wrap_when_the_names_outgrow_the_width() {
        let tab = |name: &str| TabSummary {
            index: 0,
            name: name.to_string(),
            focused: false,
            has_bell: false,
            panes: Vec::new(),
        };
        assert_eq!(chip_rows(&[], 300.0, 4.0), 0);
        let four = [tab("main"), tab("build"), tab("edit"), tab("logs")];
        assert_eq!(chip_rows(&four, 760.0, 4.0), 1);
        assert_eq!(chip_rows(&four, 200.0, 4.0), 2);
        assert_eq!(chip_rows(&four, 90.0, 4.0), 4);
    }

    #[test]
    fn a_non_finite_rect_draws_no_tile_and_never_panics() {
        let panes = [
            pane("btop", Some((0.0, 0.0, 1.0, 1.0)), false),
            pane("nan", Some((f32::NAN, 0.0, 0.5, 1.0)), false),
            pane("inf", Some((0.0, 0.0, f32::INFINITY, 1.0)), false),
        ];
        let frames = tile_frames(&panes, 200.0, 100.0);
        assert_eq!(frames.iter().map(|f| f.pane).collect::<Vec<_>>(), [0]);
        assert_eq!(hidden_caption(&panes).as_deref(), Some("+2 other"));
        let _ = map_view::<()>(
            &panes,
            Some(200.0),
            100.0,
            None,
            &Palette::from_theme(&active_theme()),
        );

        let lone = [pane("nan", Some((0.0, f32::NAN, 1.0, f32::NAN)), false)];
        let frames = tile_frames(&lone, 200.0, 100.0);
        assert!(frames.iter().all(|f| f.x.is_finite() && f.w.is_finite()));
    }
}
