use std::rc::Rc;
use std::sync::Arc;

use frust::{CrossAxisAlignment, EdgeInsets, Padding, View, row, text};

use super::answer_key;
use crate::features::attention::domain::entities::{QuickReply, WaitingAgent};
use crate::features::attention::presentation::controller::AttentionController;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

const LABEL: &str = "answer";
const LABEL_SIZE: f32 = 11.0;

/// The keys that answer `item`, for a place above a key bar; `None` when it takes none. A tap sends
/// the reply itself and then calls `on_reply`. It is refused unless the build that made `item`
/// passed the current list through the controller's `waiting`.
pub fn answer_row<S: 'static, F: Fn(&mut S, QuickReply) + 'static>(
    attention: &Arc<AttentionController>,
    item: &WaitingAgent,
    on_reply: F,
) -> Option<impl View<S> + use<S, F>> {
    let answers = item.answers();
    if answers.is_empty() {
        return None;
    }
    let theme = active_theme();
    let tone = Palette::from_theme(&theme).warning;
    let on_reply = Rc::new(on_reply);
    let keys: Vec<_> = answers
        .into_iter()
        .map(|reply| {
            let on_reply = Rc::clone(&on_reply);
            answer_key(attention, item, reply, move |state: &mut S, reply| {
                on_reply(state, reply)
            })
        })
        .collect();
    let label = text(LABEL).style(inked(&theme.type_scale.label_small, tone).with_size(LABEL_SIZE));
    Some(Padding(
        EdgeInsets::symmetric(spacing::BASE, spacing::TIGHT),
        row()
            .child(label)
            .children(keys)
            .gap(spacing::SM)
            .cross_axis(CrossAxisAlignment::Center),
    ))
}
