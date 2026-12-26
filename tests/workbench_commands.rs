//! The workbench's hardware-keyboard commands, through the whole app at a tablet window: each
//! chord is dispatched as a key event and the mock terminal's verb log (or the
//! route, or the rail) says what it did.

use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use frust::{AnyView, Chord, Component, GetUntracked, Set, spawn_local};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::settings::domain::entities::RailState;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::presentation::pages::{debug_controller, debug_live_probe};
use muxr::routes::{BarTitle, MONITOR_ROUTE, SETTINGS_ROUTE, app_nav};
use muxr::workbench::commands::{COMMANDS, CommandId, command};
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::workbench::rail::EXIT_FOCUS_LABEL;
use muxr::workbench::session_info::SESSION_INFO_LABEL;
use muxr::workbench::shell::{SIDEBAR_LABEL, WorkbenchUi};
use muxr::workbench::shortcuts;
use muxr::workbench::stage::tab_bar::SEARCH_LABEL;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, metrics_at, node_centers_by_label, node_labels, node_values,
    pump_frames, reprovide_metrics, serial, settle_sized, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
const PHONE: Size = Size::new(390.0, 844.0);
/// Portrait and still the Full band, where the sidebar is the drawer.
const LARGE_PORTRAIT: Size = Size::new(1032.0, 1376.0);
const DEADLINE: Duration = Duration::from_secs(5);
/// Longer than the mock's own latency, so a verb that was going to land has.
const QUIET: Duration = Duration::from_millis(400);
/// A create's own settle delay (350 ms) and reload, past which the next verb is accepted.
const SETTLE: Duration = Duration::from_millis(1_200);
const SESSION: &str = "zellij:dev";
const DEVBOX_TITLE: &str = "ed@devbox: ~";
const NEW_TAB_SUBMIT_LABEL: &str = "Create";
const INTERNAL_FAILURE_TOAST: &str = "Something went wrong";

fn mock_target() -> ConnectTarget {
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

fn spend_cold_start() {
    static SPENT: OnceLock<()> = OnceLock::new();
    SPENT.get_or_init(|| {
        let mut throwaway = MuxrApp.init();
        let _ = MuxrApp.build(&mut throwaway);
    });
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

/// `Mod` as the framework resolves it: Command on Apple, Ctrl elsewhere.
fn modifiers(shift: bool, alt: bool) -> Modifiers {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    Modifiers {
        shift,
        alt,
        ctrl: !apple,
        meta: apple,
    }
}

fn chord(key: Key, shift: bool, alt: bool) -> InputEvent {
    InputEvent::Key(KeyEvent {
        key,
        modifiers: modifiers(shift, alt),
        repeat: false,
    })
}

fn character(text: &str) -> Key {
    Key::Character(text.to_string())
}

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    size: Size,
}

impl Harness {
    /// At `size`, the seeded session attached on `/terminal`.
    fn attached(size: Size) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
            size,
        };
        h.frame();
        expect_connection_controller().connect(mock_target());
        app_nav().push(&format!("/terminal?session={SESSION}"));
        h.settle();
        h.pump_until("the seeded workspace", |h| {
            node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE)
        });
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
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump();
        }
    }

    fn pump_for(&mut self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            self.pump();
        }
    }

    /// Dispatches the chord with nothing focused, then lets whatever it started run.
    fn press(&mut self, key: Key, shift: bool, alt: bool) {
        self.root.event(&mut self.state, &chord(key, shift, alt));
        self.settle();
    }

    fn logged(&self, verb: &str) -> bool {
        verb_log_for_tests()
            .iter()
            .any(|entry| entry.starts_with(verb))
    }

    fn press_and_expect_verb(&mut self, key: Key, shift: bool, verb: &str) {
        clear_verb_log_for_tests();
        self.press(key, shift, false);
        self.pump_until(verb, |h| h.logged(verb));
        // The verb's own follow-up reload holds the controller's single flight a little longer.
        self.pump_for(SETTLE);
    }

    fn shown(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|l| l == label)
    }
}

fn title_of_route() -> Option<BarTitle> {
    app_nav().bar().meta.map(|meta| meta.title)
}

#[test]
fn split_right_and_down_record_their_verbs() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    h.press_and_expect_verb(character("d"), false, "split_pane:right");
    h.press_and_expect_verb(character("d"), true, "split_pane:down");
}

#[test]
fn close_pane_next_pane_and_a_tab_number_record_their_verbs() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);

    h.press_and_expect_verb(character("]"), false, "focus_pane:");
    h.press_and_expect_verb(character("["), false, "focus_pane:");

    let third = debug_controller()
        .expect("a terminal is mounted")
        .tabs
        .get_untracked()[2]
        .tab_id;
    h.press_and_expect_verb(character("3"), false, &format!("go_to_tab:{third}"));

    h.press_and_expect_verb(character("w"), false, "close_pane:");
}

