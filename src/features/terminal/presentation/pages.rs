//! The `/terminal` route page: [`terminal_page`] hosts a [`TerminalController`] and arranges
//! [`super::widgets`] around it. The app bar reaches [`open_session_sheet`] on a phone and
//! [`open_terminal_menu`] on a Tablet, where the tree docks beside the card.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use clean_signals_frust::{use_controller, use_failure_listener};
use frust::authoring::text::FontStyle;
use frust::authoring::{Point, Rect, Size, WindowInsets};
use frust::{
    AnyView, Axis, Component, CrossAxisAlignment, EdgeInsets, Either, EitherOf3, FlexView,
    GestureDetector, Get, GetUntracked, IconData, NavigatorController, Owner, Padding, PopResult,
    RwSignal, Set, SizedBox, SystemUiMode, View, WindowMetrics, any, column, component, container,
    flexible, icons, inflexible, on_cleanup, row, safe_area, set_system_ui_mode, spawn_local,
    stack, text, use_context,
};
use frust_glyph::{show_glyph_dialog, show_glyph_menu};

use crate::AppState;
use crate::connection::{
    CAP_MOUSE_INPUT, ConnectionController, expect_connection_controller, host_of,
};
use crate::failure::AppFailure;
use crate::features::attention::di::{AttentionController, expect_attention_controller};
use crate::features::sessions::di::{
    SharedSessionsRepository, all_agents_opener, expect_sessions_repository,
};
use crate::features::settings::di::{expect_preferences_repository, workbench_prefs};
use crate::features::terminal::data::feeds::demo_feed::DemoFeed;
use crate::features::terminal::di::{
    self, Holding, adopt_terminal, arrangement_swap_announced, expect_terminal_repository,
    park_terminal, register_mounted, stop_parked,
};
use crate::features::terminal::domain::entities::{
    AgentEntry, AttachedView, PaneEntry, ScrollStep, SplitDirection, TabEntry, TerminalChrome,
    TerminalCommand, TerminalFacts,
};
use crate::features::terminal::domain::feed::{LinkStatus, WheelKind};
use crate::responsive::{OnWorkbenchStage, Responsive};
use crate::routes::{Nav, app_nav};
use crate::ui::dialogs::name_input_dialog;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::SheetHandle;
use crate::ui::side_sheet::show_side_sheet;
use crate::ui::spacing;
use crate::ui::toasts::app_toasts;
use crate::ui::topbar::{BAR_HEIGHT, icon_button};

use super::actions::{AfterCommit, rail_view};
use super::chrome::{WRAP_PAD, dimmed, immersive_controls};
use super::controller::{LiveSession, TerminalController, pinch_opens_map, tab_shows_fullscreen};
use super::keybar;
use super::keyrail::{KeyRail, key_rail, locked_key_rail};
use super::mirrors::{HandOver, PaneMirrorSnapshot, PaneMirrors};
use super::pane_marks::{AreaCells, PaneGap};
use super::term;
use super::term::mirror_stage::{
    MirrorStageView, PaneTileView, StagePane, StageSeam, StageSpec, TileBody,
};
use super::widgets::agents_section::{
    AgentsData, FocusedPane, PressAgent, agents_section, tree_split,
};
use super::widgets::attention_host;
use super::widgets::card::{CardInk, card_body, pane_lines};
use super::widgets::hint::long_press_hint;
use super::widgets::link_strip::{
    empty_stage_body, link_strip, no_pane_body, phone_link_band, phone_read_only_band,
    read_only_band, workbench_link_band,
};
use super::widgets::new_tab_dialog::new_tab_dialog;
use super::widgets::pane_marks_view::{MarksInk, MarksSpec, PaneMarksView, now_unix_s};
use super::widgets::pane_menu::{
    PaneMenuChoice, PaneMenuFacts, close_grid_off_compact, pane_header, pane_menu,
    pane_menu_choice, show_pane_grid,
};
use super::widgets::rail::MiniActions;
use super::widgets::session_sheet::{close_dialogs_off_compact, show_session_sheet};
use super::widgets::side_sheet_tree::{
    PressMenu, RowTarget, TabPath, TreeActions, TreeData, TreeMode, TreeMutations,
    auto_expand_after_cascade, tree_body,
};
use super::widgets::status::{
    PanesControl, PhoneTitle, StatusOptions, TerminalMenuChoice, status_row, terminal_menu,
    terminal_menu_choice,
};
use super::widgets::util::{centered_row, h_gap, sized, stretch_column, v_gap};
use super::workbench_keybar::{BarSpec, ExitPress, STAGE_FOOT, workbench_key_bar};

/// `setTimeout(closeSheet, 260)` in the mock: the selection visibly moves before the sheet closes.
pub(super) const SHEET_CLOSE_DELAY: std::time::Duration = std::time::Duration::from_millis(260);

const SHEET_TITLE: &str = "panes & tabs";
const FOOTER_RENAME_LABEL: &str = "Rename session";
const FOOTER_DETACH_LABEL: &str = "Detach session";
const FOOTER_TIP: &str = "hold a row to rename";

const RENAME_TITLE: &str = "Rename session";
const CREATE_SPACE_TITLE: &str = "New space";
const RENAME_SPACE_TITLE: &str = "Rename space";
const RENAME_TAB_TITLE: &str = "Rename tab";
const RENAME_PANE_TITLE: &str = "Rename pane";
const DETACHED_TOAST: &str = "detached";
/// The sheet has no disabled row state, so a row a read-only credential may not use says this.
const READ_ONLY_TOAST: &str = "read-only session";

/// The stage's padding around the pane frames, as the design's `padding:14px 8px 6px`.
const STAGE_PAD_SIDE_PX: f64 = 8.0;
const STAGE_PAD_TOP_PX: f64 = 14.0;
const STAGE_PAD_BOTTOM_PX: f64 = 6.0;

/// The grid's inset from the page: the stage padding, then `inset` inside the frame.
pub(super) fn workbench_grid_insets(inset: PaneGap) -> EdgeInsets {
    EdgeInsets {
        left: STAGE_PAD_SIDE_PX + inset.side,
        top: STAGE_PAD_TOP_PX + inset.top,
        right: STAGE_PAD_SIDE_PX + inset.side,
        bottom: STAGE_PAD_BOTTOM_PX + inset.bottom,
    }
}

/// A gutter the stage animates to zero with `WRAP_PAD`, not a wider `WRAP_PAD`.
const WIDE_WRAP_PAD_PX: f64 = 22.0;

const _: () = assert!(WIDE_WRAP_PAD_PX > WRAP_PAD);

/// A `Component` under [`AppState`], so its `init` runs under a real reactive `Owner`.
pub fn terminal_page(overlays: NavigatorController<AppState>) -> impl View<AppState> {
    component(TerminalScreen { overlays })
}

pub struct TerminalScreen {
    overlays: NavigatorController<AppState>,
}

/// `live`'s `Rc`-backed seams cannot live on the controller, so they live here.
pub struct TerminalState {
    pub actions: Actions,
    /// `Some` from the first `build` that observes `TerminalController::live`, never `None` again.
    pub(super) live: Option<Rc<LiveSession>>,
    /// The phone's key rail, kept across the rail's own mounts.
    pub rail: KeyRail,
    holding: Rc<Holding>,
    /// A session adopted from another page, taken by the first `build`.
    adopted: Option<Rc<LiveSession>>,
    /// What the mirror stage's last layout decided.
    stage: StageSeam,
    /// Bumped after a layout moved the grid's cells, so the next build forwards the resize.
    stage_sized: RwSignal<u64>,
    /// Whether the last build drew the mirror stage.
    mirrored: bool,
}

impl Drop for TerminalState {
    /// An arrangement swap parks the live state for the remounted page; any other unmount stops it.
    fn drop(&mut self) {
        if self.holding.owner.borrow().is_none() {
            return;
        }
        if arrangement_swap_announced() {
            park_terminal(Rc::clone(&self.holding));
        } else {
            stop_parked(&self.holding);
        }
    }
}

/// A child of the root owner, so it outlives the page that created it until stopped.
fn detached_owner() -> Owner {
    let Some(mut owner) = Owner::current() else {
        return Owner::new();
    };
    while let Some(parent) = owner.parent() {
        owner = parent;
    }
    owner.child()
}

/// One cloneable bundle: overlay pages get `&mut AppState` and cannot see [`TerminalState`].
/// Published in a `thread_local!` for the app bar, since `provide_context` needs `Send + Sync`.
#[derive(Clone)]
pub struct Actions {
    pub(super) id: u64,
    pub overlays: NavigatorController<AppState>,
    pub app_nav: Nav,
    pub controller: Arc<TerminalController>,
    pub connection: Arc<ConnectionController>,
    /// Resolved in `init`: a press handler has no owner to look it up from.
    pub(super) sessions: SharedSessionsRepository,
    pub(super) attention: Arc<AttentionController>,
    /// Opens the list of every session's agents; `None` when no list sits under this page.
    pub(super) all_agents: Option<Rc<dyn Fn()>>,
    /// Shared by every clone, so one mount leaves `/terminal` at most once.
    detaching: Rc<Cell<bool>>,
    /// A shared cell: `Actions` is cloned into [`TERMINAL_CHROME`] before any `LiveSession` exists.
    live_probe: Rc<RefCell<Option<LiveProbe>>>,
    grid_hooks: Rc<RefCell<Option<GridHooks>>>,
    pub(super) tablet: Rc<Cell<bool>>,
    menu_anchor: Rc<Cell<Rect>>,
    /// The window metrics the last build read: what the stage handed this page.
    seen_metrics: Rc<Cell<Option<WindowMetrics>>>,
    /// The tab whose focused pane is zoomed over its mirrors.
    zoomed: RwSignal<Option<String>>,
}

#[derive(Clone)]
pub struct LiveProbe {
    pub emulator: term::SharedEmulator,
    /// `None` on a real `muxrd` session.
    pub feed: Option<Rc<RefCell<DemoFeed>>>,
    pub selection: term::SelectionSeam,
    /// How many times the link band's Retry reached the session.
    pub retries: Rc<Cell<u32>>,
    /// The session's pane mirrors, for a suite to tick: a demo replay has no pump that would.
    pub mirrors: Rc<RefCell<PaneMirrors>>,
}

pub fn debug_live_probe() -> Option<LiveProbe> {
    TERMINAL_CHROME.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|actions| actions.live_probe.borrow().clone())
    })
}

/// The metrics the mounted page last built under.
pub fn debug_page_metrics() -> Option<WindowMetrics> {
    TERMINAL_CHROME.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|actions| actions.seen_metrics.get())
    })
}

#[derive(Clone, Default)]
pub struct GridHooks {
    /// `None` on a pane-attached backend, whose single-pane stream has nothing a tap could focus.
    pub on_content_tap: Option<term::ContentTapSink>,
    pub on_wheel: Option<term::WheelSink>,
    /// `None` on a pane-attached backend or a read-only credential; see [`resolve_pinch_target`].
    pub on_pinch: Option<term::PinchSink>,
}

pub fn debug_grid_hooks() -> Option<GridHooks> {
    TERMINAL_CHROME.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|actions| actions.grid_hooks.borrow().clone())
    })
}

thread_local! {
    static DEMO_COPY_SINK: RefCell<Option<term::CopySink>> = const { RefCell::new(None) };
}

pub fn set_demo_copy_sink(sink: Option<term::CopySink>) {
    DEMO_COPY_SINK.with(|cell| *cell.borrow_mut() = sink);
}

fn demo_copy_sink() -> Option<term::CopySink> {
    DEMO_COPY_SINK.with(|cell| cell.borrow().clone())
}

thread_local! {
    /// Tagged with the mount's [`Actions::id`] so a cleanup withdraws only its own entry: an
    /// incoming page builds before the outgoing one tears down.
    static TERMINAL_CHROME: RefCell<Option<Actions>> = const { RefCell::new(None) };
}

static NEXT_CHROME_ID: AtomicU64 = AtomicU64::new(1);

/// Not `#[cfg(test)]`: the integration test binaries read it.
pub fn debug_controller() -> Option<Arc<TerminalController>> {
    TERMINAL_CHROME.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|actions| Arc::clone(&actions.controller))
    })
}

thread_local! {
    /// The mounted terminal pages by [`Actions::id`], newest last. A page stacked under another
    /// stays mounted and keeps rebuilding, but only the newest owns the navigator's attached view.
    static MOUNT_ORDER: RefCell<Vec<(u64, Arc<TerminalController>)>> =
        const { RefCell::new(Vec::new()) };
}

