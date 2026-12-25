//! The `/settings/app/theme` route: every theme on a dark or a light tab, grouped by family with
//! Muxr first. A free theme, or any with Pro, installs on tap and the page stays; a locked one
//! raises the paywall, and nothing is installed for it when a purchase lands.
use std::rc::Rc;
use std::sync::Arc;

use clean_signals_frust::{use_controller, use_failure_listener};
use frust::{
    AnyView, Axis, ButtonStyle, Component, CrossAxisAlignment, EdgeInsets, Either, FlexView, Get,
    NavigatorController, Padding, SizedBox, View, WindowMetrics, any, button, component, flexible,
    spawn_local, use_context,
};

use crate::AppState;
use crate::failure::AppFailure;
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::pro::presentation::UpgradeContext;
use crate::features::pro::presentation::controller::ProController;
use crate::features::pro::presentation::widgets::upgrade_sheet::show_upgrade_sheet_for;
use crate::features::settings::di::{expect_preferences_repository, expect_theme_selection};
use crate::responsive::{OnWorkbenchStage, Responsive};
use crate::routes::{Nav, THEME_CREDITS_ROUTE, app_nav};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::spacing;
use crate::ui::themes::{self, MUXR_DARK_ID, ThemeInfo, ThemeMode};
use crate::ui::toasts::app_toasts;

use super::app_pages::AppSettingsScreen;
use super::controller::AppSettingsController;
use super::widgets::{self, ROW_PAD_X, THEME_CREDITS_LABEL, ThemeRow};
use super::workbench_prefs::workbench_prefs;

/// The tablet page's swatch cards per line.
const GRID_COLUMNS: usize = 3;

/// A locked tap while the store has not answered: no paywall, the store is asked again.
pub const CHECKING_PRO_TOAST: &str = "Checking Muxr Pro. Tap the theme again in a moment.";

pub fn theme_page(overlays: NavigatorController<AppState>) -> impl View<AppState> {
    theme_page_at(overlays, None)
}

/// `brightness` is the route's query value, naming the tab that opens.
pub fn theme_page_at(
    overlays: NavigatorController<AppState>,
    brightness: Option<String>,
) -> impl View<AppState> {
    let brightness = match brightness.as_deref() {
        Some(widgets::DARK_TAB) => Some(ThemeMode::Dark),
        Some(widgets::LIGHT_TAB) => Some(ThemeMode::Light),
        _ => None,
    };
    component(ThemeRoute {
        overlays,
        brightness,
    })
}

/// The route shows the workbench's themes block, or the pushed page.
struct ThemeRoute {
    overlays: NavigatorController<AppState>,
    brightness: Option<ThemeMode>,
}

impl Component for ThemeRoute {
    type State = ();

    fn init(&self) {}

    fn build(&self, _state: &mut ()) -> impl View<()> {
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        if OnWorkbenchStage::of(use_context())
            || (responsive.is_tablet() && workbench_prefs().enabled)
        {
            Either::Left(component(AppSettingsScreen::at_themes(
                self.overlays.clone(),
                self.brightness,
            )))
        } else {
            Either::Right(component(ThemeScreen {
                overlays: self.overlays.clone(),
                brightness: self.brightness,
            }))
        }
    }
}

pub struct ThemeScreen {
    overlays: NavigatorController<AppState>,
    brightness: Option<ThemeMode>,
}

/// What a tap on a theme outside the free set does, as the last build read the entitlement.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Access {
    Unlocked,
    Locked,
    Deciding,
}

impl Access {
    pub(super) fn of(pro: &ProController) -> Access {
        if pro.can_use(ProFeature::Themes) {
            Access::Unlocked
        } else if pro.is_deciding(ProFeature::Themes) {
            Access::Deciding
        } else {
            Access::Locked
        }
    }
}

