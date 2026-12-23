//! The "New <backend> session" dialog: a name field, with a multiplexer choice when no group fixes
//! the backend. Dismissals close without calling back; Enter and Create go through [`submit`],
//! which refuses a blank name.

use frust::{
    Axis, ButtonStyle, CrossAxisAlignment, FlexView, Get, GetUntracked, NavigatorController,
    PopResult, RwSignal, Set, button, inflexible, text_input,
};
use frust_glyph::{glyph_dialog, segmented_control, show_glyph_dialog};

use crate::AppState;
use crate::features::sessions::domain::entities::SessionBackend;

const CANCEL_LABEL: &str = "Cancel";
const SUBMIT_LABEL: &str = "Create";
const SUBMIT_AND_ATTACH_LABEL: &str = "Create & attach";
const PICK_TITLE: &str = "New session";
const CONTENT_GAP: f64 = 12.0;

fn title(backend: SessionBackend) -> String {
    format!("New {} session", backend.label())
}

/// Where the dialog's backend comes from: fixed by the group or row it was opened from, or picked
/// in the dialog from the backends a server can create on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::features::sessions::presentation) enum BackendChoice {
    Fixed(SessionBackend),
    Pick(Vec<SessionBackend>),
}

impl BackendChoice {
    fn title(&self) -> String {
        match self {
            BackendChoice::Fixed(backend) => title(*backend),
            BackendChoice::Pick(_) => PICK_TITLE.to_string(),
        }
    }

    fn submit_label(&self) -> &'static str {
        match self {
            BackendChoice::Fixed(_) => SUBMIT_LABEL,
            BackendChoice::Pick(_) => SUBMIT_AND_ATTACH_LABEL,
        }
    }

    fn at(&self, index: usize) -> Option<SessionBackend> {
        match self {
            BackendChoice::Fixed(backend) => Some(*backend),
            BackendChoice::Pick(backends) => backends.get(index).copied(),
        }
    }
}

pub(in crate::features::sessions::presentation) fn open_new_session_dialog(
    overlays: &NavigatorController<AppState>,
    backend: SessionBackend,
    on_submit: impl Fn(&mut AppState, String, SessionBackend) + 'static,
) {
    open_new_session_dialog_for(overlays, BackendChoice::Fixed(backend), on_submit);
}

/// A `Pick` with no backend in it opens nothing.
pub(in crate::features::sessions::presentation) fn open_new_session_dialog_for(
    overlays: &NavigatorController<AppState>,
    choice: BackendChoice,
    on_submit: impl Fn(&mut AppState, String, SessionBackend) + 'static,
) {
    if choice.at(0).is_none() {
        return;
    }
    let name = RwSignal::new(String::new());
    let picked = RwSignal::new(0usize);
    let page_nav = overlays.clone();
    show_glyph_dialog(
        overlays,
        move || {
            let current = name.get();
            let can_submit = !current.trim().is_empty();
            let enter_nav = page_nav.clone();
            let submit_nav = page_nav.clone();
            let cancel_nav = page_nav.clone();
            let submit_current = current.clone();
            let (enter_choice, submit_choice) = (choice.clone(), choice.clone());
            let field = text_input(current, move |_state: &mut AppState, next: String| {
                name.set(next)
            })
            .on_submit(move |_state: &mut AppState, typed: String| {
                if let Some(backend) = enter_choice.at(picked.get_untracked()) {
                    submit(&enter_nav, &typed, backend);
                }
            });
            let mut content = vec![];
            if let BackendChoice::Pick(backends) = &choice {
                let labels = backends
                    .iter()
                    .map(|backend| backend.label().to_string())
                    .collect();
                content.push(inflexible(segmented_control::<AppState, _>(
                    labels,
                    picked.get(),
                    move |_state, index| picked.set(index),
                )));
            }
            content.push(inflexible(field));
            glyph_dialog()
                .title(choice.title())
                .content(
                    FlexView::new(Axis::Vertical, content)
                        .gap(CONTENT_GAP)
                        .cross_axis(CrossAxisAlignment::Stretch),
                )
                .action(
                    button(CANCEL_LABEL, move |_state: &mut AppState| cancel_nav.pop())
                        .style(ButtonStyle::Ghost)
                        .small(),
                )
                .action(
                    button(choice.submit_label(), move |_state: &mut AppState| {
                        if can_submit
                            && let Some(backend) = submit_choice.at(picked.get_untracked())
                        {
                            submit(&submit_nav, &submit_current, backend);
                        }
                    })
                    .style(if can_submit {
                        ButtonStyle::Primary
                    } else {
                        ButtonStyle::Ghost
                    })
                    .small(),
                )
        },
        move |state: &mut AppState, result: PopResult| {
            if let Some((typed, backend)) = result.take::<(String, SessionBackend)>() {
                on_submit(state, typed, backend);
            }
        },
    );
}

fn submit(nav: &NavigatorController<AppState>, typed: &str, backend: SessionBackend) {
    let name = typed.trim();
    if name.is_empty() {
        return;
    }
    nav.pop_with_result(PopResult::of((name.to_string(), backend)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_names_the_backend() {
        assert_eq!(title(SessionBackend::Tmux), "New tmux session");
        assert_eq!(title(SessionBackend::Rex), "New rex session");
    }

    #[test]
    fn a_pick_names_no_backend_and_attaches_after_creating() {
        let pick = BackendChoice::Pick(vec![SessionBackend::Zellij, SessionBackend::Tmux]);
        assert_eq!(pick.title(), "New session");
        assert_eq!(pick.submit_label(), "Create & attach");
        assert_eq!(pick.at(1), Some(SessionBackend::Tmux));
        assert_eq!(pick.at(2), None);
        let fixed = BackendChoice::Fixed(SessionBackend::Rex);
        assert_eq!(fixed.submit_label(), "Create");
        assert_eq!(fixed.at(5), Some(SessionBackend::Rex));
    }
}
