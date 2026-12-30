//! The phone home's tile strip, under the bar: one tile per server-wide page.
//! Agents is left out on a server without any; Monitor always stands.

use frust::authoring::Color;
use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    Align, Alignment, Axis, CrossAxisAlignment, EdgeInsets, FlexView, GestureDetector, IconElement,
    IconShape, Padding, SizedBox, StrokedIconSource, View, any, colored_box, column, container,
    flexible, icon, inflexible, rich_text, row, safe_area, semantics, span, stack, text,
};

use crate::agents::{AgentStatus, AgentSummary};
use crate::features::monitor::di::{LoadTone, VitalsSummary, load_tone, whole_percent};
use crate::features::sessions::domain::entities::Session;
use crate::ui::agent_marks::{DOT, status_glyph, status_tone};
use crate::ui::paint::{HAIRLINE, RADIUS_FULL};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::super::pages::{self, SessionsState};
use super::home_list::clamped;

const MARGIN: EdgeInsets = EdgeInsets {
    left: spacing::BASE,
    top: spacing::MICRO,
    right: spacing::BASE,
    bottom: spacing::SM,
};
const TILE_HEIGHT: f64 = 56.0;
const TILE_RADIUS: f64 = 12.0;
const ALERT_BORDER_ALPHA: f32 = 0.35;
const NAME_SIZE: f32 = 13.0;
const STATE_SIZE: f32 = 11.0;
const LINE_GAP: f64 = 3.0;
const MARK_SIZE: f64 = 18.0;
/// The surface ring that parts the alert dot from the mark.
const DOT_RING: f64 = 2.0;
/// How far the ringed dot reaches past the mark's corner; the tile's padding and gap give it back.
const DOT_REACH: f64 = 3.0 + DOT_RING;
const MARK_SLOT: f64 = MARK_SIZE + 2.0 * DOT_REACH;

const AGENTS: &str = "Agents";
const MONITOR: &str = "Monitor";
/// The state line without a summary, as on the server sheet's Monitor row.
const PRO_TAG: &str = "Pro";
const WAITING_GLYPH: &str = "\u{25c6}";
const DIVIDER: &str = " \u{b7} ";

const ROBOT: StrokedIconSource = StrokedIconSource {
    elements: &[
        IconElement::stroke(IconShape::Rect {
            x: 5.0,
            y: 8.0,
            w: 14.0,
            h: 11.0,
            rx: 3.0,
        }),
        IconElement::stroke(IconShape::Path("M 12 8 V 4")),
        IconElement::stroke(IconShape::Path("M 9.5 13 V 14.5")),
        IconElement::stroke(IconShape::Path("M 14.5 13 V 14.5")),
    ],
    design: 24.0,
    stroke_width: 1.8,
};

const PULSE: StrokedIconSource = StrokedIconSource {
    elements: &[IconElement::stroke(IconShape::Path(
        "M 3 12 H 7 L 10 4 L 14 20 L 17 12 H 21",
    ))],
    design: 24.0,
    stroke_width: 1.8,
};

struct Tile {
    mark: StrokedIconSource,
    name: &'static str,
    state: StateLine,
    /// Tones the border and the dot, and makes the state's toned part bold.
    alert: Option<Color>,
    label: String,
    on_tap: fn(&mut SessionsState),
}

enum StateLine {
    /// A toned start and a muted rest, cut at the end when long.
    Summary {
        lead: Option<(String, Color)>,
        rest: String,
    },
    /// A critical reading, always whole; only the mount before it is cut.
    Reading {
        mount: Option<String>,
        reading: String,
    },
}

/// The band between the bar and the notice. `vitals` is the shown server's summary, `None` unless
/// the Pro monitor is usable.
pub(in crate::features::sessions::presentation) fn home_tiles(
    sessions: &[Session],
    vitals: Option<&VitalsSummary>,
    wide: bool,
    colors: &Palette,
) -> impl View<SessionsState> + use<> {
    let tiles = agents_tile(&server_agents(sessions), colors)
        .into_iter()
        .chain([monitor_tile(vitals, colors)])
        .map(|tile| flexible(1, tile_view(tile, colors)))
        .collect();
    let strip = FlexView::new(Axis::Horizontal, tiles).gap(spacing::SM);
    clamped(
        safe_area(Padding(MARGIN, strip)).top(false).bottom(false),
        wide,
    )
}

