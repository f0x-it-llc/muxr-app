//! The pane mirrors over the scriptable pane stream feed: what each layout, render and end does,
//! and which screens start a watch at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use frust::authoring::text::{FontFamily, TextContext};
use frust::authoring::{Color, PaintScene, Point, Size};
use frust::{AnyView, Component, Owner, SizedBox, any, provide_context};
use frust_core::RenderRoot;
use frust_scene::GlyphRun;
use kurbo::{Affine, BezPath, Rect};
use peniko::Brush;

use muxr::connection::expect_connection_controller;
use muxr::features::sessions::data::repositories::MockSessionsRepository;
use muxr::features::settings::data::repositories::MockPreferencesRepository;
use muxr::features::settings::di::{SharedPreferencesRepository, workbench_prefs_handle};
use muxr::features::settings::domain::entities::WorkbenchPrefs;
use muxr::features::terminal::data::feeds::mock_pane_feed::MockPaneStreamFeed;
use muxr::features::terminal::data::repositories::MockTerminalRepository;
use muxr::features::terminal::di::SharedPaneStreamFeed;
use muxr::features::terminal::domain::feed::LinkStatus;
use muxr::features::terminal::domain::pane_feed::{
    CellRect, CellSize, PaneEntry, PaneLayout, PaneStreamEnd, PaneStreamEvent,
};
use muxr::features::terminal::presentation::controller::{LiveSession, TerminalController};
use muxr::features::terminal::presentation::mirrors::{
    ATTACH_SETTLE, MIRROR_BACKOFF, MirrorInputs, MirrorPane, PaneMirrors,
};
use muxr::features::terminal::presentation::pane_marks::{AreaCells, PaneGap};
use muxr::features::terminal::presentation::term::mirror_stage::{
    MirrorStageView, PaneTileView, StagePane, StageSeam, StageSpec, TileBody,
};
use muxr::features::terminal::presentation::term::mirrors::{
    HINT_FADE, HINT_HOLD, MIRROR_OPACITY, WATCHING_HINT,
};
use muxr::responsive::OnWorkbenchStage;
use muxr::{AppState, MuxrApp};

mod support;
use support::{ms, node_labels, serial, setup};

const SESSION: &str = "herdr:alpha";
const INSTANCE: &str = "conn-1-panes";

struct Rig {
    feed: MockPaneStreamFeed,
    mirrors: PaneMirrors,
    enabled: bool,
    link: LinkStatus,
    connection_id: &'static str,
    attach_pane: Option<u32>,
    now: Instant,
}

impl Rig {
    fn new() -> Self {
        Rig {
            feed: MockPaneStreamFeed::default(),
            mirrors: PaneMirrors::default(),
            enabled: true,
            link: LinkStatus::Connected,
            connection_id: "conn-1",
            attach_pane: None,
            now: Instant::now(),
        }
    }

    /// Panes 1 (focused), 2 and 3 (over the cap), already opened.
    fn laid_out() -> Self {
        let mut rig = Rig::new();
        rig.tick();
        rig.send(layout(1, &[1, 2, 3], &[3]));
        rig
    }

    fn tick(&mut self) {
        let inputs = MirrorInputs {
            enabled: self.enabled,
            session: Some(SESSION),
            link: self.link,
            connection_id: self.connection_id,
            attach_pane: self.attach_pane,
        };
        self.mirrors.tick(&self.feed, inputs, self.now);
    }

    fn send(&mut self, event: PaneStreamEvent) {
        self.feed.push(event);
        self.tick();
    }

    fn end(&mut self, end: PaneStreamEnd) {
        self.send(PaneStreamEvent::Ended(end));
    }

    fn wait(&mut self, by: Duration) {
        self.now += by;
        self.tick();
    }

    fn pane(&self, pane_id: u32) -> Option<MirrorPane> {
        let panes = self.mirrors.snapshot().panes;
        panes.into_iter().find(|pane| pane.pane_id == pane_id)
    }

    fn text(&self, pane_id: u32) -> String {
        let emulator = self.mirrors.emulator(pane_id).expect("an emulator");
        emulator.borrow().screen().contents()
    }

