//! Headless end-to-end coverage for the terminal keystroke source: the grid as an IME client,
//! the last-known-state diff, the Ctrl/Alt/Shift latch, the key rail and the tablet bar,
//! asserted on the bytes that reach the session through `DemoFeed`'s echo.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use frust::authoring::{
    EditCommand, EditingState, ImeEvent, ImeHints, InputEvent, Key, KeyEvent, Modifiers, NamedKey,
};
use frust::{
    AnyView, Axis, Component, Either, FlexView, Get, GetUntracked, RwSignal, Set, View, any,
    component, flexible, inflexible, provide_context,
};
use frust_core::accesskit::{Action, Toggled};
use frust_core::{PointerPhase, RenderRoot};
use frust_text::TextContext;
use kurbo::{Point, Rect, Size, Vec2};

use muxr::features::terminal::data::feeds::demo_feed::DemoFeed;
use muxr::features::terminal::domain::feed::TerminalFeed;
use muxr::features::terminal::presentation::keybar::{
    ARROW_CAP_HEIGHT, TABLET_CAP_HEIGHT, tablet_key_bar,
};
use muxr::features::terminal::presentation::keyrail::{
    CHIP_HEIGHT, CHORD_CHIP_MIN_WIDTH, DEAD_ZONE, ECHO_TIMEOUT, EDITOR_CHIP_MIN_WIDTH, FAR_REACH,
    FIRST_REPEAT, GROUP_HEIGHT, KEY_SIZE, KeyRail, NUB_HINT, NUB_SLOT, PILL_HEIGHT, PILL_LIFT,
    POP_HEIGHT, POP_WIDTH, RAIL_HEIGHT, ROW_LIFT, RailSlot, SWIPE_THRESHOLD, key_rail,
};
use muxr::features::terminal::presentation::term::input::{MIRROR_FILLER, MIRROR_TAIL};
use muxr::features::terminal::presentation::term::{
    BarKey, Emission, InputSeam, LatchState, Modifier, ModifierLatch, RailKey, SharedEmulator,
    SharedFeed, TerminalEmulator, TerminalPalette, echo_label, pump_wake, terminal_grid,
};
use muxr::features::terminal::presentation::workbench_keybar::{
    BAR_HEIGHT, BarSpec, workbench_key_bar,
};
use muxr::responsive::WidthBand;
use muxr::ui::feedback::{
    recorded_feedback_for_tests, set_feedback, use_recording_feedback_for_tests,
};
use muxr::ui::palette::Palette;

mod support;
use support::{
    EPSILON, RecScene, drag, frame_at_sized, ime_bottom_inset, ms, node_by_label,
    node_center_by_label, node_labels, pointer, rounded_in, serial, setup,
};

const FONT_SIZE: f32 = 13.0;

const PHONE: Size = Size::new(392.7, 872.7);

const TABLET: Size = Size::new(1024.0, 720.0);

const LABEL: &str = "dev \u{b7} zsh";

const IN_GRID: Point = Point::new(120.0, 120.0);

fn pad(units: usize) -> String {
    MIRROR_FILLER.to_string().repeat(units)
}

struct TermScreen {
    seam: InputSeam,
    emulator: SharedEmulator,
    generation: RwSignal<u64>,
    bar_active: RwSignal<bool>,
    read_only: bool,
    /// Mounts the bar over a read-only grid, a shape no real screen has, to prove the seam's gate.
    force_bar: bool,
    tablet: Option<TabletBar>,
    rail: KeyRail,
}

#[derive(Clone, Copy)]
struct TabletBar {
    band: WidthBand,
    shown: RwSignal<bool>,
    fn_row: RwSignal<bool>,
}

impl Component for TermScreen {
    type State = ();

    fn init(&self) -> Self::State {}

    fn build(&self, _state: &mut Self::State) -> impl View<Self::State> {
        let generation = self.generation.get();
        let active = self.bar_active.get() && (!self.read_only || self.force_bar);
        let grid = terminal_grid(
            Rc::clone(&self.emulator),
            generation,
            TerminalPalette::fallback(),
            FONT_SIZE,
        )
        .label(LABEL)
        .input(self.seam.clone())
        .read_only(self.read_only);

        let bar = match self.tablet {
            Some(tablet) => {
                let shown = tablet.shown.get() && (!self.read_only || self.force_bar);
                Either::Left(tablet_key_bar::<Self::State>(
                    shown,
                    tablet.band,
                    tablet.fn_row,
                    &self.seam,
                ))
            }
            None => Either::Right(key_rail::<Self::State>(active, &self.seam, &self.rail)),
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
    shared_feed: SharedFeed,
    emulator: SharedEmulator,
    generation: RwSignal<u64>,
    seam: InputSeam,
    bar_active: RwSignal<bool>,
    tablet: Option<TabletBar>,
    rail: KeyRail,
    surface: Size,
    mounted: Rc<std::cell::Cell<bool>>,
}

impl Mounted {
    fn new() -> Self {
        Self::mount(false, false)
    }

    fn with_read_only(read_only: bool) -> Self {
        Self::mount(read_only, false)
    }

    fn read_only_with_bar() -> Self {
        Self::mount(true, true)
    }

    fn tablet(band: WidthBand) -> Self {
        Self::mount_tier(false, false, Some(band))
    }

    fn read_only_tablet(force_bar: bool) -> Self {
        Self::mount_tier(true, force_bar, Some(WidthBand::Full))
    }

    fn mount(read_only: bool, force_bar: bool) -> Self {
        Self::mount_tier(read_only, force_bar, None)
    }

    fn mount_tier(read_only: bool, force_bar: bool, band: Option<WidthBand>) -> Self {
        let tablet = band.map(|band| TabletBar {
            band,
            shown: RwSignal::new(true),
            fn_row: RwSignal::new(false),
        });
        let feed = Rc::new(RefCell::new(DemoFeed::manual()));
        let emulator: SharedEmulator = Rc::new(RefCell::new(TerminalEmulator::with_defaults()));
        let seam = InputSeam::new(Rc::clone(&feed) as SharedFeed);
        let generation = RwSignal::new(0u64);
        let bar_active = RwSignal::new(false);
        let mounted = Rc::new(std::cell::Cell::new(true));
        let rail = KeyRail::new();

        let screen_seam = seam.clone();
        let screen_rail = rail.clone();
        let screen_emulator = Rc::clone(&emulator);
        let logic_mounted = Rc::clone(&mounted);
        let logic: Logic = Box::new(move |_state: &mut ()| {
            if !logic_mounted.get() {
                return any(frust::SizedBox::<()>(Some(0.0), Some(0.0)));
            }
            any(component(TermScreen {
                seam: screen_seam.clone(),
                emulator: Rc::clone(&screen_emulator),
                generation,
                bar_active,
                read_only,
                force_bar,
                tablet,
                rail: screen_rail.clone(),
            }))
        });

        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut mounted = Mounted {
            root,
            logic,
            state: (),
            tcx: TextContext::new(),
            shared_feed: Rc::clone(&feed) as SharedFeed,
            feed,
            emulator,
            generation,
            seam,
            bar_active,
            tablet,
            rail,
            surface: if band.is_some() { TABLET } else { PHONE },
            mounted,
        };
        mounted.frame();
        // The replay's chunk 0 is due at t=0; drain it so every later drain holds only typed echo.
        mounted.drain();
        mounted
    }

    fn frame(&mut self) {
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.surface,
            ms(0.0),
        );
    }

    fn tap(&mut self, at: Point) {
        self.root.event(
            &mut self.state,
            &pointer(frust_core::PointerPhase::Down, at),
        );
        self.root
            .event(&mut self.state, &pointer(frust_core::PointerPhase::Up, at));
        self.frame();
    }

    fn apply(&mut self, text: &str) {
        let end = text.encode_utf16().count() as i32;
        let state = EditingState {
            text: text.to_string(),
            selection_base: end,
            selection_extent: end,
            composing_base: -1,
            composing_extent: -1,
        };
        self.root.event(
            &mut self.state,
            &InputEvent::Ime(ImeEvent::ApplyEditingState(state)),
        );
    }

    /// One snapshot per character, each built on the mirror the widget currently publishes.
    fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            let mut buffer = self.mirror();
            buffer.push(ch);
            self.apply(&buffer);
        }
    }

    /// What the platform holds once it applied the window: the current filler, then `text`.
    fn apply_line(&mut self, text: &str) {
        let filled = format!("{}{text}", pad(self.filler_units()));
        self.apply(&filled);
    }

    /// One soft backspace; Android also delivers the key event, iOS the shortening alone.
    fn backspace(&mut self, android: bool) {
        if android {
            self.key(Key::Named(NamedKey::Backspace));
        }
        let mut shorter = self.mirror();
        shorter.pop();
        self.apply(&shorter);
    }

    fn published(&self) -> EditingState {
        self.seam.published()
    }

    fn mirror(&self) -> String {
        self.published().text
    }

    fn filler_units(&self) -> usize {
        self.seam.source.borrow().filler_units()
    }

    /// The published window past its filler.
    fn line(&self) -> String {
        self.mirror()[self.filler_units()..].to_string()
    }

    fn key(&mut self, key: Key) {
        self.root.event(
            &mut self.state,
            &InputEvent::Key(KeyEvent {
                key,
                modifiers: Modifiers::default(),
                repeat: false,
            }),
        );
    }

    fn paste(&mut self, text: &str) {
        self.root.event(
            &mut self.state,
            &InputEvent::EditCommand(EditCommand::Paste(text.to_string())),
        );
    }

    fn drain(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.feed
            .borrow_mut()
            .drain_output(&mut |bytes| out.extend_from_slice(bytes));
        out
    }

    fn drain_hex(&mut self) -> String {
        self.drain().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn pump(&mut self) -> bool {
        pump_wake(&self.shared_feed, &self.emulator, self.generation)
    }

    fn frame_at_width(&mut self, width: f64) -> RecScene {
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            Size::new(width, PHONE.height),
            ms(0.0),
        )
    }

    fn set_bar(&mut self, active: bool) {
        self.bar_active.set(active);
        self.frame();
    }

    fn toggled(&self, label: &str) -> Option<Toggled> {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .and_then(|(_, node)| node.toggled())
    }

    fn expanded(&self, label: &str) -> Option<bool> {
        node_by_label(&self.root, label).and_then(|node| node.is_expanded())
    }

    fn tap_cap(&mut self, label: &str) {
        let at = node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no key-bar cap labelled {label:?}"));
        self.tap(at);
    }

    fn bounds(&self, label: &str) -> Rect {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .map(|b| Rect::new(b.x0, b.y0, b.x1, b.y1))
            .unwrap_or_else(|| panic!("no node labelled {label:?}"))
    }

    fn scene(&mut self) -> RecScene {
        let width = self.surface.width;
        self.frame_at_width(width)
    }

    /// Rises `rise` from the key's centre and ends with `end`.
    fn swipe(&mut self, label: &str, rise: f64, end: PointerPhase) {
        let from = self.bounds(label).center();
        let to = Point::new(from.x, from.y - rise);
        drag(&mut self.root, &mut self.state, from, &[to]);
        self.frame();
        self.root.event(&mut self.state, &pointer(end, to));
        self.frame();
    }

    /// A tap on the bar's left padding claims no focus, which reads as a blur; the bar must be up.
    fn tap_outside_everything(&mut self) {
        let cap = node_center_by_label(&self.root, "Control")
            .expect("the bar must be up to find the band");
        self.tap(Point::new(1.0, cap.y));
    }

    fn buffered_units(&self) -> usize {
        self.seam.source.borrow().buffered_units()
    }

    fn unmount(&mut self) {
        self.mounted.set(false);
        self.frame();
    }
}

#[test]
fn tapping_the_grid_publishes_a_terminal_ime_surface() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();

    assert!(
        mounted.root.ime_state().is_none(),
        "an untapped grid asks for no keyboard"
    );

    mounted.tap(IN_GRID);
    let ime = mounted
        .root
        .ime_state()
        .expect("the tap must claim focus and publish a surface");
    assert!(ime.active, "…and raise the keyboard");
    assert_eq!(
        ime.hints,
        ImeHints::EXACT,
        "the hint that switches off autocorrect, smart quotes/dashes and \
         autocapitalization platform-side"
    );
    assert_eq!(
        ime.editing.text,
        pad(MIRROR_TAIL),
        "a fresh source publishes filler alone"
    );
}

#[test]
fn the_published_state_invents_nothing_but_leading_filler() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("ls -la");

    let published = mounted.published();
    assert_eq!(published.text, format!("{}ls -la", pad(MIRROR_TAIL)));
    assert!(
        !published.text.contains('\u{200b}'),
        "no sentinel: past the filler, every character is one the user typed"
    );
    assert_eq!(published.composing_base, -1);
}

