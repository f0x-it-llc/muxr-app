//! The tablet workbench frame, mounted through the whole app: behind the preference on a tablet
//! window the shell swaps its bar, FAB and switcher stage for the frame; everywhere else the tree
//! is the one the shell always built.

use std::any::Any;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use frust::{AnyView, Component, GetUntracked};
use frust_core::accesskit::{NodeId, Role};
use frust_core::{CornerInset, CornerInsets, RenderRoot, WindowInsets};
use frust_reactive::TrackedScope;
use frust_text::TextContext;
use kurbo::Size;

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::settings::domain::entities::WorkbenchPrefs;
use muxr::features::settings::domain::entities::{RailMemory, RailState};
use muxr::routes::app_nav;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::workbench::shell::{NAVIGATOR_LABEL, STRIP_LABEL};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, metrics_at, ms, node_labels, node_roles, node_values, reprovide_metrics,
    serial, set_workbench, settle_sized, setup,
};

const LANDSCAPE: Size = Size::new(1194.0, 834.0);
const PORTRAIT: Size = Size::new(834.0, 1194.0);
const PHONE: Size = Size::new(390.0, 844.0);
const LARGE_PORTRAIT: Size = Size::new(1032.0, 1376.0);

const FRAME_MS: f64 = 16.0;
const PARK_FRAME_CAP: usize = 600;

const DISCONNECT_TITLE: &str = "Disconnect from server?";
const SWITCHER_FAB_LABEL: &str = "Servers";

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

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    clock: f64,
    scope: TrackedScope,
    size: Size,
}

impl Harness {
    fn on_sessions(size: Size, workbench: bool) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut harness = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state: MuxrApp.init(),
            tcx: TextContext::new(),
            clock: support::SETTLE_MS,
            scope: TrackedScope::new(),
            size,
        };
        reprovide_metrics(metrics_at(size.width, size.height));
        set_workbench(workbench);
        harness.frame();
        expect_connection_controller().connect(mock_target());
        harness.push("/sessions");
        harness.park();
        harness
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

    fn push(&mut self, location: &str) {
        app_nav().push(location);
        self.settle();
    }

    fn resize(&mut self, size: Size) {
        self.size = size;
        reprovide_metrics(metrics_at(size.width, size.height));
    }

    fn requested_frame(&mut self) -> bool {
        self.clock += FRAME_MS;
        let (root, logic, state, scope) = (
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &self.scope,
        );
        scope.track(|| root.rebuild(logic, state));
        let tcx: &mut dyn Any = &mut self.tcx;
        self.root.layout_with_text(self.size, tcx);
        let outcome = self.root.paint(&mut RecScene::default(), ms(self.clock));
        let converging = outcome.needs_frame && !outcome.needs_frame_paced_only;
        converging || self.scope.is_dirty()
    }

    fn park(&mut self) {
        for _ in 0..PARK_FRAME_CAP {
            if !self.requested_frame() {
                return;
            }
        }
        panic!("the app never stopped asking for frames ({PARK_FRAME_CAP} of them)");
    }

    fn labels(&self) -> Vec<String> {
        node_labels(&self.root)
    }

    fn has_label(&self, label: &str) -> bool {
        self.labels().iter().any(|l| l == label)
    }

    fn has_bar(&self) -> bool {
        node_roles(&self.root).contains(&Role::TitleBar)
    }

    fn node_id(&self, label: &str) -> Option<NodeId> {
        self.root
            .semantics()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some(label))
            .map(|(id, _)| id)
    }

    fn top_of(&self, label: &str) -> Option<f64> {
        self.root
            .semantics()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .map(|bounds| bounds.y0)
    }

    fn columns(&self) -> (Option<NodeId>, Option<NodeId>) {
        (self.node_id(STRIP_LABEL), self.node_id(NAVIGATOR_LABEL))
    }

    fn outer_generation(&self) -> u64 {
        self.state.nav.controller().route_generation()
    }

    /// Labels and roles in pass order: what assistive technology reads of the tree.
    fn tree(&self) -> (Vec<String>, Vec<Role>) {
        (self.labels(), node_roles(&self.root))
    }
}

fn assert_workbench(h: &Harness) {
    assert!(h.has_label(STRIP_LABEL), "the strip: {:?}", h.labels());
    assert!(
        h.has_label(NAVIGATOR_LABEL),
        "the navigator: {:?}",
        h.labels()
    );
    assert_frameless(h);
}

fn assert_frameless(h: &Harness) {
    assert!(!h.has_bar(), "no app bar: {:?}", node_roles(&h.root));
    assert!(
        !h.has_label(SWITCHER_FAB_LABEL),
        "no switcher FAB: {:?}",
        h.labels()
    );
}

fn assert_shell_tree(h: &Harness) {
    assert!(h.has_bar(), "the app bar: {:?}", node_roles(&h.root));
    assert!(
        h.has_label(SWITCHER_FAB_LABEL),
        "the switcher FAB on /sessions: {:?}",
        h.labels()
    );
    assert!(
        !h.has_label(STRIP_LABEL) && !h.has_label(NAVIGATOR_LABEL),
        "no workbench column: {:?}",
        h.labels()
    );
}

#[test]
fn a_landscape_tablet_with_the_preference_mounts_both_columns_and_no_bar_or_fab() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::on_sessions(LANDSCAPE, true);
    assert_workbench(&h);
}

#[test]
fn a_portrait_tablet_with_the_preference_drops_the_bar_and_fab_and_lays_out_no_column() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::on_sessions(PORTRAIT, true);
    assert_frameless(&h);
    assert_eq!(
        h.columns(),
        (None, None),
        "the Collapsed band has no rail column: {:?}",
        h.labels()
    );
}