    fn size(&self, pane_id: u32) -> (u16, u16) {
        let emulator = self.mirrors.emulator(pane_id).expect("an emulator");
        emulator.borrow().size()
    }

    fn opened(&self) -> usize {
        self.feed.watches().len()
    }
}

fn layout(focused: u32, ids: &[u32], unmirrored: &[u32]) -> PaneStreamEvent {
    PaneStreamEvent::Layout(PaneLayout {
        tab_id: 7,
        area: CellSize {
            cols: 120,
            rows: 40,
        },
        panes: ids
            .iter()
            .map(|&pane_id| PaneEntry {
                pane_id,
                rect: CellRect {
                    x: 0,
                    y: 0,
                    cols: 60,
                    rows: 20,
                },
                title: format!("pane {pane_id}"),
                focused: pane_id == focused,
            })
            .collect(),
        focused: Some(focused),
        revision: u64::from(focused),
        unmirrored: unmirrored.to_vec(),
    })
}

fn reset(pane_id: u32, text: &str) -> PaneStreamEvent {
    PaneStreamEvent::Render {
        pane_id,
        bytes: text.as_bytes().to_vec(),
        reset: true,
        revision: 1,
        seed: Some(CellSize { cols: 57, rows: 18 }),
    }
}

fn increment(pane_id: u32, text: &str) -> PaneStreamEvent {
    PaneStreamEvent::Render {
        pane_id,
        bytes: text.as_bytes().to_vec(),
        reset: false,
        revision: 1,
        seed: None,
    }
}

#[test]
fn a_layout_creates_an_emulator_per_mirrored_pane_and_publishes_placeholders() {
    let rig = Rig::laid_out();
    let snapshot = rig.mirrors.snapshot();

    assert_eq!(snapshot.area.cols, 120);
    assert_eq!(snapshot.revision, 1);
    let ids: Vec<u32> = snapshot.panes.iter().map(|pane| pane.pane_id).collect();
    assert_eq!(ids, [1, 2, 3]);
    assert!(rig.pane(1).unwrap().focused);
    assert_eq!(rig.pane(2).unwrap().title, "pane 2");
    assert_eq!(rig.pane(2).unwrap().seed, None);
    assert!(rig.mirrors.emulator(2).is_some());
    assert!(!rig.pane(3).unwrap().mirrored);
    assert!(rig.mirrors.emulator(3).is_none());
}

#[test]
fn a_reset_replaces_the_content_at_the_seed_size_not_the_rect() {
    let mut rig = Rig::laid_out();
    rig.send(reset(2, "first"));
    let held = rig.mirrors.emulator(2).unwrap();
    assert_eq!(rig.size(2), (57, 18));
    assert_eq!(rig.pane(2).unwrap().seed, Some((57, 18)));
    rig.send(increment(2, " more"));
    assert_eq!(rig.text(2), "first more");

    rig.send(reset(2, "second"));

    assert_eq!(rig.text(2), "second");
    assert_eq!(held.borrow().screen().contents(), "second", "same handle");
}

#[test]
fn an_increment_before_the_first_reset_is_dropped() {
    let mut rig = Rig::laid_out();

    rig.send(increment(2, "early"));

    assert_eq!(rig.text(2), "");
    assert!(!rig.mirrors.take_rendered());
}

#[test]
fn a_render_bumps_its_own_panes_generation_only() {
    let mut rig = Rig::laid_out();
    rig.send(reset(1, "one"));
    rig.send(reset(2, "two"));
    let (one, two) = (rig.mirrors.generation(1), rig.mirrors.generation(2));

    rig.send(increment(2, " more"));

    assert!(rig.mirrors.generation(2) > two);
    assert_eq!(rig.mirrors.generation(1), one);
    let two = rig.mirrors.generation(2);

    rig.send(reset(2, "again"));

    assert!(rig.mirrors.generation(2) > two, "a reset bumps it too");
    assert_eq!(rig.mirrors.generation(1), one);
}

