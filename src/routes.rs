//! The route table, its session guard, and the app-wide [`Nav`] handle. `/` lives on the outer
//! navigator; the bar-bearing routes are children of [`shell_route`], whose scaffold hosts an
//! inner navigator, so in-shell navigation never touches the outer stack.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use frust::{
    BackPolicy, Curve, Either, Get, GetUntracked, Location, NavigatorController, PageTransition,
    PushOptions, Resolution, ResolvedPage, Route, RouteObserver, RouteParams, Router, RwSignal,
    Set, SizedBox, Timing, TransitionSpec, View, shell_route,
};

use crate::AppState;
use crate::connection::ConnectionController;
use crate::features::connect::presentation::pages::{add_server_page, connect_page};
use crate::features::connect::presentation::widgets::getting_started::DOCS_URL;
use crate::features::monitor::presentation::pages::monitor_page;
use crate::features::servers::di::expect_servers_controller;
use crate::features::sessions::presentation::pages::{BodyInput, install_body_slot, sessions_page};
use crate::features::sessions::presentation::widgets::host_of;
use crate::features::settings::di::workbench_prefs;
use crate::features::settings::presentation::app_pages::app_settings_page_at;
use crate::features::settings::presentation::pages::settings_page_at;
use crate::features::settings::presentation::theme_credits_page::theme_credits_page;
use crate::features::settings::presentation::theme_page::theme_page_at;
use crate::features::settings::presentation::token_pages::tokens_page;
use crate::features::terminal::presentation::pages::terminal_page;

pub(crate) const CONNECT_LOCATION: &str = "/";
pub const SESSIONS_ROUTE: &str = "/sessions";
pub const TERMINAL_ROUTE: &str = "/terminal";
pub const SETTINGS_ROUTE: &str = "/settings";
pub const APP_SETTINGS_ROUTE: &str = "/settings/app";
pub const TOKENS_ROUTE: &str = "/settings/tokens";
pub const THEME_ROUTE: &str = "/settings/app/theme";
pub const THEME_CREDITS_ROUTE: &str = "/settings/app/theme-credits";
/// The workbench's settings sections: `/settings/app` and `/settings` carry the one the stage
/// shows, and a bare route opens that route's first section.
pub const SETTINGS_SECTION_QUERY_KEY: &str = "section";
/// The theme page's `dark` or `light` tab; without it the installed theme's brightness opens.
pub const THEME_BRIGHTNESS_QUERY_KEY: &str = "brightness";
pub const MONITOR_ROUTE: &str = "/monitor";
pub const MONITOR_CPU_ROUTE: &str = "/monitor/cpu";
pub const MONITOR_MEMORY_ROUTE: &str = "/monitor/memory";
pub const MONITOR_DISKS_ROUTE: &str = "/monitor/disks";
pub const MONITOR_NETWORK_ROUTE: &str = "/monitor/network";
pub const MONITOR_PROCESSES_ROUTE: &str = "/monitor/processes";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorView {
    Overview,
    Cpu,
    Memory,
    Disks,
    Network,
    Processes,
}

pub const fn monitor_location(view: MonitorView) -> &'static str {
    match view {
        MonitorView::Overview => MONITOR_ROUTE,
        MonitorView::Cpu => MONITOR_CPU_ROUTE,
        MonitorView::Memory => MONITOR_MEMORY_ROUTE,
        MonitorView::Disks => MONITOR_DISKS_ROUTE,
        MonitorView::Network => MONITOR_NETWORK_ROUTE,
        MonitorView::Processes => MONITOR_PROCESSES_ROUTE,
    }
}

/// `route` with the settings section `section` named; the keys are plain ASCII, so nothing is
/// encoded.
pub fn settings_section_location(route: &str, section: &str) -> String {
    format!("{route}?{SETTINGS_SECTION_QUERY_KEY}={section}")
}

/// The theme page opened on one brightness's themes.
pub fn theme_location(brightness: &str) -> String {
    format!("{THEME_ROUTE}?{THEME_BRIGHTNESS_QUERY_KEY}={brightness}")
}

/// The `/terminal` query keys, shared by the screens that push it and the one that reads it.
pub const TERMINAL_SESSION_QUERY_KEY: &str = "session";
/// The zero-based tab index a pane pill targets.
pub const TERMINAL_TAB_QUERY_KEY: &str = "tab";
pub const TERMINAL_PANE_QUERY_KEY: &str = "pane";
pub const TERMINAL_SPACE_QUERY_KEY: &str = "space";
/// `view=only` attaches as a watcher for that attach alone.
pub const TERMINAL_VIEW_QUERY_KEY: &str = "view";
pub const TERMINAL_VIEW_ONLY: &str = "only";

pub const CONNECT_MODE_QUERY_KEY: &str = "mode";
pub const CONNECT_MODE_ADD: &str = "add";
pub const CONNECT_SERVER_QUERY_KEY: &str = "server";
pub const ADD_SERVER_LOCATION: &str = "/?mode=add";

/// The terminal route with no session named: the workbench's stage before a tab is picked.
pub fn is_empty_stage(location: &Location) -> bool {
    location.path == TERMINAL_ROUTE && !location.query.contains_key(TERMINAL_SESSION_QUERY_KEY)
}

/// The endpoint is percent-encoded whole, so no character in it can end its value.
pub fn add_server_location(endpoint: Option<&str>) -> String {
    match endpoint {
        Some(endpoint) => format!(
            "{ADD_SERVER_LOCATION}&{CONNECT_SERVER_QUERY_KEY}={}",
            utf8_percent_encode(endpoint, NON_ALPHANUMERIC)
        ),
        None => ADD_SERVER_LOCATION.to_string(),
    }
}

fn is_add_mode(location: &Location) -> bool {
    location
        .query
        .get(CONNECT_MODE_QUERY_KEY)
        .is_some_and(|mode| mode == CONNECT_MODE_ADD)
}

