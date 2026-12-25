//! The workbench key bar under a terminal grid: its two pages and answer keys, what a press does
//! to the soft keyboard, and who wins a drag, the nub or the row's scroller.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::authoring::{
    Brush, Color, EditingState, ImeEvent, InputEvent, Key, KeyEvent, Modifiers, PaintScene, Role,
};
use frust::{
    AnyView, Axis, Component, FlexView, Get, RwSignal, Update, View, any, component, flexible,
    inflexible, provide_context,
};
use frust_core::{PointerPhase, RenderRoot};
use frust_text::TextContext;
use kurbo::{BezPath, Point, Rect, Shape, Size};

use muxr::agents::AgentStatus;
use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::attention::di::{expect_attention_controller, set_reply_arm_window_for_tests};
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::di::expect_mock_sessions_repository;
use muxr::features::sessions::domain::entities::SessionAgent;
use muxr::features::terminal::data::feeds::demo_feed::DemoFeed;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_pane_text_for_tests, clear_verb_log_for_tests, refuse_pane_writes_for_tests,
    verb_log_for_tests,
};
use muxr::features::terminal::domain::feed::TerminalFeed;
use muxr::features::terminal::presentation::keybar::tablet_key_bar;
use muxr::features::terminal::presentation::keyrail::KeyRail;
use muxr::features::terminal::presentation::pages::debug_controller;
use muxr::features::terminal::presentation::term::{
    InputSeam, LatchState, Modifier, SharedEmulator, SharedFeed, TerminalEmulator, TerminalPalette,
    terminal_grid,
};
use muxr::features::terminal::presentation::workbench_keybar::{BarSpec, workbench_key_bar};
use muxr::responsive::WidthBand;
use muxr::routes::app_nav;
use muxr::ui::feedback::{recorded_feedback_for_tests, use_recording_feedback_for_tests};
use muxr::ui::palette::Palette;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    drag, frame_at_sized, frame_sized, ime_bottom_inset, metrics_at, ms, node_center_by_label,
    node_labels, node_values, pointer, pump_frames, reprovide_metrics, serial, set_workbench,
    settle_sized, setup, tap,
};

/// Wide enough that the whole row is on screen.
const WIDE: Size = Size::new(1194.0, 720.0);
/// Narrow enough that the row has somewhere to scroll.
const NARROW: Size = Size::new(360.0, 720.0);
/// The narrowest supported tablet, portrait.
const SMALLEST: Size = Size::new(600.0, 960.0);
const IN_GRID: Point = Point::new(120.0, 120.0);
const KEYBOARD: f64 = 300.0;

struct Stage {
    seam: InputSeam,
    emulator: SharedEmulator,
    rail: KeyRail,
    fn_row: RwSignal<bool>,
    more: RwSignal<bool>,
    tablet: bool,
}

impl Component for Stage {
    type State = ();

    fn init(&self) -> Self::State {}

    fn build(&self, _state: &mut Self::State) -> impl View<Self::State> {
        let _ = self.fn_row.get();
        let _ = self.more.get();
        let grid = terminal_grid(
            Rc::clone(&self.emulator),
            0,
            TerminalPalette::fallback(),
            13.0,
        )
        .input(self.seam.clone());
        let spec = BarSpec {
            toggled_on: true,
            available: true,
            lap: 0.0,
        };
        let bar = if self.tablet {
            any(tablet_key_bar::<Self::State>(
                true,
                WidthBand::Full,
                self.fn_row,
                &self.seam,
            ))
        } else {
            any(workbench_key_bar::<Self::State>(
                spec,
                self.fn_row,
                self.more,
                &self.seam,
                &self.rail,
                None,
                None,
            ))
        };
        any(FlexView::new(
            Axis::Vertical,
            vec![flexible(1, grid), inflexible(bar)],
        ))
    }
}

type Logic = Box<dyn FnMut(&mut ()) -> AnyView<()>>;