#[test]
fn gone_removes_the_emulator_and_keeps_the_layout_entry() {
    let mut rig = Rig::laid_out();
    rig.send(reset(2, "shown"));

    rig.send(PaneStreamEvent::Gone { pane_id: 2 });

    assert!(rig.mirrors.emulator(2).is_none());
    let pane = rig.pane(2).expect("still listed");
    assert!(!pane.mirrored);
    assert_eq!(pane.seed, None);
    rig.send(layout(1, &[1, 2, 3], &[3]));
    rig.send(increment(2, "late"));
    assert!(rig.mirrors.emulator(2).is_none());
    rig.send(reset(2, "back"));
    assert_eq!(rig.text(2), "back");
}

#[test]
fn a_render_for_a_pane_outside_the_layout_or_over_the_cap_is_ignored() {
    let mut rig = Rig::laid_out();
    rig.send(reset(2, "shown"));
    rig.send(layout(1, &[1, 3], &[3]));
    assert!(rig.pane(2).is_none());

    rig.send(reset(2, "late"));
    rig.send(reset(3, "capped"));

    assert!(rig.mirrors.emulator(2).is_none());
    assert!(rig.mirrors.emulator(3).is_none());
}

#[test]
fn a_focus_swap_keeps_content_with_its_pane_id() {
    let mut rig = Rig::laid_out();
    rig.send(reset(2, "two"));

    rig.send(layout(2, &[2, 1, 3], &[3]));

    assert!(rig.pane(2).unwrap().focused);
    assert!(!rig.pane(1).unwrap().focused);
    assert_eq!(rig.text(2), "two");
    rig.send(reset(1, "one"));
    assert_eq!(rig.text(1), "one");
    assert_eq!(rig.text(2), "two");
}

fn attached(rig: &Rig) -> Vec<u32> {
    let panes = rig.mirrors.snapshot().panes;
    panes
        .iter()
        .filter(|pane| pane.attached)
        .map(|pane| pane.pane_id)
        .collect()
}

#[test]
fn the_attach_marks_its_own_pane_whatever_the_multiplexer_focuses() {
    let mut rig = Rig::new();
    rig.attach_pane = Some(3);
    rig.tick();
    rig.send(layout(1, &[1, 2, 3], &[]));

    assert_eq!(attached(&rig), [3]);
    assert!(rig.pane(1).unwrap().focused && !rig.pane(1).unwrap().attached);
}

#[test]
fn an_unpointed_attach_stays_where_it_started_when_the_focus_moves() {
    let mut rig = Rig::laid_out();
    assert_eq!(attached(&rig), [1]);

    rig.send(layout(2, &[1, 2, 3], &[3]));

    assert_eq!(attached(&rig), [1]);
}

#[test]
fn a_newly_attached_pane_drops_its_content_and_the_old_one_waits_for_its_reset() {
    let mut rig = Rig::laid_out();
    rig.send(reset(2, "two"));

    rig.attach_pane = Some(2);
    rig.tick();

    assert_eq!(attached(&rig), [2]);
    assert_eq!(rig.pane(2).unwrap().seed, None);
    assert_eq!(rig.pane(1).unwrap().seed, None);
    rig.send(reset(1, "one"));
    assert_eq!(rig.pane(1).unwrap().seed, Some((57, 18)));
}

#[test]
fn a_pane_missing_from_the_layout_holds_the_arrangement_and_then_attaches_nothing() {
    let mut rig = Rig::laid_out();
    let before = rig.mirrors.snapshot();

    rig.attach_pane = Some(9);
    rig.tick();
    rig.send(layout(2, &[2, 3], &[3]));
    rig.wait(ATTACH_SETTLE - Duration::from_millis(1));
    assert_eq!(rig.mirrors.snapshot(), before);

    rig.wait(Duration::from_millis(1));
    assert!(attached(&rig).is_empty());
    assert_eq!(rig.mirrors.snapshot().panes.len(), 2);

    rig.send(layout(3, &[2, 9], &[]));
    assert_eq!(attached(&rig), [9]);
}

