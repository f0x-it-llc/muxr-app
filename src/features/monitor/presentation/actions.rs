//! The monitor's process actions: the sort choice, the process sheet, and the one confirmed signal
//! path the sheet and the dashboard's action bar share.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use frust::authoring::Rect;
use frust::{
    Component, Get, GetUntracked, NavigatorController, PopResult, RwSignal, Set, SizedBox, View,
    any, component, on_cleanup, spawn_local,
};
use frust_glyph::{
    GlyphSideSheetHandle, glyph_side_sheet, menu_item, show_glyph_menu, show_glyph_side_sheet,
};

use crate::AppState;
use crate::connection::{CAP_SIGNALS_EXTENDED, ConnectionController, host_of};
use crate::failure::AppFailure;
use crate::features::monitor::di::{
    close_docked_process, docked_process, expect_process_lists, track_process_sheet,
};
use crate::features::monitor::domain::entities::{ProcessRow, ProcessSignal, ProcessSort};
use crate::features::monitor::presentation::controllers::{
    MONITOR_UNAVAILABLE, ProcessesController,
};
use crate::ui::dialogs::confirm_dialog;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::toasts::app_toasts;

use super::widgets::{
    PANEL_LABEL, PanelTaps, ProcessPanel, ProcessSheet, SORTS, SheetTaps, confirm_body,
    confirm_title, process_panel, process_sheet, sent_toast, signal_label, sort_label,
};

/// No local time zone reaches the app, so a process's start clock reads in UTC.
pub const CLOCK_OFFSET_S: i64 = 0;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// A new column sorts its own way; the active one flips.
pub fn choose_sort(controller: &Arc<ProcessesController>, sort: ProcessSort) {
    let Some(query) = controller.query.try_get_untracked() else {
        return;
    };
    if query.sort == sort {
        controller.set_reverse(!query.reverse);
    } else {
        controller.set_order(sort, false);
    }
}

/// The phone list's sort keys as a Glyph menu under `anchor`; picking the active one flips it.
pub fn open_sort_menu(
    overlays: &NavigatorController<AppState>,
    controller: &Arc<ProcessesController>,
    anchor: Rect,
) {
    let Some(query) = controller.query.try_get_untracked() else {
        return;
    };
    let (active, reverse) = (query.sort, query.reverse);
    let sorting = Arc::clone(controller);
    show_glyph_menu(
        overlays,
        anchor,
        move || {
            SORTS
                .iter()
                .map(|sort| menu_item(sort_label(*sort, active, reverse)))
                .collect()
        },
        move |_app: &mut AppState, result: PopResult| {
            if let Some(sort) = result.take::<usize>().and_then(|i| SORTS.get(i).copied()) {
                choose_sort(&sorting, sort);
            }
        },
    );
}

/// Opens the process sheet and carries a confirmed signal, from the sheet or the dashboard's action
/// bar, back through the captured controller. `keeps_pick` leaves the selection after the sheet.
#[derive(Clone)]
pub struct SheetOpener {
    overlays: NavigatorController<AppState>,
    controller: Arc<ProcessesController>,
    connection: Arc<ConnectionController>,
    keeps_pick: bool,
}

impl SheetOpener {
    pub fn new(
        overlays: NavigatorController<AppState>,
        controller: Arc<ProcessesController>,
        connection: Arc<ConnectionController>,
        keeps_pick: bool,
    ) -> Self {
        Self {
            overlays,
            controller,
            connection,
            keeps_pick,
        }
    }

    pub fn open(&self, row: &ProcessRow) {
        self.controller.select(Some((row.pid, row.start_unix_s)));
        let (opener, opened) = (self.clone(), row.clone());
        let pick = (row.pid, row.start_unix_s);
        let list = Arc::clone(&self.controller);
        let epoch = self.connection.connection_epoch.get_untracked();
        show_scroll_sheet(&self.overlays, move |sheet| {
            track_process_sheet(pick, Arc::clone(&list), epoch, sheet.clone());
            component(ProcessSheetScreen {
                opener: opener.clone(),
                opened: opened.clone(),
                sheet: sheet.clone(),
            })
        });
    }