/// The counts of every live session, from the summaries the rows show.
fn server_agents(sessions: &[Session]) -> AgentSummary {
    let mut sum = AgentSummary::default();
    let live = sessions.iter().filter(|session| session.status.is_live());
    for agents in live.filter_map(|session| session.agents.as_ref()) {
        sum.total += agents.total;
        sum.blocked += agents.blocked;
        sum.done += agents.done;
        sum.working += agents.working;
        sum.idle += agents.idle;
        sum.unknown += agents.unknown;
    }
    sum
}

fn agents_tile(agents: &AgentSummary, colors: &Palette) -> Option<Tile> {
    if agents.is_empty() {
        return None;
    }
    let counted = |status: AgentStatus, count: u32| format!("{count} {}", status.label());
    let working_glyph = status_glyph(AgentStatus::Working);
    let (lead, rest, alert) = if agents.has_blocked() {
        let tone = status_tone(colors, AgentStatus::Blocked);
        let waiting = counted(AgentStatus::Blocked, agents.blocked);
        let rest = match agents.working {
            0 => String::new(),
            working => format!("{DIVIDER}{working_glyph} {working}"),
        };
        let lead = (format!("{WAITING_GLYPH} {waiting}"), tone);
        (Some(lead), rest, Some(tone))
    } else if agents.working > 0 {
        let tone = status_tone(colors, AgentStatus::Working);
        let working = counted(AgentStatus::Working, agents.working);
        let lead = (format!("{working_glyph} {working}"), tone);
        (Some(lead), format!("{DIVIDER}{}", agents.total), None)
    } else {
        (None, agents_parts(agents).join(DIVIDER), None)
    };
    Some(Tile {
        mark: ROBOT,
        name: AGENTS,
        state: StateLine::Summary { lead, rest },
        alert,
        label: agents_label(agents),
        on_tap: pages::open_all_agents,
    })
}

/// While agents wait it names them and the working ones, as the tile does; else every state.
fn agents_parts(agents: &AgentSummary) -> Vec<String> {
    let calm = !agents.has_blocked();
    [
        (AgentStatus::Blocked, agents.blocked, true),
        (AgentStatus::Working, agents.working, true),
        (AgentStatus::Done, agents.done, calm),
        (AgentStatus::Idle, agents.idle, calm),
        (AgentStatus::Unknown, agents.unknown, calm),
    ]
    .into_iter()
    .filter(|&(_, count, told)| told && count > 0)
    .map(|(status, count, _)| format!("{count} {}", status.label()))
    .collect()
}

fn agents_label(agents: &AgentSummary) -> String {
    let parts = agents_parts(agents).join(", ");
    format!("{AGENTS}: {parts}. Show all agents")
}

fn monitor_tile(vitals: Option<&VitalsSummary>, colors: &Palette) -> Tile {
    let strain = vitals.and_then(strain);
    let alert = strain.as_ref().map(|_| colors.error);
    let (state, said) = match (strain, vitals) {
        (Some(strain), _) => {
            let state = StateLine::Reading {
                mount: strain.mount,
                reading: strain.reading,
            };
            (state, strain.text)
        }
        (None, Some(summary)) => {
            let cpu = whole_percent(summary.cpu_percent);
            let memory = whole_percent(summary.memory_used_fraction * 100.0);
            let rest = format!("cpu {cpu}%{DIVIDER}mem {memory}%");
            let said = format!("cpu {cpu} percent, memory {memory} percent");
            (StateLine::Summary { lead: None, rest }, said)
        }
        (None, None) => {
            let rest = PRO_TAG.to_string();
            (StateLine::Summary { lead: None, rest }, PRO_TAG.to_string())
        }
    };
    Tile {
        mark: PULSE,
        name: MONITOR,
        state,
        alert,
        label: format!("{MONITOR}: {said}"),
        on_tap: pages::open_monitor,
    }
}

/// A critical reading: `text` as it is spoken, `mount` and `reading` as the tile draws it.
struct Strain {
    text: String,
    mount: Option<String>,
    reading: String,
}

