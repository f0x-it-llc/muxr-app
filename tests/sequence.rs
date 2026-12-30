//! Headless tests for the cold-start splash sequence: beat order off one clock, the handoff
//! to the `/` route, and the reduced-motion fallback. Each test drives rebuild, layout and
//! paint itself because the assertions depend on the frame clock.

use std::any::Any;

use frust::authoring::text::{FontWeight, TextContext, TextStyle};
use frust::authoring::{Point, View, any};
use frust::{
    AnyView, Component, Get, NavigatorController, RwSignal, SizedBox, Stack, Theme, navigator,
    provide_context,
};
use frust_core::{FrameTime, PaintScene, RenderRoot};
use frust_scene::GlyphRun;
use kurbo::{BezPath, Rect, Size};
use peniko::{Brush, Color};

use muxr::connection::expect_connection_controller;
use muxr::features::connect::di::expect_saved_servers;
use muxr::features::connect::presentation::controller::set_biometrics_available_for_tests;
use muxr::features::connect::presentation::pages::{connect_page, splash_assembly};
use muxr::features::connect::presentation::widgets::badge::{PHONE_LINE, PHONE_TITLE};
use muxr::features::connect::presentation::widgets::getting_started::GETTING_STARTED_HINT;
use muxr::features::connect::presentation::widgets::saved::splash_saved_servers;
use muxr::routes::install_app_router;
use muxr::ui::backdrop::page_backdrop;
use muxr::ui::splash::icon_phase::{IconArt, splash_icon_art};
use muxr::ui::splash::sequence::{
    assembly_start_ms, dissolve_cue_ms, reduced_splash, sequence_end_ms, splash_sequence,
};
use muxr::{AppState, MuxrApp};

mod support;
use support::{serial, setup};

const SURFACE: Size = Size::new(340.0, 650.0);
/// One 60Hz frame — `spec::REFERENCE_FRAME_MS`'s cadence, and the default every helper pins.
const FRAME_NS: u64 = 16_666_667;
/// One 120Hz frame — the cadence the clock-driven timeline must land identically on.
const FRAME_NS_120: u64 = 8_333_333;
const REDUCED_HOLD_MS: f64 = 200.0;
const HEADING_DELAY_MS: f64 = 0.0;
const RESTING_SHADOWS: usize = 0;
const RAIN_FREE_CEILING: usize = 44;
const BURST_COUNT: usize = 14;
const FULL_TABLET: Size = Size::new(1024.0, 720.0);

#[derive(Default)]
struct Recorder {
    glyph_ids: Vec<u32>,
    glyph_runs: usize,
    images: usize,
    shadows: usize,
}

impl PaintScene for Recorder {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn fill_rounded_rect(&mut self, _origin: Point, _size: Size, _radius: f64, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, run: GlyphRun) {
        self.glyph_runs += 1;
        self.glyph_ids
            .extend(run.glyphs.iter().map(|glyph| glyph.id));
    }
    fn draw_image(&mut self, _data: &peniko::ImageData, _dest: Rect) {
        self.images += 1;
    }
    fn draw_shadow(
        &mut self,
        _origin: Point,
        _size: Size,
        _radius: f64,
        _std_dev: f64,
        _color: Color,
    ) {
        self.shadows += 1;
    }
}

fn theme(reduce_motion: bool) -> Theme {
    let mut theme = frust_glyph::baseline();
    theme.motion.reduce_motion = reduce_motion;
    theme
}

fn cadence_ms(cadence_ns: u64) -> f64 {
    cadence_ns as f64 / 1_000_000.0
}

fn frame_ms(frame: usize, cadence_ns: u64) -> f64 {
    frame as f64 * cadence_ms(cadence_ns)
}

/// The frame index by which `ms` of animation has elapsed at `cadence_ns`. Frame 0 seeds the
/// clock (zero delta), so `ms` of motion is in by frame `ms/cadence + 1`.
fn frame_at_cadence(ms: f64, cadence_ns: u64) -> usize {
    (ms / cadence_ms(cadence_ns)).round() as usize + 1
}

fn frame_at(ms: f64) -> usize {
    frame_at_cadence(ms, FRAME_NS)
}

fn drive_clock<V: View<AppState>>(
    clock: &[u64],
    logic: &mut impl FnMut(&mut AppState) -> V,
    state: &mut AppState,
    theme: Theme,
) -> Vec<(Recorder, bool)> {
    drive_clock_sized(clock, logic, state, theme, SURFACE)
}

