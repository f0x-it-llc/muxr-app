//! The one-time card above the key rail that teaches the long press. It floats over the terminal,
//! and counts itself seen once it has stayed up for [`HINT_VISIBLE`].

use std::sync::Arc;
use std::time::Duration;

use frust::authoring::Color;
use frust::time::Timer;
use frust::{
    Component, CrossAxisAlignment, EdgeInsets, Padding, View, button, component, container, row,
    text,
};

use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::spacing;

use super::super::controller::TerminalController;
use super::util::sized;

const HINT_TEXT: &str = "Press and hold any pane for split, zoom and close.";
const GOT_IT: &str = "Got it";
const HINT_VISIBLE: Duration = Duration::from_secs(12);
const RADIUS: f64 = 14.0;
const TEXT_SIZE: f32 = 12.5;

pub(crate) fn long_press_hint<S: 'static>(controller: Arc<TerminalController>) -> impl View<S> {
    component(LongPressHint { controller })
}

struct LongPressHint {
    controller: Arc<TerminalController>,
}

impl Component for LongPressHint {
    /// Held so that leaving the screen, or losing the pane, cancels the count.
    type State = Timer;

    fn init(&self) -> Timer {
        let controller = Arc::clone(&self.controller);
        Timer::new(HINT_VISIBLE, move || {
            controller.mark_long_press_hint_seen();
        })
    }

    fn build(&self, _timer: &mut Timer) -> impl View<Timer> {
        let theme = active_theme();
        let colors = Palette::from_theme(&theme);
        let ink: Color = colors.fg;
        let controller = Arc::clone(&self.controller);
        let body = row()
            .flex(
                1,
                text(HINT_TEXT).style(sized(&theme.type_scale.body_medium, TEXT_SIZE, ink)),
            )
            .child(button(GOT_IT, move |_timer: &mut Timer| {
                controller.mark_long_press_hint_seen();
            }))
            .gap(spacing::BASE)
            .cross_axis(CrossAxisAlignment::Center);
        Padding(
            EdgeInsets::all(spacing::MD),
            container(Padding(EdgeInsets::all(spacing::MD), body))
                .fill(colors.raised)
                .border(colors.hairline_strong, HAIRLINE)
                .radius(RADIUS),
        )
    }
}