#[test]
fn typed_characters_reach_the_feed_byte_for_byte() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    mounted.type_text("ls");
    assert_eq!(mounted.drain_hex(), "6c73");

    // A smart keyboard would rewrite these into a curly quote and an em dash.
    mounted.type_text("\"");
    assert_eq!(mounted.drain_hex(), "22");
    mounted.type_text("--");
    assert_eq!(mounted.drain_hex(), "2d2d");
}

#[test]
fn a_swipe_typed_word_arrives_as_one_contiguous_burst() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    mounted.apply_line("status");
    assert_eq!(mounted.drain_hex(), "737461747573");
}

#[test]
fn both_platforms_return_paths_send_carriage_return() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    // iOS: a literal "\n" appears inside the snapshot.
    mounted.type_text("a\n");
    assert_eq!(mounted.drain_hex(), "610d");

    // Android: `IME_ACTION_DONE` arrives as a focus-routed Key(Enter).
    mounted.key(Key::Named(NamedKey::Enter));
    assert_eq!(mounted.drain_hex(), "0d");
}

#[test]
fn a_hardware_f2_sends_the_ss3_sequence() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    mounted.key(Key::Named(NamedKey::F2));
    assert_eq!(mounted.drain_hex(), "1b4f51");
}

#[test]
fn a_return_leaves_no_newline_behind_and_the_next_key_starts_clean() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    mounted.type_text("ls -la\n");
    assert_eq!(mounted.drain_hex(), "6c73202d6c610d", "`ls -la`, then CR");

    // The submitted line is dropped, so iOS's literal `\n` is never replayed by a bulk re-emission.
    assert!(
        !mounted.mirror().contains('\n'),
        "no newline survives a Return: {:?}",
        mounted.mirror()
    );
    assert_eq!(mounted.line(), "", "…because nothing survives one");
    assert_eq!(mounted.mirror(), pad(MIRROR_TAIL), "only filler is left");
    assert_eq!(mounted.buffered_units(), 0);

    mounted.type_text("x");
    assert_eq!(
        mounted.drain_hex(),
        "78",
        "one byte, not the whole line again"
    );
}

#[test]
fn a_stale_post_return_snapshot_never_replays_the_submitted_line() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    mounted.type_text("ls\n");
    assert_eq!(mounted.drain_hex(), "6c730d", "`ls`, then CR");
    assert_eq!(mounted.line(), "", "the baseline was dropped");

    // Built from the platform's stale buffer, not from `mirror()`, which would hide the replay.
    mounted.apply_line("ls\n");
    assert!(
        mounted.drain().is_empty(),
        "a stale snapshot replays NOTHING to the session"
    );
    assert_eq!(
        mounted.mirror(),
        pad(MIRROR_TAIL),
        "…and the filler baseline is re-published, pulling the platform back"
    );

    mounted.type_text("x");
    assert_eq!(mounted.drain_hex(), "78");
    mounted.type_text("\n");
    assert_eq!(mounted.drain_hex(), "0d", "the next line still submits");
}

#[test]
fn a_stale_android_snapshot_carries_no_newline_and_still_replays_nothing() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    // Android submits via an editor action, so the `Editable` keeps the line with no newline.
    mounted.type_text("sudo -i");
    assert_eq!(mounted.drain_hex(), "7375646f202d69", "the line was typed");
    mounted.key(Key::Named(NamedKey::Enter));
    assert_eq!(mounted.drain_hex(), "0d", "…and the Return went out");
    assert_eq!(mounted.line(), "", "leaving a filler baseline");

    mounted.apply_line("sudo -i");
    assert!(
        mounted.drain().is_empty(),
        "a stale line replays NOTHING, newline or no newline"
    );
    assert_eq!(
        mounted.mirror(),
        pad(MIRROR_TAIL),
        "…and the filler baseline is re-published, pulling the platform back"
    );

    mounted.type_text("x");
    assert_eq!(mounted.drain_hex(), "78");
}

#[test]
fn a_word_shaped_stale_line_replays_nothing_on_any_frame_of_the_window() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    // A password with echo off: seven alphanumeric units, the shape a gesture commit has.
    mounted.type_text("hunter2");
    assert_eq!(mounted.drain_hex(), "68756e74657232", "the line was typed");
    mounted.key(Key::Named(NamedKey::Enter));
    assert_eq!(mounted.drain_hex(), "0d", "…and the Return went out");
    assert_eq!(mounted.line(), "", "leaving a filler baseline");

    // Twice: the same stale buffer can be polled on several frames.
    for round in 1..=2 {
        mounted.apply_line("hunter2");
        assert!(
            mounted.drain().is_empty(),
            "round {round} replayed the password to the session"
        );
        assert_eq!(
            mounted.mirror(),
            pad(MIRROR_TAIL),
            "round {round}: the filler baseline is what is re-published"
        );
    }

    mounted.type_text("x");
    assert_eq!(mounted.drain_hex(), "78");
}

#[test]
fn a_line_that_starts_with_a_space_is_not_retyped_after_one_backspace_on_android() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    mounted.type_text("ls");
    mounted.key(Key::Named(NamedKey::Enter));
    assert_eq!(mounted.drain_hex(), "6c730d");
    mounted.backspace(true);
    assert_eq!(mounted.drain_hex(), "7f");
    assert_eq!(mounted.filler_units(), MIRROR_TAIL - 1);

    mounted.type_text(" hunter2");
    assert_eq!(
        mounted.drain_hex(),
        "2068756e74657232",
        "the line was typed"
    );
    let stale = mounted.mirror();
    mounted.key(Key::Named(NamedKey::Enter));
    assert_eq!(mounted.drain_hex(), "0d", "…and the Return went out");

    for round in 1..=2 {
        mounted.apply(&stale);
        assert!(
            mounted.drain().is_empty(),
            "round {round} retyped the submitted line"
        );
        assert_eq!(mounted.mirror(), pad(MIRROR_TAIL), "round {round}");
    }

    mounted.type_text(" ");
    assert_eq!(mounted.drain_hex(), "20", "a genuine space still lands");
}

#[test]
fn a_word_delete_past_the_cap_over_filler_reaches_the_session_as_one_backspace() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    mounted.apply("");
    assert_eq!(mounted.drain_hex(), "7f");
    assert_eq!(mounted.mirror(), pad(MIRROR_TAIL), "the window re-pads");
}

#[test]
fn two_backspaces_collapsed_into_one_snapshot_over_filler_reach_the_session_as_two() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    mounted.apply(&pad(MIRROR_TAIL - 2));
    assert_eq!(mounted.drain_hex(), "7f7f");
}

#[test]
fn a_blur_scrubs_a_live_composition_too() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);

    // A composing snapshot carries the whole platform mirror, so it counts as retained typing.
    let end = (MIRROR_TAIL + 7) as i32;
    mounted.root.event(
        &mut mounted.state,
        &InputEvent::Ime(ImeEvent::ApplyEditingState(EditingState {
            text: format!("{}hunter2", pad(MIRROR_TAIL)),
            selection_base: end,
            selection_extent: end,
            composing_base: MIRROR_TAIL as i32,
            composing_extent: end,
        })),
    );
    assert!(mounted.drain().is_empty(), "marked text is not committed");
    assert_eq!(
        mounted.published().text,
        format!("{}hunter2", pad(MIRROR_TAIL)),
        "it is live and echoed verbatim"
    );
    assert!(mounted.buffered_units() > 0, "…and buffered while it is");

    mounted.tap_outside_everything();
    assert_eq!(
        mounted.buffered_units(),
        0,
        "a blurred session keeps none of the composition either"
    );
    assert_eq!(mounted.published().text, pad(MIRROR_TAIL));
}

#[test]
fn a_whole_buffer_replacement_emits_nothing_and_re_publishes() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("rm -rf /tmp/x");
    mounted.drain();

    // What dictation, a replace-span rewrite or a bridge one frame behind look like.
    mounted.apply_line("wholly different text");
    assert!(
        mounted.drain().is_empty(),
        "an oversized single edit is a desync, not intent: nothing is emitted"
    );
    assert_eq!(
        mounted.line(),
        "rm -rf /tmp/x",
        "the mirror the source believes in is re-published, pulling the \
         platform back into step"
    );

    mounted.type_text("y");
    assert_eq!(mounted.drain_hex(), "79");
}

#[test]
fn a_mid_word_replacement_reaches_the_session_as_a_tail_rewrite() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("hekp");
    mounted.drain();

    // The keyboard suggestion replaces the whole word in one snapshot.
    mounted.apply_line("help");
    assert_eq!(
        mounted.drain_hex(),
        "7f7f6c70",
        "the tail from the first difference is deleted and retyped"
    );
    assert_eq!(mounted.line(), "help");
}

#[test]
fn a_backspace_reaches_the_session_exactly_once_on_either_platform() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("ab");
    mounted.drain();

    // Android: the key event and the echoed shortening.
    mounted.key(Key::Named(NamedKey::Backspace));
    mounted.apply_line("a");
    assert_eq!(mounted.drain_hex(), "7f", "one byte, not two");

    // iOS: the shortening alone.
    mounted.apply_line("");
    assert_eq!(mounted.drain_hex(), "7f");
}

#[test]
fn a_backspace_right_after_mount_and_right_after_enter_reaches_the_session_once() {
    let _serial = serial();
    let _owner = setup();
    for android in [false, true] {
        let mut mounted = Mounted::new();
        mounted.tap(IN_GRID);
        mounted.backspace(android);
        assert_eq!(mounted.drain_hex(), "7f", "after mount, android {android}");

        mounted.type_text("ls");
        if android {
            mounted.key(Key::Named(NamedKey::Enter));
        } else {
            mounted.type_text("\n");
        }
        assert_eq!(mounted.drain_hex(), "6c730d");
        mounted.backspace(android);
        assert_eq!(mounted.drain_hex(), "7f", "after Enter, android {android}");
    }
}

#[test]
fn typed_bytes_appear_in_the_grid_through_the_feeds_echo() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("hi");

    assert!(mounted.pump(), "the echo is due, so the pump publishes");
    let emulator = Rc::clone(&mounted.emulator);
    let emulator = emulator.borrow();
    let screen = emulator.screen();
    let (row, col) = screen.cursor_position();
    assert_eq!((row, col), (0, 2), "two cells printed, caret past them");
    let cells: String = (0..2)
        .filter_map(|col| screen.cell(0, col).map(|cell| cell.contents()))
        .collect();
    assert_eq!(cells, "hi", "the typed characters are on the grid");
}

#[test]
fn a_composing_range_emits_nothing_and_leaves_the_published_state_alone() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("a");
    mounted.drain();

    let end = (MIRROR_TAIL + 3) as i32;
    let composing = EditingState {
        text: format!("{}ani", pad(MIRROR_TAIL)),
        selection_base: end,
        selection_extent: end,
        composing_base: end - 2,
        composing_extent: end,
    };
    mounted.root.event(
        &mut mounted.state,
        &InputEvent::Ime(ImeEvent::ApplyEditingState(composing.clone())),
    );
    assert!(mounted.drain().is_empty(), "marked text is not committed");
    assert_eq!(
        mounted.published(),
        composing,
        "the surface echoes the composition verbatim, so republishing it \
         cannot destroy the platform's composition state"
    );

    mounted.apply_line("a\u{4f60}");
    assert_eq!(mounted.drain_hex(), "e4bda0");
}

#[test]
fn the_key_rail_is_absent_until_the_ime_is_up() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    let resting = node_labels(&mounted.root);
    assert!(
        !resting.iter().any(|label| label == "Escape"),
        "the resting screen is rail-free: {resting:?}"
    );

    mounted.set_bar(true);
    let raised = node_labels(&mounted.root);
    for name in RAIL_KEYS {
        assert!(
            raised.iter().any(|label| label == name),
            "{name} missing from {raised:?}"
        );
    }

    mounted.set_bar(false);
    assert!(
        !node_labels(&mounted.root)
            .iter()
            .any(|label| label == "Escape"),
        "…and it collapses again when the keyboard goes"
    );
}

const RAIL_KEYS: [&str; 6] = [
    "Escape",
    "Control",
    "Alt",
    "Tab",
    "History search",
    "Panes and tabs",
];

const RISE: f64 = SWIPE_THRESHOLD + 6.0;

#[test]
fn a_rail_tap_sends_its_sequence_and_keeps_the_grid_focused() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();

    mounted.tap_cap("Escape");
    assert_eq!(mounted.drain_hex(), "1b");

    mounted.tap_cap("Tab");
    assert_eq!(mounted.drain_hex(), "09");

    let ime = mounted
        .root
        .ime_state()
        .expect("a rail tap must never dismiss the keyboard");
    assert!(ime.active);
    assert_eq!(ime.hints, ImeHints::EXACT);

    mounted.type_text("q");
    assert_eq!(mounted.drain_hex(), "71");

    mounted.tap(IN_GRID);
    mounted.type_text("z");
    assert_eq!(mounted.drain_hex(), "7a");
}