fn drive_clock_sized<V: View<AppState>>(
    clock: &[u64],
    logic: &mut impl FnMut(&mut AppState) -> V,
    state: &mut AppState,
    theme: Theme,
    surface: Size,
) -> Vec<(Recorder, bool)> {
    let mut root: RenderRoot<AppState, V> = RenderRoot::new();
    let mut text_ctx = TextContext::new();
    root.set_theme(Box::new(theme));

    clock
        .iter()
        .map(|at| {
            root.rebuild(logic, state);
            let text_any: &mut dyn Any = &mut text_ctx;
            root.layout_with_text(surface, text_any);
            let mut scene = Recorder::default();
            let outcome = root.paint(&mut scene, FrameTime::from_nanos(*at));
            (scene, outcome.needs_frame)
        })
        .collect()
}

fn steady_clock(cadence_ns: u64, frames: usize) -> Vec<u64> {
    (0..frames as u64).map(|frame| frame * cadence_ns).collect()
}

fn janked_clock(gap_ms: f64, straddling_ms: f64, frames: usize) -> Vec<u64> {
    let gap_ns = (gap_ms * 1_000_000.0) as u64;
    let straddled_ns = (straddling_ms * 1_000_000.0) as u64;
    steady_clock(FRAME_NS, frames)
        .into_iter()
        .map(|at| if at >= straddled_ns { at + gap_ns } else { at })
        .collect()
}

fn drive_at<V: View<AppState>>(
    cadence_ns: u64,
    logic: &mut impl FnMut(&mut AppState) -> V,
    state: &mut AppState,
    theme: Theme,
    frames: usize,
) -> Vec<(Recorder, bool)> {
    drive_clock(&steady_clock(cadence_ns, frames), logic, state, theme)
}

fn drive<V: View<AppState>>(
    logic: &mut impl FnMut(&mut AppState) -> V,
    state: &mut AppState,
    theme: Theme,
    frames: usize,
) -> Vec<(Recorder, bool)> {
    drive_at(FRAME_NS, logic, state, theme, frames)
}

fn first_frame(
    frames: &[(Recorder, bool)],
    what: &str,
    beat: impl FnMut(&(Recorder, bool)) -> bool,
) -> usize {
    frames
        .iter()
        .position(beat)
        .unwrap_or_else(|| panic!("{what} never happened across {} frames", frames.len()))
}

fn glyph_ids(text: &str, style: &TextStyle) -> Vec<u32> {
    let mut ctx = TextContext::new();
    ctx.layout(text, style, None)
        .to_scene_runs(Point::ORIGIN)
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.id))
        .collect()
}