struct Mounted {
    root: RenderRoot<(), AnyView<()>>,
    logic: Logic,
    state: (),
    tcx: TextContext,
    feed: Rc<RefCell<DemoFeed>>,
    seam: InputSeam,
    size: Size,
}

impl Mounted {
    fn new(size: Size, keyboard: f64) -> Self {
        Self::with_bar(size, keyboard, false)
    }

    fn with_bar(size: Size, keyboard: f64, tablet: bool) -> Self {
        provide_context(ime_bottom_inset(keyboard));
        let feed = Rc::new(RefCell::new(DemoFeed::manual()));
        let seam = InputSeam::new(Rc::clone(&feed) as SharedFeed);
        let emulator: SharedEmulator = Rc::new(RefCell::new(TerminalEmulator::with_defaults()));
        let rail = KeyRail::new();
        let fn_row = RwSignal::new(false);
        let more = RwSignal::new(false);
        let screen_seam = seam.clone();
        let logic: Logic = Box::new(move |_: &mut ()| {
            any(component(Stage {
                seam: screen_seam.clone(),
                emulator: Rc::clone(&emulator),
                rail: rail.clone(),
                fn_row,
                more,
                tablet,
            }))
        });
        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut mounted = Mounted {
            root,
            logic,
            state: (),
            tcx: TextContext::new(),
            feed,
            seam,
            size,
        };
        mounted.frame();
        mounted.drain();
        mounted
    }

    fn frame(&mut self) {
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
            ms(0.0),
        );
    }

    fn drain(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.feed
            .borrow_mut()
            .drain_output(&mut |bytes| out.extend_from_slice(bytes));
        out
    }

    fn centre(&self, label: &str) -> Point {
        node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no key labelled {label:?}"))
    }

    fn tap_at(&mut self, at: Point) {
        tap(&mut self.root, &mut self.state, at);
        self.frame();
    }

    fn tap_key(&mut self, label: &str) {
        let at = self.centre(label);
        self.tap_at(at);
    }

    /// A character from a hardware keyboard.
    fn hardware(&mut self, c: &str) {
        self.root.event(
            &mut self.state,
            &InputEvent::Key(KeyEvent {
                key: Key::Character(c.to_string()),
                modifiers: Modifiers::default(),
                repeat: false,
            }),
        );
        self.frame();
    }

    /// A character from the soft keyboard.
    fn soft(&mut self, c: &str) {
        let text = format!("{}{c}", self.seam.published().text);
        let end = text.encode_utf16().count() as i32;
        let state = EditingState {
            text,
            selection_base: end,
            selection_extent: end,
            composing_base: -1,
            composing_extent: -1,
        };
        self.root.event(
            &mut self.state,
            &InputEvent::Ime(ImeEvent::ApplyEditingState(state)),
        );
        self.frame();
    }

    /// Whether the tree is asking the platform for a soft keyboard.
    fn asks_for_keyboard(&self) -> bool {
        self.root
            .ime_state()
            .is_some_and(|ime| ime.active && !ime.suppress_soft_keyboard)
    }

    /// Presses at `from` and walks `travel` px sideways in small steps, finger still down.
    fn drag_sideways(&mut self, from: Point, travel: f64) {
        let path: Vec<Point> = (1..=20)
            .map(|step| Point::new(from.x + travel * f64::from(step) / 20.0, from.y))
            .collect();
        drag(&mut self.root, &mut self.state, from, &path);
        self.frame();
    }

    fn lift(&mut self, at: Point) {
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Up, at));
        self.frame();
    }
}

const FACE_MAX: f64 = 80.0;

/// The fills and strokes of the cap face around one point.
struct FacePaint {
    at: Point,
    fills: Vec<Color>,
    strokes: Vec<Color>,
}

impl FacePaint {
    fn covers(&self, bounds: Rect) -> bool {
        bounds.contains(self.at) && bounds.width() < FACE_MAX && bounds.height() < FACE_MAX
    }
}

