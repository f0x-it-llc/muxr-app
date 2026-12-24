//! The phone home's needs-you sheet: the waiting agents, answered in place. The views are
//! attention's.

use std::sync::Arc;

use frust::{Component, Either, Get, SizedBox, View, component};

use crate::connection::{ConnectionController, host_of};
use crate::features::attention::di::{AttentionController, CardActions, needs_you_body};
use crate::features::sessions::di::ShellSessions;
use crate::ui::feedback;
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};

use super::super::pages::Actions;
use super::shell_responsive;

/// Opens the sheet with the agent `tapped` leading it, so it is in view however long the list is.
pub(in crate::features::sessions::presentation) fn open_needs_you_sheet(
    actions: &Actions,
    attention: &Arc<AttentionController>,
    connection: &Arc<ConnectionController>,
    tapped: &str,
) {
    let (actions, attention) = (actions.clone(), Arc::clone(attention));
    let (connection, tapped) = (Arc::clone(connection), tapped.to_string());
    show_scroll_sheet(&actions.overlays.clone(), move |sheet| {
        component(NeedsYouSheet {
            actions: actions.clone(),
            attention: Arc::clone(&attention),
            connection: Arc::clone(&connection),
            sheet: sheet.clone(),
            tapped: tapped.clone(),
        })
    });
}

struct NeedsYouSheet {
    actions: Actions,
    attention: Arc<AttentionController>,
    connection: Arc<ConnectionController>,
    sheet: SheetHandle,
    tapped: String,
}

impl Component for NeedsYouSheet {
    type State = ();

    fn init(&self) {}

    fn build(&self, _state: &mut ()) -> impl View<()> {
        let gone = || Either::Right(SizedBox::<()>(None, None));
        if shell_responsive().is_tablet() || self.actions.page_left() {
            self.sheet.close();
            return gone();
        }
        let sessions = ShellSessions {
            controller: Arc::clone(&self.actions.controller),
            connection: Arc::clone(&self.connection),
        };
        self.attention.refresh(&sessions.controller);
        let mut items = self.attention.waiting(&sessions);
        if items.is_empty() {
            self.sheet.close();
            return gone();
        }
        items.sort_by_key(|item| item.key != self.tapped);
        for item in &items {
            self.attention.load_preview(item);
        }
        let server = self
            .connection
            .server_info
            .get()
            .map(|info| host_of(&info.endpoint).to_string())
            .unwrap_or_default();
        let (actions, sheet) = (self.actions.clone(), self.sheet.clone());
        let cards = CardActions::new(&self.attention, server, move |_: &mut (), agent| {
            let (actions, agent) = (actions.clone(), agent.clone());
            if sheet.close_then(move || {
                if !actions.page_left() {
                    actions.attach_waiting(&agent);
                }
            }) {
                feedback::tick();
            }
        });
        let (actions, sheet) = (self.actions.clone(), self.sheet.clone());
        Either::Left(needs_you_body(
            &items,
            self.attention.working_count(&sessions),
            &cards,
            move |_: &mut ()| {
                let actions = actions.clone();
                if sheet.close_then(move || {
                    if !actions.page_left() {
                        actions.open_all_agents();
                    }
                }) {
                    feedback::tick();
                }
            },
        ))
    }
}