#[test]
fn the_ctrl_latch_transforms_the_next_soft_keyboard_character() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();

    mounted.tap_cap("Control");
    assert!(
        mounted.drain().is_empty(),
        "a latch key sends nothing of its own"
    );
    assert_eq!(
        mounted.toggled("Control"),
        Some(Toggled::True),
        "the key shows itself armed"
    );

    // A character typed on the OS keyboard, not the rail, is the one the latch transforms.
    mounted.type_text("c");
    assert_eq!(mounted.drain_hex(), "03");

    mounted.frame();
    assert_eq!(
        mounted.toggled("Control"),
        Some(Toggled::False),
        "one shot: the latch disarmed itself, and the rail noticed"
    );
}

fn palette() -> Palette {
    Palette::from_theme(&frust_glyph::baseline())
}

#[test]
fn a_ctrl_tap_cycles_off_once_locked_off_with_three_looks() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();
    let colors = palette();
    let key = mounted.bounds("Control");
    let in_key = |scene: &RecScene, color| {
        rounded_in(scene, color)
            .into_iter()
            .any(|(o, s, _)| key.contains(o) && s.width <= KEY_SIZE + EPSILON)
    };

    let rest = mounted.scene();
    assert_eq!(mounted.toggled("Control"), Some(Toggled::False));
    assert!(!in_key(&rest, colors.selected) && !in_key(&rest, colors.on_selected));

    mounted.tap_cap("Control");
    let once = mounted.scene();
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Once);
    assert_eq!(mounted.toggled("Control"), Some(Toggled::True));
    assert!(in_key(&once, colors.selected), "the one-shot fill");
    assert!(!in_key(&once, colors.on_selected));
    assert!(!in_key(&once, colors.amber) && !in_key(&once, colors.amber_faint));

    mounted.tap_cap("Control");
    let locked = mounted.scene();
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);
    assert_eq!(mounted.toggled("Control"), Some(Toggled::Mixed));
    assert!(in_key(&locked, colors.on_selected), "the solid lock");
    assert!(!in_key(&locked, colors.selected));
    assert!(!in_key(&locked, colors.amber));
    let underline = rounded_in(&locked, colors.surface)
        .into_iter()
        .any(|(_, s, _)| (s.width - 16.0).abs() < EPSILON && (s.height - 2.0).abs() < EPSILON);
    assert!(underline, "the lock's underline");

    for _ in 0..3 {
        mounted.type_text("w");
    }
    assert_eq!(mounted.drain_hex(), "171717", "a lock survives every key");

    mounted.tap_cap("Control");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Off);
    assert_eq!(mounted.toggled("Control"), Some(Toggled::False));
    assert!(mounted.drain().is_empty());
}

#[test]
fn a_swipe_up_on_alt_arms_shift_for_the_next_sequence_only() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();

    mounted.swipe("Alt", RISE, PointerPhase::Up);
    assert!(mounted.drain().is_empty(), "arming sends nothing");
    assert!(mounted.seam.latch().shift);
    assert_eq!(
        mounted.seam.latch().alt,
        LatchState::Off,
        "alt itself untouched"
    );

    mounted.tap_cap("Tab");
    assert_eq!(mounted.drain_hex(), "1b5b5a", "back-tab, not \\t");
    assert!(!mounted.seam.latch().shift, "the sequence spent it");
    assert!(mounted.root.ime_state().is_some_and(|ime| ime.active));

    mounted.tap_cap("Tab");
    assert_eq!(mounted.drain_hex(), "09");
}

#[test]
fn an_armed_shift_never_transforms_a_typed_character() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();

    // `Shift` is not on the character path: the IME's own Shift already delivered the case.
    mounted.swipe("Alt", RISE, PointerPhase::Up);
    mounted.type_text("a");
    assert_eq!(mounted.drain_hex(), "61", "'a', byte for byte");
    assert!(
        !mounted.seam.latch().shift,
        "…and the one shot is spent even though it changed nothing"
    );
}

#[test]
fn a_back_tab_swipe_leaves_the_latch_armed_for_the_character_after_it() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();

    mounted.tap_cap("Control");
    mounted.swipe("Tab", RISE, PointerPhase::Up);
    assert_eq!(mounted.drain_hex(), "1b5b5a", "the sequence passes through");
    assert_eq!(
        mounted.toggled("Control"),
        Some(Toggled::True),
        "a multi-unit emission does not consume the latch"
    );
    mounted.type_text("a");
    assert_eq!(mounted.drain_hex(), "01", "Ctrl+a");
}

#[test]
fn each_swipe_up_sends_its_keys_alternate() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();

    for (label, hex) in [("Tab", "1b5b5a"), ("Escape", "7e"), ("Control", "7c")] {
        mounted.swipe(label, RISE, PointerPhase::Up);
        assert_eq!(mounted.drain_hex(), hex, "{label}'s alternate");
        assert_eq!(
            mounted.seam.latch(),
            ModifierLatch::NONE,
            "{label} armed nothing"
        );
    }
}

#[test]
fn a_swipe_back_below_the_threshold_is_a_tap_and_a_cancel_sends_nothing() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();

    let from = mounted.bounds("Escape").center();
    let high = Point::new(from.x, from.y - RISE);
    let back = Point::new(from.x, from.y - 4.0);
    drag(&mut mounted.root, &mut mounted.state, from, &[high]);
    assert_eq!(mounted.rail.lifted(), Some(RailSlot::Esc));
    drag_on(&mut mounted, back);
    assert_eq!(mounted.rail.lifted(), None, "lowered again: no pop");
    mounted
        .root
        .event(&mut mounted.state, &pointer(PointerPhase::Up, back));
    assert_eq!(mounted.drain_hex(), "1b", "the plain key");

    mounted.swipe("Escape", RISE, PointerPhase::Cancel);
    assert!(
        mounted.drain().is_empty(),
        "a cancelled swipe sends nothing"
    );
    assert_eq!(mounted.rail.lifted(), None);
    assert!(
        mounted.root.ime_state().is_some_and(|ime| ime.active),
        "and the keyboard stays"
    );
}

fn drag_on(mounted: &mut Mounted, to: Point) {
    mounted
        .root
        .event(&mut mounted.state, &pointer(PointerPhase::Move, to));
}

#[test]
fn the_pop_floats_over_the_grid_without_resizing_it() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(300.0));
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();
    let _ = mounted.emulator.borrow_mut().take_pending_resize();
    let amber = palette().amber;
    let pops = |scene: &RecScene| {
        rounded_in(scene, amber)
            .into_iter()
            .filter(|(_, s, _)| {
                (s.width - POP_WIDTH).abs() < EPSILON && (s.height - POP_HEIGHT).abs() < EPSILON
            })
            .collect::<Vec<_>>()
    };
    assert!(pops(&mounted.scene()).is_empty(), "no pop at rest");

    let key = mounted.bounds("Tab");
    let from = key.center();
    let high = Point::new(from.x, from.y - RISE);
    drag(&mut mounted.root, &mut mounted.state, from, &[high]);
    let held = mounted.scene();
    assert_eq!(mounted.rail.lifted(), Some(RailSlot::Tab));
    let pop = pops(&held);
    assert_eq!(pop.len(), 1, "the pop is up mid-swipe");
    let (origin, size, _) = pop[0];
    assert!(
        (origin.x + size.width / 2.0 - key.center().x).abs() < EPSILON,
        "centred on its key"
    );
    assert!(
        (origin.y + size.height - key.y1).abs() < EPSILON,
        "rising from the key's foot"
    );
    let painted = |color| held.rounded_fills.iter().rposition(|f| f.3 == color);
    assert!(
        painted(amber) > painted(palette().raised),
        "painted after the main tree"
    );
    assert_eq!(
        mounted.emulator.borrow_mut().take_pending_resize(),
        None,
        "the pop floats: the grid keeps its size"
    );

    mounted
        .root
        .event(&mut mounted.state, &pointer(PointerPhase::Up, high));
    assert!(pops(&mounted.scene()).is_empty(), "gone on release");
    assert_eq!(mounted.emulator.borrow_mut().take_pending_resize(), None);
}

/// The Compact bar the rail replaced: 34 px caps on a 6 px pad.
const OLD_BAR_HEIGHT: f64 = 46.0;

#[test]
fn the_band_is_64_px_over_the_inset_and_18_px_taller_than_the_old_bar() {
    let _serial = serial();
    let _owner = setup();
    let inset = 300.0;
    provide_context(ime_bottom_inset(inset));
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    let full = mounted.bounds(LABEL);
    mounted.set_bar(true);
    let grid = mounted.bounds(LABEL);

    assert_eq!(RAIL_HEIGHT, 64.0);
    let band = full.height() - grid.height();
    assert!(
        (band - (RAIL_HEIGHT + inset)).abs() < EPSILON,
        "band {band} over a {inset} px inset"
    );
    let old_grid = PHONE.height - OLD_BAR_HEIGHT - inset;
    assert!(
        (old_grid - grid.height() - 18.0).abs() < EPSILON,
        "the grid is 18 px shorter than over the old bar: {}",
        grid.height()
    );
}

const NARROW_PHONE_W: f64 = 360.0;

#[test]
fn the_three_groups_fit_a_narrow_phone_and_every_key_is_44_px_square() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.surface = Size::new(NARROW_PHONE_W, PHONE.height);
    let scene = mounted.scene();

    let keys = RAIL_KEYS.map(|label| mounted.bounds(label));
    for key in &keys {
        let square =
            (key.width() - KEY_SIZE).abs() < EPSILON && (key.height() - KEY_SIZE).abs() < EPSILON;
        assert!(square, "{key:?}");
    }
    for pair in keys.windows(2) {
        assert!(pair[0].x1 <= pair[1].x0 + EPSILON, "{pair:?} overlap");
    }

    // The nub is the one 50 px circle in the same fill; the capsules are wider.
    let mut capsules: Vec<(Point, Size)> = rounded_in(&scene, palette().raised)
        .into_iter()
        .filter(|(_, s, _)| {
            (s.height - GROUP_HEIGHT).abs() < EPSILON && s.width > NUB_SLOT + EPSILON
        })
        .map(|(o, s, _)| (o, s))
        .collect();
    capsules.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    capsules.dedup_by(|a, b| (a.0.x - b.0.x).abs() < EPSILON);
    assert_eq!(
        capsules.len(),
        2,
        "the key and smart capsules: {capsules:?}"
    );
    let (keys_at, keys_size) = capsules[0];
    let (smart_at, smart_size) = capsules[1];
    assert!(keys_at.x >= 0.0 && smart_at.x + smart_size.width <= NARROW_PHONE_W);
    assert!(
        smart_at.x - (keys_at.x + keys_size.width) >= NUB_SLOT - EPSILON,
        "room for the nub slot between them"
    );
    assert!(keys[3].x1 <= keys_at.x + keys_size.width && keys[4].x0 >= smart_at.x);
    let nub = mounted.bounds(NUB_GROUP);
    assert!(
        nub.x0 >= keys_at.x + keys_size.width && nub.x1 <= smart_at.x,
        "the nub fills the slot between the capsules: {nub:?}"
    );
}

#[test]
fn the_context_key_follows_the_alternate_screen() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();
    let shell = |m: &Mounted| shows(m, "History search") && !shows(m, "Command");

    assert!(shell(&mounted), "the shell lane");
    mounted.tap_cap("History search");
    assert_eq!(mounted.drain_hex(), "12", "Ctrl-R");

    mounted.emulator.borrow_mut().feed(b"\x1b[?1049h");
    mounted
        .generation
        .set(mounted.generation.get_untracked() + 1);
    mounted.frame();
    assert!(shows(&mounted, "Command") && !shows(&mounted, "History search"));
    mounted.tap_cap("Command");
    assert_eq!(mounted.drain_hex(), "3a", "a typed ':'");

    mounted.emulator.borrow_mut().feed(b"\x1b[?1049l");
    mounted
        .generation
        .set(mounted.generation.get_untracked() + 1);
    mounted.frame();
    assert!(shell(&mounted), "back on the shell lane");
}

#[test]
fn the_mux_key_toggles_mux_open() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();
    assert!(!mounted.rail.mux_open.get_untracked());
    assert_eq!(mounted.expanded(MUX_KEY), Some(false));

    mounted.tap_cap(MUX_KEY);
    assert!(mounted.rail.mux_open.get_untracked());
    assert_eq!(mounted.expanded(MUX_KEY), Some(true));
    assert!(mounted.drain().is_empty(), "the toggle sends nothing");
    assert!(mounted.root.ime_state().is_some_and(|ime| ime.active));

    mounted.tap_cap(MUX_KEY);
    assert!(!mounted.rail.mux_open.get_untracked());
}

const MUX_KEY: &str = "Panes and tabs";

#[test]
fn arming_ctrl_closes_the_mux_panel() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.tap_cap(MUX_KEY);
    assert!(mounted.rail.mux_open.get_untracked());

    mounted.tap_cap("Control");
    assert!(!mounted.rail.mux_open.get_untracked());
    assert_eq!(mounted.toggled("Control"), Some(Toggled::True));
}

