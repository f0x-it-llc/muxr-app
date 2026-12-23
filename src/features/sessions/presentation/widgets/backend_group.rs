//! One multiplexer's group card on the phone list and the Tablet master column: a 48 px header that
//! collapses it, then a [`session_row`] per session or a one-line empty row. Composed from
//! primitives, since Glyph's accordion header has no leading, count or trailing slots.

use frust::authoring::Size;
use frust::authoring::text::FontWeight;
use frust::icons::{ADD, CHEVRON_RIGHT};
use frust::{
    Align, Alignment, Axis, CrossAxisAlignment, EdgeInsets, FlexChild, FlexView, GestureDetector,
    IconSource, Padding, SizedBox, View, clip, colored_box, container, divider, flexible, icon,
    inflexible, semantics, text,
};

use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::{ServerBackend, ServerInfo};
use crate::features::sessions::domain::entities::SessionBackend;
use crate::features::sessions::domain::groups::BackendGroup;
use crate::ui::agent_marks::status_tone;
use crate::ui::backend_mark::{MarkKind, backend_mark};
use crate::ui::paint::{HAIRLINE, RADIUS_FULL};
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::super::pages::{self, SessionsState};
use super::session_row::{ListMode, session_row};
use super::{active_theme, centered_row, h_gap};

/// Design constants (Penpot 12 · Cockpit `group`).
const CENTER_LEFT: Alignment = Alignment { x: -1.0, y: 0.0 };
const GROUP_RADIUS: f64 = 12.0;
const HEADER_HEIGHT: f64 = 48.0;
const HEADER_PAD_LEFT: f64 = spacing::MD;
const CHEVRON_SIZE: f64 = 16.0;
const CHEVRON_GAP: f64 = spacing::SM;
const MARK_SIZE: f64 = 20.0;
const MARK_GAP: f64 = spacing::MD;
const NAME_SIZE: f32 = 13.0;
const COUNT_GAP: f64 = spacing::SM;
const COUNT_SIZE: f32 = 10.0;
const COUNT_PAD_X: f64 = 7.0;
const COUNT_HEIGHT: f64 = 20.0;
const TRAIL_GAP: f64 = spacing::XS;
const CAPTION_GAP: f64 = spacing::MD;
const CAPTION_PAD_RIGHT: f64 = spacing::LG;
const READ_ONLY_PAD_RIGHT: f64 = spacing::BASE;
pub(super) const BUTTON_BOX: f64 = 32.0;
pub(super) const BUTTON_RADIUS: f64 = spacing::SM;
pub(super) const BUTTON_PAD_RIGHT: f64 = spacing::SM;
const PLUS_ICON: f64 = 18.0;
const EMPTY_HEIGHT: f64 = 44.0;
const RULE_INSET: f64 = spacing::LG;

/// Design constants (Penpot 12 · Cockpit `agentsBtn`).
const PILL_HEIGHT: f64 = 30.0;
const PILL_TOUCH_PAD: f64 = (44.0 - PILL_HEIGHT) / 2.0;
const PILL_PAD_X: f64 = spacing::MD;
const PILL_ICON: f64 = 12.0;
const PILL_ICON_GAP: f64 = 5.0;
const PILL_FILL_ALPHA: f32 = 0.12;
const PILL_BORDER_ALPHA: f32 = 0.35;

const ONE_SESSION: &str = "one session";
const EMPTY_WITH_CREATE: &str = "no sessions \u{b7} tap + to start one";
const EMPTY_PLAIN: &str = "no sessions";

pub(super) const CHEVRON_DOWN: IconSource = IconSource {
    d: "M 12 12.6 L 16.6 8 L 18 9.4 L 12 15.4 L 6 9.4 L 7.4 8 Z",
    design: 24.0,
};

/// A four-point sparkle: the agents mark.
const AGENTS_MARK: IconSource = IconSource {
    d: "M 12 0 L 15.2 8.8 L 24 12 L 15.2 15.2 L 12 24 L 8.8 15.2 L 0 12 L 8.8 8.8 Z",
    design: 24.0,
};