impl PaintScene for FacePaint {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn fill_rounded_rect(&mut self, origin: Point, size: Size, _radius: f64, color: Color) {
        if self.covers(Rect::from_origin_size(origin, size)) {
            self.fills.push(color);
        }
    }
    fn stroke_path(&mut self, origin: Point, path: &BezPath, _width: f64, brush: &Brush) {
        if let Brush::Solid(color) = brush
            && self.covers(path.bounding_box() + origin.to_vec2())
        {
            self.strokes.push(*color);
        }
    }
}

fn face_of(mounted: &mut Mounted, label: &str) -> (Vec<Color>, Vec<Color>) {
    let mut paint = FacePaint {
        at: mounted.centre(label),
        fills: Vec::new(),
        strokes: Vec::new(),
    };
    mounted.root.paint(&mut paint, ms(0.0));
    (paint.fills, paint.strokes)
}

#[test]
fn idle_latched_and_locked_modifiers_paint_apart_on_both_bars() {
    let _serial = serial();
    let _owner = setup();
    let colors = Palette::from_theme(&frust_glyph::baseline());

    for tablet in [false, true] {
        let mut mounted = Mounted::with_bar(WIDE, 0.0, tablet);
        let idle = face_of(&mut mounted, "Control");
        mounted.tap_key("Control");
        let latched = face_of(&mut mounted, "Control");
        // The tablet cap only toggles the latch: a lock reaches it from another key source.
        mounted.seam.cycle_latch(Modifier::Ctrl);
        mounted.frame();
        assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);
        let locked = face_of(&mut mounted, "Control");

        // The face is the last fill; a border is painted as a fill or a stroke around it.
        assert_eq!(idle.0.last(), Some(&colors.raised));
        assert!(!idle.0.contains(&colors.on_selected) && !idle.1.contains(&colors.on_selected));
        assert_eq!(latched.0.last(), Some(&colors.selected));
        assert!(latched.0.contains(&colors.on_selected) || latched.1.contains(&colors.on_selected));
        assert_eq!(locked.0.last(), Some(&colors.on_selected));
    }
}

#[test]
fn a_key_tap_with_the_keyboard_down_sends_the_key_and_asks_for_no_keyboard() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, 0.0);

    mounted.tap_key("Escape");
    assert_eq!(mounted.drain(), [0x1b]);
    assert!(!mounted.asks_for_keyboard());

    mounted.tap_key("Control");
    assert!(!mounted.asks_for_keyboard());
    mounted.hardware("c");
    assert_eq!(mounted.drain(), [0x03], "the armed Ctrl takes the next key");
    assert!(!mounted.asks_for_keyboard(), "typing raises nothing either");
}

#[test]
fn a_key_tap_after_the_system_dismissed_the_keyboard_keeps_it_down() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, 0.0);
    mounted.tap_at(IN_GRID);
    assert!(mounted.asks_for_keyboard(), "the grid's session stands");

    mounted.tap_key("Tab");
    assert_eq!(mounted.drain(), b"\t");
    assert!(!mounted.asks_for_keyboard());

    mounted.hardware("q");
    assert_eq!(mounted.drain(), b"q");
    assert!(!mounted.asks_for_keyboard());

    mounted.tap_at(IN_GRID);
    assert!(mounted.asks_for_keyboard(), "a grid tap still raises it");
}

#[test]
fn a_nub_press_with_the_keyboard_down_asks_for_no_keyboard() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, 0.0);
    let nub = mounted.centre("Arrow and paging keys");

    mounted.drag_sideways(nub, -40.0);
    assert_eq!(mounted.drain(), b"\x1b[D");
    assert!(!mounted.asks_for_keyboard());
    mounted.lift(Point::new(nub.x - 40.0, nub.y));
    assert!(!mounted.asks_for_keyboard());
}

