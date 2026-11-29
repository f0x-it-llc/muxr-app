//! The monitor's process actions: the sort choice, the process sheet, and the one confirmed signal
//! path the sheet and the dashboard's action bar share.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use frust::{
    Component, Get, GetUntracked, NavigatorController, RwSignal, Set, View, component, on_cleanup,
    spawn_local,
};

use crate::AppState;
use crate::connection::{ConnectionController, host_of};
use crate::features::monitor::domain::entities::{ProcessRow, ProcessSignal, ProcessSort};
use crate::features::monitor::presentation::controllers::ProcessesController;
use crate::ui::dialogs::confirm_dialog;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::{SheetHandle, show_sheet};
use crate::ui::toasts::app_toasts;

use super::widgets::{
    ProcessSheet, SheetTaps, confirm_body, confirm_title, process_sheet, sent_toast, signal_label,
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
        show_sheet(&self.overlays, move |sheet| {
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
        if !self.still_open(pick, sent.epoch) || sent.busy() {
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
        on_cleanup(move || {
            if !keeps && controller.selected.try_get_untracked() == Some(Some(pick)) {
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
        };
        let (opener, opened) = (self.opener.clone(), self.opened.clone());
        let others = state.others;
        process_sheet(
            &ProcessSheet {
                row,
                parent,
                exited: listed.is_none(),
                now_ms: now_ms(),
                utc_offset_s: CLOCK_OFFSET_S,
                cpu: &controller.selected_cpu,
                read_only: connection.is_read_only.get(),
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
