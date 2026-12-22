//! `WatchPanes` behind the [`PaneStreamFeed`] port: one call per watch, no retry. Reading pauses
//! at the attach feed's high-water marks, and dropping the stream cancels the call.

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;
use tonic::{Code, Status};

use crate::connection::{CAP_PANE_STREAMS, ConnectionController};
use crate::features::terminal::data::feeds::grpc_feed::{
    INBOUND_HIGH_WATER, INBOUND_HIGH_WATER_FRAMES, INBOUND_LOW_WATER, INBOUND_LOW_WATER_FRAMES,
};
use crate::features::terminal::domain::pane_feed::{
    CellRect, CellSize, PaneEntry, PaneLayout, PaneStream, PaneStreamEnd, PaneStreamEvent,
    PaneStreamFeed, PaneWatch,
};
use crate::net::MuxrClient;
use crate::net::proto::{PaneMsg, PaneStreamFrame, WatchPanesReq, pane_stream_frame};
use crate::net::pump::{Stop, Winner, race};

/// `muxrd` words a refused `exclude_connection_id` with this; any other failed precondition is a
/// backend peer too old for pane streams.
const REATTACH_MARKER: &str = "reattach required";

pub struct GrpcPaneStreamFeed {
    connection: Arc<ConnectionController>,
}

impl GrpcPaneStreamFeed {
    pub fn new(connection: Arc<ConnectionController>) -> Self {
        Self { connection }
    }

    /// The stream and the call that fills it; no call when there is nothing to dial.
    fn open(
        &self,
        watch: PaneWatch,
    ) -> (
        GrpcPaneStream,
        Option<impl Future<Output = ()> + Send + use<>>,
    ) {
        let shared = Arc::new(Shared::default());
        let stream = GrpcPaneStream {
            shared: Arc::clone(&shared),
        };
        // Asked first: a server without the capability is never called.
        let client = if self.connection.supports(CAP_PANE_STREAMS) {
            self.connection.client().ok_or(PaneStreamEnd::Failed)
        } else {
            Err(PaneStreamEnd::NotAvailable)
        };
        match client {
            Ok(client) => (stream, Some(run(client, watch, shared))),
            Err(end) => {
                shared.push(PaneStreamEvent::Ended(end));
                (stream, None)
            }
        }
    }
}

impl PaneStreamFeed for GrpcPaneStreamFeed {
    /// Needs the background reactive runtime up, as the attach feed does.
    fn watch(&self, watch: PaneWatch) -> Box<dyn PaneStream> {
        let (stream, call) = self.open(watch);
        if let Some(call) = call {
            frust::spawn(call);
        }
        Box::new(stream)
    }
}

struct GrpcPaneStream {
    shared: Arc<Shared>,
}

impl PaneStream for GrpcPaneStream {
    fn drain(&mut self, sink: &mut dyn FnMut(PaneStreamEvent)) -> usize {
        let events = {
            let mut queue = self.shared.queue();
            queue.bytes = 0;
            std::mem::take(&mut queue.events)
        };
        let count = events.len();
        if count > 0 {
            self.shared.drained.notify_one();
        }
        events.into_iter().for_each(sink);
        count
    }
}

impl Drop for GrpcPaneStream {
    fn drop(&mut self) {
        self.shared.stop.stop();
    }
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    drained: Notify,
    stop: Stop,
}

#[derive(Default)]
struct Queue {
    events: VecDeque<PaneStreamEvent>,
    bytes: usize,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, event: PaneStreamEvent) {
        let mut queue = self.queue();
        if let PaneStreamEvent::Render { bytes, .. } = &event {
            queue.bytes += bytes.len();
        }
        queue.events.push_back(event);
    }

    fn saturated(&self) -> bool {
        let queue = self.queue();
        queue.bytes >= INBOUND_HIGH_WATER || queue.events.len() >= INBOUND_HIGH_WATER_FRAMES
    }

    fn has_room(&self) -> bool {
        let queue = self.queue();
        queue.bytes <= INBOUND_LOW_WATER && queue.events.len() <= INBOUND_LOW_WATER_FRAMES
    }

    async fn await_room(&self) {
        if !self.saturated() {
            return;
        }
        while !self.has_room() {
            self.drained.notified().await;
        }
    }
}

/// Returning drops the call or its response stream, which is what cancels it.
async fn run(client: MuxrClient, watch: PaneWatch, shared: Arc<Shared>) {
    if let Winner::Second(end) = race(shared.stop.stopped(), read(client, watch, &shared)).await {
        shared.push(PaneStreamEvent::Ended(end));
    }
}

