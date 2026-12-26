//! The needs-you views, mounted headless one at a time: what they show, what a tap reports and the
//! bytes an answer key sends through the mock terminal repository.

use std::sync::Arc;
use std::time::{Duration, Instant};

use frust::{AnyView, GetUntracked, HapticFeedback, SizedBox, Update, any, spawn_local};
use frust_core::RenderRoot;
use frust_core::accesskit::{Action, Role};
use frust_reactive::{Owner, ReactiveRuntime};
use frust_text::TextContext;
use kurbo::Rect;

use muxr::connection::{
    CAP_PANE_TEXT, ConnectTarget, ServerInfo, TrustMode, provide_connection_controller,
};
use muxr::features::attention::di::{
    AttentionController, CardActions, PanePreview, QuickReply, WaitingAgent, WaitingElsewhere,
    answer_row, expect_attention_controller, needs_you_body, needs_you_card, needs_you_pill,
    needs_you_rows,
};
use muxr::features::connect::domain::entities::epoch_millis;
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::di::{SessionsController, ShellSessions, expect_sessions_repository};
use muxr::features::sessions::domain::entities::SessionBackend;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_pane_text_for_tests, clear_verb_log_for_tests, refuse_pane_writes_for_tests,
    seed_pane_text_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::domain::entities::PaneText;
use muxr::ui::feedback::{recorded_feedback_for_tests, use_recording_feedback_for_tests};
use muxr::ui::palette::Palette;

mod support;
use support::{
    EPSILON, RecScene, frame, node_by_label, node_center_by_label, node_labels, node_values,
    rounded_in, serial, setup, tap,
};

const DEADLINE: Duration = Duration::from_secs(5);
/// The popover adapter's width cap less its panel padding.
const POPOVER_BODY: f64 = 316.0;
const NUMBERED: [&str; 4] = ["Send 1", "Send 2", "Send 3", "Send esc"];
const YES_NO: [&str; 2] = ["Send y", "Send n"];

#[derive(Default)]
struct State {
    opened: Vec<String>,
    switched: Vec<String>,
    replied: Vec<&'static str>,
    taps: u32,
}

type Logic = Box<dyn FnMut(&mut State) -> AnyView<State>>;

struct Harness {
    root: RenderRoot<State, AnyView<State>>,
    logic: Logic,
    state: State,
    tcx: TextContext,
}

impl Harness {
    fn mount(view: impl Fn() -> AnyView<State> + 'static) -> Harness {
        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut h = Harness {
            root,
            logic: Box::new(move |_| view()),
            state: State::default(),
            tcx: TextContext::new(),
        };
        h.frame();
        h
    }

    fn frame(&mut self) -> RecScene {
        frame(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
        )
    }

    fn tap(&mut self, label: &str) {
        let at = node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", node_labels(&self.root)));
        tap(&mut self.root, &mut self.state, at);
        self.frame();
    }

    fn bounds(&self, label: &str) -> Rect {
        let b = node_by_label(&self.root, label)
            .and_then(|node| node.bounds())
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", node_labels(&self.root)));
        Rect::new(b.x0, b.y0, b.x1, b.y1)
    }

    fn hint(&self, label: &str) -> String {
        let node = node_by_label(&self.root, label).expect("the node");
        assert_eq!(node.role(), Role::Button, "{label}");
        assert!(node.supports_action(Action::Click), "{label}");
        node.description().unwrap_or_default().to_string()
    }

    fn keys(&self) -> Vec<String> {
        let labels = node_labels(&self.root).into_iter();
        labels.filter(|l| l.starts_with("Send ")).collect()
    }

    fn texts(&self) -> Vec<String> {
        let mut texts = node_values(&self.root);
        texts.extend(node_labels(&self.root));
        texts
    }

    fn shows(&self, text: &str) -> bool {
        self.texts().iter().any(|value| value == text)
    }

    fn is_empty(&self) -> bool {
        self.texts().is_empty()
    }
}

fn shown(view: Option<impl frust::View<State>>) -> AnyView<State> {
    view.map_or_else(|| any(SizedBox::<State>(None, None)), any)
}

fn ago(secs: u64) -> Option<u64> {
    Some(epoch_millis().unsigned_abs() / 1_000 - secs)
}