#[test]
fn the_band_going_away_closes_the_mux_panel() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.tap_cap(MUX_KEY);
    assert!(mounted.rail.mux_open.get_untracked());

    mounted.set_bar(false);
    mounted.set_bar(true);
    assert!(!mounted.rail.mux_open.get_untracked());
    assert_eq!(mounted.expanded(MUX_KEY), Some(false));
}

#[test]
fn a_sideways_swipe_on_the_mux_key_neither_opens_the_panel_nor_sends_a_byte() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();
    let from = mounted.bounds(MUX_KEY).center();
    let to = Point::new(from.x - SWIPE_THRESHOLD - 6.0, from.y);
    drag(&mut mounted.root, &mut mounted.state, from, &[to]);
    mounted.frame();
    mounted
        .root
        .event(&mut mounted.state, &pointer(PointerPhase::Up, to));
    mounted.frame();
    assert!(!mounted.rail.mux_open.get_untracked());
    assert!(mounted.drain().is_empty());
    assert!(mounted.root.ime_state().is_some_and(|ime| ime.active));
}

/// The Collapsed band's row budget: without `Home`/`End`, the row fits it.
const COLLAPSED_ROW_W: f64 = 580.0;

fn shows(mounted: &Mounted, label: &str) -> bool {
    node_labels(&mounted.root).iter().any(|l| l == label)
}

#[test]
fn the_tablet_tier_is_up_with_no_keyboard_and_sends_home_end_and_the_arrows() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::tablet(WidthBand::Full);
    mounted.tap(IN_GRID);
    mounted.drain();

    for name in [
        "Control",
        "Escape",
        "Home",
        "End",
        "Page up",
        "Delete",
        "Function keys",
        "Up arrow",
        "Left arrow",
        "Down arrow",
        "Right arrow",
    ] {
        assert!(shows(&mounted, name), "{name} missing with no keyboard up");
    }
    assert!(!shows(&mounted, "F1"), "the Fn row starts closed");

    mounted.tap_cap("Home");
    assert_eq!(mounted.drain_hex(), "1b5b48");
    mounted.tap_cap("End");
    assert_eq!(mounted.drain_hex(), "1b5b46");
    mounted.tap_cap("Up arrow");
    assert_eq!(mounted.drain_hex(), "1b5b41");
    mounted.tap_cap("Right arrow");
    assert_eq!(mounted.drain_hex(), "1b5b43");
    mounted.tap_cap("Shift");
    mounted.tap_cap("Home");
    assert_eq!(mounted.drain_hex(), "1b5b48", "Home has no shifted form");

    let ime = mounted
        .root
        .ime_state()
        .expect("a Tablet cap hands focus off like a Compact one");
    assert!(ime.active);
}

#[test]
fn the_fn_cap_opens_the_f_key_row_and_each_f_key_takes_one_modifier() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::tablet(WidthBand::Full);
    mounted.tap(IN_GRID);
    mounted.drain();

    mounted.tap_cap("Function keys");
    assert!(mounted.drain().is_empty(), "Fn sends nothing of its own");
    assert_eq!(mounted.toggled("Function keys"), Some(Toggled::True));
    assert!(shows(&mounted, "F1") && shows(&mounted, "F12"));

    mounted.tap_cap("F1");
    assert_eq!(mounted.drain_hex(), "1b4f50");
    mounted.tap_cap("F12");
    assert_eq!(mounted.drain_hex(), "1b5b32347e");
    mounted.tap_cap("Shift");
    mounted.tap_cap("F5");
    assert_eq!(mounted.drain_hex(), "1b5b31353b327e", "CSI 15;2~");
    mounted.tap_cap("Control");
    mounted.tap_cap("F5");
    assert_eq!(mounted.drain_hex(), "1b5b31353b357e", "CSI 15;5~");
    mounted.frame();
    assert_eq!(
        mounted.toggled("Control"),
        Some(Toggled::False),
        "the F-key spent Ctrl"
    );
    mounted.tap_cap("Alt");
    mounted.tap_cap("F1");
    assert_eq!(mounted.drain_hex(), "1b5b313b3350", "CSI 1;3P");

    // One parameter per key: Shift wins, Ctrl stays armed for what follows.
    mounted.tap_cap("Control");
    mounted.tap_cap("Shift");
    mounted.tap_cap("F6");
    assert_eq!(mounted.drain_hex(), "1b5b31373b327e");
    mounted.frame();
    assert_eq!(mounted.toggled("Control"), Some(Toggled::True));

    mounted.tap_cap("Function keys");
    assert!(!shows(&mounted, "F1"), "a second tap closes the row");
    assert_eq!(mounted.toggled("Function keys"), Some(Toggled::False));
}

#[test]
fn the_collapsed_tablet_tier_drops_home_and_end_and_fits_its_row_budget() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::tablet(WidthBand::Collapsed);
    mounted.surface = Size::new(COLLAPSED_ROW_W, TABLET.height);
    mounted.frame();
    assert!(!shows(&mounted, "Home") && !shows(&mounted, "End"));
    assert!(shows(&mounted, "Page up") && shows(&mounted, "Function keys"));

    let scene = mounted.frame_at_width(COLLAPSED_ROW_W);
    let caps_of = |height: f64| {
        let mut caps: Vec<(Point, Size)> = Vec::new();
        for (origin, size, _, _) in &scene.rounded_fills {
            let seen = |(at, _): &(Point, Size)| {
                (at.x - origin.x).abs() < EPSILON && (at.y - origin.y).abs() < EPSILON
            };
            if (size.height - height).abs() < EPSILON && !caps.iter().any(seen) {
                caps.push((*origin, *size));
            }
        }
        caps
    };
    let row = caps_of(TABLET_CAP_HEIGHT);
    assert_eq!(row.len(), BarKey::TABLET_ORDER.len() - 2, "{row:?}");
    let arrows = caps_of(ARROW_CAP_HEIGHT);
    assert_eq!(arrows.len(), 4, "the inverted-T's four cells: {arrows:?}");
    for (origin, size) in row.iter().chain(&arrows) {
        assert!(
            origin.x + size.width <= COLLAPSED_ROW_W + EPSILON,
            "a cap runs past {COLLAPSED_ROW_W}: {origin:?} {size:?}"
        );
    }
    let top = arrows
        .iter()
        .map(|(o, _)| o.y)
        .fold(f64::INFINITY, f64::min);
    let upper = arrows.iter().filter(|(o, _)| (o.y - top).abs() < EPSILON);
    assert_eq!(upper.count(), 1, "one cell on top, three under it");
}

#[test]
fn hiding_the_tablet_tier_unmounts_every_cap() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::tablet(WidthBand::Full);
    assert!(shows(&mounted, "Escape"));
    mounted.tablet.expect("a Tablet mount").shown.set(false);
    mounted.frame();
    assert!(!shows(&mounted, "Escape") && !shows(&mounted, "Home"));
}

#[test]
fn a_read_only_session_never_shows_the_tablet_tier() {
    let _serial = serial();
    let _owner = setup();
    let mounted = Mounted::read_only_tablet(false);
    assert!(
        !shows(&mounted, "Escape"),
        "the screen's own read-only gate"
    );

    // The bar is up on the first frame, before the grid publishes read-only; the seam hides it.
    let mut mounted = Mounted::read_only_tablet(true);
    assert!(shows(&mounted, "Escape"), "the forced first frame");
    mounted.frame();
    assert!(!shows(&mounted, "Escape"), "the seam's read-only gate");
}

#[test]
fn a_blur_scrubs_what_was_typed() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.type_text("hunter2");
    mounted.drain();
    assert!(mounted.buffered_units() > 0, "it is buffered while live");

    mounted.tap_outside_everything();
    assert!(
        mounted.root.ime_state().is_none(),
        "the tap really did blur (no surface is published any more)"
    );
    assert_eq!(
        mounted.buffered_units(),
        0,
        "a blurred session keeps none of it"
    );
    assert_eq!(mounted.line(), "");
}

#[test]
fn a_rail_hand_off_is_not_a_blur_and_keeps_the_line_typeable() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.type_text("ls -l");
    mounted.drain();

    // Same session, still being typed into: scrubbing here would cost the next Backspace.
    mounted.tap_cap("Escape");
    assert_eq!(mounted.drain_hex(), "1b");
    assert_eq!(mounted.line(), "ls -l", "the baseline survives a hand-off");

    let mut shorter = mounted.mirror();
    shorter.pop();
    mounted.apply(&shorter);
    assert_eq!(mounted.drain_hex(), "7f", "…so backspace still emits");
}

#[test]
fn unmounting_the_grid_scrubs_the_session() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("hunter2");
    mounted.drain();
    assert!(mounted.buffered_units() > 0);

    mounted.unmount();
    assert_eq!(
        mounted.buffered_units(),
        0,
        "the grid's own teardown drops what the session buffered"
    );
}

#[test]
fn a_read_only_grid_is_never_an_ime_client_and_emits_nothing() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::with_read_only(true);

    mounted.tap(IN_GRID);
    assert!(
        mounted.root.ime_state().is_none(),
        "a read-only grid claims no focus and publishes no surface"
    );

    // The focus gate is the read-only gate; an event at the root must still derive nothing.
    mounted.apply("ls");
    mounted.key(Key::Named(NamedKey::Enter));
    assert!(mounted.drain().is_empty(), "and it emits nothing at all");

    mounted.set_bar(true);
    assert!(
        !node_labels(&mounted.root)
            .iter()
            .any(|label| label == "Escape"),
        "a read-only terminal has no key bar"
    );
}

#[test]
fn a_keyboard_paste_is_sanitised_and_bracketed_like_the_chip_paste() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    mounted.paste("ls\r\n\x1b[201~x\x07\n");
    assert_eq!(
        mounted.drain(),
        b"ls\r[201~x\r",
        "controls stripped, each line ending one CR"
    );

    mounted.emulator.borrow_mut().feed(b"\x1b[?2004h");
    mounted.paste("a\nb");
    assert_eq!(mounted.drain(), b"\x1b[200~a\rb\x1b[201~");

    mounted.emulator.borrow_mut().feed(b"\x1b[?2004l");
    mounted.paste("c\nd");
    assert_eq!(mounted.drain(), b"c\rd");

    mounted.paste("\x1b\x00");
    assert!(mounted.drain().is_empty(), "nothing left, nothing sent");
}

#[test]
fn a_keyboard_paste_leaves_an_armed_latch_untouched() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    mounted.seam.press_bar_key(BarKey::Ctrl);
    mounted.paste("c");
    assert_eq!(mounted.drain(), b"c", "a paste is literal text");
    assert!(
        mounted.seam.latch().ctrl.armed(),
        "and does not spend the latch"
    );
}

fn lock(mounted: &Mounted, modifier: Modifier) {
    mounted.seam.cycle_latch(modifier);
    mounted.seam.cycle_latch(modifier);
}

fn typed_with(mounted: &mut Mounted, text: &str, modifiers: Modifiers) {
    mounted.root.event(
        &mut mounted.state,
        &InputEvent::Key(KeyEvent {
            key: Key::Character(text.to_string()),
            modifiers,
            repeat: false,
        }),
    );
}

#[test]
fn a_locked_ctrl_transforms_every_character_until_it_is_cycled_off() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    lock(&mounted, Modifier::Ctrl);
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);
    for _ in 0..3 {
        mounted.type_text("w");
    }
    assert_eq!(mounted.drain_hex(), "171717");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);

    mounted.seam.press_bar_key(BarKey::Left);
    mounted.seam.press_bar_key(BarKey::Tab);
    assert_eq!(mounted.drain_hex(), "1b5b4409");
    assert_eq!(
        mounted.seam.latch().ctrl,
        LatchState::Locked,
        "a sequence key and Tab leave the lock"
    );

    mounted.seam.cycle_latch(Modifier::Ctrl);
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Off);
    mounted.type_text("c");
    assert_eq!(mounted.drain_hex(), "63");
}

#[test]
fn a_locked_alt_prefixes_every_character() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    lock(&mounted, Modifier::Alt);
    mounted.type_text("b");
    assert_eq!(mounted.drain_hex(), "1b62");
    mounted.type_text("f");
    assert_eq!(mounted.drain_hex(), "1b66");
    assert_eq!(mounted.seam.latch().alt, LatchState::Locked);
}

#[test]
fn a_hardware_modifier_leaves_no_state_and_a_rail_lock_survives_hardware_keys() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    typed_with(&mut mounted, "c", ctrl);
    assert_eq!(mounted.drain_hex(), "03");
    assert_eq!(mounted.seam.latch(), ModifierLatch::NONE);

    lock(&mounted, Modifier::Ctrl);
    typed_with(&mut mounted, "c", Modifiers::default());
    assert_eq!(mounted.drain_hex(), "03");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);
}

fn held(shift: bool, alt: bool, ctrl: bool) -> Modifiers {
    Modifiers {
        shift,
        alt,
        ctrl,
        ..Modifiers::default()
    }
}

