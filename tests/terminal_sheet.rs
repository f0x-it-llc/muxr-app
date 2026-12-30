//! The session sheet over a mounted phone terminal page: what it draws from the controller's
//! state, what each entry does, and what a read-only or orphaned sheet refuses.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use frust::authoring::Role;
use frust::{GetUntracked, HapticFeedback, Set, SizedBox, any, provide_context, spawn_local};
use frust_core::PointerPhase;
use kurbo::Point;
use tokio::sync::Notify;

use muxr::AppState;

use muxr::agents::AgentSummary;
use muxr::connection::{CAP_SPLIT_DIRECTION, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::sessions::data::repositories::mock_sessions_repository::{
    SEEDED_DEV_ID, SEEDED_HERDR_ID,
};
use muxr::features::sessions::di::{
    SessionsController, SharedSessionsRepository, ShellSessions, expect_mock_recency_repository,
    expect_mock_sessions_repository, expect_sessions_repository, leave_page_sessions,
    note_session_opened, offer_page_sessions,
};
use muxr::features::sessions::domain::entities::{
    CreateSessionParams, RenameRequest, Session, SessionAgent, SessionClient,
};
use muxr::features::sessions::domain::repositories::{RecencyRepository, SessionsRepository};
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    add_test_tab, clear_test_tabs, clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::di::{SharedTerminalRepository, expect_terminal_repository};
use muxr::features::terminal::domain::entities::{
    AgentStatus, Space, TabEntry, TermLine, TerminalCommand,
};
use muxr::features::terminal::domain::feed::LinkStatus;
use muxr::features::terminal::domain::repositories::{Created, TerminalRepository};
use muxr::features::terminal::presentation::pages::{
    debug_controller, debug_live_probe, mounted_controllers_for_tests, open_session_sheet,
    run_terminal_command,
};
use muxr::routes::app_nav;
use muxr::ui::feedback::{recorded_feedback_for_tests, use_recording_feedback_for_tests};

mod support;
use support::terminal::Phone;
use support::{
    RecScene, metrics_at, ms, node_by_label, node_labels, pointer, reprovide_metrics, serial, setup,
};

const HERDR: &str = "herdr:work";
const REX: &str = "rex:6f1c2a9e-3b4d-4e5f-8a7b-9c0d1e2f3a4b";

const MUX_KEY: &str = "Panes and tabs";
/// Columns and rows on [`support::terminal::PHONE`]; the card with its status row gave (51, 56).
const PHONE_GRID: (u16, u16) = (55, 60);
const MORE: &str = "More: float, rename, detach, close, kill";
const MUTATING_CELLS: [&str; 4] = ["split right", "split down", "zoom", "new tab"];
const MUTATING_ROWS: [&str; 7] = [
    "Float",
    "Rename pane",
    "Close pane",
    "Rename tab",
    "Rename space",
    "Rename session",
    "Kill session",
];

fn clients() -> Vec<SessionClient> {
    let client = |is_caller, read_only| SessionClient {
        cols: 80,
        rows: 24,
        read_only,
        is_caller,
        attached_unix_s: 0,
    };
    vec![client(true, false), client(false, true)]
}

fn mount(session: &str) -> Phone {
    Phone::mount(session, || {
        expect_mock_sessions_repository().seed_clients_for_tests(session, clients());
    })
}

fn allow_splits() {
    let connection = expect_connection_controller();
    let mut info = connection
        .server_info
        .get_untracked()
        .expect("the mock connect publishes server info");
    info.capabilities.insert(CAP_SPLIT_DIRECTION.to_string());
    connection.server_info.set(Some(info));
}

/// Opens the sheet and waits for the clients answer and the refresh it starts.
fn open(phone: &mut Phone) {
    open_session_sheet(&mut phone.state);
    phone.pump_until("the clients count", |p| {
        p.shows("Tabs")
            && p.root
                .semantics()
                .nodes
                .iter()
                .any(|(_, node)| node.value().is_some_and(|v| v.ends_with("2 clients")))
    });
    phone.settle();
    clear_verb_log_for_tests();
}

fn await_verb(phone: &mut Phone, verb: &str) {
    phone.pump_until(verb, |_| verb_log_for_tests().iter().any(|v| v == verb));
}

fn assert_target(phone: &Phone, label: &str) {
    let bounds = node_by_label(&phone.root, label)
        .and_then(|node| node.bounds())
        .unwrap_or_else(|| panic!("no target labelled {label:?}"));
    assert!(
        bounds.x1 - bounds.x0 >= 44.0 && bounds.y1 - bounds.y0 >= 44.0,
        "{label:?} is under 44pt: {bounds:?}"
    );
}

fn selected(phone: &Phone, label: &str) -> Option<bool> {
    node_by_label(&phone.root, label).and_then(|node| node.is_selected())
}

#[test]
fn the_sheet_draws_the_session_its_tabs_and_the_current_tabs_panes() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    allow_splits();
    open(&mut phone);

    assert!(phone.shows("zellij \u{b7} mock.example \u{b7} 2 clients"));
    assert!(!phone.shows("Space"), "zellij has no spaces");
    assert!(!phone.shows("+ space"));
    for label in ["btop", "lumen-api", "harbor", "devbox", "Panes in devbox"] {
        assert!(phone.shows(label), "no {label:?}");
    }
    assert_eq!(selected(&phone, "devbox"), Some(true));
    assert_eq!(selected(&phone, "btop"), Some(false));
    assert_eq!(selected(&phone, "ed@devbox"), Some(true));
    assert_eq!(selected(&phone, "ed@devbox zsh"), Some(false));
    for label in ["btop", "devbox", "ed@devbox", "ed@devbox zsh", MORE] {
        assert_target(&phone, label);
    }
    for label in MUTATING_CELLS {
        assert_target(&phone, label);
    }
}

