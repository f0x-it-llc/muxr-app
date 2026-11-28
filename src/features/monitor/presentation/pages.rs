//! The `/monitor`, `/monitor/cpu` and `/monitor/processes` screens: one scaffold per route over a
//! per-mount [`MonitorController`], with the Pro guard, the host strip and the full-page states.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use clean_signals_frust::use_controller;
use frust::{
    Align, Alignment, AnyView, Axis, Component, CrossAxisAlignment, EdgeInsets, Either, FlexView,
    Get, NavigatorController, Padding, RwSignal, Set, SizedBox, View, WindowMetrics, any,
    component, container, flexible, inflexible, on_cleanup, safe_area, scroll_view, spawn_local,
    use_context,
};

use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller};
use crate::failure::AppFailure;
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::monitor::di::new_monitor_controller;
use crate::features::monitor::presentation::controllers::{Link, MonitorController};
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::UpgradeContext;
use crate::features::pro::presentation::controller::ProController;
use crate::features::pro::presentation::widgets::upgrade_sheet::show_upgrade_sheet_for;
use crate::features::sessions::presentation::widgets::host_of;
use crate::responsive::Responsive;
use crate::routes::{MONITOR_ROUTE, MonitorView, Nav, app_nav};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::show_sheet;

use super::widgets::{
    HostStrip, deciding_state, dimmed, disabled_state, host_strip, menu_body, offline_state,
    placeholder, unsupported_state,
};

pub const OVERVIEW_PLACEHOLDER: &str = "overview cards";
pub const CPU_PLACEHOLDER: &str = "cpu detail";
pub const PROCESSES_PLACEHOLDER: &str = "process table";

const CLAMP_WIDTH: f64 = 640.0;

/// How long the guard waits on an unresolved entitlement before it fails closed.
pub const DECIDING_LIMIT: Duration = Duration::from_secs(5);

pub fn monitor_page(
    view: MonitorView,
    overlays: NavigatorController<AppState>,
) -> impl View<AppState> {
    component(MonitorScreen { view, overlays })
}

pub struct MonitorScreen {
    view: MonitorView,
    overlays: NavigatorController<AppState>,
}

pub struct MonitorState {
    controller: Arc<MonitorController>,
    connection: Arc<ConnectionController>,
    pro: Arc<ProController>,
    guard: Guard,
    deciding_elapsed: RwSignal<bool>,
}

/// The Pro guard's verdict: waits while the entitlement is unresolved, then lets in or sends away.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Guard {
    Deciding,
    Allowed,
    Redirected,
}

#[derive(Clone)]
struct MenuChrome {
    id: u64,
    overlays: NavigatorController<AppState>,
    controller: Arc<MonitorController>,
}

thread_local! {
    /// Tagged so a cleanup withdraws only its own mount: an incoming page builds before the outgoing one tears down.
    static MONITOR_CHROME: RefCell<Option<MenuChrome>> = const { RefCell::new(None) };
}

static NEXT_CHROME_ID: AtomicU64 = AtomicU64::new(1);

/// A press with no overview mounted is ignored.
pub fn open_monitor_menu(_state: &mut AppState) {
    let Some(chrome) = MONITOR_CHROME.with(|cell| cell.borrow().clone()) else {
        return;
    };
    let controller = chrome.controller;
    show_sheet(&chrome.overlays, move |sheet| menu_body(&controller, sheet));
}

/// Flips once [`DECIDING_LIMIT`] after mount; a screen torn down first is never written.
fn deciding_timer() -> RwSignal<bool> {
    let elapsed = RwSignal::new(false);
    let alive = Arc::new(AtomicBool::new(true));
    let mounted = Arc::clone(&alive);
    on_cleanup(move || mounted.store(false, Ordering::SeqCst));
    spawn_local(async move {
        clean_signals::time::sleep(DECIDING_LIMIT).await;
        if alive.load(Ordering::SeqCst) {
            let _ = elapsed.try_set(true);
        }
    });
    elapsed
}

/// Pops rather than going: a `go` would replace the retained Sessions page under the monitor.
fn redirect_to_sessions(
    nav: Nav,
    overlays: NavigatorController<AppState>,
    pro: Arc<ProController>,
) {
    spawn_local(async move {
        nav.pop();
        let unlocked = nav.clone();
        show_upgrade_sheet_for(
            &overlays,
            pro,
            ProFeature::ServerMonitor,
            UpgradeContext {
                on_unlocked: Rc::new(move || unlocked.push(MONITOR_ROUTE)),
                server_limit: None,
            },
        );
    });
}