fn occurrences(haystack: &[u32], needle: &[u32]) -> usize {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

fn saved_rows_painted(scene: &Recorder) -> usize {
    let style = frust_glyph::baseline().type_scale.label_small.clone();
    ["no-verification TLS", "system TLS", "pinned TLS"]
        .iter()
        .map(|label| occurrences(&scene.glyph_ids, &glyph_ids(label, &style)))
        .sum()
}

fn heading_ids() -> Vec<u32> {
    let face = frust_glyph::baseline().type_scale.label_small.clone();
    glyph_ids(
        PHONE_TITLE,
        &face.with_size(22.0).with_weight(FontWeight::BOLD),
    )
}

fn heading_line_ids() -> Vec<u32> {
    let face = frust_glyph::baseline().type_scale.label_small.clone();
    glyph_ids(PHONE_LINE, &face.with_size(13.5))
}

fn burst_glyphs(scene: &Recorder) -> usize {
    let theme = frust_glyph::baseline();
    let style = TextStyle::default()
        .with_family(theme.type_scale.body_medium.family.clone())
        .with_size(13.0);
    let alphabet: Vec<u32> = ["▣", "◧", "◎", "▤", "0", "1", "#"]
        .iter()
        .flat_map(|glyph| glyph_ids(glyph, &style))
        .collect();
    scene
        .glyph_ids
        .iter()
        .filter(|id| alphabet.contains(id))
        .count()
}

fn decoded_icon() -> IconArt {
    let art = splash_icon_art();
    assert!(
        matches!(art, IconArt::Image(_)),
        "the embedded PNG must decode — the vector fallback is a failure path"
    );
    art
}

fn mount_sequence_on(
    clock: &[u64],
    reduce_motion: bool,
) -> (Vec<(Recorder, bool)>, RwSignal<bool>) {
    let mut state = MuxrApp.init();
    let art = decoded_icon();
    let done = RwSignal::new(false);
    let saved = splash_saved_servers();
    let mut logic = move |_: &mut AppState| -> AnyView<AppState> {
        let (pieces, layout) = splash_assembly::<AppState>(&frust_glyph::baseline(), &saved);
        AnyView::new(splash_sequence(art.clone(), 7, pieces, layout, done))
    };
    let frames = drive_clock(clock, &mut logic, &mut state, theme(reduce_motion));
    (frames, done)
}

fn mount_sequence_at(
    cadence_ns: u64,
    reduce_motion: bool,
    frames: usize,
) -> (Vec<(Recorder, bool)>, RwSignal<bool>) {
    mount_sequence_on(&steady_clock(cadence_ns, frames), reduce_motion)
}

fn mount_sequence(reduce_motion: bool, frames: usize) -> (Vec<(Recorder, bool)>, RwSignal<bool>) {
    mount_sequence_at(FRAME_NS, reduce_motion, frames)
}

#[test]
fn the_sequence_walks_icon_then_burst_and_assembly_off_one_clock() {
    let _g = serial();
    let _ambient = setup();

    let (frames, done) = mount_sequence(false, frame_at(sequence_end_ms() + 200.0));
    let heading = heading_ids();

    let icon_beat = &frames[frame_at(500.0)].0;
    assert_eq!(icon_beat.images, 1, "the app icon paints on its own first");
    assert_eq!(
        icon_beat.glyph_runs, 0,
        "nothing else draws during the icon beat: {} runs",
        icon_beat.glyph_runs
    );

    let burst_beat = &frames[frame_at(dissolve_cue_ms() + 100.0)].0;
    let line = heading_line_ids();
    assert_eq!(
        (burst_glyphs(burst_beat), burst_beat.glyph_ids.len()),
        (BURST_COUNT, BURST_COUNT + heading.len() + line.len()),
        "the dissolve must paint {BURST_COUNT} burst particles and no text but the heading \
         piece, which leads the stagger: {} of {} glyphs came from the particle alphabet",
        burst_glyphs(burst_beat),
        burst_beat.glyph_ids.len()
    );
    assert_eq!(occurrences(&burst_beat.glyph_ids, &heading), 1);

    for (index, (scene, _)) in frames.iter().enumerate() {
        assert!(
            scene.glyph_runs <= RAIN_FREE_CEILING,
            "frame {index} ({:.0}ms) painted {} runs against a {RAIN_FREE_CEILING}-run ceiling — \
             that is a rain field, and the cold start has none",
            frame_ms(index, FRAME_NS),
            scene.glyph_runs
        );
    }

    let before_heading = &frames[frame_at(assembly_start_ms() - 60.0)].0;
    assert_eq!(
        occurrences(&before_heading.glyph_ids, &heading),
        0,
        "the heading waits for the assembly's cue"
    );
    let after_heading = &frames[frame_at(assembly_start_ms() + HEADING_DELAY_MS + 60.0)].0;
    assert_eq!(
        occurrences(&after_heading.glyph_ids, &heading),
        1,
        "and drops in first"
    );
    assert!(
        after_heading.shadows > 0,
        "a landing piece flashes amber (draw_shadow)"
    );

    let (last, needs_frame) = frames.last().expect("frames were painted");
    assert_eq!(
        occurrences(&last.glyph_ids, &heading),
        1,
        "the finished overlay is the Connect screen"
    );
    assert_eq!(last.images, 0, "the icon is long gone");
    assert_eq!(
        last.shadows, RESTING_SHADOWS,
        "every land flash has faded: a settled overlay paints no blurred halo"
    );
    assert!(
        !needs_frame,
        "a finished sequence stops requesting frames — nothing left to animate"
    );
    assert!(done.get(), "and cues its own unmount");
}

#[test]
fn a_tablet_window_assembles_the_tablet_screen_rather_than_the_phone_column() {
    let _g = serial();
    let _ambient = setup();

    let mut state = MuxrApp.init();
    let saved = splash_saved_servers();
    let art = decoded_icon();
    let done = RwSignal::new(false);
    let baseline = frust_glyph::baseline();
    let mut logic = move |_: &mut AppState| -> AnyView<AppState> {
        let (pieces, layout) = splash_assembly::<AppState>(&baseline, &saved);
        AnyView::new(splash_sequence(art.clone(), 7, pieces, layout, done))
    };
    let metrics = support::metrics_at(FULL_TABLET.width, FULL_TABLET.height);
    let frames = support::mount_with_metrics(Some(metrics), || {
        drive_clock_sized(
            &steady_clock(FRAME_NS, frame_at(sequence_end_ms() + 200.0)),
            &mut logic,
            &mut state,
            theme(false),
            FULL_TABLET,
        )
    });
    let face = frust_glyph::baseline().type_scale.label_small.clone();
    let orientation = glyph_ids(GETTING_STARTED_HINT, &face);
    let heading = glyph_ids("Connect to server", &face.with_weight(FontWeight::BOLD));

    assert_eq!(
        frames[frame_at(500.0)].0.glyph_runs,
        0,
        "nothing of the screen draws during the icon beat"
    );
    let gate = &frames[frame_at(assembly_start_ms() + 60.0)].0;
    assert_eq!(
        occurrences(&gate.glyph_ids, &orientation),
        0,
        "the getting-started row waits for its own stagger"
    );

    let (last, needs_frame) = frames.last().expect("frames were painted");
    assert_eq!(
        occurrences(&last.glyph_ids, &orientation),
        1,
        "the finished overlay is the Tablet screen: its getting-started row is painted"
    );
    assert_eq!(
        occurrences(&last.glyph_ids, &heading),
        1,
        "…beside the connect card's title"
    );
    assert_eq!(last.images, 0, "the icon is long gone");
    assert!(
        !needs_frame,
        "a finished sequence stops requesting frames — nothing left to animate"
    );
    assert!(done.get(), "and cues its own unmount");
}

#[test]
fn the_phone_assembly_paints_no_saved_rows_whatever_the_store_holds() {
    let _g = serial();
    let _ambient = setup();
    let end = frame_at(sequence_end_ms() + 200.0);
    let (frames, _) = mount_sequence_at(FRAME_NS, false, end);
    assert!(
        !splash_saved_servers().is_empty(),
        "the store is seeded, so an assembled row would show"
    );
    let (last, _) = frames.last().expect("frames were painted");
    assert_eq!(
        saved_rows_painted(last),
        0,
        "the saved list belongs to the unlock screen and the server sheet"
    );
}

#[test]
fn the_completion_cue_fires_once_the_whole_timeline_has_run() {
    let _g = serial();
    let _ambient = setup();

    // A frame short of the end: must not have fired yet.
    let (_, early) = mount_sequence(false, frame_at(sequence_end_ms()) - 2);
    assert!(!early.get(), "the sequence is not over before its end");

    let (_, done) = mount_sequence(false, frame_at(sequence_end_ms()) + 2);
    assert!(done.get());
}

#[test]
fn a_frame_gap_straddling_the_gate_delays_the_unmount_rather_than_cutting_it_short() {
    let _g = serial();
    let _ambient = setup();

    // The nominal run's settled last frame is what the janked run's own last frame must match.
    let (nominal, _) = mount_sequence(false, frame_at(sequence_end_ms() + 200.0));
    let settled = &nominal.last().expect("frames were painted").0;
    let heading = heading_ids();

    let gap_ms = 200.0;
    let clock = janked_clock(
        gap_ms,
        assembly_start_ms(),
        frame_at(sequence_end_ms() + gap_ms + 200.0),
    );
    let (frames, done) = mount_sequence_on(&clock, false);
    let at = |frame: usize| clock[frame] as f64 / 1_000_000.0;
    assert!(done.get(), "the janked run still cues its own unmount");

    let gate_open = first_frame(&frames, "the assembly gate opening", |(scene, _)| {
        scene.glyph_runs > 0
    });
    let quiet = first_frame(&frames, "the sequence settling", |(_, needs_frame)| {
        !needs_frame
    });
    let firing = &frames[quiet - 1].0;
    assert!(
        at(gate_open) >= assembly_start_ms() + gap_ms,
        "the long frame must straddle the gate, which opened at {:.0}ms",
        at(gate_open)
    );

    assert_eq!(
        firing.shadows, settled.shadows,
        "a piece was still flashing on the overlay's last frame: {} blurred rects against the \
         settled screen's {}",
        firing.shadows, settled.shadows
    );
    assert_eq!(
        (firing.glyph_runs, occurrences(&firing.glyph_ids, &heading)),
        (
            settled.glyph_runs,
            occurrences(&settled.glyph_ids, &heading)
        ),
        "the overlay must unmount onto the settled screen, never a mid-assembly one"
    );
    assert!(
        at(quiet - 1) - at(gate_open) >= sequence_end_ms() - assembly_start_ms(),
        "the cue fired {:.0}ms after the gate opened at {:.0}ms — short of the assembly's own \
         {:.0}ms window",
        at(quiet - 1) - at(gate_open),
        at(gate_open),
        sequence_end_ms() - assembly_start_ms()
    );
}

#[derive(Debug)]
struct Beats {
    /// First frame drawing any glyph at all (the icon beat before it draws only the bitmap).
    dissolve_cue: f64,
    heading: f64,
    end: f64,
}

fn observed_beats(cadence_ns: u64) -> Beats {
    let heading = heading_ids();
    let (frames, _) = mount_sequence_at(
        cadence_ns,
        false,
        frame_at_cadence(sequence_end_ms() + 200.0, cadence_ns),
    );

    let dissolve_cue = first_frame(&frames, "the dissolve cue", |(scene, _)| {
        scene.glyph_runs > 0
    });
    let heading_frame = first_frame(&frames, "the heading piece", |(scene, _)| {
        occurrences(&scene.glyph_ids, &heading) > 0
    });
    let quiet = first_frame(&frames, "the sequence settling", |(_, needs_frame)| {
        !needs_frame
    });
    Beats {
        dissolve_cue: frame_ms(dissolve_cue, cadence_ns),
        heading: frame_ms(heading_frame, cadence_ns),
        end: frame_ms(quiet - 1, cadence_ns),
    }
}

#[test]
fn the_timeline_lands_on_the_same_wall_clock_at_120hz() {
    let _g = serial();
    let _ambient = setup();

    let sixty = observed_beats(FRAME_NS);
    let one_twenty = observed_beats(FRAME_NS_120);
    let frame = cadence_ms(FRAME_NS);

    for (what, at_60, at_120, expected, gates) in [
        (
            "the dissolve cue",
            sixty.dissolve_cue,
            one_twenty.dissolve_cue,
            dissolve_cue_ms(),
            1.0,
        ),
        (
            "the heading piece",
            sixty.heading,
            one_twenty.heading,
            assembly_start_ms() + HEADING_DELAY_MS,
            2.0,
        ),
        (
            "the sequence end",
            sixty.end,
            one_twenty.end,
            sequence_end_ms(),
            2.0,
        ),
    ] {
        assert!(
            (at_120 - at_60).abs() <= frame,
            "{what} moved with the cadence: {at_60:.1}ms at 60Hz vs {at_120:.1}ms at 120Hz"
        );
        for (rate, at) in [("60Hz", at_60), ("120Hz", at_120)] {
            assert!(
                at >= expected && at - expected <= gates * frame,
                "{what} at {rate} landed at {at:.1}ms — not inside the {gates} frame(s) \
                 after its {expected:.1}ms mark"
            );
        }
    }
}

#[test]
fn reduced_motion_collapses_the_sequence_on_its_first_frame() {
    let _g = serial();
    let _ambient = setup();

    // Defense in depth: the shell mounts `reduced_splash` instead, but a theme that flips
    // `reduce_motion` on *after* the mount decision must not hold the app behind the full timeline.
    let (frames, done) = mount_sequence(true, 4);
    assert!(done.get(), "the cue fires immediately under reduced motion");
    for (index, (scene, needs_frame)) in frames.iter().enumerate() {
        assert_eq!(scene.images, 0, "no icon animation");
        assert_eq!(
            scene.shadows, RESTING_SHADOWS,
            "no land flash under reduced motion, and the settled screen paints no halo either"
        );
        assert!(
            !needs_frame || index == 0,
            "frame {index} kept the shell spinning"
        );
    }
    assert_eq!(
        occurrences(&frames[0].0.glyph_ids, &heading_ids()),
        1,
        "reduced motion shows the finished screen"
    );
}

#[test]
fn the_reduced_fallback_holds_the_static_icon_then_cues() {
    let _g = serial();
    let _ambient = setup();

    let mut state = MuxrApp.init();
    let art = decoded_icon();
    let done = RwSignal::new(false);
    // Mirrors the shell (`AppState::splash_overlay`): the cue's write *unmounts* the overlay, so
    // this closure drops it once `done` is set — re-mounting it would never see the hold end.
    let mut logic = move |_: &mut AppState| -> AnyView<AppState> {
        if done.get() {
            any(page_backdrop::<AppState>())
        } else {
            any(reduced_splash(art.clone(), done))
        }
    };
    let frames = drive(
        &mut logic,
        &mut state,
        theme(true),
        frame_at(REDUCED_HOLD_MS + 100.0),
    );

    // The whole hold shows the icon. `reduce_motion` is on for every frame here (why this path was
    // chosen), so a cue short-circuiting on it would fire on frame 0 — a ~16ms flicker, not a beat.
    for (index, (scene, _)) in frames
        .iter()
        .take(frame_at(REDUCED_HOLD_MS) - 1)
        .enumerate()
    {
        assert_eq!(
            scene.images,
            1,
            "frame {index} ({:.0}ms) dropped the static icon mid-hold",
            frame_ms(index, FRAME_NS)
        );
    }

    let after = frame_at(REDUCED_HOLD_MS + 50.0);
    assert_eq!(
        frames[after].0.images, 0,
        "the overlay must unmount once its hold has elapsed"
    );
    assert!(done.get(), "and the finished screen follows it");
    assert!(
        !frames.last().expect("frames were painted").1,
        "nothing keeps asking for frames once it has cued"
    );
}

#[test]
fn the_cold_start_overlay_unmounts_onto_the_connect_screen() {
    let _g = serial();
    let _ambient = setup();

    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let frames = drive(
        &mut logic,
        &mut state,
        theme(false),
        frame_at(sequence_end_ms() + 400.0),
    );
    let heading = heading_ids();

    let (last, needs_frame) = frames.last().expect("frames were painted");
    assert_eq!(
        occurrences(&last.glyph_ids, &heading),
        1,
        "exactly one Connect screen is on screen after the handoff — the \
         overlay's copy is gone, the route's remains"
    );
    assert_eq!(last.images, 0, "no splash icon survives the handoff");
    assert!(!needs_frame, "and the app has settled");

    if frames[frame_at(500.0)].0.images == 1 {
        assert_eq!(
            occurrences(&frames[frame_at(500.0)].0.glyph_ids, &heading),
            1,
            "during the icon beat only the route's own copy is painted \
             (under an opaque backdrop)"
        );
        let assembling = &frames[frame_at(assembly_start_ms() + HEADING_DELAY_MS + 60.0)].0;
        assert_eq!(
            occurrences(&assembling.glyph_ids, &heading),
            2,
            "mid-assembly both copies are painted: the route's, and the \
             overlay's landing one"
        );
    }
}

#[test]
fn a_second_launch_decision_in_the_same_process_never_replays_the_splash() {
    let _g = serial();
    let _ambient = setup();

    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut first = MuxrApp.init();
    drive(&mut logic, &mut first, theme(false), 2);

    let mut second = MuxrApp.init();
    let frames = drive(&mut logic, &mut second, theme(false), frame_at(500.0));

    assert!(
        frames.iter().all(|(scene, _)| scene.images == 0),
        "a warm start paints no splash icon at all"
    );
    assert_eq!(
        occurrences(
            &frames.last().expect("frames were painted").0.glyph_ids,
            &heading_ids()
        ),
        1,
        "it goes straight to the Connect screen"
    );
}

const WORKBENCH_BANDS: [Size; 2] = [Size::new(1194.0, 834.0), Size::new(834.0, 1194.0)];
const PARITY_LABELS: [&str; 4] = ["Settings", "Connect", "Getting started", "Pair by QR code"];
const PARITY_VALUES: [&str; 3] = ["SAVED SERVERS", "SERVER URL", "Connect to server"];

fn parity_boxes<S: 'static, V: View<S>>(root: &RenderRoot<S, V>) -> Vec<(String, [f64; 4])> {
    let semantics = root.semantics();
    let find = |what: &str, by_label: bool| {
        semantics
            .nodes
            .iter()
            .find(|(_, node)| {
                if by_label {
                    node.label() == Some(what)
                } else {
                    node.value() == Some(what)
                }
            })
            .and_then(|(_, node)| node.bounds())
            .map(|b| (what.to_string(), [b.x0, b.y0, b.x1, b.y1]))
            .unwrap_or_else(|| panic!("{what:?} is painted"))
    };
    PARITY_LABELS
        .iter()
        .map(|what| find(what, true))
        .chain(PARITY_VALUES.iter().map(|what| find(what, false)))
        .collect()
}