#[test]
fn a_key_tap_with_the_keyboard_up_leaves_it_up_and_arms_the_next_typed_key() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, KEYBOARD);
    mounted.tap_at(IN_GRID);
    mounted.drain();

    mounted.tap_key("Control");
    assert!(mounted.asks_for_keyboard());
    mounted.soft("c");
    assert_eq!(mounted.drain(), [0x03]);
    assert!(mounted.asks_for_keyboard());
}

#[test]
fn a_sideways_drag_on_a_key_scrolls_the_row() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(NARROW, 0.0);
    let from = mounted.centre("Tab");

    mounted.drag_sideways(from, -100.0);
    mounted.lift(Point::new(from.x - 100.0, from.y));

    assert!(mounted.centre("Tab").x < from.x - 50.0, "the row moved");
    assert!(mounted.drain().is_empty(), "and the key sent nothing");
}

#[test]
#[ignore = "frust 0.6.10: a horizontal scroller takes over a drag its content claimed"]
fn a_sideways_drag_on_the_nub_steers_and_never_scrolls_the_row() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(NARROW, 0.0);
    let nub = mounted.centre("Arrow and paging keys");

    mounted.drag_sideways(nub, -100.0);
    assert_eq!(mounted.drain(), b"\x1b[D");
    assert_eq!(mounted.centre("Arrow and paging keys"), nub, "no scroll");

    for x in [nub.x - 40.0, nub.x + 100.0] {
        mounted.root.event(
            &mut mounted.state,
            &pointer(PointerPhase::Move, Point::new(x, nub.y)),
        );
    }
    mounted.frame();
    assert_eq!(
        mounted.drain(),
        b"\x1b[C",
        "still steering after turning back"
    );
    assert_eq!(mounted.centre("Arrow and paging keys"), nub);
}

#[test]
fn a_key_that_sends_or_latches_is_felt_once_on_both_bars() {
    let _serial = serial();
    let _owner = setup();

    for tablet in [false, true] {
        let mut mounted = Mounted::with_bar(WIDE, 0.0, tablet);
        for key in ["Escape", "Control"] {
            use_recording_feedback_for_tests();
            mounted.tap_key(key);
            assert_eq!(
                recorded_feedback_for_tests(),
                [frust::HapticFeedback::Selection],
                "{key}, tablet {tablet}"
            );
        }
        if !tablet {
            mounted.tap_key("More keys");
        }
        use_recording_feedback_for_tests();
        mounted.tap_key("Function keys");
        assert_eq!(
            recorded_feedback_for_tests(),
            [frust::HapticFeedback::Selection],
            "the function row toggle, tablet {tablet}"
        );
        use_recording_feedback_for_tests();
        mounted.hardware("q");
        assert_eq!(recorded_feedback_for_tests(), [], "tablet {tablet}");
    }
}

/// The labels of the row's keys, leading edge first; the nub reads as its group. The row is found
/// by the key it opens with, so a whole screen around it reads the same.
fn row_keys<State: 'static>(root: &RenderRoot<State, AnyView<State>>) -> Vec<String> {
    let nodes = root.semantics().nodes;
    let line = nodes
        .iter()
        .find(|(_, node)| matches!(node.label(), Some("Escape" | "Back to main keys")))
        .and_then(|(_, node)| node.bounds())
        .map(|bounds| (bounds.y0 + bounds.y1) / 2.0)
        .expect("the row's opening key");
    let mut keys: Vec<(f64, String)> = nodes
        .iter()
        .filter_map(|(_, node)| {
            let label = node.label()?.to_string();
            let bounds = node.bounds()?;
            let button = node.role() == Role::Button && !NUB_KEYS.contains(&label.as_str());
            let on_the_line = bounds.y0 <= line && line <= bounds.y1;
            ((label == NUB || button) && on_the_line).then_some((bounds.x0, label))
        })
        .collect();
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The workbench's side bar has a button level with the row.
    keys.retain(|(_, label)| label != "Settings");
    keys.into_iter().map(|(_, label)| label).collect()
}