pub(crate) fn home_page(overlays: NavigatorController<AppState>) -> impl View<AppState> {
    connect_page(overlays)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarTitle {
    ConnectedHost,
    /// The connected server's saved label, else its host.
    ServerLabel,
    Fixed(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarLeading {
    Brand,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarAction {
    Settings,
    TerminalMenu,
    NewToken,
    MonitorMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteMeta {
    pub title: BarTitle,
    pub leading: BarLeading,
    pub action: Option<BarAction>,
    /// Whether the session guard bounces this route while no server is connected.
    pub guarded: bool,
}

impl RouteMeta {
    pub fn resolve_title(&self, connection: &ConnectionController) -> String {
        match self.title {
            BarTitle::Fixed(title) => title.to_string(),
            BarTitle::ConnectedHost => connection
                .server_info
                .get()
                .map(|info| host_of(&info.endpoint).to_string())
                .unwrap_or_else(|| DISCONNECTED_TITLE.to_string()),
            BarTitle::ServerLabel => connection.server_info.get().map_or_else(
                || SERVER_SETTINGS_TITLE.to_string(),
                |info| {
                    expect_servers_controller()
                        .strip_faces()
                        .into_iter()
                        .find(|face| face.endpoint == info.endpoint)
                        .map_or_else(|| host_of(&info.endpoint).to_string(), |face| face.label)
                },
            ),
        }
    }
}

const DISCONNECTED_TITLE: &str = "muxrd";
const SERVER_SETTINGS_TITLE: &str = "server settings";

/// `None` for a bar-less route; the bar-bearing routes are exactly the shell's children.
pub fn route_meta(path: &str) -> Option<RouteMeta> {
    match path {
        SESSIONS_ROUTE => Some(RouteMeta {
            title: BarTitle::ConnectedHost,
            leading: BarLeading::Brand,
            action: Some(BarAction::Settings),
            guarded: true,
        }),
        TERMINAL_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("terminal"),
            leading: BarLeading::Back,
            action: Some(BarAction::TerminalMenu),
            guarded: true,
        }),
        SETTINGS_ROUTE => Some(RouteMeta {
            title: BarTitle::ServerLabel,
            leading: BarLeading::Back,
            action: None,
            guarded: true,
        }),
        APP_SETTINGS_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("app settings"),
            leading: BarLeading::Back,
            action: None,
            guarded: false,
        }),
        TOKENS_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("auth tokens"),
            leading: BarLeading::Back,
            action: Some(BarAction::NewToken),
            guarded: true,
        }),
        THEME_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("theme"),
            leading: BarLeading::Back,
            action: None,
            guarded: false,
        }),
        THEME_CREDITS_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("theme credits"),
            leading: BarLeading::Back,
            action: None,
            guarded: false,
        }),
        MONITOR_ROUTE => Some(RouteMeta {
            title: BarTitle::ConnectedHost,
            leading: BarLeading::Back,
            action: Some(BarAction::MonitorMenu),
            guarded: true,
        }),
        MONITOR_CPU_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("cpu"),
            leading: BarLeading::Back,
            action: None,
            guarded: true,
        }),
        MONITOR_MEMORY_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("memory"),
            leading: BarLeading::Back,
            action: None,
            guarded: true,
        }),
        MONITOR_DISKS_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("disks"),
            leading: BarLeading::Back,
            action: None,
            guarded: true,
        }),
        MONITOR_NETWORK_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("network"),
            leading: BarLeading::Back,
            action: None,
            guarded: true,
        }),
        MONITOR_PROCESSES_ROUTE => Some(RouteMeta {
            title: BarTitle::Fixed("processes"),
            leading: BarLeading::Back,
            action: None,
            guarded: true,
        }),
        _ => None,
    }
}

