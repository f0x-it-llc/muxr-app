//! The session sheet over a mounted phone terminal page: what it draws from the controller's
//! state, what each entry does, and what a read-only or orphaned sheet refuses.

use std::sync::Arc;
use std::time::Duration;

use frust::{GetUntracked, HapticFeedback, Set, SizedBox, any, provide_context};

use muxr::AppState;

use muxr::connection::{CAP_SPLIT_DIRECTION, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_DEV_ID;
use muxr::features::sessions::di::{
    SharedSessionsRepository, expect_mock_sessions_repository, expect_sessions_repository,
};
use muxr::features::sessions::domain::entities::SessionClient;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    add_test_tab, clear_test_tabs, clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::di::{SharedTerminalRepository, expect_terminal_repository};
use muxr::features::terminal::domain::entities::{Space, TabEntry, TermLine};
use muxr::features::terminal::domain::repositories::{Created, TerminalRepository};
use muxr::features::terminal::presentation::pages::{debug_controller, open_session_sheet};
use muxr::routes::app_nav;
use muxr::ui::feedback::{recorded_feedback_for_tests, use_recording_feedback_for_tests};

mod support;
use support::terminal::Phone;
use support::{metrics_at, node_by_label, reprovide_metrics, serial, setup};

const HERDR: &str = "herdr:work";
const REX: &str = "rex:6f1c2a9e-3b4d-4e5f-8a7b-9c0d1e2f3a4b";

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
