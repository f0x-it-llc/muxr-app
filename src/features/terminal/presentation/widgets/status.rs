//! The phone bar's title, and the name of the panes and tabs control.

use frust::authoring::text::TextOverflow;
use frust::{
    ConstrainedBox, CrossAxisAlignment, Either, SizedBox, View, WindowMetrics, container, row,
    semantics, text,
};

use crate::features::terminal::domain::entities::TabEntry;
use crate::ui::paint::RADIUS_FULL;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::spacing;
use crate::ui::topbar::{split_title_button, split_title_room};

use super::util::sized;

pub(crate) const PANES_LABEL: &str = "Panes & tabs";

const BELL_DOT: f64 = 7.0;
const BELL_NAME_MAX: f64 = 72.0;
/// The session's share of the title's room when a tab is named beside it.
const SESSION_SHARE: f64 = 0.55;
const UNNAMED_SESSION: &str = "terminal";

/// What the phone bar names: the session, its current tab and another tab that rang.
pub(crate) struct PhoneTitle {
    pub(crate) session: String,
    pub(crate) tab: Option<String>,
    pub(crate) bell: Option<String>,
}

impl PhoneTitle {
    pub(crate) fn new(session: Option<String>, tabs: &[TabEntry], active: &str) -> Self {
        Self {
            session: session.unwrap_or_else(|| UNNAMED_SESSION.to_string()),
            tab: tabs
                .iter()
                .find(|tab| tab.key == active)
                .map(|tab| tab.label.clone()),
            bell: tabs
                .iter()
                .find(|tab| tab.key != active && tab.has_bell)
                .map(|tab| tab.label.clone()),
        }
    }

    fn label(&self) -> String {
        match &self.tab {
            Some(tab) => format!("{}, tab {tab}. Tabs, panes and actions", self.session),
            None => format!("{}. Tabs, panes and actions", self.session),
        }
    }
}

/// The pressable title and, after it, the bell another tab rang.
pub(crate) fn phone_title_row<State: 'static, F: Fn(&mut State) + 'static>(
    title: &PhoneTitle,
    metrics: Option<WindowMetrics>,
    trailing: f64,
    on_press: F,
) -> impl View<State> + use<State, F> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let bell_room = match title.bell {
        Some(_) => spacing::SM + BELL_DOT + spacing::XS + BELL_NAME_MAX,
        None => 0.0,
    };
    let room = (split_title_room(metrics) - bell_room - trailing).max(0.0);
    let (session_room, tab_room) = match title.tab {
        Some(_) => (room * SESSION_SHARE, room * (1.0 - SESSION_SHARE)),
        None => (room, 0.0),
    };
    let button = split_title_button(
        (title.session.clone(), session_room),
        title.tab.clone().map(|tab| (tab, tab_room)),
        title.label(),
        on_press,
    );
    let bell = match &title.bell {
        Some(name) => {
            let dot = container(SizedBox::<State>(Some(BELL_DOT), Some(BELL_DOT)))
                .fill(colors.fg)
                .radius(RADIUS_FULL);
            let word = ConstrainedBox().max_width(BELL_NAME_MAX).child(
                text(name.clone())
                    .style(sized(
                        &theme.type_scale.label_medium,
                        theme.type_scale.label_medium.size,
                        colors.fg_muted,
                    ))
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            );
            let face = row()
                .gap(spacing::XS)
                .child(dot)
                .child(word)
                .cross_axis(CrossAxisAlignment::Center);
            Either::Left(
                semantics(face)
                    .merged(true)
                    .label(format!("Bell in tab {name}")),
            )
        }
        None => Either::Right(SizedBox::<State>(None, None)),
    };
    row()
        .child(button)
        .child(bell)
        .cross_axis(CrossAxisAlignment::Center)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panes_control_names_what_it_opens() {
        assert_eq!(PANES_LABEL, "Panes & tabs");
        assert!(
            PANES_LABEL
                .chars()
                .all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '&'),
            "{PANES_LABEL:?} is a name, not a mark"
        );
    }
}