fn session_backend(backend: ServerBackend) -> SessionBackend {
    match backend {
        ServerBackend::Zellij => SessionBackend::Zellij,
        ServerBackend::Herdr => SessionBackend::Herdr,
        ServerBackend::Tmux => SessionBackend::Tmux,
        ServerBackend::Rex => SessionBackend::Rex,
    }
}

/// The server's advertised backends, as the groups know them.
pub(in crate::features::sessions::presentation) fn available_backends(
    info: Option<&ServerInfo>,
) -> Vec<SessionBackend> {
    info.map(|info| {
        info.available_backends
            .iter()
            .copied()
            .map(session_backend)
            .collect()
    })
    .unwrap_or_default()
}

pub(super) fn create_label(backend: SessionBackend) -> String {
    format!("New {} session", backend.label())
}

pub(super) fn toggle_label(backend: SessionBackend, collapsed: bool) -> String {
    let verb = if collapsed { "Expand" } else { "Collapse" };
    format!("{verb} {}", backend.label())
}

/// The status a roll-up is tinted by: blocked, then done, working, idle.
pub(super) fn most_urgent(summary: &AgentSummary) -> AgentStatus {
    [
        (AgentStatus::Blocked, summary.blocked),
        (AgentStatus::Done, summary.done),
        (AgentStatus::Working, summary.working),
        (AgentStatus::Idle, summary.idle),
    ]
    .into_iter()
    .find(|&(_, count)| count > 0)
    .map_or(AgentStatus::Unknown, |(status, _)| status)
}

pub(in crate::features::sessions::presentation) fn backend_group(
    group: &BackendGroup,
    collapsed: bool,
    read_only: bool,
    mode: ListMode<'_>,
    colors: &Palette,
) -> impl View<SessionsState> {
    let can_create = group.can_create() && !read_only;
    let mut parts = vec![inflexible(header(
        group, collapsed, read_only, mode, colors,
    ))];
    if !collapsed {
        parts.push(inflexible(divider(colors.rule)));
        if group.sessions.is_empty() {
            parts.push(inflexible(empty_row(can_create, colors)));
        }
        for (index, session) in group.sessions.iter().enumerate() {
            if index > 0 {
                parts.push(inflexible(Padding(
                    EdgeInsets::symmetric(RULE_INSET, 0.0),
                    divider(colors.rule),
                )));
            }
            parts.push(inflexible(session_row(
                session,
                mode.row(&session.id),
                colors,
            )));
        }
    }
    let body = FlexView::new(Axis::Vertical, parts).cross_axis(CrossAxisAlignment::Stretch);
    container(clip(body).radius(GROUP_RADIUS))
        .fill(colors.surface)
        .border(colors.outline, HAIRLINE)
        .radius(GROUP_RADIUS)
}

