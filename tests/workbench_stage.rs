//! The stage's tab bar and status line, through the whole app at a tablet window with the
//! workbench on and the mock terminal attached: what each bar shows of the terminal, what its
//! controls record, and how the frame meets the bottom inset.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers, Role};
use frust::{AnyView, Component, GetUntracked, PopResult, Set};
use frust_core::{RenderRoot, WindowEdgeInsets, WindowInsets, WindowMetrics};
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::di::{TerminalCommand, run_terminal_command};
use muxr::features::terminal::domain::feed::LinkStatus;
use muxr::features::terminal::presentation::pages::{debug_controller, debug_live_probe};
use muxr::routes::app_nav;
use muxr::ui::palette::{Palette, active_theme};
use muxr::workbench::shell::{NAVIGATOR_LABEL, STRIP_LABEL, WorkbenchUi};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, node_centers_by_label, node_labels, node_values, pump_frames,
    reprovide_metrics, serial, set_workbench, settle_sized, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
/// Portrait and narrow: the rail is hidden and the stage is 700 wide, under the compact line.
const NARROW: Size = Size::new(700.0, 834.0);
const DEADLINE: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_millis(1_200);
const SESSION: &str = "zellij:dev";
const DEVBOX_TITLE: &str = "ed@devbox: ~";
const SERVER: &str = "mock.example";
/// Float, next pane, close pane, then the tab's rename.
const RENAME_TAB_ROW: usize = 3;
const CANCEL: &str = "Cancel";
const CREATE: &str = "Create";
const HOME_BOTTOM_INSET: f64 = 20.0;
const TRAILING_INSET: f64 = 12.0;

fn mock_target() -> ConnectTarget {
    ConnectTarget {
        host: SERVER.to_string(),
        port: 7777,
        trust_mode: TrustMode::System,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: zeroize::Zeroizing::new(String::new()),
        remember: false,
        fingerprint: None,
    }
}

fn spend_cold_start() {
    static SPENT: OnceLock<()> = OnceLock::new();
    SPENT.get_or_init(|| {
        let mut throwaway = MuxrApp.init();
        let _ = MuxrApp.build(&mut throwaway);
    });
}

fn metrics(size: Size, insets: WindowInsets) -> WindowMetrics {
    WindowMetrics::new(size, 1.0, insets)
}

fn modifiers() -> Modifiers {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    Modifiers {
        ctrl: !apple,
        meta: apple,
        ..Modifiers::default()
    }
}

fn chord(key: &str) -> InputEvent {
    InputEvent::Key(KeyEvent {
        key: Key::Character(key.to_string()),
        modifiers: modifiers(),
        repeat: false,
    })
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    size: Size,
}

impl Harness {
    fn attached(size: Size, insets: WindowInsets) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics(size, insets));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        root.set_insets(insets);
        let state = MuxrApp.init();
        reprovide_metrics(metrics(size, insets));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
            size,
        };
        set_workbench(true);
        h.frame();
        expect_connection_controller().connect(mock_target());
        app_nav().push(&format!("/terminal?session={SESSION}"));
        h.settle();
        h.pump_until("the seeded workspace", |h| {
            node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE)
        });
        // The agents arrive on their own poll, after the tabs.
        h.pump_until("the tab bar", |h| h.shown("Go to anything"));
        clear_verb_log_for_tests();
        h
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        )
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        )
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
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {:?}",
                node_labels(&self.root)
            );
            self.pump();
        }
    }

    fn pump_for(&mut self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            self.pump();
        }
    }

    fn shown(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|l| l == label)
    }

    /// The chips of the tab bar: `(label, centre)` of every `Tab` node.
    fn tab_nodes(&self) -> Vec<(String, Point)> {
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Tab)
            .filter_map(|(_, node)| {
                let bounds = node.bounds()?;
                Some((
                    node.label()?.to_string(),
                    Point::new((bounds.x0 + bounds.x1) / 2.0, (bounds.y0 + bounds.y1) / 2.0),
                ))
            })
            .collect()
    }

    /// A menu row reads as its label, then `, ` and the shortcut when it has one.
    fn menu_row(&self, label: &str) -> Option<Point> {
        let with_chord = format!("{label}, ");
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.label()
                    .is_some_and(|l| l == label || l.starts_with(&with_chord))
            })
            .find_map(|(_, node)| {
                let b = node.bounds()?;
                Some(Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
            })
    }

    /// Chooses the menu's row at `index`, as the framework's own menu does on a selection: a
    /// headless tap on the row would only reach the scrim.
    fn choose_menu_row(&mut self, index: usize) {
        self.state.overlays.pop_with_result(PopResult::of(index));
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }

    fn tap_label(&mut self, label: &str) {
        let at = *node_centers_by_label(&self.root, label)
            .first()
            .unwrap_or_else(|| panic!("nothing labelled {label}: {:?}", node_labels(&self.root)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
    }

    fn logged(&self, verb: &str) -> bool {
        verb_log_for_tests()
            .iter()
            .any(|entry| entry.starts_with(verb))
    }

    fn expect_verb(&mut self, verb: &str) {
        self.pump_until(verb, |h| h.logged(verb));
        self.pump_for(SETTLE);
    }

    fn quiet(&mut self) {
        self.pump_for(Duration::from_millis(400));
    }
}

fn plain() -> WindowInsets {
    WindowInsets::default()
}

fn chips() -> Vec<muxr::features::terminal::di::TabChip> {
    debug_controller()
        .expect("a terminal is mounted")
        .tab_chips()
}

#[test]
fn the_chips_carry_their_index_name_and_status_and_a_tap_goes_to_the_tab() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.pump_until("the agents", |_| {
        chips().iter().any(|chip| chip.worst_agent_status.is_some())
    });
    h.settle();
    let expected = chips();
    assert_eq!(expected.len(), 4, "the mock session has four tabs");
    let named: Vec<String> = expected
        .iter()
        .map(|chip| format!("{} {}", chip.index, chip.name))
        .collect();
    let nodes: Vec<_> = h
        .tab_nodes()
        .into_iter()
        .filter(|(label, _)| named.contains(label))
        .collect();
    assert_eq!(
        nodes
            .iter()
            .map(|(label, _)| label.clone())
            .collect::<Vec<_>>(),
        named,
        "one chip per tab, with its index and name"
    );
    let statuses: Vec<_> = expected
        .iter()
        .filter_map(|chip| chip.worst_agent_status)
        .map(|status| status.label())
        .collect();
    assert!(!statuses.is_empty(), "the mock tabs carry agents");
    for status in statuses {
        assert!(h.shown(status), "a chip's status label {status}");
    }

    let third = debug_controller().expect("mounted").tabs.get_untracked()[2].tab_id;
    let at = nodes[2].1;
    tap(&mut h.root, &mut h.state, at);
    h.expect_verb(&format!("go_to_tab:{third}"));
}