/// Every mounted terminal page's controller, oldest first; for the integration suites.
#[doc(hidden)]
pub fn mounted_controllers_for_tests() -> Vec<Arc<TerminalController>> {
    MOUNT_ORDER.with(|order| {
        order
            .borrow()
            .iter()
            .map(|(_, controller)| Arc::clone(controller))
            .collect()
    })
}

pub(super) fn is_top_mount(id: u64) -> bool {
    MOUNT_ORDER.with(|order| order.borrow().last().is_some_and(|(top, _)| *top == id))
}

/// Publishes the attached session's tabs through [`crate::features::terminal::di`]; nothing
/// happens while no workbench frame listens, nor while a newer terminal covers this mount.
fn publish_attached_view(mount: u64, controller: &TerminalController, tabs: &[TabEntry]) {
    if !is_top_mount(mount) {
        return;
    }
    let Some(session_id) = controller.session_id() else {
        return;
    };
    di::publish_attached_view(AttachedView::from_terminal_tabs(&session_id, tabs));
}

/// Takes `mount` off the order; the terminal it uncovered publishes again.
fn leave_mount_order(mount: u64) {
    let was_top = is_top_mount(mount);
    let below = MOUNT_ORDER.with(|order| {
        let mut order = order.borrow_mut();
        order.retain(|(id, _)| *id != mount);
        order.last().cloned()
    });
    if let (true, Some((id, controller))) = (was_top, below) {
        let tabs = controller.tabs.get_untracked();
        publish_attached_view(id, &controller, &tabs);
    }
}

/// Only this mount's own publication: a successor terminal may already have published.
fn withdraw_attached_view(session_id: &Option<String>) {
    di::withdraw_attached_view(session_id.as_deref());
}

/// `None` unless a terminal is mounted on a session.
pub fn terminal_facts() -> Option<TerminalFacts> {
    let actions = TERMINAL_CHROME.with(|cell| cell.borrow().clone())?;
    let controller = &actions.controller;
    controller.session_id()?;
    Some(TerminalFacts {
        read_only: actions.read_only_untracked(),
        pane_attached: controller.is_pane_attached(),
        has_pane: controller.pane_in_front().is_some(),
    })
}

/// `None` unless a terminal is mounted on a session. Tracked: read in a build, it wakes that build
/// when the terminal's tabs, agents, link or key bar move.
pub fn terminal_chrome() -> Option<TerminalChrome> {
    let actions = TERMINAL_CHROME.with(|cell| cell.borrow().clone())?;
    let controller = &actions.controller;
    controller.session_id()?;
    let pane_ordinal = controller.stage_pane_ordinal();
    Some(TerminalChrome {
        read_only: actions.read_only(),
        tabs: controller.tab_chips(),
        crumbs: controller.stage_crumb_labels(),
        pane_ordinal,
        grid: controller.grid_size(),
        key_bar_visible: controller.key_bar_visible.get(),
        immersive: controller.fullscreen.get(),
        link: controller.link.get(),
    })
}

/// `false` when no terminal is mounted. Verbs run detached; their outcome is the controller's own.
pub fn run_terminal_command(command: TerminalCommand) -> bool {
    let Some(actions) = TERMINAL_CHROME.with(|cell| cell.borrow().clone()) else {
        return false;
    };
    let controller = Arc::clone(&actions.controller);
    match command {
        TerminalCommand::NewTab => actions.open_new_tab_dialog(),
        TerminalCommand::RenameSession => actions.open_rename_dialog(),
        TerminalCommand::Detach => actions.detach(),
        TerminalCommand::SplitRight => spawn_local(async move {
            controller.split(SplitDirection::Right).await;
        }),
        TerminalCommand::SplitDown => spawn_local(async move {
            controller.split(SplitDirection::Down).await;
        }),
        // herdr and rex have no server zoom: with mirrors up it is this screen's own view.
        TerminalCommand::ZoomPane if actions.can_zoom_locally() => actions.toggle_local_zoom(),
        TerminalCommand::ZoomPane => spawn_local(async move {
            controller.zoom_focused_pane().await;
        }),
        TerminalCommand::FloatPane => spawn_local(async move {
            controller.toggle_focused_pane_floating().await;
        }),
        TerminalCommand::ClosePane => spawn_local(async move {
            controller.close_focused_pane().await;
        }),
        TerminalCommand::NextPane => spawn_local(async move {
            controller.focus_next_pane().await;
        }),
        TerminalCommand::PreviousPane => spawn_local(async move {
            controller.focus_previous_pane().await;
        }),
        TerminalCommand::GoToTab(n) => spawn_local(async move {
            controller.go_to_tab_index(n).await;
        }),
        TerminalCommand::GoToTabIndex(index) => spawn_local(async move {
            controller.go_to_tab_numbered(index).await;
        }),
        TerminalCommand::FocusPane { tab, pane } => spawn_local(async move {
            // `TabEntry::index` is the 1-based position; a `tab` is the 0-based one.
            let key = controller
                .tabs
                .get_untracked()
                .into_iter()
                .find(|entry| entry.index == tab.saturating_add(1))
                .map(|entry| entry.key);
            if let Some(key) = key {
                controller.commit_pane(key, pane, false).await;
            }
        }),
        TerminalCommand::RenameTab(index) => {
            let tabs = controller.tabs.get_untracked();
            if let Some(tab) = tabs.iter().find(|tab| tab.index as usize == index) {
                actions.open_rename_tab_dialog(tab.tab_id, &tab.label);
            }
        }
        TerminalCommand::RenameActiveTab => {
            if let Some(tab) = controller.active_tab_entry() {
                actions.open_rename_tab_dialog(tab.tab_id, &tab.label);
            }
        }
        TerminalCommand::ToggleKeyBar => {
            let visible = &controller.key_bar_visible;
            visible.set(!visible.get_untracked());
        }
        TerminalCommand::ToggleImmersive => actions.toggle_fullscreen(),
    }
    true
}

/// The Tablet's bar menu; a press with no Tablet terminal mounted is ignored.
pub fn open_terminal_menu(_state: &mut AppState) {
    let actions = TERMINAL_CHROME.with(|cell| cell.borrow().clone());
    if let Some(actions) = actions.filter(|actions| actions.tablet.get()) {
        actions.open_terminal_menu();
    }
}

/// The tree sheet has no entry point left in the app; its suites open it here.
#[doc(hidden)]
pub fn open_tree_sheet_for_tests(_state: &mut AppState) {
    if let Some(actions) = TERMINAL_CHROME.with(|cell| cell.borrow().clone()) {
        actions.open_tree_sheet();
    }
}

/// What the phone's bar names; `None` without a mounted terminal. Tracked.
pub(crate) fn phone_title() -> Option<PhoneTitle> {
    let actions = TERMINAL_CHROME.with(|cell| cell.borrow().clone())?;
    let controller = &actions.controller;
    if !controller.signals_alive() {
        return None;
    }
    let tabs = controller.tabs.get();
    let active = controller.active_tab.get();
    let session = controller
        .session_name
        .get()
        .or_else(|| controller.session_id());
    Some(PhoneTitle::new(session, &tabs, &active))
}

/// The phone bar's pill for the agents waiting outside the pane on screen. Tracked.
pub(crate) fn phone_needs_you_pill() -> Option<AnyView<AppState>> {
    let actions = TERMINAL_CHROME.with(|cell| cell.borrow().clone())?;
    attention_host::needs_you_pill_of(&actions)
}

/// Opens the session sheet over the mounted terminal; a press with none mounted is ignored.
pub fn open_session_sheet(_state: &mut AppState) {
    if let Some(actions) = TERMINAL_CHROME.with(|cell| cell.borrow().clone()) {
        show_session_sheet(&actions);
    }
}

impl Component for TerminalScreen {
    type State = TerminalState;

    fn init(&self) -> TerminalState {
        // App-scoped handles resolve here, never in a press handler.
        let app_nav = app_nav();
        // Read in `init`, the one moment `Nav::param` is exact.
        let session = app_nav.param(crate::routes::TERMINAL_SESSION_QUERY_KEY);
        let tab = app_nav
            .param(crate::routes::TERMINAL_TAB_QUERY_KEY)
            .and_then(|value| value.parse::<u32>().ok());
        let pane = app_nav
            .param(crate::routes::TERMINAL_PANE_QUERY_KEY)
            .and_then(|value| value.parse::<u32>().ok());
        let space = app_nav
            .param(crate::routes::TERMINAL_SPACE_QUERY_KEY)
            .filter(|value| !value.is_empty());
        let view_only = app_nav
            .param(crate::routes::TERMINAL_VIEW_QUERY_KEY)
            .is_some_and(|value| value == crate::routes::TERMINAL_VIEW_ONLY);
        let placement = app_nav.placement();
        let adopted = adopt_terminal(&session, placement);
        let swapped_in = adopted.is_some();
        let (owner, controller, adopted_live) = match adopted {
            Some((owner, held)) => (
                owner,
                Arc::clone(&held.controller),
                held.live.borrow_mut().take(),
            ),
            None => {
                let owner = detached_owner();
                let controller = owner.with(|| {
                    use_controller::<TerminalController, AppFailure>(move || {
                        TerminalController::new(
                            expect_terminal_repository(),
                            expect_sessions_repository(),
                            expect_preferences_repository(),
                            session.clone(),
                        )
                    })
                });
                controller.set_attach_target_in_space(space, tab, pane);
                controller.set_view_only(view_only);
                (owner, controller, None)
            }
        };

        use_failure_listener(controller.core().failures(), |failure: AppFailure| {
            app_toasts().raise(&failure);
        });

        // The one mock-vs-live decision: a session id with a live client mounts the grid from the start.
        let connection = expect_connection_controller();
        if !swapped_in && controller.session_id().is_some() && connection.client().is_some() {
            controller.attach_live();
        }

        // A narrow stage reads as a phone by its size, so the stage marker counts beside the class.
        let on_stage = OnWorkbenchStage::of(use_context());
        let tablet = on_stage || Responsive::of(use_context::<WindowMetrics>()).is_tablet();
        controller.set_docked(tablet);

        // The empty stage has no session whose workspace could load; asking would only fail.
        let empty_stage = on_stage && controller.session_id().is_none();
        if !swapped_in && !empty_stage {
            let first_load = Arc::clone(&controller);
            spawn_local(async move { first_load.load().await });
        }

        let actions = Actions {
            id: NEXT_CHROME_ID.fetch_add(1, Ordering::Relaxed),
            overlays: self.overlays.clone(),
            app_nav,
            controller,
            connection,
            sessions: expect_sessions_repository(),
            attention: expect_attention_controller(),
            all_agents: all_agents_opener(&self.overlays),
            detaching: Rc::new(Cell::new(false)),
            live_probe: Rc::new(RefCell::new(None)),
            grid_hooks: Rc::new(RefCell::new(None)),
            tablet: Rc::new(Cell::new(tablet)),
            menu_anchor: Rc::new(Cell::new(Rect::ZERO)),
            seen_metrics: Rc::new(Cell::new(None)),
            zoomed: RwSignal::new(None),
        };
        TERMINAL_CHROME.with(|cell| *cell.borrow_mut() = Some(actions.clone()));
        MOUNT_ORDER.with(|order| {
            order
                .borrow_mut()
                .push((actions.id, Arc::clone(&actions.controller)));
        });

        let watching = Arc::new(AtomicBool::new(true));
        attention_host::watch(&actions, expect_preferences_repository(), &watching);
        on_cleanup(move || watching.store(false, Ordering::SeqCst));

        // `on_cleanup` needs `Send + Sync`, which the `Rc`-backed `Nav` cannot satisfy.
        let bar_fullscreen = actions.app_nav.fullscreen();
        let id = actions.id;
        let session_id = actions.controller.session_id();
        on_cleanup(move || {
            // Leaving fullscreen set would strand a hidden bar on the route below.
            bar_fullscreen.set(false);
            // Every non-collapse exit unmounts here; unconditional costs only a no-op poll.
            restore_system_ui();
            TERMINAL_CHROME.with(|cell| {
                let mut published = cell.borrow_mut();
                if published.as_ref().is_some_and(|actions| actions.id == id) {
                    *published = None;
                }
            });
            withdraw_attached_view(&session_id);
            leave_mount_order(id);
        });

        let hint = Arc::clone(&actions.controller);
        spawn_local(async move { hint.load_long_press_hint().await });

        let holding = Rc::new(Holding {
            session: actions.controller.session_id(),
            placement,
            owner: RefCell::new(Some(owner)),
            controller: Arc::clone(&actions.controller),
            live: RefCell::new(adopted_live.clone()),
            born: Cell::new(0),
        });
        register_mounted(&holding);
        let rail = KeyRail::new().with_session(actions.clone());
        TerminalState {
            actions,
            live: None,
            rail,
            holding,
            adopted: adopted_live,
            stage: StageSeam::default(),
            stage_sized: RwSignal::new(0),
            mirrored: false,
        }
    }