fn key_bounds<State: 'static>(root: &RenderRoot<State, AnyView<State>>, label: &str) -> Rect {
    let bounds = root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label))
        .and_then(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("no key labelled {label:?}"));
    Rect::new(bounds.x0, bounds.y0, bounds.x1, bounds.y1)
}

const NUB: &str = "Arrow and paging keys";
const NUB_KEYS: [&str; 9] = [
    "Up arrow",
    "Down arrow",
    "Left arrow",
    "Right arrow",
    "Home",
    "Page up",
    "Page down",
    "End",
    "Delete",
];
const MAIN_KEYS: [&str; 8] = [
    "Escape",
    "Control",
    "Alt",
    "Tab",
    NUB,
    "Control C, stop",
    "Paste",
    "More keys",
];
const SECOND_KEYS: [&str; 10] = [
    "Back to main keys",
    "Control D, exit",
    "Control R, history",
    "Control L, clear",
    "Control Z, background",
    "Control A, line start",
    "Control E, line end",
    "Control W, delete word",
    "Shift",
    "Function keys",
];

fn with_hide(keys: &[&str]) -> Vec<String> {
    keys.iter()
        .chain(&["Hide keyboard"])
        .map(|key| key.to_string())
        .collect()
}

#[test]
fn the_main_row_holds_its_keys_in_order_and_more_swaps_in_the_second_page() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, KEYBOARD);
    assert_eq!(row_keys(&mounted.root), with_hide(&MAIN_KEYS));

    mounted.tap_key("More keys");
    assert!(mounted.drain().is_empty());
    assert_eq!(row_keys(&mounted.root), with_hide(&SECOND_KEYS));

    mounted.tap_key("Back to main keys");
    assert!(mounted.drain().is_empty());
    assert_eq!(row_keys(&mounted.root), with_hide(&MAIN_KEYS));
}

#[test]
fn every_key_sends_its_bytes_and_the_second_page_stays() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, 0.0);
    for (key, bytes) in [("Escape", 0x1b), ("Tab", 0x09), ("Control C, stop", 0x03)] {
        mounted.tap_key(key);
        assert_eq!(mounted.drain(), [bytes], "{key}");
    }

    mounted.tap_key("More keys");
    for (key, bytes) in SECOND_KEYS[1..8]
        .iter()
        .zip([0x04, 0x12, 0x0c, 0x1a, 0x01, 0x05, 0x17])
    {
        mounted.tap_key(key);
        assert_eq!(mounted.drain(), [bytes], "{key}");
    }
    assert!(row_keys(&mounted.root).contains(&"Back to main keys".to_string()));

    mounted.tap_key("Shift");
    assert!(mounted.seam.latch().shift);
    mounted.tap_key("Back to main keys");
    mounted.tap_key("Tab");
    assert_eq!(mounted.drain(), b"\x1b[Z", "the latched Shift takes Tab");
}

#[test]
fn fn_on_the_second_page_swaps_the_shortcuts_for_the_function_row() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, 0.0);
    mounted.tap_key("More keys");
    mounted.tap_key("Function keys");
    let keys = row_keys(&mounted.root);
    assert!(!keys.contains(&"Control D, exit".to_string()), "{keys:?}");
    for n in 1..=12 {
        assert!(keys.contains(&format!("F{n}")), "F{n} in {keys:?}");
    }
    mounted.tap_key("F1");
    assert_eq!(mounted.drain(), b"\x1bOP");
    mounted.tap_key("Function keys");
    assert_eq!(row_keys(&mounted.root)[1], "Control D, exit");
}

#[test]
fn neither_page_scrolls_on_the_smallest_tablet() {
    let _serial = serial();
    let _owner = setup();
    for keyboard in [0.0, KEYBOARD] {
        let mut mounted = Mounted::new(SMALLEST, keyboard);
        mounted.tap_key("Control");
        mounted.tap_key("Alt");
        for page in ["More keys", "Back to main keys"] {
            let keys = row_keys(&mounted.root);
            // What the row itself has: the band's padding and the pinned key taken off.
            let end = if keyboard > 0.0 {
                key_bounds(&mounted.root, "Hide keyboard").x0
            } else {
                SMALLEST.width - 10.0
            };
            for key in keys.iter().filter(|key| *key != "Hide keyboard") {
                let bounds = key_bounds(&mounted.root, key);
                assert!(bounds.x0 >= 10.0 && bounds.x1 <= end, "{key}: {bounds:?}");
            }
            mounted.tap_key(page);
        }
    }
}

