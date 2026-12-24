//! The needs-you cards: a sticky notice at the stage's top right for each agent that blocks out of
//! sight, over every session of the connected server. The card plan is framework-free; the agents
//! come from the attention feature.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

use frust::{
    Component, EdgeInsets, Get, GetUntracked, Owner, Padding, RwSignal, Set, Update, View,
    component, text,
};
use frust_glyph::{ToastAnchor, ToastDismiss, ToastSpec, toast_host_with, toast_spec};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::AppState;
use crate::features::attention::di::{
    AttentionController, QuickReply, WaitingAgent, expect_attention_controller,
};
use crate::features::sessions::di::note_session_opened;
use crate::features::sessions::domain::entities::{Session, TabSummary};
use crate::features::terminal::di::{TerminalCommand, run_terminal_command};
use crate::features::terminal::domain::feed::LinkStatus;
use crate::routes::{
    Nav, TERMINAL_PANE_QUERY_KEY, TERMINAL_ROUTE, TERMINAL_SESSION_QUERY_KEY,
    TERMINAL_SPACE_QUERY_KEY, TERMINAL_TAB_QUERY_KEY, app_nav,
};

use super::mode::{StageMode, mode_of};
use super::navigator::model::AttachedView;
use super::navigator::source::NavigatorSource;
use super::shell::WorkbenchUi;
use super::switcher::view::live_endpoint;

pub const OPEN_LABEL: &str = "open pane";
pub const SEND_LABEL: &str = "send 1 \u{b7} yes";
pub const ESC_LABEL: &str = "esc";
pub const SWITCHER_LABEL: &str = "open switcher";
/// Cards shown at once; with more agents the oldest collapse into a `+N more` card.
pub const MAX_CARDS: usize = 3;
const MORE_KEY: &str = "needs-you-more";

/// What the stage shows of the attached session: the terminal's front tab, and the focus the
/// server lists for it. An agent in either place is in plain view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visible {
    pub session_id: String,
    pub tab: usize,
    pub pane: Option<u32>,
    pub listed: Option<(usize, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Agent(Box<WaitingAgent>),
    More(usize),
}

pub fn visible_focus(view: Option<&AttachedView>, sessions: &[Session]) -> Option<Visible> {
    let view = view?;
    let tab = view.tabs.iter().position(|tab| tab.is_active)?;
    let tabs = sessions
        .iter()
        .find(|session| session.id == view.session_id)
        .map(|session| session.layout.tabs_detail.as_slice())
        .unwrap_or_default();
    let focused = |tab: &TabSummary| tab.panes.iter().find(|pane| pane.focused).map(|p| p.id);
    Some(Visible {
        session_id: view.session_id.clone(),
        tab,
        pane: tabs.get(tab).and_then(focused),
        listed: tabs
            .iter()
            .position(|tab| tab.focused)
            .and_then(|at| focused(&tabs[at]).map(|pane| (at, pane))),
    })
}

impl Visible {
    fn shows(&self, waiting: &WaitingAgent) -> bool {
        if waiting.session_id != self.session_id {
            return false;
        }
        let in_front = waiting.tab.is_none_or(|tab| tab as usize == self.tab)
            && self.pane.is_none_or(|pane| pane == waiting.pane_id);
        let listed = self.listed.is_some_and(|(tab, pane)| {
            waiting.tab.is_some_and(|at| at as usize == tab) && waiting.pane_id == pane
        });
        in_front || listed
    }
}

/// Drops what is in plain view and what the user dismissed at this or a later change.
pub fn raised(
    waiting: Vec<WaitingAgent>,
    visible: Option<&Visible>,
    dismissed: &HashMap<String, u64>,
) -> Vec<WaitingAgent> {
    waiting
        .into_iter()
        .filter(|found| !visible.is_some_and(|visible| visible.shows(found)))
        .filter(|found| {
            dismissed
                .get(&found.key)
                .is_none_or(|seen| found.change_seq > *seen)
        })
        .collect()
}

/// Oldest first, the order the host takes: up to [`MAX_CARDS`] cards, else the two newest agents
/// and a `+N more` card for the rest, unless that count was dismissed.
pub fn plan(mut raised: Vec<WaitingAgent>, more_dismissed: Option<usize>) -> Vec<Plan> {
    if raised.len() <= MAX_CARDS {
        return raised
            .into_iter()
            .map(|b| Plan::Agent(Box::new(b)))
            .collect();
    }
    let rest = raised.len() - (MAX_CARDS - 1);
    let newest = raised.split_off(rest);
    let mut cards = Vec::new();
    if more_dismissed.is_none_or(|seen| rest > seen) {
        cards.push(Plan::More(rest));
    }
    cards.extend(newest.into_iter().map(|b| Plan::Agent(Box::new(b))));
    cards
}