    /// [`LiveSession`] is built once, lazily, here: `build` runs under the screen's `Owner`, which
    /// binds the pump's `on_cleanup`; a press handler has no owner on desktop.
    fn build(&self, state: &mut TerminalState) -> impl View<TerminalState> {
        let controller = Arc::clone(&state.actions.controller);

        // Tracked, so whichever entry flipped `live` wakes this rebuild.
        let entering = controller.live.get() && state.live.is_none();
        if entering {
            let session = match state.adopted.take() {
                Some(session) => session,
                None => {
                    let owner = state.holding.owner.borrow().clone();
                    let entered = match owner {
                        Some(owner) => owner
                            .with(|| LiveSession::enter(&controller, &state.actions.connection)),
                        None => LiveSession::enter(&controller, &state.actions.connection),
                    };
                    Rc::new(entered)
                }
            };
            *state.holding.live.borrow_mut() = Some(Rc::clone(&session));
            *state.actions.live_probe.borrow_mut() = Some(LiveProbe {
                emulator: Rc::clone(&session.emulator),
                feed: session.feed.demo().map(Rc::clone),
                selection: session.selection.clone(),
                retries: Rc::clone(&session.retries),
                mirrors: Rc::clone(&session.mirrors),
            });

            let on_content_tap: Option<term::ContentTapSink> = if controller.is_pane_attached() {
                None
            } else {
                let controller = Arc::clone(&controller);
                let missed = Rc::new(Cell::new(false));
                let sink: term::ContentTapSink = Rc::new(move |col: u32, row: u32| {
                    // A toggle in flight owns the layout: focusing now would leave fullscreen.
                    if controller.fullscreen_toggle_in_flight() {
                        return true;
                    }
                    let resolved = controller
                        .effective_tab_entry()
                        .and_then(|tab| resolve_tap_action(&tab, col, row));
                    let Some((pane_id, is_plugin)) = resolved else {
                        // An empty or stale layout snapshot misses every tap, so the first miss of a mount re-reads
                        // the layout once.
                        if !missed.replace(true) {
                            let controller = Arc::clone(&controller);
                            spawn_local(async move { controller.reload_tabs().await });
                        }
                        // Nothing to focus: the tap is on the current pane, so raise the keyboard.
                        return true;
                    };
                    let controller = Arc::clone(&controller);
                    spawn_local(async move {
                        controller.focus_pane_from_tap(pane_id, is_plugin).await;
                    });
                    // A focus-moving tap is pointing, not typing: no keyboard.
                    false
                });
                Some(sink)
            };
            let on_wheel: term::WheelSink = {
                let controller = Arc::clone(&controller);
                let connection = Arc::clone(&state.actions.connection);
                let feed = session.feed_handle();
                Rc::new(move |up: bool, col: u32, row: u32| {
                    let kind = if up { WheelKind::Up } else { WheelKind::Down };
                    let has_mouse_input = connection
                        .server_info
                        .get_untracked()
                        .is_some_and(|info| info.supports(CAP_MOUSE_INPUT));
                    let active_tab = controller.active_tab_entry();
                    match resolve_wheel_route(has_mouse_input, active_tab.as_ref()) {
                        WheelRoute::Mouse => feed.borrow().send_mouse(kind, col, row),
                        WheelRoute::Scroll { pane_id, is_plugin } => {
                            let controller = Arc::clone(&controller);
                            let direction = match kind {
                                WheelKind::Up => ScrollStep::Up,
                                WheelKind::Down => ScrollStep::Down,
                            };
                            spawn_local(async move {
                                controller
                                    .scroll_pane_from_wheel(pane_id, is_plugin, direction)
                                    .await;
                            });
                        }
                        WheelRoute::Drop => {}
                    }
                })
            };
            // Read-only is fixed for the mount, so this untracked read is the whole gate.
            let fullscreen_blocked =
                controller.is_pane_attached() || state.actions.read_only_untracked();
            let map_pinch = OnWorkbenchStage::of(use_context())
                || (Responsive::of(use_context::<WindowMetrics>()).is_tablet()
                    && workbench_prefs().enabled);
            let on_pinch: Option<term::PinchSink> = if fullscreen_blocked && !map_pinch {
                None
            } else {
                let controller = Arc::clone(&controller);
                let selection = session.selection.clone();
                Some(Rc::new(
                    move |intent: term::PinchIntent, focal: frust::authoring::Point| {
                        let tab = controller.effective_tab_entry();
                        if map_pinch
                            && intent == term::PinchIntent::ExitFullscreen
                            && pinch_opens_map(tab.as_ref())
                        {
                            crate::ui::feedback::tick();
                            crate::routes::open_map();
                            return;
                        }
                        if fullscreen_blocked {
                            return;
                        }
                        let Some(cell) = selection.cell_at(focal) else {
                            return;
                        };
                        let Some(tab) = tab else {
                            return;
                        };
                        let Some((pane_id, is_plugin)) =
                            resolve_pinch_target(&tab, intent, cell.col.into(), cell.row.into())
                        else {
                            return;
                        };
                        crate::ui::feedback::tick();
                        let controller = Arc::clone(&controller);
                        spawn_local(async move {
                            controller
                                .toggle_pane_fullscreen_from_pinch(pane_id, is_plugin)
                                .await;
                        });
                    },
                ))
            };
            *state.actions.grid_hooks.borrow_mut() = Some(GridHooks {
                on_content_tap,
                on_wheel: Some(on_wheel),
                on_pinch,
            });

            state.live = Some(session);
        }
        // Tracked: a pick in the no-pane state asks for the fresh attach this answers.
        let revive_requests = controller.revive_requests.get();
        if let Some(session) = state.live.as_ref() {
            session.revive_to(revive_requests);
        }
        // The app-side `SIGWINCH`: forward the size the previous layout recorded, if it changed.
        if let Some(session) = state.live.as_ref()
            && let Some((cols, rows)) = session.emulator.borrow_mut().take_pending_resize()
        {
            session.resize(cols, rows);
        }

        let lines = controller.lines.get();
        let epoch = controller.reveal_epoch.get();
        let fullscreen = controller.fullscreen.get();
        let tabs = controller.tabs.get();
        let active = controller.active_tab.get();
        // Tracked, so an agent change republishes with the tabs.
        let _ = controller.agents.get();
        publish_attached_view(state.actions.id, &controller, &tabs);
        let title = active_title(&tabs, &active);
        let link = controller.link.get();
        let pane_gone = link == Some(LinkStatus::PaneGone);
        publish_grid(
            &controller,
            state.live.as_ref().map(|live| live.grid_size()),
        );
        // Gates every control read-only refuses and puts the grid in its no-byte read-only mode.
        let read_only = state.actions.read_only();

        let theme = active_theme();
        let colors = Palette::from_theme(&theme);
        let ink = CardInk::from_theme(&theme);

        // The gutters go to the stage, which animates them to zero itself.
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        // The workbench frame mounts only for the preference on a tablet-class window, but its
        // stage can be narrow enough to read as a phone.
        let on_stage = OnWorkbenchStage::of(use_context());
        let tablet = on_stage || responsive.is_tablet();
        let workbench = on_stage || (tablet && workbench_prefs().enabled);
        let empty_stage = on_stage && controller.session_id().is_none();
        state.actions.tablet.set(tablet);
        close_dialogs_off_compact(&state.actions, tablet);
        close_grid_off_compact(&state.actions.overlays, state.actions.owner(), tablet);
        // With the attach's pane nowhere in the layout, the single grid stays.
        let mirrors = (workbench && !pane_gone && state.live.is_some())
            .then(|| controller.pane_mirrors.get())
            .filter(|snapshot| snapshot.panes.iter().any(|pane| pane.attached));
        let mirrored = mirrors.is_some();
        // Read so a layout that moved the cells wakes the build that forwards the new size.
        let _ = state.stage_sized.get();
        if state.mirrored && !mirrored {
            // Runs after this frame's layout, which gives the single grid its size back.
            bump(state.stage_sized);
        }
        state.mirrored = mirrored;
        if let Some(metrics) = use_context::<WindowMetrics>() {
            state.actions.menu_anchor.set(bar_trailing_slot(&metrics));
            state.actions.seen_metrics.set(Some(metrics));
        }
        if controller.set_docked(tablet) {
            let controller = Arc::clone(&controller);
            spawn_local(async move {
                if tablet {
                    controller.settle_rest();
                } else {
                    controller.reset_browse();
                }
            });
        }
        let inset = if workbench {
            PaneGap::of(controller.pane_inset_px.get())
        } else {
            PaneGap::NONE
        };
        let body = match state.live.as_ref() {
            Some(_) if pane_gone => EitherOf3::C(Either::Left(no_pane_body(!tablet))),
            Some(session) => {
                // Tracked: the pump's one write per wake repaints the live pane.
                let generation = session.generation.get();
                let mut grid = term::terminal_grid(
                    Rc::clone(&session.emulator),
                    generation,
                    term::terminal_palette(&theme),
                    controller.font_size.get(),
                )
                .cursor(controller.cursor_style.get())
                .font_family(controller.font_family.get())
                .label(title.clone())
                .input(session.input.clone())
                .read_only(read_only)
                .selection(session.selection.clone());
                if mirrored {
                    grid = grid.pinned(state.stage.interactive_pin());
                }
                let mut pinch = None;
                if let Some(hooks) = state.actions.grid_hooks.borrow().clone() {
                    if let Some(sink) = hooks.on_content_tap {
                        grid = grid.on_content_tap(sink);
                    }
                    if let Some(sink) = hooks.on_wheel {
                        grid = grid.on_wheel(sink);
                    }
                    pinch = hooks.on_pinch;
                }
                let mut chip = term::copy_chip(session.selection.clone());
                if let Some(sink) = demo_copy_sink() {
                    chip = chip.copy_sink(sink);
                }
                // The workbench stage and the phone have the menu; a plain tablet keeps the chip.
                session
                    .selection
                    .set_pane_menu((workbench || !tablet).then(|| {
                        let actions = state.actions.clone();
                        Rc::new(move |selection: &term::SelectionSeam, at: Point| {
                            actions.open_pane_menu(at, selection);
                        }) as term::PaneMenuSink
                    }));
                let surface =
                    term::terminal_surface_with_pinch(session.selection.clone(), grid, chip, pinch);
                if workbench {
                    let tab = controller.effective_tab_entry();
                    let spec = MarksSpec {
                        tab_fullscreen: tab.as_ref().is_some_and(tab_shows_fullscreen),
                        floating_visible: tab
                            .as_ref()
                            .is_some_and(|tab| tab.floating_panes_visible),
                        panes: tab.map(|tab| tab.panes).unwrap_or_default(),
                        pane_attached: controller.is_pane_attached(),
                        inset,
                        dim: link == Some(LinkStatus::Reconnecting),
                        now_unix_s: now_unix_s(),
                        ink: MarksInk::from_palette(&colors),
                    };
                    if let Some(snapshot) = mirrors.as_ref() {
                        let stage = mirror_stage(state, session, snapshot, surface, spec);
                        EitherOf3::A(any(stage))
                    } else {
                        let marks = PaneMarksView {
                            seam: session.selection.clone(),
                            spec,
                            placed: None,
                        };
                        EitherOf3::A(any(stack().child(surface).child(marks)))
                    }
                } else {
                    EitherOf3::A(surface)
                }
            }
            None if empty_stage => EitherOf3::C(Either::Right(empty_stage_body())),
            None => EitherOf3::B(card_body(lines, epoch, &ink)),
        };

        let page: AnyView<TerminalState> = if workbench {
            let schedule = controller.reconnect.get();
            let mut column_children = Vec::new();
            if read_only && !empty_stage {
                column_children.push(inflexible(read_only_band()));
            }
            if let Some(band) = workbench_link_band(link, schedule) {
                column_children.push(inflexible(band));
            }
            column_children.push(flexible(
                1,
                // The pane's title stays readable to assistive tech though no row draws it.
                frust::Padding(
                    // Each mirrored frame insets its own content.
                    workbench_grid_insets(if mirrored { PaneGap::NONE } else { inset }),
                    frust::semantics(body).value(title.clone()),
                ),
            ));
            any(container(
                FlexView::new(Axis::Vertical, column_children)
                    .cross_axis(CrossAxisAlignment::Stretch),
            )
            .fill(colors.void))
        } else if !tablet {
            // Tracked, so the card goes the moment the flag is set.
            let unseen = controller.long_press_hint_unseen();
            let attached = state.live.as_ref().is_some_and(|session| match link {
                Some(status) => status == LinkStatus::Connected,
                // The fixture replay reports no link.
                None => session.feed.demo().is_some(),
            });
            let hint = unseen && attached && !read_only;
            any(phone_page(
                state,
                PhoneSurface {
                    body: any(body),
                    title,
                    link,
                    read_only,
                    fullscreen,
                    pane_gone,
                    hint,
                },
                &colors,
                &ink,
            ))
        } else {
            let crumbs = if tablet && responsive.is_full() {
                controller.crumb_labels()
            } else {
                Vec::new()
            };
            let panes = (fullscreen && !tablet).then(|| {
                PanesControl::new(|state: &mut TerminalState| state.actions.open_sheet())
                    .with_attention(controller.has_blocked_agent())
            });
            let mut card_children = vec![inflexible(status_row(
                &title,
                &crumbs,
                StatusOptions {
                    fullscreen,
                    read_only,
                    panes,
                },
                &colors,
                &ink,
                toggle_fullscreen,
            ))];
            if let Some(strip) = link_strip(link, &colors, &ink) {
                card_children.push(inflexible(strip));
            }
            card_children.push(flexible(1, body));

            // A Tablet window is always past the wide clamp.
            let gutters = EdgeInsets::all(WIDE_WRAP_PAD_PX - WRAP_PAD);
            let card = FlexView::new(Axis::Vertical, card_children)
                .cross_axis(CrossAxisAlignment::Stretch);

            let stage =
                super::chrome::terminal_stage(card, fullscreen, gutters, ink.card, ink.card_border);

            // Outside the stage, so the bar band never flashes the shell's clear colour.
            let page = container(stage).fill(colors.void);
            let mini = fullscreen || !responsive.is_full();
            let rail = rail_view(&state.actions, mini, fullscreen, read_only, link);
            any(row()
                .child(rail)
                .flex(1, page)
                .cross_axis(CrossAxisAlignment::Stretch))
        };

        match state.live.as_ref() {
            Some(session) => {
                let bar = if workbench {
                    let home = use_context::<WindowInsets>()
                        .map(|insets| insets.view_padding.bottom)
                        .unwrap_or(0.0);
                    let spec = BarSpec {
                        toggled_on: controller.key_bar_visible.get(),
                        available: !pane_gone,
                        lap: STAGE_FOOT + home,
                    };
                    EitherOf3::A(workbench_key_bar::<TerminalState>(
                        spec,
                        controller.fn_row_visible,
                        &session.input,
                        &state.rail,
                        fullscreen.then(|| Rc::new(toggle_fullscreen) as ExitPress<TerminalState>),
                    ))
                } else if tablet {
                    let shown = controller.key_bar_visible.get() && !read_only && !pane_gone;
                    let fn_row = controller.fn_row_visible;
                    EitherOf3::B(keybar::tablet_key_bar(
                        shown,
                        responsive.band,
                        fn_row,
                        &session.input,
                    ))
                } else {
                    // The keyboard's height is the one IME proxy: this screen has no other text input.
                    let keyboard_up = use_context::<WindowInsets>()
                        .map(|insets| insets.view_insets.bottom > 0.0)
                        .unwrap_or(false)
                        && !pane_gone;
                    // Tracked here too: the context key reads the alternate screen in this build.
                    let _generation = session.generation.get();
                    let answered = (!read_only && !pane_gone)
                        .then(|| attention_host::on_screen_agent(&state.actions))
                        .flatten();
                    let locked = read_only && !pane_gone;
                    let rail = if locked {
                        Either::Left(locked_key_rail(&session.input, &state.rail))
                    } else {
                        Either::Right(key_rail(keyboard_up, &session.input, &state.rail))
                    };
                    EitherOf3::C(attention_host::bottom_chrome(
                        &state.actions.attention,
                        answered,
                        rail,
                        keyboard_up || locked,
                        &ink,
                    ))
                };
                Either::Left(
                    column()
                        .flex(1, page)
                        .child(bar)
                        .cross_axis(CrossAxisAlignment::Stretch),
                )
            }
            None => Either::Right(page),
        }
    }
}