    pub fn toggle(&self, row: &ProcessRow) {
        let pick = (row.pid, row.start_unix_s);
        let chosen = self.controller.selected.try_get_untracked().flatten();
        self.controller
            .select((chosen != Some(pick)).then_some(pick));
    }

    /// The action bar's path: the same confirmation, latched on the bar's own pending flag.
    pub fn confirm_from_bar(
        &self,
        signal: ProcessSignal,
        row: &ProcessRow,
        pending: RwSignal<bool>,
    ) {
        let sent = Sent {
            pending,
            epoch: self.connection.connection_epoch.get_untracked(),
            sheet: None,
            reports_refusal: false,
        };
        self.confirm(signal, row, sent);
    }

    fn still_open(&self, pick: (u32, i64), epoch: u64) -> bool {
        self.controller.selected.try_get_untracked() == Some(Some(pick))
            && self.connection.connection_epoch.try_get_untracked() == Some(epoch)
    }

    fn confirm(&self, signal: ProcessSignal, opened: &ProcessRow, sent: Sent) {
        if sent.busy() || self.controller.signalling.get_untracked() {
            return;
        }
        let (host, version) = self
            .connection
            .server_info
            .get_untracked()
            .map(|info| (host_of(&info.endpoint).to_string(), info.server_version))
            .unwrap_or_default();
        let (pick, name) = ((opened.pid, opened.start_unix_s), opened.name.clone());
        let opener = self.clone();
        confirm_dialog(
            &self.overlays,
            confirm_title(signal, &name),
            confirm_body(signal, opened.pid, &host, &version),
            signal_label(signal),
            move |_app: &mut AppState| opener.send(signal, pick, name.clone(), sent.clone()),
        );
    }

    /// Only the server the sheet was opened on, and only once at a time.
    fn send(&self, signal: ProcessSignal, pick: (u32, i64), name: String, sent: Sent) {
        if sent.busy() {
            return;
        }
        if !self.still_open(pick, sent.epoch) {
            if sent.reports_refusal {
                app_toasts().raise(&AppFailure::Internal(MONITOR_UNAVAILABLE.to_string()));
            }
            return;
        }
        let _ = sent.pending.try_set(true);
        let (controller, toasts) = (Arc::clone(&self.controller), app_toasts());
        spawn_local(async move {
            let result = controller.signal(pick.0, pick.1, signal).await;
            let _ = sent.pending.try_set(false);
            match result {
                Ok(()) => {
                    toasts.show(sent_toast(signal, &name));
                    if let Some(sheet) = &sent.sheet {
                        sheet.close();
                    }
                }
                Err(failure) => toasts.raise(&failure),
            }
        });
    }
}

/// A sender's single-flight latch, the connection it belongs to, and the sheet it closes, if any.
#[derive(Clone)]
struct Sent {
    pending: RwSignal<bool>,
    epoch: u64,
    sheet: Option<SheetHandle>,
    /// The docked inspector says so when the pick or the server is gone by the confirmation.
    reports_refusal: bool,
}

impl Sent {
    fn busy(&self) -> bool {
        self.pending.try_get_untracked().unwrap_or(true)
    }
}

struct ProcessSheetScreen {
    opener: SheetOpener,
    opened: ProcessRow,
    sheet: SheetHandle,
}

struct ProcessSheetState {
    epoch: u64,
    pending: RwSignal<bool>,
    others: RwSignal<bool>,
}

impl ProcessSheetScreen {
    fn pick(&self) -> (u32, i64) {
        (self.opened.pid, self.opened.start_unix_s)
    }
}

impl Component for ProcessSheetScreen {
    type State = ProcessSheetState;

    /// Closing releases the pin, unless another sheet has taken it since or the opener keeps it.
    fn init(&self) -> ProcessSheetState {
        let (controller, pick) = (Arc::clone(&self.opener.controller), self.pick());
        let keeps = self.opener.keeps_pick;
        let lists = expect_process_lists();
        let docked = lists.docked;
        let inspected = Arc::ptr_eq(&controller, &lists.shared);
        on_cleanup(move || {
            // Only the inspector's own list hands its pin over to it.
            let handed_over = inspected && docked.try_get_untracked().flatten() == Some(pick.0);
            if !keeps && !handed_over && controller.selected.try_get_untracked() == Some(Some(pick))
            {
                controller.select(None);
            }
        });
        ProcessSheetState {
            epoch: self.opener.connection.connection_epoch.get_untracked(),
            pending: RwSignal::new(false),
            others: RwSignal::new(false),
        }
    }