#[test]
fn the_workbench_splash_assembly_lands_on_the_routes_first_frame() {
    let _g = serial();
    let _ambient = setup();
    let mut state = MuxrApp.init();
    let saved = splash_saved_servers();
    let theme = frust_glyph::baseline();

    for size in WORKBENCH_BANDS {
        provide_context(support::metrics_at(size.width, size.height));

        let mut splash_logic = |_: &mut ()| {
            let (pieces, assemble) = splash_assembly::<()>(&theme, &saved);
            assert_eq!(
                pieces.len(),
                5,
                "{size:?}: headline, saved, guide, settings, card"
            );
            AnyView::new(Stack(vec![assemble(pieces)]))
        };
        let mut splash_root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
        let mut splash_tcx = TextContext::new();
        support::frame_sized(
            &mut splash_root,
            &mut splash_logic,
            &mut (),
            &mut splash_tcx,
            size,
        );

        let nav: NavigatorController<AppState> = NavigatorController::new();
        let _router = install_app_router(&nav, &nav, expect_connection_controller());
        let (page_nav, host_nav) = (nav.clone(), nav.clone());
        let mut route_logic = move |_: &mut AppState| {
            AnyView::new(Stack(vec![
                AnyView::new(connect_page(page_nav.clone())),
                AnyView::new(navigator(&host_nav, || {
                    AnyView::new(SizedBox::<AppState>(Some(0.0), Some(0.0)))
                })),
            ]))
        };
        let mut route_root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        let mut route_tcx = TextContext::new();
        support::settle_sized(
            &mut route_root,
            &mut route_logic,
            &mut state,
            &mut route_tcx,
            size,
        );

        let (splash, route) = (parity_boxes(&splash_root), parity_boxes(&route_root));
        for ((what, a), (_, b)) in splash.iter().zip(&route) {
            assert!(
                a.iter()
                    .zip(b)
                    .all(|(x, y)| (x - y).abs() < support::EPSILON),
                "{size:?}: {what:?} is where the route paints it: {a:?} vs {b:?}"
            );
        }
    }
}