/// The terminal's inset inside the phone page.
const PHONE_GRID_PAD: f64 = 8.0;
/// The terminal stays readable under a link band.
const BANDED_ALPHA: f32 = 0.45;

struct PhoneSurface {
    body: AnyView<TerminalState>,
    /// The active tab's pane title.
    title: String,
    link: Option<LinkStatus>,
    read_only: bool,
    fullscreen: bool,
    pane_gone: bool,
    /// The long-press hint is due.
    hint: bool,
}

/// The panes a phone titles: the tiled ones, and the floating ones while their layer shows. A lone
/// pane gets no title.
fn titled_panes(tab: &TabEntry) -> Vec<PaneEntry> {
    let panes: Vec<PaneEntry> = tab
        .panes
        .iter()
        .filter(|pane| !pane.is_plugin && (!pane.floating || tab.floating_panes_visible))
        .cloned()
        .collect();
    if panes.len() < 2 { Vec::new() } else { panes }
}

/// The Compact page: bands under the bar, then the terminal edge to edge. Every slot is always
/// mounted, so the grid keeps its place in the tree as bands and title lines come and go.
fn phone_page(
    state: &TerminalState,
    surface: PhoneSurface,
    colors: &Palette,
    ink: &CardInk,
) -> impl View<TerminalState> + use<> {
    let PhoneSurface {
        body,
        title,
        link,
        read_only,
        fullscreen,
        pane_gone,
        hint,
    } = surface;
    let controller = &state.actions.controller;
    let host = state
        .actions
        .connection
        .server_info
        .get()
        .map(|info| host_of(&info.endpoint).to_string())
        .unwrap_or_default();
    let band = phone_link_band(link, controller.reconnect.get(), &host, colors);
    let alpha = if band.is_some() { BANDED_ALPHA } else { 1.0 };

    let tabs = controller.tabs.get();
    let active = controller.active_tab.get();
    let panes = tabs
        .iter()
        .find(|tab| tab.key == active)
        .filter(|_| !pane_gone)
        .map(titled_panes)
        .unwrap_or_default();
    let front = controller
        .pane_in_front()
        .map(|pane| (pane.id, pane.is_plugin));
    // One grid shows one pane on a pane-attached backend, so the titles after the one in front
    // follow it; zellij draws the whole tab, so all of them head it.
    let split = panes
        .iter()
        .position(|pane| front == Some((pane.id, pane.is_plugin)))
        .filter(|_| controller.is_pane_attached())
        .map_or(panes.len(), |at| at + 1);
    let (above, below) = panes.split_at(split);
    let now = now_unix_s();
    let content = FlexView::new(
        Axis::Vertical,
        vec![
            inflexible(pane_lines(above, front, false, now)),
            // The pane's title stays readable to assistive tech though a lone pane draws no line.
            flexible(
                1,
                Padding(
                    EdgeInsets::all(PHONE_GRID_PAD),
                    frust::semantics(body).value(title),
                ),
            ),
            inflexible(pane_lines(below, front, true, now)),
        ],
    )
    .cross_axis(CrossAxisAlignment::Stretch);

    let controls = if fullscreen {
        Either::Left(immersive_controls(
            controller.has_blocked_agent(),
            |state: &mut TerminalState| state.actions.open_sheet(),
            toggle_fullscreen,
        ))
    } else {
        Either::Right(SizedBox::<TerminalState>(Some(0.0), Some(0.0)))
    };
    // Stacked over the terminal, so the grid keeps its size with and without it.
    let hint = if hint {
        Either::Left(frust::Align(
            frust::Alignment::new(0.0, 1.0),
            long_press_hint::<TerminalState>(Arc::clone(controller)),
        ))
    } else {
        Either::Right(SizedBox::<TerminalState>(Some(0.0), Some(0.0)))
    };
    let column = FlexView::new(
        Axis::Vertical,
        vec![
            inflexible(if read_only {
                phone_read_only_band(colors)
            } else {
                any(SizedBox::<TerminalState>(None, Some(0.0)))
            }),
            inflexible(band.unwrap_or_else(|| any(SizedBox::<TerminalState>(None, Some(0.0))))),
            // Under the bands, so the floating controls never cover a band's button.
            flexible(
                1,
                stack()
                    .child(dimmed(content, alpha, false))
                    .child(controls)
                    .child(hint),
            ),
        ],
    )
    .cross_axis(CrossAxisAlignment::Stretch);
    // A locked rail below clears the home indicator itself.
    let locked = read_only && !pane_gone && state.live.is_some();
    let inset = safe_area(column).top(fullscreen).bottom(!locked);
    container(inset).fill(ink.card)
}

/// Deferred a tick, out of the build or layout that asked.
fn bump(signal: RwSignal<u64>) {
    spawn_local(async move {
        if let Some(count) = signal.try_get_untracked() {
            let _ = signal.try_set(count.wrapping_add(1));
        }
    });
}

/// What a tap on a mirror tile exchanges with the interactive grid while its focus verb is out.
#[derive(Clone)]
struct StageExchange {
    controller: Arc<TerminalController>,
    mirrors: Rc<RefCell<PaneMirrors>>,
    emulator: term::SharedEmulator,
    generation: RwSignal<u64>,
    selection: term::SelectionSeam,
}

impl StageExchange {
    fn new(controller: &Arc<TerminalController>, session: &LiveSession) -> Self {
        Self {
            controller: Arc::clone(controller),
            mirrors: Rc::clone(&session.mirrors),
            emulator: Rc::clone(&session.emulator),
            generation: session.generation,
            selection: session.selection.clone(),
        }
    }

    fn hand_over(&self, pane_id: u32) -> Option<HandOver> {
        let handed = self
            .mirrors
            .borrow_mut()
            .hand_over(pane_id, &self.emulator)?;
        self.repaint();
        Some(handed)
    }

    fn give_back(&self, handed: HandOver) {
        if self.mirrors.borrow_mut().give_back(handed, &self.emulator) {
            self.repaint();
        }
    }

    fn repaint(&self) {
        self.selection.clear();
        if let Some(generation) = self.generation.try_get_untracked() {
            let _ = self.generation.try_set(generation + 1);
        }
        self.controller
            .publish_mirrors(&mut self.mirrors.borrow_mut());
    }
}

