//! The process sheet's body: identity and state, the command line, the numbers, the process's
//! cpu graph and its signals. Page-agnostic: a row and a cpu handle in, `Rc` callbacks out.

use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::{
    ButtonStyle, CrossAxisAlignment, EdgeInsets, GestureDetector, Padding, SizedBox, View, button,
    column, container, divider, icon, icons, row, semantics, text,
};
use frust_charts::{PlotStyle, Series, SeriesStyle, Tone, YDomain, time_series};
use frust_glyph::{BadgeVariant, avatar, badge};

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSignal, ProcessState};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::card::key_value;
use super::process_row::process_memory;

pub const SIGNAL_HINT: &str = "SIGTERM asks the process to exit \u{b7} SIGKILL ends it now";
pub const OTHER_SIGNALS: &str = "other signals";
pub const READ_ONLY_BADGE: &str = "read-only";
pub const READ_ONLY_NOTE: &str = "This token can watch but cannot signal processes.";
pub const EXITED: &str = "exited";
pub const PROCESS_CHART_TITLE: &str = "cpu \u{b7} last 60s";
pub const PROCESS_CHART_LABEL: &str = "process cpu";
pub const SIGNALS: [ProcessSignal; 2] = [ProcessSignal::Term, ProcessSignal::Kill];
pub const OTHER_SIGNAL_SET: [ProcessSignal; 2] = [ProcessSignal::Int, ProcessSignal::Hup];

const TILE: f64 = 40.0;
const COMMAND_PAD: f64 = spacing::MD;
const COMMAND_RADIUS: f64 = 6.0;
const CHART_HEIGHT: f32 = 44.0;
const CHART_GRID: [f32; 2] = [0.0, 1.0];
const LINK_CHEVRON: f64 = 14.0;
const SEPARATOR: &str = " \u{b7} ";

/// `row` is the latest listing of the opened process, or the opened row once it has left the list.
pub struct ProcessSheet<'a> {
    pub row: &'a ProcessRow,
    pub parent: Option<&'a str>,
    pub exited: bool,
    pub now_ms: i64,
    pub utc_offset_s: i64,
    pub cpu: &'a Series,
    pub read_only: bool,
    pub busy: bool,
    pub others: bool,
}

pub struct SheetTaps {
    pub on_signal: Rc<dyn Fn(ProcessSignal)>,
    pub on_others: Rc<dyn Fn()>,
}

pub fn signal_name(signal: ProcessSignal) -> &'static str {
    match signal {
        ProcessSignal::Term => "SIGTERM",
        ProcessSignal::Kill => "SIGKILL",
        ProcessSignal::Int => "SIGINT",
        ProcessSignal::Hup => "SIGHUP",
        ProcessSignal::Stop => "SIGSTOP",
        ProcessSignal::Cont => "SIGCONT",
        ProcessSignal::Quit => "SIGQUIT",
        ProcessSignal::Usr1 => "SIGUSR1",
        ProcessSignal::Usr2 => "SIGUSR2",
    }
}

pub fn signal_label(signal: ProcessSignal) -> &'static str {
    match signal {
        ProcessSignal::Term => "Terminate",
        ProcessSignal::Kill => "Kill",
        ProcessSignal::Int => "Interrupt",
        ProcessSignal::Hup => "Hang up",
        ProcessSignal::Stop => "Pause",
        ProcessSignal::Cont => "Resume",
        ProcessSignal::Quit => "Quit",
        ProcessSignal::Usr1 => "User signal 1",
        ProcessSignal::Usr2 => "User signal 2",
    }
}

pub fn confirm_title(signal: ProcessSignal, name: &str) -> String {
    format!("{} {name}?", signal_label(signal))
}

pub fn confirm_body(signal: ProcessSignal, pid: u32, host: &str, server_version: &str) -> String {
    let server = if server_version.is_empty() {
        host.to_string()
    } else {
        format!("{host} (muxrd {server_version})")
    };
    let name = signal_name(signal);
    match signal {
        ProcessSignal::Term => format!(
            "{name} asks pid {pid} on {server} to exit. The process can save its work first."
        ),
        ProcessSignal::Kill => format!(
            "{name} ends pid {pid} on {server} immediately. The process gets no chance to save its work."
        ),
        ProcessSignal::Int => {
            format!("{name} interrupts pid {pid} on {server}, as Ctrl-C would.")
        }
        ProcessSignal::Hup => format!(
            "{name} tells pid {pid} on {server} that its terminal hung up; many daemons reload on it."
        ),
        ProcessSignal::Stop => format!("{name} pauses pid {pid} on {server} until it is resumed."),
        ProcessSignal::Cont => format!("{name} resumes pid {pid} on {server} after a pause."),
        ProcessSignal::Quit => {
            format!("{name} asks pid {pid} on {server} to quit and dump core, as Ctrl-\\ would.")
        }
        ProcessSignal::Usr1 | ProcessSignal::Usr2 => format!(
            "{name} sends pid {pid} on {server} a signal whose meaning the program defines."
        ),
    }
}