#[test]
fn plus_opens_the_new_tab_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.tap_label("New tab");
    h.pump_until("the dialog", |h| h.shown(CREATE));
}

#[test]
fn split_right_records_the_directed_split() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.tap_label("Split right");
    h.expect_verb("split_pane:right");
    h.tap_label("Split down");
    h.expect_verb("split_pane:down");
}

#[test]
fn the_more_menu_renames_the_tab_and_offers_no_close_tab_or_rename_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.tap_label("More pane actions");
    h.pump_until("the menu", |h| h.menu_row("Rename session").is_some());
    for wanted in [
        "Float pane",
        "Next pane",
        "Close pane",
        "Rename tab",
        "Detach session",
        "Rename session",
        "Immersive",
    ] {
        assert!(h.menu_row(wanted).is_some(), "{wanted}");
    }
    for refused in ["Close tab", "Rename pane"] {
        assert!(h.menu_row(refused).is_none(), "{refused}");
    }

    h.choose_menu_row(RENAME_TAB_ROW);
    h.pump_until("the rename dialog", |h| h.shown(CANCEL));
}

#[test]
fn a_read_only_credential_shows_the_tag_and_dims_the_tools() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert!(h.shown("New tab") && !h.shown("view only") && h.shown("RW"));

    expect_connection_controller().is_read_only.set(true);
    h.pump_until("the tag", |h| h.shown("VIEW ONLY"));
    assert!(h.shown("view only"), "the tag");
    assert!(!h.shown("New tab"), "no plus");
    assert!(!h.shown("RW"));

    h.tap_label("Split right");
    h.tap_label("Split down");
    h.quiet();
    assert_eq!(
        verb_log_for_tests(),
        Vec::<String>::new(),
        "dimmed tools do nothing"
    );
}

#[test]
fn the_crumb_shows_only_while_the_navigator_is_not_expanded() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let crumb = |h: &Harness| {
        node_labels(&h.root)
            .iter()
            .any(|l| l.starts_with(&format!("{SERVER} \u{203a} ")))
    };
    assert!(h.shown(NAVIGATOR_LABEL) && !crumb(&h), "expanded: no crumb");
    assert!(h.shown("Collapse navigator"));

    h.root.event(&mut h.state, &chord("\\"));
    h.settle();
    assert!(!h.shown(NAVIGATOR_LABEL) && h.shown(STRIP_LABEL), "strip");
    assert!(crumb(&h), "strip: the crumb");
    assert!(h.shown("Show rail"));

    h.root.event(&mut h.state, &chord("|"));
    h.settle();
    assert!(!h.shown(STRIP_LABEL), "hidden");
    assert!(crumb(&h), "hidden: the crumb");

    h.tap_label("Show rail");
    assert!(
        h.shown(NAVIGATOR_LABEL) && !crumb(&h),
        "the rail button reopens it"
    );
}

