//! The phone terminal's needs-you surfaces: the bar's pill, the sheet it opens and the answer row
//! above the key rail. The views are attention's; this decides which agents they get.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use frust::{
    AnyView, Component, CrossAxisAlignment, EdgeInsets, Either, Get, GetUntracked, Padding,
    SizedBox, View, WindowMetrics, any, column, component, container, safe_area, spawn_local,
    use_context,
};

use crate::AppState;
use crate::connection::host_of;
use crate::features::attention::di::{
    AttentionController, CardActions, WaitingAgent, answer_row, needs_you_body, needs_you_pill,
};
use crate::features::sessions::di::{
    ShellSessions, note_session_opened, refresh_covered_sessions, resolve_poll_interval,
    shell_sessions, waiting_location,
};
use crate::features::settings::di::SharedPreferencesRepository;
use crate::responsive::Responsive;
use crate::routes::{TERMINAL_VIEW_ONLY, TERMINAL_VIEW_QUERY_KEY};
use crate::ui::feedback;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};

use super::super::pages::{Actions, is_top_mount};
use super::card::CardInk;

/// What the pill and its margin take from the bar's title.
pub(crate) const PILL_ROOM: f64 = 64.0;
const PILL_MARGIN: f64 = 10.0;
const RULE_ALPHA: f32 = 0.3;

fn live_sessions() -> Option<ShellSessions> {
    shell_sessions().filter(|sessions| !sessions.controller.core().is_disposed())
}

/// Every waiting agent, without keys on a session that only watches. Tracked.
fn waiting(actions: &Actions, sessions: &ShellSessions) -> Vec<WaitingAgent> {
    actions.attention.refresh(&sessions.controller);
    let mut found = actions.attention.waiting(sessions);
    if actions.read_only() {
        for agent in &mut found {
            agent.replies.clear();
        }
    }
    found
}

/// Whether `agent` waits in the pane this terminal shows. Tracked.
fn on_screen(actions: &Actions, agent: &WaitingAgent) -> bool {
    let controller = &actions.controller;
    let tabs = controller.tabs.get();
    let active = controller.active_tab.get();
    let spaces = controller.spaces.get();
    if controller.session_id().as_deref() != Some(agent.session_id.as_str()) {
        return false;
    }
    let tab = tabs.iter().find(|tab| tab.key == active);
    let space = spaces.iter().find(|space| space.selected);
    let same_tab = agent
        .tab
        .is_none_or(|at| tab.is_some_and(|tab| tab.index == at.saturating_add(1)));
    let same_space = match (&agent.space_id, space) {
        (Some(theirs), Some(shown)) => *theirs == shown.id,
        _ => true,
    };
    same_tab
        && same_space
        && controller
            .pane_in_front()
            .is_some_and(|pane| !pane.is_plugin && pane.id == agent.pane_id)
}

/// The waiting agent of the pane on screen. Tracked.
pub(crate) fn on_screen_agent(actions: &Actions) -> Option<WaitingAgent> {
    let sessions = live_sessions()?;
    let found = waiting(actions, &sessions)
        .into_iter()
        .find(|agent| on_screen(actions, agent))?;
    actions.attention.load_preview(&found);
    Some(found)
}

/// `None` while nobody waits outside the pane on screen. Tracked.
pub(crate) fn needs_you_pill_of(actions: &Actions) -> Option<AnyView<AppState>> {
    if !actions.controller.signals_alive() {
        return None;
    }
    let sessions = live_sessions()?;
    let count = waiting(actions, &sessions)
        .iter()
        .filter(|agent| !on_screen(actions, agent))
        .count();
    let opener = actions.clone();
    let pill = needs_you_pill(count, false, move |_state: &mut AppState| {
        feedback::tick();
        open_sheet(&opener);
    })?;
    Some(any(Padding(
        EdgeInsets {
            left: 0.0,
            top: 0.0,
            right: PILL_MARGIN,
            bottom: 0.0,
        },
        pill,
    )))
}

