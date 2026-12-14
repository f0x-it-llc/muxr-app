//! The workbench's docked process inspector: name and state over a pinned pid line, the facts, the
//! command line and the signals. Page-agnostic: a row in, `Rc` callbacks out.

use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::{
    AnyView, Color, CrossAxisAlignment, EdgeInsets, GestureDetector, Padding, SizedBox, View, any,
    column, container, divider, icon, icons, row, scroll_view, semantics, text,
};
use frust_glyph::{BadgeVariant, badge};

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSignal};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::process_row::process_memory;
use super::process_sheet::state_badge;
use super::process_sheet::{EXITED, READ_ONLY_BADGE, READ_ONLY_NOTE, signal_label, signal_name};

pub const PANEL_LABEL: &str = "Process inspector";
pub const PANEL_CLOSE: &str = "Close process";
pub const PANEL_WIDTH: f64 = 400.0;
pub const SEND_A_SIGNAL: &str = "SEND A SIGNAL";
pub const OTHER_SIGNALS_LINK: &str = "other signals";
pub const COMMAND_HIDDEN: &str = "command line not shared with this token";
/// The signals every server delivers, in the design's order.
pub const BASIC_SIGNALS: [ProcessSignal; 4] = [
    ProcessSignal::Term,
    ProcessSignal::Kill,
    ProcessSignal::Int,
    ProcessSignal::Hup,
];
/// Offered beside the basic ones with the `signals-extended` capability.
pub const PAUSE_SIGNAL: ProcessSignal = ProcessSignal::Stop;
/// Behind `other signals` with the capability.
pub const MORE_SIGNALS: [ProcessSignal; 4] = [
    ProcessSignal::Cont,
    ProcessSignal::Quit,
    ProcessSignal::Usr1,
    ProcessSignal::Usr2,
];

const PAD: f64 = spacing::LG;
const KEY_WIDTH: f64 = 86.0;
const TILE_HEIGHT: f64 = 44.0;
const TILE_RADIUS: f64 = 9.0;
const COMMAND_PAD: f64 = spacing::MD;
const COMMAND_RADIUS: f64 = 6.0;
const LINK_CHEVRON: f64 = 14.0;
const SEPARATOR: &str = " \u{b7} ";

/// `row` is the latest listing of the docked process, or its last known row once it has left.
pub struct ProcessPanel<'a> {
    pub row: &'a ProcessRow,
    pub parent: Option<&'a str>,
    pub exited: bool,
    pub now_ms: i64,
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

/// `pid N · T threads`, the threads only when reported.
pub fn pinned_line(row: &ProcessRow) -> String {
    match row.threads {
        Some(threads) => format!("pid {}{SEPARATOR}{threads} threads", row.pid),
        None => format!("pid {}", row.pid),
    }
}

/// `name (pid)` when the table lists the parent, else the pid alone.
pub fn parent_value(row: &ProcessRow, parent: Option<&str>) -> Option<String> {
    let ppid = row.parent_pid?;
    Some(match parent {
        Some(name) => format!("{name} ({ppid})"),
        None => ppid.to_string(),
    })
}

/// The signals the panel offers as tiles, by what the server supports.
pub fn offered(extended: bool) -> Vec<ProcessSignal> {
    let mut signals = BASIC_SIGNALS.to_vec();
    if extended {
        signals.push(PAUSE_SIGNAL);
    }
    signals
}

fn dim<S: 'static>(line: String, colors: &Palette) -> impl View<S> + use<S> {
    text(line).style(inked(&active_theme().type_scale.body_small, colors.fg_dim))
}