const META: Modifiers = Modifiers {
    meta: true,
    ..Modifiers::NONE
};

fn key_event(key: &Key, modifiers: Modifiers) -> InputEvent {
    InputEvent::Key(KeyEvent {
        key: key.clone(),
        modifiers,
        repeat: false,
    })
}

/// Whether the focus path answered the press `Handled`.
fn press_with(mounted: &mut Mounted, key: &Key, modifiers: Modifiers) -> bool {
    let event = key_event(key, modifiers);
    mounted.root.event(&mut mounted.state, &event).handled
}

fn release(mounted: &mut Mounted, key: &Key) -> bool {
    let event = InputEvent::KeyUp(KeyEvent {
        key: key.clone(),
        modifiers: Modifiers::default(),
        repeat: false,
    });
    mounted.root.event(&mut mounted.state, &event).handled
}

fn hardware_cases() -> Vec<(Key, Modifiers, &'static str)> {
    let named = Key::Named;
    let (shift, alt, ctrl) = (
        held(true, false, false),
        held(false, true, false),
        held(false, false, true),
    );
    vec![
        (named(NamedKey::PageUp), Modifiers::default(), "1b5b357e"),
        (named(NamedKey::PageDown), Modifiers::default(), "1b5b367e"),
        (named(NamedKey::ArrowLeft), ctrl, "1b5b313b3544"),
        (named(NamedKey::ArrowRight), alt, "1b5b313b3343"),
        (named(NamedKey::ArrowUp), shift, "1b5b313b3241"),
        (
            named(NamedKey::ArrowUp),
            held(true, false, true),
            "1b5b313b3641",
        ),
        (
            named(NamedKey::ArrowDown),
            held(false, true, true),
            "1b5b313b3742",
        ),
        (named(NamedKey::Home), ctrl, "1b5b313b3548"),
        (named(NamedKey::End), shift, "1b5b313b3246"),
        (named(NamedKey::PageUp), ctrl, "1b5b353b357e"),
        (named(NamedKey::Insert), shift, "1b5b323b327e"),
        (named(NamedKey::Delete), ctrl, "1b5b333b357e"),
        (named(NamedKey::F1), held(true, false, true), "1b5b313b3650"),
        (named(NamedKey::F5), alt, "1b5b31353b337e"),
        (named(NamedKey::Tab), shift, "1b5b5a"),
        (named(NamedKey::Tab), ctrl, "09"),
        (named(NamedKey::Tab), alt, "1b09"),
        (Key::Character(" ".to_string()), ctrl, "00"),
        (
            Key::Character(" ".to_string()),
            held(false, true, true),
            "1b00",
        ),
        (Key::Character("c".to_string()), ctrl, "03"),
        (Key::Character("b".to_string()), alt, "1b62"),
        (named(NamedKey::ArrowLeft), META, "1b5b44"),
    ]
}

#[test]
fn a_hardware_key_sends_paging_bytes_and_the_xterm_form_of_its_held_modifiers() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    for (key, modifiers, expected) in hardware_cases() {
        assert!(press_with(&mut mounted, &key, modifiers), "{key:?}");
        assert_eq!(mounted.drain_hex(), expected, "{key:?} {modifiers:?}");
        assert_eq!(mounted.seam.latch(), ModifierLatch::NONE, "{key:?}");
    }
}

#[test]
fn a_rail_latch_keeps_its_own_rules_beside_held_hardware_modifiers() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    mounted.seam.cycle_latch(Modifier::Ctrl);
    press_with(
        &mut mounted,
        &Key::Named(NamedKey::ArrowLeft),
        Modifiers::default(),
    );
    assert_eq!(mounted.drain_hex(), "1b5b44");
    assert_eq!(mounted.seam.latch(), ModifierLatch::CTRL, "still armed");
    mounted.seam.cycle_latch(Modifier::Ctrl);

    press_with(
        &mut mounted,
        &Key::Named(NamedKey::ArrowUp),
        held(true, false, false),
    );
    assert_eq!(mounted.drain_hex(), "1b5b313b3241");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);
}

#[test]
fn ctrl_space_sends_nul_from_a_hardware_key_and_from_the_rail_latch() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    mounted.seam.cycle_latch(Modifier::Ctrl);
    mounted.type_text(" ");
    assert_eq!(mounted.drain_hex(), "00");
    assert_eq!(
        mounted.seam.latch(),
        ModifierLatch::NONE,
        "the one shot is spent"
    );

    lock(&mounted, Modifier::Ctrl);
    mounted.type_text(" ");
    mounted.type_text("c");
    assert_eq!(mounted.drain_hex(), "0003");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);
}

#[test]
fn a_meta_character_sends_nothing_and_the_focused_grid_ignores_it() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();
    mounted.seam.cycle_latch(Modifier::Ctrl);

    let handled = press_with(&mut mounted, &Key::Character("k".to_string()), META);
    assert!(!handled, "the grid answers Ignored");
    assert!(mounted.drain().is_empty());
    assert_eq!(mounted.seam.latch(), ModifierLatch::CTRL, "still armed");
    assert!(
        mounted
            .seam
            .absorb(&key_event(&Key::Character("k".to_string()), META))
            .is_none()
    );
}

#[test]
fn a_key_release_is_ignored_and_only_its_press_sends_bytes() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    for (key, bytes) in [
        (Key::Named(NamedKey::ArrowUp), "1b5b41"),
        (Key::Character("a".to_string()), "61"),
    ] {
        assert!(press_with(&mut mounted, &key, Modifiers::default()));
        assert_eq!(mounted.drain_hex(), bytes, "{key:?}");
        assert!(!release(&mut mounted, &key), "{key:?} release is Ignored");
        assert!(mounted.drain().is_empty(), "{key:?}");
    }
}

#[test]
fn a_read_only_session_sends_no_hardware_form() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::with_read_only(true);
    mounted.tap(IN_GRID);
    mounted.drain();

    for (key, modifiers, _) in hardware_cases() {
        press_with(&mut mounted, &key, modifiers);
        assert!(mounted.seam.absorb(&key_event(&key, modifiers)).is_none());
    }
    mounted.seam.cycle_latch(Modifier::Ctrl);
    mounted.type_text(" ");
    assert!(mounted.drain().is_empty());
}

#[test]
fn a_rail_chord_sends_its_control_byte_from_off_once_and_locked() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.drain();
    let chord = RailKey::Chord('c');

    mounted.seam.press_rail_key(chord);
    assert_eq!(mounted.drain_hex(), "03");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Off);

    mounted.seam.cycle_latch(Modifier::Ctrl);
    mounted.seam.press_rail_key(chord);
    assert_eq!(mounted.drain_hex(), "03");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Off, "Once is spent");

    lock(&mounted, Modifier::Ctrl);
    mounted.seam.press_rail_key(chord);
    assert_eq!(mounted.drain_hex(), "03");
    assert_eq!(
        mounted.seam.latch().ctrl,
        LatchState::Locked,
        "a lock stays"
    );
}

#[test]
fn the_rail_literals_and_back_tab_send_their_bytes() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.drain();

    mounted.seam.press_rail_key(RailKey::Tilde);
    mounted.seam.press_rail_key(RailKey::Pipe);
    assert_eq!(mounted.drain_hex(), "7e7c");

    mounted.seam.cycle_latch(Modifier::Shift);
    mounted.seam.press_rail_key(RailKey::BackTab);
    assert_eq!(mounted.drain_hex(), "1b5b5a");
    assert!(mounted.seam.latch().shift, "back-tab spends no Shift");
}

#[test]
fn a_read_only_seam_refuses_every_rail_entry_point() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::with_read_only(true);
    mounted.drain();

    for modifier in [Modifier::Ctrl, Modifier::Alt, Modifier::Shift] {
        assert!(mounted.seam.cycle_latch(modifier).is_none());
    }
    for key in [
        RailKey::Tilde,
        RailKey::Pipe,
        RailKey::BackTab,
        RailKey::Chord('c'),
    ] {
        assert!(mounted.seam.press_rail_key(key).is_none(), "{key:?}");
    }
    assert!(mounted.drain().is_empty());
    assert_eq!(mounted.seam.latch(), ModifierLatch::NONE);
}

#[test]
fn a_paste_bypasses_a_locked_latch_too() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.drain();

    lock(&mounted, Modifier::Ctrl);
    mounted.paste("c");
    assert_eq!(mounted.drain(), b"c");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Locked);
}

#[test]
fn every_rail_and_bar_press_reads_back_its_echo_label() {
    let _serial = serial();
    let _owner = setup();
    let mounted = Mounted::new();
    let label = |emission: Option<Emission>| emission.and_then(|e| e.echo).map(echo_label);
    let seam = &mounted.seam;

    assert_eq!(
        label(seam.cycle_latch(Modifier::Ctrl)).as_deref(),
        Some("ctrl \u{b7} pick a chord or type any key")
    );
    assert_eq!(
        label(seam.cycle_latch(Modifier::Ctrl)).as_deref(),
        Some("ctrl locked \u{b7} tap to release")
    );
    assert_eq!(
        label(seam.cycle_latch(Modifier::Ctrl)).as_deref(),
        Some("ctrl off")
    );
    assert_eq!(
        label(seam.cycle_latch(Modifier::Shift)).as_deref(),
        Some("shift one-shot")
    );
    assert_eq!(
        label(seam.press_rail_key(RailKey::Chord('c'))).as_deref(),
        Some("sent ^C")
    );
    assert_eq!(
        label(seam.press_bar_key(BarKey::PageUp)).as_deref(),
        Some("sent PgUp")
    );
    assert_eq!(
        label(seam.press_rail_key(RailKey::BackTab)).as_deref(),
        Some("sent \u{21e7}\u{21e5}")
    );
}

#[test]
fn the_alternate_screen_reads_through_the_seam() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    assert!(!mounted.seam.alternate_screen());

    mounted.emulator.borrow_mut().feed(b"\x1b[?1049h");
    assert!(mounted.seam.alternate_screen());
    mounted.emulator.borrow_mut().feed(b"\x1b[?1049l");
    mounted.frame();
    assert!(!mounted.seam.alternate_screen());
}

#[test]
fn the_tablet_bar_shows_a_locked_ctrl_armed_and_its_tap_releases_it() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::tablet(WidthBand::Full);

    lock(&mounted, Modifier::Ctrl);
    mounted.frame();
    assert_eq!(mounted.toggled("Control"), Some(Toggled::True));

    mounted.tap_cap("Control");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Off);
    assert_eq!(mounted.toggled("Control"), Some(Toggled::False));
}

#[test]
fn a_read_only_seam_refuses_a_paste() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::with_read_only(true);
    mounted.paste("ls\n");
    assert!(mounted.seam.paste("ls\n").is_none());
    assert!(mounted.drain().is_empty());
}

#[test]
fn a_rail_over_a_read_only_session_emits_nothing_either() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::read_only_with_bar();
    mounted.set_bar(true);
    assert!(
        node_labels(&mounted.root)
            .iter()
            .any(|label| label == "Escape"),
        "the rail really is mounted for this one"
    );

    for key in ["Escape", "Tab", "History search"] {
        mounted.tap_cap(key);
    }
    for key in ["Escape", "Control", "Tab"] {
        mounted.swipe(key, RISE, PointerPhase::Up);
    }
    assert!(
        mounted.drain().is_empty(),
        "a key over a read-only session derives nothing and sends nothing"
    );

    // Shift too, through Alt's swipe: its one shot would otherwise outlive the gate.
    mounted.swipe("Alt", RISE, PointerPhase::Up);
    for latch in ["Control", "Alt"] {
        mounted.tap_cap(latch);
        assert_eq!(
            mounted.toggled(latch),
            Some(Toggled::False),
            "{latch} armed behind the read-only gate"
        );
    }
    assert_eq!(mounted.seam.latch(), ModifierLatch::NONE);
    assert!(
        mounted.drain().is_empty(),
        "and no latch tap derived a byte either"
    );
}

#[test]
fn a_long_line_stays_byte_correct_across_a_window_re_anchor() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);

    // Past the mirror cap, so at least one re-anchor fires.
    let line: String = (0..200)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    mounted.type_text(&line);

    assert_eq!(
        mounted.drain(),
        line.as_bytes(),
        "every keystroke reached the session, in order, across the trim"
    );
    assert!(
        line.contains(&mounted.line()),
        "the republished window is a slice of what was actually typed"
    );

    let mut shorter = mounted.mirror();
    shorter.pop();
    mounted.apply(&shorter);
    assert_eq!(
        mounted
            .drain()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        "7f"
    );
}

#[test]
fn input_and_output_share_one_feed_without_interleaving() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.type_text("x");

    // The echo is still its own write and still first, the order `DemoFeed` documents.
    mounted
        .feed
        .borrow_mut()
        .set_elapsed(Duration::from_millis(200));
    let mut writes: Vec<Vec<u8>> = Vec::new();
    mounted
        .feed
        .borrow_mut()
        .drain_output(&mut |bytes| writes.push(bytes.to_vec()));
    assert_eq!(writes.first().map(Vec::as_slice), Some(b"x".as_slice()));
    assert!(writes.len() > 1, "the replay kept flowing too");
}

