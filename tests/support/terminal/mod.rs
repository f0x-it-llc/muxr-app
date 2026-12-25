//! A phone-sized mount of the terminal page under an overlay navigator, for the suites that open
//! its sheets. Frames run on one clock that only moves forward.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use frust::{
    AnyView, Component, GetUntracked, NavigatorController, SizedBox, Stack, any, navigator,
    provide_context,
};
use frust_core::{PointerPhase, RenderRoot};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::terminal::presentation::pages::{debug_controller, terminal_page};
use muxr::routes::{app_nav, install_app_router};
use muxr::{AppState, MuxrApp};

use super::{
    HELD_MS, frame_at_sized, metrics_at, ms, node_by_label, node_labels, node_values, pointer, tap,
};

pub const PHONE: Size = Size::new(402.0, 874.0);
const DEADLINE: Duration = Duration::from_secs(5);
const STEP_MS: f64 = 16.0;
const SETTLE_MS: f64 = 1_000.0;

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

fn connect() {
    expect_connection_controller().connect(ConnectTarget {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::System,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: zeroize::Zeroizing::new(String::new()),
        remember: false,
        fingerprint: None,
    });
}

pub struct Phone {
    pub nav: NavigatorController<AppState>,
    pub root: RenderRoot<AppState, AnyView<AppState>>,
    pub state: AppState,
    logic: Logic,
    tcx: TextContext,
    mounted: Rc<Cell<bool>>,
    clock: f64,
}

impl Phone {
    /// Mounts `/terminal?session=<session>` and waits for its tabs. `prepare` runs between the
    /// app's init and the page's, where a test swaps a repository in.
    pub fn mount(session: &str, prepare: impl FnOnce()) -> Self {
        provide_context(metrics_at(PHONE.width, PHONE.height));
        let state = MuxrApp.init();
        prepare();
        let nav: NavigatorController<AppState> = NavigatorController::new();
        let record_only: NavigatorController<AppState> = NavigatorController::new();
        let _router = install_app_router(&record_only, &nav, expect_connection_controller());
        connect();
        app_nav().push(&format!("/terminal?session={session}"));

        let mounted = Rc::new(Cell::new(true));
        let logic_nav = nav.clone();
        let logic_mounted = Rc::clone(&mounted);
        let logic: Logic = Box::new(move |_state: &mut AppState| {
            let screen: AnyView<AppState> = if logic_mounted.get() {
                any(terminal_page(logic_nav.clone()))
            } else {
                any(SizedBox::<AppState>(Some(0.0), Some(0.0)))
            };
            let overlay_nav = logic_nav.clone();
            any(Stack(vec![
                screen,
                any(navigator(&overlay_nav, || {
                    any(SizedBox::<AppState>(
                        Some(f64::INFINITY),
                        Some(f64::INFINITY),
                    ))
                })),
            ]))
        });
        Self::start(state, nav, logic, mounted)
    }

    /// As [`Self::mount`], but the router's own navigator is drawn too, so the terminal is the page
    /// the app would build and a push or pop of it shows. `nav` is still the overlay navigator.
    pub fn mount_routed(session: &str, prepare: impl FnOnce()) -> Self {
        provide_context(metrics_at(PHONE.width, PHONE.height));
        let state = MuxrApp.init();
        prepare();
        let nav: NavigatorController<AppState> = NavigatorController::new();
        let pages: NavigatorController<AppState> = NavigatorController::new();
        let _router = install_app_router(&pages, &nav, expect_connection_controller());
        connect();
        app_nav().push(&format!("/terminal?session={session}"));

        let overlay_nav = nav.clone();
        let logic: Logic = Box::new(move |_state: &mut AppState| {
            let blank = || {
                any(SizedBox::<AppState>(
                    Some(f64::INFINITY),
                    Some(f64::INFINITY),
                ))
            };
            any(Stack(vec![
                any(navigator(&pages, blank)),
                any(navigator(&overlay_nav, blank)),
            ]))
        });
        Self::start(state, nav, logic, Rc::new(Cell::new(true)))
    }

    fn start(
        state: AppState,
        nav: NavigatorController<AppState>,
        logic: Logic,
        mounted: Rc<Cell<bool>>,
    ) -> Self {
        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut phone = Phone {
            nav,
            root,
            state,
            logic,
            tcx: TextContext::new(),
            mounted,
            clock: 0.0,
        };
        phone.frame();
        phone.pump_until("the seeded tabs", |_| {
            debug_controller().is_some_and(|c| !c.tabs.get_untracked().is_empty())
        });
        phone.settle();
        phone
    }

    pub fn frame(&mut self) {
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            PHONE,
            ms(self.clock),
        );
    }

    fn pump_once(&mut self) {
        ReactiveRuntime::get()
            .expect("setup() initialises the runtime")
            .pump_local();
        std::thread::sleep(Duration::from_millis(1));
        self.clock += STEP_MS;
        self.frame();
    }

    pub fn pump_until(&mut self, what: &str, done: impl Fn(&Phone) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; labels: {:?}; values: {:?}",
                node_labels(&self.root),
                node_values(&self.root)
            );
            self.pump_once();
        }
    }

    pub fn pump_for(&mut self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            self.pump_once();
        }
    }

    /// Runs staged entrances and exits out, then flushes the navigator's pending results.
    pub fn settle(&mut self) {
        for _ in 0..3 {
            self.pump_once();
            self.clock += SETTLE_MS;
            self.frame();
            self.frame();
        }
        self.root.event(
            &mut self.state,
            &pointer(PointerPhase::Move, Point::new(1.0, 1.0)),
        );
        self.pump_once();
    }

    pub fn shows(&self, text: &str) -> bool {
        node_labels(&self.root)
            .iter()
            .chain(node_values(&self.root).iter())
            .any(|found| found == text)
    }

    pub fn point(&self, label: &str) -> Point {
        let bounds = node_by_label(&self.root, label)
            .and_then(|node| node.bounds())
            .unwrap_or_else(|| {
                panic!(
                    "nothing labelled {label:?}; labels: {:?}",
                    node_labels(&self.root)
                )
            });
        Point::new((bounds.x0 + bounds.x1) / 2.0, (bounds.y0 + bounds.y1) / 2.0)
    }

    pub fn tap_at(&mut self, point: Point) {
        tap(&mut self.root, &mut self.state, point);
    }

    /// Taps and lets whatever it started finish staging.
    pub fn tap(&mut self, label: &str) {
        let point = self.point(label);
        self.tap_at(point);
        self.settle();
    }

    /// Holds past the long-press threshold on the running clock, releases and settles.
    pub fn long_press(&mut self, at: Point) {
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Down, at));
        self.frame();
        self.clock += HELD_MS;
        self.frame();
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Up, at));
        self.settle();
    }

    pub fn depth(&self) -> usize {
        self.nav.depth()
    }

    pub fn unmount_page(&mut self) {
        self.mounted.set(false);
        self.settle();
    }
}