fn waiting(pane: u32, name: &str) -> WaitingAgent {
    WaitingAgent {
        key: format!("s#{pane}"),
        session_id: "s".to_string(),
        session_name: "herdr".to_string(),
        backend: SessionBackend::Herdr,
        space_id: None,
        tab: Some(0),
        tab_name: "work".to_string(),
        pane_id: pane,
        kind: "claude".to_string(),
        agent_name: Some(name.to_string()),
        summary: Some("asks to edit muxr.proto".to_string()),
        change_seq: 1,
        state_since_unix_s: ago(125),
        preview: PanePreview::Unsupported,
        replies: vec![QuickReply::ONE, QuickReply::TWO, QuickReply::ESC],
    }
}

fn lines(of: &[&str]) -> PanePreview {
    PanePreview::Lines(of.iter().map(|line| line.to_string()).collect())
}

fn elsewhere() -> WaitingElsewhere {
    WaitingElsewhere {
        endpoint: "studio.lan:7777".to_string(),
        label: "studio".to_string(),
        blocked: 2,
        age: "2h ago".to_string(),
    }
}

fn mount_rows(items: Vec<WaitingAgent>, others: Vec<WaitingElsewhere>) -> Harness {
    Harness::mount(move || {
        shown(needs_you_rows(
            &items,
            &others,
            |state: &mut State, item| state.opened.push(item.title()),
            |state: &mut State, endpoint| state.switched.push(endpoint.to_string()),
        ))
    })
}

fn actions(attention: &Arc<AttentionController>) -> CardActions<State> {
    CardActions::new(attention, "devbox", |state: &mut State, item| {
        state.opened.push(item.title())
    })
}

/// A controller for views whose keys are only looked at.
fn idle_attention() -> Arc<AttentionController> {
    muxr::features::terminal::di::provide();
    muxr::features::attention::di::provide();
    expect_attention_controller()
}

fn mount_card(item: WaitingAgent) -> Harness {
    let actions = actions(&idle_attention());
    Harness::mount(move || any(needs_you_card(&item, &actions)))
}

fn mount_answers(attention: &Arc<AttentionController>, item: WaitingAgent) -> Harness {
    let attention = Arc::clone(attention);
    Harness::mount(move || {
        shown(answer_row(&attention, &item, |state: &mut State, reply| {
            state.replied.push(reply.label)
        }))
    })
}

struct Rig {
    attention: Arc<AttentionController>,
    sessions: ShellSessions,
    ambient: Owner,
}

impl Rig {
    /// Connected and listed once, with `prompt` read from the seeded agent's pane.
    fn new(prompt: &[&str], server: impl FnOnce(&mut ServerInfo)) -> Rig {
        let ambient = setup();
        refuse_pane_writes_for_tests(false);
        clear_pane_text_for_tests();
        clear_verb_log_for_tests();
        use_recording_feedback_for_tests();
        let connection = provide_connection_controller();
        muxr::features::sessions::di::provide();
        muxr::features::terminal::di::provide();
        muxr::features::attention::di::provide();
        seed_pane_text_for_tests(
            0,
            PaneText {
                lines: prompt.iter().map(|line| line.to_string()).collect(),
                cols: 80,
                rows: 24,
                truncated: false,
            },
        );
        let rig = Rig {
            attention: expect_attention_controller(),
            sessions: ShellSessions {
                controller: Arc::new(SessionsController::new(expect_sessions_repository())),
                connection: Arc::clone(&connection),
            },
            ambient,
        };
        connection.connect(ConnectTarget {
            host: "mock.example".to_string(),
            port: 7777,
            trust_mode: TrustMode::System,
            label: "Mock rig".to_string(),
            offer_credential: false,
            token: zeroize::Zeroizing::new(String::new()),
            remember: false,
            fingerprint: None,
        });
        pump_until("the connection", || connection.connected.get_untracked());
        connection.server_info.update(|info| {
            let info = info.as_mut().expect("connected");
            info.capabilities.insert(CAP_PANE_TEXT.to_string());
            server(info);
        });
        let controller = Arc::clone(&rig.sessions.controller);
        spawn_local(async move { controller.refresh_background().await });
        rig.attention.refresh(&rig.sessions.controller);
        pump_until("the waiting agent", || {
            rig.attention.refresh(&rig.sessions.controller);
            !rig.waiting().is_empty()
        });
        rig.attention.load_preview(&rig.waiting()[0]);
        pump_until("the pane lines", || {
            rig.waiting()[0].preview != PanePreview::Unread
        });
        rig
    }