/// Everything left of the roll-up and the `+` toggles; both sit beside the toggle so a tap on one
/// never also collapses. On Tablet the roll-up selects where the phone opens the agents dialog.
fn header(
    group: &BackendGroup,
    collapsed: bool,
    read_only: bool,
    mode: ListMode<'_>,
    colors: &Palette,
) -> impl View<SessionsState> {
    let theme = active_theme();
    let backend = group.backend;
    let mut name_style = inked(&theme.type_scale.body_small, colors.fg);
    name_style.size = NAME_SIZE;
    name_style.weight = FontWeight::MEDIUM;
    let chevron = if collapsed {
        CHEVRON_RIGHT
    } else {
        CHEVRON_DOWN
    };
    let lead = vec![
        inflexible(icon(chevron).size(CHEVRON_SIZE).color(colors.fg_dim)),
        h_gap(CHEVRON_GAP),
        inflexible(backend_mark::<SessionsState>(
            MarkKind::from(backend),
            MARK_SIZE,
        )),
        h_gap(MARK_GAP),
        inflexible(text(backend.label()).style(name_style)),
        h_gap(COUNT_GAP),
        inflexible(count_pill(group.sessions.len(), colors)),
        flexible(1, SizedBox::<SessionsState>(None, None)),
    ];
    let toggle = GestureDetector(SizedBox::<SessionsState>(None, Some(HEADER_HEIGHT)).child(
        Padding(
            EdgeInsets {
                left: HEADER_PAD_LEFT,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            },
            Align(CENTER_LEFT, centered_row(lead)),
        ),
    ))
    .on_tap(move |state: &mut SessionsState| pages::toggle_group(state, backend));
    let toggle = semantics(toggle)
        .button()
        .merged(false)
        .label(toggle_label(backend, collapsed));
    let mut children = vec![flexible(1, toggle)];
    if collapsed && let Some(agents) = group.agents.as_ref().filter(|a| !a.is_empty()) {
        let only = sole_agents_session(group);
        let tablet = matches!(mode, ListMode::Tablet { .. });
        children.push(inflexible(agents_button(
            agents,
            colors,
            move |state: &mut SessionsState| match (&only, tablet) {
                (Some(id), false) => pages::open_agents(state, id),
                (Some(id), true) => pages::select(state, id),
                (None, _) => pages::toggle_group(state, backend),
            },
        )));
    }
    children.extend(trailing(group, read_only, colors));
    centered_row(children)
}

/// The one live session reporting agents, when there is exactly one: the roll-up opens it.
fn sole_agents_session(group: &BackendGroup) -> Option<String> {
    let mut reporting = group.sessions.iter().filter(|session| {
        session.status.is_live() && session.agents.as_ref().is_some_and(|a| !a.is_empty())
    });
    match (reporting.next(), reporting.next()) {
        (Some(session), None) => Some(session.id.clone()),
        _ => None,
    }
}

fn trailing(
    group: &BackendGroup,
    read_only: bool,
    colors: &Palette,
) -> Vec<FlexChild<SessionsState>> {
    let theme = active_theme();
    if read_only {
        return vec![h_gap(READ_ONLY_PAD_RIGHT)];
    }
    if !group.can_create() {
        return vec![
            h_gap(CAPTION_GAP),
            inflexible(
                text(ONE_SESSION).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
            ),
            h_gap(CAPTION_PAD_RIGHT),
        ];
    }
    let backend = group.backend;
    let plus = icon_button(
        ADD,
        create_label(backend),
        move |state: &mut SessionsState| pages::open_create_dialog_for(state, backend),
    )
    .ink(colors.amber)
    .fill(colors.raised)
    .icon_size(PLUS_ICON)
    .box_size(Size::new(BUTTON_BOX, BUTTON_BOX))
    .radius(BUTTON_RADIUS);
    vec![
        h_gap(TRAIL_GAP),
        inflexible(
            container(plus)
                .border(colors.outline, HAIRLINE)
                .radius(BUTTON_RADIUS),
        ),
        h_gap(BUTTON_PAD_RIGHT),
    ]
}

fn count_pill(count: usize, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let mut style = inked(&theme.type_scale.label_small, colors.fg_dim);
    style.size = COUNT_SIZE;
    container(
        SizedBox::<SessionsState>(None, Some(COUNT_HEIGHT)).child(Padding(
            EdgeInsets::symmetric(COUNT_PAD_X, 0.0),
            Align(Alignment::CENTER, text(count.to_string()).style(style)),
        )),
    )
    .fill(colors.raised)
    .radius(RADIUS_FULL)
}

fn empty_row(can_create: bool, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let line = if can_create {
        EMPTY_WITH_CREATE
    } else {
        EMPTY_PLAIN
    };
    SizedBox::<SessionsState>(None, Some(EMPTY_HEIGHT)).child(Align(
        Alignment::CENTER,
        text(line).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
    ))
}