const NUB_GROUP: &str = "Arrow and paging keys";

const NUB_KEYS: [(&str, &str); 9] = [
    ("Up arrow", "1b5b41"),
    ("Down arrow", "1b5b42"),
    ("Left arrow", "1b5b44"),
    ("Right arrow", "1b5b43"),
    ("Home", "1b5b48"),
    ("Page up", "1b5b357e"),
    ("Page down", "1b5b367e"),
    ("End", "1b5b46"),
    ("Delete", "1b5b337e"),
];

const RIGHT: &str = "1b5b43";

const ARROW_BYTES: usize = 3;

/// The paint-clock step the repeat tests drive frames at.
const STEP_MS: usize = 5;

impl Mounted {
    fn nub(&self) -> Point {
        self.bounds(NUB_GROUP).center()
    }

    fn paint_at(&mut self, at_ms: usize) -> RecScene {
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.surface,
            ms(at_ms as f64),
        )
    }

    /// Frames every [`STEP_MS`] over `[from, to]`, as a live display would paint them.
    fn run_clock(&mut self, from: usize, to: usize) {
        for at in (from..=to).step_by(STEP_MS) {
            self.paint_at(at);
        }
    }

    fn release(&mut self, phase: PointerPhase, at: Point) {
        self.root.event(&mut self.state, &pointer(phase, at));
    }

    /// Down on the nub and hold still past the hold time: the strip's cells, left to right.
    fn hold_nub(&mut self) -> Vec<Rect> {
        let nub = self.nub();
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Down, nub));
        self.paint_at(0);
        let scene = self.paint_at(600);
        assert!(self.rail.paging_open(), "a 600 ms hold opens the strip");
        strip_cells(&scene)
    }

    fn echo_label(&self) -> Option<String> {
        self.rail.echo.get_untracked().map(|note| note.label)
    }

    fn click_node(&mut self, label: &str) {
        let id = self
            .root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("no node labelled {label:?}"));
        self.root
            .perform_accessibility_action(&mut self.state, id, Action::Click);
    }
}

fn strip_cells(scene: &RecScene) -> Vec<Rect> {
    let mut cells: Vec<Rect> = scene
        .rounded
        .iter()
        .filter(|(_, s)| (s.width - 46.0).abs() < EPSILON && (s.height - 44.0).abs() < EPSILON)
        .map(|(o, s)| Rect::from_origin_size(*o, *s))
        .collect();
    cells.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    cells
}

fn rail_up() -> Mounted {
    let mut mounted = Mounted::new();
    mounted.tap(IN_GRID);
    mounted.set_bar(true);
    mounted.drain();
    mounted
}

/// Repeats a drag held `offset` from the nub's centre sends over `span_ms` of paint clock.
fn repeats_while_held(mounted: &mut Mounted, offset: Vec2, span_ms: usize) -> usize {
    let from = mounted.nub();
    drag(
        &mut mounted.root,
        &mut mounted.state,
        from,
        &[from + offset],
    );
    assert_eq!(
        mounted.drain_hex(),
        RIGHT,
        "sent once on entering the direction"
    );
    mounted.run_clock(0, span_ms);
    let repeats = mounted.drain_hex();
    assert_eq!(repeats.len() % RIGHT.len(), 0);
    assert_eq!(
        repeats.replace(RIGHT, ""),
        "",
        "only right arrows: {repeats}"
    );
    mounted.release(PointerPhase::Up, from + offset);
    mounted.run_clock(span_ms, span_ms + 500);
    assert!(mounted.drain().is_empty(), "Up sends nothing more");
    repeats.len() / RIGHT.len()
}

#[test]
fn a_nub_drag_sends_an_arrow_at_once_then_repeats_faster_the_farther_it_goes() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();

    let from = mounted.nub();
    let right = from + Vec2::new(DEAD_ZONE + 10.0, 0.0);
    drag(&mut mounted.root, &mut mounted.state, from, &[right]);
    assert_eq!(mounted.drain_hex(), RIGHT, "1b 5b 43 once, immediately");
    mounted.run_clock(0, FIRST_REPEAT.as_millis() as usize - 2 * STEP_MS);
    assert!(
        mounted.drain().is_empty(),
        "nothing before the first repeat"
    );
    mounted.run_clock(FIRST_REPEAT.as_millis() as usize, 1000);
    assert!(
        mounted.drain().len() >= 3 * ARROW_BYTES,
        "repeats past the first delay"
    );
    mounted.release(PointerPhase::Up, right);
    mounted.frame();

    let near = repeats_while_held(&mut mounted, Vec2::new(DEAD_ZONE + 2.0, 0.0), 1000);
    let far = repeats_while_held(&mut mounted, Vec2::new(FAR_REACH + 10.0, 0.0), 1000);
    assert!(near >= 3, "a near drag still repeats: {near}");
    assert!(far > 2 * near, "farther is faster: {far} vs {near}");
}

#[test]
fn a_nub_drag_turning_from_up_to_left_sends_one_up_then_lefts() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();

    let from = mounted.nub();
    let up = from + Vec2::new(0.0, -25.0);
    let left = from + Vec2::new(-30.0, -15.0);
    drag(&mut mounted.root, &mut mounted.state, from, &[up]);
    mounted.paint_at(0);
    mounted.paint_at(100);
    drag_on(&mut mounted, left);
    assert_eq!(
        mounted.drain_hex(),
        "1b5b411b5b44",
        "one up, then left at once"
    );
    mounted.run_clock(100, 1000);
    let lefts = mounted.drain_hex();
    assert!(!lefts.is_empty(), "the left arrow repeats");
    assert_eq!(lefts.replace("1b5b44", ""), "", "only lefts: {lefts}");
    mounted.release(PointerPhase::Up, left);
}

#[test]
fn the_dead_zone_up_and_cancel_each_stop_the_repeat() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    let from = mounted.nub();
    let right = from + Vec2::new(30.0, 0.0);

    drag(&mut mounted.root, &mut mounted.state, from, &[right]);
    mounted.run_clock(0, 600);
    assert!(mounted.drain().len() > ARROW_BYTES, "repeating");
    drag_on(&mut mounted, from + Vec2::new(3.0, 2.0));
    mounted.run_clock(600, 1600);
    assert!(mounted.drain().is_empty(), "back in the dead zone: quiet");
    assert!(
        !mounted.rail.paging_open(),
        "a drag that left the zone never holds"
    );
    mounted.release(PointerPhase::Up, from);
    mounted.run_clock(1600, 2000);
    assert!(mounted.drain().is_empty());

    drag(&mut mounted.root, &mut mounted.state, from, &[right]);
    assert_eq!(mounted.drain_hex(), RIGHT);
    mounted.run_clock(0, 500);
    mounted.drain();
    mounted.release(PointerPhase::Cancel, right);
    mounted.run_clock(500, 1500);
    assert!(mounted.drain().is_empty(), "a cancel sends nothing further");
}

#[test]
fn a_nub_tap_sends_nothing_and_notes_the_hint() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    assert_eq!(mounted.rail.echo.get_untracked(), None);

    let nub = mounted.nub();
    mounted.tap(nub);
    assert!(mounted.drain().is_empty(), "a tap sends no bytes");
    let first = mounted
        .rail
        .echo
        .get_untracked()
        .expect("the hint is noted");
    assert_eq!(first.label, NUB_HINT);
    mounted.tap(nub);
    let second = mounted.rail.echo.get_untracked().expect("noted again");
    assert_eq!(second.label, NUB_HINT);
    assert!(
        second.seq > first.seq,
        "a repeat of the same label is a new note"
    );
}

#[test]
fn a_band_press_notes_its_echo_label() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.tap_cap("Escape");
    assert_eq!(mounted.echo_label().as_deref(), Some("sent esc"));
    mounted.tap_cap("Control");
    assert_eq!(
        mounted.echo_label().as_deref(),
        Some("ctrl \u{b7} pick a chord or type any key")
    );
}

#[test]
fn a_nub_hold_floats_the_paging_strip_and_a_release_on_a_cell_sends_it() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(300.0));
    let mut mounted = rail_up();
    let _ = mounted.emulator.borrow_mut().take_pending_resize();
    let grid = mounted.bounds(LABEL);
    let nub = mounted.bounds(NUB_GROUP);

    let cells = mounted.hold_nub();
    assert_eq!(cells.len(), 5, "Home PgUp PgDn End Del: {cells:?}");
    for pair in cells.windows(2) {
        assert!((pair[1].x0 - pair[0].x1 - 4.0).abs() < EPSILON, "{pair:?}");
    }
    let band_top = nub.y0 - (RAIL_HEIGHT - GROUP_HEIGHT) / 2.0;
    let corner = Point::new(cells[0].x0 - 8.0, cells[0].y0 - 8.0);
    let panel = mounted
        .paint_at(600)
        .rounded
        .iter()
        .map(|(o, s)| Rect::from_origin_size(*o, *s))
        .find(|r| (r.origin() - corner).hypot() < EPSILON && r.x1 > cells[4].x1)
        .expect("the strip's panel");
    assert!(
        (panel.y1 - (band_top - 10.0)).abs() < EPSILON,
        "10 px above the band: {panel:?} over {band_top}"
    );
    assert!(
        (panel.center().x - nub.center().x).abs() < EPSILON,
        "centred on the nub: {panel:?} over {nub:?}"
    );
    assert!(panel.x0 >= 8.0 - EPSILON && panel.x1 <= PHONE.width - 8.0 + EPSILON);
    assert_eq!(
        mounted.bounds(LABEL),
        grid,
        "the strip takes no layout space"
    );
    assert_eq!(
        mounted.emulator.borrow_mut().take_pending_resize(),
        None,
        "the grid keeps its size while the strip is open"
    );
    assert!(
        mounted.drain().is_empty(),
        "opening the strip sends nothing"
    );

    drag_on(&mut mounted, cells[1].center());
    let lit = mounted.paint_at(620);
    assert!(
        rounded_in(&lit, palette().amber)
            .iter()
            .any(|(o, s, _)| Rect::from_origin_size(*o, *s) == cells[1]),
        "the cell under the finger turns amber"
    );
    mounted.release(PointerPhase::Up, cells[1].center());
    assert_eq!(mounted.drain_hex(), "1b5b357e", "PgUp");
    assert!(!mounted.rail.paging_open(), "the release closes the strip");
    assert!(strip_cells(&mounted.paint_at(700)).is_empty());

    let cells = mounted.hold_nub();
    drag_on(&mut mounted, cells[0].center());
    mounted.release(PointerPhase::Up, cells[0].center());
    assert_eq!(mounted.drain_hex(), "1b5b48", "Home");

    let cells = mounted.hold_nub();
    drag_on(&mut mounted, cells[4].center());
    let off = Point::new(cells[4].center().x, cells[4].y0 - 30.0);
    drag_on(&mut mounted, off);
    mounted.release(PointerPhase::Up, off);
    assert!(
        mounted.drain().is_empty(),
        "released off the strip: nothing"
    );
    assert!(!mounted.rail.paging_open());

    let cells = mounted.hold_nub();
    drag_on(&mut mounted, cells[2].center());
    mounted.release(PointerPhase::Cancel, cells[2].center());
    assert!(mounted.drain().is_empty(), "a cancel sends nothing");
    assert!(!mounted.rail.paging_open());
    assert_eq!(mounted.emulator.borrow_mut().take_pending_resize(), None);
}

#[test]
fn a_ctrl_one_shot_survives_a_nub_drag() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.tap_cap("Control");
    assert_eq!(mounted.seam.latch().ctrl, LatchState::Once);

    let from = mounted.nub();
    let right = from + Vec2::new(30.0, 0.0);
    drag(&mut mounted.root, &mut mounted.state, from, &[right]);
    mounted.release(PointerPhase::Up, right);
    mounted.frame();
    assert_eq!(mounted.drain_hex(), RIGHT);
    assert_eq!(
        mounted.seam.latch().ctrl,
        LatchState::Once,
        "an arrow leaves the one shot armed"
    );
    mounted.type_text("a");
    assert_eq!(mounted.drain_hex(), "01", "Ctrl+a");
}

#[test]
fn a_read_only_seam_sends_nothing_from_any_nub_gesture() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::read_only_with_bar();
    mounted.set_bar(true);
    mounted.drain();
    let from = mounted.nub();

    let right = from + Vec2::new(40.0, 0.0);
    drag(&mut mounted.root, &mut mounted.state, from, &[right]);
    mounted.run_clock(0, 1000);
    mounted.release(PointerPhase::Up, right);

    let cells = mounted.hold_nub();
    drag_on(&mut mounted, cells[1].center());
    mounted.release(PointerPhase::Up, cells[1].center());

    mounted.tap(from);
    for (label, _) in NUB_KEYS {
        mounted.click_node(label);
    }
    mounted.frame();
    assert!(mounted.drain().is_empty(), "the read-only gate holds");
}