#[test]
fn turning_the_page_leaves_the_keyboard_as_it_was() {
    let _serial = serial();
    let _owner = setup();
    for (keyboard, asked) in [(0.0, false), (KEYBOARD, true)] {
        let mut mounted = Mounted::new(WIDE, keyboard);
        if asked {
            mounted.tap_at(IN_GRID);
        }
        for key in ["More keys", "Back to main keys"] {
            mounted.tap_key(key);
            assert_eq!(mounted.asks_for_keyboard(), asked, "{key}");
        }
    }
}

#[test]
fn every_press_is_felt_once() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new(WIDE, KEYBOARD);
    let second = [
        "Control D, exit",
        "Shift",
        "Function keys",
        "F1",
        "Back to main keys",
    ];
    for key in ["Escape", "Alt", "Tab", "Control C, stop", "More keys"]
        .into_iter()
        .chain(second)
        .chain(["Hide keyboard"])
    {
        use_recording_feedback_for_tests();
        mounted.tap_key(key);
        assert_eq!(
            recorded_feedback_for_tests(),
            [frust::HapticFeedback::Selection],
            "{key}"
        );
    }
}

type AppLogic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

const DEADLINE: Duration = Duration::from_secs(5);
const HERDR: &str = "herdr:herdr";

/// The whole app on a tablet with the workbench on, attached to the mock herdr session, whose
/// pane 40 of tab 3 is the one in front.
struct App {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: AppLogic,
    state: AppState,
    tcx: TextContext,
    size: Size,
}

impl App {
    fn attached(size: Size) -> Self {
        static SPENT: OnceLock<()> = OnceLock::new();
        SPENT.get_or_init(|| {
            let mut throwaway = MuxrApp.init();
            let _ = MuxrApp.build(&mut throwaway);
        });
        refuse_pane_writes_for_tests(false);
        set_reply_arm_window_for_tests(0);
        clear_pane_text_for_tests();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        expect_mock_sessions_repository().seed_agents_for_tests(SEEDED_HERDR_ID, None);
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut app = App {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
            size,
        };
        set_workbench(true);
        app.frame();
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
        app_nav().push(&format!("/terminal?session={HERDR}"));
        app.settle();
        app.pump_until("the seeded workspace", |app| {
            node_values(&app.root)
                .iter()
                .any(|value| value == "ed@devbox: ~")
        });
        debug_controller().expect("mounted").enter_live();
        app.settle();
        app.pump_until("the key bar", |app| app.shown("Escape"));
        clear_verb_log_for_tests();
        app
    }

    fn frame(&mut self) {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        );
    }

    fn settle(&mut self) {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        );
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {:?}",
                node_labels(&self.root)
            );
            pump_frames(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
                1,
            );
            // The pump lays out at the default surface, which cuts the row short.
            self.frame();
        }
    }

    fn shown(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|l| l == label)
    }

    fn tap_label(&mut self, label: &str) {
        let at = node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", node_labels(&self.root)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
    }
}

/// The agent of the pane in front waits.
fn blocked(seq: u64) -> SessionAgent {
    SessionAgent {
        pane_id: 40,
        tab_position: Some(3),
        space_id: None,
        space_name: None,
        tab_name: "tab3".to_string(),
        kind: "codex".to_string(),
        name: None,
        display_kind: None,
        status: AgentStatus::Blocked,
        title: None,
        summary: None,
        change_seq: seq,
        state_since_unix_s: None,
    }
}

fn inject(rows: Vec<SessionAgent>) {
    expect_attention_controller().inject_for_tests(HERDR, rows);
}