/// The stage for a tab with mirrors: `surface` in the attached pane's frame, a tile in each other
/// one, and the marks over them all.
fn mirror_stage(
    state: &TerminalState,
    session: &LiveSession,
    snapshot: &PaneMirrorSnapshot,
    surface: AnyView<TerminalState>,
    mut marks: MarksSpec,
) -> MirrorStageView<TerminalState> {
    let actions = &state.actions;
    let controller = &actions.controller;
    let theme = active_theme();
    // Tracked: mirror output wakes this build; each tile reshapes on its own pane's generation.
    let _wake = controller.mirror_frames.get();
    let font_size = controller.font_size.get();
    let family = controller.font_family.get();
    marks.panes.retain(|pane| !pane.is_plugin);

    let panes: Vec<StagePane> = snapshot
        .panes
        .iter()
        .map(|pane| StagePane {
            pane_id: pane.pane_id,
            at: AreaCells {
                x: pane.rect.x,
                y: pane.rect.y,
                cols: pane.rect.cols,
                rows: pane.rect.rows,
            },
            attached: pane.attached,
            title: pane.title.clone(),
            agent: marks
                .panes
                .iter()
                .find(|entry| entry.id == pane.pane_id)
                .and_then(|entry| entry.agent.clone()),
        })
        .collect();

    let mut children = vec![surface];
    for pane in snapshot.panes.iter().filter(|pane| !pane.attached) {
        let pane_id = pane.pane_id;
        let body = match (pane.seed, session.mirror_emulator(pane_id)) {
            _ if pane.unmirrored => TileBody::NotShown,
            (Some(_), Some(emulator)) => TileBody::Mirror(Box::new(
                term::terminal_grid(
                    emulator,
                    session.mirror_generation(pane_id),
                    term::terminal_palette(&theme),
                    font_size,
                )
                .cursor(controller.cursor_style.get())
                .font_family(family.clone())
                .label(pane.title.clone())
                .read_only(true)
                .pinned(state.stage.mirror_pin()),
            )),
            _ => TileBody::Waiting,
        };
        let origin = state.stage.tile_origin(pane_id);
        let tile = PaneTileView {
            body,
            inset: marks.inset,
            fill: marks.ink.notch,
            ink: marks.ink.title,
            origin: Rc::clone(&origin),
        };
        let exchange = StageExchange::new(controller, session);
        let (held, held_seam) = (actions.clone(), session.selection.clone());
        let (clicked, clicked_seam) = (actions.clone(), session.selection.clone());
        children.push(any(GestureDetector::<TerminalState, _>(tile)
            .on_tap(move |_state: &mut TerminalState| {
                let exchange = exchange.clone();
                spawn_local(async move {
                    // The commit, not the grid's tap: a reconnect has to resume at this pane.
                    let controller = &exchange.controller;
                    let tab_key = controller.active_tab.get_untracked();
                    controller
                        .commit_pane_handing_over(
                            tab_key,
                            pane_id,
                            || exchange.hand_over(pane_id),
                            |handed| exchange.give_back(handed),
                        )
                        .await;
                });
            })
            // Wired so a held press is not also a tap; the menu opens where it lifts.
            .on_long_press(|_state: &mut TerminalState| {
                crate::ui::feedback::tick();
            })
            .on_long_press_end(move |_state: &mut TerminalState, end| {
                held.open_pane_menu_for(end.global_position, &held_seam, pane_id);
            })
            .on_secondary_tap(move |_state: &mut TerminalState, tap| {
                let at = origin.get() + tap.local_position.to_vec2();
                clicked.open_pane_menu_for(at, &clicked_seam, pane_id);
            })));
    }
    let zoomed = actions
        .zoomed
        .get()
        .is_some_and(|tab| tab == controller.active_tab.get());
    let spec = StageSpec {
        area: (snapshot.area.cols, snapshot.area.rows),
        panes,
        separation: f64::from(controller.pane_gap_px.get()),
        inset: marks.inset,
        family,
        font_size: controller.font_size.get(),
        solo: zoomed || marks.tab_fullscreen,
    };
    children.push(any(PaneMarksView {
        seam: session.selection.clone(),
        spec: marks,
        placed: Some(Rc::clone(&state.stage.marks)),
    }));
    let sized = state.stage_sized;
    MirrorStageView {
        children,
        spec,
        seam: state.stage.clone(),
        on_sized: Rc::new(move || bump(sized)),
    }
}

/// Deferred a tick: the stage's bars read the size, and a write inside this build would wake them
/// into a rebuild of the page that is still building.
fn publish_grid(controller: &Arc<TerminalController>, grid: Option<(u16, u16)>) {
    if controller.grid_size() == grid {
        return;
    }
    let controller = Arc::clone(controller);
    spawn_local(async move { controller.publish_grid_size(grid) });
}

fn active_title(tabs: &[TabEntry], active: &str) -> String {
    tabs.iter()
        .find(|tab| tab.key == active)
        .map(|tab| tab.pane_title.clone())
        .unwrap_or_default()
}

/// Subtracts rather than adds, so server-supplied geometry cannot overflow.
fn pane_contains(pane: &PaneEntry, col: u32, row: u32) -> bool {
    col.checked_sub(pane.x).is_some_and(|dx| dx < pane.cols)
        && row.checked_sub(pane.y).is_some_and(|dy| dy < pane.rows)
}

/// Floating beats tiled, but only while the floating layer is visible: a hidden floating pane
/// never captures a tap or pinch. The wire carries no z-order, so the topmost pane is the last
/// in wire order.
fn resolve_tapped_pane(tab: &TabEntry, col: u32, row: u32) -> Option<&PaneEntry> {
    let contains = |pane: &&PaneEntry| pane_contains(pane, col, row);
    tab.panes
        .iter()
        .filter(|pane| pane.floating && tab.floating_panes_visible)
        .rfind(contains)
        .or_else(|| {
            tab.panes
                .iter()
                .filter(|pane| !pane.floating)
                .rfind(contains)
        })
}

/// The pinch's hit test, blind to the floating layer and to fullscreen.
fn tiled_pane_at(tab: &TabEntry, col: u32, row: u32) -> Option<&PaneEntry> {
    tab.panes
        .iter()
        .filter(|pane| !pane.floating)
        .rfind(|pane| pane_contains(pane, col, row))
}

/// `Some` focuses without raising the keyboard and `None` raises it, so tapping an unfocused
/// pane twice focuses, then types. A fullscreen tab never moves focus: the panes it hides keep
/// their old rects, and focusing one would leave fullscreen.
fn resolve_tap_action(tab: &TabEntry, col: u32, row: u32) -> Option<(u32, bool)> {
    if tab_shows_fullscreen(tab) {
        return None;
    }
    let pane = resolve_tapped_pane(tab, col, row)?;
    if pane.focused {
        return None;
    }
    Some((pane.id, pane.is_plugin))
}

/// Spread targets the tiled pane under the focal cell, else the focused tiled pane; converge
/// acts only while fullscreen. `focused` comes before `is_fullscreen`: zellij's `is_focused`
/// is a union over clients, and muxrd makes `focused` this connection's own pane.
fn resolve_pinch_target(
    tab: &TabEntry,
    intent: term::PinchIntent,
    col: u32,
    row: u32,
) -> Option<(u32, bool)> {
    let fullscreen = tab_shows_fullscreen(tab);
    let focused_tiled = || tab.panes.iter().find(|pane| pane.focused && !pane.floating);
    let pane = match intent {
        term::PinchIntent::EnterFullscreen => {
            if fullscreen {
                return None;
            }
            tiled_pane_at(tab, col, row).or_else(focused_tiled)?
        }
        term::PinchIntent::ExitFullscreen => {
            if !fullscreen {
                return None;
            }
            focused_tiled().or_else(|| {
                tab.panes
                    .iter()
                    .find(|pane| pane.is_fullscreen && !pane.floating)
            })?
        }
    };
    Some((pane.id, pane.is_plugin))
}

#[derive(Debug)]
enum WheelRoute {
    /// Gated on the server capability alone; the server picks the pane under the pointer.
    Mouse,
    /// Scrolls the active tab's focused pane, never the pointer's.
    Scroll {
        pane_id: u32,
        is_plugin: bool,
    },
    Drop,
}

fn resolve_wheel_route(has_mouse_input: bool, active_tab: Option<&TabEntry>) -> WheelRoute {
    if has_mouse_input {
        return WheelRoute::Mouse;
    }
    match active_tab.and_then(|tab| tab.panes.iter().find(|pane| pane.focused)) {
        Some(pane) => WheelRoute::Scroll {
            pane_id: pane.id,
            is_plugin: pane.is_plugin,
        },
        None => WheelRoute::Drop,
    }
}

/// Glyph's bar icon slot (`.ab-icon` 40px) and padding (6px), private to the bar.
const BAR_ICON_SLOT: f64 = 40.0;
const BAR_PAD_X: f64 = 6.0;

fn bar_trailing_slot(metrics: &WindowMetrics) -> Rect {
    let right = metrics.size.width - metrics.insets.view_padding.right - BAR_PAD_X;
    let top = metrics.insets.view_padding.top;
    Rect::new(right - BAR_ICON_SLOT, top, right, top + BAR_HEIGHT)
}

fn toggle_fullscreen(state: &mut TerminalState) {
    state.actions.toggle_fullscreen();
}

/// Read teardown-safely: `None` also means this mount is gone.
fn expanded_space(controller: &TerminalController) -> Option<String> {
    controller.expanded_space.try_get_untracked().flatten()
}

/// Edge-triggered, never build-time: it bumps a generation a shell watcher polls, so a
/// build-time call re-requests every frame.
fn restore_system_ui() {
    set_system_ui_mode(SystemUiMode::EdgeToEdge);
}

impl Actions {
    /// The credential is read-only, or this attach was asked to watch only.
    pub fn read_only(&self) -> bool {
        self.connection.is_read_only.get() || self.controller.is_view_only()
    }

    /// [`Self::read_only`] without subscribing, for press handlers.
    pub fn read_only_untracked(&self) -> bool {
        self.connection.is_read_only.get_untracked() || self.controller.is_view_only()
    }

    fn can_zoom_locally(&self) -> bool {
        self.controller.is_pane_attached()
            && !self
                .controller
                .pane_mirrors
                .get_untracked()
                .panes
                .is_empty()
    }

    fn toggle_local_zoom(&self) {
        let tab = self.controller.active_tab.get_untracked();
        let zoomed = self.zoomed.get_untracked().as_ref() == Some(&tab);
        self.zoomed.set((!zoomed).then_some(tab));
    }

    /// The flag outlives this screen, so `init`'s [`on_cleanup`] clears it on unmount.
    pub fn toggle_fullscreen(&self) {
        let on = self.controller.toggle_fullscreen();
        self.app_nav.set_fullscreen(on);
        if on {
            // Sticky: an edge swipe reveals the bars transiently and they auto-hide.
            set_system_ui_mode(SystemUiMode::ImmersiveSticky);
        } else {
            restore_system_ui();
        }
    }

    /// The phone's one secondary surface.
    pub fn open_sheet(&self) {
        show_session_sheet(self);
    }

    /// Refreshes the layout without blocking the open: a slow link costs a late row, never a
    /// stuck sheet. Dismissal resets the whole browse.
    fn open_tree_sheet(&self) {
        self.controller.seed_expansion();
        let body_actions = self.clone();
        let footer_actions = self.clone();
        let reset_controller = Arc::clone(&self.controller);
        show_side_sheet(
            &self.overlays,
            SHEET_TITLE,
            move |sheet| sheet_tree_body(&body_actions, sheet),
            move |sheet| sheet_footer(&footer_actions, sheet),
            move || reset_controller.reset_browse(),
        );
        let controller = Arc::clone(&self.controller);
        spawn_local(async move { controller.reload_tabs().await });
    }

    pub fn toggle_tree_space(&self, id: &str, expanded: bool) {
        if expanded {
            self.controller.close_space(id);
            return;
        }
        let controller = Arc::clone(&self.controller);
        let id = id.to_string();
        let can_create = !self.read_only_untracked();
        spawn_local(async move {
            controller.expand_space(id.clone()).await;
            // Every read is `try_*`: the screen can unmount across either await, and a plain read of a
            // disposed signal panics.
            if expanded_space(&controller).as_deref() != Some(id.as_str()) {
                return;
            }
            let Some(browsed) = controller.browsed_space_tabs.try_get_untracked() else {
                return;
            };
            let tabs = match browsed {
                Some((cached_id, cached_tabs)) if cached_id == id => cached_tabs,
                _ => match controller.tabs.try_get_untracked() {
                    Some(tabs) => tabs,
                    None => return,
                },
            };
            let Some((target, delay)) = auto_expand_after_cascade(&tabs, can_create) else {
                return;
            };
            clean_signals::time::sleep(delay).await;
            if expanded_space(&controller).as_deref() == Some(id.as_str()) {
                controller.expand_tab(target);
            }
        });
    }

    pub fn toggle_tree_tab(&self, key: &str, expanded: bool) {
        if expanded {
            self.controller.collapse_tab();
        } else {
            self.controller.expand_tab(key.to_string());
        }
    }

    /// `SwitchSpace` has no read-only gate on the wire, so a read-only credential reaches this; a
    /// server refusal surfaces as a toast.
    fn commit_tree_pane(&self, after: &AfterCommit, path: &TabPath, pane_id: u32, is_plugin: bool) {
        let Some(space_id) = &path.space_id else {
            self.commit_pane_then(after, &path.tab_key, pane_id, is_plugin);
            return;
        };
        let controller = Arc::clone(&self.controller);
        let after = after.clone();
        let stamp = after.stamp();
        let space_id = space_id.clone();
        let tab_key = path.tab_key.clone();
        spawn_local(async move {
            if !controller
                .commit_pane_in_space(space_id, tab_key, pane_id, is_plugin)
                .await
            {
                return;
            }
            after.land(&controller, stamp).await;
        });
    }

    /// First tap wins at the controller's single-flight claim; latest tap wins inside the close
    /// beat, which re-times the one pending close. Read-only reaches it: neither `GoToTab` nor
    /// `FocusPane` has a read-only gate on the wire.
    pub fn commit_pane(&self, sheet: &SheetHandle, tab_key: &str, pane_id: u32, is_plugin: bool) {
        self.commit_pane_then(
            &AfterCommit::Close(sheet.clone()),
            tab_key,
            pane_id,
            is_plugin,
        );
    }

