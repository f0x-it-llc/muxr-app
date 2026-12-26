//! The workbench frame `shell_page` mounts on a tablet: the sidebar column beside a stage
//! hosting the inner navigator, whose pages read the stage's own size. Whether the sidebar docks
//! follows the rail state for the window's orientation, read at layout, not at build.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult, InputEvent,
    LayoutCtx, PaintCtx, PaintScene, Point, Rect, SemanticsCtx, Size, View, Widget, build_child,
    rebuild_child, route_event_single, teardown_child,
};
use frust::{
    AnyView, Component, CrossAxisAlignment, Get, GetUntracked, Location, NavigatorController,
    Owner, RwSignal, Set, SizedBox, WindowInsets, WindowMetrics, any, column, component, container,
    navigator, provide_context, row, safe_area, scroll_view, semantics, shortcuts, spawn_local,
    stack,
};

use crate::AppState;
use crate::connection::connected_endpoint;
use crate::features::attention::di::{
    CardActions, WaitingAgent, expect_attention_controller, needs_you_body,
};
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::monitor::di::{
    StageHostGuard, close_docked_process, close_process_sheet, dock_picked as dock_monitor_pick,
    register_stage_host, request_process_sheet_reopen, stage_host, take_process_sheet_reopen,
};
use crate::features::servers::di::{ServersSwitcherController, expect_servers_controller};
use crate::features::sessions::di::{
    NavigatorActions, ShellSessions, close_info_sheet, request_info_sheet_reopen, shell_sessions,
    take_info_sheet_reopen,
};
use crate::features::sessions::domain::entities::SessionClient;
use crate::features::settings::di::expect_preferences_repository;
use crate::features::settings::domain::entities::{Orientation, RailState, WorkbenchPrefs};
use crate::features::terminal::di::discard_parked_terminal;
use crate::features::terminal::domain::feed::LinkStatus;
use crate::responsive::{OnWorkbenchStage, Responsive, SizeClass, WidthBand};
use crate::routes::{Nav, TERMINAL_SESSION_QUERY_KEY, app_nav, is_empty_stage, stage_transition};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::popover::show_popover;

use super::agents::open_all_agents;
use super::commands::{COMMANDS, CommandId, Group, Runner};
use super::mode::{StageMode, mode_of};
use super::navigator::source::NavigatorSource;
use super::presentation::workbench_prefs_handle;
use super::rail::{
    self, OverlayEnv, animated_column, back_host, overlay_frame, rail_column, with_exit_row,
};
use super::session_info::{InfoAnchor, InfoEnv, InfoRequest, SessionInfoSync, session_info_host};
use super::shortcuts::{ShortcutsSync, shortcuts_host};
use super::sidebar::model::SidebarModel;
use super::sidebar::view::{SidebarActions, live_actions, live_model, sidebar, sidebar_pending};
use super::stage::{
    OpenAnchored, StageEnv, bars, empty_bar, empty_body, last_session, server_label, session_chrome,
};
use super::state::{
    SIDEBAR_WIDTH, corner_clearance, docks, effective_rail, empty_stage_rail, sidebar_width,
    stage_insets, stage_metrics, without_bars,
};
use super::switcher::view::{PaletteSync, palette_host};

pub const SIDEBAR_LABEL: &str = "Sidebar";

/// What the commands that open a later surface ask for. The palette renders from `palette_open`;
/// the session-info popover reads the rest.
#[derive(Clone, Copy)]
pub struct WorkbenchUi {
    pub palette_open: RwSignal<bool>,
    /// The session-info popover that is open, or wanted.
    pub session_info: RwSignal<Option<InfoRequest>>,
    /// The attaches the server last listed, with the session they belong to.
    pub session_clients: RwSignal<Option<(String, Vec<SessionClient>)>>,
    /// Bumped once each time the mounted terminal loses its pane: the sidebar comes out to pick
    /// another.
    pub reveal_navigator_requests: RwSignal<u64>,
    pane_gone_seen: RwSignal<bool>,
    /// The keyboard shortcuts sheet is open, or wanted.
    pub shortcuts_open: RwSignal<bool>,
    /// The sidebar's drawer is open over the stage.
    pub overlay_open: RwSignal<bool>,
    /// While a finger drags the overlay, how far out it is, `0.0..=1.0`.
    pub overlay_progress: RwSignal<Option<f64>>,
    /// The terminal-only view: the sidebar and the tab bar are out, over an untouched memory.
    pub focused: RwSignal<bool>,
    /// The rail was changed on the empty stage, which until then lays out its sidebar.
    pub empty_stage_folded: RwSignal<bool>,
    /// The terminal location the stage last showed, and the server it belongs to, so Sessions
    /// can go back to it once the stage has left it.
    last_terminal: RwSignal<Option<(String, String)>>,
    /// The terminal location that detached while it was still the stage's page: its last builds
    /// must not record it again.
    detached_terminal: RwSignal<Option<String>>,
    /// The last [`Self::reveal_navigator_requests`] value acted on.
    reveal_seen: RwSignal<u64>,
    /// The stage location the last frame build saw: a different one means something navigated.
    route_seen: RwSignal<String>,
    /// A sheet a Compact page opens once on its next build: what a transient Tablet surface
    /// becomes when the window crosses the size-class line.
    pub reopen_as_sheet: RwSignal<Option<SheetKind>>,
    /// What the last `shell_page` build mounted and under which shell placement, so the next one
    /// can tell a change from a repeat.
    last_arrangement: RwSignal<Option<(u64, Arrangement)>>,
}