fn writes() -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|entry| entry.starts_with("write_to_pane"))
        .collect()
}

const ANSWERS: [&str; 4] = ["Send 1", "Send 2", "Send 3", "Send esc"];
const TABLET: Size = Size::new(1194.0, 834.0);

/// The main row's keys while the agent in front waits, without the pinned hide key.
const ASKING_KEYS: [&str; 12] = [
    "Escape",
    "Control",
    "Alt",
    "Tab",
    NUB,
    "Control C, stop",
    "Paste",
    "More keys",
    "Send 1",
    "Send 2",
    "Send 3",
    "Send esc",
];
/// The keys nothing about a waiting agent may move.
const STILL_KEYS: [&str; 6] = ["Escape", "Control", "Alt", "Tab", NUB, "Control C, stop"];

#[test]
fn a_waiting_agent_ends_the_row_with_its_replies_until_it_stops_waiting() {
    let _serial = serial();
    let _owner = setup();
    let mut app = App::attached(TABLET);
    assert_eq!(row_keys(&app.root), MAIN_KEYS);

    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 1"));
    assert_eq!(row_keys(&app.root), ASKING_KEYS);
    let more = key_bounds(&app.root, "More keys");
    let word = app
        .root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.value() == Some("answer"))
        .and_then(|(_, node)| node.bounds())
        .expect("the answer label");
    assert!(word.x0 > more.x1 && word.x1 < key_bounds(&app.root, "Send 1").x0);

    inject(Vec::new());
    app.pump_until("the keys gone", |app| !app.shown("Send 1"));
    assert_eq!(row_keys(&app.root), MAIN_KEYS);
    assert!(writes().is_empty());
}

#[test]
fn the_keys_ahead_of_the_replies_stay_put_as_they_come_and_go() {
    let _serial = serial();
    let _owner = setup();
    for size in [TABLET, SMALLEST] {
        let mut app = App::attached(size);
        let places = |app: &App| STILL_KEYS.map(|key| key_bounds(&app.root, key));
        let before = places(&app);

        inject(vec![blocked(9)]);
        app.pump_until("the answer keys", |app| app.shown("Send 1"));
        app.settle();
        assert_eq!(places(&app), before, "waiting at {}", size.width);

        inject(Vec::new());
        app.pump_until("the keys gone", |app| !app.shown("Send 1"));
        app.settle();
        assert_eq!(places(&app), before, "after at {}", size.width);
    }
}

#[test]
fn a_press_begun_as_the_reply_keys_appear_approves_nothing() {
    let _serial = serial();
    let _owner = setup();
    let mut app = App::attached(TABLET);
    set_reply_arm_window_for_tests(60_000);
    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 2"));
    let at = key_bounds(&app.root, "Send 2").center();

    use_recording_feedback_for_tests();
    app.tap_label("Send 2");
    // A press that began too early stays dead however late it lifts.
    app.root
        .event(&mut app.state, &pointer(PointerPhase::Down, at));
    set_reply_arm_window_for_tests(0);
    app.root
        .event(&mut app.state, &pointer(PointerPhase::Up, at));
    app.settle();
    assert_eq!(recorded_feedback_for_tests(), []);
    assert!(writes().is_empty(), "{:?}", writes());
    assert!(app.shown("Send 2"));

    app.tap_label("Send 2");
    app.pump_until("the write", |_| !writes().is_empty());
    app.pump_until("the keys gone", |app| !app.shown("Send 2"));
    assert_eq!(writes(), ["write_to_pane:herdr:herdr:40:false:32"]);
    assert_eq!(
        recorded_feedback_for_tests(),
        [frust::HapticFeedback::Light]
    );
}