#[test]
fn only_the_current_space_and_tab_chips_are_reported_selected() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(HERDR);
    open(&mut phone);

    let chips: Vec<(String, Option<bool>)> = phone
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Tab)
        .map(|(_, node)| {
            let label = node.label().unwrap_or_default().to_string();
            (label, node.is_selected())
        })
        .collect();
    let current: Vec<&str> = chips
        .iter()
        .filter(|(_, selected)| *selected == Some(true))
        .map(|(label, _)| label.as_str())
        .collect();
    assert_eq!(current.len(), 2, "one space and one tab: {chips:?}");
    assert_eq!(current[0], "forgekit");
    for (label, selected) in &chips {
        let expected = current.contains(&label.as_str());
        assert_eq!(*selected, Some(expected), "{label:?}: {chips:?}");
    }
    for label in ["zelli_mobile", "+ space"] {
        assert_eq!(selected(&phone, label), Some(false), "{label:?}");
    }
}

#[test]
fn a_tab_chip_moves_to_its_tab_with_one_tick_and_the_sheet_stays() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    open(&mut phone);
    let over = phone.depth();
    use_recording_feedback_for_tests();

    phone.tap("btop");
    await_verb(&mut phone, "go_to_tab:1");
    phone.pump_until("btop current", |p| selected(p, "btop") == Some(true));

    assert_eq!(recorded_feedback_for_tests(), [HapticFeedback::Selection]);
    assert_eq!(phone.depth(), over, "the sheet stays up");
    assert!(phone.shows("Panes in btop"));
}

#[test]
fn a_pane_row_focuses_its_pane_and_the_sheet_closes() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    let rest = phone.depth();
    open(&mut phone);

    phone.tap("ed@devbox zsh");
    await_verb(&mut phone, "focus_pane:41");
    phone.pump_for(Duration::from_millis(400));
    phone.settle();

    assert_eq!(phone.depth(), rest);
}

#[test]
fn each_action_cell_records_its_verb_or_opens_its_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    allow_splits();
    let rest = phone.depth();

    for (cell, verb) in [
        ("split right", "split_pane:right"),
        ("split down", "split_pane:down"),
        ("zoom", "toggle_pane_fullscreen:40:false"),
    ] {
        open(&mut phone);
        phone.tap(cell);
        await_verb(&mut phone, verb);
        phone.settle();
        assert_eq!(phone.depth(), rest, "{cell} closes the sheet");
        // A create holds its single-flight claim until the layout has settled.
        phone.pump_for(Duration::from_millis(800));
    }

    open(&mut phone);
    phone.tap("new tab");
    assert!(phone.shows("New tab"), "the dialog is up");
    assert_eq!(phone.depth(), rest + 1, "over the terminal, not the sheet");
}

#[test]
fn each_more_row_records_its_verb_or_opens_its_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    let rest = phone.depth();

    for (row, verb) in [
        ("Float", "toggle_pane_floating:40"),
        ("Close pane", "close_pane:40"),
    ] {
        open(&mut phone);
        phone.tap(MORE);
        phone.tap(row);
        await_verb(&mut phone, verb);
        phone.settle();
        assert_eq!(phone.depth(), rest, "{row} closes the sheet");
    }

    for (row, dialog) in [
        ("Rename pane", "Rename pane"),
        ("Rename tab", "Rename tab"),
        ("Rename session", "Rename session"),
        ("Kill session", "Kill session?"),
    ] {
        open(&mut phone);
        phone.tap(MORE);
        assert_target(&phone, row);
        phone.tap(row);
        assert!(phone.shows(dialog), "{row} opens {dialog:?}");
        assert_eq!(phone.depth(), rest + 1);
        phone.tap("Cancel");
        assert_eq!(phone.depth(), rest);
    }
}