const HANDOFF_SIZES: [(Size, bool); 4] = [
    (Size::new(390.0, 844.0), false),
    (Size::new(720.0, 720.0), true),
    (Size::new(1194.0, 834.0), true),
    (Size::new(834.0, 1194.0), true),
];

fn text_boxes<S: 'static, V: View<S>>(root: &RenderRoot<S, V>) -> Vec<(String, [f64; 4])> {
    let mut boxes: Vec<(String, [f64; 4])> = root
        .semantics()
        .nodes
        .iter()
        .filter_map(|(_, node)| {
            let name = node.label().or_else(|| node.value())?.to_string();
            let b = node.bounds()?;
            Some((name, [b.x0, b.y0, b.x1, b.y1]))
        })
        .collect();
    boxes.sort_by(|a, b| a.partial_cmp(b).expect("finite bounds"));
    boxes
}

/// Everything a frame draws, in order: what, where and in which colour.
#[derive(Default)]
struct PaintLog(Vec<String>);

impl PaintScene for PaintLog {
    fn fill_rect(&mut self, origin: Point, size: Size, color: Color) {
        self.0.push(format!("rect {origin:?} {size:?} {color:?}"));
    }
    fn fill_rounded_rect(&mut self, origin: Point, size: Size, radius: f64, color: Color) {
        self.0
            .push(format!("rounded {origin:?} {size:?} {radius} {color:?}"));
    }
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, run: GlyphRun) {
        let ids: Vec<u32> = run.glyphs.iter().map(|glyph| glyph.id).collect();
        self.0.push(format!(
            "glyphs {:?} {} {:?} {ids:?}",
            run.transform, run.font_size, run.brush
        ));
    }
    fn fill_path(&mut self, origin: Point, path: &BezPath, brush: &Brush) {
        self.0.push(format!("fill {origin:?} {path:?} {brush:?}"));
    }
    fn stroke_path(&mut self, origin: Point, path: &BezPath, width: f64, brush: &Brush) {
        self.0
            .push(format!("stroke {origin:?} {path:?} {width} {brush:?}"));
    }
}

