//! The process sheet's body, and the pieces it shares with the docked inspector: the name and state,
//! the command line, the facts and the signal controls. Page-agnostic: a row in, `Rc` callbacks out.

use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::{
    Align, Alignment, AnyView, Color, ConstrainedBox, CrossAxisAlignment, EdgeInsets,
    GestureDetector, Padding, SizedBox, View, any, column, container, icon, icons, row, semantics,
    text,
};
use frust_charts::{PlotStyle, Series, SeriesStyle, Tone, YDomain, time_series};
use frust_glyph::{BadgeVariant, badge};

use crate::features::monitor::domain::entities::{ProcessRow, ProcessSignal, ProcessState};
use crate::features::monitor::presentation::format::{self, NO_READING};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::process_row::process_memory;

pub const OTHER_SIGNALS: &str = "Other signals: interrupt, hang up, pause";
/// The row's words on a server that cannot pause.
pub const OTHER_SIGNALS_BASIC: &str = "Other signals: interrupt, hang up";
pub const READ_ONLY_NOTE: &str = "This token can watch but cannot signal processes.";
pub const EXITED: &str = "exited";
pub const PROCESS_CHART_TITLE: &str = "cpu \u{b7} last 60s";
pub const PROCESS_CHART_LABEL: &str = "process cpu";
/// The two signals with a button of their own.
pub const SIGNALS: [ProcessSignal; 2] = [ProcessSignal::Term, ProcessSignal::Kill];
/// Behind the other-signals row on every server.
pub const OTHER_SIGNAL_SET: [ProcessSignal; 2] = [ProcessSignal::Int, ProcessSignal::Hup];
/// Added behind it by the `signals-extended` capability.
pub const EXTENDED_SIGNAL_SET: [ProcessSignal; 5] = [
    ProcessSignal::Stop,
    ProcessSignal::Cont,
    ProcessSignal::Quit,
    ProcessSignal::Usr1,
    ProcessSignal::Usr2,
];

const COMMAND_PAD: f64 = spacing::MD;
const COMMAND_RADIUS: f64 = 6.0;
const CHART_HEIGHT: f32 = 44.0;
const CHART_GRID: [f32; 2] = [0.0, 1.0];
const NAME_WIDTH: f64 = 220.0;
const KEY_WIDTH: f64 = 86.0;
const BUTTON_HEIGHT: f64 = 48.0;
const LIST_HEIGHT: f64 = 44.0;
const BUTTON_RADIUS: f64 = 9.0;
const BUTTON_PAD_X: f64 = spacing::MD;
const BUTTON_PAD_Y: f64 = 7.0;
const LINK_CHEVRON: f64 = 14.0;
const SEPARATOR: &str = " \u{b7} ";

/// `row` is the latest listing of the opened process, or the opened row once it has left the list.
pub struct ProcessSheet<'a> {
    pub row: &'a ProcessRow,
    pub parent: Option<&'a str>,
    pub exited: bool,
    pub utc_offset_s: i64,
    pub cpu: &'a Series,
    pub read_only: bool,
    pub extended: bool,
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

/// The signals behind the other-signals row, by what the server delivers.
pub fn other_signals(extended: bool) -> Vec<ProcessSignal> {
    let mut signals = OTHER_SIGNAL_SET.to_vec();
    if extended {
        signals.extend(EXTENDED_SIGNAL_SET);
    }
    signals
}

pub fn others_label(extended: bool) -> &'static str {
    if extended {
        OTHER_SIGNALS
    } else {
        OTHER_SIGNALS_BASIC
    }
}

/// `N · T threads`, the threads only when reported.
pub fn pid_value(row: &ProcessRow) -> String {
    match row.threads {
        Some(threads) => format!("{}{SEPARATOR}{threads} threads", row.pid),
        None => row.pid.to_string(),
    }
}

