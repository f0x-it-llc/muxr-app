use frust::icons::{REFRESH, STAR_FILLED};
use frust::{
    Align, Alignment, AnyView, ButtonStyle, EdgeInsets, Either, Padding, WindowMetrics, any,
    button, divider, text, use_context,
};

use crate::features::pro::domain::entities::Entitlement;
use crate::features::settings::presentation::app_pages::{self, AppSettingsState};
use crate::responsive::Responsive;
use crate::ui::palette::{Palette, active_theme, inked};

use super::rows::{
    ROW_GAP, ROW_PAD_X, ROW_PAD_Y, RowAction, RowMark, ValueTone, button_row, settings_row,
    stretch_column,
};

pub const PRO_GROUP_LABEL: &str = "muxr pro";
pub const PLAN_LABEL: &str = "plan";
/// The tag on a theme this entitlement cannot install.
pub const PRO_TAG_LABEL: &str = "Pro";
const RESTORE_LABEL: &str = "Restore purchases";
const RESTORE_SUBTITLE: &str = "for a purchase made on another device";
const RESTORING_SUBTITLE: &str = "restoring\u{2026}";
const RESTORE_BUTTON_LABEL: &str = "restore";
const UPGRADE_COPY: &str = "Every theme, more servers and the server monitor. One-time purchase.";
const UPGRADE_LABEL: &str = "Upgrade";

const MARK_PLAN: RowMark = RowMark::Vector(STAR_FILLED);

const MARK_RESTORE: RowMark = RowMark::Vector(REFRESH);

pub(in super::super) fn pro_rows(
    entitlement: Entitlement,
    restoring: bool,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    let tone = match entitlement {
        Entitlement::Pro => ValueTone::Ok,
        Entitlement::Pending => ValueTone::Warn,
        Entitlement::Free => ValueTone::Plain,
    };
    let action = if entitlement.is_pro() {
        RowAction::Static
    } else {
        RowAction::UpgradeSheet
    };
    let mut rows = vec![settings_row(
        MARK_PLAN,
        PLAN_LABEL,
        entitlement.label(),
        tone,
        action,
        colors,
    )];
    if !entitlement.is_pro() {
        rows.push(upgrade_block(colors));
        rows.push(button_row(
            MARK_RESTORE,
            RESTORE_LABEL,
            if restoring {
                RESTORING_SUBTITLE
            } else {
                RESTORE_SUBTITLE
            },
            RESTORE_BUTTON_LABEL,
            app_pages::restore_purchases,
            colors,
        ));
    }
    rows
}

/// Full width on a phone; its own width in the wide detail.
fn upgrade_block(colors: &Palette) -> AnyView<AppSettingsState> {
    let theme = active_theme();
    let upgrade = button(UPGRADE_LABEL, |state: &mut AppSettingsState| {
        state.actions.open_upgrade_sheet()
    })
    .style(ButtonStyle::Primary);
    let upgrade = if Responsive::of(use_context::<WindowMetrics>()).is_tablet() {
        Either::Left(Align(Alignment::new(-1.0, 0.0), upgrade))
    } else {
        Either::Right(upgrade)
    };
    any(stretch_column((
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
            stretch_column((
                text(UPGRADE_COPY).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
                upgrade,
            ))
            .gap(ROW_GAP),
        ),
        divider(colors.rule),
    )))
}