fn paint_log<S: 'static, V: View<S>>(root: &mut RenderRoot<S, V>) -> Vec<String> {
    let mut scene = PaintLog::default();
    root.paint(&mut scene, FrameTime::ZERO);
    scene.0
}

struct Handoff {
    boxes: [Vec<(String, [f64; 4])>; 2],
    painted: [Vec<String>; 2],
}

/// The splash's assembled pieces, then the route's first frame, at `size`.
fn handoff(state: &mut AppState, size: Size) -> Handoff {
    provide_context(support::metrics_at(size.width, size.height));
    let theme = frust_glyph::baseline();
    let saved = splash_saved_servers();
    let mut splash_logic = |_: &mut ()| {
        let (pieces, assemble) = splash_assembly::<()>(&theme, &saved);
        AnyView::new(Stack(vec![
            AnyView::new(page_backdrop::<()>()),
            assemble(pieces),
        ]))
    };
    let mut splash_root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
    let mut splash_tcx = TextContext::new();
    support::frame_sized(
        &mut splash_root,
        &mut splash_logic,
        &mut (),
        &mut splash_tcx,
        size,
    );

    let nav: NavigatorController<AppState> = NavigatorController::new();
    let _router = install_app_router(&nav, &nav, expect_connection_controller());
    let (page_nav, host_nav) = (nav.clone(), nav.clone());
    let mut route_logic = move |_: &mut AppState| {
        AnyView::new(Stack(vec![
            AnyView::new(connect_page(page_nav.clone())),
            AnyView::new(navigator(&host_nav, || {
                AnyView::new(SizedBox::<AppState>(Some(0.0), Some(0.0)))
            })),
        ]))
    };
    let mut route_root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
    let mut route_tcx = TextContext::new();
    support::settle_sized(
        &mut route_root,
        &mut route_logic,
        state,
        &mut route_tcx,
        size,
    );
    Handoff {
        boxes: [text_boxes(&splash_root), text_boxes(&route_root)],
        painted: [paint_log(&mut splash_root), paint_log(&mut route_root)],
    }
}