#[test]
fn the_watch_follows_the_attach_under_one_client_id_and_drops_the_old_stream_first() {
    let mut rig = Rig::laid_out();
    rig.tick();
    assert_eq!(rig.opened(), 1);

    rig.connection_id = "conn-2";
    rig.tick();

    let watches = rig.feed.watches();
    assert_eq!(watches.len(), 2);
    assert_eq!(rig.feed.open_streams(), 1, "the first one was dropped");
    for (watch, connection_id) in watches.iter().zip(["conn-1", "conn-2"]) {
        assert_eq!(watch.session, SESSION);
        assert_eq!(watch.tab_id, 0);
        assert_eq!(watch.max_panes, 0);
        assert_eq!(watch.exclude_connection_id, connection_id);
        assert_eq!(watch.client_instance_id, INSTANCE);
    }
}

#[test]
fn reattach_required_waits_for_a_new_connection_id() {
    let mut rig = Rig::laid_out();
    rig.send(reset(2, "kept"));

    rig.end(PaneStreamEnd::ReattachRequired);
    rig.link = LinkStatus::Reconnecting;
    rig.wait(Duration::from_secs(60));
    rig.link = LinkStatus::Connected;
    rig.wait(Duration::from_secs(60));
    assert_eq!(rig.opened(), 1, "never reopened on an unchanged id");

    rig.connection_id = "conn-2";
    rig.tick();

    assert_eq!(rig.opened(), 2);
    assert_eq!(rig.feed.watches()[1].exclude_connection_id, "conn-2");
    rig.send(layout(1, &[1, 2, 3], &[3]));
    rig.send(increment(2, " stale"));
    assert_eq!(rig.text(2), "kept", "no increment before the new reset");
    rig.send(reset(2, "fresh"));
    assert_eq!(rig.text(2), "fresh");
}

#[test]
fn a_reattaching_link_opens_nothing() {
    let mut rig = Rig::new();
    rig.link = LinkStatus::Reconnecting;
    rig.tick();
    rig.link = LinkStatus::Connected;
    rig.connection_id = "";
    rig.tick();

    assert_eq!(rig.opened(), 0);
}

#[test]
fn an_ended_attach_stops_and_frees_until_a_new_one() {
    for link in [
        LinkStatus::Closed,
        LinkStatus::PaneGone,
        LinkStatus::Disconnected,
    ] {
        let mut rig = Rig::laid_out();
        rig.link = link;
        rig.tick();

        assert_eq!(rig.feed.open_streams(), 0, "{link:?}");
        assert!(rig.mirrors.snapshot().panes.is_empty(), "{link:?}");

        rig.link = LinkStatus::Connected;
        rig.connection_id = "conn-2";
        rig.tick();
        assert_eq!(rig.opened(), 2, "{link:?}");
    }
}

#[test]
fn an_end_that_stops_never_retries_until_a_new_attach_or_a_toggle() {
    for end in [
        PaneStreamEnd::NotAvailable,
        PaneStreamEnd::Busy {
            limit: "per token".to_string(),
        },
        PaneStreamEnd::Unauthenticated,
    ] {
        let mut rig = Rig::laid_out();
        rig.end(end.clone());
        rig.wait(Duration::from_secs(600));
        assert_eq!(rig.opened(), 1, "{end:?}");
        assert!(rig.mirrors.snapshot().panes.is_empty(), "{end:?}");

        rig.enabled = false;
        rig.tick();
        rig.enabled = true;
        rig.tick();
        assert_eq!(rig.opened(), 2, "{end:?} after a toggle");

        rig.end(end.clone());
        rig.connection_id = "conn-2";
        rig.tick();
        assert_eq!(rig.opened(), 3, "{end:?} after a new attach");
    }
}

#[test]
fn a_clean_close_does_nothing() {
    let mut rig = Rig::laid_out();

    rig.end(PaneStreamEnd::ClosedOk);
    rig.wait(Duration::from_secs(600));

    assert_eq!(rig.opened(), 1);
    assert_eq!(rig.mirrors.snapshot().panes.len(), 3);
}

