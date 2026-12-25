//! The processes route's body: the filter field and the sort button over the scrolling process
//! lines. Page-agnostic: a snapshot and the query in, `Rc` callbacks out.

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, Rect, SemanticsCtx, Size, Widget, build_child, rebuild_child,
    route_event_single, teardown_child,
};
use frust::{
    AnyView, Axis, CrossAxisAlignment, EdgeInsets, FlexView, GestureDetector, IconSource, Padding,
    SizedBox, View, any, column, container, divider, flexible, icon, inflexible, row, scroll_view,
    semantics, text, text_input,
};
use frust_charts::Tone;

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSnapshot, ProcessSort};
use crate::features::monitor::presentation::format::NO_READING;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::process_row::process_row;

pub const FILTER_PLACEHOLDER: &str = "filter by name, user or pid";
pub const NO_MATCHES: &str = "No matching processes";
pub const SORTS: [ProcessSort; 4] = [
    ProcessSort::Cpu,
    ProcessSort::Memory,
    ProcessSort::Pid,
    ProcessSort::Name,
];
pub const DESCENDING: &str = "\u{25be}";
pub const ASCENDING: &str = "\u{25b4}";

const PAGE_PAD: f64 = spacing::XL;
const HEAD_GAP: f64 = spacing::MD;
const ROW_PAD: f64 = spacing::MD;
const SORT_HEIGHT: f64 = 36.0;
const SORT_PAD_X: f64 = spacing::MD;
const SORT_RADIUS: f64 = 10.0;
const SORT_CHEVRON: f64 = 14.0;
const SEPARATOR: &str = " \u{b7} ";
const CHEVRON_DOWN: IconSource = IconSource {
    d: "M 12 15.4 L 6 9.4 L 7.4 8 L 12 12.6 L 16.6 8 L 18 9.4 Z",
    design: 24.0,
};

pub struct ProcessList<'a> {
    pub snapshot: Option<&'a ProcessSnapshot>,
    pub filter: &'a str,
    pub sort: ProcessSort,
    pub reverse: bool,
}

pub struct ProcessTaps {
    pub on_filter: Rc<dyn Fn(String)>,
    pub on_sort: Rc<dyn Fn(ProcessSort)>,
    pub on_open: Rc<dyn Fn(&ProcessRow)>,
}

/// What the phone list reports: `on_sort_menu` carries the sort button's window rect.
pub struct ListTaps {
    pub on_filter: Rc<dyn Fn(String)>,
    pub on_sort_menu: Rc<dyn Fn(Rect)>,
    pub on_open: Rc<dyn Fn(&ProcessRow)>,
}

pub fn sort_name(sort: ProcessSort) -> &'static str {
    match sort {
        ProcessSort::Cpu => "cpu",
        ProcessSort::Memory => "memory",
        ProcessSort::Pid => "pid",
        ProcessSort::Name => "name",
    }
}

/// Cpu and memory run largest first, pid and name ascending; `reverse` flips either.
pub fn sort_marker(sort: ProcessSort, reverse: bool) -> &'static str {
    let largest_first = matches!(sort, ProcessSort::Cpu | ProcessSort::Memory);
    if largest_first != reverse {
        DESCENDING
    } else {
        ASCENDING
    }
}

/// A sort key's menu entry: the active one carries its direction.
pub fn sort_label(sort: ProcessSort, active: ProcessSort, reverse: bool) -> String {
    if sort == active {
        format!("{} {}", sort_name(sort), sort_marker(sort, reverse))
    } else {
        sort_name(sort).to_string()
    }
}

pub fn sort_button_label(sort: ProcessSort, reverse: bool) -> String {
    format!("Sort: {}", sort_label(sort, sort, reverse))
}

pub fn processes_identity(snapshot: Option<&ProcessSnapshot>) -> Option<String> {
    snapshot.map(|s| format!("{} processes{SEPARATOR}{} running", s.total, s.running))
}

pub fn row_label(row: &ProcessRow) -> String {
    format!("{}, cpu {:.1}%", row.name, row.cpu_percent)
}

pub fn processes_view<S: 'static>(
    data: &ProcessList<'_>,
    taps: &ListTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let on_filter = Rc::clone(&taps.on_filter);
    let field = text_input(data.filter.to_string(), move |_: &mut S, typed: String| {
        on_filter(typed)
    })
    .placeholder(FILTER_PLACEHOLDER)
    .submit_on_enter(false);
    let sorter = row()
        .flex(1, SizedBox::<S>(None, Some(0.0)))
        .child(sort_button::<S>(data, taps, colors));
    let head = Padding(
        EdgeInsets {
            left: PAGE_PAD,
            top: PAGE_PAD,
            right: PAGE_PAD,
            bottom: HEAD_GAP,
        },
        column()
            .child(field)
            .child(sorter)
            .gap(HEAD_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    );
    let list = Padding(
        EdgeInsets::symmetric(PAGE_PAD, 0.0),
        lines::<S>(data, taps, colors),
    );
    FlexView::new(
        Axis::Vertical,
        vec![
            inflexible(head),
            inflexible(divider(colors.rule)),
            flexible(1, scroll_view(list)),
        ],
    )
    .cross_axis(CrossAxisAlignment::Stretch)
}

