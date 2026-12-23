//! The Tablet Connect headline wraps inside the panel column instead of clipping.

use frust::{AnyView, Stack, any};
use frust_core::RenderRoot;
use frust_core::accesskit::{Node, Rect};
use frust_text::TextContext;
use kurbo::Size;

use muxr::features::connect::presentation::widgets::tablet::{
    tablet_splash_layout, tablet_splash_pieces,
};

mod support;
use support::{frame_sized, serial, setup};

const NARROW: Size = Size::new(951.0, 669.0);
const WIDE: Size = Size::new(1194.0, 834.0);
const PANEL_WIDTH: f64 = 420.0;
const BACKENDS: [&str; 4] = ["herdr", "tmux", "rex", "zellij"];

fn headline_node(node: &Node) -> bool {
    node.value().is_some_and(|v| v.contains("rex or zellij"))
}

/// The headline's text and its painted bounds on the splash's Full tablet assembly.
fn headline_at(size: Size) -> (String, Rect) {
    let theme = frust_glyph::baseline();
    let mut logic = move |_state: &mut ()| {
        any(Stack(vec![tablet_splash_layout(
            &theme,
            true,
            tablet_splash_pieces::<()>(&theme, &[], true),
        )]))
    };
    let mut root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
    let mut state = ();
    let mut tcx = TextContext::new();
    frame_sized(&mut root, &mut logic, &mut state, &mut tcx, size);
    let semantics = root.semantics();
    let node = semantics
        .nodes
        .iter()
        .map(|(_, node)| node)
        .find(|node| headline_node(node))
        .expect("the panel paints the headline");
    (
        node.value().unwrap_or_default().to_string(),
        node.bounds().expect("the headline has bounds"),
    )
}

#[test]
fn the_headline_stays_whole_and_inside_the_panel_on_a_narrow_window() {
    let _g = serial();
    let _ambient = setup();
    let (copy, bounds) = headline_at(NARROW);
    for word in BACKENDS.iter().chain(&["session"]) {
        assert!(copy.contains(word), "{word} missing from {copy:?}");
    }
    assert!(
        bounds.x0 >= 0.0 && bounds.x1 <= PANEL_WIDTH,
        "the headline stays inside the panel column: {bounds:?}"
    );
}

#[test]
fn the_headline_wraps_to_at_most_the_lines_the_wide_window_needs() {
    let _g = serial();
    let _ambient = setup();
    let (_, narrow) = headline_at(NARROW);
    let (_, wide) = headline_at(WIDE);
    assert!(
        wide.height() <= narrow.height() + 0.5,
        "{wide:?} vs {narrow:?}"
    );
    assert!(wide.x1 <= PANEL_WIDTH, "{wide:?}");
}
