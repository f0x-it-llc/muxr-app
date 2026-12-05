//! The agents dialog: one session's agents, most urgent first, under its roll-up pills; it stays open
//! while the session is live and closes once it is gone. While open that session is the agents target;
//! every way it closes hands the target back. A choice pops with a result, so the attach runs after.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use frust::authoring::text::{FontWeight, TextOverflow, TextStyle};
use frust::{
    Align, Alignment, ButtonStyle, Component, ConstrainedBox, CrossAxisAlignment, Either,
    EitherOf3, GestureDetector, Get, NavigatorController, PopResult, SizedBox, View, WindowMetrics,
    button, column, component, divider, on_cleanup, row, scroll_view, semantics, text, use_context,
    wrap,
};
use frust_glyph::{BadgeVariant, badge, glyph_dialog, show_glyph_dialog};

use crate::AppState;
use crate::agents::{AgentStatus, AgentSummary};
use crate::features::sessions::domain::entities::{Session, SessionAgent};
use crate::ui::agent_marks::{kind_tile, status_dot};
use crate::ui::backend_mark::{MarkKind, backend_mark};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::super::controllers::SessionsController;
use super::super::pages::Actions;

/// Design constants (Penpot 12 · Cockpit `agentPills`, `agentRows` and the dialog's title row).
const TITLE_SIZE: f32 = 15.0;
const SESSION_SIZE: f32 = 11.0;
const MARK_SIZE: f64 = 16.0;
const MARK_GAP: f64 = spacing::XS;
const TITLE_GAP: f64 = spacing::MD;
const PILL_GAP: f64 = spacing::XS;
const PILLS_GAP: f64 = spacing::LG;
const ROW_HEIGHT: f64 = 57.0;
const ROW_PITCH: f64 = ROW_HEIGHT + 1.0;
const TILE_SIZE: f64 = 28.0;
const TILE_GAP: f64 = spacing::BASE;
const NAME_SIZE: f32 = 12.5;
const NAME_MAX_WIDTH: f64 = 170.0;
const KIND_SIZE: f32 = 10.0;
const KIND_GAP: f64 = spacing::SM;
const SUB_SIZE: f32 = 9.5;
const LINE_GAP: f64 = spacing::TIGHT;
const LOADING_HEIGHT: f64 = 44.0;
/// The list scrolls past six rows, and sooner when the dialog would pass ~60% of the window.
const VISIBLE_ROWS: f64 = 6.0;
const MIN_ROWS: f64 = 2.0;
const WINDOW_SHARE: f64 = 0.6;
/// The dialog's height besides the list: padding, title, pills, gaps and the action row.
const DIALOG_CHROME: f64 = 150.0;
/// A phone's height, for a mount with no published window metrics.
const FALLBACK_HEIGHT: f64 = 844.0;
const CENTER_LEFT: Alignment = Alignment { x: -1.0, y: 0.0 };

const TITLE: &str = "Agents";
const CLOSE: &str = "Close";
const OPEN_SESSION: &str = "Open session";
const LOADING: &str = "loading agents\u{2026}";
const NO_AGENTS: &str = "no agents right now";

/// Bumped by every open, so a closed dialog's late cleanup never clears a newer dialog's target.
static OPENED: AtomicU64 = AtomicU64::new(0);

enum Choice {
    Session,
    Agent(Box<SessionAgent>),
}

/// The target this dialog set, handed back exactly once by whichever close path gets there first.
struct Watch {
    controller: Arc<SessionsController>,
    generation: u64,
    released: AtomicBool,
}

impl Watch {
    fn release(&self) {
        if !self.released.swap(true, Ordering::SeqCst)
            && OPENED.load(Ordering::SeqCst) == self.generation
        {
            self.controller.watch_agents_for(None);
        }
    }
}

/// Pops the dialog at most once, so a close racing another close cannot pop the page beneath.
#[derive(Clone)]
struct Closer {
    nav: NavigatorController<AppState>,
    closed: Rc<Cell<bool>>,
}

impl Closer {
    fn close(&self, choice: Option<Choice>) {
        if self.closed.replace(true) {
            return;
        }
        match choice {
            Some(choice) => self.nav.pop_with_result(PopResult::of(choice)),
            None => self.nav.pop(),
        }
    }
}