async fn read(client: MuxrClient, watch: PaneWatch, shared: &Shared) -> PaneStreamEnd {
    // The excluded attach ending closes a following stream cleanly, as replacement does too.
    let follows_attach = watch.tab_id == 0 && !watch.exclude_connection_id.is_empty();
    let mut stream = match client.authed().watch_panes(request(watch)).await {
        Ok(response) => response.into_inner(),
        Err(status) => return end_of(&status),
    };
    let mut seeded = HashSet::new();
    loop {
        shared.await_room().await;
        match stream.message().await {
            Ok(Some(frame)) => {
                if let Some(event) = map_frame(frame, &mut seeded) {
                    shared.push(event);
                }
            }
            Ok(None) if follows_attach => return PaneStreamEnd::ReattachRequired,
            Ok(None) => return PaneStreamEnd::ClosedOk,
            Err(status) => return end_of(&status),
        }
    }
}

fn request(watch: PaneWatch) -> WatchPanesReq {
    WatchPanesReq {
        session: watch.session,
        tab_id: watch.tab_id,
        exclude_connection_id: watch.exclude_connection_id,
        max_panes: watch.max_panes,
        client_instance_id: watch.client_instance_id,
    }
}

fn end_of(status: &Status) -> PaneStreamEnd {
    match status.code() {
        Code::Unimplemented => PaneStreamEnd::NotAvailable,
        Code::FailedPrecondition if status.message().contains(REATTACH_MARKER) => {
            PaneStreamEnd::ReattachRequired
        }
        Code::FailedPrecondition => PaneStreamEnd::NotAvailable,
        Code::PermissionDenied => PaneStreamEnd::ReadOnlyTab,
        Code::NotFound => PaneStreamEnd::TabGone,
        Code::ResourceExhausted => PaneStreamEnd::Busy {
            limit: status.message().to_string(),
        },
        Code::Unauthenticated => PaneStreamEnd::Unauthenticated,
        code => {
            log::warn!("pane stream failed: {code:?}: {}", status.message());
            PaneStreamEnd::Failed
        }
    }
}

/// `seeded` holds the panes with a reset behind them: an increment for any other is dropped.
/// A frame this build does not know is skipped.
fn map_frame(frame: PaneStreamFrame, seeded: &mut HashSet<u32>) -> Option<PaneStreamEvent> {
    Some(match frame.kind? {
        pane_stream_frame::Kind::Layout(layout) => PaneStreamEvent::Layout(PaneLayout {
            tab_id: layout.tab_id,
            area: CellSize {
                cols: layout.area_cols,
                rows: layout.area_rows,
            },
            panes: layout.panes.into_iter().map(map_pane).collect(),
            focused: Some(layout.focused_pane_id).filter(|id| *id != 0),
            revision: layout.revision,
            unmirrored: layout.unmirrored_pane_ids,
        }),
        pane_stream_frame::Kind::Render(render) => {
            if render.reset {
                seeded.insert(render.pane_id);
            } else if !seeded.contains(&render.pane_id) {
                return None;
            }
            PaneStreamEvent::Render {
                pane_id: render.pane_id,
                bytes: render.data,
                reset: render.reset,
                revision: render.revision,
                seed: render.reset.then_some(CellSize {
                    cols: render.cols,
                    rows: render.rows,
                }),
            }
        }
        pane_stream_frame::Kind::Gone(gone) => {
            seeded.remove(&gone.pane_id);
            PaneStreamEvent::Gone {
                pane_id: gone.pane_id,
            }
        }
    })
}

fn map_pane(pane: PaneMsg) -> PaneEntry {
    PaneEntry {
        pane_id: pane.id,
        rect: CellRect {
            x: pane.x,
            y: pane.y,
            cols: pane.cols,
            rows: pane.rows,
        },
        title: pane.title,
        focused: pane.is_focused,
    }
}

#[cfg(test)]
mod tests {
    use zeroize::Zeroizing;

    use super::*;
    use crate::connection::{
        ConnectRun, ConnectTarget, ConnectionBackend, NetConnectionBackend, TrustMode,
    };
    use crate::net::proto::{PaneGone, PaneLayoutEvent, PaneRender};
    use crate::net::testing::{self, MuxrdFixture, PaneScript, wait_until};

    const SESSION: &str = "herdr:alpha";

