//! The workbench frame `shell_page` mounts on a tablet: a strip and the sidebar column beside a
//! stage hosting the inner navigator, whose pages read the stage's own size. Which columns show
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
    AnyView, Component, CrossAxisAlignment, Get, GetUntracked, NavigatorController, Owner,
    RwSignal, Set, SizedBox, WindowInsets, WindowMetrics, any, column, component, container,
    navigator, provide_context, row, safe_area, scroll_view, semantics, shortcuts, spawn_local,
    stack,
};

use crate::AppState;
use crate::connection::connected_endpoint;
use crate::features::attention::di::{
    CardActions, WaitingAgent, expect_attention_controller, needs_you_body,
};
use crate::features::monitor::di::{
    STAGE_HEADER_HEIGHT, StageHostGuard, close_docked_process, close_process_sheet,
    dock_process as dock_monitor_pid, register_stage_host, request_process_sheet_reopen,
    stage_host, take_process_sheet_reopen,
};
use crate::features::servers::di::{ServersSwitcherController, expect_servers_controller};
use crate::features::sessions::di::{
    NavigatorActions, all_agents_opener, close_info_sheet, request_info_sheet_reopen,
    take_info_sheet_reopen,
};
use crate::features::sessions::domain::entities::SessionClient;
use crate::features::settings::di::{
    SETTINGS_BACK_ROW_HEIGHT, SETTINGS_HEADER_HEIGHT, expect_preferences_repository,
};
use crate::features::settings::domain::entities::{Orientation, RailState, WorkbenchPrefs};
use crate::features::terminal::di::discard_parked_terminal;
use crate::features::terminal::domain::feed::LinkStatus;
use crate::responsive::{OnWorkbenchStage, Responsive, SizeClass, WidthBand};
use crate::routes::{Nav, app_nav, is_empty_stage, stage_transition};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::popover::show_popover;

use super::commands::{COMMANDS, Group, Runner};
use super::inspector::{InspectorEnv, InspectorFeed, InspectorSync, dock, inspector_host};
use super::map::view::HEADER_HEIGHT as MAP_HEADER_HEIGHT;
use super::mode::{StageMode, mode_of};
use super::navigator::source::NavigatorSource;
use super::needs_you::{band_reserve, needs_you_host};
use super::presentation::workbench_prefs_handle;
use super::rail::{
    self, OverlayEnv, animated_column, back_host, overlay_frame, rail_column, with_exit_row,
};
use super::sidebar::model::SidebarModel;
use super::sidebar::view::{SidebarActions, live_actions, live_model, sidebar, sidebar_pending};
use super::stage::{OpenAnchored, StageEnv, bars, server_facts, session_chrome};
use super::state::{
    Reveal, SIDEBAR_WIDTH, STRIP_WIDTH, corner_clearance, effective_rail, empty_stage_rail,
    rail_for_mode, reveal_for, shown_rail, sidebar_width, stage_insets, stage_metrics, strip_width,
    without_bars,
};
use super::strip::strip_view;
use super::switcher::view::{PaletteSync, palette_host};

pub const STRIP_LABEL: &str = "Servers and modes";
pub const SIDEBAR_LABEL: &str = "Sidebar";