pub(in crate::features::sessions::presentation) fn open_agents_dialog(actions: &Actions, id: &str) {
    let generation = OPENED.fetch_add(1, Ordering::SeqCst) + 1;
    actions.controller.watch_agents_for(Some(id.to_string()));
    let watch = Arc::new(Watch {
        controller: Arc::clone(&actions.controller),
        generation,
        released: AtomicBool::new(false),
    });
    let closer = Closer {
        nav: actions.overlays.clone(),
        closed: Rc::new(Cell::new(false)),
    };
    let (id, page_actions, page_watch) = (id.to_string(), actions.clone(), Arc::clone(&watch));
    let result_actions = actions.clone();
    let result_id = id.clone();
    show_glyph_dialog(
        &actions.overlays,
        move || {
            let (close, open) = (closer.clone(), closer.clone());
            glyph_dialog()
                .content(component(AgentsDialog {
                    actions: page_actions.clone(),
                    id: id.clone(),
                    watch: Arc::clone(&page_watch),
                    closer: closer.clone(),
                }))
                .action(
                    button(CLOSE, move |_state: &mut AppState| close.close(None))
                        .style(ButtonStyle::Ghost)
                        .small(),
                )
                .action(
                    button(OPEN_SESSION, move |_state: &mut AppState| {
                        open.close(Some(Choice::Session))
                    })
                    .style(ButtonStyle::Primary)
                    .small(),
                )
        },
        move |_state: &mut AppState, result: PopResult| {
            watch.release();
            match result.take::<Choice>() {
                Some(Choice::Session) => result_actions.attach(&result_id),
                Some(Choice::Agent(agent)) => result_actions.attach_agent(&result_id, &agent),
                None => {}
            }
        },
    );
}

struct AgentsDialog {
    actions: Actions,
    id: String,
    watch: Arc<Watch>,
    closer: Closer,
}

impl Component for AgentsDialog {
    type State = ();

    fn init(&self) {
        let watch = Arc::clone(&self.watch);
        on_cleanup(move || watch.release());
    }

    fn build(&self, _state: &mut ()) -> impl View<()> {
        let controller = &self.actions.controller;
        let shown = if controller.core().is_disposed() {
            None
        } else {
            let agents = controller.agents.get();
            controller
                .sessions
                .get()
                .into_iter()
                .find(|session| session.id == self.id && session.status.is_live())
                .map(|session| {
                    let summary = session.agents.clone().filter(|a| !a.is_empty());
                    (session, summary, agents)
                })
        };
        let Some((session, summary, agents)) = shown else {
            self.closer.close(None);
            return Either::Right(SizedBox::<()>(None, None));
        };
        let height = use_context::<WindowMetrics>().map_or(FALLBACK_HEIGHT, |m| m.size.height);
        let colors = Palette::from_theme(&active_theme());
        let body = match &summary {
            Some(summary) => Either::Left(
                column::<()>()
                    .child(roll_up_pills(summary))
                    .child(SizedBox::<()>(None, Some(PILLS_GAP)))
                    .child(self.agent_list(&agents, height, &colors))
                    .cross_axis(CrossAxisAlignment::Stretch),
            ),
            None => Either::Right(quiet_line(NO_AGENTS, &colors)),
        };
        Either::Left(
            column::<()>()
                .child(title_row(&session, &colors))
                .child(SizedBox::<()>(None, Some(TITLE_GAP)))
                .child(body)
                .cross_axis(CrossAxisAlignment::Stretch),
        )
    }
}

impl AgentsDialog {
    /// Empty while the first read is in flight: the summary already said there are agents.
    fn agent_list(&self, agents: &[SessionAgent], height: f64, colors: &Palette) -> impl View<()> {
        if agents.is_empty() {
            return EitherOf3::A(quiet_line(LOADING, colors));
        }
        let mut list = column::<()>().cross_axis(CrossAxisAlignment::Stretch);
        for agent in agents {
            list = list.child(agent_row(agent, &self.closer, colors));
        }
        match scroll_height(agents.len(), height) {
            Some(cap) => EitherOf3::B(SizedBox::<()>(None, Some(cap)).child(scroll_view(list))),
            None => EitherOf3::C(list),
        }
    }
}

/// `Some(height)` when the list must scroll inside that height.
fn scroll_height(rows: usize, window_height: f64) -> Option<f64> {
    let cap = (window_height * WINDOW_SHARE - DIALOG_CHROME)
        .clamp(ROW_PITCH * MIN_ROWS, ROW_PITCH * VISIBLE_ROWS);
    (rows as f64 * ROW_PITCH > cap).then_some(cap)
}

fn sized_style(base: &TextStyle, ink: frust::authoring::Color, size: f32) -> TextStyle {
    let mut style = inked(base, ink);
    style.size = size;
    style
}