/// A free theme, or any with Pro, installs; a locked one raises the paywall, and while the
/// entitlement is undecided the store is asked again.
pub(super) fn pick_theme(
    overlays: &NavigatorController<AppState>,
    controller: &Arc<AppSettingsController>,
    pro: &Arc<ProController>,
    access: Access,
    id: &'static str,
) {
    match (themes::is_free(id), access) {
        (true, _) | (false, Access::Unlocked) => {
            let controller = Arc::clone(controller);
            spawn_local(async move { controller.set_theme(id.to_string()).await });
        }
        (false, Access::Locked) => show_upgrade_sheet_for(
            overlays,
            Arc::clone(pro),
            ProFeature::Themes,
            UpgradeContext {
                on_unlocked: Rc::new(|| {}),
                server_limit: None,
            },
        ),
        (false, Access::Deciding) => {
            let pro = Arc::clone(pro);
            spawn_local(async move { pro.resolve().await });
            app_toasts().show(CHECKING_PRO_TOAST);
        }
    }
}

pub struct ThemeState {
    overlays: NavigatorController<AppState>,
    controller: Arc<AppSettingsController>,
    pro: Arc<ProController>,
    catalogue: Vec<ThemeInfo>,
    /// Seeded from the route, else the installed theme, at mount, then moved only by the tabs, so
    /// the rebuild a theme install triggers keeps it.
    tab: ThemeMode,
    access: Access,
    nav: Nav,
}

impl Component for ThemeScreen {
    type State = ThemeState;

    fn init(&self) -> ThemeState {
        let controller = use_controller::<AppSettingsController, AppFailure>(|| {
            AppSettingsController::new(expect_preferences_repository(), expect_theme_selection())
        });
        use_failure_listener(controller.core().failures(), |failure: AppFailure| {
            app_toasts().raise(&failure);
        });
        let loading = Arc::clone(&controller);
        spawn_local(async move { loading.refresh().await });

        let pro = expect_pro_controller();
        let asking = Arc::clone(&pro);
        spawn_local(async move { asking.resolve().await });

        let catalogue = themes::all();
        let tab = self
            .brightness
            .unwrap_or_else(|| installed_info(&catalogue, &controller.effective_theme_id()).mode);
        ThemeState {
            overlays: self.overlays.clone(),
            controller,
            pro,
            catalogue,
            tab,
            access: Access::Deciding,
            nav: app_nav(),
        }
    }

    fn build(&self, state: &mut ThemeState) -> impl View<ThemeState> {
        // Tracked, with the entitlement below: a pick or a purchase rebuilds the rows.
        let _picked = state.controller.appearance.get();
        state.access = Access::of(&state.pro);
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let colors = Palette::from_theme(&active_theme());
        let current = installed_info(&state.catalogue, &state.controller.effective_theme_id()).id;

        let mut body = Vec::new(); // erasure: keep accumulator into Vec<AnyView>
        body.push(any(widgets::theme_tabs(
            state.tab,
            |state: &mut ThemeState, mode| state.tab = mode,
        )));
        for (family, members) in families(&state.catalogue, state.tab) {
            body.push(any(widgets::family_header(family, &colors)));
            let entries: Vec<ThemeRow> = members
                .into_iter()
                .map(|info| ThemeRow {
                    current: info.id == current,
                    locked: !themes::is_free(info.id) && state.access != Access::Unlocked,
                    info,
                })
                .collect();
            if responsive.is_tablet() {
                body.extend(card_lines(&entries, &colors));
                continue;
            }
            for row in &entries {
                let id = row.info.id;
                body.push(any(widgets::theme_row(
                    row,
                    &colors,
                    move |state: &mut ThemeState| state.pick(id),
                )));
            }
        }
        body.push(any(Padding(
            EdgeInsets::symmetric(ROW_PAD_X, spacing::BASE),
            button(THEME_CREDITS_LABEL, |state: &mut ThemeState| {
                state.nav.push(THEME_CREDITS_ROUTE)
            })
            .style(ButtonStyle::Ghost)
            .small(),
        )));
        widgets::page_tone(
            widgets::phone_scroller(body, responsive.wide_clamp),
            &colors,
        )
    }
}