#[test]
fn new_tab_opens_the_create_dialog_and_creating_reaches_the_controller() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    h.press(character("t"), false, false);
    h.pump_until("the dialog", |h| h.shown(NEW_TAB_SUBMIT_LABEL));

    let create = node_centers_by_label(&h.root, NEW_TAB_SUBMIT_LABEL)[0];
    tap(&mut h.root, &mut h.state, create);
    // The mock answers a tab create as unsupported: its toast proves the verb was sent.
    h.pump_until("the create to be answered", |h| {
        node_values(&h.root)
            .iter()
            .chain(node_labels(&h.root).iter())
            .any(|text| text.contains(INTERNAL_FAILURE_TOAST))
    });
}

#[test]
fn cancelling_the_new_tab_dialog_reaches_the_controller_not_at_all() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    h.press(character("t"), false, false);
    h.pump_until("the dialog", |h| h.shown(NEW_TAB_SUBMIT_LABEL));

    let cancel = node_centers_by_label(&h.root, "Cancel")[0];
    tap(&mut h.root, &mut h.state, cancel);
    h.pump_until("the dialog gone", |h| !h.shown(NEW_TAB_SUBMIT_LABEL));
    for _ in 0..20 {
        h.pump();
    }
    assert!(
        !node_values(&h.root)
            .iter()
            .chain(node_labels(&h.root).iter())
            .any(|text| text.contains(INTERNAL_FAILURE_TOAST)),
        "nothing was sent, so nothing failed either"
    );
}

#[test]
fn the_sidebar_chord_docks_and_undocks_the_sidebar_in_landscape() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    let landscape = || workbench_prefs_handle().get_untracked().rail.landscape;
    assert!(h.shown(SIDEBAR_LABEL), "shown");

    h.press(character("\\"), false, false);
    assert!(!h.shown(SIDEBAR_LABEL), "the sidebar column closed");
    assert_eq!(landscape(), RailState::Hidden);
    assert!(h.shown(SEARCH_LABEL), "the top bar stays");

    h.press(character("\\"), false, false);
    assert!(h.shown(SIDEBAR_LABEL), "and opens again");
    assert_eq!(landscape(), RailState::Shown);
}

#[test]
fn the_focus_chord_hides_the_sidebar_and_the_top_bar_and_restores_both() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    let remembered = workbench_prefs_handle().get_untracked();

    h.press(character("|"), true, false);
    assert!(!h.shown(SIDEBAR_LABEL), "no sidebar");
    assert!(!h.shown(SEARCH_LABEL), "no top bar");
    assert_eq!(workbench_prefs_handle().get_untracked(), remembered);

    h.press(character("|"), true, false);
    assert!(h.shown(SIDEBAR_LABEL));
    assert!(h.shown(SEARCH_LABEL));
    assert_eq!(workbench_prefs_handle().get_untracked(), remembered);
}

#[test]
fn leaving_focus_over_a_hidden_sidebar_brings_back_only_the_top_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    h.press(character("\\"), false, false);

    h.press(character("|"), true, false);
    assert!(!h.shown(SEARCH_LABEL));
    h.press(character("|"), true, false);
    assert!(h.shown(SEARCH_LABEL));
    assert!(!h.shown(SIDEBAR_LABEL), "as it was");
}

#[test]
fn the_sidebar_chord_ends_focus_with_the_sidebar_shown() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);

    h.press(character("|"), true, false);
    h.press(character("\\"), false, false);
    assert!(h.shown(SIDEBAR_LABEL));
    assert!(h.shown(SEARCH_LABEL));
    assert!(!WorkbenchUi::ensure().focused.get_untracked());
}

#[test]
fn the_focused_drawer_carries_the_way_out_for_touch() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    h.press(character("|"), true, false);
    assert!(!h.shown(EXIT_FOCUS_LABEL), "only in the drawer");

    WorkbenchUi::ensure().open_overlay();
    h.settle();
    h.pump_until("the drawer", |h| h.shown(EXIT_FOCUS_LABEL));
    h.pump_for(QUIET);
    let exit = node_centers_by_label(&h.root, EXIT_FOCUS_LABEL)[0];
    tap(&mut h.root, &mut h.state, exit);
    h.pump_for(QUIET);
    h.settle();
    assert!(!WorkbenchUi::ensure().overlay_open.get_untracked());
    assert!(!WorkbenchUi::ensure().focused.get_untracked());
    h.pump_until("the top bar", |h| h.shown(SEARCH_LABEL));
}