#[test]
fn a_press_held_from_before_the_reply_keys_appeared_approves_nothing() {
    let _serial = serial();
    let _owner = setup();
    let mut app = App::attached(SMALLEST);
    // Paste's widget takes the first reply key's number when the replies crowd it out.
    let at = key_bounds(&app.root, "Paste").center();
    app.root
        .event(&mut app.state, &pointer(PointerPhase::Down, at));
    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 1"));
    // Lifted over the reply key's new place.
    let moved = key_bounds(&app.root, "Send 1").center();
    app.root
        .event(&mut app.state, &pointer(PointerPhase::Up, moved));
    app.settle();
    assert!(writes().is_empty(), "{:?}", writes());
    assert!(app.shown("Send 1"));
}

#[test]
fn an_answer_key_sends_its_byte_to_the_pane_and_is_confirmed_once() {
    let _serial = serial();
    let _owner = setup();
    let mut app = App::attached(TABLET);
    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 2"));

    use_recording_feedback_for_tests();
    app.tap_label("Send 2");
    assert_eq!(
        recorded_feedback_for_tests(),
        [frust::HapticFeedback::Light]
    );
    app.pump_until("the write", |_| !writes().is_empty());
    assert_eq!(writes(), ["write_to_pane:herdr:herdr:40:false:32"]);
    app.pump_until("the keys gone", |app| !app.shown("Send 2"));
}

#[test]
fn a_read_only_connection_shows_no_answer_keys() {
    let _serial = serial();
    let _owner = setup();
    let mut app = App::attached(TABLET);
    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 1"));

    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    app.pump_until("the keys gone", |app| !app.shown("Send 1"));
    for key in ANSWERS {
        assert!(!app.shown(key), "{key}");
    }
}

#[test]
fn paste_moves_to_the_second_page_when_the_answer_keys_crowd_it_out() {
    let _serial = serial();
    let _owner = setup();
    let mut app = App::attached(SMALLEST);
    assert!(app.shown("Paste"), "the plain row has room");

    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 1"));
    assert!(!app.shown("Paste"), "{:?}", row_keys(&app.root));
    app.tap_label("More keys");
    assert!(app.shown("Paste"));
    assert!(!app.shown("Send 1"), "the answers end the main row only");
}

#[test]
fn an_answer_that_takes_its_key_away_leaves_the_keyboard_up() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(KEYBOARD));
    let mut app = App::attached(TABLET);
    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 1"));
    let grid = app.root.semantics();
    let (_, node) = grid
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Terminal)
        .expect("the grid");
    let bounds = node.bounds().expect("laid out");
    let at = Point::new(bounds.x0 + 40.0, bounds.y0 + 40.0);
    tap(&mut app.root, &mut app.state, at);
    app.settle();
    let asks = |app: &App| {
        app.root
            .ime_state()
            .is_some_and(|ime| ime.active && !ime.suppress_soft_keyboard)
    };
    assert!(asks(&app), "the grid raised the keyboard");

    app.tap_label("Send 1");
    app.pump_until("the keys gone", |app| !app.shown("Send 1"));
    app.settle();
    assert!(asks(&app), "the keyboard is still asked for");

    app.tap_label("Tab");
    inject(vec![blocked(11)]);
    app.pump_until("the keys back", |app| app.shown("Send 1"));
    assert!(asks(&app), "a row that grew behind the pressed key");

    app.tap_label("Send esc");
    app.pump_until("the keys gone", |app| !app.shown("Send esc"));
    app.settle();
    assert!(asks(&app), "the last reply key left");
}

#[test]
fn paste_leaving_the_main_row_leaves_the_keyboard_up() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(KEYBOARD));
    let mut app = App::attached(SMALLEST);
    let asks = |app: &App| {
        app.root
            .ime_state()
            .is_some_and(|ime| ime.active && !ime.suppress_soft_keyboard)
    };
    app.tap_label("Paste");
    assert!(asks(&app), "the key holds the keyboard");

    inject(vec![blocked(9)]);
    app.pump_until("the answer keys", |app| app.shown("Send 1"));
    app.settle();
    assert!(!app.shown("Paste"));
    assert!(asks(&app), "the pressed key left for the second page");
}