    /// A connected feed whose server info lists `capabilities`, dialed without a frust runtime.
    async fn feed(fixture: &MuxrdFixture, capabilities: &[&str]) -> GrpcPaneStreamFeed {
        fixture.report_capabilities(capabilities);
        let backend = Arc::new(NetConnectionBackend::new());
        let target = ConnectTarget {
            host: "127.0.0.1".to_string(),
            port: fixture.port(),
            trust_mode: TrustMode::Pinned,
            label: "Fixture".to_string(),
            offer_credential: false,
            token: Zeroizing::new(testing::AUTH_TOKEN.to_string()),
            remember: false,
            fingerprint: Some(fixture.fingerprint_hex().to_string()),
        };
        let ConnectRun::Pending(work) = backend.begin_connect(target) else {
            panic!("a real dial is never decided before it runs");
        };
        let connected = work.await.expect("the fixture accepts its own pin + token");
        let controller = Arc::new(ConnectionController::with_backend(backend));
        controller.set_server_info_for_tests(connected);
        GrpcPaneStreamFeed::new(controller)
    }

    fn watch(tab_id: u64, exclude: &str) -> PaneWatch {
        PaneWatch {
            session: SESSION.to_string(),
            tab_id,
            exclude_connection_id: exclude.to_string(),
            max_panes: 4,
            client_instance_id: "view-1".to_string(),
        }
    }

    fn start(feed: &GrpcPaneStreamFeed, watch: PaneWatch) -> GrpcPaneStream {
        let (stream, call) = feed.open(watch);
        tokio::spawn(call.expect("a call"));
        stream
    }

    async fn events(stream: &mut GrpcPaneStream, count: usize) -> Vec<PaneStreamEvent> {
        let mut seen = Vec::new();
        wait_until("the events arrive", || {
            stream.drain(&mut |event| seen.push(event));
            seen.len() >= count
        })
        .await;
        seen
    }

    fn frame(kind: pane_stream_frame::Kind) -> PaneStreamFrame {
        PaneStreamFrame { kind: Some(kind) }
    }

    fn render(pane_id: u32, data: &[u8], reset: bool, size: (u32, u32)) -> PaneStreamFrame {
        frame(pane_stream_frame::Kind::Render(PaneRender {
            pane_id,
            data: data.to_vec(),
            reset,
            revision: 1,
            cols: size.0,
            rows: size.1,
        }))
    }

    fn mapped(pane_id: u32, bytes: &[u8], seed: Option<(u32, u32)>) -> PaneStreamEvent {
        PaneStreamEvent::Render {
            pane_id,
            bytes: bytes.to_vec(),
            reset: seed.is_some(),
            revision: 1,
            seed: seed.map(|(cols, rows)| CellSize { cols, rows }),
        }
    }

    async fn opened(script: &PaneScript) {
        wait_until("the server sees the watch", || {
            !script.requests().is_empty()
        })
        .await;
    }

    #[tokio::test]
    async fn each_frame_kind_maps_and_unseeded_increments_are_dropped() {
        let fixture = MuxrdFixture::start().await;
        let script = fixture.panes();
        let feed = feed(&fixture, &[CAP_PANE_STREAMS]).await;
        let layout = PaneLayoutEvent {
            tab_id: 7,
            area_cols: 120,
            area_rows: 40,
            panes: vec![PaneMsg {
                id: 3,
                title: "zsh".to_string(),
                is_focused: true,
                x: 1,
                y: 2,
                cols: 60,
                rows: 40,
                ..Default::default()
            }],
            focused_pane_id: 3,
            revision: 1,
            unmirrored_pane_ids: vec![9, 10],
        };
        let gone = frame(pane_stream_frame::Kind::Gone(PaneGone { pane_id: 3 }));
        for queued in [
            frame(pane_stream_frame::Kind::Layout(layout)),
            render(3, b"early", false, (0, 0)),
            render(3, b"seed", true, (58, 38)),
            render(3, b"more", false, (0, 0)),
            gone,
            render(3, b"stale", false, (0, 0)),
            frame(pane_stream_frame::Kind::Layout(PaneLayoutEvent::default())),
        ] {
            script.push(SESSION, queued);
        }

        let mut stream = start(&feed, watch(0, "fixture-conn-1"));
        let seen = events(&mut stream, 5).await;

        let PaneStreamEvent::Layout(first) = &seen[0] else {
            panic!("a layout first: {seen:?}");
        };
        assert_eq!((first.tab_id, first.revision), (7, 1));
        assert_eq!(
            first.area,
            CellSize {
                cols: 120,
                rows: 40
            }
        );
        assert_eq!(first.focused, Some(3));
        assert_eq!(first.unmirrored, [9, 10]);
        let rect = CellRect {
            x: 1,
            y: 2,
            cols: 60,
            rows: 40,
        };
        assert_eq!(
            first.panes,
            [PaneEntry {
                pane_id: 3,
                rect,
                title: "zsh".to_string(),
                focused: true,
            }]
        );
        assert_eq!(seen[1], mapped(3, b"seed", Some((58, 38))));
        assert_eq!(seen[2], mapped(3, b"more", None));
        assert_eq!(seen[3], PaneStreamEvent::Gone { pane_id: 3 });
        assert_eq!(seen[4], PaneStreamEvent::Layout(PaneLayout::default()));

        let sent = script.requests().remove(0);
        assert_eq!(sent, request(watch(0, "fixture-conn-1")));
    }