    fn commit_agent(&self, after: &AfterCommit, agent: &AgentEntry) {
        let controller = Arc::clone(&self.controller);
        let after = after.clone();
        let stamp = after.stamp();
        let agent = agent.clone();
        spawn_local(async move {
            if controller.commit_agent(&agent).await {
                after.land(&controller, stamp).await;
            }
        });
    }

    fn commit_pane_then(&self, after: &AfterCommit, tab_key: &str, pane_id: u32, is_plugin: bool) {
        let controller = Arc::clone(&self.controller);
        let after = after.clone();
        let stamp = after.stamp();
        let tab_key = tab_key.to_string();
        spawn_local(async move {
            if !controller.commit_pane(tab_key, pane_id, is_plugin).await {
                // A refused verb toasts on its own; a dropped tap leaves the close to the first.
                return;
            }
            after.land(&controller, stamp).await;
        });
    }

    fn open_terminal_menu(&self) {
        let controller = &self.controller;
        let (fullscreen, key_bar) = (
            controller.fullscreen.get_untracked(),
            controller.key_bar_visible.get_untracked(),
        );
        let actions = self.clone();
        show_glyph_menu(
            &self.overlays,
            self.menu_anchor.get(),
            move || terminal_menu(fullscreen, key_bar),
            move |_app: &mut AppState, result: PopResult| match result
                .take::<usize>()
                .and_then(terminal_menu_choice)
            {
                Some(TerminalMenuChoice::Rename) => actions.open_rename_dialog(),
                Some(TerminalMenuChoice::Immersive) => actions.toggle_fullscreen(),
                Some(TerminalMenuChoice::KeyBar) => {
                    let visible = &actions.controller.key_bar_visible;
                    visible.set(!visible.get_untracked());
                }
                Some(TerminalMenuChoice::Detach) => actions.detach(),
                None => {}
            },
        );
    }

    pub(super) fn mini_actions(&self) -> MiniActions<TerminalState> {
        let (space, tab, pane, exit) = (self.clone(), self.clone(), self.clone(), self.clone());
        MiniActions {
            on_space: Rc::new(move |_state: &mut TerminalState, id: &str| {
                let controller = Arc::clone(&space.controller);
                let id = id.to_string();
                spawn_local(async move {
                    controller.adopt_space(id).await;
                });
            }),
            on_tab: Rc::new(move |_state: &mut TerminalState, target: &TabEntry| {
                let focused = target.panes.iter().find(|pane| pane.focused);
                if let Some(pane) = focused.or_else(|| target.panes.first()) {
                    tab.commit_pane_then(&AfterCommit::Rest, &target.key, pane.id, pane.is_plugin);
                }
            }),
            on_pane: Rc::new(
                move |_state: &mut TerminalState, key: &str, target: &PaneEntry| {
                    pane.commit_pane_then(&AfterCommit::Rest, key, target.id, target.is_plugin);
                },
            ),
            on_exit_immersive: Rc::new(move |_state: &mut TerminalState| exit.toggle_fullscreen()),
        }
    }

    /// Re-reads the current name rather than capturing it. Renaming mutates, so a read-only
    /// credential is refused here: the row stays and says why.
    pub fn open_rename_dialog(&self) {
        // Untracked throughout: a press handler has no reactive owner on desktop.
        if self.read_only_untracked() {
            app_toasts().show(READ_ONLY_TOAST);
            return;
        }
        let Some(current) = self.controller.session_name.get_untracked() else {
            return;
        };
        let controller = Arc::clone(&self.controller);
        name_input_dialog(
            &self.overlays,
            RENAME_TITLE,
            current,
            move |_app: &mut AppState, name: String| {
                if !controller.signals_alive() {
                    return;
                }
                let handle = Arc::clone(&controller);
                spawn_local(async move {
                    if let Some(name) = handle.rename(name).await {
                        app_toasts().show(format!("renamed to {name}"));
                    }
                });
            },
        );
    }

    /// One pop per mount, latched through [`Actions::detaching`]; a refusal re-arms it.
    pub fn detach(&self) {
        if self.detaching.replace(true) {
            return;
        }
        let controller = Arc::clone(&self.controller);
        let nav = self.app_nav.clone();
        let detaching = Rc::clone(&self.detaching);
        spawn_local(async move {
            if controller.detach().await {
                if !controller.signals_alive() {
                    return;
                }
                nav.pop();
                app_toasts().show(DETACHED_TOAST);
            } else {
                detaching.set(false);
            }
        });
    }

    pub fn open_create_space_dialog(&self) {
        let controller = Arc::clone(&self.controller);
        name_input_dialog(
            &self.overlays,
            CREATE_SPACE_TITLE,
            "",
            move |_app: &mut AppState, label: String| {
                if !controller.signals_alive() {
                    return;
                }
                let controller = Arc::clone(&controller);
                spawn_local(async move {
                    controller.create_space(label).await;
                });
            },
        );
    }

    /// A row under a browsed space switches to it first, so the tab lands where the user pointed;
    /// this is also the only way into an empty space. `admit` is asked at the moment the dialog
    /// would open, after the switch: the tree that was tapped may be a sheet on its way out.
    pub fn open_new_tab_dialog_in(
        &self,
        space_id: Option<&str>,
        admit: impl Fn() -> bool + 'static,
    ) {
        let Some(space_id) = space_id.map(str::to_string) else {
            if admit() {
                self.open_new_tab_dialog();
            }
            return;
        };
        let controller = Arc::clone(&self.controller);
        let actions = self.clone();
        spawn_local(async move {
            // Opening behind a refused or dropped switch would create in the wrong space.
            if controller.adopt_space(space_id).await && admit() {
                actions.open_new_tab_dialog();
            }
        });
    }

    /// A blank name is legitimate (the server's default naming); cancel creates nothing.
    pub fn open_new_tab_dialog(&self) {
        let controller = Arc::clone(&self.controller);
        let value = RwSignal::new(String::new());
        let page_nav = self.overlays.clone();
        show_glyph_dialog(
            &self.overlays,
            move || new_tab_dialog(value, &page_nav),
            move |_app: &mut AppState, result: PopResult| {
                if let Some(name) = result.take::<String>()
                    && controller.signals_alive()
                {
                    let controller = Arc::clone(&controller);
                    spawn_local(async move {
                        controller.new_tab(name).await;
                    });
                }
            },
        );
    }

    pub fn open_rename_space_dialog(&self, id: &str, label: &str) {
        let controller = Arc::clone(&self.controller);
        let id = id.to_string();
        name_input_dialog(
            &self.overlays,
            RENAME_SPACE_TITLE,
            label,
            move |_app: &mut AppState, label: String| {
                if !controller.signals_alive() {
                    return;
                }
                let controller = Arc::clone(&controller);
                let id = id.clone();
                spawn_local(async move {
                    controller.rename_space(id, label).await;
                });
            },
        );
    }

    /// Reloads only the tab list: a full load replays the reveal for nothing.
    pub fn open_rename_tab_dialog(&self, tab_id: u64, name: &str) {
        let controller = Arc::clone(&self.controller);
        name_input_dialog(
            &self.overlays,
            RENAME_TAB_TITLE,
            name,
            move |_app: &mut AppState, name: String| {
                if !controller.signals_alive() {
                    return;
                }
                let controller = Arc::clone(&controller);
                spawn_local(async move {
                    controller.rename_tab(tab_id, name).await;
                });
            },
        );
    }

    /// Which terminal an overlay belongs to; a remount of the page keeps its controller.
    fn owner(&self) -> usize {
        Arc::as_ptr(&self.controller) as usize
    }

    /// The pane menu at a window point. It targets the pane under the point, or the
    /// one in front when the point maps to none, and focuses it before a verb that acts on the
    /// focused pane. Read-only and pane-attached backends drop the rows they refuse.
    pub(super) fn open_pane_menu(&self, at: Point, selection: &term::SelectionSeam) {
        let controller = &self.controller;
        let Some(tab) = controller.effective_tab_entry() else {
            return;
        };
        let pane_attached = controller.is_pane_attached();
        let origin = selection.window_origin();
        let hit = (!pane_attached && !tab_shows_fullscreen(&tab))
            .then(|| selection.cell_at(Point::new(at.x - origin.x, at.y - origin.y)))
            .flatten()
            .and_then(|cell| resolve_tapped_pane(&tab, u32::from(cell.col), u32::from(cell.row)));
        // With mirrors up this grid is the attach's pane, wherever the multiplexer's focus is.
        let own = controller
            .pane_mirrors
            .get_untracked()
            .panes
            .iter()
            .find(|pane| pane.attached)
            .map(|pane| pane.pane_id);
        let front = || {
            own.and_then(|id| {
                tab.panes
                    .iter()
                    .find(|pane| pane.id == id && !pane.is_plugin)
            })
            .or_else(|| tab.panes.iter().find(|pane| pane.focused))
        };
        let Some(target) = hit.or_else(front).or(tab.panes.first()) else {
            return;
        };
        self.show_pane_menu(at, selection, &tab, target, pane_attached, true);
    }

    /// The menu for a mirrored pane: it has no selection of its own, and a paste would land in the
    /// attached pane, so it offers neither.
    fn open_pane_menu_for(&self, at: Point, selection: &term::SelectionSeam, pane_id: u32) {
        let controller = &self.controller;
        let Some(tab) = controller.effective_tab_entry() else {
            return;
        };
        let Some(target) = tab
            .panes
            .iter()
            .find(|pane| pane.id == pane_id && !pane.is_plugin)
        else {
            return;
        };
        let pane_attached = controller.is_pane_attached();
        self.show_pane_menu(at, selection, &tab, target, pane_attached, false);
    }

    /// `own_grid` is whether `selection` belongs to the target's grid.
    fn show_pane_menu(
        &self,
        at: Point,
        selection: &term::SelectionSeam,
        tab: &TabEntry,
        target: &PaneEntry,
        pane_attached: bool,
        own_grid: bool,
    ) {
        let ordinal = tab
            .panes
            .iter()
            .position(|pane| pane.id == target.id && pane.is_plugin == target.is_plugin)
            .map_or(1, |at| at + 1);
        let read_only = self.read_only_untracked();
        let facts = PaneMenuFacts {
            header: pane_header(ordinal, &target.title),
            has_selection: own_grid && selection.range().is_some(),
            can_paste: own_grid && !read_only && selection.can_paste(),
            read_only,
            pane_attached,
        };
        // With mirrors up the attach can sit off the multiplexer's focus, so it follows the
        // menu's pane even where that pane already has the focus.
        let off_attach = self
            .controller
            .pane_mirrors
            .get_untracked()
            .panes
            .iter()
            .any(|pane| pane.attached && pane.pane_id != target.id);
        let focus =
            (!target.focused || off_attach).then(|| (tab.key.clone(), target.id, target.is_plugin));
        let renaming = (target.id, target.is_plugin, target.title.clone());
        let anchor = Rect::new(at.x, at.y, at.x + 1.0, at.y + 1.0);
        let (actions, selection) = (self.clone(), selection.clone());
        if !self.tablet.get() {
            self.controller.mark_long_press_hint_seen();
            show_pane_grid(
                &self.overlays,
                self.owner(),
                anchor,
                &facts,
                move |choice| {
                    if actions.controller.signals_alive() {
                        actions.run_pane_choice(choice, &selection, focus.clone(), &renaming);
                    }
                },
            );
            return;
        }
        let (entries, decode) = (facts.clone(), facts);
        show_glyph_menu(
            &self.overlays,
            anchor,
            move || pane_menu(&entries),
            move |_app: &mut AppState, result: PopResult| {
                if let Some(choice) = result
                    .take::<usize>()
                    .and_then(|index| pane_menu_choice(&decode, index))
                {
                    actions.run_pane_choice(choice, &selection, focus.clone(), &renaming);
                }
            },
        );
    }