#[test]
fn the_sidebar_chord_works_the_drawer_in_portrait_and_writes_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(LARGE_PORTRAIT);
    let remembered = workbench_prefs_handle().get_untracked();
    assert!(
        !h.shown(SIDEBAR_LABEL),
        "portrait starts with the stage alone"
    );

    h.press(character("\\"), false, false);
    assert!(WorkbenchUi::ensure().overlay_open.get_untracked());
    assert!(h.shown(SIDEBAR_LABEL));
    assert_eq!(workbench_prefs_handle().get_untracked(), remembered);
}

#[test]
fn every_stage_mode_keeps_the_users_rail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    let remembered = || workbench_prefs_handle().get_untracked().rail;
    let before = remembered();
    assert!(h.shown(SIDEBAR_LABEL));

    h.press(character("m"), true, false);
    assert!(app_nav().on_sessions());
    assert!(h.shown(SIDEBAR_LABEL), "map");

    app_nav().push(MONITOR_ROUTE);
    h.settle();
    assert!(h.shown(SIDEBAR_LABEL), "monitor");

    app_nav().push(SETTINGS_ROUTE);
    h.settle();
    assert!(h.shown(SIDEBAR_LABEL), "settings");
    assert_eq!(remembered(), before, "a mode change writes no memory");

    app_nav().push(&format!("/terminal?session={SESSION}"));
    h.settle();
    assert!(h.shown(SIDEBAR_LABEL), "session");
    assert_eq!(remembered(), before);
}

#[test]
fn the_overview_chord_lands_on_sessions_and_the_settings_chord_on_settings() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);

    let frame_source = NavigatorSource::current().expect("the frame owns a source");
    h.press(character("m"), true, false);
    assert!(app_nav().on_sessions(), "Overview is /sessions");
    assert!(h.shown("Back to dev"), "under its page bar");
    assert_eq!(
        command(CommandId::Map).map(|command| command.label),
        Some("Overview")
    );
    assert!(
        NavigatorSource::current().is_some_and(|now| Rc::ptr_eq(&now, &frame_source)),
        "the frame stayed mounted"
    );

    h.press(character(","), false, false);
    assert_eq!(title_of_route(), Some(BarTitle::ServerLabel), "settings");
}

#[test]
fn the_later_surfaces_only_raise_their_signals() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    let ui = WorkbenchUi::ensure();

    h.press(character("k"), false, false);
    assert!(ui.palette_open.get_untracked());
    ui.palette_open.set(false);
    h.settle();
    h.press(character("p"), false, false);
    assert!(ui.palette_open.get_untracked(), "filtering is Go to");
    h.press(character("i"), false, false);
    h.pump_until("the popover", |h| h.shown(SESSION_INFO_LABEL));
    assert!(ui.session_info.get_untracked().is_some());
    let label = command(CommandId::Inspector).map(|command| command.label);
    assert_eq!(label, Some(SESSION_INFO_LABEL));
}

#[test]
fn a_read_only_credential_splits_and_closes_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    expect_connection_controller().is_read_only.set(true);
    h.settle();

    h.press(character("d"), false, false);
    h.press(character("d"), true, false);
    h.press(character("w"), false, false);
    h.pump_for(QUIET);

    assert_eq!(verb_log_for_tests(), Vec::<String>::new());
}

#[test]
fn a_focused_terminal_keeps_ctrl_c() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    debug_controller()
        .expect("a terminal is mounted")
        .enter_live();
    h.settle();
    h.settle();
    let scene = h.frame();
    assert!(debug_live_probe().is_some(), "a live pane is mounted");

    let ink = frust_glyph::baseline()
        .extension::<frust_glyph::GlyphInk>()
        .copied()
        .expect("the Glyph baseline carries GlyphInk");
    let (origin, size) = scene
        .fills
        .iter()
        .copied()
        .find(|(_, _, color)| *color == ink.terminal_bg)
        .map(|(origin, size, _)| (origin, size))
        .expect("the live grid paints its own background");
    // Left half of the grid: the pane the mock focuses already.
    tap(
        &mut h.root,
        &mut h.state,
        Point::new(origin.x + size.width * 0.1, origin.y + size.height * 0.2),
    );
    h.settle();
    assert!(h.root.is_focus_active(), "the grid holds focus");
    clear_verb_log_for_tests();

    let ctrl_c = InputEvent::Key(KeyEvent {
        key: character("c"),
        modifiers: Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        repeat: false,
    });
    // The pump drains the demo echo on its own, so the bytes themselves are asserted in
    // `term_input`; here the focused grid must answer the key and no workbench verb may follow.
    assert!(
        h.root.event(&mut h.state, &ctrl_c).handled,
        "the focused terminal handles Ctrl+C"
    );
    h.pump_for(QUIET);
    assert_eq!(verb_log_for_tests(), Vec::<String>::new());

    // `Mod+D` is Command+D on Apple, which a terminal leaves alone, and Ctrl+D elsewhere, which
    // the focused terminal takes as the end-of-input byte before the shortcut table is asked.
    h.root
        .event(&mut h.state, &chord(character("d"), false, false));
    h.settle();
    h.pump_for(QUIET);
    let split = h.logged("split_pane:right");
    assert_eq!(
        split,
        cfg!(any(target_os = "macos", target_os = "ios")),
        "verbs: {:?}",
        verb_log_for_tests()
    );
}

