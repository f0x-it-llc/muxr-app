//! The pane stream port through its test seam. The wire mapping is tested beside the gRPC feed,
//! where the in-process server is reachable.

use frust::Owner;
use muxr::features::terminal::di;
use muxr::features::terminal::domain::pane_feed::{
    PaneStream, PaneStreamEnd, PaneStreamEvent, PaneWatch,
};

fn drain(stream: &mut dyn PaneStream) -> Vec<PaneStreamEvent> {
    let mut seen = Vec::new();
    let count = stream.drain(&mut |event| seen.push(event));
    assert_eq!(count, seen.len());
    seen
}

#[test]
fn the_test_seam_provides_a_scriptable_feed() {
    di::use_mock_terminal_for_tests();
    let owner = Owner::new();
    owner.set();
    di::provide();
    let feed = di::expect_pane_stream_feed();
    let script = di::mock_pane_stream_feed_for_tests();
    let watch = PaneWatch {
        session: "herdr:alpha".to_string(),
        client_instance_id: "view-1".to_string(),
        ..PaneWatch::default()
    };

    let mut stream = feed.watch(watch.clone());
    assert_eq!(script.watches(), std::slice::from_ref(&watch));
    assert_eq!(script.open_streams(), 1);

    script.push(PaneStreamEvent::Gone { pane_id: 4 });
    script.push(PaneStreamEvent::Ended(PaneStreamEnd::TabGone));
    script.push(PaneStreamEvent::Gone { pane_id: 5 });
    assert_eq!(
        drain(stream.as_mut()),
        [
            PaneStreamEvent::Gone { pane_id: 4 },
            PaneStreamEvent::Ended(PaneStreamEnd::TabGone),
        ],
        "arrival order, and nothing after the end"
    );
    assert!(drain(stream.as_mut()).is_empty());

    let second = feed.watch(watch);
    assert_eq!(script.open_streams(), 1);
    drop(second);
    assert_eq!(script.open_streams(), 0, "a drop closes the stream");
}