    fn run_pane_choice(
        &self,
        choice: PaneMenuChoice,
        selection: &term::SelectionSeam,
        focus: Option<(String, u32, bool)>,
        renaming: &(u32, bool, String),
    ) {
        let command = match choice {
            PaneMenuChoice::Copy => {
                let sink = demo_copy_sink().unwrap_or_else(term::chip::system_clipboard_sink);
                let copied = sink(&selection.text());
                selection.clear();
                app_toasts().show(if copied {
                    term::chip::COPIED_TOAST
                } else {
                    term::chip::COPY_FAILED_TOAST
                });
                return;
            }
            PaneMenuChoice::Paste => {
                if let Some(text) =
                    (term::chip::system_clipboard_source())().map(zeroize::Zeroizing::new)
                {
                    let _ = selection.paste(&text);
                }
                return;
            }
            PaneMenuChoice::Rename => {
                let (id, is_plugin, title) = renaming;
                self.open_rename_pane_dialog(*id, *is_plugin, title);
                return;
            }
            PaneMenuChoice::SplitRight => TerminalCommand::SplitRight,
            PaneMenuChoice::SplitDown => TerminalCommand::SplitDown,
            PaneMenuChoice::Zoom => TerminalCommand::ZoomPane,
            PaneMenuChoice::Float => TerminalCommand::FloatPane,
            PaneMenuChoice::NextPane => TerminalCommand::NextPane,
            PaneMenuChoice::Close => TerminalCommand::ClosePane,
            // The wire's new tab carries no working directory, so there is no "here" to give it.
            PaneMenuChoice::NewTab => {
                run_terminal_command(TerminalCommand::NewTab);
                return;
            }
        };
        let Some((key, pane_id, is_plugin)) = focus else {
            run_terminal_command(command);
            return;
        };
        let controller = Arc::clone(&self.controller);
        spawn_local(async move {
            if controller.commit_pane(key, pane_id, is_plugin).await && controller.signals_alive() {
                run_terminal_command(command);
            }
        });
    }

    pub fn open_rename_pane_dialog(&self, pane_id: u32, is_plugin: bool, title: &str) {
        let controller = Arc::clone(&self.controller);
        name_input_dialog(
            &self.overlays,
            RENAME_PANE_TITLE,
            title,
            move |_app: &mut AppState, name: String| {
                if !controller.signals_alive() {
                    return;
                }
                let controller = Arc::clone(&controller);
                spawn_local(async move {
                    controller.rename_pane(pane_id, is_plugin, name).await;
                });
            },
        );
    }

    pub(crate) fn new_tree_pane(&self, path: &TabPath) {
        let controller = Arc::clone(&self.controller);
        let (space_id, tab_key) = (path.space_id.clone(), path.tab_key.clone());
        spawn_local(async move {
            controller.new_pane_in(space_id, tab_key, false).await;
        });
    }
}

fn sheet_tree_body(actions: &Actions, sheet: &SheetHandle) -> impl View<AppState> + use<> {
    // A root overlay page can outlive the screen: one untracked liveness check guards the
    // tracked reads below, which panic on a disposed owner.
    if !actions.controller.signals_alive() {
        return Either::Left(stretch_column(Vec::new()));
    }
    let after = AfterCommit::Close(sheet.clone());
    let agents = agents_view(actions, after.clone());
    Either::Right(tree_split(
        tree_view(actions, TreeMode::Sheet, after),
        agents,
    ))
}

pub(super) fn agents_view<S: 'static>(
    actions: &Actions,
    after: AfterCommit,
) -> Option<impl View<S> + use<S>> {
    let controller = &actions.controller;
    let agents = controller.agents.get();
    if agents.is_empty() {
        return None;
    }
    let active = controller.active_tab.get();
    let focused = controller
        .tabs
        .get()
        .into_iter()
        .find(|tab| tab.key == active)
        .and_then(|tab| {
            let pane = tab.panes.iter().find(|pane| pane.focused)?.id;
            Some(FocusedPane {
                space_id: controller
                    .spaces
                    .get()
                    .into_iter()
                    .find(|space| space.selected)
                    .map(|space| space.id),
                tab_key: tab.key.clone(),
                pane_id: pane,
            })
        });
    let jump = actions.clone();
    let on_agent: PressAgent<S> = Rc::new(move |_state: &mut S, agent: &AgentEntry| {
        jump.commit_agent(&after, agent);
    });
    let data = AgentsData {
        agents: &agents,
        focused,
    };
    Some(agents_section(&data, &on_agent))
}

pub(super) fn tree_view<S: 'static>(
    actions: &Actions,
    mode: TreeMode,
    after: AfterCommit,
) -> impl View<S> + use<S> {
    let controller = &actions.controller;
    let spaces = controller.spaces.get();
    let tabs = controller.tabs.get();
    let browsed = controller.browsed_space_tabs.get();
    let expanded_space = controller.expanded_space.get();
    let expanded_tab = controller.expanded_tab.get();
    let has_spaces = controller.has_spaces();
    let data = TreeData {
        spaces: &spaces,
        tabs: &tabs,
        browsed: browsed.as_ref(),
        expanded_space: expanded_space.as_deref(),
        expanded_tab: expanded_tab.as_deref(),
        has_spaces,
    };
    let docked = mode == TreeMode::Docked;
    tree_body(&data, &tree_actions(actions, after, docked), mode)
}

fn tree_actions<S: 'static>(actions: &Actions, after: AfterCommit, docked: bool) -> TreeActions<S> {
    let read_only = actions.read_only();

    let toggle_space_actions = actions.clone();
    let toggle_tab_actions = actions.clone();
    let commit_actions = actions.clone();

    let mutations = (!read_only).then(|| {
        let rename_space_actions = actions.clone();
        let rename_tab_actions = actions.clone();
        let rename_pane_actions = actions.clone();
        let new_space_actions = actions.clone();
        let new_tab_actions = actions.clone();
        let new_pane_actions = actions.clone();
        let menu_actions = actions.clone();
        // Every dialog this tree opens asks first: one pushed over a sheet that is closing is
        // popped in the sheet's place and strands the sheet's page (see `SheetHandle::admit_overlay`).
        let (space_gate, tab_gate, pane_gate, new_space_gate, new_tab_gate) = (
            after.clone(),
            after.clone(),
            after.clone(),
            after.clone(),
            after.clone(),
        );
        TreeMutations {
            on_rename_space: Rc::new(move |_app: &mut S, id: &str, label: &str| {
                if space_gate.admits_overlay() {
                    rename_space_actions.open_rename_space_dialog(id, label);
                }
            }),
            on_rename_tab: Rc::new(move |_app: &mut S, tab_id: u64, label: &str| {
                if tab_gate.admits_overlay() {
                    rename_tab_actions.open_rename_tab_dialog(tab_id, label);
                }
            }),
            on_rename_pane: Rc::new(
                move |_app: &mut S, pane_id: u32, is_plugin: bool, title: &str| {
                    if pane_gate.admits_overlay() {
                        rename_pane_actions.open_rename_pane_dialog(pane_id, is_plugin, title);
                    }
                },
            ),
            on_new_space: Rc::new(move |_app: &mut S| {
                if new_space_gate.admits_overlay() {
                    new_space_actions.open_create_space_dialog();
                }
            }),
            // A create lands where the connection is, so targeting is a switch, not a flag.
            on_new_tab: Rc::new(move |_app: &mut S, space: Option<&str>| {
                let gate = new_tab_gate.clone();
                new_tab_actions.open_new_tab_dialog_in(space, move || gate.admits_overlay());
            }),
            on_new_pane: Rc::new(move |_app: &mut S, path: &TabPath| {
                new_pane_actions.new_tree_pane(path);
            }),
            on_menu: docked.then(|| {
                Rc::new(move |_app: &mut S, anchor: Rect, target: &RowTarget| {
                    menu_actions.open_row_menu(anchor, target);
                }) as PressMenu<S>
            }),
        }
    });

    TreeActions {
        on_space: Rc::new(move |_app: &mut S, id: &str, expanded: bool| {
            toggle_space_actions.toggle_tree_space(id, expanded);
        }),
        on_tab: Rc::new(move |_app: &mut S, key: &str, expanded: bool| {
            toggle_tab_actions.toggle_tree_tab(key, expanded);
        }),
        on_pane: Rc::new(
            move |_app: &mut S, path: &TabPath, pane_id: u32, is_plugin: bool| {
                commit_actions.commit_tree_pane(&after, path, pane_id, is_plugin);
            },
        ),
        mutations,
    }
}

/// Both presses check [`TerminalController::signals_alive`]: this root overlay page outlives
/// the screen, and an orphaned press would read a disposed signal or pop the wrong stack.
fn sheet_footer(actions: &Actions, sheet: &SheetHandle) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);

    let mut tip_style = sized(&theme.type_scale.body_small, FOOTER_TIP_SIZE, colors.fg_dim);
    tip_style.style = FontStyle::Italic;

    let rename = {
        let actions = actions.clone();
        let sheet = sheet.clone();
        footer_action(
            icons::EDIT,
            FOOTER_RENAME_LABEL,
            &colors,
            move |_app: &mut AppState| {
                if !actions.controller.signals_alive() {
                    return;
                }
                // `close_then`: an unchained dialog push lands ahead of the sheet's staged exit.
                let actions = actions.clone();
                sheet.close_then(move || actions.open_rename_dialog());
            },
        )
    };
    let detach = {
        let actions = actions.clone();
        let sheet = sheet.clone();
        footer_action(
            icons::LOGOUT,
            FOOTER_DETACH_LABEL,
            &colors,
            move |_app: &mut AppState| {
                if !actions.controller.signals_alive() {
                    return;
                }
                // Detach pops the route stack, not this overlay host, so a plain close has no ordering hazard.
                sheet.close();
                actions.detach();
            },
        )
    };

    column()
        .child(text(FOOTER_TIP).style(tip_style))
        .child(v_gap(spacing::SM))
        .child(centered_row(vec![
            inflexible(rename),
            h_gap(spacing::MD),
            inflexible(detach),
        ]))
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// The connect screen's delete affordance size.
const FOOTER_ICON_SIZE: f64 = 18.0;
/// The platform-minimum touch target.
const FOOTER_TARGET: f64 = 44.0;
const FOOTER_TIP_SIZE: f32 = 10.0;