/// The panel's header: the process, its state and the close button.
pub fn panel_header<S: 'static>(
    data: &ProcessPanel<'_>,
    on_close: &Rc<dyn Fn()>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let (state, variant) = if data.exited {
        (EXITED, BadgeVariant::Neutral)
    } else {
        state_badge(data.row.state)
    };
    let close = Rc::clone(on_close);
    row()
        .flex(
            1,
            text(data.row.name.clone())
                .style(inked(&theme.type_scale.title_small_emphasized, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(badge(state, variant))
        .child(icon_button(icons::CLOSE, PANEL_CLOSE, move |_: &mut S| close()).ink(colors.fg_dim))
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Center)
}

fn fact<S: 'static>(key: &str, value: String, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    row()
        .child(SizedBox::<S>(Some(KEY_WIDTH), None).child(dim(key.to_string(), colors)))
        .flex(
            1,
            text(value)
                .style(inked(&theme.type_scale.body_small, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center)
}

fn facts<S: 'static>(data: &ProcessPanel<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let process = data.row;
    let mut body = column()
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Stretch);
    if let Some(parent) = parent_value(process, data.parent) {
        body = body.child(fact("parent", parent, colors));
    }
    let user = if process.user.is_empty() {
        NO_READING.to_string()
    } else {
        process.user.clone()
    };
    body = body.child(fact("user", user, colors));
    if !data.exited {
        body = body
            .child(fact(
                "started",
                format!(
                    "{}{SEPARATOR}cpu time {}",
                    format::clock(process.start_unix_s, data.utc_offset_s),
                    format::cpu_time(process.cpu_time_ms)
                ),
                colors,
            ))
            .child(fact(
                "cpu \u{b7} mem",
                format!(
                    "{:.1}%{SEPARATOR}{}",
                    process.cpu_percent,
                    process_memory(process)
                ),
                colors,
            ));
    }
    body
}

fn command_box<S: 'static>(command: &str, colors: &Palette) -> impl View<S> + use<S> {
    let (line, ink) = if command.is_empty() {
        (COMMAND_HIDDEN, colors.fg_faintest)
    } else {
        (command, colors.fg_dim)
    };
    container(Padding(
        EdgeInsets::all(COMMAND_PAD),
        text(line.to_string()).style(inked(&active_theme().type_scale.body_small, ink)),
    ))
    .fill(colors.base)
    .border(colors.rule, HAIRLINE)
    .radius(COMMAND_RADIUS)
}

/// One signal's tile: its name over the wire name, one tap target labelled by the name.
fn tile<S: 'static>(
    signal: ProcessSignal,
    disabled: bool,
    on_signal: &Rc<dyn Fn(ProcessSignal)>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let on_signal = Rc::clone(on_signal);
    let ink: Color = if disabled {
        colors.fg_faintest
    } else {
        colors.fg
    };
    let face = container(
        column()
            .child(
                text(signal_label(signal).to_string())
                    .style(inked(&theme.type_scale.label_large, ink)),
            )
            .child(
                text(signal_name(signal).to_string())
                    .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
            )
            .cross_axis(CrossAxisAlignment::Center),
    )
    .fill(colors.raised)
    .border(colors.outline, HAIRLINE)
    .radius(TILE_RADIUS);
    let sized = SizedBox::<S>(None, Some(TILE_HEIGHT)).child(face);
    semantics(GestureDetector(sized).on_tap(move |_: &mut S| {
        if !disabled {
            on_signal(signal);
        }
    }))
    .label(signal_label(signal))
    .button()
}

fn tile_rows<S: 'static>(
    signals: &[ProcessSignal],
    disabled: bool,
    on_signal: &Rc<dyn Fn(ProcessSignal)>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let mut grid = column()
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Stretch);
    for pair in signals.chunks(2) {
        let mut line = row().gap(spacing::SM).cross_axis(CrossAxisAlignment::Start);
        for signal in pair {
            line = line.flex(1, tile::<S>(*signal, disabled, on_signal, colors));
        }
        if pair.len() == 1 {
            line = line.flex(1, SizedBox::<S>(None, Some(0.0)));
        }
        grid = grid.child(line);
    }
    grid
}