/// `name (pid)` when the listing has the parent, else the pid alone.
pub fn parent_value(row: &ProcessRow, parent: Option<&str>) -> Option<String> {
    let ppid = row.parent_pid?;
    Some(match parent {
        Some(name) => format!("{name} ({ppid})"),
        None => ppid.to_string(),
    })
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

pub fn process_sheet<S: 'static>(
    data: &ProcessSheet<'_>,
    taps: &SheetTaps,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let mut body = column()
        .child(title_line::<S>(data.row, data.exited, colors))
        .gap(spacing::LG)
        .cross_axis(CrossAxisAlignment::Stretch);
    if !data.row.command.is_empty() {
        body = body.child(command_box::<S>(&data.row.command, colors.fg_dim, colors));
    }
    body.child(facts::<S>(
        data.row,
        data.parent,
        data.exited,
        data.utc_offset_s,
        colors,
    ))
    .child(cpu_chart(data, colors))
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
}

fn small<S: 'static>(line: &str, ink: Color) -> impl View<S> + use<S> {
    text(line.to_string()).style(inked(&active_theme().type_scale.body_small, ink))
}

/// The process's name with its state badge beside it.
pub(super) fn title_line<S: 'static>(
    process: &ProcessRow,
    exited: bool,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let (state, variant) = if exited {
        (EXITED, BadgeVariant::Neutral)
    } else {
        state_badge(process.state)
    };
    let name = text(process.name.clone())
        .style(inked(
            &active_theme().type_scale.title_small_emphasized,
            colors.fg,
        ))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    row()
        .child(ConstrainedBox().max_width(NAME_WIDTH).child(name))
        .child(badge(state, variant))
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Center)
}

/// The command line on the void surface.
pub(super) fn command_box<S: 'static>(
    line: &str,
    ink: Color,
    colors: &Palette,
) -> impl View<S> + use<S> {
    container(Padding(EdgeInsets::all(COMMAND_PAD), small(line, ink)))
        .fill(colors.base)
        .border(colors.rule, HAIRLINE)
        .radius(COMMAND_RADIUS)
}

fn fact<S: 'static>(key: &str, value: String, colors: &Palette) -> impl View<S> + use<S> {
    let shown = text(value)
        .style(inked(&active_theme().type_scale.body_small, colors.fg))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    row()
        .child(SizedBox::<S>(Some(KEY_WIDTH), None).child(small(key, colors.fg_dim)))
        .flex(1, shown)
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center)
}

/// The fact rows; a process that has left the list keeps only what cannot change.
pub(super) fn facts<S: 'static>(
    process: &ProcessRow,
    parent: Option<&str>,
    exited: bool,
    utc_offset_s: i64,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let mut body = column()
        .child(fact::<S>("pid", pid_value(process), colors))
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Stretch);
    if let Some(parent) = parent_value(process, parent) {
        body = body.child(fact("parent", parent, colors));
    }
    let user = if process.user.is_empty() {
        NO_READING.to_string()
    } else {
        process.user.clone()
    };
    body = body.child(fact("user", user, colors));
    if !exited {
        let started = format!(
            "{}{SEPARATOR}cpu time {}",
            format::clock(process.start_unix_s, utc_offset_s),
            format::cpu_time(process.cpu_time_ms)
        );
        let load = format!(
            "{:.1}%{SEPARATOR}{}",
            process.cpu_percent,
            process_memory(process)
        );
        body = body.child(fact("started", started, colors)).child(fact(
            "cpu \u{b7} mem",
            load,
            colors,
        ));
    }
    body
}

fn cpu_chart<S: 'static>(data: &ProcessSheet<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let tone = Tone::load(colors.success, colors.warning, colors.error);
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

/// How a [`face_button`] is drawn.
pub(super) struct Face {
    pub ink: Color,
    pub disabled: bool,
    /// The height of a button that fills its flex share; `None` hugs the label.
    pub height: Option<f64>,
}

