//! The newer muxrd release, told where the server's version is: a bottom sheet on a phone, a Glyph
//! dialog on a tablet. The app holds no update command, so it links the documentation.

use frust::authoring::text::TextStyle;
use frust::{
    ButtonStyle, CrossAxisAlignment, NavigatorController, PopResult, View, button, column, text,
};
use frust_glyph::{glyph_dialog, show_glyph_dialog};

use crate::AppState;
use crate::routes::open_docs;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::show_sheet;
use crate::ui::spacing;

pub const HOW_TO_UPDATE_LABEL: &str = "How to update";
pub const CLOSE_LABEL: &str = "Close";

#[derive(Clone)]
pub(in super::super) struct UpdateFacts {
    pub host: String,
    pub current: String,
    pub latest: String,
}

impl UpdateFacts {
    fn title(&self) -> String {
        format!("muxrd {} is available", self.latest)
    }

    fn body(&self) -> String {
        format!(
            "{} runs {}. Updating happens on the server, not from this device.",
            self.host, self.current
        )
    }
}

fn line(content: String, style: TextStyle) -> impl View<AppState> {
    text(content).style(style)
}

pub(in super::super) fn show_update_sheet(
    overlays: &NavigatorController<AppState>,
    tablet: bool,
    facts: UpdateFacts,
) {
    if tablet {
        let nav = overlays.clone();
        show_glyph_dialog(
            overlays,
            move || {
                let close = nav.clone();
                glyph_dialog()
                    .title(facts.title())
                    .body(facts.body())
                    .action(
                        button(CLOSE_LABEL, move |_: &mut AppState| close.pop())
                            .style(ButtonStyle::Ghost)
                            .small(),
                    )
                    .action(button(HOW_TO_UPDATE_LABEL, |_: &mut AppState| open_docs()).small())
            },
            |_: &mut AppState, _: PopResult| {},
        );
        return;
    }
    show_sheet(overlays, move |sheet| {
        let theme = active_theme();
        let colors = Palette::from_theme(&theme);
        let sheet = sheet.clone();
        column::<AppState>()
            .cross_axis(CrossAxisAlignment::Stretch)
            .gap(spacing::BASE)
            .child(line(
                facts.title(),
                inked(&theme.type_scale.title_small_emphasized, colors.fg),
            ))
            .child(line(
                facts.body(),
                inked(&theme.type_scale.body_medium, colors.fg_muted),
            ))
            .child(button(HOW_TO_UPDATE_LABEL, |_: &mut AppState| open_docs()))
            .child(
                button(CLOSE_LABEL, move |_: &mut AppState| {
                    sheet.close();
                })
                .style(ButtonStyle::Ghost),
            )
    });
}