#[test]
fn a_failed_stream_retries_three_times_per_attach_with_backoff() {
    let mut rig = Rig::laid_out();
    for (attempt, wait) in MIRROR_BACKOFF.into_iter().enumerate() {
        rig.end(PaneStreamEnd::Failed);
        rig.wait(wait - Duration::from_millis(1));
        assert_eq!(rig.opened(), attempt + 1, "not before its wait");
        rig.wait(Duration::from_millis(1));
        assert_eq!(rig.opened(), attempt + 2);
    }

    rig.end(PaneStreamEnd::Failed);
    rig.wait(Duration::from_secs(600));

    assert_eq!(rig.opened(), 4);
    rig.connection_id = "conn-2";
    rig.tick();
    assert_eq!(rig.opened(), 5);
}

#[test]
fn a_vanished_tab_restarts_at_once_and_then_within_the_same_bound() {
    let mut rig = Rig::laid_out();

    rig.end(PaneStreamEnd::TabGone);
    rig.tick();
    assert_eq!(rig.opened(), 2);
    assert_eq!(rig.feed.watches()[1].tab_id, 0);

    for _ in 0..10 {
        rig.end(PaneStreamEnd::TabGone);
        rig.wait(Duration::from_secs(10));
    }
    assert_eq!(rig.opened(), 4);
}

#[test]
fn a_read_only_refusal_retries_once() {
    let mut rig = Rig::laid_out();

    rig.end(PaneStreamEnd::ReadOnlyTab);
    rig.tick();
    assert_eq!(rig.opened(), 2);
    rig.end(PaneStreamEnd::ReadOnlyTab);
    rig.wait(Duration::from_secs(600));

    assert_eq!(rig.opened(), 2);
}

#[test]
fn closing_frees_everything_and_never_reopens() {
    let mut rig = Rig::laid_out();

    rig.mirrors.close();
    rig.connection_id = "conn-2";
    rig.tick();

    assert_eq!(rig.feed.open_streams(), 0);
    assert_eq!(rig.opened(), 1);
    assert!(rig.mirrors.emulator(2).is_none());
    assert!(rig.mirrors.snapshot().panes.is_empty());
}

struct Screen {
    feed: MockPaneStreamFeed,
    controller: Arc<TerminalController>,
    mirrors: PaneMirrors,
    owner: Owner,
}

impl Screen {
    /// A controller on `session` with its attach claimed and the preference as given.
    fn new(session: &str, prefs: WorkbenchPrefs) -> Self {
        let owner = setup();
        let feed = MockPaneStreamFeed::default();
        let preferences = Arc::new(MockPreferencesRepository::seeded());
        provide_context::<SharedPaneStreamFeed>(Arc::new(feed.clone()));
        provide_context::<SharedPreferencesRepository>(preferences.clone());
        workbench_prefs_handle().publish(prefs);
        let controller = Arc::new(TerminalController::new(
            Arc::new(MockTerminalRepository::seeded()),
            Arc::new(MockSessionsRepository::seeded()),
            preferences,
            Some(session.to_string()),
        ));
        controller.attach_live();
        Screen {
            feed,
            controller,
            mirrors: PaneMirrors::default(),
            owner,
        }
    }

    fn tick(&mut self, capable: bool) {
        self.controller.tick_mirrors(
            &mut self.mirrors,
            LinkStatus::Connected,
            "conn-1",
            capable,
            Instant::now(),
        );
    }

    fn published(&self) -> usize {
        use frust::GetUntracked;
        self.controller.pane_mirrors.get_untracked().panes.len()
    }
}

fn workbench(enabled: bool, show_all_panes: bool) -> WorkbenchPrefs {
    WorkbenchPrefs {
        enabled,
        show_all_panes,
        ..WorkbenchPrefs::default()
    }
}

#[test]
fn a_tablet_workbench_on_herdr_or_rex_publishes_the_mirrors() {
    let _g = serial();
    for session in [SESSION, "rex:alpha"] {
        let mut screen = Screen::new(session, workbench(true, true));
        screen.controller.set_docked(true);
        screen.tick(true);
        screen.feed.push(layout(1, &[1, 2], &[]));
        screen.tick(true);

        assert_eq!(screen.feed.watches()[0].session, session);
        assert_eq!(screen.published(), 2);

        workbench_prefs_handle().publish(workbench(true, false));
        screen.tick(true);
        assert_eq!(screen.feed.open_streams(), 0);
        assert_eq!(screen.published(), 0);
    }
}