    #[tokio::test]
    async fn each_open_status_ends_the_stream_with_its_reason() {
        let fixture = MuxrdFixture::start().await;
        let script = fixture.panes();
        let feed = feed(&fixture, &[CAP_PANE_STREAMS]).await;
        let limit = "WatchPanes: at most 4 pane streams may be open";
        let cases = [
            (Status::unimplemented("zellij"), PaneStreamEnd::NotAvailable),
            (
                Status::failed_precondition("WatchPanes: herdr is too old"),
                PaneStreamEnd::NotAvailable,
            ),
            (
                Status::failed_precondition("no live attach (reattach required)"),
                PaneStreamEnd::ReattachRequired,
            ),
            (
                Status::permission_denied("tab 2"),
                PaneStreamEnd::ReadOnlyTab,
            ),
            (Status::not_found("no tab 2"), PaneStreamEnd::TabGone),
            (
                Status::resource_exhausted(limit),
                PaneStreamEnd::Busy {
                    limit: limit.to_string(),
                },
            ),
            (
                Status::unauthenticated("revoked"),
                PaneStreamEnd::Unauthenticated,
            ),
            (Status::internal("backend failed"), PaneStreamEnd::Failed),
            (Status::unavailable("gone"), PaneStreamEnd::Failed),
        ];
        for (status, end) in cases {
            script.refuse(SESSION, status);
            let mut stream = start(&feed, watch(0, ""));
            assert_eq!(events(&mut stream, 1).await, [PaneStreamEvent::Ended(end)]);
        }
    }

    #[tokio::test]
    async fn a_clean_end_asks_for_a_reattach_only_when_following_an_attach() {
        let fixture = MuxrdFixture::start().await;
        let script = fixture.panes();
        let feed = feed(&fixture, &[CAP_PANE_STREAMS]).await;
        let cases = [
            (watch(0, "fixture-conn-1"), PaneStreamEnd::ReattachRequired),
            (watch(7, "fixture-conn-1"), PaneStreamEnd::ClosedOk),
            (watch(0, ""), PaneStreamEnd::ClosedOk),
        ];
        for (nth, (watch, end)) in cases.into_iter().enumerate() {
            let mut stream = start(&feed, watch);
            wait_until("the server sees the watch", || {
                script.requests().len() == nth + 1
            })
            .await;
            script.end(SESSION);
            assert_eq!(events(&mut stream, 1).await, [PaneStreamEvent::Ended(end)]);
        }
    }

    #[tokio::test]
    async fn a_status_on_an_open_stream_ends_it_and_dropping_one_closes_it_server_side() {
        let fixture = MuxrdFixture::start().await;
        let script = fixture.panes();
        let feed = feed(&fixture, &[CAP_PANE_STREAMS]).await;

        let mut stream = start(&feed, watch(0, ""));
        opened(&script).await;
        script.fail(SESSION, Status::unauthenticated("revoked"));
        assert_eq!(
            events(&mut stream, 1).await,
            [PaneStreamEvent::Ended(PaneStreamEnd::Unauthenticated)]
        );

        script.end(SESSION);
        let stream = start(&feed, watch(0, ""));
        wait_until("the second watch is open", || {
            script.requests().len() == 2 && !script.client_gone(SESSION)
        })
        .await;
        drop(stream);
        wait_until("the server sees the cancel", || script.client_gone(SESSION)).await;
    }

    #[tokio::test]
    async fn a_server_without_the_capability_is_never_called() {
        let fixture = MuxrdFixture::start().await;
        let feed = feed(&fixture, &[]).await;

        let (mut stream, call) = feed.open(watch(0, ""));

        assert!(call.is_none());
        assert_eq!(
            events(&mut stream, 1).await,
            [PaneStreamEvent::Ended(PaneStreamEnd::NotAvailable)]
        );
        assert!(fixture.panes().requests().is_empty());
    }
}
