//! The needs-you views: functions of their arguments that hold no state and fetch nothing.

pub mod answer_row;
pub mod card;
pub mod pill;
pub mod rows;
pub mod sheet;

use std::sync::Arc;

use frust::authoring::text::FontWeight;
use frust::{Alignment, ButtonStyle, ConstrainedBox, View, button, semantics, text};

use crate::features::attention::domain::entities::{QuickReply, WaitingAgent, waiting_for};
use crate::features::attention::presentation::controller::AttentionController;
use crate::features::connect::domain::entities::epoch_millis;
use crate::ui::feedback;
use crate::ui::palette::{Palette, active_theme, inked};

const SECTION_TITLE: &str = "NEEDS YOU";
const SECTION_SIZE: f32 = 10.0;
const SECTION_TRACKING: f32 = 1.2;
const KEY_SIZE: f64 = 44.0;

fn section_title<S: 'static>() -> impl View<S> {
    weighted_section_title(FontWeight::MEDIUM)
}

fn weighted_section_title<S: 'static>(weight: FontWeight) -> impl View<S> {
    let theme = active_theme();
    let ink = Palette::from_theme(&theme).warning;
    text(SECTION_TITLE)
        .style(inked(&theme.type_scale.label_small, ink).with_size(SECTION_SIZE))
        .weight(weight)
        .letter_spacing(SECTION_TRACKING)
        .heading(2)
}

fn age_of(item: &WaitingAgent) -> Option<String> {
    let now_unix_s = epoch_millis().max(0).unsigned_abs() / 1_000;
    waiting_for(item.state_since_unix_s, now_unix_s)
}

/// Sends `reply` to the item's pane when tapped, then calls `on_sent`.
fn answer_key<S: 'static, F: Fn(&mut S, QuickReply) + 'static>(
    attention: &Arc<AttentionController>,
    item: &WaitingAgent,
    reply: QuickReply,
    on_sent: F,
) -> impl View<S> + use<S, F> {
    let (attention, item) = (Arc::clone(attention), item.clone());
    let key = button(reply.label, move |state: &mut S| {
        feedback::confirm();
        attention.reply(&item, reply);
        on_sent(state, reply);
    })
    .style(ButtonStyle::Secondary)
    .label_alignment(Alignment::CENTER);
    semantics(
        ConstrainedBox()
            .min_width(KEY_SIZE)
            .min_height(KEY_SIZE)
            .child(key),
    )
    .button()
    .label(reply.accessibility_label())
}
