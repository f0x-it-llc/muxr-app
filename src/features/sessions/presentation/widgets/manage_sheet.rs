//! What a phone home row's long-press offers: the session's actions, or bringing a saved one back.
//! It re-reads the session on every build, so it follows the poll and closes once the session is gone.

use frust::authoring::Color;
use frust::{
    ButtonStyle, Component, CrossAxisAlignment, EdgeInsets, Either, GetUntracked, Padding,
    SizedBox, View, button, column, component, text,
};

use crate::connection::{CAP_ATTACH_VIEW_ONLY, ConnectionController};
use crate::features::sessions::domain::entities::{Session, ThirdMetric};
use crate::ui::feedback;
use crate::ui::list_row::{ListRowView, list_row};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;

use super::super::pages::Actions;
use super::home_list::session_sub_line;
use super::info_sheet::{mutable, session_now};
use super::{sheet_title, shell_responsive};

const ROW_HEIGHT: f64 = 52.0;
const TITLE_SIZE: f32 = 15.0;

const ATTACH: &str = "Attach";
const VIEW_ONLY: &str = "Attach view only";
const INFO: &str = "Session info";
const RENAME: &str = "Rename";
const KILL: &str = "Kill session";
const RESTORE: &str = "Restore and attach";

/// What the credential and the server allow on a session, read once when a sheet opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::features::sessions::presentation) struct Access {
    pub read_only: bool,
    /// A read-only credential attaches as a watcher anyway, so it gets no choice.
    pub view_only: bool,
}

impl Access {
    pub fn of(connection: &ConnectionController) -> Self {
        let info = connection.server_info.get_untracked();
        let read_only = connection.is_read_only.get_untracked()
            || info.as_ref().is_some_and(|info| info.is_read_only);
        Self {
            read_only,
            view_only: !read_only && info.is_some_and(|info| info.supports(CAP_ATTACH_VIEW_ONLY)),
        }
    }
}

pub(in crate::features::sessions::presentation) fn open_manage_sheet(
    actions: &Actions,
    id: &str,
    access: Access,
) {
    let (actions, id) = (actions.clone(), id.to_string());
    show_scroll_sheet(&actions.overlays.clone(), move |sheet| {
        component(ManageSheet {
            actions: actions.clone(),
            sheet: sheet.clone(),
            id: id.clone(),
            access,
        })
    });
}

struct ManageSheet {
    actions: Actions,
    sheet: SheetHandle,
    id: String,
    access: Access,
}

impl Component for ManageSheet {
    /// The session last seen, kept on screen while the sheet leaves after it vanished.
    type State = Option<Session>;

    fn init(&self) -> Option<Session> {
        session_now(&self.actions, &self.id)
    }

    fn build(&self, last: &mut Option<Session>) -> impl View<Option<Session>> {
        let now = session_now(&self.actions, &self.id);
        // The other window class manages a session on its own surfaces.
        if now.is_none() || shell_responsive().is_tablet() {
            self.sheet.close();
        }
        if now.is_some() {
            *last = now;
        }
        match last {
            Some(session) => Either::Left(self.body(session)),
            None => Either::Right(SizedBox::<Option<Session>>(None, None)),
        }
    }
}

impl ManageSheet {
    fn body(&self, session: &Session) -> impl View<Option<Session>> + use<> {
        let title = sheet_title(session.name.clone(), Some(session_sub_line(session)));
        let title = Padding(
            EdgeInsets {
                left: spacing::MD,
                top: 0.0,
                right: spacing::MD,
                bottom: spacing::SM,
            },
            title,
        );
        let offer = if session.status.is_live() {
            Either::Left(self.rows(session))
        } else {
            Either::Right(self.restore(session))
        };
        column()
            .child(title)
            .child(offer)
            .cross_axis(CrossAxisAlignment::Stretch)
    }

    fn rows(&self, session: &Session) -> impl View<Option<Session>> + use<> {
        let danger = Palette::from_theme(&active_theme()).error;
        let access = self.access;
        let mutable = mutable(session, access.read_only);
        let info = move |actions: &Actions, id: &str| actions.open_phone_info_sheet(id, access);
        column()
            .child(self.row(ATTACH, None, Actions::attach))
            .children(
                access
                    .view_only
                    .then(|| self.row(VIEW_ONLY, None, Actions::attach_view_only)),
            )
            .child(self.row(INFO, None, info))
            .children(mutable.then(|| self.row(RENAME, None, Actions::open_rename_dialog)))
            .children(mutable.then(|| self.row(KILL, Some(danger), Actions::open_kill_dialog)))
            .cross_axis(CrossAxisAlignment::Stretch)
    }

    fn row<F: Fn(&Actions, &str) + Copy + 'static>(
        &self,
        label: &'static str,
        ink: Option<Color>,
        then: F,
    ) -> ListRowView<Option<Session>> {
        let row = list_row(label)
            .height(ROW_HEIGHT)
            .title_size(TITLE_SIZE)
            .on_press(self.closing(then));
        match ink {
            Some(ink) => row.title_ink(ink),
            None => row,
        }
    }

    fn restore(&self, session: &Session) -> impl View<Option<Session>> + use<> {
        let theme = active_theme();
        let colors = Palette::from_theme(&theme);
        let line =
            text(saved_line(session)).style(inked(&theme.type_scale.body_small, colors.fg_muted));
        let mutable = mutable(session, self.access.read_only);
        column()
            .child(Padding(
                EdgeInsets::symmetric(spacing::MD, spacing::SM),
                line,
            ))
            .child(button(RESTORE, self.closing(Actions::attach)).style(ButtonStyle::Primary))
            .children(
                mutable.then(|| self.row(KILL, Some(colors.error), Actions::open_kill_dialog)),
            )
            .gap(spacing::SM)
            .cross_axis(CrossAxisAlignment::Stretch)
    }

    /// Closes the sheet and acts after its exit.
    fn closing<F: Fn(&Actions, &str) + Copy + 'static>(
        &self,
        then: F,
    ) -> impl Fn(&mut Option<Session>) + 'static + use<F> {
        let (actions, sheet, id) = (self.actions.clone(), self.sheet.clone(), self.id.clone());
        move |_: &mut Option<Session>| {
            let (actions, id) = (actions.clone(), id.clone());
            if sheet.close_then(move || then(&actions, &id)) {
                feedback::tick();
            }
        }
    }
}

fn saved_line(session: &Session) -> String {
    match session.layout.third {
        ThirdMetric::TabsSaved(tabs) => saved_tabs_line(tabs),
        ThirdMetric::Clients(_) | ThirdMetric::Spaces(_) => saved_tabs_line(session.layout.tabs),
    }
}

/// A server that does not say how many tabs were saved reports none.
fn saved_tabs_line(tabs: u32) -> String {
    match tabs {
        0 => "Not running. Attaching brings it back.".to_string(),
        1 => "Not running. Attaching brings it back with its 1 saved tab.".to_string(),
        n => format!("Not running. Attaching brings it back with its {n} saved tabs."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_line_counts_the_tabs_a_server_reports() {
        assert_eq!(saved_tabs_line(0), "Not running. Attaching brings it back.");
        assert_eq!(
            saved_tabs_line(1),
            "Not running. Attaching brings it back with its 1 saved tab."
        );
        assert_eq!(
            saved_tabs_line(3),
            "Not running. Attaching brings it back with its 3 saved tabs."
        );
    }
}