#[test]
fn a_stage_under_720_folds_the_split_and_zoom_tools_into_the_more_menu() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(NARROW, plain());
    for folded in ["Split right", "Split down", "Zoom pane"] {
        assert!(!h.shown(folded), "{folded} is folded");
    }
    assert!(
        h.shown("Go to anything"),
        "the go-to button stays, icon only"
    );
    h.tap_label("More pane actions");
    h.pump_until("the menu", |h| h.menu_row("Rename session").is_some());
    for folded in ["Split right", "Split down", "Zoom pane"] {
        assert!(h.menu_row(folded).is_some(), "{folded} is in the menu");
    }
    h.choose_menu_row(0);
    h.expect_verb("split_pane:right");
}

#[test]
fn the_status_line_reads_live_and_reconnecting_and_the_pages_grid_size() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert!(h.shown("RW") && h.shown(SERVER));
    let controller = debug_controller().expect("mounted");
    assert!(
        node_labels(&h.root)
            .iter()
            .any(|l| l.contains("\u{203a}") && l.contains("pane 1")),
        "the path: {:?}",
        node_labels(&h.root)
    );

    controller.enter_live();
    h.settle();
    h.settle();
    let probe = debug_live_probe().expect("a live pane");
    let (cols, rows) = probe.emulator.borrow().size();
    h.pump_until("the published size", |h| {
        h.shown(&format!("{cols}\u{d7}{rows}"))
    });
    assert_eq!(controller.grid_size(), Some((cols, rows)));

    controller.link.set(Some(LinkStatus::Reconnecting));
    h.pump_until("reconnecting", |h| h.shown("reconnecting\u{2026}"));
    controller.link.set(Some(LinkStatus::Connected));
    h.pump_until("live", |h| {
        node_labels(&h.root).iter().any(|l| l.ends_with("ms"))
    });
}

#[test]
fn the_shortcut_hint_waits_for_a_chord() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let hint = "hold \u{2318} for shortcuts";
    assert!(!h.shown(hint));
    assert!(!WorkbenchUi::ensure().chord_fired.get_untracked());
    h.root.event(&mut h.state, &chord("p"));
    h.settle();
    h.pump_until("the hint", |h| h.shown(hint));
}

#[test]
fn the_key_bar_toggle_flips_the_key_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = debug_controller().expect("mounted");
    assert!(controller.key_bar_visible.get_untracked());
    h.tap_label("Hide key bar");
    assert!(!controller.key_bar_visible.get_untracked());
    assert!(h.shown("Show key bar"));
    h.tap_label("Show key bar");
    assert!(controller.key_bar_visible.get_untracked());
}

#[test]
fn immersive_hides_both_bars_and_the_rail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert!(h.shown("Go to anything") && h.shown("RW") && h.shown(STRIP_LABEL));
    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.settle();
    assert!(!h.shown("Go to anything") && !h.shown("RW"), "no bars");
    assert!(
        !h.shown(STRIP_LABEL) && !h.shown(NAVIGATOR_LABEL),
        "no rail"
    );

    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.settle();
    assert!(h.shown("Go to anything") && h.shown("RW") && h.shown(STRIP_LABEL));
}

#[test]
fn the_columns_paint_through_the_insets_while_their_content_stays_inside_them() {
    let _g = serial();
    let _ambient = setup();
    let insets = WindowInsets::new(
        WindowEdgeInsets::new(0.0, 0.0, TRAILING_INSET, HOME_BOTTOM_INSET),
        WindowEdgeInsets::ZERO,
    );
    let mut h = Harness::attached(TABLET, insets);
    let scene = h.settle();
    let colors = Palette::from_theme(&active_theme());
    let reaching = |color, left: f64, right_edge: f64| {
        scene.fills.iter().any(|(origin, size, fill)| {
            *fill == color
                && (origin.x - left).abs() < 0.5
                && (origin.x + size.width - right_edge).abs() < 0.5
                && (origin.y + size.height - TABLET.height).abs() < 0.5
        })
    };
    assert!(reaching(colors.surface, 0.0, 56.0), "the strip column");
    assert!(
        reaching(colors.surface, 56.0, 56.0 + 272.0),
        "the navigator column"
    );
    assert!(
        reaching(colors.void, 56.0 + 272.0, TABLET.width),
        "the stage, through the bottom and trailing insets"
    );

    let status = node_centers_by_label(&h.root, "RW");
    let low = status.iter().map(|p| p.y).fold(0.0_f64, f64::max);
    assert!(
        low > 0.0 && low < TABLET.height - HOME_BOTTOM_INSET,
        "the status line sits above the inset: {low}"
    );
    let go_to = node_centers_by_label(&h.root, "Go to anything");
    assert!(
        go_to.iter().all(|p| p.x < TABLET.width - TRAILING_INSET),
        "the tab bar stops short of the trailing inset"
    );
}