    fn build(&self, state: &mut ProcessSheetState) -> impl View<ProcessSheetState> {
        let colors = Palette::from_theme(&active_theme());
        let (controller, connection) = (&self.opener.controller, &self.opener.connection);
        let snapshot = controller.snapshot.try_get().flatten();
        let pick = self.pick();
        let current_server = controller.selected.try_get() == Some(Some(pick))
            && connection.connection_epoch.get() == state.epoch;
        let listed = snapshot
            .as_ref()
            .filter(|_| current_server)
            .and_then(|s| s.rows.iter().find(|r| (r.pid, r.start_unix_s) == pick));
        let carried = controller.carried(pick).filter(|_| current_server);
        let listed = listed.or(carried.as_ref());
        let row = listed.unwrap_or(&self.opened);
        let parent = row.parent_pid.and_then(|ppid| {
            snapshot
                .as_ref()
                .filter(|_| current_server)?
                .rows
                .iter()
                .find(|r| r.pid == ppid)
                .map(|r| r.name.as_str())
        });
        let sent = Sent {
            pending: state.pending,
            epoch: state.epoch,
            sheet: Some(self.sheet.clone()),
            reports_refusal: false,
        };
        let (opener, opened) = (self.opener.clone(), self.opened.clone());
        let others = state.others;
        let extended = connection
            .server_info
            .get()
            .is_some_and(|info| info.supports(CAP_SIGNALS_EXTENDED));
        process_sheet(
            &ProcessSheet {
                row,
                parent,
                exited: listed.is_none(),
                utc_offset_s: CLOCK_OFFSET_S,
                cpu: &controller.selected_cpu,
                read_only: connection.is_read_only.get(),
                extended,
                busy: controller.signalling.try_get().unwrap_or(true) || state.pending.get(),
                others: state.others.get(),
            },
            &SheetTaps {
                on_signal: Rc::new(move |signal| opener.confirm(signal, &opened, sent.clone())),
                on_others: Rc::new(move || {
                    let _ = others.try_set(true);
                }),
            },
            &colors,
        )
    }
}

/// The docked process inspector: reads the docked pid and the shared list itself, so the dock and
/// the Collapsed band's side sheet host one body. `header` is false inside a sheet, which has its own.
pub struct ProcessPanelScreen {
    pub opener: SheetOpener,
    pub header: bool,
}

pub struct ProcessPanelState {
    pending: RwSignal<bool>,
    others: RwSignal<bool>,
}

impl Component for ProcessPanelScreen {
    type State = ProcessPanelState;

    fn init(&self) -> ProcessPanelState {
        ProcessPanelState {
            pending: RwSignal::new(false),
            others: RwSignal::new(false),
        }
    }

