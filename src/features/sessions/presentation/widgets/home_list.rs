//! The phone's home list: the agents that wait for the user, then the sessions grouped under
//! their multiplexer's header. The page, its loading overlay and the route-transition snapshot
//! all draw it through [`home_pieces`], [`home_column`] and [`home_band`].

use std::collections::HashMap;

use frust::authoring::text::FontWeight;
use frust::icons::ADD;
use frust::{
    Align, Alignment, AnyView, CrossAxisAlignment, EdgeInsets, Either, EitherOf4,
    MainAxisAlignment, Padding, SizedBox, View, any, colored_box, column, icon, inflexible,
    safe_area, semantics, text,
};

use crate::agents::{AgentStatus, AgentSummary};
use crate::features::attention::di::{WaitingAgent, WaitingElsewhere, needs_you_rows};
use crate::features::sessions::domain::entities::Session;
use crate::features::sessions::domain::home::{HomeRow, HomeStatus, build_home, build_home_groups};
use crate::ui::agent_marks::{status_glyph, status_tone};
use crate::ui::backend_header::backend_header;
use crate::ui::feedback;
use crate::ui::list_row::{ListRowView, list_row};
use crate::ui::paint::RADIUS_FULL;
use crate::ui::palette::{Palette, inked};
use crate::ui::skeleton::skeleton_rows;
use crate::ui::spacing;

use super::super::pages::{self, SessionsState};
use super::list::{create_button, failed_view, no_sessions};
use super::{LoadPhase, active_theme, centered_row, gapped_column, h_gap};

const CLAMP_WIDTH: f64 = 640.0;
const PAD_X: f64 = spacing::BASE;
const PAD_Y: f64 = spacing::XS;
const HEADER_HEIGHT: f64 = 30.0;
const HEADER_SIZE: f32 = 10.0;
const HEADER_TRACKING: f32 = 1.2;
const ROW_HEIGHT: f64 = 60.0;
const TITLE_SIZE: f32 = 15.0;
const SUB_SIZE: f32 = 11.5;
const SUB_GAP: f64 = 4.0;
const PLUS_SIZE: f64 = 16.0;
const BELL_DOT: f64 = 6.0;
const SKELETON_ROWS: usize = 4;

const SECTION_TITLE: &str = "SESSIONS";
const NEW_SESSION: &str = "New session";
const BELL_LABEL: &str = "Bell";
const UNKNOWN_HOST: &str = "this server";
/// The home model's word for the device, and the app's own.
const MODEL_DEVICE: &str = "this phone";
const DEVICE: &str = "this device";

#[derive(Default)]
pub(in crate::features::sessions::presentation) struct NeedsYou {
    pub items: Vec<WaitingAgent>,
    pub elsewhere: Vec<WaitingElsewhere>,
}

pub(in crate::features::sessions::presentation) struct HomeList<'a> {
    pub sessions: &'a [Session],
    pub recency: &'a HashMap<String, u64>,
    pub needs_you: &'a NeedsYou,
    pub host: Option<&'a str>,
    pub phase: LoadPhase,
    pub read_only: bool,
    /// Whether the server has a multiplexer that takes a new session.
    pub creatable: bool,
}

/// One piece: the waiting agents arrive after the list, and must not move the sessions to another
/// slot of the loading overlay's stagger.
pub(in crate::features::sessions::presentation) fn home_pieces(
    list: &HomeList<'_>,
    colors: &Palette,
) -> Vec<AnyView<SessionsState>> // erasure: keep accumulator into Vec<AnyView>
{
    let needs_you = needs_you_rows(
        &list.needs_you.items,
        &list.needs_you.elsewhere,
        |state: &mut SessionsState, agent: &WaitingAgent| {
            feedback::tick();
            pages::open_needs_you(state, agent);
        },
        |state: &mut SessionsState, endpoint: &str| pages::switch_server(state, endpoint),
    );
    let needs_you = match needs_you.map(|rows| rows.phone()) {
        Some(rows) => Either::Left(Padding(
            EdgeInsets {
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: spacing::MD,
            },
            rows,
        )),
        None => Either::Right(SizedBox::<SessionsState>(None, Some(0.0))),
    };
    let body = match list.phase {
        LoadPhase::Failed => EitherOf4::A(failed_view()),
        LoadPhase::Loading if list.sessions.is_empty() => {
            EitherOf4::B(loading_section(list.host, colors))
        }
        _ if list.sessions.is_empty() => EitherOf4::C(empty_section(list)),
        _ => EitherOf4::D(sessions_section(list, colors)),
    };
    let home = column()
        .child(needs_you)
        .child(body)
        .cross_axis(CrossAxisAlignment::Stretch);
    vec![any(home)]
}