/// The fullest volume, then memory, then cpu: the first one the monitor calls critical.
fn strain(summary: &VitalsSummary) -> Option<Strain> {
    let critical = |percent: f32| load_tone(percent) == LoadTone::Critical;
    let disk = summary
        .fullest_disk
        .as_ref()
        .map(|disk| (&disk.mount, disk.used_fraction * 100.0))
        .filter(|(_, percent)| critical(*percent));
    if let Some((mount, percent)) = disk {
        let reading = format!("{}% full", whole_percent(percent));
        return Some(Strain {
            text: format!("{mount} is {reading}"),
            mount: Some(mount.clone()),
            reading,
        });
    }
    let whole = |text: String, reading: String| Strain {
        text,
        mount: None,
        reading,
    };
    let memory = summary.memory_used_fraction * 100.0;
    if critical(memory) {
        let used = format!("{}% used", whole_percent(memory));
        return Some(whole(format!("Memory is {used}"), format!("Memory {used}")));
    }
    let cpu = summary.cpu_percent;
    critical(cpu).then(|| {
        let percent = whole_percent(cpu);
        whole(format!("CPU is at {percent}%"), format!("CPU {percent}%"))
    })
}

fn tile_view(tile: Tile, colors: &Palette) -> impl View<SessionsState> + use<> {
    let theme = active_theme();
    let name = text(tile.name)
        .style(inked(&theme.type_scale.label_small, colors.fg).with_size(NAME_SIZE))
        .weight(FontWeight::MEDIUM)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let piece = |content: String, ink: Color, weight: FontWeight| {
        span(content)
            .family(theme.type_scale.label_small.family.clone())
            .size(STATE_SIZE)
            .weight(weight)
            .color(ink)
    };
    let cut = |line| {
        rich_text(line)
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis)
    };
    let state = match tile.state {
        StateLine::Summary { lead, rest } => {
            let weight = match tile.alert {
                Some(_) => FontWeight::BOLD,
                None => FontWeight::REGULAR,
            };
            let lead = lead.map(|(lead, tone)| piece(lead, tone, weight));
            let rest = piece(rest, colors.fg_muted, FontWeight::REGULAR);
            any(cut(lead.into_iter().chain([rest]).collect::<Vec<_>>()))
        }
        StateLine::Reading { mount, reading } => {
            let toned = |content| piece(content, colors.error, FontWeight::BOLD);
            let mount = mount.map(|mount| flexible(1, cut(vec![toned(mount)])).loose());
            let reading = inflexible(rich_text([toned(reading)]).max_lines(1));
            let pieces = mount.into_iter().chain([reading]).collect();
            any(FlexView::new(Axis::Horizontal, pieces).gap(spacing::XS))
        }
    };
    let lines = column()
        .child(name)
        .child(state)
        .gap(LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    let content = row()
        .child(mark_view(tile.mark, tile.alert, colors))
        .flex(1, lines)
        .gap(spacing::MD - DOT_REACH)
        .cross_axis(CrossAxisAlignment::Center);
    let border = tile
        .alert
        .map_or(colors.hairline, |tone| tone.with_alpha(ALERT_BORDER_ALPHA));
    let face = container(
        SizedBox::<SessionsState>(None, Some(TILE_HEIGHT)).child(Padding(
            EdgeInsets {
                left: spacing::BASE - DOT_REACH,
                top: 0.0,
                right: spacing::BASE,
                bottom: 0.0,
            },
            content,
        )),
    )
    .fill(colors.surface)
    .border(border, HAIRLINE)
    .radius(TILE_RADIUS);
    semantics(GestureDetector(face).on_tap(tile.on_tap))
        .button()
        .label(tile.label)
}

