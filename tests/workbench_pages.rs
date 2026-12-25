//! The page bar over Monitor and Settings, through the whole app at a tablet window: its title and
//! Back, the sidebar toggle, and the terminal-only view hiding it.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::{AnyView, Component, Set, spawn_local};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::routes::{APP_SETTINGS_ROUTE, MONITOR_CPU_ROUTE, MONITOR_ROUTE, SETTINGS_ROUTE, app_nav};
use muxr::workbench::shell::{SIDEBAR_LABEL, WorkbenchUi};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, metrics_at, node_center_by_label, node_labels, node_values, pump_frames,
    reprovide_metrics, serial, set_workbench, settle_sized, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
const DEADLINE: Duration = Duration::from_secs(5);
const DEVBOX_TITLE: &str = "ed@devbox: ~";
const BACK: &str = "Back to dev";
const PAGE_BAR: f64 = 44.0;

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
}

impl Harness {
    /// The workbench on, Pro held, the seeded session attached on `/terminal`.
    fn attached() -> Self {
        static SPENT: OnceLock<()> = OnceLock::new();
        SPENT.get_or_init(|| {
            let mut throwaway = MuxrApp.init();
            let _ = MuxrApp.build(&mut throwaway);
        });
        reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
        };
        set_workbench(true);
        h.frame();
        mock_entitlement()
            .expect("mock entitlement")
            .set_entitlement(Entitlement::Pro);
        let pro = expect_pro_controller();
        let refreshing = Arc::clone(&pro);
        spawn_local(async move { refreshing.refresh().await });
        h.pump_until("Pro", |_| pro.is_pro_untracked());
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
        app_nav().push("/terminal?session=zellij:dev");
        h.settle();
        h.pump_until("the seeded workspace", |h| h.value(DEVBOX_TITLE));
        h
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            TABLET,
        )
    }

    fn settle(&mut self) {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            TABLET,
        );
    }

    fn pump(&mut self) {
        pump_frames(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            1,
        );
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump();
        }
    }

    fn open(&mut self, route: &str) {
        app_nav().switch_leaf(route);
        self.settle();
        self.pump_until("the page bar", |h| h.shown(BACK));
        // What the page started on mounting runs before the page can be left.
        for _ in 0..50 {
            self.pump();
        }
    }

    fn shown(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|l| l == label)
    }

    fn value(&self, value: &str) -> bool {
        node_values(&self.root).iter().any(|v| v == value)
    }

    fn centre(&self, label: &str) -> Point {
        node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?}: {:?}", node_labels(&self.root)))
    }

    fn tap_label(&mut self, label: &str) {
        let at = self.centre(label);
        tap(&mut self.root, &mut self.state, at);
        self.settle();
        for _ in 0..50 {
            self.pump();
        }
    }

    /// Whether a text `title` sits in the page bar.
    fn titled(&self, title: &str) -> bool {
        self.root.semantics().nodes.iter().any(|(_, node)| {
            (node.value() == Some(title) || node.label() == Some(title))
                && node.bounds().is_some_and(|b| b.y1 <= PAGE_BAR)
        })
    }
}

const PAGES: [(&str, &str); 4] = [
    (MONITOR_ROUTE, "Monitor"),
    (MONITOR_CPU_ROUTE, "Monitor"),
    (SETTINGS_ROUTE, "mock.example"),
    (APP_SETTINGS_ROUTE, "Settings"),
];

#[test]
fn every_monitor_and_settings_page_has_the_bar_with_back_and_its_title() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached();
    for (route, title) in PAGES {
        h.open(route);
        for label in ["Hide sidebar", BACK] {
            assert!(h.centre(label).y < PAGE_BAR, "{route}: {label}");
        }
        assert!(h.titled(title), "{route}: {:?}", node_values(&h.root));
    }
}

#[test]
fn back_returns_each_page_to_the_terminal_in_the_same_frame() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached();
    let outer = app_nav().outer_generation_for_tests();
    for (route, _) in PAGES {
        h.open(route);
        h.tap_label(BACK);
        let stack = app_nav().inner_stack_for_tests();
        assert_eq!(stack.len(), 2, "{route}: {stack:?}");
        assert!(stack[1].starts_with("/terminal?"), "{route}: {stack:?}");
        assert!(!h.shown(BACK), "{route}: the tab bar is back");
    }
    assert_eq!(app_nav().outer_generation_for_tests(), outer);
}

#[test]
fn the_page_bars_toggle_folds_the_sidebar_and_brings_it_back() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached();
    for route in [MONITOR_ROUTE, APP_SETTINGS_ROUTE] {
        h.open(route);
        h.tap_label("Hide sidebar");
        assert!(!h.shown(SIDEBAR_LABEL), "{route}: folded");
        h.tap_label("Show sidebar");
        assert!(h.shown(SIDEBAR_LABEL), "{route}: out again");
    }
}

#[test]
fn the_terminal_only_view_hides_the_page_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached();
    for route in [MONITOR_ROUTE, SETTINGS_ROUTE] {
        h.open(route);
        WorkbenchUi::ensure().focused.set(true);
        h.settle();
        assert!(!h.shown(BACK), "{route}: {:?}", node_labels(&h.root));
        WorkbenchUi::ensure().focused.set(false);
        h.settle();
        assert!(h.shown(BACK), "{route}");
    }
}