fn card_lines(entries: &[ThemeRow], colors: &Palette) -> Vec<AnyView<ThemeState>> {
    entries
        .chunks(GRID_COLUMNS)
        .map(|chunk| {
            let mut cells: Vec<_> = chunk
                .iter()
                .map(|model| {
                    let id = model.info.id;
                    flexible(
                        1,
                        widgets::theme_card(model, colors, move |state: &mut ThemeState| {
                            state.pick(id)
                        }),
                    )
                })
                .collect();
            while cells.len() < GRID_COLUMNS {
                cells.push(flexible(1, SizedBox::<ThemeState>(None, Some(0.0))));
            }
            any(Padding(
                EdgeInsets::symmetric(ROW_PAD_X, spacing::XS),
                FlexView::new(Axis::Horizontal, cells)
                    .cross_axis(CrossAxisAlignment::Start)
                    .gap(spacing::BASE),
            ))
        })
        .collect()
}

impl ThemeState {
    fn pick(&mut self, id: &'static str) {
        pick_theme(&self.overlays, &self.controller, &self.pro, self.access, id);
    }
}

/// An id the catalogue does not hold installs as Muxr Dark, so it is marked as Muxr Dark.
pub(super) fn installed_info(catalogue: &[ThemeInfo], id: &str) -> ThemeInfo {
    let find = |wanted: &str| catalogue.iter().find(|info| info.id == wanted).copied();
    find(id)
        .or_else(|| find(MUXR_DARK_ID))
        .expect("the catalogue holds Muxr Dark")
}

/// Families in catalogue order, which puts Muxr first; each lists its themes of `mode`.
pub(super) fn families(
    catalogue: &[ThemeInfo],
    mode: ThemeMode,
) -> Vec<(&'static str, Vec<ThemeInfo>)> {
    let mut groups: Vec<(&'static str, Vec<ThemeInfo>)> = Vec::new();
    for info in catalogue.iter().filter(|info| info.mode == mode) {
        match groups.iter_mut().find(|(family, _)| *family == info.family) {
            Some((_, members)) => members.push(*info),
            None => groups.push((info.family, vec![*info])),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::themes::{MUXR_LIGHT_ID, all};

    fn ids(groups: &[(&str, Vec<ThemeInfo>)]) -> Vec<&'static str> {
        groups
            .iter()
            .flat_map(|(_, members)| members.iter().map(|info| info.id))
            .collect()
    }

    #[test]
    fn each_tab_opens_on_the_muxr_family_with_its_own_muxr_theme() {
        let catalogue = all();
        let dark = families(&catalogue, ThemeMode::Dark);
        let light = families(&catalogue, ThemeMode::Light);
        assert_eq!(dark[0].0, "Muxr");
        assert_eq!(dark[0].1[0].id, MUXR_DARK_ID);
        assert_eq!(light[0].0, "Muxr");
        assert_eq!(light[0].1[0].id, MUXR_LIGHT_ID);
    }

    #[test]
    fn the_two_tabs_split_the_catalogue_without_loss_or_overlap() {
        let catalogue = all();
        let mut shown = ids(&families(&catalogue, ThemeMode::Dark));
        shown.extend(ids(&families(&catalogue, ThemeMode::Light)));
        shown.sort_unstable();
        let mut every: Vec<&str> = catalogue.iter().map(|info| info.id).collect();
        every.sort_unstable();
        assert_eq!(shown, every);
    }

    #[test]
    fn a_family_is_one_group_per_tab_listed_where_it_first_appears() {
        let catalogue = all();
        let dark = families(&catalogue, ThemeMode::Dark);
        let names: Vec<&str> = dark.iter().map(|(family, _)| *family).collect();
        let mut first_seen: Vec<&str> = Vec::new();
        for info in catalogue.iter().filter(|info| info.mode == ThemeMode::Dark) {
            if !first_seen.contains(&info.family) {
                first_seen.push(info.family);
            }
        }
        assert_eq!(names, first_seen);
        for (family, members) in &dark {
            assert!(
                members.iter().all(|info| info.family == *family),
                "{family}"
            );
        }
    }

    #[test]
    fn an_unknown_id_is_marked_as_muxr_dark() {
        let catalogue = all();
        assert_eq!(installed_info(&catalogue, "no-such-theme").id, MUXR_DARK_ID);
        assert_eq!(
            installed_info(&catalogue, "gruvbox-light").mode,
            ThemeMode::Light
        );
    }
}