pub fn sent_toast(signal: ProcessSignal, name: &str) -> String {
    format!("Sent {} to {name}", signal_name(signal))
}

/// `pid N · parent <name> (<pid>)`, the parent's name only when the snapshot lists it.
pub fn parent_line(row: &ProcessRow, parent: Option<&str>) -> String {
    let pid = format!("pid {}", row.pid);
    match (row.parent_pid, parent) {
        (Some(ppid), Some(name)) => format!("{pid}{SEPARATOR}parent {name} ({ppid})"),
        (Some(ppid), None) => format!("{pid}{SEPARATOR}parent {ppid}"),
        (None, _) => pid,
    }
}

pub fn state_badge(state: ProcessState) -> (&'static str, BadgeVariant) {
    match state {
        ProcessState::Running => ("running", BadgeVariant::Success),
        ProcessState::Sleeping => ("sleeping", BadgeVariant::Neutral),
        ProcessState::DiskWait => ("disk wait", BadgeVariant::Warning),
        ProcessState::Zombie => ("zombie", BadgeVariant::Error),
        ProcessState::Stopped => ("stopped", BadgeVariant::Warning),
        ProcessState::Idle => ("idle", BadgeVariant::Neutral),
        ProcessState::Dead => ("dead", BadgeVariant::Error),
        ProcessState::Unknown => ("unknown", BadgeVariant::Neutral),
    }
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_string(), |c| c.to_uppercase().to_string())
}

pub fn process_sheet<S: 'static>(
    data: &ProcessSheet<'_>,
    taps: &SheetTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let tone = Tone::load(colors.success, colors.warning, colors.error);
    let mut body = column()
        .child(identity(data, colors))
        .gap(spacing::LG)
        .cross_axis(CrossAxisAlignment::Stretch);
    if !data.row.command.is_empty() {
        body = body.child(command_box(&data.row.command, colors));
    }
    body = if data.exited {
        body.child(small(EXITED, colors.fg_dim))
    } else {
        body.child(cells(data, &tone, colors))
    };
    body.child(cpu_chart(data, &tone, colors))
        .child(divider(colors.rule))
        .child(actions(data, taps, colors))
}

fn small<S: 'static>(line: &str, ink: frust::Color) -> impl View<S> + use<S> {
    text(line.to_string()).style(inked(&active_theme().type_scale.body_small, ink))
}

fn identity<S: 'static>(data: &ProcessSheet<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let tile = avatar(initial(&data.row.name))
        .size(TILE)
        .background(colors.base)
        .foreground(colors.amber)
        .border_color(colors.base)
        .decorative();
    let names = column()
        .child(
            text(data.row.name.clone())
                .style(inked(&theme.type_scale.title_small_emphasized, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(small(&parent_line(data.row, data.parent), colors.fg_dim))
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Stretch);
    let (state, variant) = if data.exited {
        (EXITED, BadgeVariant::Neutral)
    } else {
        state_badge(data.row.state)
    };
    row()
        .child(tile)
        .flex(1, names)
        .child(badge(state, variant))
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Center)
}

fn command_box<S: 'static>(command: &str, colors: &Palette) -> impl View<S> + use<S> {
    container(Padding(
        EdgeInsets::all(COMMAND_PAD),
        small(command, colors.fg_dim),
    ))
    .fill(colors.base)
    .border(colors.rule, HAIRLINE)
    .radius(COMMAND_RADIUS)
}

fn cells<S: 'static>(
    data: &ProcessSheet<'_>,
    tone: &Tone,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let value = |line: String, ink| text(line).style(inked(&theme.type_scale.label_large, ink));
    let process = data.row;
    let cpu = process.cpu_percent;
    let threads = process
        .threads
        .map_or_else(|| NO_READING.to_string(), |n| n.to_string());
    let user = if process.user.is_empty() {
        NO_READING.to_string()
    } else {
        process.user.clone()
    };
    let numbers = row()
        .flex(
            1,
            key_value(
                "cpu",
                value(format!("{cpu:.1}%"), tone.color_at(cpu)),
                colors,
            ),
        )
        .flex(
            1,
            key_value("memory", value(process_memory(process), colors.fg), colors),
        )
        .flex(1, key_value("threads", value(threads, colors.fg), colors))
        .flex(1, key_value("user", value(user, colors.fg), colors))
        .cross_axis(CrossAxisAlignment::Start);
    let started = format::started(process.start_unix_s, data.now_ms, data.utc_offset_s);
    let times = row()
        .flex(2, key_value("started", value(started, colors.fg), colors))
        .flex(
            1,
            key_value(
                "cpu time",
                value(format::cpu_time(process.cpu_time_ms), colors.fg),
                colors,
            ),
        )
        .flex(1, SizedBox::<S>(None, Some(0.0)))
        .cross_axis(CrossAxisAlignment::Start);
    column()
        .child(numbers)
        .child(times)
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn cpu_chart<S: 'static>(
    data: &ProcessSheet<'_>,
    tone: &Tone,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let cpu = data.row.cpu_percent;
    let spoken = if data.exited {
        EXITED.to_string()
    } else {
        format!("{} percent", format::whole_percent(cpu))
    };
    let chart = time_series::<S>()
        .series(data.cpu.clone(), SeriesStyle::color(tone.color_at(cpu)))
        .domain(YDomain::percent())
        .style(PlotStyle::Area)
        .grid(CHART_GRID.to_vec())
        .grid_color(colors.rule)
        .height(CHART_HEIGHT)
        .semantics(PROCESS_CHART_LABEL)
        .semantic_value(spoken);
    column()
        .child(
            text(PROCESS_CHART_TITLE.to_uppercase())
                .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        )
        .child(chart)
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Stretch)
}

