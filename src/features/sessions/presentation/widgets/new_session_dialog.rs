//! Creating a session: the tablet's dialog, whose backend the caller may fix, and the phone's sheet.
//! Both take a name and a multiplexer choice. Dismissals close without calling back; a blank name
//! is refused.

use std::rc::Rc;

use frust::authoring::Role;
use frust::motion::animated_opacity;
use frust::{
    Axis, ButtonStyle, Component, CrossAxisAlignment, FlexView, Get, GetUntracked,
    NavigatorController, PopResult, RwSignal, Set, SizedBox, View, button, column, component,
    inflexible, row, semantics, text, text_input, wrap,
};
use frust_glyph::{glyph_dialog, radio, section_header, segmented_control, show_glyph_dialog};

use crate::AppState;
use crate::features::sessions::domain::entities::{Session, SessionBackend};
use crate::features::sessions::domain::{can_create, served_backends};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;

use super::{sheet_title, shell_responsive};

const CANCEL_LABEL: &str = "Cancel";
const SUBMIT_LABEL: &str = "Create";
const SUBMIT_AND_ATTACH_LABEL: &str = "Create & attach";
const PICK_TITLE: &str = "New session";
const CONTENT_GAP: f64 = 12.0;
const NAME_LABEL: &str = "NAME";
const RUNS_IN_LABEL: &str = "RUNS IN";
/// A radio is shorter than a finger.
const CHOICE_HEIGHT: f64 = 44.0;
const DISABLED_OPACITY: f64 = 0.38;

fn title(backend: SessionBackend) -> String {
    format!("New {} session", backend.label())
}

/// Where the dialog's backend comes from: fixed by the caller, or picked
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

/// The backends of `available` that keep one session and already run it.
pub(in crate::features::sessions::presentation) fn taken_backends(
    sessions: &[Session],
    available: &[SessionBackend],
) -> Vec<SessionBackend> {
    served_backends(sessions, available)
        .into_iter()
        .filter(|&backend| !can_create(backend))
        .filter(|&backend| {
            sessions
                .iter()
                .any(|s| s.backend == backend && s.status.is_live())
        })
        .collect()
}

type OnCreate = Rc<dyn Fn(String, SessionBackend)>;

/// The phone's sheet: `backends` to choose from, the first one picked, and the `taken` ones shown
/// beside them. No backend to create in opens nothing.
pub(in crate::features::sessions::presentation) fn open_new_session_sheet(
    overlays: &NavigatorController<AppState>,
    backends: Vec<SessionBackend>,
    taken: Vec<SessionBackend>,
    on_create: impl Fn(String, SessionBackend) + 'static,
) {
    if backends.is_empty() {
        return;
    }
    let on_create: OnCreate = Rc::new(on_create);
    show_scroll_sheet(overlays, move |sheet| {
        component(NewSessionSheet {
            sheet: sheet.clone(),
            backends: backends.clone(),
            taken: taken.clone(),
            on_create: Rc::clone(&on_create),
        })
    });
}

struct NewSessionSheet {
    sheet: SheetHandle,
    backends: Vec<SessionBackend>,
    taken: Vec<SessionBackend>,
    on_create: OnCreate,
}

#[derive(Default)]
struct NewSessionState {
    name: String,
    picked: usize,
}

impl Component for NewSessionSheet {
    type State = NewSessionState;

    fn init(&self) -> NewSessionState {
        NewSessionState::default()
    }

    fn build(&self, state: &mut NewSessionState) -> impl View<NewSessionState> {
        // The other window class creates in its own dialog.
        if shell_responsive().is_tablet() {
            self.sheet.close();
        }
        let can_submit = !state.name.trim().is_empty();
        let field = text_input(
            state.name.clone(),
            |state: &mut NewSessionState, next: String| state.name = next,
        )
        .on_submit({
            let submit = self.submit();
            move |state: &mut NewSessionState, typed: String| {
                state.name = typed;
                submit(state);
            }
        });
        let sheet = self.sheet.clone();
        let cancel = button(CANCEL_LABEL, move |_: &mut NewSessionState| {
            sheet.close();
        })
        .style(ButtonStyle::Secondary);
        let create = button(SUBMIT_AND_ATTACH_LABEL, self.submit()).disabled(!can_submit);
        column()
            .child(sheet_title(PICK_TITLE, None))
            .child(labelled(NAME_LABEL, field))
            .children((self.backends.len() > 1).then(|| self.runs_in(state.picked)))
            .child(row().flex(1, cancel).flex(1, create).gap(spacing::SM))
            .gap(CONTENT_GAP)
            .cross_axis(CrossAxisAlignment::Stretch)
    }
}

impl NewSessionSheet {
    fn submit(&self) -> impl Fn(&mut NewSessionState) + 'static + use<> {
        let (sheet, backends) = (self.sheet.clone(), self.backends.clone());
        let on_create = Rc::clone(&self.on_create);
        move |state: &mut NewSessionState| {
            let name = state.name.trim().to_string();
            let Some(backend) = backends.get(state.picked).copied() else {
                return;
            };
            if name.is_empty() {
                return;
            }
            let on_create = Rc::clone(&on_create);
            sheet.close_then(move || on_create(name, backend));
        }
    }

    fn runs_in(&self, picked: usize) -> impl View<NewSessionState> + use<> {
        let theme = active_theme();
        let colors = Palette::from_theme(&theme);
        let open = self.backends.iter().enumerate().map(|(index, backend)| {
            let choice = radio(index == picked, move |state: &mut NewSessionState| {
                state.picked = index
            });
            SizedBox::<NewSessionState>(None, Some(CHOICE_HEIGHT))
                .child(choice.label(backend.label()))
        });
        let mut choices = wrap::<NewSessionState>().spacing(spacing::XXL);
        for choice in open {
            choices = choices.child(choice);
        }
        for backend in &self.taken {
            choices = choices.child(taken_choice(*backend));
        }
        let notes: Vec<_> = self
            .taken
            .iter()
            .map(|backend| {
                text(taken_note(*backend))
                    .style(inked(&theme.type_scale.label_small, colors.fg_dim))
            })
            .collect();
        labelled(
            RUNS_IN_LABEL,
            column()
                .child(choices)
                .children(notes)
                .gap(spacing::TIGHT)
                .cross_axis(CrossAxisAlignment::Stretch),
        )
    }
}

fn labelled<V: View<NewSessionState>>(
    label: &'static str,
    content: V,
) -> impl View<NewSessionState> + use<V> {
    column()
        .child(section_header::<NewSessionState>(label).padding_x(0.0))
        .child(content)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// Glyph's radio has no disabled state: this one is dimmed, ignores its tap and says so.
fn taken_choice(backend: SessionBackend) -> impl View<NewSessionState> {
    let choice = SizedBox::<NewSessionState>(None, Some(CHOICE_HEIGHT))
        .child(radio(false, |_: &mut NewSessionState| {}).label(backend.label()));
    semantics(animated_opacity(DISABLED_OPACITY, choice))
        .merged(true)
        .role(Role::RadioButton)
        .label(backend.label())
        .hint(taken_note(backend))
        .disabled(true)
}

fn taken_note(backend: SessionBackend) -> String {
    format!(
        "{} keeps a single session, and it is already running.",
        backend.label()
    )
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