fn assert_lands(splash: &[(String, [f64; 4])], route: &[(String, [f64; 4])], name: &str) {
    let at = |boxes: &[(String, [f64; 4])]| {
        boxes
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, b)| *b)
            .unwrap_or_else(|| panic!("{name:?} is painted: {boxes:?}"))
    };
    let (a, b) = (at(splash), at(route));
    assert!(
        a.iter()
            .zip(&b)
            .all(|(x, y)| (x - y).abs() < support::EPSILON),
        "{name:?} is where the route paints it: {a:?} vs {b:?}"
    );
}

#[test]
fn the_splash_lands_on_the_unlock_screen_when_the_route_paints_it() {
    let _g = serial();
    let _ambient = setup();
    let mut state = MuxrApp.init();
    set_biometrics_available_for_tests(Some(true));
    let store = expect_saved_servers();
    let mut row = store.list().expect("mock store")[0].clone();
    row.has_credential = true;
    store.save(row).expect("mock store");

    for (size, _) in HANDOFF_SIZES {
        let [splash, route] = handoff(&mut state, size).boxes;
        let button = splash
            .iter()
            .map(|(name, _)| name.clone())
            .find(|name| name.starts_with("Unlock "))
            .expect("the unlock button assembles");
        for name in [
            "Welcome back",
            button.as_str(),
            "Add a server",
            "Reset saved credentials",
        ] {
            assert_lands(&splash, &route, name);
        }
        assert!(
            !splash
                .iter()
                .any(|(name, _)| name == "SERVER URL" || name == "SERVER ADDRESS"),
            "{size:?}: no form under the splash"
        );
    }
    set_biometrics_available_for_tests(Some(false));
}