#[test]
fn next_pane_keeps_the_sheet_and_back_returns_to_the_first_page() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    open(&mut phone);
    let over = phone.depth();

    phone.tap(MORE);
    assert_target(&phone, "Back");
    phone.tap("Next pane");
    await_verb(&mut phone, "focus_pane:41");
    assert_eq!(phone.depth(), over);

    phone.tap("Back");
    assert!(phone.shows("Actions"));
}

#[test]
fn immersive_and_detach_close_the_sheet_and_act_on_the_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    let rest = phone.depth();

    open(&mut phone);
    phone.tap(MORE);
    phone.tap("Immersive mode");
    assert!(app_nav().bar().fullscreen);
    assert_eq!(phone.depth(), rest);

    open(&mut phone);
    phone.tap(MORE);
    phone.tap("Detach");
    phone.pump_until("the detach toast", |_| {
        muxr::ui::toasts::app_toasts()
            .pending_untracked()
            .iter()
            .any(|m| m == "detached")
    });
    assert_eq!(phone.depth(), rest);
}

#[test]
fn a_confirmed_kill_removes_the_session() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    let sessions = expect_sessions_repository();
    open(&mut phone);

    phone.tap(MORE);
    phone.tap("Kill session");
    phone.tap("Kill");
    phone.pump_until("the kill", |_| !listed(&sessions, SEEDED_DEV_ID));
}

fn listed(sessions: &SharedSessionsRepository, id: &str) -> bool {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a current-thread runtime")
        .block_on(sessions.list_sessions())
        .expect("the mock lists")
        .iter()
        .any(|session| session.id == id)
}

#[test]
fn the_clients_row_counts_and_lists_the_seeded_clients() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    open(&mut phone);

    phone.tap(MORE);
    assert!(phone.shows("2 attached"));
    phone.tap("Clients");

    for text in ["this device", "other device", "view only"] {
        assert!(phone.shows(text), "no {text:?}");
    }
}

#[test]
fn herdr_offers_spaces_and_hides_what_it_refuses() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(HERDR);
    allow_splits();
    let rest = phone.depth();
    open(&mut phone);

    assert!(phone.shows("herdr \u{b7} mock.example \u{b7} 2 clients"));
    assert!(phone.shows("Space"));
    assert_eq!(selected(&phone, "forgekit"), Some(true));
    assert_target(&phone, "quill");
    assert_target(&phone, "+ space");
    assert!(!phone.shows("zoom"), "one pane per attach");

    phone.tap(MORE);
    assert!(phone.shows("Rename space"));
    assert!(!phone.shows("Kill session"));
    assert!(!phone.shows("Float"));
    phone.tap("Rename space");
    assert!(phone.shows("Rename space"));
    assert_eq!(phone.depth(), rest + 1);
    phone.tap("Cancel");

    open(&mut phone);
    phone.tap("+ space");
    assert!(phone.shows("New space"));
    phone.tap("Cancel");

    open(&mut phone);
    phone.tap("zelli_mobile");
    await_verb(&mut phone, "switch_space:zelli_mobile");
}

#[test]
fn a_read_only_connection_is_offered_nothing_that_mutates() {
    let _g = serial();
    let _ambient = setup();
    for session in [SEEDED_DEV_ID, HERDR] {
        let mut phone = mount(session);
        allow_splits();
        expect_connection_controller().is_read_only.set(true);
        open(&mut phone);

        assert!(!phone.shows("Actions"));
        assert!(!phone.shows("+ space"));
        for label in MUTATING_CELLS {
            assert!(!phone.shows(label), "{session}: {label:?}");
        }
        phone.tap(MORE);
        for label in MUTATING_ROWS {
            assert!(!phone.shows(label), "{session}: {label:?}");
        }
        for label in ["Next pane", "Clients", "Immersive mode", "Detach"] {
            assert!(phone.shows(label), "{session}: no {label:?}");
        }
    }
}

#[test]
fn an_orphaned_sheet_does_nothing_and_does_not_panic() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    open_session_sheet(&mut phone.state);
    phone.frame();
    clear_verb_log_for_tests();

    phone.unmount_page();
    phone.pump_for(Duration::from_millis(400));

    assert!(debug_controller().is_none());
    assert!(!phone.shows("Tabs"), "the body is empty without its page");
    assert!(verb_log_for_tests().is_empty());
}