/// The mark in a slot of one size, so an alert moves nothing.
fn mark_view(
    mark: StrokedIconSource,
    alert: Option<Color>,
    colors: &Palette,
) -> impl View<SessionsState> + use<> {
    let mark = icon(mark).size(MARK_SIZE).color(colors.fg_muted);
    let dot = alert.map(|tone| {
        let dot = colored_box::<SessionsState>()
            .size(DOT, DOT)
            .radius(RADIUS_FULL)
            .fill(tone);
        let ringed = container(Padding(EdgeInsets::all(DOT_RING), dot))
            .fill(colors.surface)
            .radius(RADIUS_FULL);
        Align(Alignment::TOP_RIGHT, ringed)
    });
    SizedBox::<SessionsState>(Some(MARK_SLOT), Some(MARK_SLOT)).child(
        stack()
            .child(Align(Alignment::CENTER, mark))
            .when_some(dot, |slot, dot| slot.child(dot)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::monitor::di::DiskFill;

    fn agents(blocked: u32, done: u32, working: u32, idle: u32) -> AgentSummary {
        AgentSummary {
            total: blocked + done + working + idle,
            blocked,
            done,
            working,
            idle,
            ..AgentSummary::default()
        }
    }

    fn line(state: StateLine) -> String {
        match state {
            StateLine::Summary { lead, rest } => {
                lead.map(|(lead, _)| lead).unwrap_or_default() + &rest
            }
            StateLine::Reading { mount, reading } => match mount {
                Some(mount) => format!("{mount} {reading}"),
                None => reading,
            },
        }
    }

    fn shown(agents: &AgentSummary) -> Option<(String, bool, String)> {
        let colors = Palette::from_theme(&active_theme());
        agents_tile(agents, &colors)
            .map(|tile| (line(tile.state), tile.alert.is_some(), tile.label))
    }

    #[test]
    fn the_agents_tile_says_who_works_until_one_waits() {
        let tile = |line: &str, alert, label: &str| {
            let label = format!("Agents: {label}. Show all agents");
            Some((line.to_string(), alert, label))
        };
        assert_eq!(shown(&agents(0, 0, 0, 0)), None);
        assert_eq!(shown(&agents(0, 0, 0, 3)), tile("3 idle", false, "3 idle"));
        assert_eq!(
            shown(&agents(0, 1, 2, 1)),
            tile(
                "\u{25cf} 2 working \u{b7} 4",
                false,
                "2 working, 1 done, 1 idle"
            )
        );
        assert_eq!(
            shown(&agents(1, 0, 2, 1)),
            tile(
                "\u{25c6} 1 needs you \u{b7} \u{25cf} 2",
                true,
                "1 needs you, 2 working"
            )
        );
        assert_eq!(
            shown(&agents(1, 0, 0, 1)),
            tile("\u{25c6} 1 needs you", true, "1 needs you")
        );
    }

    #[test]
    fn a_calm_agents_tile_names_the_same_counts_it_speaks() {
        let unknown = AgentSummary {
            total: 3,
            unknown: 3,
            ..AgentSummary::default()
        };
        for (given, visible) in [
            (agents(0, 1, 0, 0), "1 done"),
            (unknown, "3 unknown"),
            (agents(0, 2, 0, 1), "2 done \u{b7} 1 idle"),
            (agents(0, 0, 0, 3), "3 idle"),
        ] {
            let spoken = visible.replace(DIVIDER, ", ");
            let label = format!("Agents: {spoken}. Show all agents");
            assert_eq!(shown(&given), Some((visible.to_string(), false, label)));
        }
    }

    fn vitals(cpu_percent: f32, memory_used_fraction: f32, disk: Option<f32>) -> VitalsSummary {
        VitalsSummary {
            cpu_percent,
            memory_used_fraction,
            fullest_disk: disk.map(|used_fraction| DiskFill {
                mount: "/data".to_string(),
                used_fraction,
            }),
        }
    }

    #[test]
    fn the_monitor_tile_names_the_disk_then_the_memory_then_the_cpu() {
        let colors = Palette::from_theme(&active_theme());
        let shown = |vitals: Option<VitalsSummary>| {
            let tile = monitor_tile(vitals.as_ref(), &colors);
            (line(tile.state), tile.alert.is_some(), tile.label)
        };
        for (given, line, alert, said) in [
            (
                Some(vitals(99.0, 0.99, Some(0.87))),
                "/data 87% full",
                true,
                "/data is 87% full",
            ),
            (
                Some(vitals(99.0, 0.91, Some(0.84))),
                "Memory 91% used",
                true,
                "Memory is 91% used",
            ),
            (
                Some(vitals(85.0, 0.84, None)),
                "CPU 85%",
                true,
                "CPU is at 85%",
            ),
            (
                Some(vitals(13.0, 0.61, Some(0.4))),
                "cpu 13% \u{b7} mem 61%",
                false,
                "cpu 13 percent, memory 61 percent",
            ),
            (None, "Pro", false, "Pro"),
        ] {
            let wanted = (line.to_string(), alert, format!("Monitor: {said}"));
            assert_eq!(shown(given), wanted);
        }
        assert!(strain(&vitals(84.9, 0.849, Some(0.849))).is_none());
    }
}