#[test]
fn typed_text_still_reaches_the_feed_after_a_nub_gesture() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    let from = mounted.nub();
    let down = from + Vec2::new(0.0, 20.0);

    drag(&mut mounted.root, &mut mounted.state, from, &[down]);
    mounted.release(PointerPhase::Up, down);
    mounted.frame();
    assert_eq!(mounted.drain_hex(), "1b5b42");
    let ime = mounted
        .root
        .ime_state()
        .expect("a nub gesture never dismisses the keyboard");
    assert!(ime.active);
    mounted.type_text("q");
    assert_eq!(mounted.drain_hex(), "71");

    mounted.tap(from);
    mounted.type_text("z");
    assert_eq!(mounted.drain_hex(), "7a");
}

#[test]
fn the_nub_answers_an_accessibility_click_on_each_of_its_nine_keys() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    let labels = node_labels(&mounted.root);
    for (label, _) in NUB_KEYS {
        assert!(
            labels.iter().any(|l| l == label),
            "{label} missing from {labels:?}"
        );
    }
    let nub = mounted.bounds(NUB_GROUP);

    for (label, hex) in NUB_KEYS {
        assert_eq!(mounted.bounds(label), nub, "{label} sits on the nub");
        mounted.click_node(label);
        mounted.frame();
        assert_eq!(mounted.drain_hex(), hex, "{label} sent exactly once");
        assert_ne!(
            mounted.echo_label().as_deref(),
            Some(NUB_HINT),
            "{label}: an accessibility click is no tap"
        );
    }

    mounted.tap(nub.center());
    assert!(
        mounted.drain().is_empty(),
        "a real tap at the same point sends nothing"
    );
    assert_eq!(mounted.echo_label().as_deref(), Some(NUB_HINT));
}

const CHORD_CHIPS: [&str; 8] = [
    "Control C, stop",
    "Control D, exit",
    "Control R, find",
    "Control L, clear",
    "Control Z, background",
    "Control A, home",
    "Control E, end",
    "Control W, word",
];

/// The editor row's seventh chip is `End`, a label the nub's paging keys publish too.
const EDITOR_CHIPS: [&str; 6] = [
    "Save",
    "Find",
    "Undo",
    "Half page down",
    "Half page up",
    "Top",
];

/// The rows' side padding (`spacing::SM`), transcribed.
const ROW_PAD: f64 = 8.0;

impl Mounted {
    fn showing(&self, labels: &[&str]) -> usize {
        labels.iter().filter(|label| shows(self, label)).count()
    }

    fn alternate_screen(&mut self, on: bool) {
        let mode: &[u8] = if on { b"\x1b[?1049h" } else { b"\x1b[?1049l" };
        self.emulator.borrow_mut().feed(mode);
        self.generation.set(self.generation.get_untracked() + 1);
        self.frame();
    }

    fn grid_size(&self) -> (u16, u16) {
        self.emulator.borrow().size()
    }

    fn pending_resize(&self) -> Option<(u16, u16)> {
        self.emulator.borrow_mut().take_pending_resize()
    }
}

fn chips(scene: &RecScene) -> Vec<(Point, Size)> {
    rounded_in(scene, palette().raised)
        .into_iter()
        // A latched rail key is as tall as a chip; only its width tells them apart.
        .filter(|(_, s, _)| (s.height - CHIP_HEIGHT).abs() < EPSILON && s.width > KEY_SIZE)
        .map(|(o, s, _)| (o, s))
        .collect()
}

fn pills(scene: &RecScene) -> Vec<Rect> {
    rounded_in(scene, palette().base)
        .into_iter()
        .filter(|(_, s, _)| (s.height - PILL_HEIGHT).abs() < EPSILON)
        .map(|(o, s, _)| Rect::from_origin_size(o, s))
        .collect()
}

#[test]
fn arming_ctrl_floats_eight_chord_chips_over_the_grid_without_resizing_it() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(300.0));
    let mut mounted = rail_up();
    let _ = mounted.pending_resize();
    let size = mounted.grid_size();
    let grid = mounted.bounds(LABEL);
    assert_eq!(mounted.showing(&CHORD_CHIPS), 0, "no chips at rest");
    assert!(chips(&mounted.scene()).is_empty());

    mounted.tap_cap("Control");
    let scene = mounted.scene();
    assert_eq!(
        mounted.showing(&CHORD_CHIPS),
        8,
        "{:?}",
        node_labels(&mounted.root)
    );
    let painted = chips(&scene);
    assert!(!painted.is_empty(), "the row is painted");
    for (_, chip) in &painted {
        assert!(chip.width >= CHORD_CHIP_MIN_WIDTH - EPSILON, "{chip:?}");
    }
    let first = mounted.bounds(CHORD_CHIPS[0]);
    assert!(
        (first.y1 - (grid.y1 - ROW_LIFT)).abs() < EPSILON,
        "8 px above the band: {first:?} over {grid:?}"
    );
    assert!((first.x0 - ROW_PAD).abs() < EPSILON, "{first:?}");
    assert_eq!(mounted.bounds(LABEL), grid, "the grid kept its box");
    assert_eq!(
        mounted.pending_resize(),
        None,
        "showing the row resized nothing"
    );
    assert_eq!(mounted.grid_size(), size);

    mounted.tap_cap(CHORD_CHIPS[0]);
    assert_eq!(mounted.drain_hex(), "03");
    mounted.frame();
    assert_eq!(
        mounted.showing(&CHORD_CHIPS),
        0,
        "the chord spent the one-shot"
    );
    assert!(chips(&mounted.scene()).is_empty());
    assert!(
        mounted.root.ime_state().is_some_and(|ime| ime.active),
        "a chip never takes the keyboard down"
    );
    mounted.type_text("q");
    assert_eq!(
        mounted.drain_hex(),
        "71",
        "typed text still reaches the feed"
    );
    assert_eq!(mounted.pending_resize(), None);
    assert_eq!(mounted.grid_size(), size);
}

#[test]
fn a_typed_key_spends_the_one_shot_and_locking_ctrl_hides_the_chips() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.tap_cap("Control");
    assert_eq!(mounted.showing(&CHORD_CHIPS), 8);

    mounted.type_text("c");
    assert_eq!(mounted.drain_hex(), "03");
    mounted.frame();
    assert_eq!(mounted.showing(&CHORD_CHIPS), 0, "the typed key spent it");

    mounted.tap_cap("Control");
    assert_eq!(mounted.showing(&CHORD_CHIPS), 8);
    mounted.tap_cap("Control");
    assert_eq!(mounted.toggled("Control"), Some(Toggled::Mixed));
    assert_eq!(
        mounted.showing(&CHORD_CHIPS),
        0,
        "locked ctrl floats no chips"
    );
}

#[test]
fn a_chip_answers_an_accessibility_click_exactly_once() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.tap_cap("Control");
    mounted.click_node(CHORD_CHIPS[3]);
    mounted.frame();
    assert_eq!(mounted.drain_hex(), "0c", "Control L");
    assert_eq!(mounted.showing(&CHORD_CHIPS), 0);
}

#[test]
fn the_chord_row_scrolls_sideways_and_a_drag_across_it_sends_nothing() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.tap_cap("Control");
    let before = mounted.bounds(CHORD_CHIPS[0]);
    let from = before.center();
    let to = from - Vec2::new(100.0, 0.0);
    drag(&mut mounted.root, &mut mounted.state, from, &[to]);
    mounted.frame();
    mounted.release(PointerPhase::Up, to);
    mounted.frame();

    assert!(mounted.drain().is_empty(), "a scroll is no tap");
    let after = mounted.bounds(CHORD_CHIPS[0]);
    assert!(after.x0 < before.x0 - 50.0, "{before:?} -> {after:?}");
    assert_eq!(mounted.showing(&CHORD_CHIPS), 8, "ctrl is still a one-shot");
}

#[test]
fn the_pill_echoes_a_chip_then_leaves_after_its_timeout() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(300.0));
    let mut mounted = rail_up();
    let _ = mounted.pending_resize();
    let grid = mounted.bounds(LABEL);
    assert!(pills(&mounted.scene()).is_empty(), "no pill at rest");

    mounted.tap_cap("Control");
    let lifted = pills(&mounted.paint_at(0));
    assert_eq!(lifted.len(), 1, "the sticky one-shot label");
    assert!(
        (lifted[0].y1 - (grid.y1 - ROW_LIFT - CHIP_HEIGHT - PILL_LIFT)).abs() < EPSILON,
        "6 px above the chip row: {:?}",
        lifted[0]
    );

    mounted.tap_cap(CHORD_CHIPS[0]);
    assert_eq!(mounted.drain_hex(), "03");
    assert_eq!(mounted.echo_label().as_deref(), Some("sent ^C"));
    let shown = pills(&mounted.paint_at(0));
    assert_eq!(shown.len(), 1, "the echo is up at once");
    let pill = shown[0];
    assert!(
        (pill.y1 - (grid.y1 - PILL_LIFT)).abs() < EPSILON,
        "6 px above the band: {pill:?}"
    );
    assert!(
        (pill.center().x - PHONE.width / 2.0).abs() < EPSILON,
        "centred: {pill:?}"
    );

    let timeout = ECHO_TIMEOUT.as_millis() as usize;
    assert_eq!(pills(&mounted.paint_at(timeout - 100)).len(), 1);
    assert!(
        pills(&mounted.paint_at(timeout + 100)).is_empty(),
        "gone once its time is up"
    );
    assert_eq!(mounted.pending_resize(), None);
}

#[test]
fn the_pill_keeps_a_sticky_label_while_ctrl_is_armed() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    let late = 3 * ECHO_TIMEOUT.as_millis() as usize;

    mounted.tap_cap("Control");
    assert_eq!(
        pills(&mounted.paint_at(late)).len(),
        1,
        "while ctrl is Once"
    );
    mounted.tap_cap("Control");
    assert_eq!(
        mounted.echo_label().as_deref(),
        Some("ctrl locked \u{b7} tap to release")
    );
    assert_eq!(
        pills(&mounted.paint_at(late)).len(),
        1,
        "while ctrl is Locked"
    );
    mounted.tap_cap("Control");
    assert!(
        pills(&mounted.paint_at(late)).is_empty(),
        "ctrl off: no sticky label"
    );
}

#[test]
fn a_tap_on_the_pill_falls_through_to_the_grid() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.tap_cap("Control");
    mounted.tap_cap("Control");
    let pill = pills(&mounted.scene())[0];

    mounted.tap_outside_everything();
    assert!(mounted.root.ime_state().is_none(), "blurred");
    mounted.tap(pill.center());
    assert!(
        mounted.root.ime_state().is_some_and(|ime| ime.active),
        "the grid took the tap through the pill"
    );
    assert!(mounted.drain().is_empty());
}

#[test]
fn the_editor_row_waits_for_a_swipe_on_the_alternate_screen() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(300.0));
    let mut mounted = rail_up();
    let _ = mounted.pending_resize();
    let size = mounted.grid_size();

    let from = mounted.bounds("History search").center();
    let high = Point::new(from.x, from.y - RISE);
    drag(&mut mounted.root, &mut mounted.state, from, &[high]);
    mounted.frame();
    assert_eq!(
        mounted.rail.lifted(),
        None,
        "the shell lane has no swipe up"
    );
    mounted.release(PointerPhase::Up, high);
    mounted.frame();
    assert!(mounted.drain().is_empty());
    assert_eq!(
        mounted.showing(&EDITOR_CHIPS),
        0,
        "absent off the alternate screen"
    );

    mounted.alternate_screen(true);
    assert!(shows(&mounted, "Command"));
    assert_eq!(mounted.showing(&EDITOR_CHIPS), 0, "hidden by default");

    let from = mounted.bounds("Command").center();
    let high = Point::new(from.x, from.y - RISE);
    drag(&mut mounted.root, &mut mounted.state, from, &[high]);
    mounted.frame();
    assert_eq!(
        mounted.rail.lifted(),
        Some(RailSlot::Context),
        "the keys pop is up"
    );
    mounted.release(PointerPhase::Up, high);
    let scene = mounted.scene();
    assert!(
        mounted.drain().is_empty(),
        "the swipe toggles, it sends nothing"
    );
    assert_eq!(
        mounted.showing(&EDITOR_CHIPS),
        6,
        "{:?}",
        node_labels(&mounted.root)
    );
    assert_eq!(
        node_labels(&mounted.root)
            .iter()
            .filter(|label| *label == "End")
            .count(),
        2,
        "the seventh chip beside the nub's own End"
    );
    for (_, chip) in chips(&scene) {
        assert!(chip.width >= EDITOR_CHIP_MIN_WIDTH - EPSILON, "{chip:?}");
    }
    assert_eq!(mounted.pending_resize(), None, "the row floats");
    assert_eq!(mounted.grid_size(), size);

    mounted.tap_cap("Undo");
    assert_eq!(mounted.drain_hex(), "75");
    mounted.tap_cap("Save");
    assert_eq!(mounted.drain_hex(), "3a770d");
    mounted.tap_cap("Half page down");
    assert_eq!(mounted.drain_hex(), "04");
    assert_eq!(mounted.showing(&EDITOR_CHIPS), 6, "the row stays up");

    mounted.alternate_screen(false);
    assert_eq!(
        mounted.showing(&EDITOR_CHIPS),
        0,
        "leaving the alternate screen hides it"
    );
    mounted.alternate_screen(true);
    assert_eq!(
        mounted.showing(&EDITOR_CHIPS),
        0,
        "and re-entering starts hidden"
    );
}