fn location_for(waiting: &WaitingAgent) -> String {
    let id = utf8_percent_encode(&waiting.session_id, NON_ALPHANUMERIC);
    let mut location = format!("{TERMINAL_ROUTE}?{TERMINAL_SESSION_QUERY_KEY}={id}");
    if let Some(tab) = waiting.tab {
        location.push_str(&format!(
            "&{TERMINAL_TAB_QUERY_KEY}={tab}&{TERMINAL_PANE_QUERY_KEY}={}",
            waiting.pane_id
        ));
        if let Some(space) = &waiting.space_id {
            let space = utf8_percent_encode(space, NON_ALPHANUMERIC);
            location.push_str(&format!("&{TERMINAL_SPACE_QUERY_KEY}={space}"));
        }
    }
    location
}

/// What the user waved away; outlives a frame build.
#[derive(Clone, Copy)]
struct Dismissals {
    agents: RwSignal<HashMap<String, u64>>,
    more: RwSignal<Option<usize>>,
}

thread_local! {
    static CURRENT: Cell<Option<Dismissals>> = const { Cell::new(None) };
}

fn in_root_owner<T>(make: impl FnOnce() -> T) -> T {
    let Some(mut owner) = Owner::current() else {
        return make();
    };
    while let Some(parent) = owner.parent() {
        owner = parent;
    }
    owner.with(make)
}

impl Dismissals {
    fn ensure() -> Dismissals {
        if let Some(current) = CURRENT.get()
            && current.agents.try_get_untracked().is_some()
        {
            return current;
        }
        let made = in_root_owner(|| Dismissals {
            agents: RwSignal::new(HashMap::new()),
            more: RwSignal::new(None),
        });
        CURRENT.set(Some(made));
        made
    }

    fn dismiss(&self, key: &str, seq: u64) {
        self.agents.update(|map| {
            map.insert(key.to_string(), seq);
        });
    }
}

/// Mounted over the stage, below the palette and the inspector; draws nothing of its own.
pub struct NeedsYouHost {
    pub nav: Nav,
    pub ui: WorkbenchUi,
}

/// Height of one health band (the read-only notice, the link alert) the terminal draws at the top
/// of the stage body. The cards sit below it, so the band's action stays reachable.
pub const BAND_HEIGHT: f64 = 64.0;

/// How far the cards drop below the stage's top edge: one band per notice the terminal shows.
pub fn band_reserve(read_only: bool, link: Option<LinkStatus>) -> f64 {
    let link_band = matches!(
        link,
        Some(LinkStatus::Reconnecting | LinkStatus::Disconnected | LinkStatus::Closed)
    );
    BAND_HEIGHT * (usize::from(read_only) + usize::from(link_band)) as f64
}

pub fn needs_you_host(nav: &Nav, ui: WorkbenchUi, reserve: f64) -> impl View<AppState> + use<> {
    Padding(
        EdgeInsets {
            left: 0.0,
            top: reserve,
            right: 0.0,
            bottom: 0.0,
        },
        component(NeedsYouHost {
            nav: nav.clone(),
            ui,
        }),
    )
}

pub struct HostState {
    attention: Arc<AttentionController>,
}

type Specs = Vec<ToastSpec<HostState>>;

impl Component for NeedsYouHost {
    type State = HostState;

    fn init(&self) -> HostState {
        HostState {
            attention: expect_attention_controller(),
        }
    }

    fn build(&self, state: &mut HostState) -> impl View<HostState> {
        toast_host_with(self.cards(&state.attention))
            .anchor(ToastAnchor::TopRight)
            .max_visible(MAX_CARDS)
    }
}

impl NeedsYouHost {
    fn cards(&self, attention: &Arc<AttentionController>) -> Specs {
        let palette_open = self.ui.palette_open.get();
        let Some(source) = NavigatorSource::current() else {
            return Vec::new();
        };
        let sessions = source.sessions();
        attention.refresh(&sessions.controller);
        let waiting = attention.waiting(&sessions);
        if palette_open || waiting.is_empty() {
            return Vec::new();
        }
        let staged = mode_of(&self.nav.route_observer().path()) == Some(StageMode::Session);
        let view = if staged { source.attached.get() } else { None };
        let visible = visible_focus(view.as_ref(), &sessions.controller.sessions.get());
        let dismissals = Dismissals::ensure();
        let found = raised(waiting, visible.as_ref(), &dismissals.agents.get());
        plan(found, dismissals.more.get())
            .iter()
            .map(|card| match card {
                Plan::Agent(waiting) => agent_card(attention, dismissals, waiting),
                Plan::More(rest) => more_card(self.ui, dismissals, *rest),
            })
            .collect()
    }
}

fn dismissed_by_user(why: ToastDismiss) -> bool {
    matches!(why, ToastDismiss::User | ToastDismiss::Action)
}