#[test]
fn the_splash_lands_on_the_form_the_route_paints() {
    let _g = serial();
    let _ambient = setup();
    let mut state = MuxrApp.init();
    set_biometrics_available_for_tests(Some(true));

    let tablet_only = ["Connect to server", "Pair by QR code", "SERVER URL"];
    let phone_only = [
        PHONE_TITLE,
        PHONE_LINE,
        "Scan the pairing QR code",
        "SERVER ADDRESS",
        "New here? Getting started",
        "App settings",
    ];
    let shared = [
        "or type it in",
        "LOGIN TOKEN",
        "Remember for 4 weeks",
        "Certificate: Public domain (CA)",
        "Connect",
    ];
    for (size, tablet) in HANDOFF_SIZES {
        let [splash, route] = handoff(&mut state, size).boxes;
        let (own, other): (&[&str], &[&str]) = if tablet {
            (&tablet_only, &phone_only)
        } else {
            (&phone_only, &tablet_only)
        };
        for name in own.iter().chain(&shared) {
            assert_lands(&splash, &route, name);
        }
        for name in other.iter().chain(&["Welcome back", "\u{2192} connect"]) {
            for boxes in [&splash, &route] {
                assert!(
                    !boxes.iter().any(|(found, _)| found == name),
                    "{size:?}: {name:?} belongs to another screen"
                );
            }
        }
    }
    set_biometrics_available_for_tests(Some(false));
}

#[test]
fn the_phone_splash_paints_exactly_what_the_route_paints() {
    let _g = serial();
    let _ambient = setup();
    let mut state = MuxrApp.init();

    for (size, _) in HANDOFF_SIZES.into_iter().filter(|(_, tablet)| !tablet) {
        let [splash, route] = handoff(&mut state, size).painted;
        assert!(splash.len() > 20, "the form is painted: {splash:?}");
        for (index, (a, b)) in splash.iter().zip(&route).enumerate() {
            assert_eq!(a, b, "{size:?}: draw {index} differs");
        }
        assert_eq!(splash.len(), route.len(), "{size:?}");
    }
}