/// The sheet a transient Tablet surface becomes on Compact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetKind {
    SessionInfo,
    Process,
}

/// What `shell_page` mounted: the window's size class and whether that was the workbench frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrangement {
    pub class: SizeClass,
    pub workbench: bool,
}

thread_local! {
    static UI: RefCell<Option<WorkbenchUi>> = const { RefCell::new(None) };
    static POPOVER: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Whether `source` still feeds the mounted frame. A popover sits on the root overlay host, which
/// outlives the frame, so its body asks before it reads a signal of the source it captured.
pub(super) fn is_current_source(source: &Rc<NavigatorSource>) -> bool {
    NavigatorSource::current().is_some_and(|current| Rc::ptr_eq(&current, source))
}

/// Keeps the way to close the popover the frame just opened, for the frame's teardown and a
/// class change. `close` must do nothing once the popover has left.
pub(super) fn hold_popover(close: impl Fn() + 'static) {
    let previous = POPOVER.with(|cell| cell.borrow_mut().replace(Box::new(close)));
    if let Some(previous) = previous {
        previous();
    }
}

fn close_popover() {
    if let Some(close) = POPOVER.with(|cell| cell.borrow_mut().take()) {
        close();
    }
}

impl WorkbenchUi {
    /// The one per app instance, kept under the root owner so it outlives the frame that asked.
    pub fn ensure() -> WorkbenchUi {
        UI.with(|cell| {
            if let Some(ui) = *cell.borrow()
                && ui.palette_open.try_get_untracked().is_some()
            {
                return ui;
            }
            let ui = in_root_owner(|| WorkbenchUi {
                palette_open: RwSignal::new(false),
                session_info: RwSignal::new(None),
                shortcuts_open: RwSignal::new(false),
                session_clients: RwSignal::new(None),
                reveal_navigator_requests: RwSignal::new(0),
                pane_gone_seen: RwSignal::new(false),
                overlay_open: RwSignal::new(false),
                overlay_progress: RwSignal::new(None),
                focused: RwSignal::new(false),
                empty_stage_folded: RwSignal::new(false),
                last_terminal: RwSignal::new(None),
                detached_terminal: RwSignal::new(None),
                reveal_seen: RwSignal::new(0),
                route_seen: RwSignal::new(String::new()),
                reopen_as_sheet: RwSignal::new(None),
                last_arrangement: RwSignal::new(None),
            });
            *cell.borrow_mut() = Some(ui);
            ui
        })
    }

    /// Whether the last `shell_page` build mounted the workbench frame rather than the phone tree.
    pub fn workbench_mounted(&self) -> bool {
        self.last_arrangement
            .get_untracked()
            .is_some_and(|(_, arrangement)| arrangement.workbench)
    }

    /// Records what this build mounts and answers the arrangement the previous build of the same
    /// shell `placement` mounted: `None` on a placement's first build, which also drops any
    /// terminal parked by an earlier shell. Calls [`Self::on_class_change`] when the class moved.
    /// A connect waiting for its landing settles here, where the arrangement is first known.
    pub fn observe_arrangement(&self, now: Arrangement, placement: u64) -> Option<Arrangement> {
        app_nav().settle_home_landing(now.workbench);
        let last = self.last_arrangement.get_untracked();
        if last.map(|(_, arrangement)| arrangement) != Some(now)
            || last.map(|(id, _)| id) != Some(placement)
        {
            self.last_arrangement.set(Some((placement, now)));
        }
        let Some((id, before)) = last else {
            discard_parked_terminal();
            return None;
        };
        if id != placement {
            discard_parked_terminal();
            return None;
        }
        if before.class != now.class {
            self.on_class_change(before.class, now.class);
        }
        Some(before)
    }

    /// The window crossed the size-class line: each transient surface takes its other form.
    /// Nothing here navigates.
    pub fn on_class_change(&self, from: SizeClass, to: SizeClass) {
        debug_assert_ne!(from, to);
        close_popover();
        match to {
            SizeClass::Compact => {
                if self.palette_open.get_untracked() {
                    self.palette_open.set(false);
                }
                if let Some(request) = self.session_info.get_untracked() {
                    self.session_info.set(None);
                    // The phone's sheet opens on the selected session.
                    if let Some(sessions) = shell_sessions() {
                        sessions
                            .controller
                            .select_and_refresh_agents(&request.session);
                    }
                    request_info_sheet_reopen();
                }
                // The docked process inspector becomes the process sheet on the phone page.
                if let Some(picked) = close_docked_process() {
                    request_process_sheet_reopen(picked);
                    self.reopen_as_sheet.set(Some(SheetKind::Process));
                }
                self.close_overlay();
            }
            SizeClass::Tablet => {
                // The popover takes the sheet's place.
                let closed = close_info_sheet();
                // A sheet that was never opened is dropped: the popover takes its place.
                let pending = take_info_sheet_reopen();
                let session = match closed {
                    Some(session) => Some(session),
                    None if pending => carried_session(),
                    None => None,
                };
                if let Some(session) = session {
                    self.open_session_info(session, InfoAnchor::Corner);
                }
                if let Some(picked) = close_process_sheet() {
                    dock_monitor_pick(picked);
                }
                if self.reopen_as_sheet.get_untracked() == Some(SheetKind::Process) {
                    self.dock_process();
                }
                if self.reopen_as_sheet.get_untracked().is_some() {
                    self.reopen_as_sheet.set(None);
                }
            }
        }
    }

    /// Raises [`Self::reveal_navigator_requests`] on the edge into a gone pane, a tick later: a
    /// build must not write a signal another build reads.
    pub fn note_pane_gone(&self, gone: bool) {
        if self.pane_gone_seen.get_untracked() == gone {
            return;
        }
        self.pane_gone_seen.set(gone);
        if gone {
            let requests = self.reveal_navigator_requests;
            spawn_local(async move { requests.set(requests.get_untracked() + 1) });
        }
    }

    /// Taken once: the next Compact page build asks and gets it, the build after gets nothing.
    pub fn take_reopen_as_sheet(&self) -> Option<SheetKind> {
        let kind = self.reopen_as_sheet.get_untracked()?;
        self.reopen_as_sheet.set(None);
        Some(kind)
    }

    pub fn open_session_info(&self, session: String, anchor: InfoAnchor) {
        self.session_info.set(Some(InfoRequest { session, anchor }));
    }

    /// Opens the rail's overlay form; the back navigator takes a page so Back closes it first.
    pub fn open_overlay(&self) {
        if self.overlay_open.get_untracked() {
            return;
        }
        self.overlay_open.set(true);
        rail::hold_back(*self);
    }

    pub fn close_overlay(&self) {
        if self.overlay_open.get_untracked() {
            self.overlay_open.set(false);
            rail::release_back();
        }
    }

    pub fn toggle_overlay(&self) {
        if self.overlay_open.get_untracked() {
            self.close_overlay();
        } else {
            self.open_overlay();
        }
    }

    /// A swipe was let go: the overlay settles open or closed from where the finger left it.
    pub fn finish_pan(&self, open: bool) {
        self.overlay_progress.set(None);
        if open {
            self.open_overlay();
        } else {
            self.close_overlay();
        }
    }

    /// Every navigation from the overlay (a session, tab or pane pick, a server pick, a command)
    /// changes the stage's location, so this one check closes the overlay after any of them.
    fn note_location(&self, location: String) {
        if self.route_seen.get_untracked() == location {
            return;
        }
        self.route_seen.set(location);
        self.close_overlay();
    }

    /// Acts once on the request `requests` numbers: a sidebar that is not docked comes over the
    /// stage.
    fn take_reveal(&self, requests: u64, docked: bool) {
        if self.reveal_seen.get_untracked() == requests {
            return;
        }
        self.reveal_seen.set(requests);
        if !docked {
            self.open_overlay();
        }
    }

    /// The terminal location the stage last showed on `endpoint`'s server.
    pub fn last_terminal_on(&self, endpoint: &str) -> Option<String> {
        self.last_terminal
            .get_untracked()
            .filter(|(server, _)| server == endpoint)
            .map(|(_, location)| location)
    }

    fn note_terminal(&self, endpoint: String, location: String) {
        if self.detached_terminal.get_untracked().as_ref() == Some(&location) {
            return;
        }
        let next = Some((endpoint, location));
        if self.last_terminal.get_untracked() != next {
            self.last_terminal.set(next);
        }
    }

    /// The terminal the stage left is detached: nothing goes back to it.
    pub fn forget_terminal(&self) {
        self.last_terminal.set(None);
    }

    /// The stage's own terminal detached: forgotten, and kept forgotten until the stage has left it.
    fn note_detached(&self) {
        let location = self
            .last_terminal
            .get_untracked()
            .map(|(_, location)| location);
        self.detached_terminal.set(location);
        self.forget_terminal();
    }

    fn settle_detached(&self, here: Option<&str>) {
        let detached = self.detached_terminal.get_untracked();
        if detached.is_some() && detached.as_deref() != here {
            self.detached_terminal.set(None);
        }
    }

    /// A process sheet that was queued but never opened docks as the inspector.
    fn dock_process(&self) {
        if let Some(picked) = take_process_sheet_reopen() {
            dock_monitor_pick(picked);
        }
    }
}

/// The session a requested info sheet that never opened was for: the selected one while it is
/// listed, else the attached one.
fn carried_session() -> Option<String> {
    let selected = shell_sessions().and_then(|sessions| {
        let id = sessions.controller.selected.get_untracked()?;
        let listed = sessions.controller.sessions.get_untracked();
        listed.iter().any(|s| s.id == id).then_some(id)
    });
    selected.or_else(|| {
        let view = NavigatorSource::current()?.attached.get_untracked()?;
        Some(view.session_id)
    })
}

/// The terminal the stage last left on the connected server, for Sessions to go back to.
pub fn resumable_terminal() -> Option<String> {
    WorkbenchUi::ensure().last_terminal_on(&connected_endpoint()?)
}

/// The terminal the pages go back to, while the server still lists its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeTarget {
    pub location: String,
    pub session: String,
    pub name: String,
}