#[test]
fn a_kill_confirmed_after_the_page_left_kills_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    let sessions = expect_sessions_repository();
    open(&mut phone);
    phone.tap(MORE);
    phone.tap("Kill session");

    phone.unmount_page();
    phone.tap("Kill");
    phone.pump_for(Duration::from_millis(400));

    assert!(listed(&sessions, SEEDED_DEV_ID));
}

/// Rex follows the tab its ack names; the mock refuses the create, so this one appends it.
struct CreatingTabs(SharedTerminalRepository);

#[clean_signals::async_trait]
impl TerminalRepository for CreatingTabs {
    async fn list_spaces(&self) -> Result<Vec<Space>, AppFailure> {
        self.0.list_spaces().await
    }
    async fn list_tabs(&self) -> Result<Vec<TabEntry>, AppFailure> {
        self.0.list_tabs().await
    }
    async fn list_tabs_in_space(&self, space_id: &str) -> Result<Vec<TabEntry>, AppFailure> {
        self.0.list_tabs_in_space(space_id).await
    }
    /// The appended tab has no transcript of its own.
    async fn tab_lines(&self, _key: String) -> Result<Vec<TermLine>, AppFailure> {
        self.0.tab_lines("devbox".to_string()).await
    }
    async fn switch_space(&self, space_id: String) -> Result<(), AppFailure> {
        self.0.switch_space(space_id).await
    }
    async fn go_to_tab(&self, tab_id: u64) -> Result<(), AppFailure> {
        self.0.go_to_tab(tab_id).await
    }
    async fn detach_session(&self, id: String) -> Result<(), AppFailure> {
        self.0.detach_session(id).await
    }
    async fn focus_pane(&self, pane_id: u32, is_plugin: bool) -> Result<(), AppFailure> {
        self.0.focus_pane(pane_id, is_plugin).await
    }
    async fn new_tab(&self, _name: String) -> Result<Created, AppFailure> {
        add_test_tab("fresh");
        let tabs = self.0.list_tabs().await?;
        let id = tabs
            .iter()
            .find(|tab| tab.key == "fresh")
            .map(|tab| tab.tab_id.to_string())
            .unwrap_or_default();
        Ok(Created::Followed(id))
    }
}

#[test]
fn the_tab_marked_current_after_a_new_tab_is_the_new_one() {
    let _g = serial();
    let _ambient = setup();
    clear_test_tabs();
    let mut phone = Phone::mount(REX, || {
        expect_mock_sessions_repository().seed_clients_for_tests(REX, clients());
        let creating: SharedTerminalRepository =
            Arc::new(CreatingTabs(expect_terminal_repository()));
        provide_context::<SharedTerminalRepository>(creating);
    });
    open(&mut phone);
    phone.tap("new tab");
    phone.tap("Create");
    phone.pump_until("the new tab", |_| {
        debug_controller().is_some_and(|c| c.active_tab.get_untracked() == "fresh")
    });

    open(&mut phone);
    assert_eq!(selected(&phone, "fresh"), Some(true));
    assert_eq!(selected(&phone, "devbox"), Some(false));
    clear_test_tabs();
}

fn unfold(phone: &mut Phone) {
    reprovide_metrics(metrics_at(900.0, 900.0));
    phone.settle();
    phone.pump_for(Duration::from_millis(100));
    phone.settle();
}

#[test]
fn unfolding_to_a_tablet_window_closes_the_sheet_on_every_page() {
    let _g = serial();
    let _ambient = setup();
    for pages in [&[][..], &[MORE][..], &[MORE, "Clients"][..]] {
        let mut phone = mount(SEEDED_DEV_ID);
        let rest = phone.depth();
        open(&mut phone);
        for page in pages {
            phone.tap(page);
        }
        assert_eq!(phone.depth(), rest + 1);

        unfold(&mut phone);

        assert_eq!(phone.depth(), rest, "{pages:?}");
        phone.unmount_page();
    }
}

#[test]
fn unfolding_to_a_tablet_window_closes_the_dialog_the_sheet_opened() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    let rest = phone.depth();
    open(&mut phone);
    phone.tap(MORE);
    phone.tap("Rename session");
    assert_eq!(phone.depth(), rest + 1, "the dialog is up");

    unfold(&mut phone);

    assert_eq!(phone.depth(), rest);
    assert!(!phone.shows("Cancel"));
}