fn agents_label(summary: &AgentSummary) -> String {
    let noun = if summary.total == 1 {
        "agent"
    } else {
        "agents"
    };
    format!("{} {noun}, {}", summary.total, most_urgent(summary).label())
}

/// A 30 px pill inside a 44 px touch band, placed beside a row's or header's own hit area.
pub(super) fn agents_button(
    summary: &AgentSummary,
    colors: &Palette,
    on_tap: impl Fn(&mut SessionsState) + 'static,
) -> impl View<SessionsState> {
    let theme = active_theme();
    let tone = status_tone(colors, most_urgent(summary));
    let mut count_style = inked(&theme.type_scale.label_small, tone);
    count_style.weight = FontWeight::BOLD;
    let row = centered_row(vec![
        inflexible(icon(AGENTS_MARK).size(PILL_ICON).color(tone)),
        h_gap(PILL_ICON_GAP),
        inflexible(text(summary.total.to_string()).style(count_style)),
    ]);
    let pill = container(
        SizedBox::<SessionsState>(None, Some(PILL_HEIGHT)).child(Padding(
            EdgeInsets::symmetric(PILL_PAD_X, 0.0),
            Align(Alignment::CENTER, row),
        )),
    )
    .fill(tone.with_alpha(PILL_FILL_ALPHA))
    .border(tone.with_alpha(PILL_BORDER_ALPHA), HAIRLINE)
    .radius(RADIUS_FULL);
    let target = Padding(EdgeInsets::symmetric(0.0, PILL_TOUCH_PAD), pill);
    semantics(GestureDetector(target).on_tap(on_tap))
        .button()
        .merged(true)
        .label(agents_label(summary))
}

/// The dot marking the current session, sized for the row's inline words.
pub(super) fn current_dot(size: f64, colors: &Palette) -> impl View<SessionsState> {
    colored_box::<SessionsState>()
        .size(size, size)
        .radius(RADIUS_FULL)
        .fill(colors.on_selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(blocked: u32, done: u32, working: u32, idle: u32) -> AgentSummary {
        AgentSummary {
            total: blocked + done + working + idle,
            blocked,
            done,
            working,
            idle,
            ..AgentSummary::default()
        }
    }

    #[test]
    fn the_most_urgent_status_wins_blocked_then_done_then_working_then_idle() {
        assert_eq!(most_urgent(&summary(1, 1, 1, 1)), AgentStatus::Blocked);
        assert_eq!(most_urgent(&summary(0, 1, 3, 1)), AgentStatus::Done);
        assert_eq!(most_urgent(&summary(0, 0, 2, 5)), AgentStatus::Working);
        assert_eq!(most_urgent(&summary(0, 0, 0, 2)), AgentStatus::Idle);
        assert_eq!(most_urgent(&summary(0, 0, 0, 0)), AgentStatus::Unknown);
    }

    #[test]
    fn the_agents_button_reads_the_count_and_the_most_urgent_word() {
        assert_eq!(agents_label(&summary(1, 1, 1, 1)), "4 agents, needs you");
        assert_eq!(agents_label(&summary(0, 0, 1, 0)), "1 agent, working");
    }

    #[test]
    fn labels_name_the_backend() {
        assert_eq!(create_label(SessionBackend::Tmux), "New tmux session");
        assert_eq!(toggle_label(SessionBackend::Rex, true), "Expand rex");
        assert_eq!(
            toggle_label(SessionBackend::Zellij, false),
            "Collapse zellij"
        );
    }

    #[test]
    fn every_server_backend_maps_to_its_session_backend() {
        assert_eq!(
            session_backend(ServerBackend::Zellij),
            SessionBackend::Zellij
        );
        assert_eq!(session_backend(ServerBackend::Herdr), SessionBackend::Herdr);
        assert_eq!(session_backend(ServerBackend::Tmux), SessionBackend::Tmux);
        assert_eq!(session_backend(ServerBackend::Rex), SessionBackend::Rex);
    }
}