pub(super) fn signal_button<S: 'static>(
    signal: ProcessSignal,
    style: ButtonStyle,
    disabled: bool,
    on_signal: &Rc<dyn Fn(ProcessSignal)>,
) -> impl View<S> + use<S> {
    let on_signal = Rc::clone(on_signal);
    button(signal_label(signal), move |_: &mut S| {
        if !disabled {
            on_signal(signal);
        }
    })
    .style(style)
    .disabled(disabled)
}

fn signal_pair<S: 'static>(
    pair: [ProcessSignal; 2],
    style: ButtonStyle,
    disabled: bool,
    taps: &SheetTaps,
) -> impl View<S> + use<S> {
    row()
        .flex(1, signal_button(pair[0], style, disabled, &taps.on_signal))
        .flex(1, signal_button(pair[1], style, disabled, &taps.on_signal))
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Center)
}

fn actions<S: 'static>(
    data: &ProcessSheet<'_>,
    taps: &SheetTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    if data.read_only {
        return frust::Either::Left(
            row()
                .child(badge(READ_ONLY_BADGE, BadgeVariant::Info))
                .flex(1, small(READ_ONLY_NOTE, colors.fg_dim))
                .gap(spacing::BASE)
                .cross_axis(CrossAxisAlignment::Center),
        );
    }
    let disabled = data.exited || data.busy;
    let mut block = column()
        .child(signal_pair(SIGNALS, ButtonStyle::Danger, disabled, taps))
        .child(small(SIGNAL_HINT, colors.fg_faintest))
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch);
    block = if data.others {
        block.child(signal_pair(
            OTHER_SIGNAL_SET,
            ButtonStyle::Secondary,
            disabled,
            taps,
        ))
    } else {
        block.child(row().child(others_link(taps, colors)))
    };
    frust::Either::Right(block)
}

fn others_link<S: 'static>(taps: &SheetTaps, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let on_others = Rc::clone(&taps.on_others);
    semantics(
        GestureDetector(
            row()
                .child(
                    text(OTHER_SIGNALS.to_string())
                        .style(inked(&theme.type_scale.label_large, colors.amber)),
                )
                .child(
                    icon(icons::CHEVRON_RIGHT)
                        .size(LINK_CHEVRON)
                        .color(colors.amber),
                )
                .gap(spacing::MICRO)
                .cross_axis(CrossAxisAlignment::Center),
        )
        .on_tap(move |_: &mut S| on_others()),
    )
    .label(OTHER_SIGNALS)
    .button()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_confirmation_names_the_signal_the_pid_and_the_server() {
        let body = confirm_body(ProcessSignal::Kill, 48_213, "devbox.lan", "0.7.1");
        assert!(body.starts_with("SIGKILL ends pid 48213 on devbox.lan (muxrd 0.7.1)"));
        assert_eq!(
            confirm_body(ProcessSignal::Int, 7, "devbox.lan", ""),
            "SIGINT interrupts pid 7 on devbox.lan, as Ctrl-C would."
        );
        assert_eq!(
            confirm_title(ProcessSignal::Term, "cargo"),
            "Terminate cargo?"
        );
        assert_eq!(confirm_title(ProcessSignal::Hup, "nginx"), "Hang up nginx?");
        assert_eq!(
            sent_toast(ProcessSignal::Kill, "cargo"),
            "Sent SIGKILL to cargo"
        );
    }

    #[test]
    fn the_parent_line_names_the_parent_only_when_listed() {
        let mut process = ProcessRow {
            pid: 48_213,
            parent_pid: Some(47_120),
            ..ProcessRow::default()
        };
        assert_eq!(
            parent_line(&process, Some("zsh")),
            "pid 48213 \u{b7} parent zsh (47120)"
        );
        assert_eq!(parent_line(&process, None), "pid 48213 \u{b7} parent 47120");
        process.parent_pid = None;
        assert_eq!(parent_line(&process, Some("zsh")), "pid 48213");
        assert_eq!(initial("cargo"), "C");
        assert_eq!(initial("[kworker]"), "K");
        assert_eq!(initial(""), "?");
    }
}