/// The answer row over `rail`, in one column so the terminal resizes once. With the rail down the
/// row clears the home indicator itself.
pub(crate) fn bottom_chrome<S: 'static, R: View<S>>(
    attention: &Arc<AttentionController>,
    answered: Option<WaitingAgent>,
    rail: R,
    rail_up: bool,
    ink: &CardInk,
) -> impl View<S> + use<S, R> {
    let rule = Palette::from_theme(&active_theme())
        .warning
        .with_alpha(RULE_ALPHA);
    let row = answered.and_then(|agent| answer_row(attention, &agent, |_: &mut S, _| {}));
    let row = match row {
        Some(row) => {
            let band = column()
                .child(container(SizedBox::<S>(Some(f64::INFINITY), Some(HAIRLINE))).fill(rule))
                .child(row)
                .cross_axis(CrossAxisAlignment::Stretch);
            let inset = safe_area(band)
                .top(false)
                .left(false)
                .right(false)
                .bottom(!rail_up);
            Either::Left(container(inset).fill(ink.head))
        }
        None => Either::Right(SizedBox::<S>(None, Some(0.0))),
    };
    column()
        .child(row)
        .child(rail)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// Keeps the covered list fresh while this page is the top terminal of a Compact window, so the
/// pill and the row come and go with the agents.
pub(crate) fn watch(
    actions: &Actions,
    preferences: SharedPreferencesRepository,
    watching: &Arc<AtomicBool>,
) {
    let (actions, watching) = (actions.clone(), Arc::clone(watching));
    spawn_local(async move {
        loop {
            clean_signals::time::sleep(resolve_poll_interval(&preferences).await).await;
            if !watching.load(Ordering::SeqCst) {
                return;
            }
            if actions.tablet.get() || !is_top_mount(actions.id) {
                continue;
            }
            if let Some(sessions) = live_sessions() {
                refresh_covered_sessions(&sessions).await;
            }
        }
    });
}

fn open_sheet(actions: &Actions) {
    let actions = actions.clone();
    show_scroll_sheet(&actions.overlays.clone(), move |sheet| {
        component(NeedsYouSheet {
            actions: actions.clone(),
            sheet: sheet.clone(),
        })
    });
}

struct NeedsYouSheet {
    actions: Actions,
    sheet: SheetHandle,
}

impl Component for NeedsYouSheet {
    type State = ();

    fn init(&self) {}

    fn build(&self, _state: &mut ()) -> impl View<()> {
        let gone = || Either::Right(SizedBox::<()>(None, None));
        let compact = !Responsive::of(use_context::<WindowMetrics>()).is_tablet();
        let sessions = live_sessions();
        let Some(sessions) =
            sessions.filter(|_| compact && self.actions.controller.signals_alive())
        else {
            self.sheet.close();
            return gone();
        };
        let items = waiting(&self.actions, &sessions);
        if items.is_empty() {
            self.sheet.close();
            return gone();
        }
        let attention = &self.actions.attention;
        for item in &items {
            attention.load_preview(item);
        }
        let server = sessions
            .connection
            .server_info
            .get()
            .map(|info| host_of(&info.endpoint).to_string())
            .unwrap_or_default();
        let (actions, sheet) = (self.actions.clone(), self.sheet.clone());
        let cards = CardActions::new(attention, server, move |_: &mut (), agent| {
            let (actions, agent) = (actions.clone(), agent.clone());
            if sheet.close_then(move || open(&actions, &agent)) {
                feedback::tick();
            }
        });
        let (show_all, sheet) = (self.actions.all_agents.clone(), self.sheet.clone());
        let actions = self.actions.clone();
        let body = needs_you_body(
            &items,
            attention.working_count(&sessions),
            &cards,
            move |_: &mut ()| {
                let Some(show_all) = show_all.as_ref().map(Rc::clone) else {
                    return;
                };
                let actions = actions.clone();
                if sheet.close_then(move || {
                    if actions.controller.signals_alive() {
                        show_all();
                    }
                }) {
                    feedback::tick();
                }
            },
        );
        Either::Left(body)
    }
}

/// Goes to the agent's pane: in place within this session's shown space, else the attach
/// navigation.
fn open(actions: &Actions, agent: &WaitingAgent) {
    let controller = &actions.controller;
    if !controller.signals_alive() {
        return;
    }
    if let Some(info) = actions.connection.server_info.get_untracked() {
        note_session_opened(&info.endpoint, &agent.session_id);
    }
    let same_session = controller.session_id().as_deref() == Some(agent.session_id.as_str());
    let shown_space = controller
        .spaces
        .try_get_untracked()
        .unwrap_or_default()
        .into_iter()
        .find(|space| space.selected);
    let same_space = match (&agent.space_id, shown_space) {
        (Some(theirs), Some(shown)) => *theirs == shown.id,
        _ => true,
    };
    if !same_session || !same_space {
        let mut location = waiting_location(agent);
        if same_session && controller.is_view_only() {
            location = format!("{location}&{TERMINAL_VIEW_QUERY_KEY}={TERMINAL_VIEW_ONLY}");
        }
        actions.app_nav.open_terminal(&location);
        return;
    }
    let Some(tab) = agent.tab else {
        return;
    };
    let key = controller
        .tabs
        .try_get_untracked()
        .unwrap_or_default()
        .into_iter()
        .find(|entry| entry.index == tab.saturating_add(1))
        .map(|entry| entry.key);
    if let Some(key) = key {
        let (controller, pane) = (Arc::clone(controller), agent.pane_id);
        spawn_local(async move {
            controller.commit_pane(key, pane, false).await;
        });
    }
}