fn others_link<S: 'static>(on_others: &Rc<dyn Fn()>, colors: &Palette) -> impl View<S> + use<S> {
    let on_others = Rc::clone(on_others);
    semantics(
        GestureDetector(
            row()
                .child(
                    text(format!("{OTHER_SIGNALS_LINK} "))
                        .style(inked(&active_theme().type_scale.label_large, colors.amber)),
                )
                .child(
                    icon(icons::CHEVRON_RIGHT)
                        .size(LINK_CHEVRON)
                        .color(colors.amber),
                )
                .cross_axis(CrossAxisAlignment::Center),
        )
        .on_tap(move |_: &mut S| on_others()),
    )
    .label(format!("{OTHER_SIGNALS_LINK} \u{203a}"))
    .button()
}

fn signals<S: 'static>(
    data: &ProcessPanel<'_>,
    taps: &PanelTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let disabled = data.exited || data.busy;
    let mut block = column()
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    if data.read_only {
        return block.child(
            row()
                .child(badge(READ_ONLY_BADGE, BadgeVariant::Info))
                .flex(1, dim(READ_ONLY_NOTE.to_string(), colors))
                .gap(spacing::BASE)
                .cross_axis(CrossAxisAlignment::Center),
        );
    }
    block = block
        .child(
            text(SEND_A_SIGNAL.to_string())
                .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        )
        .child(tile_rows::<S>(
            &offered(data.extended),
            disabled,
            &taps.on_signal,
            colors,
        ));
    if data.extended {
        block = if data.others {
            block.child(tile_rows::<S>(
                &MORE_SIGNALS,
                disabled,
                &taps.on_signal,
                colors,
            ))
        } else {
            block.child(row().child(others_link::<S>(&taps.on_others, colors)))
        };
    }
    block
}

/// The pinned line, the facts and the signals; with `data.header` the panel's header stands above
/// them and only the facts scroll, else the whole panel scrolls for a sheet to hold.
pub fn process_panel<S: 'static>(
    data: &ProcessPanel<'_>,
    taps: &PanelTaps,
    colors: &Palette,
) -> AnyView<S> {
    let pinned = Padding(
        EdgeInsets::symmetric(PAD, spacing::SM),
        text(pinned_line(data.row)).style(inked(&active_theme().type_scale.label_large, colors.fg)),
    );
    let body = Padding(
        EdgeInsets::all(PAD),
        column()
            .child(facts::<S>(data, colors))
            .child(command_box::<S>(&data.row.command, colors))
            .child(divider(colors.rule))
            .child(signals::<S>(data, taps, colors))
            .gap(spacing::LG)
            .cross_axis(CrossAxisAlignment::Stretch),
    );
    if !data.header {
        return any(scroll_view(
            column()
                .child(pinned)
                .child(divider(colors.rule))
                .child(body)
                .cross_axis(CrossAxisAlignment::Stretch),
        ));
    }
    any(column()
        .child(Padding(
            EdgeInsets::symmetric(PAD, spacing::SM),
            panel_header::<S>(data, &taps.on_close, colors),
        ))
        .child(pinned)
        .child(divider(colors.rule))
        .flex(1, scroll_view(body))
        .cross_axis(CrossAxisAlignment::Stretch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_line_names_the_pid_and_the_threads_when_known() {
        let mut process = ProcessRow {
            pid: 48_213,
            threads: Some(17),
            ..ProcessRow::default()
        };
        assert_eq!(pinned_line(&process), "pid 48213 \u{b7} 17 threads");
        process.threads = None;
        assert_eq!(pinned_line(&process), "pid 48213");
    }

    #[test]
    fn the_parent_reads_as_name_and_pid_or_the_pid_alone() {
        let mut process = ProcessRow {
            parent_pid: Some(47_120),
            ..ProcessRow::default()
        };
        assert_eq!(
            parent_value(&process, Some("zsh")).as_deref(),
            Some("zsh (47120)")
        );
        assert_eq!(parent_value(&process, None).as_deref(), Some("47120"));
        process.parent_pid = None;
        assert_eq!(parent_value(&process, Some("zsh")), None);
    }

    #[test]
    fn pause_joins_the_tiles_only_with_the_capability() {
        assert_eq!(offered(false), BASIC_SIGNALS.to_vec());
        assert_eq!(offered(true).last(), Some(&ProcessSignal::Stop));
    }
}