#[test]
fn a_dialog_dismissed_on_the_phone_leaves_later_overlays_alone_on_unfold() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    let rest = phone.depth();
    open(&mut phone);
    phone.tap("new tab");
    phone.tap("Cancel");
    assert_eq!(phone.depth(), rest);
    phone
        .nav
        .push(|| any(SizedBox::<AppState>(Some(1.0), Some(1.0))));
    phone.settle();

    unfold(&mut phone);

    assert_eq!(phone.depth(), rest + 1, "not the sheet's to close");
}

#[test]
fn a_dialog_answered_after_the_page_left_does_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    open(&mut phone);
    phone.tap(MORE);
    phone.tap("Rename tab");

    phone.unmount_page();
    phone.tap("Save");
    phone.pump_for(Duration::from_millis(400));

    let log = verb_log_for_tests();
    assert!(!log.iter().any(|v| v.starts_with("rename")), "{log:?}");
}

const READ_ONLY_LINE: &str =
    "Read-only session \u{2014} reconnect with a read-write token to change this";

/// The session's live grid on the phone page, over the fixture replay.
fn mount_live() -> Phone {
    let mut phone = mount(SEEDED_DEV_ID);
    debug_controller().expect("mounted").enter_live();
    phone.pump_until("the live pane", |_| debug_live_probe().is_some());
    phone.settle();
    phone
}

/// Columns and rows the grid's last layout gave the emulator.
fn grid() -> (u16, u16) {
    let probe = debug_live_probe().expect("a live pane");
    let emulator = probe.emulator.borrow();
    let (rows, cols) = emulator.screen().size();
    (cols, rows)
}

fn pane_lines(phone: &Phone) -> Vec<String> {
    node_labels(&phone.root)
        .into_iter()
        .filter(|label| label.starts_with("Pane "))
        .collect()
}

#[test]
fn a_lone_pane_has_no_fullscreen_button() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount_live();

    assert!(run_terminal_command(TerminalCommand::ClosePane));
    phone.pump_for(Duration::from_millis(200));
    phone.settle();

    assert!(!phone.shows("Fullscreen"));
    assert_eq!(grid(), PHONE_GRID);
}

#[test]
fn two_panes_draw_no_title_lines_and_the_terminal_keeps_every_row() {
    let _g = serial();
    let _ambient = setup();
    let phone = mount_live();

    assert!(pane_lines(&phone).is_empty(), "{:?}", pane_lines(&phone));
    assert!(!phone.shows("Fullscreen"));
    assert_eq!(grid(), PHONE_GRID);
}

#[test]
fn each_link_state_shows_its_band_under_the_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount_live();
    let link = debug_controller().expect("mounted").link;

    link.set(Some(LinkStatus::Reconnecting));
    phone.settle();
    assert!(phone.shows("Reconnecting to mock.example"));
    assert!(phone.shows("the last frame stays readable"));
    assert!(!phone.shows("Retry") && !phone.shows("Back to sessions"));

    link.set(Some(LinkStatus::Disconnected));
    phone.settle();
    assert!(phone.shows("Disconnected from mock.example"));
    assert!(phone.shows("Retry"));

    link.set(Some(LinkStatus::Closed));
    phone.settle();
    assert!(phone.shows("This session has ended"));
    assert!(phone.shows("Back to sessions"));
    assert!(!phone.shows("Retry"));

    link.set(Some(LinkStatus::Connected));
    phone.settle();
    assert!(!phone.shows("This session has ended"));
    assert_eq!(grid(), PHONE_GRID, "the band gave its rows back");
}

#[test]
fn a_read_only_phone_shows_the_band_and_an_inert_key_rail() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount_live();
    assert!(!phone.shows(MUX_KEY), "no rail with the keyboard down");

    expect_connection_controller().is_read_only.set(true);
    phone.settle();

    assert!(phone.shows("view only"));
    assert!(phone.shows(READ_ONLY_LINE));
    let rest = phone.depth();
    let swipe_from = phone.point(MUX_KEY);
    let tab = debug_controller()
        .expect("mounted")
        .active_tab
        .get_untracked();
    phone.tap(MUX_KEY);
    assert_eq!(phone.depth(), rest, "the mux key opens nothing");
    for (phase, x) in [
        (PointerPhase::Down, swipe_from.x),
        (PointerPhase::Move, swipe_from.x - 60.0),
        (PointerPhase::Up, swipe_from.x - 60.0),
    ] {
        phone.root.event(
            &mut phone.state,
            &pointer(phase, Point::new(x, swipe_from.y)),
        );
    }
    phone.settle();
    assert_eq!(
        debug_controller()
            .expect("mounted")
            .active_tab
            .get_untracked(),
        tab,
        "and swipes nowhere"
    );
}