#[test]
fn a_compact_mount_registers_none_of_the_shortcuts() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(PHONE);

    for (key, shift, alt) in [
        (character("d"), false, false),
        (character("w"), false, false),
        (character("3"), false, false),
        (character("m"), true, false),
        (character(","), false, false),
        (Key::Named(NamedKey::Enter), true, false),
    ] {
        h.press(key, shift, alt);
    }
    h.pump_for(QUIET);

    assert_eq!(verb_log_for_tests(), Vec::<String>::new());
    assert!(!app_nav().on_sessions());
    assert_eq!(title_of_route(), Some(BarTitle::Fixed("terminal")));
}

fn entitle(h: &mut Harness, entitlement: Entitlement) {
    mock_entitlement()
        .expect("mock entitlement")
        .set_entitlement(entitlement);
    let pro = expect_pro_controller();
    let refreshing = Arc::clone(&pro);
    spawn_local(async move { refreshing.refresh().await });
    h.pump_until("the entitlement", |_| {
        pro.is_pro_untracked() == (entitlement == Entitlement::Pro)
    });
}

#[test]
fn the_monitor_chord_opens_monitor_with_pro() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    entitle(&mut h, Entitlement::Pro);
    h.press(character("m"), false, true);
    h.pump_until("monitor", |h| h.shown("Back to dev"));
    assert_eq!(app_nav().inner_stack_for_tests()[1], MONITOR_ROUTE);
}

#[test]
fn the_monitor_chord_raises_the_upgrade_sheet_without_pro() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    entitle(&mut h, Entitlement::Free);
    let depth = h.state.overlays.depth();
    h.press(character("m"), false, true);
    h.pump_until("the upgrade sheet", |h| h.state.overlays.depth() > depth);
    h.pump_for(QUIET);
    assert!(
        !app_nav()
            .inner_stack_for_tests()
            .iter()
            .any(|page| page == MONITOR_ROUTE)
    );
}

fn times_listed(h: &Harness, label: &str) -> usize {
    node_labels(&h.root).iter().filter(|l| *l == label).count()
}

#[test]
fn the_shortcuts_chord_lists_every_bound_command_exactly_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    let bound: Vec<String> = COMMANDS
        .iter()
        .filter_map(|command| {
            let chord = Chord::parse(command.chord?).expect("parses");
            Some(format!("{}, {}", command.label, chord.display()))
        })
        .collect();
    let slash = Chord::parse("Mod+/").expect("parses").display();
    let own = format!("Keyboard shortcuts, {slash}");
    assert!(bound.contains(&own), "{bound:?}");
    assert_eq!(times_listed(&h, &own), 0);

    h.press(character("/"), false, false);
    h.pump_until("the sheet", |h| h.shown(&own));
    for row in &bound {
        assert_eq!(times_listed(&h, row), 1, "{row}");
    }
    let modifier = if cfg!(any(target_os = "macos", target_os = "ios")) {
        "\u{2318}"
    } else {
        "Ctrl"
    };
    let lead = format!("{modifier} belongs to Muxr. ctrl and alt go to the terminal.");
    assert_eq!(shortcuts::lead_line(), lead);
    assert!(node_values(&h.root).contains(&lead), "{lead}");

    h.press(character("/"), false, false);
    h.pump_until("the sheet to leave", |h| !h.shown(&own));
    assert!(!WorkbenchUi::ensure().shortcuts_open.get_untracked());
}

#[test]
fn the_shortcuts_sheet_opens_over_a_page_and_over_the_focus_view() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET);
    let row = format!(
        "Go to, {}",
        Chord::parse("Mod+K").expect("parses").display()
    );
    let ui = WorkbenchUi::ensure();

    h.press(character("m"), true, false);
    assert!(app_nav().on_sessions());
    h.press(character("/"), false, false);
    h.pump_until("the sheet over Overview", |h| h.shown(&row));
    h.press(character("/"), false, false);
    h.pump_until("the sheet to leave", |h| !h.shown(&row));

    h.press(character("|"), true, false);
    h.press(character("/"), false, false);
    h.pump_until("the sheet over Focus", |h| h.shown(&row));
    assert!(ui.focused.get_untracked());
}
