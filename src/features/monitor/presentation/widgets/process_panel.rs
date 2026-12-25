//! The workbench's docked process inspector: name and state, the command line, the facts and the
//! signal controls. Page-agnostic: a row in, `Rc` callbacks out.

use std::rc::Rc;

use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, any, column, icons, row,
    scroll_view,
};

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSignal};
use crate::ui::palette::Palette;
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::process_sheet::{SignalControls, command_box, facts, signal_controls, title_line};

pub const PANEL_LABEL: &str = "Process inspector";
pub const PANEL_CLOSE: &str = "Close process";
pub const PANEL_WIDTH: f64 = 400.0;
pub const COMMAND_HIDDEN: &str = "command line not shared with this token";

const PAD: f64 = spacing::LG;

/// `row` is the latest listing of the docked process, or its last known row once it has left.
pub struct ProcessPanel<'a> {
    pub row: &'a ProcessRow,
    pub parent: Option<&'a str>,
    pub exited: bool,
    pub utc_offset_s: i64,
    pub read_only: bool,
    pub extended: bool,
    pub busy: bool,
    pub others: bool,
    /// The panel brings its own header; a side sheet's title bar stands in for it.
    pub header: bool,
}

pub struct PanelTaps {
    pub on_close: Rc<dyn Fn()>,
    pub on_signal: Rc<dyn Fn(ProcessSignal)>,
    pub on_others: Rc<dyn Fn()>,
}

/// The panel's header: the process, its state and the close button.
pub fn panel_header<S: 'static>(
    data: &ProcessPanel<'_>,
    on_close: &Rc<dyn Fn()>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let close = Rc::clone(on_close);
    row()
        .child(title_line::<S>(data.row, data.exited, colors))
        .flex(1, SizedBox::<S>(None, Some(0.0)))
        .child(icon_button(icons::CLOSE, PANEL_CLOSE, move |_: &mut S| close()).ink(colors.fg_dim))
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Center)
}

fn details<S: 'static>(
    data: &ProcessPanel<'_>,
    taps: &PanelTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let (line, ink) = if data.row.command.is_empty() {
        (COMMAND_HIDDEN, colors.fg_faintest)
    } else {
        (data.row.command.as_str(), colors.fg_dim)
    };
    column()
        .child(command_box::<S>(line, ink, colors))
        .child(facts::<S>(
            data.row,
            data.parent,
            data.exited,
            data.utc_offset_s,
            colors,
        ))
        .child(signal_controls::<S>(
            &SignalControls {
                read_only: data.read_only,
                disabled: data.exited || data.busy,
                extended: data.extended,
                others: data.others,
            },
            &taps.on_signal,
            &taps.on_others,
            colors,
        ))
        .gap(spacing::LG)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// With `data.header` the panel's header stands above the scrolling body, else the body opens with
/// the name and state and scrolls for a sheet to hold.
pub fn process_panel<S: 'static>(
    data: &ProcessPanel<'_>,
    taps: &PanelTaps,
    colors: &Palette,
) -> AnyView<S> {
    let body = details::<S>(data, taps, colors);
    if !data.header {
        return any(scroll_view(Padding(
            EdgeInsets::all(PAD),
            column()
                .child(title_line::<S>(data.row, data.exited, colors))
                .child(body)
                .gap(spacing::LG)
                .cross_axis(CrossAxisAlignment::Stretch),
        )));
    }
    any(column()
        .child(Padding(
            EdgeInsets::symmetric(PAD, spacing::SM),
            panel_header::<S>(data, &taps.on_close, colors),
        ))
        .flex(1, scroll_view(Padding(EdgeInsets::all(PAD), body)))
        .cross_axis(CrossAxisAlignment::Stretch))
}