#[test]
fn a_narrow_stage_counts_as_the_workbench() {
    let _g = serial();
    let mut screen = Screen::new(SESSION, workbench(true, true));

    screen.owner.child().with(|| {
        provide_context(OnWorkbenchStage);
        screen.controller.set_docked(false);
    });
    screen.tick(true);

    assert_eq!(screen.feed.watches().len(), 1);
}

#[test]
fn a_class_change_to_compact_stops_the_watch() {
    let _g = serial();
    let mut screen = Screen::new(SESSION, workbench(true, true));
    screen.controller.set_docked(true);
    screen.tick(true);

    screen.controller.set_docked(false);
    screen.tick(true);

    assert_eq!(screen.feed.open_streams(), 0);
}

#[test]
fn nothing_else_starts_a_watch() {
    let _g = serial();
    let cases = [
        ("a phone", SESSION, workbench(true, true), false, true),
        ("workbench off", SESSION, workbench(false, true), true, true),
        ("panes off", SESSION, workbench(true, false), true, true),
        ("no capability", SESSION, workbench(true, true), true, false),
        ("zellij", "zellij:dev", workbench(true, true), true, true),
        ("tmux", "tmux:dev", workbench(true, true), true, true),
    ];
    for (case, session, prefs, docked, capable) in cases {
        let mut screen = Screen::new(session, prefs);
        screen.controller.set_docked(docked);
        screen.tick(capable);

        assert!(screen.feed.watches().is_empty(), "{case}");
    }
}

#[test]
fn dropping_the_live_session_closes_its_mirrors() {
    let _g = serial();
    let _owner = setup();
    let _state: AppState = MuxrApp.init();
    let controller = Arc::new(TerminalController::new(
        Arc::new(MockTerminalRepository::seeded()),
        Arc::new(MockSessionsRepository::seeded()),
        Arc::new(MockPreferencesRepository::seeded()),
        Some(SESSION.to_string()),
    ));
    let session = LiveSession::enter(&controller, &expect_connection_controller());
    let mirrors = std::rc::Rc::clone(&session.mirrors);
    let mut rig = Rig::new();
    rig.mirrors = std::mem::take(&mut mirrors.borrow_mut());
    rig.tick();
    *mirrors.borrow_mut() = std::mem::take(&mut rig.mirrors);
    assert_eq!(rig.feed.open_streams(), 1);

    drop(session);

    assert_eq!(rig.feed.open_streams(), 0);
}

/// Records the layers a paint pushes and the glyph runs it draws.
#[derive(Default)]
struct Layers {
    pushed: Vec<(Point, Size, f32)>,
    glyph_runs: usize,
}

impl PaintScene for Layers {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn fill_rounded_rect(&mut self, _origin: Point, _size: Size, _radius: f64, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, _run: GlyphRun) {
        self.glyph_runs += 1;
    }
    fn draw_image(&mut self, _data: &peniko::ImageData, _dest: Rect) {}
    fn fill_path(&mut self, _origin: Point, _path: &BezPath, _brush: &Brush) {}
    fn stroke_path(&mut self, _origin: Point, _path: &BezPath, _width: f64, _brush: &Brush) {}
    fn push_transform(&mut self, _transform: Affine) {}
    fn push_layer(&mut self, origin: Point, size: Size, alpha: f32) {
        self.pushed.push((origin, size, alpha));
    }
}

impl Layers {
    fn dimmed(&self) -> Vec<(Point, Size)> {
        let dim = |layer: &&(Point, Size, f32)| layer.2 == MIRROR_OPACITY;
        self.pushed.iter().filter(dim).map(|l| (l.0, l.1)).collect()
    }

    /// The opacity the hint's pill was drawn at.
    fn hint(&self) -> Option<f32> {
        self.pushed
            .iter()
            .find(|layer| layer.1.height == 32.0)
            .map(|layer| layer.2)
    }
}