/// A secondary button drawn here because `frust::button` paints its label in the system family and
/// takes no label style or ink.
pub(super) fn face_button<S: 'static>(
    label: &str,
    face: Face,
    on_tap: impl Fn(&mut S) + 'static,
    colors: &Palette,
) -> AnyView<S> {
    let ink = if face.disabled {
        colors.fg_faintest
    } else {
        face.ink
    };
    let words = text(label.to_string()).style(inked(&active_theme().type_scale.label_large, ink));
    let content: AnyView<S> = match face.height {
        Some(_) => any(Align(Alignment::CENTER, words)),
        None => any(Padding(
            EdgeInsets::symmetric(BUTTON_PAD_X, BUTTON_PAD_Y),
            words,
        )),
    };
    let boxed = container(content)
        .fill(colors.raised)
        .border(colors.outline, HAIRLINE)
        .radius(BUTTON_RADIUS);
    let disabled = face.disabled;
    let target = GestureDetector(SizedBox::<S>(None, face.height).child(boxed)).on_tap(
        move |state: &mut S| {
            if !disabled {
                on_tap(state);
            }
        },
    );
    any(semantics(target)
        .label(label.to_string())
        .button()
        .merged(true)
        .disabled(disabled))
}

/// One signal's button, `Kill` in the error colour; `height` as in [`Face::height`].
pub(super) fn signal_button<S: 'static>(
    signal: ProcessSignal,
    disabled: bool,
    height: Option<f64>,
    on_signal: &Rc<dyn Fn(ProcessSignal)>,
    colors: &Palette,
) -> AnyView<S> {
    let on_signal = Rc::clone(on_signal);
    let ink = if signal == ProcessSignal::Kill {
        colors.error
    } else {
        colors.fg
    };
    face_button(
        signal_label(signal),
        Face {
            ink,
            disabled,
            height,
        },
        move |_: &mut S| on_signal(signal),
        colors,
    )
}

/// What the signal controls show.
pub(super) struct SignalControls {
    pub read_only: bool,
    pub disabled: bool,
    pub extended: bool,
    /// The other signals are listed in place of their row.
    pub others: bool,
}

/// `Terminate` and `Kill` over the row that opens the rest; a read-only token gets the note alone.
pub(super) fn signal_controls<S: 'static>(
    data: &SignalControls,
    on_signal: &Rc<dyn Fn(ProcessSignal)>,
    on_others: &Rc<dyn Fn()>,
    colors: &Palette,
) -> AnyView<S> {
    if data.read_only {
        return any(small::<S>(READ_ONLY_NOTE, colors.cyan));
    }
    let [term, kill] = SIGNALS.map(|signal| {
        signal_button::<S>(
            signal,
            data.disabled,
            Some(BUTTON_HEIGHT),
            on_signal,
            colors,
        )
    });
    let pair = row()
        .flex(1, term)
        .flex(1, kill)
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Center);
    let mut block = column()
        .child(pair)
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Stretch);
    if data.others {
        for signal in other_signals(data.extended) {
            let button =
                signal_button::<S>(signal, data.disabled, Some(LIST_HEIGHT), on_signal, colors);
            block = block.child(row().flex(1, button));
        }
    } else {
        block = block.child(others_row::<S>(
            others_label(data.extended),
            on_others,
            colors,
        ));
    }
    any(block)
}

fn others_row<S: 'static>(
    label: &'static str,
    on_others: &Rc<dyn Fn()>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let on_others = Rc::clone(on_others);
    let face = row()
        .flex(1, small::<S>(label, colors.fg_dim))
        .child(
            icon(icons::CHEVRON_RIGHT)
                .size(LINK_CHEVRON)
                .color(colors.fg_dim),
        )
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);
    semantics(
        GestureDetector(SizedBox::<S>(None, Some(LIST_HEIGHT)).child(face))
            .on_tap(move |_: &mut S| on_others()),
    )
    .label(label)
    .button()
    .merged(true)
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
    fn the_pid_reads_with_its_threads_when_known() {
        let mut process = ProcessRow {
            pid: 48_213,
            threads: Some(17),
            ..ProcessRow::default()
        };
        assert_eq!(pid_value(&process), "48213 \u{b7} 17 threads");
        process.threads = None;
        assert_eq!(pid_value(&process), "48213");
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
    fn every_signal_is_offered_once_and_the_extended_ones_need_the_capability() {
        assert_eq!(other_signals(false), OTHER_SIGNAL_SET.to_vec());
        let mut all = SIGNALS.to_vec();
        all.extend(other_signals(true));
        assert_eq!(all.len(), 9);
        for (index, signal) in all.iter().enumerate() {
            assert!(!all[index + 1..].contains(signal), "{signal:?}");
        }
    }
}