fn sort_button<S: 'static>(
    data: &ProcessList<'_>,
    taps: &ListTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let label = sort_button_label(data.sort, data.reverse);
    let face = row()
        .child(text(label.clone()).style(inked(&active_theme().type_scale.label_large, colors.fg)))
        .child(icon(CHEVRON_DOWN).size(SORT_CHEVRON).color(colors.fg_dim))
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);
    let boxed = container(Padding(EdgeInsets::symmetric(SORT_PAD_X, 0.0), face))
        .border(colors.outline, HAIRLINE)
        .radius(SORT_RADIUS);
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let (on_menu, at) = (Rc::clone(&taps.on_sort_menu), Rc::clone(&anchor));
    let button = semantics(
        GestureDetector(SizedBox::<S>(None, Some(SORT_HEIGHT)).child(boxed))
            .on_tap(move |_: &mut S| on_menu(at.get())),
    )
    .label(label)
    .button()
    .merged(true);
    AnchorProbe {
        child: button,
        anchor,
    }
}

/// A Glyph menu anchors in window space, and only paint learns where a widget landed.
struct AnchorProbe<V> {
    child: V,
    anchor: Rc<Cell<Rect>>,
}

struct AnchorProbeWidget {
    child: ChildPod,
    anchor: Rc<Cell<Rect>>,
}

impl<State: 'static, V: View<State>> View<State> for AnchorProbe<V> {
    type Element = AnchorProbeWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> AnchorProbeWidget {
        AnchorProbeWidget {
            child: build_child(&self.child, ctx),
            anchor: Rc::clone(&self.anchor),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut AnchorProbeWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        // A press can land before the next paint: carry the last rect over.
        self.anchor.set(element.anchor.get());
        element.anchor = Rc::clone(&self.anchor);
        rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
    }

    fn teardown(&self, element: &mut AnchorProbeWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for AnchorProbeWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.anchor
            .set(Rect::from_origin_size(ctx.origin(), self.child.size()));
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }
}

/// The listed rows, or the line shown instead: no snapshot yet, or none matching.
pub(super) fn listed_rows<'a, S: 'static>(
    snapshot: Option<&'a ProcessSnapshot>,
    colors: &Palette,
) -> Result<&'a [ProcessRow], AnyView<S>> {
    let line = match snapshot {
        Some(snapshot) if !snapshot.rows.is_empty() => return Ok(&snapshot.rows),
        Some(_) => NO_MATCHES,
        None => NO_READING,
    };
    Err(any(Padding(
        EdgeInsets::symmetric(0.0, PAGE_PAD),
        text(line.to_string()).style(inked(&active_theme().type_scale.body_small, colors.fg_dim)),
    )))
}

fn lines<S: 'static>(data: &ProcessList<'_>, taps: &ListTaps, colors: &Palette) -> AnyView<S> {
    let rows = match listed_rows(data.snapshot, colors) {
        Ok(rows) => rows,
        Err(notice) => return notice,
    };
    let tone = Tone::load(colors.success, colors.warning, colors.error);
    let mut body = column().cross_axis(CrossAxisAlignment::Stretch);
    for process in rows {
        body = body
            .child(line(process, taps, &tone, colors))
            .child(divider(colors.rule));
    }
    any(body)
}

fn line<S: 'static>(
    process: &ProcessRow,
    taps: &ListTaps,
    tone: &Tone,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let on_open = Rc::clone(&taps.on_open);
    let picked = process.clone();
    semantics(
        GestureDetector(Padding(
            EdgeInsets::symmetric(0.0, ROW_PAD),
            process_row(process, tone, colors),
        ))
        .on_tap(move |_: &mut S| on_open(&picked)),
    )
    .label(row_label(process))
    .button()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_active_key_carries_its_direction() {
        assert_eq!(
            sort_label(ProcessSort::Cpu, ProcessSort::Cpu, false),
            "cpu \u{25be}"
        );
        assert_eq!(
            sort_label(ProcessSort::Cpu, ProcessSort::Cpu, true),
            "cpu \u{25b4}"
        );
        assert_eq!(
            sort_label(ProcessSort::Name, ProcessSort::Name, false),
            "name \u{25b4}"
        );
        assert_eq!(
            sort_label(ProcessSort::Pid, ProcessSort::Pid, true),
            "pid \u{25be}"
        );
        assert_eq!(
            sort_label(ProcessSort::Memory, ProcessSort::Cpu, false),
            "memory"
        );
        assert_eq!(
            sort_button_label(ProcessSort::Memory, false),
            "Sort: memory \u{25be}"
        );
    }

    #[test]
    fn the_strip_counts_and_the_row_label_name_the_process() {
        let snapshot = ProcessSnapshot {
            total: 214,
            running: 3,
            ..ProcessSnapshot::default()
        };
        assert_eq!(
            processes_identity(Some(&snapshot)).as_deref(),
            Some("214 processes \u{b7} 3 running")
        );
        assert_eq!(processes_identity(None), None);
        let row = ProcessRow {
            name: "cargo".to_string(),
            cpu_percent: 61.44,
            ..ProcessRow::default()
        };
        assert_eq!(row_label(&row), "cargo, cpu 61.4%");
    }
}