#[test]
fn navigating_the_stage_keeps_both_columns_and_never_touches_the_outer_navigator() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    let columns = h.columns();
    assert!(
        columns.0.is_some() && columns.1.is_some(),
        "{:?}",
        h.labels()
    );
    let generation = h.outer_generation();
    let depth = h.state.nav.controller().depth();

    for location in ["/terminal?session=s-1", "/monitor", "/settings"] {
        h.push(location);
        assert_eq!(
            h.columns(),
            columns,
            "{location}: the same strip and navigator stay mounted"
        );
        assert_frameless(&h);
        assert_eq!(
            h.outer_generation(),
            generation,
            "{location}: no outer-navigator op"
        );
        assert_eq!(h.state.nav.controller().depth(), depth);
    }
}

#[test]
fn the_strip_starts_below_the_top_leading_window_control() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    let control = CornerInset::new(72.0, 30.0);
    h.root.set_insets(
        WindowInsets::default().with_corner_insets(CornerInsets::new(
            control,
            CornerInset::ZERO,
            CornerInset::ZERO,
            CornerInset::ZERO,
        )),
    );
    h.park();

    assert_eq!(h.top_of(STRIP_LABEL), Some(control.height));
    assert_eq!(h.top_of(NAVIGATOR_LABEL), Some(0.0));
}

#[test]
fn a_full_band_portrait_window_follows_the_portrait_rail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LARGE_PORTRAIT, true);
    assert_frameless(&h);
    assert_eq!(h.columns(), (None, None), "portrait starts hidden");

    workbench_prefs_handle().publish(WorkbenchPrefs {
        enabled: true,
        rail: RailMemory::new(RailState::Expanded, RailState::Strip),
    });
    h.park();
    assert!(h.has_label(STRIP_LABEL), "{:?}", h.labels());
    assert!(!h.has_label(NAVIGATOR_LABEL), "{:?}", h.labels());
}

#[test]
fn a_landscape_tablet_without_the_preference_keeps_the_bar_and_the_fab() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::on_sessions(LANDSCAPE, false);
    assert_shell_tree(&h);
}

#[test]
fn a_phone_window_ignores_the_preference() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(PHONE, true);
    assert_shell_tree(&h);
    let with_preference = h.tree();

    set_workbench(false);
    h.park();
    assert_eq!(
        h.tree(),
        with_preference,
        "the phone tree is the same with the preference on or off"
    );
}

#[test]
fn shrinking_to_a_phone_swaps_back_to_the_shell_tree_within_three_frames() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    assert_workbench(&h);

    h.resize(PHONE);
    for _ in 0..3 {
        h.frame();
    }
    assert_shell_tree(&h);
}

#[test]
fn switching_the_preference_on_swaps_the_frame_in_place() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, false);
    assert_shell_tree(&h);

    set_workbench(true);
    h.park();
    assert_workbench(&h);
}

#[test]
fn back_on_sessions_still_asks_to_disconnect() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(LANDSCAPE, true);
    let depth = h.state.nav.controller().depth();

    frust::push_back_press();
    h.settle();
    h.park();

    assert!(
        node_values(&h.root).iter().any(|v| v == DISCONNECT_TITLE),
        "the disconnect confirmation: {:?}",
        node_values(&h.root)
    );
    assert_eq!(h.state.nav.controller().depth(), depth, "nothing popped");
    assert!(expect_connection_controller().connected.get_untracked());
}

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("reading {}: {e}", dir.display())) {
        let path = entry.unwrap_or_else(|e| panic!("dir entry: {e}")).path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Code lines naming `workbench_page`, with the name of the `fn` each sits in.
fn references(contents: &str) -> Vec<(usize, Option<String>)> {
    let mut current_fn = None;
    let mut hits = Vec::new();
    for (index, line) in contents.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        if !line.starts_with(' ')
            && let Some(at) = code.find("fn ")
        {
            let name: String = code[at + 3..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            current_fn = Some(name);
        }
        if code.starts_with("use ") {
            continue;
        }
        if code.contains("workbench_page") {
            hits.push((index + 1, current_fn.clone()));
        }
    }
    hits
}

#[test]
fn the_workbench_page_is_reached_only_from_the_shell_page() {
    let mut files = Vec::new();
    rust_files(&src_dir(), &mut files);
    let mut stray = Vec::new();
    let mut from_shell_page = 0;
    for path in files {
        let rel = path
            .strip_prefix(src_dir())
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let contents = fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {rel}: {e}"));
        for (line, inside) in references(&contents) {
            match (rel.as_str(), inside.as_deref()) {
                ("workbench/shell.rs", Some("workbench_page")) => {}
                ("shell.rs", Some("shell_page")) => from_shell_page += 1,
                _ => stray.push(format!("{rel}:{line} (in {inside:?})")),
            }
        }
    }
    assert!(
        stray.is_empty(),
        "workbench_page is mounted only by shell_page: {stray:?}"
    );
    assert_eq!(from_shell_page, 1, "shell_page mounts it exactly once");
}

#[test]
fn the_reference_scan_reads_the_enclosing_fn_and_skips_imports_and_comments() {
    let source = "use crate::workbench::shell::workbench_page;\n\
                  pub(crate) fn shell_page() {\n    workbench_page();\n}\n\
                  // workbench_page in prose\n\
                  fn other() {\n    let _ = workbench_page;\n}\n";
    assert_eq!(
        references(source),
        [
            (3, Some("shell_page".to_string())),
            (7, Some("other".to_string()))
        ]
    );
}