#[test]
fn immersive_controls_sit_below_a_link_band_and_leave_its_button_free() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount_live();
    assert!(run_terminal_command(TerminalCommand::ToggleImmersive));
    debug_controller()
        .expect("mounted")
        .link
        .set(Some(LinkStatus::Disconnected));
    phone.settle();

    let retry = phone.point("Retry");
    let exit = phone.point("Exit fullscreen");
    assert!(exit.y > retry.y + 22.0, "{exit:?} under {retry:?}");
}

/// Lets a call through only once the test says so.
type Gate = Arc<Notify>;

struct HeldKill(SharedSessionsRepository, Gate);

#[clean_signals::async_trait]
impl SessionsRepository for HeldKill {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        self.0.list_sessions().await
    }
    async fn create_session(&self, params: CreateSessionParams) -> Result<Session, AppFailure> {
        self.0.create_session(params).await
    }
    async fn rename_session(&self, request: RenameRequest) -> Result<Session, AppFailure> {
        self.0.rename_session(request).await
    }
    async fn kill_session(&self, id: String) -> Result<(), AppFailure> {
        self.1.notified().await;
        self.0.kill_session(id).await
    }
    async fn list_agents(&self, id: String) -> Result<Vec<SessionAgent>, AppFailure> {
        self.0.list_agents(id).await
    }
    async fn list_clients(&self, id: String) -> Result<Vec<SessionClient>, AppFailure> {
        self.0.list_clients(id).await
    }
}

struct HeldDetach(SharedTerminalRepository, Gate);

#[clean_signals::async_trait]
impl TerminalRepository for HeldDetach {
    async fn list_spaces(&self) -> Result<Vec<Space>, AppFailure> {
        self.0.list_spaces().await
    }
    async fn list_tabs(&self) -> Result<Vec<TabEntry>, AppFailure> {
        self.0.list_tabs().await
    }
    async fn tab_lines(&self, key: String) -> Result<Vec<TermLine>, AppFailure> {
        self.0.tab_lines(key).await
    }
    async fn switch_space(&self, space_id: String) -> Result<(), AppFailure> {
        self.0.switch_space(space_id).await
    }
    async fn go_to_tab(&self, tab_id: u64) -> Result<(), AppFailure> {
        self.0.go_to_tab(tab_id).await
    }
    async fn detach_session(&self, id: String) -> Result<(), AppFailure> {
        self.1.notified().await;
        self.0.detach_session(id).await
    }
}

/// The routed phone terminal on `dev`, its kill and detach each waiting for their gate.
fn mount_held(kill: &Gate, detach: &Gate) -> Phone {
    let (kill, detach) = (Arc::clone(kill), Arc::clone(detach));
    Phone::mount_routed(SEEDED_DEV_ID, move || {
        expect_mock_sessions_repository().seed_clients_for_tests(SEEDED_DEV_ID, clients());
        let sessions: SharedSessionsRepository =
            Arc::new(HeldKill(expect_sessions_repository(), kill));
        provide_context::<SharedSessionsRepository>(sessions);
        let terminal: SharedTerminalRepository =
            Arc::new(HeldDetach(expect_terminal_repository(), detach));
        provide_context::<SharedTerminalRepository>(terminal);
    })
}

fn confirm_kill(phone: &mut Phone) {
    open(phone);
    phone.tap(MORE);
    phone.tap("Kill session");
    phone.tap("Kill");
}

/// Releases the held kill and waits past the server's answer for what it does to the pages.
fn land_kill(phone: &mut Phone, gate: &Gate) {
    let repository: SharedSessionsRepository = expect_mock_sessions_repository();
    gate.notify_one();
    phone.pump_until("the kill", |_| !listed(&repository, SEEDED_DEV_ID));
    phone.pump_for(Duration::from_millis(400));
    phone.settle();
}

#[test]
fn a_landed_kill_leaves_the_terminal() {
    let _g = serial();
    let _ambient = setup();
    let (kill, detach) = (Gate::default(), Gate::default());
    let mut phone = mount_held(&kill, &detach);
    confirm_kill(&mut phone);
    assert_eq!(mounted_controllers_for_tests().len(), 1);

    land_kill(&mut phone, &kill);

    assert!(mounted_controllers_for_tests().is_empty());
}