fn footer_action(
    mark: impl Into<IconData>,
    label: &'static str,
    colors: &Palette,
    on_press: impl Fn(&mut AppState) + 'static,
) -> impl View<AppState> {
    icon_button(mark, label, on_press)
        .ink(colors.fg_dim)
        .icon_size(FOOTER_ICON_SIZE)
        .box_size(Size::new(FOOTER_TARGET, FOOTER_TARGET))
        .radius(FOOTER_TARGET / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_active_title_is_the_active_tabs_pane_title() {
        let tab = |key: &str, title: &str| TabEntry {
            index: 1,
            tab_id: 1,
            key: key.to_string(),
            label: key.to_string(),
            pane_title: title.to_string(),
            pane_name: String::new(),
            pane_path: String::new(),
            panes: Vec::new(),
            active: false,
            has_bell: false,
            floating_panes_visible: false,
            fullscreen_active: false,
        };
        let tabs = vec![
            tab("btop", "ed@workbench: ~"),
            tab("devbox", "ed@devbox: ~"),
        ];
        assert_eq!(active_title(&tabs, "devbox"), "ed@devbox: ~");
        assert_eq!(active_title(&tabs, "btop"), "ed@workbench: ~");
        assert_eq!(active_title(&tabs, "gone"), "", "no tab, no title");
    }

    #[test]
    fn the_sheet_closes_a_beat_after_a_tab_switch_rather_than_instantly() {
        assert_eq!(SHEET_CLOSE_DELAY.as_millis(), 260);
    }

    fn pane_at(id: u32, x: u32, y: u32, w: u32, h: u32) -> PaneEntry {
        PaneEntry {
            agent: None,
            id,
            title: String::new(),
            cwd: String::new(),
            focused: false,
            floating: false,
            exited: false,
            is_plugin: false,
            is_fullscreen: false,
            x,
            y,
            rows: h,
            cols: w,
        }
    }

    fn tab_with(panes: Vec<PaneEntry>) -> TabEntry {
        TabEntry {
            index: 1,
            tab_id: 1,
            key: "devbox".to_string(),
            label: "devbox".to_string(),
            pane_title: String::new(),
            pane_name: String::new(),
            pane_path: String::new(),
            panes,
            active: true,
            has_bell: false,
            floating_panes_visible: false,
            fullscreen_active: false,
        }
    }

    #[test]
    fn a_tap_resolves_to_the_tiled_pane_whose_rect_contains_the_cell() {
        let tab = tab_with(vec![pane_at(10, 0, 0, 40, 24), pane_at(11, 40, 0, 40, 24)]);
        assert_eq!(resolve_tapped_pane(&tab, 5, 5).map(|p| p.id), Some(10));
        assert_eq!(resolve_tapped_pane(&tab, 45, 5).map(|p| p.id), Some(11));
    }

    #[test]
    fn a_tap_outside_every_rect_resolves_to_nothing() {
        let tab = tab_with(vec![pane_at(10, 0, 0, 40, 24)]);
        assert_eq!(resolve_tapped_pane(&tab, 40, 0), None, "one past the edge");
        assert_eq!(
            resolve_tapped_pane(&tab, 0, 24),
            None,
            "one past the bottom"
        );
        assert!(tab_with(Vec::new()).panes.is_empty());
        assert_eq!(resolve_tapped_pane(&tab_with(Vec::new()), 5, 5), None);
    }

    #[test]
    fn a_fullscreen_pane_never_takes_focus_from_a_tap_wherever_it_landed() {
        let mut fullscreen = pane_at(20, 0, 0, 10, 10);
        fullscreen.is_fullscreen = true;
        let tab = tab_with(vec![pane_at(10, 40, 40, 10, 10), fullscreen]);
        assert_eq!(resolve_tap_action(&tab, 0, 0), None);
        assert_eq!(resolve_tap_action(&tab, 45, 45), None);
    }

    #[test]
    fn the_tab_flag_alone_keeps_every_tap_off_focus_on_any_panes_rect() {
        let mut tab = two_panes();
        tab.panes[0].focused = false;
        tab.panes[1].focused = true;
        tab.fullscreen_active = true;
        for (col, row) in [(5, 5), (45, 5), (90, 30)] {
            assert_eq!(resolve_tap_action(&tab, col, row), None, "({col},{row})");
        }
    }

    #[test]
    fn a_union_flag_on_the_hidden_pane_first_in_wire_order_never_takes_focus() {
        let mut tab = two_panes();
        tab.panes[0].focused = false;
        tab.panes[0].is_fullscreen = true;
        tab.panes[1].focused = true;
        tab.panes[1].is_fullscreen = true;
        assert_eq!(resolve_tap_action(&tab, 5, 5), None);
        assert_eq!(resolve_tap_action(&tab, 45, 5), None);
    }

    #[test]
    fn outside_fullscreen_a_tap_still_focuses_the_pane_under_it() {
        let tab = two_panes();
        assert_eq!(resolve_tap_action(&tab, 45, 5), Some((11, false)));
        assert_eq!(resolve_tap_action(&tab, 5, 5), None, "already focused");
    }

    #[test]
    fn hit_tests_survive_geometry_at_the_top_of_u32() {
        let edge = pane_at(30, u32::MAX, u32::MAX, u32::MAX, u32::MAX);
        let tab = tab_with(vec![pane_at(10, 0, 0, 40, 24), edge]);
        assert_eq!(
            resolve_tapped_pane(&tab, u32::MAX, u32::MAX).map(|p| p.id),
            Some(30)
        );
        assert_eq!(resolve_tapped_pane(&tab, 5, 5).map(|p| p.id), Some(10));
        assert_eq!(resolve_tapped_pane(&tab, u32::MAX - 1, u32::MAX), None);
        assert_eq!(
            tiled_pane_at(&tab, u32::MAX, u32::MAX).map(|p| p.id),
            Some(30)
        );
        assert_eq!(tiled_pane_at(&tab, u32::MAX, 5), None);
        assert_eq!(
            resolve_tap_action(&tab, u32::MAX, u32::MAX),
            Some((30, false))
        );
    }

    #[test]
    fn a_floating_pane_wins_over_a_tiled_one_it_overlaps() {
        let tiled = pane_at(10, 0, 0, 40, 24);
        let mut floating = pane_at(11, 0, 0, 40, 24);
        floating.floating = true;
        let mut tab = tab_with(vec![tiled, floating]);
        tab.floating_panes_visible = true;
        assert_eq!(
            resolve_tapped_pane(&tab, 5, 5).map(|p| p.id),
            Some(11),
            "floating beats tiled on the same cell"
        );
    }

    #[test]
    fn the_floating_preference_only_applies_where_a_floating_pane_actually_hits() {
        let tiled = pane_at(10, 0, 0, 40, 24);
        let mut floating = pane_at(11, 60, 60, 10, 10);
        floating.floating = true;
        let mut tab = tab_with(vec![tiled, floating]);
        tab.floating_panes_visible = true;
        assert_eq!(
            resolve_tapped_pane(&tab, 5, 5).map(|p| p.id),
            Some(10),
            "the floating pane exists but does not cover this cell, so tiled \
             still answers"
        );
    }

    #[test]
    fn a_hidden_floating_pane_covering_the_cell_is_skipped_for_the_tiled_one_beneath() {
        let mut floating = pane_at(27, 0, 1, 80, 47);
        floating.floating = true;
        let mut tab = tab_with(vec![
            pane_at(10, 0, 0, 40, 24),
            pane_at(11, 40, 0, 40, 24),
            floating,
        ]);
        tab.floating_panes_visible = false;
        assert_eq!(resolve_tapped_pane(&tab, 5, 5).map(|p| p.id), Some(10));
        assert_eq!(resolve_tapped_pane(&tab, 45, 5).map(|p| p.id), Some(11));
    }

    #[test]
    fn a_visible_floating_pane_wins_over_the_tiled_one_beneath() {
        let mut floating = pane_at(27, 0, 1, 80, 47);
        floating.floating = true;
        let mut tab = tab_with(vec![pane_at(10, 0, 0, 40, 24), floating]);
        tab.floating_panes_visible = true;
        assert_eq!(resolve_tapped_pane(&tab, 5, 5).map(|p| p.id), Some(27));
    }

    fn two_panes() -> TabEntry {
        let mut left = pane_at(10, 0, 0, 40, 24);
        left.focused = true;
        tab_with(vec![left, pane_at(11, 40, 0, 40, 24)])
    }

    #[test]
    fn a_spread_over_a_pane_targets_that_pane() {
        let tab = two_panes();
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::EnterFullscreen, 45, 5),
            Some((11, false))
        );
    }

    #[test]
    fn a_spread_in_a_gutter_targets_the_focused_pane() {
        let tab = two_panes();
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::EnterFullscreen, 90, 30),
            Some((10, false))
        );
    }

    #[test]
    fn a_spread_while_a_pane_is_fullscreen_is_a_no_op() {
        let mut tab = two_panes();
        tab.panes[1].is_fullscreen = true;
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::EnterFullscreen, 5, 5),
            None
        );
    }

    #[test]
    fn a_converge_targets_the_focused_pane_and_is_a_no_op_without_fullscreen() {
        let mut tab = two_panes();
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::ExitFullscreen, 5, 5),
            None
        );
        tab.panes[0].focused = false;
        tab.panes[1].focused = true;
        tab.panes[1].is_fullscreen = true;
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::ExitFullscreen, 5, 5),
            Some((11, false))
        );
    }

    #[test]
    fn a_converge_with_two_panes_flagged_fullscreen_targets_the_focused_tiled_one() {
        let mut tab = two_panes();
        tab.panes[0].is_fullscreen = true;
        tab.panes[0].focused = false;
        tab.panes[1].is_fullscreen = true;
        tab.panes[1].focused = true;
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::ExitFullscreen, 5, 5),
            Some((11, false))
        );
    }

    #[test]
    fn a_converge_with_a_focused_floating_pane_falls_back_to_the_flagged_tiled_pane() {
        let mut tab = two_panes();
        tab.fullscreen_active = true;
        tab.panes[0].focused = false;
        tab.panes[1].is_fullscreen = true;
        let mut floating = pane_at(99, 0, 0, 80, 24);
        floating.floating = true;
        floating.focused = true;
        tab.panes.push(floating);
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::ExitFullscreen, 5, 5),
            Some((11, false))
        );
    }

    #[test]
    fn a_spread_under_a_hidden_floating_pane_targets_the_tiled_pane_beneath() {
        let mut tab = two_panes();
        let mut floating = pane_at(27, 0, 0, 80, 24);
        floating.floating = true;
        tab.panes.push(floating);
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::EnterFullscreen, 45, 5),
            Some((11, false))
        );
    }

    #[test]
    fn a_spread_never_targets_a_visible_floating_pane() {
        let mut tab = two_panes();
        let mut floating = pane_at(27, 0, 0, 80, 24);
        floating.floating = true;
        floating.focused = true;
        floating.cols = 100;
        floating.rows = 40;
        tab.panes.push(floating);
        tab.floating_panes_visible = true;
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::EnterFullscreen, 45, 5),
            Some((11, false)),
            "the tiled pane under the focal, not the floating one over it"
        );
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::EnterFullscreen, 90, 30),
            Some((10, false)),
            "a gutter focal under the floating pane falls back to the focused tiled pane"
        );
    }

    #[test]
    fn a_spread_with_the_tab_flag_but_no_pane_flag_is_a_no_op() {
        let mut tab = two_panes();
        tab.fullscreen_active = true;
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::EnterFullscreen, 5, 5),
            None
        );
    }

    #[test]
    fn a_converge_with_the_tab_flag_but_no_pane_flag_targets_the_focused_tiled_pane() {
        let mut tab = two_panes();
        tab.fullscreen_active = true;
        assert_eq!(
            resolve_pinch_target(&tab, term::PinchIntent::ExitFullscreen, 5, 5),
            Some((10, false))
        );
    }

    #[test]
    fn a_tap_under_a_hidden_floating_pane_focuses_the_tiled_pane_beneath() {
        let mut floating = pane_at(27, 0, 0, 80, 24);
        floating.floating = true;
        let mut left = pane_at(10, 0, 0, 40, 24);
        left.focused = true;
        let mut tab = tab_with(vec![left, pane_at(11, 40, 0, 40, 24), floating]);
        tab.floating_panes_visible = false;
        assert_eq!(resolve_tap_action(&tab, 45, 5), Some((11, false)));

        tab.floating_panes_visible = true;
        assert_eq!(
            resolve_tap_action(&tab, 45, 5),
            Some((27, false)),
            "with the layer visible the floating pane takes the tap"
        );
        tab.panes[2].focused = true;
        tab.panes[0].focused = false;
        assert_eq!(
            resolve_tap_action(&tab, 45, 5),
            None,
            "already the focused pane"
        );
    }

    #[test]
    fn a_tap_on_another_pane_answers_its_id_and_namespace() {
        let other = pane_at(11, 40, 0, 40, 24);
        let mut focused = pane_at(10, 0, 0, 40, 24);
        focused.focused = true;
        let tab = tab_with(vec![focused, other]);
        assert_eq!(resolve_tap_action(&tab, 45, 5), Some((11, false)));
    }

    #[test]
    fn a_tap_on_the_already_focused_pane_answers_nothing() {
        let mut focused = pane_at(10, 0, 0, 40, 24);
        focused.focused = true;
        let tab = tab_with(vec![focused, pane_at(11, 40, 0, 40, 24)]);
        assert_eq!(
            resolve_tap_action(&tab, 5, 5),
            None,
            "the Down that reached this tap already claimed focus — nothing \
             extra to do"
        );
    }

    #[test]
    fn a_stale_or_no_hit_tap_answers_nothing() {
        let tab = tab_with(vec![pane_at(10, 0, 0, 40, 24)]);
        assert_eq!(resolve_tap_action(&tab, 90, 90), None);
        assert_eq!(resolve_tap_action(&tab_with(Vec::new()), 0, 0), None);
    }

    #[test]
    fn capability_present_always_routes_to_a_mouse_frame() {
        let mut focused = pane_at(10, 0, 0, 40, 24);
        focused.focused = true;
        let tab = tab_with(vec![focused]);
        assert!(matches!(
            resolve_wheel_route(true, Some(&tab)),
            WheelRoute::Mouse
        ));
        assert!(matches!(resolve_wheel_route(true, None), WheelRoute::Mouse));
    }

    #[test]
    fn capability_absent_falls_back_to_the_active_tabs_focused_pane() {
        let mut focused = pane_at(10, 0, 0, 40, 24);
        focused.focused = true;
        let other = pane_at(11, 40, 0, 40, 24);
        let tab = tab_with(vec![other, focused]);
        match resolve_wheel_route(false, Some(&tab)) {
            WheelRoute::Scroll { pane_id, is_plugin } => {
                assert_eq!(pane_id, 10);
                assert!(!is_plugin);
            }
            other => panic!("expected a Scroll route, got a different one: {other:?}"),
        }
    }

    #[test]
    fn capability_absent_with_nothing_focused_drops_the_step() {
        let tab = tab_with(vec![pane_at(10, 0, 0, 40, 24)]);
        assert!(matches!(
            resolve_wheel_route(false, Some(&tab)),
            WheelRoute::Drop
        ));
        assert!(matches!(resolve_wheel_route(false, None), WheelRoute::Drop));
    }
}