fn is_guarded(path: &str) -> bool {
    route_meta(path).is_some_and(|meta| meta.guarded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BarDirection {
    #[default]
    Forward,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BarState {
    pub meta: Option<RouteMeta>,
    pub direction: BarDirection,
    /// The terminal's fullscreen request, published through [`Nav::set_fullscreen`].
    pub fullscreen: bool,
}

pub const fn route_transition() -> TransitionSpec {
    TransitionSpec::glyph()
}

const STAGE_FADE: Duration = Duration::from_millis(120);

/// The workbench stage swaps in place, so a route change fades rather than slides.
pub const fn stage_transition() -> TransitionSpec {
    TransitionSpec::new(
        PageTransition::ReducedCrossfade,
        Timing::Duration(STAGE_FADE, Curve::Linear),
    )
}

#[derive(Clone, Copy)]
enum Verb {
    Push,
    Go,
}

/// Clones share one router. A screen resolves it with [`app_nav`] in `Component::init` and
/// keeps it in its `State`, never inside a press handler.
#[derive(Clone)]
pub struct Nav {
    router: Rc<Router<AppState>>,
    inner: NavigatorController<AppState>,
    routes: RouteObserver,
    /// Its own signal because a screen must clear it from a `Send + Sync` context.
    fullscreen: RwSignal<bool>,
    /// Kept resolved: re-resolving would re-run the guard and could hand the shell a Connect page.
    landing: Rc<RefCell<Option<ResolvedPage<AppState>>>>,
    /// Post-guard; the router's own record misses [`Self::place_shell`], which it does not apply.
    last_location: Rc<RefCell<Option<Location>>>,
    /// Honoured only while the outer generation matches, since the published stack lags a
    /// placement by one rebuild.
    pending_shell: Rc<Cell<Option<u64>>>,
    /// Read first by [`Self::shell_is_placed`], so re-entering the shell that frame places a fresh scaffold.
    pending_unwind: Rc<Cell<Option<u64>>>,
    queued_pop: Rc<Cell<Option<(bool, u64)>>>,
    /// What [`Self::switch_leaf`] queued on the inner navigator in the stack generation it saw, so a
    /// second switch in the same frame reads the stack the first one will leave.
    inner_shape: Rc<RefCell<Option<InnerShape>>>,
    /// Moves on every placement and every unwind, so two builds of the shell page agree on it
    /// only while the same shell stays placed.
    placements: Rc<Cell<u64>>,
    /// A connect placed the shell and its first build has yet to say whether it is the workbench,
    /// which nothing knows while Connect is still up.
    home_landing: Rc<Cell<bool>>,
}

/// The inner navigator's stack as far as [`Nav::switch_leaf`] needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InnerShape {
    generation: u64,
    depth: usize,
    /// The root page's path.
    root: Option<String>,
    /// The top page's location.
    top: Option<String>,
}

/// The only page a settle-time [`Nav::pop_marked`] may take off; plain `Send + Sync` data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageMark {
    outer: bool,
    generation: u64,
}

#[derive(Clone, Copy)]
pub struct BarFullscreen(RwSignal<bool>);

impl BarFullscreen {
    pub fn set(self, fullscreen: bool) {
        if self.0.get_untracked() != fullscreen {
            self.0.set(fullscreen);
        }
    }
}

impl Nav {
    /// The shell's inner navigator, whose depth the sessions poll pause measures.
    pub(crate) fn inner_navigator(&self) -> NavigatorController<AppState> {
        self.inner.clone()
    }

    /// Guarded; an in-shell push lands on the inner navigator and issues no outer op.
    pub fn push(&self, location: &str) {
        self.navigate(location, Verb::Push);
    }

    /// Replace semantics with no transition: no `go` may animate a page already on screen.
    pub fn go(&self, location: &str) {
        self.navigate(location, Verb::Go);
    }

    /// The workbench's mode switch: with a shell placed, the inner stack becomes `/sessions` plus
    /// exactly the page `location` names (nothing for `/sessions` itself), never a push over
    /// another leaf. Only the inner navigator is touched, so the workbench frame stays mounted.
    /// With no shell placed, or a location the shell does not host, this is [`Self::go`].
    pub fn switch_leaf(&self, location: &str) {
        if !self.shell_is_placed() || self.shell_is_covered() {
            self.go(location);
            return;
        }
        let Resolution::Matched {
            location: resolved,
            pages,
            ..
        } = self.router.resolve(location)
        else {
            self.go(location);
            return;
        };
        if pages.len() < 2 || resolved.path != Location::parse(location).path {
            self.go(location);
            return;
        }
        let shape = self.current_inner_shape();
        let wanted = resolved.location_string();
        let to_root = resolved.path == SESSIONS_ROUTE;
        let root_is_sessions = shape.root.as_deref() == Some(SESSIONS_ROUTE);
        let already_there = if to_root {
            shape.depth == 1
        } else {
            shape.depth == 2 && shape.top.as_deref() == Some(wanted.as_str())
        };
        if root_is_sessions && already_there {
            return;
        }
        let mut depth = shape.depth;
        *self.last_location.borrow_mut() = Some(resolved);
        if !root_is_sessions {
            // The shell was placed straight onto a leaf: the root becomes Sessions in place.
            for _ in 1..depth {
                self.pop_on(false);
            }
            depth = 1;
            self.replace_inner_root();
        }
        if to_root {
            for _ in 1..depth {
                self.pop_on(false);
            }
        } else if depth == 1 {
            self.router.push(location);
        } else {
            for _ in 2..depth {
                self.pop_on(false);
            }
            self.router.replace(location);
        }
        *self.inner_shape.borrow_mut() = Some(InnerShape {
            generation: self.inner.route_stack().generation(),
            depth: if to_root { 1 } else { 2 },
            root: Some(SESSIONS_ROUTE.to_string()),
            top: Some(if to_root {
                SESSIONS_ROUTE.to_string()
            } else {
                wanted
            }),
        });
    }

    /// Another settings section in place of the one on screen: a [`Self::switch_leaf`] under the
    /// workbench, else a replace of the top page, which keeps whatever lies below it and needs no
    /// connection.
    pub fn switch_section(&self, location: &str) {
        if crate::workbench::shell::WorkbenchUi::ensure().workbench_mounted() {
            self.switch_leaf(location);
            return;
        }
        if !self.shell_is_placed() || self.shell_is_covered() {
            self.go(location);
            return;
        }
        if let Resolution::Matched {
            location: resolved,
            pages,
            ..
        } = self.router.resolve(location)
        {
            *self.last_location.borrow_mut() = Some(resolved);
            if self.inner.depth() <= 1
                && let Some(leaf) = pages.into_iter().next_back()
            {
                *self.landing.borrow_mut() = Some(leaf);
            }
        }
        self.router.replace(location);
    }

    /// A pick of a terminal target. In the workbench (frame mounted, shell not covered) it replaces the
    /// stage leaf whatever the top was, so the inner stack stays `/sessions` plus one terminal and
    /// a fold never exposes hidden terminal pages; anywhere else, the phone included, it is a
    /// [`Self::push`].
    pub fn open_terminal(&self, location: &str) {
        if self.shell_is_placed()
            && !self.shell_is_covered()
            && crate::workbench::shell::WorkbenchUi::ensure().workbench_mounted()
        {
            self.switch_leaf(location);
        } else {
            self.push(location);
        }
    }

    /// Replaces the inner root page with Sessions and keeps the landing record in step, so a
    /// mount of the navigator that re-reads it builds the same root.
    fn replace_inner_root(&self) {
        if let Resolution::Matched { pages, .. } = self.router.resolve(SESSIONS_ROUTE)
            && let Some(sessions) = pages.into_iter().next_back()
        {
            *self.landing.borrow_mut() = Some(sessions);
        }
        self.router.replace(SESSIONS_ROUTE);
    }

    fn current_inner_shape(&self) -> InnerShape {
        let stack = self.inner.route_stack();
        if let Some(shape) = self.inner_shape.borrow().as_ref()
            && shape.generation == stack.generation()
        {
            return shape.clone();
        }
        let path_of = |entry: Option<&Option<Location>>| {
            entry.and_then(Option::as_ref).map(|l| l.path.clone())
        };
        InnerShape {
            generation: stack.generation(),
            depth: stack.depth(),
            root: path_of(stack.entries().first()),
            top: stack
                .entries()
                .last()
                .and_then(Option::as_ref)
                .map(Location::location_string),
        }
    }

    /// What sits above the inner root, bottom to top, as locations a push re-resolves: the
    /// pages a new mount of the inner navigator must be given back after the shell page swaps
    /// its arrangement, since a fresh navigator starts on its root alone.
    pub(crate) fn inner_pages_above_root(&self) -> Vec<String> {
        let shape_stack = self.inner.route_stack();
        shape_stack
            .entries()
            .iter()
            .skip(1)
            .map_while(|entry| entry.as_ref().map(Location::location_string))
            .collect()
    }

    /// Queues `pages` (from [`Self::inner_pages_above_root`]) onto the inner navigator, which a
    /// mount drains in order. Inner pushes only: the outer stack is not touched. The empty stage
    /// is the workbench's alone, so a fold to the phone leaves it out.
    pub(crate) fn restore_inner_pages(&self, pages: &[String]) {
        let on_stage = crate::workbench::shell::WorkbenchUi::ensure().workbench_mounted();
        for location in pages {
            if !on_stage && is_empty_stage(&Location::parse(location)) {
                continue;
            }
            self.push(location);
        }
    }

    /// A chain's page count says whether it crosses the shell boundary; a bounce never pushes.
    fn navigate(&self, location: &str, verb: Verb) {
        let mut chain = None;
        let mut bounced = false;
        let mut adding = false;
        if let Resolution::Matched {
            location: resolved,
            pages,
            ..
        } = self.router.resolve(location)
        {
            bounced = resolved.path != Location::parse(location).path;
            adding = !bounced && is_add_mode(&resolved);
            *self.last_location.borrow_mut() = Some(resolved);
            chain = Some(pages);
        }
        let Some(pages) = chain else {
            self.apply(location, verb);
            return;
        };
        let placed = self.shell_is_placed();
        if pages.len() > 1 {
            if !placed {
                self.place_shell(pages, verb);
                return;
            }
        } else if adding && matches!(verb, Verb::Push) {
            self.cover(pages);
            return;
        } else if placed {
            self.unwind_shell();
            return;
        } else if bounced {
            // `/` is the outer root, so a push would stack a second Connect.
            return;
        }
        self.apply(location, verb);
    }

    fn apply(&self, location: &str, verb: Verb) {
        match verb {
            Verb::Push => self.router.push(location),
            Verb::Go => self.router.go(location),
        }
    }

    /// The leaf becomes the inner navigator's root, so a back press at the landing route falls
    /// through to the outer navigator; the page below stays for the shell's closing pop. An
    /// unguarded landing has no connection to confirm leaving, so its back press just pops.
    fn place_shell(&self, pages: Vec<ResolvedPage<AppState>>, verb: Verb) {
        let controller = self.router.controller();
        let mut pages = pages.into_iter();
        let Some(shell) = pages.next() else {
            return;
        };
        *self.landing.borrow_mut() = pages.next_back();
        let route = shell.location().clone();
        let transition = match verb {
            Verb::Push => route_transition(),
            Verb::Go => TransitionSpec::NONE,
        };
        let mut options = PushOptions::opaque().transition(transition);
        if is_guarded(&route.path) {
            options = options
                .back(BackPolicy::DismissAnimated)
                .dismiss_signal(publish_sessions_back_signal());
        }
        controller.push_with_options(move || shell.build(), options.route(route));
        self.pending_shell.set(Some(controller.route_generation()));
        self.pending_unwind.set(None);
        self.placements.set(self.placements.get() + 1);
    }

    /// Identifies the shell placement now mounted; a new one follows each unwind and placement.
    pub(crate) fn placement(&self) -> u64 {
        self.placements.get()
    }

    /// Over a placed shell it must not unwind; carries the slide a router push has no seam for.
    fn cover(&self, pages: Vec<ResolvedPage<AppState>>) {
        let Some(leaf) = pages.into_iter().next_back() else {
            return;
        };
        let route = leaf.location().clone();
        self.router.controller().push_with_options(
            move || leaf.build(),
            PushOptions::opaque()
                .transition(route_transition())
                .route(route),
        );
    }

    fn shell_is_covered(&self) -> bool {
        let stack = self.router.controller().route_stack();
        let entries = stack.entries();
        let top_outside_shell = matches!(
            entries.last(),
            Some(Some(location)) if route_meta(&location.path).is_none()
        );
        top_outside_shell
            && entries
                .iter()
                .flatten()
                .any(|location| route_meta(&location.path).is_some())
    }

    /// A `go` to Connect drops the shell and anything covering it in one op; Connect pushed over
    /// it would keep the authenticated subtree reachable. The removal is still recorded so a
    /// same-frame re-entry places a fresh shell.
    fn unwind_shell(&self) {
        self.router.go(CONNECT_LOCATION);
        let generation = self.router.controller().route_generation();
        self.pending_shell.set(None);
        self.pending_unwind.set(Some(generation));
        self.queued_pop.set(Some((true, generation)));
        self.placements.set(self.placements.get() + 1);
    }

    pub(crate) fn landing_route(&self) -> Option<Location> {
        self.landing
            .borrow()
            .as_ref()
            .map(|page| page.location().clone())
    }

    /// A shell placed with no leaf opens on an empty box rather than panicking.
    pub(crate) fn landing_page(&self) -> impl View<AppState> + use<> {
        match self.landing.borrow().as_ref() {
            Some(page) => Either::Left(page.build()),
            None => Either::Right(SizedBox::<AppState>(Some(0.0), Some(0.0))),
        }
    }

    /// Checks the queued removal first, then the published stack, then the queued placement.
    fn shell_is_placed(&self) -> bool {
        let stack = self.router.controller().route_stack();
        if self.pending_unwind.get() == Some(stack.generation()) {
            return false;
        }
        let committed = stack
            .entries()
            .iter()
            .flatten()
            .any(|location| route_meta(&location.path).is_some());
        committed || self.pending_shell.get() == Some(stack.generation())
    }

    /// Mirrors frust's innermost-first back arbitration so `‹` and Android back agree; a page
    /// covering the shell silences the inner navigator. `can_pop` is a rebuild old.
    pub fn pop(&self) {
        let outer = self.shell_is_covered() || !self.inner.can_pop();
        self.pop_on(outer);
    }

    fn pop_on(&self, outer: bool) {
        let controller = if outer {
            self.router.controller()
        } else {
            &self.inner
        };
        self.queued_pop
            .set(Some((outer, controller.route_generation())));
        controller.pop();
    }

    fn in_sessions_shell(&self) -> bool {
        self.shell_is_placed()
            && self
                .landing_route()
                .is_some_and(|route| route.path == SESSIONS_ROUTE)
    }

    /// A settled connect or switch: a Sessions shell returns to its root, whatever lies above it,
    /// or to the empty stage while the workbench is up; any other shell is replaced by one placed
    /// as a connect places it, so Back on Sessions asks to disconnect. Only the Sessions-shell
    /// return honours a dead `mark`: anywhere else the user backed away from a connection that is
    /// live regardless, so it lands anyway.
    pub fn land_on_sessions(&self, mark: &PageMark) {
        let live = self.mark_is_live(mark);
        if self.in_sessions_shell() && !self.shell_is_covered() {
            if live && crate::workbench::shell::WorkbenchUi::ensure().workbench_mounted() {
                self.switch_leaf(TERMINAL_ROUTE);
            } else if live {
                for _ in 1..self.inner.depth() {
                    self.pop_on(false);
                }
            }
        } else if self.shell_is_placed() {
            self.place_sessions();
        } else if !live {
            self.push_home();
        }
    }

    /// A Home-mode connect settled from Connect, by a token or an unlock: Sessions over no shell,
    /// and a replacement Sessions shell over one Connect's gear placed while the dial was in
    /// flight. The workbench opens its empty stage over it.
    pub fn land_home(&self) {
        if self.shell_is_placed() && !self.in_sessions_shell() {
            self.place_sessions();
        } else {
            self.push_home();
        }
    }

    fn place_sessions(&self) {
        self.go(CONNECT_LOCATION);
        self.push_home();
    }

    fn push_home(&self) {
        self.push(SESSIONS_ROUTE);
        self.home_landing.set(self.shell_is_placed());
    }

    /// Asked by every shell build: the first after a connect opens the empty stage over Sessions on
    /// the workbench and leaves Sessions showing elsewhere. The page goes to the inner navigator
    /// directly, since the router does not see the shell until its placement is published.
    pub(crate) fn settle_home_landing(&self, workbench: bool) {
        if !self.home_landing.replace(false) || !workbench {
            return;
        }
        let Resolution::Matched {
            location, pages, ..
        } = self.router.resolve(TERMINAL_ROUTE)
        else {
            return;
        };
        let Some(leaf) = pages.into_iter().next_back() else {
            return;
        };
        if location.path != TERMINAL_ROUTE {
            return;
        }
        *self.last_location.borrow_mut() = Some(location.clone());
        // No transition: the map underneath never shows.
        self.inner.push_with_options(
            move || leaf.build(),
            PushOptions::opaque()
                .transition(TransitionSpec::NONE)
                .route(location),
        );
    }

    /// An add page's settled connect takes only itself off over a Sessions shell (or none) and
    /// lands on Sessions over any other shell.
    pub fn land_added(&self, mark: &PageMark) {
        if self.shell_is_placed() && !self.in_sessions_shell() {
            self.land_on_sessions(mark);
        } else {
            self.pop_marked(mark);
        }
    }

    pub fn mark_top(&self) -> PageMark {
        let outer = self.shell_is_covered() || !self.shell_is_placed();
        let generation = if outer {
            self.router.controller().route_generation()
        } else {
            self.inner.route_generation()
        };
        PageMark { outer, generation }
    }

    /// Skipped once that stack has published a change or a pop of it is queued this frame: a late
    /// settle must not pop the page now on top.
    pub fn pop_marked(&self, mark: &PageMark) {
        if self.mark_is_live(mark) {
            self.pop_on(mark.outer);
        }
    }

    fn mark_is_live(&self, mark: &PageMark) -> bool {
        let generation = if mark.outer {
            self.router.controller().route_generation()
        } else {
            self.inner.route_generation()
        };
        generation == mark.generation && self.queued_pop.get() != Some((mark.outer, generation))
    }

    /// Read tracked, so a navigation or fullscreen request wakes the rebuild that retitles the bar.
    pub fn bar(&self) -> BarState {
        BarState {
            meta: route_meta(&self.routes.path()),
            direction: if self.routes.is_back() {
                BarDirection::Back
            } else {
                BarDirection::Forward
            },
            fullscreen: self.fullscreen.get(),
        }
    }

    /// Read tracked, so a navigation shows or drops the switcher FAB and the phone's server title.
    pub fn on_sessions(&self) -> bool {
        self.routes.path() == SESSIONS_ROUTE
    }

    pub(crate) fn route_observer(&self) -> RouteObserver {
        self.routes
    }

    /// Read it only in a screen's `Component::init`: a page is built during the navigation that
    /// resolved it, so a later read answers for another navigation.
    pub fn param(&self, key: &str) -> Option<String> {
        self.last_location
            .borrow()
            .as_ref()
            .and_then(|location| location.query.get(key).cloned())
    }

    pub fn fullscreen(&self) -> BarFullscreen {
        BarFullscreen(self.fullscreen)
    }

    /// Idempotent: re-setting the current value wakes nothing.
    pub fn set_fullscreen(&self, fullscreen: bool) {
        self.fullscreen().set(fullscreen);
    }

    pub fn resolve(&self, location: &str) -> Resolution<AppState> {
        self.router.resolve(location)
    }

    /// The outer navigator's publish counter: it moves with every op that changes its stack.
    #[doc(hidden)]
    pub fn outer_generation_for_tests(&self) -> u64 {
        self.router.controller().route_generation()
    }

    /// The inner navigator's published stack as location strings, bottom to top.
    #[doc(hidden)]
    pub fn inner_stack_for_tests(&self) -> Vec<String> {
        self.inner
            .route_stack()
            .entries()
            .iter()
            .map(|entry| {
                entry
                    .as_ref()
                    .map(Location::location_string)
                    .unwrap_or_default()
            })
            .collect()
    }
}

thread_local! {
    static APP_NAV: RefCell<Option<Nav>> = const { RefCell::new(None) };

    /// Seeded with a cell nobody bumps, so a screen mounted outside [`Nav::push`] still resolves one.
    static SESSIONS_BACK: RefCell<Rc<Cell<u64>>> = RefCell::new(Rc::new(Cell::new(0)));
}

/// A fresh cell per placement, so a new mount cannot inherit a bump aimed at the page it replaced.
fn publish_sessions_back_signal() -> Rc<Cell<u64>> {
    let signal = Rc::new(Cell::new(0));
    SESSIONS_BACK.with(|cell| *cell.borrow_mut() = Rc::clone(&signal));
    signal
}

/// The navigator bumps it on a back press instead of popping; Sessions turns that into its
/// disconnect confirmation. Read only in `Component::init`; never panics, unlike [`app_nav`].
pub fn sessions_back_signal() -> Rc<Cell<u64>> {
    SESSIONS_BACK.with(|cell| Rc::clone(&cell.borrow()))
}

/// `controller` is the outer navigator and `overlays` the root overlay host's; the inner one is
/// minted here. Called once from `MuxrApp::init`, and by headless tests right after it.
pub fn install_app_router(
    controller: &NavigatorController<AppState>,
    overlays: &NavigatorController<AppState>,
    connection: Arc<ConnectionController>,
) -> Rc<Router<AppState>> {
    // The table precedes the router, so the shell page resolves [`app_nav`] at build time.
    let inner = NavigatorController::new();
    let routes = build_routes(&inner, overlays, Arc::clone(&connection));
    let router = Rc::new(
        Router::with_controller(controller, routes).redirect(session_guard_with(connection)),
    );
    APP_NAV.with(|cell| {
        *cell.borrow_mut() = Some(Nav {
            router: Rc::clone(&router),
            inner,
            routes: RouteObserver::new(),
            fullscreen: RwSignal::new(false),
            landing: Rc::new(RefCell::new(None)),
            last_location: Rc::new(RefCell::new(None)),
            pending_shell: Rc::new(Cell::new(None)),
            pending_unwind: Rc::new(Cell::new(None)),
            queued_pop: Rc::new(Cell::new(None)),
            inner_shape: Rc::new(RefCell::new(None)),
            placements: Rc::new(Cell::new(0)),
            home_landing: Rc::new(Cell::new(false)),
        });
    });
    router
}

/// Panics if [`install_app_router`] has not run on this thread.
pub fn app_nav() -> Nav {
    APP_NAV.with(|cell| cell.borrow().clone()).expect(
        "app_nav: routes::install_app_router must run first (MuxrApp::init calls it; a test \
         driving its own NavigatorController calls it right after)",
    )
}

/// Bounces an unauthenticated navigation into a guarded shell route back to `/`; the flag comes
/// from [`route_meta`], so a new shell route states its guarding on arrival. Reads the captured
/// controller, never context, so it is safe from an owner-less press handler. Runs at navigation
/// time only.
pub(crate) fn session_guard_with(
    connection: Arc<ConnectionController>,
) -> impl Fn(&Location) -> Option<String> + 'static {
    move |loc: &Location| {
        if is_guarded(&loc.path) && !connection.connected.get_untracked() {
            Some(CONNECT_LOCATION.to_string())
        } else {
            None
        }
    }
}