impl Component for MonitorScreen {
    type State = MonitorState;

    fn init(&self) -> MonitorState {
        let controller = use_controller::<MonitorController, AppFailure>(new_monitor_controller);
        if self.view == MonitorView::Overview {
            self.publish_menu(&controller);
        }
        MonitorState {
            controller,
            connection: expect_connection_controller(),
            pro: expect_pro_controller(),
            guard: Guard::Deciding,
            deciding_elapsed: deciding_timer(),
        }
    }

    fn build(&self, state: &mut MonitorState) -> impl View<MonitorState> {
        self.apply_guard(state);
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let colors = Palette::from_theme(&active_theme());
        let body: AnyView<MonitorState> = match state.guard {
            Guard::Allowed => self.body(state, &colors),
            Guard::Deciding => any(deciding_state::<MonitorState>(&colors)),
            Guard::Redirected => any(SizedBox::<MonitorState>(Some(0.0), Some(0.0))),
        };
        let page = container(body).fill(colors.base);
        if responsive.wide_clamp {
            Either::Left(Align(
                Alignment::CENTER,
                SizedBox::<MonitorState>(Some(CLAMP_WIDTH), None).child(page),
            ))
        } else {
            Either::Right(page)
        }
    }
}

impl MonitorScreen {
    /// Tracked on every build, so a revocation while mounted redirects once, and the pop disposes the stream.
    fn apply_guard(&self, state: &mut MonitorState) {
        if state.guard == Guard::Redirected {
            return;
        }
        let usable = state.pro.can_use(ProFeature::ServerMonitor);
        let elapsed = state.deciding_elapsed.get();
        let deciding = state.pro.is_deciding(ProFeature::ServerMonitor) && !elapsed;
        if usable {
            if state.guard != Guard::Allowed {
                state.guard = Guard::Allowed;
                state.controller.start();
            }
        } else if !deciding {
            state.guard = Guard::Redirected;
            redirect_to_sessions(app_nav(), self.overlays.clone(), Arc::clone(&state.pro));
        }
    }

    fn body(&self, state: &MonitorState, colors: &Palette) -> AnyView<MonitorState> {
        state.controller.observe();
        let link = state.controller.link.get();
        match link {
            Link::Unsupported => {
                let (host, version) = state
                    .connection
                    .server_info
                    .get()
                    .map(|info| (host_of(&info.endpoint).to_string(), info.server_version))
                    .unwrap_or_default();
                any(unsupported_state(&host, &version))
            }
            Link::Disabled => any(disabled_state()),
            Link::Disconnected => any(offline_state()),
            Link::Live | Link::Stale { .. } => self.live_body(state, link, colors),
        }
    }

    fn publish_menu(&self, controller: &Arc<MonitorController>) {
        let id = NEXT_CHROME_ID.fetch_add(1, Ordering::Relaxed);
        MONITOR_CHROME.with(|cell| {
            *cell.borrow_mut() = Some(MenuChrome {
                id,
                overlays: self.overlays.clone(),
                controller: Arc::clone(controller),
            });
        });
        on_cleanup(move || {
            MONITOR_CHROME.with(|cell| {
                let mut published = cell.borrow_mut();
                if published.as_ref().is_some_and(|chrome| chrome.id == id) {
                    *published = None;
                }
            });
        });
    }

    fn live_body(
        &self,
        state: &MonitorState,
        link: Link,
        colors: &Palette,
    ) -> AnyView<MonitorState> {
        let host = state.controller.host.get();
        let strip = host_strip::<MonitorState>(
            &HostStrip {
                link,
                host: host.as_ref(),
                interval_ms: state.controller.interval_ms.get(),
                paused: state.controller.paused.get(),
                now_ms: epoch_millis(),
            },
            colors,
        );
        let label = match self.view {
            MonitorView::Overview => OVERVIEW_PLACEHOLDER,
            MonitorView::Cpu => CPU_PLACEHOLDER,
            MonitorView::Processes => PROCESSES_PLACEHOLDER,
        };
        let content = safe_area(scroll_view(Padding(
            EdgeInsets::all(0.0),
            placeholder::<MonitorState>(label, colors),
        )))
        .top(false);
        any(FlexView::new(
            Axis::Vertical,
            vec![
                inflexible(strip),
                flexible(1, dimmed(content, link.is_stale())),
            ],
        )
        .cross_axis(CrossAxisAlignment::Stretch))
    }
}
