//! Read-only mirrors of one tab's panes beside the attach, pulled like
//! [`TerminalFeed`](super::feed::TerminalFeed) and never retried here.

/// What one view asks to mirror.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneWatch {
    pub session: String,
    /// 0 follows the excluded attach, or the active tab when none is excluded.
    pub tab_id: u64,
    /// The caller's own attach connection id, whose pane is not mirrored; empty excludes none.
    pub exclude_connection_id: String,
    pub max_panes: u32,
    /// Stable per view, so a reopen replaces the earlier stream instead of adding one.
    pub client_instance_id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellSize {
    pub cols: u32,
    pub rows: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellRect {
    pub x: u32,
    pub y: u32,
    pub cols: u32,
    pub rows: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneEntry {
    pub pane_id: u32,
    pub rect: CellRect,
    pub title: String,
    pub focused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneLayout {
    pub tab_id: u64,
    pub area: CellSize,
    pub panes: Vec<PaneEntry>,
    pub focused: Option<u32>,
    pub revision: u64,
    pub unmirrored: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneStreamEnd {
    NotAvailable,
    ReattachRequired,
    ClosedOk,
    ReadOnlyTab,
    TabGone,
    Busy { limit: String },
    Unauthenticated,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneStreamEvent {
    Layout(PaneLayout),
    Render {
        pane_id: u32,
        bytes: Vec<u8>,
        reset: bool,
        revision: u64,
        seed: Option<CellSize>,
    },
    Gone {
        pane_id: u32,
    },
    Ended(PaneStreamEnd),
}

/// Dropping it closes the stream; drop the old one before opening its replacement.
pub trait PaneStream: Send {
    /// Hands over what is queued, in arrival order, without blocking; returns the event count.
    fn drain(&mut self, sink: &mut dyn FnMut(PaneStreamEvent)) -> usize;
}

pub trait PaneStreamFeed {
    fn watch(&self, watch: PaneWatch) -> Box<dyn PaneStream>;
}