/// The documentation site, at the address the connect page's guide links.
pub fn open_docs() {
    crate::links::open_external(DOCS_URL);
}

/// Goes to the map: the stage's own switch to the sessions page, as the Map mode does.
pub fn open_map() {
    app_nav().switch_leaf(SESSIONS_ROUTE);
}

/// With the workbench on, the sessions page shows the map in place of its master-detail.
fn install_map_body() {
    install_body_slot(Rc::new(|input: &BodyInput| {
        if !(input.rule.is_tablet() && workbench_prefs().enabled) {
            return None;
        }
        let actions = input.actions.clone();
        let env = crate::workbench::map::view::MapEnv {
            sessions: Arc::clone(&actions.controller),
            connection: Arc::clone(&input.connection),
            overlays: actions.overlays.clone(),
            open_tab: {
                let actions = actions.clone();
                Rc::new(move |id: &str, tab| actions.attach_tab(id, tab))
            },
            attach: {
                let actions = actions.clone();
                Rc::new(move |id: &str| actions.attach(id))
            },
            rename: {
                let actions = actions.clone();
                Rc::new(move |id: &str| actions.open_rename_dialog(id))
            },
            kill: {
                let actions = actions.clone();
                Rc::new(move |id: &str| actions.open_kill_dialog(id))
            },
            new_session: Rc::new(move || actions.open_new_session_dialog()),
        };
        Some(crate::workbench::map::view::map_body(env))
    }));
}