const STAGE: Size = Size::new(800.0, 500.0);

/// The attach on the left half, `tile` on the right, as the page stacks them.
fn stage(seam: &StageSeam, tile: fn() -> TileBody) -> MirrorStageView<()> {
    let pane = |pane_id: u32, x: u32| StagePane {
        pane_id,
        at: AreaCells {
            x,
            y: 0,
            cols: 60,
            rows: 40,
        },
        attached: pane_id == 1,
        title: String::new(),
        agent: None,
    };
    let spec = StageSpec {
        area: (120, 40),
        panes: vec![pane(1, 0), pane(2, 60)],
        separation: 0.0,
        inset: PaneGap::of(12),
        family: FontFamily::default(),
        font_size: 12.0,
        solo: false,
    };
    let tile = PaneTileView {
        body: tile(),
        inset: PaneGap::of(12),
        fill: Color::BLACK,
        ink: Color::WHITE,
        origin: seam.tile_origin(2),
    };
    let blank = || -> AnyView<()> { any(SizedBox::<()>(None, None)) };
    MirrorStageView {
        children: vec![blank(), any(tile), blank()],
        spec,
        seam: seam.clone(),
        on_sized: std::rc::Rc::new(|| {}),
    }
}

struct Mounted {
    root: RenderRoot<(), MirrorStageView<()>>,
}

impl Mounted {
    fn new(tile: fn() -> TileBody) -> Mounted {
        let seam = StageSeam::default();
        let mut root: RenderRoot<(), MirrorStageView<()>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        root.rebuild(&mut |_: &mut ()| stage(&seam, tile), &mut ());
        let mut tcx = TextContext::new();
        let tcx: &mut dyn std::any::Any = &mut tcx;
        root.layout_with_text(STAGE, tcx);
        Mounted { root }
    }

    fn paint(&mut self, at_ms: f64) -> Layers {
        let mut scene = Layers::default();
        self.root.paint(&mut scene, ms(at_ms));
        scene
    }

    fn says_it_watches(&self) -> bool {
        node_labels(&self.root).iter().any(|l| l == WATCHING_HINT)
    }
}

#[test]
fn a_mirror_is_dimmed_and_the_attach_beside_it_is_not() {
    let _owner = setup();
    let mut mounted = Mounted::new(|| TileBody::Waiting);

    let dimmed = mounted.paint(0.0).dimmed();

    assert_eq!(dimmed, [(Point::new(400.0, 0.0), Size::new(400.0, 500.0))]);
}

#[test]
fn a_pane_that_is_not_mirrored_is_neither_dimmed_nor_hinted() {
    let _owner = setup();
    let mut mounted = Mounted::new(|| TileBody::NotShown);

    let scene = mounted.paint(0.0);

    assert!(scene.pushed.is_empty(), "{:?}", scene.pushed);
    assert!(!mounted.says_it_watches());
}

#[test]
fn the_watching_hint_shows_once_for_a_session_and_not_again() {
    let _owner = setup();
    let hold = HINT_HOLD.as_secs_f64() * 1_000.0;
    let fade = HINT_FADE.as_secs_f64() * 1_000.0;
    let mut mounted = Mounted::new(|| TileBody::Waiting);

    let first = mounted.paint(1_000.0);
    assert_eq!(first.hint(), Some(1.0));
    assert!(first.glyph_runs > 0);
    assert!(mounted.says_it_watches());

    assert_eq!(mounted.paint(1_000.0 + hold - 1.0).hint(), Some(1.0));
    let fading = mounted.paint(1_000.0 + hold + fade / 2.0).hint();
    assert!(
        fading.is_some_and(|alpha| alpha > 0.0 && alpha < 1.0),
        "{fading:?}"
    );

    let after = mounted.paint(1_000.0 + hold + fade);
    assert_eq!(after.hint(), None);
    assert_eq!(after.dimmed().len(), 1, "still quiet");
    assert!(!mounted.says_it_watches());

    let mut next_tab = Mounted::new(|| TileBody::Waiting);
    assert_eq!(next_tab.paint(20_000.0).hint(), None);
}