#[test]
fn a_kill_that_lands_under_another_terminal_leaves_it_alone() {
    let _g = serial();
    let _ambient = setup();
    let (kill, detach) = (Gate::default(), Gate::default());
    let mut phone = mount_held(&kill, &detach);
    confirm_kill(&mut phone);

    app_nav().push(&format!("/terminal?session={HERDR}"));
    phone.pump_until("the second terminal", |_| {
        mounted_controllers_for_tests().len() == 2
    });
    phone.settle();
    land_kill(&mut phone, &kill);

    let mounted = mounted_controllers_for_tests();
    assert_eq!(mounted.len(), 2);
    assert_eq!(mounted[1].session_id().as_deref(), Some(HERDR));
}

#[test]
fn a_kill_that_lands_under_an_overlay_leaves_the_pages_alone() {
    let _g = serial();
    let _ambient = setup();
    let (kill, detach) = (Gate::default(), Gate::default());
    let mut phone = mount_held(&kill, &detach);
    confirm_kill(&mut phone);
    let rest = phone.depth();

    phone
        .nav
        .push(|| any(SizedBox::<AppState>(Some(1.0), Some(1.0))));
    phone.settle();
    land_kill(&mut phone, &kill);

    assert_eq!(phone.depth(), rest + 1);
    assert_eq!(mounted_controllers_for_tests().len(), 1);
}

#[test]
fn a_detach_and_a_kill_in_flight_together_leave_once() {
    let _g = serial();
    let _ambient = setup();
    let (kill, detach) = (Gate::default(), Gate::default());
    let mut phone = mount_held(&kill, &detach);
    confirm_kill(&mut phone);
    open(&mut phone);
    phone.tap(MORE);
    phone.tap("Detach");

    land_kill(&mut phone, &kill);
    assert_eq!(
        mounted_controllers_for_tests().len(),
        1,
        "the detach already has the page"
    );

    detach.notify_one();
    phone.pump_until("the detach", |_| mounted_controllers_for_tests().is_empty());
}

#[test]
fn a_kill_forgets_the_sessions_recency_for_this_server() {
    let _g = serial();
    let _ambient = setup();
    let list: Rc<RefCell<Option<Arc<SessionsController>>>> = Rc::default();
    let offered = Rc::clone(&list);
    let mut phone = Phone::mount(SEEDED_DEV_ID, move || {
        expect_mock_sessions_repository().seed_clients_for_tests(SEEDED_DEV_ID, clients());
        let controller = Arc::new(SessionsController::new(expect_sessions_repository()));
        offer_page_sessions(ShellSessions {
            controller: Arc::clone(&controller),
            connection: expect_connection_controller(),
        });
        *offered.borrow_mut() = Some(controller);
    });
    let list = list.borrow().clone().expect("offered");
    let loading = Arc::clone(&list);
    spawn_local(async move { loading.refresh().await });
    phone.pump_until("the list", |_| list.loaded.get_untracked());
    phone.settle();
    let endpoint = expect_connection_controller()
        .server_info
        .get_untracked()
        .expect("connected")
        .endpoint;
    note_session_opened(&endpoint, SEEDED_DEV_ID);
    note_session_opened(&endpoint, HERDR);
    phone.settle();
    let store = expect_mock_recency_repository();
    let stored = || -> Vec<String> {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a current-thread runtime")
            .block_on(store.load(&endpoint))
            .into_iter()
            .map(|entry| entry.session_id)
            .collect()
    };
    assert!(stored().iter().any(|id| id == SEEDED_DEV_ID));
    assert!(list.recency.get_untracked().contains_key(SEEDED_DEV_ID));

    confirm_kill(&mut phone);
    phone.pump_until("the entry to leave", |_| {
        !stored().iter().any(|id| id == SEEDED_DEV_ID)
    });

    assert!(stored().iter().any(|id| id == HERDR));
    assert!(!list.recency.get_untracked().contains_key(SEEDED_DEV_ID));
    leave_page_sessions(&list);
}

/// Ends the attached stream on a gone pane, as the live pump would.
fn lose_the_pane(phone: &mut Phone) {
    let controller = debug_controller().expect("mounted");
    assert!(controller.mirror_link(LinkStatus::Connected, Some("c-1".to_string())));
    controller.mirror_link(LinkStatus::PaneGone, Some("c-1".to_string()));
    phone.settle();
    assert!(controller.is_pane_gone());
}