/// What the commands that open a later surface ask for. The palette renders from `palette_open`;
/// the inspector reads the rest.
#[derive(Clone, Copy)]
pub struct WorkbenchUi {
    pub palette_open: RwSignal<bool>,
    pub inspector_open: RwSignal<bool>,
    /// The panel is docked over the frame's trailing edge, not closed or a side sheet: the map
    /// keeps that width clear.
    pub inspector_docked: RwSignal<bool>,
    /// The session a sidebar row chose for the inspector; `None` follows the attached one.
    pub inspected: RwSignal<Option<String>>,
    /// The attaches the server last listed, with the session they belong to.
    pub inspector_clients: RwSignal<Option<(String, Vec<SessionClient>)>>,
    /// Set once a workbench chord has fired: evidence of a hardware keyboard, which nothing else
    /// reports, so the status line's shortcut hint waits for it.
    pub chord_fired: RwSignal<bool>,
    /// Bumped once each time the mounted terminal loses its pane: the sidebar comes out to pick
    /// another.
    pub reveal_navigator_requests: RwSignal<u64>,
    pane_gone_seen: RwSignal<bool>,
    /// The rail's overlay form (the peek, or the drawer on the Collapsed band) is open.
    pub overlay_open: RwSignal<bool>,
    /// While a finger drags the overlay, how far out it is, `0.0..=1.0`.
    pub overlay_progress: RwSignal<Option<f64>>,
    /// A Strip rail shows its sidebar too, without being the remembered state.
    pub rail_revealed: RwSignal<bool>,
    /// The stage mode the sidebar was revealed in: another mode drops the reveal.
    revealed_in: RwSignal<Option<StageMode>>,
    /// The rail was changed on the empty stage, which until then lays out its sidebar.
    pub empty_stage_folded: RwSignal<bool>,
    /// The terminal location the stage last showed, and the server it belongs to, so Sessions
    /// can go back to it once the stage has left it.
    last_terminal: RwSignal<Option<(String, String)>>,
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

/// The sheet a docked Tablet panel becomes on Compact.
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
                inspector_open: RwSignal::new(false),
                inspector_docked: RwSignal::new(false),
                inspected: RwSignal::new(None),
                inspector_clients: RwSignal::new(None),
                chord_fired: RwSignal::new(false),
                reveal_navigator_requests: RwSignal::new(0),
                pane_gone_seen: RwSignal::new(false),
                overlay_open: RwSignal::new(false),
                overlay_progress: RwSignal::new(None),
                rail_revealed: RwSignal::new(false),
                revealed_in: RwSignal::new(None),
                empty_stage_folded: RwSignal::new(false),
                last_terminal: RwSignal::new(None),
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
        match to {
            SizeClass::Compact => {
                if self.palette_open.get_untracked() {
                    self.palette_open.set(false);
                }
                if self.inspector_open.get_untracked() {
                    self.inspector_open.set(false);
                    request_info_sheet_reopen();
                }
                // The docked process inspector becomes the process sheet on the phone page.
                if let Some(pid) = close_docked_process() {
                    request_process_sheet_reopen(pid);
                    self.reopen_as_sheet.set(Some(SheetKind::Process));
                }
                self.close_overlay();
            }
            SizeClass::Tablet => {
                // The docked inspector takes the sheet's place; with the workbench off the
                // phone's sheet stays as it is.
                if workbench_prefs_handle().get_untracked().enabled && close_info_sheet() {
                    self.inspector_open.set(true);
                }
                // A sheet that was never opened is dropped: a docked panel takes its place.
                if take_info_sheet_reopen() {
                    self.inspector_open.set(true);
                }
                if workbench_prefs_handle().get_untracked().enabled
                    && let Some(pid) = close_process_sheet()
                {
                    dock_monitor_pid(pid);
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

    /// Every navigation from the overlay (a session, tab or pane pick, a strip pick, a command)
    /// changes the stage's location, so this one check closes the overlay after any of them.
    fn note_location(&self, location: String) {
        if self.route_seen.get_untracked() == location {
            return;
        }
        self.route_seen.set(location);
        self.close_overlay();
    }

    /// Acts once on the request `requests` numbers, as the frame that saw it decided.
    fn take_reveal(&self, requests: u64, reveal: Reveal, mode: Option<StageMode>) {
        if self.reveal_seen.get_untracked() == requests {
            return;
        }
        self.reveal_seen.set(requests);
        match reveal {
            Reveal::Nothing => {}
            Reveal::ExpandRail => {
                self.revealed_in.set(mode);
                self.rail_revealed.set(true);
            }
            Reveal::Overlay => self.open_overlay(),
        }
    }

    /// Takes back a reveal; the remembered rail is untouched.
    pub fn hide_revealed(&self) {
        if self.rail_revealed.get_untracked() {
            self.rail_revealed.set(false);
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
        let next = Some((endpoint, location));
        if self.last_terminal.get_untracked() != next {
            self.last_terminal.set(next);
        }
    }

    /// A process sheet that was queued but never opened docks as the inspector.
    fn dock_process(&self) {
        if let Some(pid) = take_process_sheet_reopen() {
            dock_monitor_pid(pid);
        }
    }
}

/// The terminal the stage last left on the connected server, for Sessions to go back to.
pub fn resumable_terminal() -> Option<String> {
    WorkbenchUi::ensure().last_terminal_on(&connected_endpoint()?)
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
    let (source, server) = (Rc::clone(source), server.to_string());
    Rc::new(move |state: &mut AppState, anchor: Rect| {
        let show_all = all_agents_opener(&state.overlays);
        let (attention, actions, source, server) = (
            Arc::clone(&attention),
            Rc::clone(&actions),
            Rc::clone(&source),
            server.clone(),
        );
        show_popover(&state.overlays, anchor, move |popover| {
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
                if let Some(show_all) = show_all.clone() {
                    all.close_then(move || show_all());
                }
            });
            scroll_view(body).shrink_wrap(true)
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

/// No app bar, FAB or card-switcher stage: the frame replaces all three.
pub(crate) fn workbench_page(
    inner: &NavigatorController<AppState>,
    nav: &Nav,
    rule: Responsive,
    prefs: WorkbenchPrefs,
    window: Option<WindowMetrics>,
) -> impl View<AppState> {
    let switcher = expect_servers_controller();
    if switcher.open.get_untracked() {
        switcher.close_stage();
    }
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
    // A reveal belongs to the mode it was asked in: leaving that mode takes it back.
    let revealed = ui.rail_revealed.get() && ui.revealed_in.get_untracked() == mode;
    if ui.rail_revealed.get_untracked() && !revealed {
        spawn_local(async move { ui.hide_revealed() });
    }
    let here = nav.route_observer().current();
    let empty_stage = here.as_ref().is_some_and(is_empty_stage);
    if !empty_stage && ui.empty_stage_folded.get_untracked() {
        spawn_local(async move { ui.empty_stage_folded.set(false) });
    }
    // The empty stage is no terminal to come back to.
    if mode == Some(StageMode::Session)
        && !empty_stage
        && let Some(here) = here
        && let Some(endpoint) = connected_endpoint()
    {
        let location = here.location_string();
        spawn_local(async move { ui.note_terminal(endpoint, location) });
    }
    let rails = [Orientation::Landscape, Orientation::Portrait].map(|orientation| {
        if immersive {
            RailState::Hidden
        } else {
            let remembered = effective_rail(prefs.rail, orientation, rule.band);
            let shown = shown_rail(rail_for_mode(remembered, mode), revealed);
            if empty_stage {
                empty_stage_rail(shown, rule.band, ui.empty_stage_folded.get())
            } else {
                shown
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
        let _ = host.expanded.try_set(rails[index] == RailState::Expanded);
    }
    let bars_shown = chrome.as_ref().is_some_and(|chrome| !chrome.immersive);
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
        let reveal = reveal_for(rails[index], rule.band);
        spawn_local(async move { ui.take_reveal(requests, reveal, mode) });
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
    let (server, latency_ms) = server_facts(&source);
    let env = StageEnv {
        nav,
        runner: &runner,
        colors: &colors,
        rail: rails[index],
        stage_width: metrics.map(|metrics| metrics.size.width),
        server: &server,
        latency_ms,
        inner,
        source: &source,
        waiting: waiting_count(
            &source,
            chrome.is_some() && rails[index] != RailState::Expanded,
        ),
        open_needs_you: needs_you_popover(nav, inner, &source, &server),
    };
    let bars = bars(&env, chrome.as_ref());
    // The monitor's and the map's own header is their top bar, so the cards seat below it as they
    // do below a band.
    let reserve = match mode_of(&nav.route_observer().path()) {
        Some(StageMode::Monitor) => STAGE_HEADER_HEIGHT,
        Some(StageMode::Map) => MAP_HEADER_HEIGHT,
        // The settings detail header is the top bar, under the scaffold's back row when one pane shows.
        Some(StageMode::Settings) => {
            let back = if rule.band == WidthBand::Collapsed {
                SETTINGS_BACK_ROW_HEIGHT
            } else {
                0.0
            };
            SETTINGS_HEADER_HEIGHT + back
        }
        _ => chrome
            .as_ref()
            .map_or(0.0, |chrome| band_reserve(chrome.read_only, chrome.link)),
    };
    let page = column::<AppState>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .child(bars.top)
        .flex(
            1,
            stack()
                .child(scaffold)
                .child(needs_you_host(nav, ui, reserve)),
        )
        .child(bars.bottom);
    let inspector = InspectorEnv {
        ui,
        source: Rc::clone(&source),
        actions: NavigatorActions::new(inner, source.sessions().controller),
    };
    // Closed while immersive: the signal follows, so leaving fullscreen does not bring it back.
    if immersive && ui.inspector_open.get_untracked() {
        spawn_local(async move { ui.inspector_open.set(false) });
    }
    let collapsed = rule.band == WidthBand::Collapsed;
    let docked = !immersive && !collapsed && ui.inspector_open.get();
    let sheet_form = !immersive && collapsed;
    // A tick later, as every write from this build: the map reads it in its own.
    if docked != ui.inspector_docked.get_untracked() {
        spawn_local(async move { ui.inspector_docked.set(docked) });
    }
    let stage = StageView {
        child: page,
        metrics,
        window_width: window.map(|window| window.size.width),
        leading_hidden: rails.map(|rail| strip_width(rail) == 0.0),
        fill: if chrome.is_some() && !immersive {
            colors.well
        } else if empty_stage {
            colors.void
        } else {
            colors.page
        },
    };
    let panel_source = Rc::clone(&source);
    let model = live_model(&source);
    let actions = live_actions(nav, inner, &source);
    let columns = safe_area(
        row()
            .child(animated_column(
                strip_view(nav),
                f64::from(STRIP_WIDTH),
                strip_width(rails[index]),
                true,
                &colors,
                &orientation,
            ))
            .child(animated_column(
                semantics(sidebar_column(model.as_ref(), &actions)).label(SIDEBAR_LABEL),
                SIDEBAR_WIDTH,
                sidebar_width(rails[index]),
                false,
                &colors,
                &orientation,
            ))
            .flex(1, dock(stage, &inspector, docked))
            .child(component(SourceLifetime(source, switcher, ui)))
            .child(back_host())
            .cross_axis(CrossAxisAlignment::Stretch),
    )
    .bottom(false)
    .right(false);
    // The overlay's own copy of the rail, mounted only while the rail is out of the layout.
    let panel = if overlay_ok {
        let rail_panel = row::<AppState>()
            .child(rail_column(
                strip_view(nav),
                f64::from(STRIP_WIDTH),
                true,
                &colors,
                &orientation,
            ))
            .child(rail_column(
                semantics(sidebar_column(model.as_ref(), &actions)).label(SIDEBAR_LABEL),
                SIDEBAR_WIDTH,
                false,
                &colors,
                &orientation,
            ))
            .cross_axis(CrossAxisAlignment::Stretch);
        // The rail's colour runs under the status bar; its content starts below it.
        let rail_panel =
            container(safe_area(rail_panel).bottom(false).right(false)).fill(colors.surface);
        if immersive {
            any(with_exit_row(rail_panel, &runner, &colors))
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
        handle: overlay_ok && (immersive || rule.band == WidthBand::Full),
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
        .child(inspector_host())
        .child(component(sync))
        .child(component(InspectorSync {
            env: inspector.clone(),
            sheet_form,
        }))
        .child(component(InspectorFeed {
            ui,
            source: Rc::clone(&panel_source),
        }))
        .child(component(StageHostSync {
            expanded: rails[index] == RailState::Expanded,
            ui,
        }))
}

/// Lends the monitor the frame's rail state and a way to ask for the sidebar while the frame is
/// mounted. Zero size.
struct StageHostSync {
    expanded: bool,
    ui: WorkbenchUi,
}

struct HostState {
    expanded: RwSignal<bool>,
    _registered: StageHostGuard,
}

impl Component for StageHostSync {
    type State = HostState;

    fn init(&self) -> HostState {
        let expanded = RwSignal::new(self.expanded);
        let ui = self.ui;
        let requests = ui.reveal_navigator_requests;
        // A task: the bump must not happen inside the build that reads it.
        let reveal = Rc::new(move || {
            spawn_local(async move { requests.set(requests.get_untracked() + 1) });
        });
        let hide = Rc::new(move || spawn_local(async move { ui.hide_revealed() }));
        HostState {
            expanded,
            _registered: register_stage_host(expanded, reveal, hide),
        }
    }

    fn build(&self, state: &mut HostState) -> impl View<HostState> {
        let (signal, wanted) = (state.expanded, self.expanded);
        if signal.get_untracked() != wanted {
            spawn_local(async move {
                let _ = signal.try_set(wanted);
            });
        }
        SizedBox::<HostState>(Some(0.0), Some(0.0))
    }
}

/// Every chord of the registry, global, so a focused widget that handles the key still wins.
/// Only this frame registers them: a phone, or the preference off, has none.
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
                let ui = runner.ui();
                if !ui.chord_fired.get_untracked() {
                    ui.chord_fired.set(true);
                }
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
        self.1.set_strip_mounted(false);
        if self.2.overlay_open.try_get_untracked() == Some(true) {
            self.2.overlay_open.set(false);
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
    /// `[landscape, portrait]`: no strip column stands at the top-leading corner.
    leading_hidden: [bool; 2],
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
    leading_hidden: [bool; 2],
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
            leading_hidden: self.leading_hidden,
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
        if prev.leading_hidden != self.leading_hidden {
            element.leading_hidden = self.leading_hidden;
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
            !self.leading_hidden[index],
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
    fn the_strip_shows_unless_the_rail_is_hidden() {
        assert_eq!(strip_width(RailState::Expanded), 56.0);
        assert_eq!(strip_width(RailState::Strip), 56.0);
        assert_eq!(strip_width(RailState::Hidden), 0.0);
    }

    #[test]
    fn the_sidebar_column_shows_only_when_expanded() {
        assert_eq!(sidebar_width(RailState::Expanded), 248.0);
        assert_eq!(sidebar_width(RailState::Strip), 0.0);
        assert_eq!(sidebar_width(RailState::Hidden), 0.0);
    }
}