    fn waiting(&self) -> Vec<WaitingAgent> {
        self.attention.waiting(&self.sessions)
    }

    /// The card of the seeded agent, taken from the controller on every build.
    fn mount_card(&self) -> Harness {
        let (attention, sessions) = (Arc::clone(&self.attention), self.sessions.clone());
        Harness::mount(move || {
            let item = attention.waiting(&sessions).remove(0);
            any(needs_you_card(&item, &actions(&attention)))
        })
    }
}

fn pump_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        ReactiveRuntime::get().expect("setup ran").pump_local();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn writes() -> Vec<String> {
    let log = verb_log_for_tests().into_iter();
    log.filter(|entry| entry.starts_with("write_to_pane"))
        .collect()
}

#[test]
fn a_row_shows_its_title_ask_and_age_and_opens_its_own_item() {
    let _g = serial();
    let _ambient = setup();
    let mut quiet = waiting(2, "migrate");
    quiet.summary = None;
    quiet.state_since_unix_s = None;
    let mut h = mount_rows(vec![waiting(1, "reviewer"), quiet], Vec::new());
    assert!(h.shows("NEEDS YOU"), "{:?}", h.texts());
    let first = "Open herdr \u{b7} reviewer";
    let second = "Open herdr \u{b7} migrate";
    assert_eq!(h.hint(first), "asks to edit muxr.proto, 2m");
    assert_eq!(h.hint(second), "needs you");
    assert_eq!(h.bounds(first).height(), 52.0);
    assert_eq!(h.bounds(first).y0, 28.0, "under the sidebar's header");
    h.tap(second);
    h.tap(first);
    assert_eq!(
        h.state.opened,
        ["herdr \u{b7} migrate", "herdr \u{b7} reviewer"]
    );
    assert!(h.state.switched.is_empty());
}

#[test]
fn the_first_needs_you_row_on_the_phone_is_the_tinted_one() {
    let _g = serial();
    let _ambient = setup();
    let items = vec![waiting(1, "reviewer"), waiting(2, "migrate")];
    let mut h = Harness::mount(move || {
        shown(
            needs_you_rows(&items, &[], |_: &mut State, _| {}, |_: &mut State, _| {})
                .map(|rows| rows.phone()),
        )
    });
    let first = h.bounds("Open herdr \u{b7} reviewer");
    let second = h.bounds("Open herdr \u{b7} migrate");
    assert_eq!((first.height(), second.height()), (60.0, 60.0));
    assert_eq!(first.y0, 30.0, "under the phone's header");
    let theme = frust_glyph::baseline();
    let tint = Palette::from_theme(&theme).warning.with_alpha(0.09);
    let tinted = rounded_in(&h.frame(), tint);
    assert_eq!(tinted.len(), 1, "{tinted:?}");
    let (origin, size, radius) = tinted[0];
    assert_eq!((origin.y, size.height, radius), (first.y0, 60.0, 12.0));
}

#[test]
fn an_elsewhere_row_says_how_old_its_count_is_and_switches_to_its_endpoint() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mount_rows(Vec::new(), vec![elsewhere()]);
    let label = "Switch to studio";
    assert_eq!(h.hint(label), "2 waiting \u{b7} as of 2h ago");
    assert_eq!(h.bounds(label).height(), 52.0);
    h.tap(label);
    assert_eq!(h.state.switched, ["studio.lan:7777"]);
    assert!(h.state.opened.is_empty());
}

#[test]
fn no_agents_anywhere_show_no_section() {
    let _g = serial();
    let _ambient = setup();
    assert!(mount_rows(Vec::new(), Vec::new()).is_empty());
}

#[test]
fn a_card_shows_the_last_four_lines_of_a_numbered_prompt_on_the_void_surface() {
    let _g = serial();
    let _ambient = setup();
    let mut item = waiting(1, "reviewer");
    item.preview = lines(&["old", "Edit?", "1. Yes", "2. Always", "3. No", ""]);
    let mut h = mount_card(item);
    for text in [
        "herdr \u{b7} reviewer",
        "devbox \u{b7} 2m",
        "Edit?",
        "1. Yes",
        "2. Always",
        "3. No",
    ] {
        assert!(h.shows(text), "{text}: {:?}", h.texts());
    }
    assert!(!h.shows("old"));
    assert_eq!(h.keys(), NUMBERED);
    for key in NUMBERED.into_iter().chain(["Open herdr \u{b7} reviewer"]) {
        let size = h.bounds(key).size();
        assert!(size.width >= 44.0 && size.height == 44.0, "{key}: {size}");
    }
    let void = Palette::from_theme(&frust_glyph::baseline()).void;
    let blocks = rounded_in(&h.frame(), void);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    assert_eq!(blocks[0].1.height, 4.0 * 17.0 + 16.0);
    h.tap("Open herdr \u{b7} reviewer");
    assert_eq!(h.state.opened, ["herdr \u{b7} reviewer"]);
}

