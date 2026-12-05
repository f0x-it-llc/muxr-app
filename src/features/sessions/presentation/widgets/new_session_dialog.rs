//! The "New <backend> session" dialog: a name field for the one backend it was opened for. Every
//! dismissal closes without calling back; Enter and Create both go through [`submit`], which
//! refuses a blank name.

use frust::{
    Axis, ButtonStyle, CrossAxisAlignment, FlexView, Get, NavigatorController, PopResult, RwSignal,
    Set, button, inflexible, text_input,
};
use frust_glyph::{glyph_dialog, show_glyph_dialog};

use crate::AppState;
use crate::features::sessions::domain::entities::SessionBackend;

const CANCEL_LABEL: &str = "Cancel";
const SUBMIT_LABEL: &str = "Create";

fn title(backend: SessionBackend) -> String {
    format!("New {} session", backend.label())
}

pub(in crate::features::sessions::presentation) fn open_new_session_dialog(
    overlays: &NavigatorController<AppState>,
    backend: SessionBackend,
    on_submit: impl Fn(&mut AppState, String, SessionBackend) + 'static,
) {
    let name = RwSignal::new(String::new());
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
            let field = text_input(current, move |_state: &mut AppState, next: String| {
                name.set(next)
            })
            .on_submit(move |_state: &mut AppState, typed: String| {
                submit(&enter_nav, &typed, backend)
            });
            glyph_dialog()
                .title(title(backend))
                .content(
                    FlexView::new(Axis::Vertical, vec![inflexible(field)])
                        .cross_axis(CrossAxisAlignment::Stretch),
                )
                .action(
                    button(CANCEL_LABEL, move |_state: &mut AppState| cancel_nav.pop())
                        .style(ButtonStyle::Ghost)
                        .small(),
                )
                .action(
                    button(SUBMIT_LABEL, move |_state: &mut AppState| {
                        if can_submit {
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
}