pub(in crate::features::sessions::presentation) fn home_column(
    pieces: Vec<AnyView<SessionsState>>,
) -> impl View<SessionsState> {
    Padding(
        EdgeInsets::symmetric(PAD_X, PAD_Y),
        gapped_column(pieces, 0.0),
    )
}

/// The band `content` occupies: safe-area inset with its top edge off, [`clamped`].
pub(in crate::features::sessions::presentation) fn home_band(
    content: impl View<SessionsState>,
    wide: bool,
) -> impl View<SessionsState> {
    clamped(safe_area(content).top(false), wide)
}

/// `band` at the home's width: centered at a fixed one on a `wide` window, else full.
pub(super) fn clamped(band: impl View<SessionsState>, wide: bool) -> impl View<SessionsState> {
    if wide {
        Either::Left(Align(
            Alignment::CENTER,
            SizedBox::<SessionsState>(Some(CLAMP_WIDTH), None).child(band),
        ))
    } else {
        Either::Right(band)
    }
}

fn loading_section(host: Option<&str>, colors: &Palette) -> impl View<SessionsState> + use<> {
    let theme = active_theme();
    let line = format!("Loading sessions from {}", host.unwrap_or(UNKNOWN_HOST));
    column()
        .child(section_header(colors))
        .child(skeleton_rows(SKELETON_ROWS))
        .child(Padding(
            EdgeInsets::symmetric(spacing::MD, spacing::LG),
            text(line).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        ))
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn empty_section(list: &HomeList<'_>) -> impl View<SessionsState> + use<> {
    let empty = no_sessions();
    if !list.creatable {
        return empty;
    }
    empty.action(create_button(
        NEW_SESSION,
        list.read_only,
        pages::open_new_session,
    ))
}

fn sessions_section(list: &HomeList<'_>, colors: &Palette) -> impl View<SessionsState> + use<> {
    let mut children = Vec::new();
    for group in build_home_groups(list.sessions, list.recency) {
        let header = backend_header(group.backend.into(), HEADER_HEIGHT, spacing::MD, colors);
        children.push(any(header)); // erasure: headers and rows share one Vec
        children.extend(group.rows.into_iter().map(|row| any(home_row(row, colors))));
    }
    if list.creatable && !list.read_only {
        children.push(any(new_session_row(colors)));
    }
    column()
        .children(children)
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn section_header(colors: &Palette) -> impl View<SessionsState> + use<> {
    let theme = active_theme();
    let title = text(SECTION_TITLE)
        .style(inked(&theme.type_scale.label_small, colors.fg_dim).with_size(HEADER_SIZE))
        .weight(FontWeight::REGULAR)
        .letter_spacing(HEADER_TRACKING)
        .heading(2);
    SizedBox::<SessionsState>(None, Some(HEADER_HEIGHT)).child(Padding(
        EdgeInsets::symmetric(spacing::MD, 0.0),
        column().child(title).main_axis(MainAxisAlignment::Center),
    ))
}

fn row_sub_line(line: &str) -> String {
    line.replace(MODEL_DEVICE, DEVICE)
}

/// The line under `session`'s name in the list.
pub(super) fn session_sub_line(session: &Session) -> String {
    build_home(std::slice::from_ref(session), &HashMap::new())
        .first()
        .map(|row| row_sub_line(&row.sub_line))
        .unwrap_or_default()
}

/// The row's line with its agent count; empty when it has neither.
fn agents_line(group_line: &str, agents: Option<&AgentSummary>) -> String {
    let mut line = row_sub_line(group_line);
    let total = agents.map_or(0, |agents| agents.total);
    if total > 0 {
        if !line.is_empty() {
            line.push_str(" \u{b7} ");
        }
        line.push_str(&agent_count(total));
    }
    line
}

fn home_row(row: HomeRow, colors: &Palette) -> ListRowView<SessionsState> {
    let (tap_id, press_id) = (row.id.clone(), row.id.clone());
    let mut view = list_row(row.name)
        .dim(row.status == HomeStatus::Saved)
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .on_press(move |state: &mut SessionsState| {
            feedback::tick();
            pages::attach(state, &tap_id);
        })
        .on_long_press(move |state: &mut SessionsState| pages::open_manage_sheet(state, &press_id));
    // Without a line the row holds its name alone, centred.
    let line = agents_line(&row.group_line, row.agents.as_ref());
    if !line.is_empty() {
        view = view.sub(line).sub_size(SUB_SIZE).sub_gap(SUB_GAP);
    }
    let working = row.agents.as_ref().map_or(0, shown_working);
    let mut marks = Vec::new();
    if working > 0 {
        marks.push(inflexible(working_mark(working, colors)));
    }
    if row.has_bell {
        if working > 0 {
            marks.push(h_gap(spacing::SM));
        }
        marks.push(inflexible(bell_dot(colors)));
    }
    if marks.is_empty() {
        view
    } else {
        view.trailing(centered_row(marks))
    }
}

/// The working agents a row counts: none while one waits, which the needs-you section shows.
fn shown_working(agents: &AgentSummary) -> u32 {
    if agents.has_blocked() {
        0
    } else {
        agents.working
    }
}

fn agent_count(count: u32) -> String {
    let noun = if count == 1 { "agent" } else { "agents" };
    format!("{count} {noun}")
}

fn working_label(count: u32) -> String {
    format!("{} working", agent_count(count))
}

fn working_mark(count: u32, colors: &Palette) -> impl View<SessionsState> + use<> {
    let theme = active_theme();
    let tone = status_tone(colors, AgentStatus::Working);
    let mark = format!("{} {count}", status_glyph(AgentStatus::Working));
    semantics(text(mark).style(inked(&theme.type_scale.body_small, tone)))
        .merged(true)
        .label(working_label(count))
}

fn bell_dot(colors: &Palette) -> impl View<SessionsState> + use<> {
    let dot = colored_box::<SessionsState>()
        .size(BELL_DOT, BELL_DOT)
        .radius(RADIUS_FULL)
        .fill(colors.warning);
    semantics(dot).label(BELL_LABEL)
}

fn new_session_row(colors: &Palette) -> ListRowView<SessionsState> {
    list_row(NEW_SESSION)
        .leading(icon(ADD).size(PLUS_SIZE).color(colors.fg_muted))
        .title_ink(colors.fg_muted)
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .on_press(pages::open_new_session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_agents_are_counted_only_while_none_waits() {
        let working = AgentSummary {
            total: 3,
            working: 2,
            idle: 1,
            ..AgentSummary::default()
        };
        assert_eq!(shown_working(&working), 2);
        let waiting = AgentSummary {
            blocked: 1,
            ..working
        };
        assert_eq!(shown_working(&waiting), 0);
        assert_eq!(working_label(1), "1 agent working");
        assert_eq!(working_label(2), "2 agents working");
    }

    #[test]
    fn a_rows_line_ends_with_its_agent_count() {
        let one = AgentSummary {
            total: 1,
            ..AgentSummary::default()
        };
        assert_eq!(agents_line("2 tabs", Some(&one)), "2 tabs \u{b7} 1 agent");
        assert_eq!(agents_line("", Some(&one)), "1 agent");
        assert_eq!(
            agents_line("2 tabs", Some(&AgentSummary::default())),
            "2 tabs"
        );
        assert_eq!(agents_line("saved", None), "saved");
    }
}