    fn build(&self, state: &mut ProcessPanelState) -> impl View<ProcessPanelState> {
        let Some(pid) = docked_process() else {
            return any(SizedBox::<ProcessPanelState>(Some(0.0), Some(0.0)));
        };
        let colors = Palette::from_theme(&active_theme());
        let (controller, connection) = (&self.opener.controller, &self.opener.connection);
        let snapshot = controller.snapshot.try_get().flatten();
        let pick = controller.selected.try_get().flatten();
        let rows = snapshot.as_ref().map(|s| s.rows.as_slice()).unwrap_or(&[]);
        let carried = pick
            .filter(|pick| pick.0 == pid)
            .and_then(|pick| controller.carried(pick));
        let listed = rows
            .iter()
            .find(|row| Some((row.pid, row.start_unix_s)) == pick)
            .or(carried.as_ref())
            .or_else(|| rows.iter().find(|row| row.pid == pid));
        let gone = ProcessRow {
            pid,
            name: format!("pid {pid}"),
            ..ProcessRow::default()
        };
        let row = listed.unwrap_or(&gone);
        let parent = row.parent_pid.and_then(|ppid| {
            rows.iter()
                .find(|candidate| candidate.pid == ppid)
                .map(|candidate| candidate.name.as_str())
        });
        let info = connection.server_info.get();
        let sent = Sent {
            pending: state.pending,
            epoch: connection.connection_epoch.get_untracked(),
            sheet: None,
            reports_refusal: true,
        };
        let (opener, target, others) = (self.opener.clone(), row.clone(), state.others);
        let signal_sent = sent.clone();
        any(process_panel(
            &ProcessPanel {
                row,
                parent,
                exited: listed.is_none(),
                utc_offset_s: CLOCK_OFFSET_S,
                read_only: connection.is_read_only.get(),
                extended: info
                    .as_ref()
                    .is_some_and(|info| info.supports(CAP_SIGNALS_EXTENDED)),
                busy: controller.signalling.try_get().unwrap_or(true) || state.pending.get(),
                others: state.others.get(),
                header: self.header,
            },
            &PanelTaps {
                on_close: Rc::new(|| {
                    close_docked_process();
                }),
                on_signal: Rc::new(move |signal| {
                    opener.confirm(signal, &target, signal_sent.clone());
                }),
                on_others: Rc::new(move || {
                    let _ = others.try_set(true);
                }),
            },
            &colors,
        ))
    }
}

/// The Collapsed band's form of the docked inspector: a trailing side sheet opened while a pid is
/// docked, closed when it is not, and undocking the pid when the user dismisses it.
#[derive(Clone, Default)]
pub struct PanelSheet {
    open: Rc<RefCell<Option<GlyphSideSheetHandle>>>,
    generation: Rc<Cell<u64>>,
}

impl PanelSheet {
    /// Runs as a task: a push must not happen inside a build.
    pub fn sync(
        &self,
        overlays: &NavigatorController<AppState>,
        opener: &SheetOpener,
        wanted: bool,
    ) {
        let (this, overlays, opener) = (self.clone(), overlays.clone(), opener.clone());
        spawn_local(async move { this.apply(&overlays, &opener, wanted) });
    }

    fn apply(&self, overlays: &NavigatorController<AppState>, opener: &SheetOpener, wanted: bool) {
        let shown = self.open.borrow().is_some();
        if wanted && !shown {
            if !overlays.is_mounted() {
                return;
            }
            let generation = self.generation.get() + 1;
            self.generation.set(generation);
            let (opener, closed, slot) = (
                opener.clone(),
                Rc::clone(&self.generation),
                Rc::clone(&self.open),
            );
            let handle = show_glyph_side_sheet(
                overlays,
                move || {
                    glyph_side_sheet(
                        PANEL_LABEL,
                        component(ProcessPanelScreen {
                            opener: opener.clone(),
                            header: false,
                        }),
                    )
                },
                move |_state: &mut AppState, _result| {
                    if closed.get() == generation {
                        slot.borrow_mut().take();
                        close_docked_process();
                    }
                },
            );
            *self.open.borrow_mut() = Some(handle);
        } else if !wanted && shown {
            // Bumped first: the exit's result belongs to a sheet the app has already let go of.
            self.generation.set(self.generation.get() + 1);
            if let Some(handle) = self.open.borrow_mut().take() {
                handle.close();
            }
        }
    }

    /// Closes a sheet left open once the stage is gone, as a task.
    pub fn release_if_open(&self) {
        if self.open.borrow().is_some() {
            let this = self.clone();
            spawn_local(async move { this.release() });
        }
    }

    /// Lets the sheet go with its page.
    pub fn release(&self) {
        self.generation.set(self.generation.get() + 1);
        if let Some(handle) = self.open.borrow_mut().take() {
            handle.close();
        }
    }
}

/// Held by the mount that may open the sheet: the sheet goes when the mount does.
#[derive(Default)]
pub struct PanelSheetGuard(pub PanelSheet);

impl Drop for PanelSheetGuard {
    fn drop(&mut self) {
        self.0.release();
    }
}