/// Tracked on the remembered terminal and the listed sessions.
pub fn resume_target(sessions: &ShellSessions) -> Option<ResumeTarget> {
    let endpoint = connected_endpoint()?;
    let ui = WorkbenchUi::ensure();
    let (_, location) = ui.last_terminal.get().filter(|(of, _)| *of == endpoint)?;
    let session = Location::parse(&location)
        .query
        .get(TERMINAL_SESSION_QUERY_KEY)?
        .clone();
    let listed = sessions.controller.sessions.get();
    let name = match listed.into_iter().find(|listed| listed.id == session) {
        Some(listed) => listed.name,
        None if sessions.controller.loaded.get() => return None,
        None => session
            .split_once(':')
            .map_or(session.as_str(), |(_, name)| name)
            .to_string(),
    };
    Some(ResumeTarget {
        location,
        session,
        name,
    })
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

/// Tracked: the agents that need the user on this server, for the bar's pill; zero unless `shown`.
fn waiting_count(source: &NavigatorSource, shown: bool) -> usize {
    if !shown {
        return 0;
    }
    let attention = expect_attention_controller();
    let sessions = source.sessions();
    attention.refresh(&sessions.controller);
    attention.waiting(&sessions).len()
}

/// The pill's popover: the waiting agents with their answer keys.
fn needs_you_popover(
    nav: &Nav,
    inner: &NavigatorController<AppState>,
    source: &Rc<NavigatorSource>,
    server: &str,
) -> OpenAnchored {
    let attention = expect_attention_controller();
    let actions = Rc::new(live_actions(nav, inner, source));
    let (nav, source, server) = (nav.clone(), Rc::clone(source), server.to_string());
    Rc::new(move |state: &mut AppState, anchor: Rect| {
        let overlays = state.overlays.clone();
        let show_all: Rc<dyn Fn()> = {
            let (nav, source) = (nav.clone(), Rc::clone(&source));
            Rc::new(move || open_all_agents(&overlays, anchor, &nav, &source))
        };
        let (attention, actions, source, server) = (
            Arc::clone(&attention),
            Rc::clone(&actions),
            Rc::clone(&source),
            server.clone(),
        );
        let popover = show_popover(&state.overlays, anchor, move |popover| {
            if !is_current_source(&source) {
                return any(SizedBox::<AppState>(Some(0.0), Some(0.0)));
            }
            let sessions = source.sessions();
            let items = attention.waiting(&sessions);
            let working = attention.working_count(&sessions);
            let (actions, opened) = (Rc::clone(&actions), popover.clone());
            let card = CardActions::new(
                &attention,
                server.clone(),
                move |state: &mut AppState, agent: &WaitingAgent| {
                    (actions.open_agent)(state, agent);
                    opened.close();
                },
            );
            let (all, show_all) = (popover.clone(), show_all.clone());
            let body = needs_you_body(&items, working, &card, move |_: &mut AppState| {
                let show_all = Rc::clone(&show_all);
                all.close_then(move || show_all());
            });
            any(scroll_view(body).shrink_wrap(true))
        });
        hold_popover(move || {
            popover.close();
        });
    })
}

/// The sidebar over the frame's source, or its loading form while no server is known.
fn sidebar_column(
    model: Option<&SidebarModel>,
    actions: &SidebarActions<AppState>,
) -> AnyView<AppState> {
    match model {
        Some(model) => any(sidebar(model, actions)),
        None => any(sidebar_pending(actions)),
    }
}

/// The empty stage's body over the page; nothing elsewhere, and nothing until the list is in.
fn welcome(
    source: &NavigatorSource,
    empty_stage: bool,
    colors: &Palette,
    actions: &SidebarActions<AppState>,
) -> AnyView<AppState> {
    let sessions = source.sessions().controller;
    if !(empty_stage && sessions.loaded.get()) {
        return any(SizedBox::<AppState>(Some(0.0), Some(0.0)));
    }
    let target = last_session(&sessions.sessions.get(), &sessions.recency.get());
    let now_ms = u64::try_from(epoch_millis()).unwrap_or(0);
    empty_body(colors, target, now_ms, Rc::clone(&actions.attach))
}

/// No app bar: the frame replaces it.
pub(crate) fn workbench_page(
    inner: &NavigatorController<AppState>,
    nav: &Nav,
    rule: Responsive,
    prefs: WorkbenchPrefs,
    window: Option<WindowMetrics>,
) -> impl View<AppState> {
    let switcher = expect_servers_controller();
    switcher.set_strip_mounted(true);
    let landing = nav.clone();
    let mut pages = navigator(inner, move || landing.landing_page())
        .transition(stage_transition())
        .pop_swipe(false);
    if let Some(route) = nav.landing_route() {
        pages = pages.root_route(route);
    }
    let scaffold = frust::scaffold(nav.route_observer().observe(pages));
    // Before the stage: a `/sessions` page mounting this frame finds the poller to reuse.
    let source = NavigatorSource::ensure();

    // Tracked: a terminal mounting, leaving or going immersive re-lays the columns.
    let mode = mode_of(&nav.route_observer().path());
    let chrome = session_chrome(mode);
    let immersive = chrome.as_ref().is_some_and(|chrome| chrome.immersive);
    let ui = WorkbenchUi::ensure();
    let focused = ui.focused.get();
    let here = nav.route_observer().current();
    let empty_stage = here.as_ref().is_some_and(is_empty_stage);
    if !empty_stage && ui.empty_stage_folded.get_untracked() {
        spawn_local(async move { ui.empty_stage_folded.set(false) });
    }
    let location = here.as_ref().map(|here| here.location_string());
    {
        let location = location.clone();
        spawn_local(async move { ui.settle_detached(location.as_deref()) });
    }
    // The empty stage is no terminal to come back to.
    if mode == Some(StageMode::Session)
        && !empty_stage
        && let Some(location) = location
        && let Some(endpoint) = connected_endpoint()
    {
        spawn_local(async move { ui.note_terminal(endpoint, location) });
    }
    let rails = [Orientation::Landscape, Orientation::Portrait].map(|orientation| {
        if immersive || focused {
            RailState::Hidden
        } else {
            let remembered = effective_rail(prefs.rail, orientation, rule.band);
            if empty_stage {
                let dockable = docks(orientation, rule.band);
                empty_stage_rail(remembered, dockable, ui.empty_stage_folded.get())
            } else {
                remembered
            }
        }
    });
    // The window's orientation picks the rail the columns lay out by, as `RailColumnWidget` does.
    let index = window.map_or(0, |window| {
        match Orientation::of(window.size.width, window.size.height) {
            Orientation::Landscape => 0,
            Orientation::Portrait => 1,
        }
    });
    if let Some(host) = stage_host() {
        let _ = host.docked.try_set(rails[index] == RailState::Shown);
    }
    let tabbed = !focused && chrome.as_ref().is_some_and(|chrome| !chrome.immersive);
    let paged = mode.filter(|mode| *mode != StageMode::Session && !focused);
    // No session attached: the reduced bar and the next step stand in the terminal's place.
    let bare = empty_stage && !focused;
    let bars_shown = tabbed || paged.is_some() || bare;
    let metrics = window.map(|window| {
        let stage = stage_metrics(window, rails[index]);
        if bars_shown {
            without_bars(stage)
        } else {
            stage
        }
    });
    let colors = Palette::from_theme(&active_theme());
    let orientation = Rc::new(Cell::new(if index == 1 {
        Orientation::Portrait
    } else {
        Orientation::Landscape
    }));
    let overlay_ok = rails[index] == RailState::Hidden;
    if !overlay_ok && ui.overlay_open.get_untracked() {
        spawn_local(async move { ui.close_overlay() });
    }
    let location = format!("{:?}", nav.route_observer().current());
    if location != ui.route_seen.get_untracked() {
        spawn_local(async move { ui.note_location(location) });
    }
    let requests = ui.reveal_navigator_requests.get();
    if requests != ui.reveal_seen.get_untracked() {
        let docked = !overlay_ok;
        spawn_local(async move { ui.take_reveal(requests, docked) });
    }
    let band = Rc::new(Cell::new(rule.band));
    ui.note_pane_gone(
        chrome
            .as_ref()
            .is_some_and(|chrome| chrome.link == Some(LinkStatus::PaneGone)),
    );
    let runner = Rc::new(Runner::new(
        nav.clone(),
        ui,
        workbench_prefs_handle(),
        expect_preferences_repository(),
        Rc::clone(&orientation),
        Rc::clone(&band),
    ));
    let server = server_label(&source);
    let env = StageEnv {
        nav,
        runner: &runner,
        colors: &colors,
        rail: rails[index],
        server: &server,
        inner,
        source: &source,
        waiting: waiting_count(&source, tabbed && rails[index] == RailState::Hidden),
        open_needs_you: needs_you_popover(nav, inner, &source, &server),
        mapped: metrics.is_some_and(|metrics| Responsive::of(Some(metrics)).is_tablet()),
    };
    let bars = if bare {
        empty_bar(&env)
    } else {
        bars(&env, paged, chrome.as_ref().filter(|_| !focused))
    };
    let actions = live_actions(nav, inner, &source);
    let welcome = welcome(&source, empty_stage, &colors, &actions);
    // Stacked in every state: a changed tree shape would remount the navigator.
    let page = column::<AppState>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .child(bars)
        .flex(1, stack().child(scaffold).child(welcome));
    let info = InfoEnv {
        ui,
        source: Rc::clone(&source),
        actions: NavigatorActions::new(&nav.inner_navigator(), source.sessions().controller),
    };
    // Closed while immersive: the signal follows, so leaving fullscreen does not bring it back.
    if immersive && ui.session_info.get_untracked().is_some() {
        spawn_local(async move { ui.session_info.set(None) });
    }
    let stage = StageView {
        child: page,
        metrics,
        window_width: window.map(|window| window.size.width),
        leading_covered: rails.map(|rail| sidebar_width(rail) > 0.0),
        fill: if chrome.is_some() && !immersive {
            colors.well
        } else if empty_stage {
            colors.void
        } else {
            colors.page
        },
    };
    let model = live_model(&source);
    let columns = safe_area(
        row()
            .child(animated_column(
                semantics(sidebar_column(model.as_ref(), &actions)).label(SIDEBAR_LABEL),
                SIDEBAR_WIDTH,
                sidebar_width(rails[index]),
                &colors,
                &orientation,
            ))
            .flex(1, stage)
            .child(component(SourceLifetime(source, switcher, ui)))
            .child(back_host())
            .cross_axis(CrossAxisAlignment::Stretch),
    )
    .bottom(false)
    .right(false);
    // The overlay's own copy of the rail, mounted only while the rail is out of the layout.
    let panel = if overlay_ok {
        let rail_panel = rail_column(
            semantics(sidebar_column(model.as_ref(), &actions)).label(SIDEBAR_LABEL),
            SIDEBAR_WIDTH,
            &colors,
            &orientation,
        );
        // The rail's colour runs under the status bar; its content starts below it.
        let rail_panel =
            container(safe_area(rail_panel).bottom(false).right(false)).fill(colors.surface);
        if immersive {
            any(with_exit_row(
                rail_panel,
                CommandId::Immersive,
                &runner,
                &colors,
            ))
        } else if focused {
            // The tab bar is gone, so touch needs its own way back.
            any(with_exit_row(
                rail_panel,
                CommandId::Focus,
                &runner,
                &colors,
            ))
        } else {
            any(rail_panel)
        }
    } else {
        any(SizedBox::<AppState>(Some(0.0), Some(0.0)))
    };
    let env = OverlayEnv {
        ui,
        available: overlay_ok,
        edge: overlay_ok,
        handle: overlay_ok && (immersive || focused || rule.band == WidthBand::Full),
        colors: &colors,
    };
    let frame = overlay_frame(columns, panel, &env);
    let sync = PaletteSync {
        ui,
        runner: Rc::clone(&runner),
    };
    stack()
        .child(bind_commands(frame, &runner))
        .child(palette_host())
        .child(session_info_host())
        .child(shortcuts_host())
        .child(component(sync))
        .child(component(ShortcutsSync {
            ui,
            window_height: window.map(|window| window.size.height),
        }))
        .child(component(SessionInfoSync { env: info, window }))
        .child(component(StageHostSync {
            docked: rails[index] == RailState::Shown,
        }))
}

/// Lends the stage's pages the frame's rail state while the frame is mounted. Zero size.
struct StageHostSync {
    docked: bool,
}

struct HostState {
    docked: RwSignal<bool>,
    _registered: StageHostGuard,
}

impl Component for StageHostSync {
    type State = HostState;

    fn init(&self) -> HostState {
        let docked = RwSignal::new(self.docked);
        HostState {
            docked,
            _registered: register_stage_host(
                docked,
                Rc::new(|| WorkbenchUi::ensure().note_detached()),
            ),
        }
    }

    fn build(&self, state: &mut HostState) -> impl View<HostState> {
        let (signal, wanted) = (state.docked, self.docked);
        if signal.get_untracked() != wanted {
            spawn_local(async move {
                let _ = signal.try_set(wanted);
            });
        }
        SizedBox::<HostState>(Some(0.0), Some(0.0))
    }
}

/// Every chord of the registry, global, so a focused widget that handles the key still wins.
/// Only this frame registers them: a phone has none.
fn bind_commands<V: View<AppState>>(frame: V, runner: &Rc<Runner>) -> impl View<AppState> + use<V> {
    let mut bound = shortcuts(frame);
    for group in Group::ALL {
        bound = bound.group(group.name());
        for command in COMMANDS.iter().filter(|command| command.group == group) {
            let Some(chord) = command.chord else {
                continue;
            };
            let runner = Rc::clone(runner);
            let id = command.id;
            bound = bound.global(chord, command.label, move |_: &mut AppState| {
                runner.run(id);
            });
        }
    }
    bound
}

/// Holds the frame's [`NavigatorSource`] for as long as the frame is mounted, disposing it with
/// the frame.
struct SourceLifetime(
    Rc<NavigatorSource>,
    Arc<ServersSwitcherController>,
    WorkbenchUi,
);

struct SourceGuard(
    Rc<NavigatorSource>,
    Arc<ServersSwitcherController>,
    WorkbenchUi,
);

impl Drop for SourceGuard {
    fn drop(&mut self) {
        self.0.dispose();
        close_popover();
        self.1.set_strip_mounted(false);
        if self.2.overlay_open.try_get_untracked() == Some(true) {
            self.2.overlay_open.set(false);
        }
        if self.2.session_info.try_get_untracked().flatten().is_some() {
            self.2.session_info.set(None);
        }
    }
}

impl Component for SourceLifetime {
    type State = SourceGuard;

    fn init(&self) -> SourceGuard {
        SourceGuard(Rc::clone(&self.0), Arc::clone(&self.1), self.2)
    }

    fn build(&self, _state: &mut SourceGuard) -> impl View<SourceGuard> {
        SizedBox::<SourceGuard>(Some(0.0), Some(0.0))
    }
}

/// Hosts the stage under an owner of its own that provides the stage-sized [`WindowMetrics`], so
/// every page below reads that, while the frame above keeps the window's. Starts the content below
/// the window's top corners.
struct StageView<V> {
    child: V,
    metrics: Option<WindowMetrics>,
    /// The window width `metrics` was derived from: they apply only while the window still has it.
    window_width: Option<f64>,
    /// `[landscape, portrait]`: the docked sidebar stands at the top-leading corner.
    leading_covered: [bool; 2],
    /// Painted under the page and through the bottom and trailing insets, which the frame leaves
    /// to its columns.
    fill: Color,
}

struct StageWidget {
    child: ChildPod,
    owner: Owner,
    /// The width the stage is heading for, which its content is laid out at all along.
    target_width: Option<f64>,
    window_width: Option<f64>,
    leading_covered: [bool; 2],
    fill: Color,
}

impl<State: 'static, V: View<State>> View<State> for StageView<V> {
    type Element = StageWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> StageWidget {
        let owner = Owner::new();
        let child = owner.with(|| {
            if let Some(metrics) = self.metrics {
                provide_context(metrics);
            }
            provide_context(OnWorkbenchStage);
            build_child(&self.child, ctx)
        });
        StageWidget {
            child,
            owner,
            target_width: self.metrics.map(|metrics| metrics.size.width),
            window_width: self.window_width,
            leading_covered: self.leading_covered,
            fill: self.fill,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut StageWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let owner = element.owner.clone();
        let mut flags = owner.with(|| {
            if let Some(metrics) = self.metrics {
                provide_context(metrics);
            }
            provide_context(OnWorkbenchStage);
            rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
        });
        let target_width = self.metrics.map(|metrics| metrics.size.width);
        if element.target_width != target_width || element.window_width != self.window_width {
            element.target_width = target_width;
            element.window_width = self.window_width;
            flags |= ChangeFlags::LAYOUT;
        }
        if prev.leading_covered != self.leading_covered {
            element.leading_covered = self.leading_covered;
            flags |= ChangeFlags::LAYOUT;
        }
        if prev.fill != self.fill {
            element.fill = self.fill;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut StageWidget, ctx: &mut BuildCtx<'_>) {
        let owner = element.owner.clone();
        owner.with(|| teardown_child(&self.child, &mut element.child, ctx));
        owner.cleanup();
    }
}

impl Widget for StageWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let window = ctx.window_size();
        let index = match Orientation::of(window.width, window.height) {
            Orientation::Landscape => 0,
            Orientation::Portrait => 1,
        };
        let insets = ctx.window_insets();
        let corners = insets.corner_insets;
        let top = corner_clearance(
            corners.top_left.height,
            corners.top_right.height,
            self.leading_covered[index],
        );
        let finite = |max: f64, min: f64| if max.is_finite() { max } else { min };
        let width = finite(bc.max().width, bc.min().width);
        let height = finite(bc.max().height, bc.min().height);
        let pad = insets.padding();
        // The columns beside the stage glide while the content is already at its final width, so a
        // terminal in it is resized once, not once per frame of the glide; the box clips it.
        let current = self
            .window_width
            .is_some_and(|built| (built - window.width).abs() < 0.5);
        let content = Size::new(
            self.target_width
                .filter(|_| current)
                .unwrap_or((width - pad.right).max(0.0)),
            (height - top - pad.bottom).max(0.0),
        );
        let child = &mut self.child;
        ctx.with_window_insets(stage_content_insets(insets), |ctx| {
            child.layout_child(ctx, &BoxConstraints::tight(content));
        });
        self.child.set_origin(Point::new(0.0, top));
        bc.constrain(Size::new(width, height))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        scene.fill_rect(ctx.origin(), ctx.size(), self.fill);
        let insets = stage_content_insets(ctx.window_insets());
        let child = &mut self.child;
        scene.push_clip(ctx.origin(), ctx.size());
        ctx.with_window_insets(insets, |ctx| child.paint_child(ctx, scene));
        scene.pop_clip();
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }

    fn hit_test_self(&self) -> bool {
        false
    }

    frust::authoring::visit_children!(child);
}

/// What the stage's page reads: the frame leaves the bottom and trailing insets unconsumed so its
/// columns can paint through them, and the stage keeps its content out of them by consuming them
/// here.
fn stage_content_insets(insets: WindowInsets) -> WindowInsets {
    stage_insets(insets.consuming(false, false, true, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::settings::domain::entities::RailState;

    #[test]
    fn the_sidebar_column_takes_width_only_when_shown() {
        assert_eq!(sidebar_width(RailState::Shown), 248.0);
        assert_eq!(sidebar_width(RailState::Hidden), 0.0);
    }
}