/// `/` is declared first: the pathless shell matches the empty segment list too, and the first
/// match wins.
pub(crate) fn build_routes(
    inner: &NavigatorController<AppState>,
    overlays: &NavigatorController<AppState>,
    connection: Arc<ConnectionController>,
) -> Vec<Route<AppState>> {
    install_map_body();
    vec![
        Route::new(CONNECT_LOCATION, {
            let overlays = overlays.clone();
            move |params: &RouteParams| {
                if params
                    .get(CONNECT_MODE_QUERY_KEY)
                    .is_some_and(|mode| mode == CONNECT_MODE_ADD)
                {
                    let prefill = params.get(CONNECT_SERVER_QUERY_KEY).cloned();
                    Either::Right(add_server_page(overlays.clone(), prefill))
                } else {
                    Either::Left(home_page(overlays.clone()))
                }
            }
        }),
        shell_route(
            inner,
            {
                let inner = inner.clone();
                let overlays = overlays.clone();
                move |_params: &RouteParams| {
                    crate::shell::shell_page(&inner, &overlays, &connection)
                }
            },
            vec![
                Route::new(SESSIONS_ROUTE, {
                    let inner = inner.clone();
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| sessions_page(inner.clone(), overlays.clone())
                }),
                Route::new(TERMINAL_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| terminal_page(overlays.clone())
                }),
                Route::new(SETTINGS_ROUTE, {
                    let overlays = overlays.clone();
                    move |params: &RouteParams| {
                        settings_page_at(
                            overlays.clone(),
                            params.get(SETTINGS_SECTION_QUERY_KEY).cloned(),
                        )
                    }
                }),
                Route::new(APP_SETTINGS_ROUTE, {
                    let overlays = overlays.clone();
                    move |params: &RouteParams| {
                        app_settings_page_at(
                            overlays.clone(),
                            params.get(SETTINGS_SECTION_QUERY_KEY).cloned(),
                        )
                    }
                }),
                Route::new(TOKENS_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| tokens_page(overlays.clone())
                }),
                Route::new(THEME_ROUTE, {
                    let overlays = overlays.clone();
                    move |params: &RouteParams| {
                        theme_page_at(
                            overlays.clone(),
                            params.get(THEME_BRIGHTNESS_QUERY_KEY).cloned(),
                        )
                    }
                }),
                Route::new(THEME_CREDITS_ROUTE, |_params: &RouteParams| {
                    theme_credits_page()
                }),
                Route::new(MONITOR_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| {
                        monitor_page(MonitorView::Overview, overlays.clone())
                    }
                }),
                Route::new(MONITOR_CPU_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| monitor_page(MonitorView::Cpu, overlays.clone())
                }),
                Route::new(MONITOR_MEMORY_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| monitor_page(MonitorView::Memory, overlays.clone())
                }),
                Route::new(MONITOR_DISKS_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| monitor_page(MonitorView::Disks, overlays.clone())
                }),
                Route::new(MONITOR_NETWORK_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| {
                        monitor_page(MonitorView::Network, overlays.clone())
                    }
                }),
                Route::new(MONITOR_PROCESSES_ROUTE, {
                    let overlays = overlays.clone();
                    move |_params: &RouteParams| {
                        monitor_page(MonitorView::Processes, overlays.clone())
                    }
                }),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{ConnectTarget, TrustMode};

    fn target() -> ConnectTarget {
        ConnectTarget {
            host: "mock.example".to_string(),
            port: 7777,
            trust_mode: TrustMode::System,
            label: "Mock rig".to_string(),
            offer_credential: false,
            token: zeroize::Zeroizing::new(String::new()),
            remember: false,
            fingerprint: None,
        }
    }

    fn table_router() -> Router<AppState> {
        let inner = NavigatorController::new();
        let overlays = NavigatorController::new();
        Router::with_controller(
            &NavigatorController::new(),
            build_routes(
                &inner,
                &overlays,
                Arc::new(ConnectionController::detached()),
            ),
        )
    }

    /// Runs with no reactive owner on the stack, the state a desktop press handler runs in.
    #[test]
    fn the_guard_answers_with_no_reactive_owner_on_the_stack() {
        let connection = Arc::new(ConnectionController::detached());
        let guard = session_guard_with(Arc::clone(&connection));

        assert_eq!(
            guard(&Location::parse("/sessions")),
            Some(CONNECT_LOCATION.to_string()),
            "an unauthenticated /sessions bounces to Connect"
        );
        assert_eq!(
            guard(&Location::parse("/terminal?session=s-1")),
            Some(CONNECT_LOCATION.to_string()),
            "…and so does /terminal, query param and all"
        );
        assert_eq!(guard(&Location::parse("/")), None, "/ is never guarded");

        connection.connect(target());

        assert_eq!(
            guard(&Location::parse("/sessions")),
            None,
            "a connected push is not redirected"
        );
        assert_eq!(guard(&Location::parse("/terminal")), None);
    }

    #[test]
    fn the_guarded_set_is_the_shells_subtree_less_app_settings() {
        let connection = Arc::new(ConnectionController::detached());
        let guard = session_guard_with(Arc::clone(&connection));

        for path in [
            SESSIONS_ROUTE,
            TERMINAL_ROUTE,
            SETTINGS_ROUTE,
            TOKENS_ROUTE,
            MONITOR_ROUTE,
            MONITOR_CPU_ROUTE,
            MONITOR_MEMORY_ROUTE,
            MONITOR_DISKS_ROUTE,
            MONITOR_NETWORK_ROUTE,
            MONITOR_PROCESSES_ROUTE,
        ] {
            assert!(route_meta(path).is_some(), "{path} is in the shell");
            assert_eq!(
                guard(&Location::parse(path)),
                Some(CONNECT_LOCATION.to_string()),
                "{path} bounces while unauthenticated"
            );
        }
        assert!(route_meta(APP_SETTINGS_ROUTE).is_some(), "in the shell");
        assert_eq!(
            guard(&Location::parse(APP_SETTINGS_ROUTE)),
            None,
            "app settings opens with no server"
        );
        assert_eq!(route_meta(CONNECT_LOCATION), None);
        assert_eq!(guard(&Location::parse(CONNECT_LOCATION)), None);

        connection.connect(target());

        for path in [
            SESSIONS_ROUTE,
            TERMINAL_ROUTE,
            SETTINGS_ROUTE,
            TOKENS_ROUTE,
            MONITOR_ROUTE,
            MONITOR_CPU_ROUTE,
            MONITOR_MEMORY_ROUTE,
            MONITOR_DISKS_ROUTE,
            MONITOR_NETWORK_ROUTE,
            MONITOR_PROCESSES_ROUTE,
        ] {
            assert_eq!(
                guard(&Location::parse(path)),
                None,
                "{path} resolves normally once connected"
            );
        }
    }

    #[test]
    fn every_bar_bearing_route_resolves_through_the_shell_page() {
        // A bar-bearing route resolves to the shell page plus its own; `/` stays one flat page.
        let router = table_router();
        assert_eq!(
            router.resolve(CONNECT_LOCATION).page_count(),
            1,
            "/ is outside the shell"
        );
        for path in [
            SESSIONS_ROUTE,
            TERMINAL_ROUTE,
            SETTINGS_ROUTE,
            APP_SETTINGS_ROUTE,
            TOKENS_ROUTE,
            MONITOR_ROUTE,
            MONITOR_CPU_ROUTE,
            MONITOR_MEMORY_ROUTE,
            MONITOR_DISKS_ROUTE,
            MONITOR_NETWORK_ROUTE,
            MONITOR_PROCESSES_ROUTE,
        ] {
            assert_eq!(
                router.resolve(path).page_count(),
                2,
                "{path} resolves through the shell page"
            );
        }
    }

    #[test]
    fn add_mode_is_a_flat_root_page_outside_the_guard() {
        // It must resolve flat, or a push would place a second scaffold instead of covering one.
        let router = table_router();
        assert_eq!(router.resolve(ADD_SERVER_LOCATION).page_count(), 1);
        assert!(is_add_mode(&Location::parse(ADD_SERVER_LOCATION)));
        assert!(!is_add_mode(&Location::parse(CONNECT_LOCATION)));
        let guard = session_guard_with(Arc::new(ConnectionController::detached()));
        assert_eq!(guard(&Location::parse(ADD_SERVER_LOCATION)), None);
    }

    #[test]
    fn a_hostile_prefill_round_trips_without_touching_the_query() {
        let hostile = "evil.example:1&mode=home&server=x%41=y#z?q [::1]";
        let raw = add_server_location(Some(hostile));
        let location = Location::parse(&raw);
        assert_eq!(location.path, CONNECT_LOCATION);
        assert!(is_add_mode(&location), "{raw}");
        assert_eq!(
            location
                .query
                .get(CONNECT_SERVER_QUERY_KEY)
                .map(String::as_str),
            Some(hostile),
            "{raw}"
        );
        assert_eq!(location.query.len(), 2, "no extra key leaked: {raw}");

        let params = table_router().resolve(&raw).params();
        assert_eq!(
            params.get(CONNECT_SERVER_QUERY_KEY).map(String::as_str),
            Some(hostile),
            "the route builder reads it decoded"
        );
        assert_eq!(add_server_location(None), ADD_SERVER_LOCATION);
    }

    #[test]
    fn the_shell_swallows_no_path_of_its_own() {
        let router = table_router();
        assert!(
            router.resolve("/nope").page_count() == 0,
            "unmatched errors"
        );
    }

    #[test]
    fn connect_is_the_only_route_without_a_bar() {
        assert_eq!(route_meta("/"), None, "Connect is full-bleed, no bar");
        for path in [
            SESSIONS_ROUTE,
            TERMINAL_ROUTE,
            SETTINGS_ROUTE,
            APP_SETTINGS_ROUTE,
            TOKENS_ROUTE,
            MONITOR_ROUTE,
            MONITOR_CPU_ROUTE,
            MONITOR_MEMORY_ROUTE,
            MONITOR_DISKS_ROUTE,
            MONITOR_NETWORK_ROUTE,
            MONITOR_PROCESSES_ROUTE,
        ] {
            assert!(route_meta(path).is_some(), "{path} carries a bar");
        }
    }

    #[test]
    fn only_the_shells_landing_route_wears_the_brand() {
        assert_eq!(
            route_meta(SESSIONS_ROUTE).map(|m| m.leading),
            Some(BarLeading::Brand)
        );
        assert_eq!(
            route_meta(TERMINAL_ROUTE).map(|m| m.leading),
            Some(BarLeading::Back)
        );
        assert_eq!(
            route_meta(SETTINGS_ROUTE).map(|m| m.leading),
            Some(BarLeading::Back)
        );
        assert_eq!(
            route_meta(APP_SETTINGS_ROUTE).map(|m| m.leading),
            Some(BarLeading::Back)
        );
    }

    #[test]
    fn app_settings_is_titled_and_carries_no_bar_action() {
        let meta = route_meta(APP_SETTINGS_ROUTE).expect("a shell route");
        assert_eq!(meta.title, BarTitle::Fixed("app settings"));
        assert_eq!(meta.action, None);
        assert!(!meta.guarded);
    }

    #[test]
    fn the_tokens_page_is_titled_backed_guarded_and_carries_the_new_token_action() {
        let meta = route_meta(TOKENS_ROUTE).expect("a shell route");
        assert_eq!(meta.title, BarTitle::Fixed("auth tokens"));
        assert_eq!(meta.leading, BarLeading::Back);
        assert_eq!(meta.action, Some(BarAction::NewToken));
        assert!(meta.guarded);
    }

    #[test]
    fn the_monitor_routes_are_guarded_backed_and_only_the_overview_carries_the_menu() {
        let overview = route_meta(MONITOR_ROUTE).expect("a shell route");
        assert_eq!(overview.title, BarTitle::ConnectedHost);
        assert_eq!(overview.action, Some(BarAction::MonitorMenu));
        for (view, title) in [
            (MonitorView::Cpu, "cpu"),
            (MonitorView::Memory, "memory"),
            (MonitorView::Disks, "disks"),
            (MonitorView::Network, "network"),
            (MonitorView::Processes, "processes"),
        ] {
            let meta = route_meta(monitor_location(view)).expect("a shell route");
            assert_eq!(meta.title, BarTitle::Fixed(title));
            assert_eq!(meta.action, None);
            assert_eq!(meta.leading, BarLeading::Back);
            assert!(meta.guarded);
        }
        assert_eq!(overview.leading, BarLeading::Back);
        assert!(overview.guarded);
    }

    #[test]
    fn the_gear_lives_on_sessions_and_the_kebab_on_the_terminal() {
        assert_eq!(
            route_meta(SESSIONS_ROUTE).and_then(|m| m.action),
            Some(BarAction::Settings)
        );
        assert_eq!(
            route_meta(TERMINAL_ROUTE).and_then(|m| m.action),
            Some(BarAction::TerminalMenu)
        );
        assert_eq!(route_meta(SETTINGS_ROUTE).and_then(|m| m.action), None);
    }

    #[test]
    fn every_in_shell_push_carries_the_theme_timed_glyph_slide() {
        let spec = route_transition();
        assert_eq!(spec.preset, frust::PageTransition::Glyph);
        assert_eq!(spec.timing, frust::Timing::ThemeDefault);
        assert!(spec.is_animated());
        assert_eq!(spec, TransitionSpec::glyph());
    }

    #[test]
    fn the_workbench_stage_cross_fades_on_a_short_linear_clock() {
        let spec = stage_transition();
        assert_eq!(spec.preset, PageTransition::ReducedCrossfade);
        assert_eq!(spec.timing, Timing::Duration(STAGE_FADE, Curve::Linear));
        assert!(spec.is_animated());
    }

    #[test]
    fn the_default_bar_state_is_visible_and_unclaimed() {
        assert!(!BarState::default().fullscreen);
        assert_eq!(BarState::default().meta, None);
        assert_eq!(BarState::default().direction, BarDirection::Forward);
    }

    #[test]
    fn each_shell_placement_publishes_a_fresh_dismiss_cell_at_generation_zero() {
        // A mount that inherited the departed page's counter would read a stale bump as a back press.
        let first = publish_sessions_back_signal();
        assert!(
            Rc::ptr_eq(&first, &sessions_back_signal()),
            "the placement publishes the very cell it carries"
        );

        first.set(4); // a back press or four against the page it belongs to.

        let second = publish_sessions_back_signal();
        assert_eq!(second.get(), 0, "the next mount starts unbumped");
        assert!(
            !Rc::ptr_eq(&first, &second),
            "…on its own cell, not the departed page's"
        );
        assert_eq!(first.get(), 4, "…which is left exactly as it was");
        assert!(Rc::ptr_eq(&second, &sessions_back_signal()));
    }

    #[test]
    fn the_seed_cell_is_inert_rather_than_absent() {
        let seed = sessions_back_signal();
        assert!(
            Rc::ptr_eq(&seed, &sessions_back_signal()),
            "stable per thread"
        );
    }
}
