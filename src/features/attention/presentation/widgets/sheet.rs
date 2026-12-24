use frust::icons::CHEVRON_RIGHT;
use frust::{CrossAxisAlignment, SizedBox, View, column, icon, row, semantics, text};

use super::card::{CardActions, needs_you_card};
use super::section_title;
use crate::agents::AgentStatus;
use crate::features::attention::domain::entities::WaitingAgent;
use crate::ui::agent_marks::status_dot;
use crate::ui::list_row::list_row;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

const HINT: &str = "keys go straight to the pane";
const HINT_SIZE: f32 = 11.0;
const WORKING_HEIGHT: f64 = 48.0;
const CHEVRON_SIZE: f64 = 12.0;

/// The body of a sheet or a popover, without a gutter or a scroller of its own. Its keys send only
/// for `items` that this build took from the controller's `waiting`; see [`needs_you_card`].
pub fn needs_you_body<S: 'static, F: Fn(&mut S) + 'static>(
    items: &[WaitingAgent],
    working_count: u32,
    actions: &CardActions<S>,
    on_show_all: F,
) -> impl View<S> + use<S, F> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let hint = text(HINT)
        .style(inked(&theme.type_scale.label_small, colors.fg_dim).with_size(HINT_SIZE))
        .max_lines(1);
    let header = row()
        .child(section_title())
        .flex(1, SizedBox::<S>(None, None))
        .child(hint)
        .cross_axis(CrossAxisAlignment::Center);
    let cards: Vec<_> = items
        .iter()
        .map(|item| needs_you_card(item, actions))
        .collect();
    let working = (working_count > 0).then(|| {
        let title = format!("{working_count} working");
        semantics(
            list_row(title.clone())
                .leading(status_dot(AgentStatus::Working))
                .trailing(
                    icon(CHEVRON_RIGHT)
                        .size(CHEVRON_SIZE)
                        .color(colors.fg_muted),
                )
                .title_ink(colors.fg_muted)
                .height(WORKING_HEIGHT)
                .on_press(on_show_all),
        )
        .button()
        .label(format!("{title}, show all agents"))
    });
    column()
        .child(header)
        .children(cards)
        .children(working)
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch)
}