fn agent_card(
    attention: &Arc<AttentionController>,
    dismissals: Dismissals,
    waiting: &WaitingAgent,
) -> ToastSpec<HostState> {
    attention.load_preview(waiting);
    let (key, seq) = (waiting.key.clone(), waiting.change_seq);
    let mut spec = toast_spec::<HostState>(format!(
        "{} \u{203a} {}",
        waiting.session_name, waiting.tab_name
    ))
    .title(format!("\u{25c6} {} needs you", waiting.kind))
    .sticky()
    .id(waiting.key.clone())
    .on_dismiss(move |_, why| {
        if dismissed_by_user(why) {
            dismissals.dismiss(&key, seq);
        }
    });
    if let Some(line) = waiting.line() {
        spec = spec.body(text(line).size(12.0).themed_mono_family());
    }
    let opened = waiting.clone();
    spec = spec.action(OPEN_LABEL, move |_| open_pane(&opened));
    for (label, reply) in [(SEND_LABEL, QuickReply::ONE), (ESC_LABEL, QuickReply::ESC)] {
        if waiting.replies.contains(&reply) {
            let answered = waiting.clone();
            spec = spec.action(label, move |state: &mut HostState| {
                state.attention.reply(&answered, reply)
            });
        }
    }
    spec
}

fn more_card(ui: WorkbenchUi, dismissals: Dismissals, rest: usize) -> ToastSpec<HostState> {
    toast_spec::<HostState>("more agents need you")
        .title(format!("+{rest} more"))
        .sticky()
        .id(MORE_KEY)
        .keep_open_on_action()
        .action(SWITCHER_LABEL, move |_| ui.palette_open.set(true))
        .on_dismiss(move |_, why| {
            if dismissed_by_user(why) {
                dismissals.more.set(Some(rest));
            }
        })
}

fn open_pane(waiting: &WaitingAgent) {
    if let Some(endpoint) = live_endpoint() {
        note_session_opened(&endpoint, &waiting.session_id);
    }
    let attached = NavigatorSource::current()
        .and_then(|source| source.attached.get_untracked())
        .is_some_and(|view| view.session_id == waiting.session_id);
    if attached
        && let Some(tab) = waiting.tab
        && run_terminal_command(TerminalCommand::FocusPane {
            tab,
            pane: waiting.pane_id,
        })
    {
        return;
    }
    app_nav().open_terminal(&location_for(waiting));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::attention::di::PanePreview;
    use crate::features::sessions::domain::entities::SessionBackend;

    fn blocked(pane: u32, seq: u64) -> WaitingAgent {
        WaitingAgent {
            key: format!("s#{pane}"),
            session_id: "s".to_string(),
            session_name: "s".to_string(),
            backend: SessionBackend::Herdr,
            space_id: None,
            tab: Some(0),
            tab_name: "work".to_string(),
            pane_id: pane,
            kind: "claude".to_string(),
            agent_name: None,
            summary: None,
            change_seq: seq,
            state_since_unix_s: None,
            preview: PanePreview::Unsupported,
            replies: Vec::new(),
        }
    }

    fn many(count: u32) -> Vec<WaitingAgent> {
        (0..count).map(|n| blocked(n, u64::from(n) + 1)).collect()
    }

    #[test]
    fn up_to_three_agents_get_a_card_each() {
        assert_eq!(plan(many(3), None).len(), 3);
        assert!(
            plan(many(1), None)
                .iter()
                .all(|c| matches!(c, Plan::Agent(_)))
        );
    }

    #[test]
    fn four_agents_show_the_two_newest_and_a_more_card() {
        let cards = plan(many(4), None);
        assert_eq!(cards.len(), 3);
        assert_eq!(cards[0], Plan::More(2));
        assert_eq!(cards[1], Plan::Agent(Box::new(blocked(2, 3))));
        assert_eq!(cards[2], Plan::Agent(Box::new(blocked(3, 4))));
        assert_eq!(plan(many(4), Some(2)).len(), 2);
        assert_eq!(plan(many(5), Some(2))[0], Plan::More(3));
    }

    #[test]
    fn a_dismissal_holds_until_the_change_seq_advances() {
        let held = HashMap::from([(blocked(0, 5).key, 5)]);
        assert!(raised(vec![blocked(0, 5)], None, &held).is_empty());
        assert_eq!(raised(vec![blocked(0, 6)], None, &held).len(), 1);
    }

    #[test]
    fn the_visible_focused_pane_raises_none() {
        let visible = Visible {
            session_id: "s".to_string(),
            tab: 0,
            pane: Some(1),
            listed: None,
        };
        let found = raised(many(3), Some(&visible), &HashMap::new());
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|f| f.pane_id != 1));
    }
}
