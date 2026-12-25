//! The screen that replaces the form while a connect is in flight: the host and one row per step.

use std::rc::Rc;

use frust::authoring::Role;
use frust::authoring::text::FontWeight;
use frust::{
    Align, Alignment, AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, Padding, SizedBox,
    Stack, Theme, View, any, button, colored_box, column, flexible, icon, icons, inflexible,
    safe_area, scroll_view, semantics, text,
};
use frust_glyph::dots_loader;

use super::super::controller::Connecting;
use super::keyring_dock::mono;
use super::layout::CONNECT_CLAMP_WIDTH;
use super::{centered_row, h_gap, v_gap};
use crate::connection::ConnectStep;
use crate::ui::backdrop::page_backdrop;
use crate::ui::palette::Palette;
use crate::ui::spacing;

pub const CANCEL_LABEL: &str = "Cancel";

const HEADLINE_TEXT: f32 = 20.0;
const STEP_TEXT: f32 = 14.0;
const ROW_HEIGHT: f64 = 36.0;
/// As wide as the loader, so every label starts on one line.
const MARK_WIDTH: f64 = 36.0;
const CHECK_SIZE: f64 = 16.0;
const DOT: f64 = 6.0;
const CANCEL_HEIGHT: f64 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Progress {
    Done,
    Active,
    Pending,
}

impl Progress {
    fn spoken(self) -> &'static str {
        match self {
            Progress::Done => "done",
            Progress::Active => "in progress",
            Progress::Pending => "waiting",
        }
    }
}

fn rank(step: ConnectStep) -> u8 {
    match step {
        ConnectStep::Reaching => 0,
        ConnectStep::Verifying => 1,
        ConnectStep::SigningIn => 2,
        ConnectStep::Loading => 3,
    }
}

fn label(step: ConnectStep) -> &'static str {
    match step {
        ConnectStep::Reaching => "Reached the server",
        ConnectStep::Verifying => "Certificate verified",
        ConnectStep::SigningIn => "Signing in",
        ConnectStep::Loading => "Loading sessions",
    }
}

/// `current` is `None` once every step is behind.
fn progress(step: ConnectStep, current: Option<ConnectStep>) -> Progress {
    match current.map(|current| rank(step).cmp(&rank(current))) {
        None | Some(std::cmp::Ordering::Less) => Progress::Done,
        Some(std::cmp::Ordering::Equal) => Progress::Active,
        Some(std::cmp::Ordering::Greater) => Progress::Pending,
    }
}

fn steps(verifies: bool) -> impl Iterator<Item = ConnectStep> {
    [
        ConnectStep::Reaching,
        ConnectStep::Verifying,
        ConnectStep::SigningIn,
        ConnectStep::Loading,
    ]
    .into_iter()
    .filter(move |step| verifies || *step != ConnectStep::Verifying)
}

pub fn connecting_screen<S: 'static>(
    theme: &Theme,
    view: &Connecting,
    clamped: bool,
    on_cancel: Rc<dyn Fn()>,
) -> impl View<S> + use<S> {
    let colors = Palette::from_theme(theme);
    let headline = mono(theme, HEADLINE_TEXT, colors.fg).with_weight(FontWeight::BOLD);
    let mut lines: Vec<AnyView<S>> = vec![
        any(text(format!("Connecting to {}", view.host)).style(headline)),
        any(v_gap::<S>(spacing::LG)),
    ];
    for step in steps(view.verifies) {
        lines.push(any(step_row(
            theme,
            &colors,
            step,
            progress(step, view.step),
        )));
    }
    let body = Padding(
        EdgeInsets::symmetric(spacing::SHEET, spacing::HERO),
        column()
            .children(lines)
            .cross_axis(CrossAxisAlignment::Stretch),
    );
    let width = if clamped {
        CONNECT_CLAMP_WIDTH
    } else {
        f64::INFINITY
    };
    let body = SizedBox::<S>(Some(width), None).child(body);
    let cancel = view.cancellable.then(|| {
        Align(
            Alignment::CENTER,
            SizedBox::<S>(None, Some(CANCEL_HEIGHT)).child(
                button(CANCEL_LABEL, move |_state: &mut S| on_cancel())
                    .style(ButtonStyle::Ghost)
                    .label_alignment(Alignment::CENTER),
            ),
        )
    });
    let screen = column()
        .flex(
            1,
            Align(Alignment::CENTER, scroll_view(body).shrink_wrap(true)),
        )
        .child(column().children((cancel, v_gap::<S>(spacing::XL))))
        .cross_axis(CrossAxisAlignment::Stretch);
    Stack(vec![any(page_backdrop::<S>()), any(safe_area(screen))])
}

fn step_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    step: ConnectStep,
    progress: Progress,
) -> impl View<S> + use<S> {
    let (mark, ink) = match progress {
        Progress::Done => (
            any(icon(icons::CHECK).size(CHECK_SIZE).color(colors.success)),
            colors.fg_muted,
        ),
        Progress::Active => (any(dots_loader()), colors.fg),
        Progress::Pending => (
            any(colored_box::<S>()
                .size(DOT, DOT)
                .radius(DOT / 2.0)
                .fill(colors.fg_faintest)),
            colors.fg_dim,
        ),
    };
    let mark =
        SizedBox::<S>(Some(MARK_WIDTH), Some(ROW_HEIGHT)).child(Align(Alignment::CENTER, mark));
    let row = centered_row::<S>(vec![
        inflexible(mark),
        inflexible(h_gap::<S>(spacing::MD)),
        flexible(1, text(label(step)).style(mono(theme, STEP_TEXT, ink))),
    ]);
    let spoken = format!("{}: {}", label(step), progress.spoken());
    semantics(row).role(Role::ListItem).label(spoken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_is_done_behind_the_current_one_and_waiting_ahead_of_it() {
        let current = Some(ConnectStep::SigningIn);
        let rows: Vec<Progress> = steps(true).map(|step| progress(step, current)).collect();
        assert!(
            rows == [
                Progress::Done,
                Progress::Done,
                Progress::Active,
                Progress::Pending
            ]
        );
        assert!(steps(true).all(|step| progress(step, None) == Progress::Done));
    }

    #[test]
    fn no_verification_has_no_certificate_step() {
        assert!(steps(false).all(|step| step != ConnectStep::Verifying));
        assert_eq!(steps(false).count(), 3);
    }
}
