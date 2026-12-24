//! The workbench key bar under a terminal grid: what a press does to the soft keyboard, and who
//! wins a drag, the nub or the row's scroller.

use std::cell::RefCell;
use std::rc::Rc;

use frust::authoring::{
    Brush, Color, EditingState, ImeEvent, InputEvent, Key, KeyEvent, Modifiers, PaintScene,
};
use frust::{
    AnyView, Axis, Component, FlexView, Get, RwSignal, View, any, component, flexible, inflexible,
    provide_context,
};
use frust_core::{PointerPhase, RenderRoot};
use frust_text::TextContext;
use kurbo::{BezPath, Point, Rect, Shape, Size};

use muxr::features::terminal::data::feeds::demo_feed::DemoFeed;
use muxr::features::terminal::domain::feed::TerminalFeed;
use muxr::features::terminal::presentation::keybar::tablet_key_bar;
use muxr::features::terminal::presentation::keyrail::KeyRail;
use muxr::features::terminal::presentation::term::{
    InputSeam, LatchState, Modifier, SharedEmulator, SharedFeed, TerminalEmulator, TerminalPalette,
    terminal_grid,
};
use muxr::features::terminal::presentation::workbench_keybar::{BarSpec, workbench_key_bar};
use muxr::responsive::WidthBand;
use muxr::ui::feedback::{recorded_feedback_for_tests, use_recording_feedback_for_tests};
use muxr::ui::palette::Palette;

mod support;
use support::{
    drag, frame_at_sized, ime_bottom_inset, ms, node_center_by_label, pointer, serial, setup, tap,
};

/// Wide enough that the whole row is on screen.
const WIDE: Size = Size::new(1194.0, 720.0);
/// Narrow enough that the row has somewhere to scroll.
const NARROW: Size = Size::new(520.0, 720.0);
const IN_GRID: Point = Point::new(120.0, 120.0);
const KEYBOARD: f64 = 300.0;

struct Stage {
    seam: InputSeam,
    emulator: SharedEmulator,
    rail: KeyRail,
    fn_row: RwSignal<bool>,
    tablet: bool,
}

impl Component for Stage {
    type State = ();

    fn init(&self) -> Self::State {}

    fn build(&self, _state: &mut Self::State) -> impl View<Self::State> {
        let _ = self.fn_row.get();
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
                &self.seam,
                &self.rail,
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
        let screen_seam = seam.clone();
        let logic: Logic = Box::new(move |_: &mut ()| {
            any(component(Stage {
                seam: screen_seam.clone(),
                emulator: Rc::clone(&emulator),
                rail: rail.clone(),
                fn_row,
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