#[test]
fn arming_ctrl_swaps_the_editor_row_for_the_chord_chips_and_back() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.alternate_screen(true);
    mounted.swipe("Command", RISE, PointerPhase::Up);
    assert_eq!(mounted.showing(&EDITOR_CHIPS), 6);

    mounted.tap_cap("Control");
    assert_eq!(mounted.showing(&CHORD_CHIPS), 8);
    assert_eq!(
        mounted.showing(&EDITOR_CHIPS),
        0,
        "the chord chips replace it"
    );

    mounted.click_node("Control Z, background");
    mounted.frame();
    assert_eq!(mounted.drain_hex(), "1a");
    assert_eq!(mounted.showing(&CHORD_CHIPS), 0);
    assert_eq!(mounted.showing(&EDITOR_CHIPS), 6, "ctrl off brings it back");
    mounted.click_node("Top");
    mounted.frame();
    assert_eq!(mounted.drain_hex(), "6767");
}

#[test]
fn a_read_only_rail_floats_nothing() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = Mounted::read_only_with_bar();
    mounted.set_bar(true);
    mounted.drain();

    mounted.tap_cap("Control");
    mounted.rail.note_echo("sent esc");
    let scene = mounted.paint_at(0);
    assert_eq!(mounted.showing(&CHORD_CHIPS), 0);
    assert!(pills(&scene).is_empty(), "no pill");
    assert!(chips(&scene).is_empty(), "no row");

    mounted.alternate_screen(true);
    mounted.swipe("Command", RISE, PointerPhase::Up);
    assert_eq!(mounted.showing(&EDITOR_CHIPS), 0);
    assert!(mounted.drain().is_empty());
}

/// The workbench's key bar over a grid, mounted the way the page does: the bar under the grid in
/// one column, its visibility from the status line's toggle and the window's keyboard inset.
struct WbScreen {
    seam: InputSeam,
    emulator: SharedEmulator,
    generation: RwSignal<u64>,
    toggle: RwSignal<bool>,
    fn_row: RwSignal<bool>,
    read_only: bool,
    rail: KeyRail,
}

impl Component for WbScreen {
    type State = ();

    fn init(&self) -> Self::State {}

    fn build(&self, _state: &mut Self::State) -> impl View<Self::State> {
        let grid = terminal_grid(
            Rc::clone(&self.emulator),
            self.generation.get(),
            TerminalPalette::fallback(),
            FONT_SIZE,
        )
        .label(LABEL)
        .input(self.seam.clone())
        .read_only(self.read_only);
        let spec = BarSpec {
            toggled_on: self.toggle.get(),
            available: true,
            lap: 0.0,
        };
        let bar = workbench_key_bar::<Self::State>(spec, self.fn_row, &self.seam, &self.rail, None);
        any(FlexView::new(
            Axis::Vertical,
            vec![flexible(1, grid), inflexible(bar)],
        ))
    }
}

struct WbMounted {
    root: RenderRoot<(), AnyView<()>>,
    logic: Logic,
    state: (),
    tcx: TextContext,
    feed: Rc<RefCell<DemoFeed>>,
    toggle: RwSignal<bool>,
    surface: Size,
}

impl WbMounted {
    fn new(surface: Size, toggled_on: bool, read_only: bool) -> Self {
        let feed = Rc::new(RefCell::new(DemoFeed::manual()));
        let emulator: SharedEmulator = Rc::new(RefCell::new(TerminalEmulator::with_defaults()));
        let seam = InputSeam::new(Rc::clone(&feed) as SharedFeed);
        seam.set_read_only(read_only);
        let generation = RwSignal::new(0u64);
        let toggle = RwSignal::new(toggled_on);
        let fn_row = RwSignal::new(false);
        let rail = KeyRail::new();
        let logic: Logic = Box::new(move |_state: &mut ()| {
            any(component(WbScreen {
                seam: seam.clone(),
                emulator: Rc::clone(&emulator),
                generation,
                toggle,
                fn_row,
                read_only,
                rail: rail.clone(),
            }))
        });
        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut mounted = WbMounted {
            root,
            logic,
            state: (),
            tcx: TextContext::new(),
            feed,
            toggle,
            surface,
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
            self.surface,
            ms(0.0),
        );
    }

    fn bounds(&self, label: &str) -> Option<Rect> {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .map(|b| Rect::new(b.x0, b.y0, b.x1, b.y1))
    }

    fn tap_key(&mut self, label: &str) {
        let at = self
            .bounds(label)
            .unwrap_or_else(|| panic!("no key labelled {label:?}: {:?}", node_labels(&self.root)))
            .center();
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Down, at));
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Up, at));
        self.frame();
    }

    fn drain_hex(&mut self) -> String {
        self.drain().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn drain(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.feed
            .borrow_mut()
            .drain_output(&mut |bytes| out.extend_from_slice(bytes));
        out
    }
}

const WIDE: Size = Size::new(1600.0, 720.0);

#[test]
fn the_workbench_bar_keys_send_their_documented_bytes() {
    let _serial = serial();
    let _owner = setup();
    let mut bar = WbMounted::new(WIDE, true, false);
    let keys = [
        ("Escape", "1b"),
        ("Tab", "09"),
        ("Control C, stop", "03"),
        ("Control D, exit", "04"),
        ("Control R, history", "12"),
        ("Control L, clear", "0c"),
        ("Control Z, background", "1a"),
        ("Control A, line start", "01"),
        ("Control E, line end", "05"),
        ("Control W, delete word", "17"),
    ];
    for (label, hex) in keys {
        bar.tap_key(label);
        assert_eq!(bar.drain_hex(), hex, "{label}");
    }
}

#[test]
fn a_latched_ctrl_turns_the_next_typed_letter_into_its_control_byte() {
    let _serial = serial();
    let _owner = setup();
    let mut bar = WbMounted::new(WIDE, true, false);
    assert!(bar.bounds("Control").is_some());
    bar.tap_key("Control");
    assert!(
        node_labels(&bar.root)
            .iter()
            .any(|label| label == "Control"),
        "the key keeps its name while latched"
    );
    let latched = bar
        .root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Control"))
        .and_then(|(_, node)| node.toggled());
    assert_eq!(latched, Some(Toggled::True));
    bar.root.event(
        &mut bar.state,
        &InputEvent::Key(KeyEvent {
            key: Key::Character("c".to_string()),
            modifiers: Modifiers::default(),
            repeat: false,
        }),
    );
    assert_eq!(bar.drain_hex(), "03");
}

#[test]
fn the_function_key_swaps_the_shortcuts_for_f1_to_f12() {
    let _serial = serial();
    let _owner = setup();
    let mut bar = WbMounted::new(WIDE, true, false);
    assert!(bar.bounds("F1").is_none());
    bar.tap_key("Function keys");
    assert!(bar.bounds("Control C, stop").is_none());
    for n in 1..=12 {
        assert!(bar.bounds(&format!("F{n}")).is_some(), "F{n}");
    }
    bar.tap_key("F5");
    assert_eq!(bar.drain_hex(), "1b5b31357e");
    bar.tap_key("Function keys");
    assert!(bar.bounds("Control C, stop").is_some());
}

#[test]
fn the_workbench_bar_is_absent_for_a_read_only_credential_even_with_the_keyboard_up() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(300.0));
    let bar = WbMounted::new(WIDE, true, true);
    for label in ["Escape", "Control", "Paste", "Hide keyboard"] {
        assert!(bar.bounds(label).is_none(), "{label}");
    }
}

#[test]
fn the_workbench_bar_docks_above_the_keyboard_inset() {
    let _serial = serial();
    let _owner = setup();
    provide_context(ime_bottom_inset(300.0));
    let bar = WbMounted::new(WIDE, false, false);
    let key = bar
        .bounds("Escape")
        .expect("up with the keyboard, toggle off");
    let top = WIDE.height - 300.0 - BAR_HEIGHT;
    assert!(
        key.y0 >= top && key.y1 <= WIDE.height - 300.0,
        "inside the band above the keyboard: {key:?}"
    );
    assert!(bar.bounds("Hide keyboard").is_some());
}

#[test]
fn without_a_keyboard_the_workbench_bar_shows_only_with_the_toggle_on() {
    let _serial = serial();
    let _owner = setup();
    let mut bar = WbMounted::new(WIDE, false, false);
    assert!(bar.bounds("Escape").is_none(), "toggle off, no keyboard");
    bar.toggle.set(true);
    bar.frame();
    let key = bar.bounds("Escape").expect("toggle on");
    assert!(key.y1 <= WIDE.height && key.y0 >= WIDE.height - BAR_HEIGHT);
    assert!(
        bar.bounds("Hide keyboard").is_none(),
        "nothing to hide without a keyboard"
    );
}

#[test]
fn a_stage_narrower_than_the_bar_scrolls_it_sideways() {
    let _serial = serial();
    let _owner = setup();
    let bar = WbMounted::new(Size::new(480.0, 720.0), true, false);
    let first = bar.bounds("Escape").expect("the first key");
    assert!(first.x0 >= 0.0 && first.x1 <= 480.0);
    let last = bar.bounds("Paste");
    assert!(
        last.is_none_or(|rect| rect.x1 > 480.0),
        "the far end waits off screen: {last:?}"
    );
}

fn felt_by(mounted: &mut Mounted, act: impl FnOnce(&mut Mounted)) -> usize {
    use_recording_feedback_for_tests();
    act(mounted);
    let felt = recorded_feedback_for_tests();
    assert!(
        felt.iter()
            .all(|effect| *effect == frust::HapticFeedback::Selection),
        "{felt:?}"
    );
    felt.len()
}

/// A drag that steers one way, repeats on the paint clock, turns and lifts.
fn steer_and_turn(mounted: &mut Mounted) {
    let from = mounted.nub();
    drag(
        &mut mounted.root,
        &mut mounted.state,
        from,
        &[from + Vec2::new(30.0, 0.0)],
    );
    mounted.run_clock(0, 1000);
    drag_on(mounted, from + Vec2::new(0.0, -30.0));
    mounted.release(PointerPhase::Up, from + Vec2::new(0.0, -30.0));
    mounted.frame();
    assert!(mounted.drain().len() > 2 * ARROW_BYTES, "it did repeat");
}

#[test]
fn a_rail_key_tap_and_a_latching_tap_are_each_felt_once() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();

    assert_eq!(felt_by(&mut mounted, |m| m.tap_cap("Escape")), 1);
    assert_eq!(
        felt_by(&mut mounted, |m| m.tap_cap("Control")),
        1,
        "latching"
    );
}

#[test]
fn a_chord_chip_and_an_alternate_swipe_are_each_felt_once() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    mounted.tap_cap("Control");

    assert_eq!(felt_by(&mut mounted, |m| m.tap_cap(CHORD_CHIPS[0])), 1);
    assert_eq!(
        felt_by(&mut mounted, |m| m.swipe("Alt", RISE, PointerPhase::Up)),
        1,
        "arming shift"
    );
    assert_eq!(
        felt_by(&mut mounted, |m| m.swipe("Alt", RISE, PointerPhase::Up)),
        0,
        "already armed"
    );
    assert_eq!(felt_by(&mut mounted, |m| m.tap_cap(MUX_KEY)), 1);
    assert_eq!(felt_by(&mut mounted, |m| m.type_text("q")), 0);
}

#[test]
fn a_nub_gesture_is_felt_once_however_many_arrows_it_sends() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();

    assert_eq!(felt_by(&mut mounted, steer_and_turn), 1);
    assert_eq!(
        felt_by(&mut mounted, steer_and_turn),
        1,
        "each gesture anew"
    );
    let nub = mounted.nub();
    assert_eq!(
        felt_by(&mut mounted, |m| m.tap(nub)),
        0,
        "a tap sends nothing"
    );
}

#[test]
fn with_touch_feedback_off_no_key_is_felt() {
    let _serial = serial();
    let _owner = setup();
    let mut mounted = rail_up();
    set_feedback(false, true);

    let felt = felt_by(&mut mounted, |m| {
        m.tap_cap("Escape");
        m.tap_cap("Control");
        steer_and_turn(m);
    });
    set_feedback(true, true);
    assert_eq!(felt, 0);
}