fn title_row(session: &Session, colors: &Palette) -> impl View<()> {
    let theme = active_theme();
    let mut title_style = sized_style(&theme.type_scale.headline_small, colors.fg, TITLE_SIZE);
    title_style.weight = FontWeight::BOLD;
    let name = text(session.name.clone())
        .style(sized_style(
            &theme.type_scale.label_small,
            colors.fg_dim,
            SESSION_SIZE,
        ))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    row::<()>()
        .flex(1, text(TITLE).style(title_style))
        .child(backend_mark::<()>(
            MarkKind::from(session.backend),
            MARK_SIZE,
        ))
        .child(SizedBox::<()>(Some(MARK_GAP), None))
        .child(name)
        .cross_axis(CrossAxisAlignment::Center)
}

/// Most urgent first; unknown has no pill, as everywhere else.
fn roll_up_pills(summary: &AgentSummary) -> impl View<()> {
    let mut pills = wrap::<()>().spacing(PILL_GAP).run_spacing(PILL_GAP);
    for (status, count, variant) in [
        (AgentStatus::Blocked, summary.blocked, BadgeVariant::Warning),
        (AgentStatus::Done, summary.done, BadgeVariant::Info),
        (AgentStatus::Working, summary.working, BadgeVariant::Success),
        (AgentStatus::Idle, summary.idle, BadgeVariant::Neutral),
    ] {
        if count > 0 {
            pills = pills.child(badge(format!("{count} {}", status.label()), variant));
        }
    }
    pills
}

fn quiet_line(line: &'static str, colors: &Palette) -> impl View<()> {
    let theme = active_theme();
    SizedBox::<()>(None, Some(LOADING_HEIGHT)).child(Align(
        CENTER_LEFT,
        text(line).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
    ))
}

fn sub_line(agent: &SessionAgent) -> String {
    match agent.subtitle() {
        Some(subtitle) => format!("{} \u{b7} {subtitle}", agent.tab_name),
        None => agent.tab_name.clone(),
    }
}

fn row_label(agent: &SessionAgent) -> String {
    format!("{}, {}", agent.display_name(), agent.status.label())
}

/// A row the layout could not place (no tab position) is drawn dim and takes no tap.
fn agent_row(agent: &SessionAgent, closer: &Closer, colors: &Palette) -> impl View<()> {
    let theme = active_theme();
    let placed = agent.tab_position.is_some();
    let (name_ink, sub_ink) = if placed {
        (colors.fg, colors.fg_dim)
    } else {
        (colors.fg_dim, colors.fg_faintest)
    };
    let mut name_style = sized_style(&theme.type_scale.body_small, name_ink, NAME_SIZE);
    name_style.weight = FontWeight::MEDIUM;
    let name = text(agent.display_name().to_string())
        .style(name_style)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let headline = row::<()>()
        .child(ConstrainedBox().max_width(NAME_MAX_WIDTH).child(name))
        .child(text(agent.kind.clone()).style(sized_style(
            &theme.type_scale.label_small,
            colors.fg_dim,
            KIND_SIZE,
        )))
        .gap(KIND_GAP)
        .cross_axis(CrossAxisAlignment::Center);
    let sub = text(sub_line(agent))
        .style(sized_style(
            &theme.type_scale.label_small,
            sub_ink,
            SUB_SIZE,
        ))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let lines = column::<()>()
        .child(headline)
        .child(sub)
        .gap(LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    let content = row::<()>()
        .child(kind_tile::<()>(&agent.kind, TILE_SIZE))
        .child(SizedBox::<()>(Some(TILE_GAP), None))
        .flex(1, lines)
        .child(status_dot::<()>(agent.status))
        .cross_axis(CrossAxisAlignment::Center);
    let body = column::<()>()
        .child(divider(colors.rule))
        .child(SizedBox::<()>(None, Some(ROW_HEIGHT)).child(content))
        .cross_axis(CrossAxisAlignment::Stretch);
    let label = row_label(agent);
    if !placed {
        return Either::Right(semantics(body).merged(false).label(label));
    }
    let (closer, agent) = (closer.clone(), agent.clone());
    let pressable = GestureDetector(body)
        .on_tap(move |_state: &mut ()| closer.close(Some(Choice::Agent(Box::new(agent.clone())))));
    Either::Left(semantics(pressable).button().merged(false).label(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_rows_fit_a_phone_and_a_seventh_scrolls() {
        assert_eq!(scroll_height(6, FALLBACK_HEIGHT), None);
        assert_eq!(
            scroll_height(7, FALLBACK_HEIGHT),
            Some(ROW_PITCH * VISIBLE_ROWS)
        );
    }

    #[test]
    fn a_short_window_scrolls_sooner_but_keeps_two_rows() {
        assert_eq!(scroll_height(3, 390.0), Some(ROW_PITCH * MIN_ROWS));
        assert_eq!(scroll_height(2, 390.0), None);
    }
}