#[test]
fn a_cards_keys_and_open_button_fit_the_popover() {
    let _g = serial();
    let _ambient = setup();
    let actions = actions(&idle_attention());
    let h = Harness::mount(move || {
        let card = needs_you_card(&waiting(1, "reviewer"), &actions);
        any(frust::row().child(SizedBox::<State>(Some(POPOVER_BODY), None).child(card)))
    });
    let open = h.bounds("Open herdr \u{b7} reviewer");
    assert!(open.x1 <= POPOVER_BODY - 12.0 + EPSILON, "{open}");
    assert!(open.x0 >= h.bounds("Send esc").x1, "{open}");
}

#[test]
fn a_long_preview_line_is_cut_not_wrapped() {
    let _g = serial();
    let _ambient = setup();
    let mut item = waiting(1, "reviewer");
    item.preview = lines(&[&"word ".repeat(100)]);
    let void = Palette::from_theme(&frust_glyph::baseline()).void;
    let blocks = rounded_in(&mount_card(item).frame(), void);
    assert_eq!(blocks[0].1.height, 17.0 + 16.0);
}

#[test]
fn a_card_without_lines_has_no_preview_block() {
    let _g = serial();
    let _ambient = setup();
    let void = Palette::from_theme(&frust_glyph::baseline()).void;
    for preview in [PanePreview::Unsupported, PanePreview::Unread, lines(&[])] {
        let mut item = waiting(1, "reviewer");
        item.preview = preview;
        let mut h = mount_card(item);
        assert!(rounded_in(&h.frame(), void).is_empty());
        assert_eq!(h.keys(), NUMBERED);
    }
}

#[test]
fn a_yes_no_card_sends_y_with_one_confirm() {
    let _g = serial();
    let rig = Rig::new(&["Apply it? [y/N]"], |_| {});
    let mut h = rig.mount_card();
    assert_eq!(h.keys(), YES_NO);
    h.tap("Send y");
    pump_until("the write", || !writes().is_empty());
    assert_eq!(
        writes(),
        [format!("write_to_pane:{SEEDED_HERDR_ID}:0:false:79")]
    );
    assert_eq!(recorded_feedback_for_tests(), [HapticFeedback::Light]);
    assert!(h.state.opened.is_empty());
}

#[test]
fn a_numbered_card_sends_the_bytes_of_the_key_tapped() {
    let _g = serial();
    for (key, wire) in NUMBERED.into_iter().zip(["31", "32", "33", "1b"]) {
        let rig = Rig::new(&["1. Yes", "2. No"], |_| {});
        let mut h = rig.mount_card();
        h.tap(key);
        pump_until("the write", || !writes().is_empty());
        assert_eq!(
            writes(),
            [format!("write_to_pane:{SEEDED_HERDR_ID}:0:false:{wire}")]
        );
    }
}

#[test]
fn a_read_only_card_offers_open_and_no_keys() {
    let _g = serial();
    let rig = Rig::new(&["1. Yes"], |info| info.is_read_only = true);
    let mut h = rig.mount_card();
    assert!(h.keys().is_empty());
    assert!(h.shows("1. Yes"));
    h.tap("Open herdr \u{b7} reviewer");
    assert_eq!(h.state.opened.len(), 1);
}

#[test]
fn a_refused_write_takes_the_keys_off_the_card_and_the_answer_row() {
    let _g = serial();
    let rig = Rig::new(&["1. Yes"], |_| {});
    let mut h = rig.mount_card();
    refuse_pane_writes_for_tests(true);
    h.tap("Send 1");
    let request = rig.waiting()[0].peek_request();
    pump_until("the failure", || rig.attention.reply_failed(&request));
    h.frame();
    assert!(h.keys().is_empty());
    assert!(mount_answers(&rig.attention, rig.waiting().remove(0)).is_empty());
}