#[test]
fn with_the_pane_gone_a_space_chip_attaches_a_pane_of_that_space() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(HERDR);
    lose_the_pane(&mut phone);
    open(&mut phone);
    let controller = debug_controller().expect("mounted");

    phone.tap("zelli_mobile");
    phone.pump_until("the revive", |_| {
        controller.revive_requests.get_untracked() == 1
    });
    phone.settle();

    let target = controller.resume_slot().target();
    assert_eq!(target.space_id.as_deref(), Some("zelli_mobile"));
    assert!(target.pane_id.is_some(), "{target:?}");
    assert_eq!(selected(&phone, "zelli_mobile"), Some(true));
    let toasts = muxr::ui::toasts::app_toasts().pending_untracked();
    assert!(
        !toasts.iter().any(|m| m == "Pick a pane first."),
        "{toasts:?}"
    );
    assert!(
        !verb_log_for_tests()
            .iter()
            .any(|v| v.starts_with("switch_space"))
    );
}

fn waiting_in(space: &str) -> SessionAgent {
    SessionAgent {
        pane_id: 7,
        tab_position: Some(0),
        space_id: Some(space.to_string()),
        space_name: Some(space.to_string()),
        tab_name: "app".to_string(),
        kind: "claude".to_string(),
        name: None,
        display_kind: None,
        status: AgentStatus::Blocked,
        title: None,
        summary: None,
        change_seq: 7,
        state_since_unix_s: None,
    }
}

#[test]
fn open_on_a_view_only_attach_stays_view_only_in_another_space() {
    let _g = serial();
    let _ambient = setup();
    let list: Rc<RefCell<Option<Arc<SessionsController>>>> = Rc::default();
    let offered = Rc::clone(&list);
    let location = format!("{SEEDED_HERDR_ID}&view=only");
    let mut phone = Phone::mount_routed(&location, move || {
        let sessions = expect_mock_sessions_repository();
        sessions.seed_agent_rows_for_tests(SEEDED_HERDR_ID, vec![waiting_in("zelli_mobile")]);
        sessions.seed_agents_for_tests(SEEDED_HERDR_ID, Some(one_blocked()));
        let controller = Arc::new(SessionsController::new(expect_sessions_repository()));
        offer_page_sessions(ShellSessions {
            controller: Arc::clone(&controller),
            connection: expect_connection_controller(),
        });
        *offered.borrow_mut() = Some(controller);
    });
    assert!(debug_controller().expect("mounted").is_view_only());
    let list = list.borrow().clone().expect("offered");
    let loading = Arc::clone(&list);
    spawn_local(async move { loading.refresh().await });
    let pill = |p: &Phone| {
        node_labels(&p.root)
            .into_iter()
            .find(|label| label.contains("need"))
    };
    phone.pump_until("the pill", |p| pill(p).is_some());
    let label = pill(&phone).expect("a pill");
    phone.tap(&label);
    let open_card = |p: &Phone| {
        node_labels(&p.root)
            .into_iter()
            .find(|label| label.starts_with("Open "))
    };
    phone.pump_until("the card", |p| open_card(p).is_some());
    let label = open_card(&phone).expect("a card");
    phone.tap(&label);
    phone.pump_until("the other space's terminal", |_| {
        mounted_controllers_for_tests().len() == 2
    });

    assert_eq!(app_nav().param("space").as_deref(), Some("zelli_mobile"));
    assert!(mounted_controllers_for_tests()[1].is_view_only());
    leave_page_sessions(&list);
}

/// Whether an icon is painted in the leading slot of the row labelled `label`.
fn leads_with_icon(phone: &mut Phone, label: &str) -> bool {
    let row = node_by_label(&phone.root, label)
        .and_then(|node| node.bounds())
        .unwrap_or_else(|| panic!("no row labelled {label:?}"));
    let mut scene = RecScene::default();
    phone.root.paint(&mut scene, ms(1e9));
    scene.paths.iter().any(|(origin, size)| {
        (origin.x - row.x0 - 10.0).abs() < 0.5
            && (row.y0..row.y1).contains(&origin.y)
            && size.width <= 18.0
    })
}

#[test]
fn every_more_row_paints_an_icon_ahead_of_its_label() {
    let _g = serial();
    let _ambient = setup();
    let mut phone = mount(SEEDED_DEV_ID);
    open(&mut phone);
    phone.tap(MORE);

    for row in [
        "Float",
        "Next pane",
        "Rename pane",
        "Close pane",
        "Rename tab",
        "Clients",
        "Immersive mode",
        "Rename session",
        "Detach",
        "Kill session",
    ] {
        assert!(leads_with_icon(&mut phone, row), "{row}");
    }
}

fn one_blocked() -> AgentSummary {
    AgentSummary {
        total: 1,
        blocked: 1,
        done: 0,
        working: 0,
        idle: 0,
        unknown: 0,
        kinds: vec!["claude".to_string()],
    }
}
