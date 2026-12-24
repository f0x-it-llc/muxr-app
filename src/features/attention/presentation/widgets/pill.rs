use frust::authoring::text::FontWeight;
use frust::{
    CrossAxisAlignment, EdgeInsets, GestureDetector, Padding, SizedBox, View, container, row,
    semantics, text,
};

use crate::agents::AgentStatus;
use crate::features::attention::domain::entities::need_you_label;
use crate::ui::agent_marks::status_dot;
use crate::ui::paint::{HAIRLINE, RADIUS_FULL};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

const HEIGHT: f64 = 32.0;
/// Above and below the pill, for a 44pt touch target.
const TOUCH_PAD: f64 = 6.0;
const LABEL_SIZE: f32 = 12.0;
const FILL_ALPHA: f32 = 0.10;
const BORDER_ALPHA: f32 = 0.45;

/// How many agents wait, spelled out when `wide`; `None` when none do.
pub fn needs_you_pill<S: 'static>(
    count: usize,
    wide: bool,
    on_tap: impl Fn(&mut S) + 'static,
) -> Option<impl View<S>> {
    if count == 0 {
        return None;
    }
    let theme = active_theme();
    let tone = Palette::from_theme(&theme).warning;
    let label = match (wide, count) {
        (false, _) => count.to_string(),
        (true, 1) => "1 needs you".to_string(),
        (true, _) => format!("{count} need you"),
    };
    let face = row()
        .child(status_dot(AgentStatus::Blocked))
        .child(
            text(label).style(
                inked(&theme.type_scale.label_small, tone)
                    .with_size(LABEL_SIZE)
                    .with_weight(FontWeight::BOLD),
            ),
        )
        .gap(spacing::XS)
        .cross_axis(CrossAxisAlignment::Center);
    let pill = container(
        SizedBox::<S>(None, Some(HEIGHT))
            .child(Padding(EdgeInsets::symmetric(spacing::BASE, 0.0), face)),
    )
    .fill(tone.with_alpha(FILL_ALPHA))
    .border(tone.with_alpha(BORDER_ALPHA), HAIRLINE)
    .radius(RADIUS_FULL);
    let target = GestureDetector(Padding(EdgeInsets::symmetric(0.0, TOUCH_PAD), pill));
    Some(
        semantics(target.on_tap(on_tap))
            .button()
            .label(need_you_label(count)),
    )
}