#[test]
fn the_body_lists_a_card_per_agent_and_the_working_count() {
    let _g = serial();
    let _ambient = setup();
    let attention = idle_attention();
    let mount = |working: u32| {
        let actions = actions(&attention);
        Harness::mount(move || {
            let items = [waiting(1, "reviewer"), waiting(2, "migrate")];
            any(needs_you_body(
                &items,
                working,
                &actions,
                |state: &mut State| state.taps += 1,
            ))
        })
    };
    let mut h = mount(3);
    assert!(h.shows("NEEDS YOU") && h.shows("keys go straight to the pane"));
    assert_eq!(h.keys().len(), 2 * NUMBERED.len());
    h.tap("Open herdr \u{b7} migrate");
    h.tap("3 working, show all agents");
    assert_eq!(h.state.opened, ["herdr \u{b7} migrate"]);
    assert_eq!(h.state.taps, 1);
    let labels = node_labels(&mount(0).root);
    assert!(!labels.iter().any(|label| label.contains("working")));
}

#[test]
fn the_pill_counts_in_both_forms_and_hides_at_zero() {
    let _g = serial();
    let _ambient = setup();
    let mount = |count: usize, wide: bool| {
        Harness::mount(move || {
            let on_tap = |state: &mut State| state.taps += 1;
            any(frust::row::<State>().children(needs_you_pill(count, wide, on_tap)))
        })
    };
    let warning = Palette::from_theme(&frust_glyph::baseline()).warning;
    for wide in [false, true] {
        let mut h = mount(2, wide);
        let size = h.bounds("2 agents need you").size();
        assert!(size.width >= 44.0 && size.height == 44.0, "{size}");
        let faces = rounded_in(&h.frame(), warning.with_alpha(0.10));
        assert_eq!(faces.len(), 1);
        assert_eq!(faces[0].1.height, 32.0);
        h.tap("2 agents need you");
        assert_eq!(h.state.taps, 1);
        assert!(node_labels(&mount(0, wide).root).is_empty());
    }
    let width = |wide| mount(2, wide).bounds("2 agents need you").width();
    assert!(width(true) > width(false));
    assert_eq!(node_labels(&mount(1, true).root), ["1 agent needs you"]);
}

#[test]
fn the_answer_row_sends_and_reports_the_key_tapped() {
    let _g = serial();
    let rig = Rig::new(&["Go? (y/n)"], |_| {});
    let mut h = mount_answers(&rig.attention, rig.waiting().remove(0));
    assert!(h.shows("answer"));
    assert_eq!(h.keys(), YES_NO);
    h.tap("Send n");
    pump_until("the write", || !writes().is_empty());
    assert_eq!(
        writes(),
        [format!("write_to_pane:{SEEDED_HERDR_ID}:0:false:6e")]
    );
    assert_eq!(h.state.replied, ["n"]);
    assert_eq!(recorded_feedback_for_tests(), [HapticFeedback::Light]);
}

#[test]
fn a_key_sends_with_no_ambient_owner_current() {
    let _g = serial();
    let rig = Rig::new(&["Go? (y/n)"], |_| {});
    let mut card = rig.mount_card();
    let mut row = mount_answers(&rig.attention, rig.waiting().remove(0));
    rig.ambient.clone().unset();
    assert!(Owner::current().is_none());
    for h in [&mut card, &mut row] {
        let at = node_center_by_label(&h.root, "Send y").expect("the key");
        tap(&mut h.root, &mut h.state, at);
    }
    assert_eq!(row.state.replied, ["y"]);
    pump_until("the write", || !writes().is_empty());
    assert_eq!(
        writes(),
        [format!("write_to_pane:{SEEDED_HERDR_ID}:0:false:79")]
    );
}

#[test]
fn an_answered_card_loses_its_keys_at_once() {
    let _g = serial();
    let rig = Rig::new(&["1. Yes"], |_| {});
    let mut h = rig.mount_card();
    h.tap("Send 1");
    let request = rig.waiting()[0].peek_request();
    pump_until("the reply taken", || rig.attention.reply_taken(&request));
    h.frame();
    assert!(h.keys().is_empty() && h.shows("1. Yes"));
}

#[test]
fn the_answer_row_hides_without_answers() {
    let _g = serial();
    let _ambient = setup();
    let mut item = waiting(1, "reviewer");
    item.replies.clear();
    assert!(mount_answers(&idle_attention(), item).is_empty());
}
