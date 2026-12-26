//! The `/settings/app` route: device-wide settings that open with or without a server. Like
//! `pages`, its gestures take `&mut AppSettingsState` and the sheets it pushes see
//! `&mut AppState`, so [`AppActions`] and [`ServerActions`] are clonable bundles serving both.
use std::rc::Rc;
use std::sync::Arc;

use clean_signals_frust::{use_controller, use_failure_listener};
use frust::icons::PANE_MARK;
use frust::{
    AnyView, Component, Either, Get, GetUntracked, NavigatorController, Set, View, WindowMetrics,
    any, component, spawn_local, use_context,
};

use super::workbench_prefs::{WorkbenchPrefsHandle, workbench_prefs, workbench_prefs_handle};
use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller};
use crate::failure::AppFailure;
use crate::features::connect::di::{
    expect_credential_service, expect_keyring, expect_saved_servers,
};
use crate::features::connect::domain::entities::SavedServer;
use crate::features::connect::presentation::open_getting_started;
use crate::features::pro::di::{expect_pro_controller, is_develop_build};
use crate::features::pro::domain::entities::{Entitlement, ServerLimitVerdict};
use crate::features::pro::presentation::controller::{ProController, RestoreOutcome};
use crate::features::pro::presentation::{
    NOTHING_TO_RESTORE_TOAST, PENDING_TOAST, UNAVAILABLE_COPY, UpgradeContext, show_upgrade_sheet,
};
use crate::features::settings::di::{
    expect_auth_tokens_repository, expect_preferences_repository, expect_theme_selection,
};
use crate::features::settings::domain::entities::{
    AppearancePrefs, CursorStyle, PollPrefs, WorkbenchPrefs,
};
use crate::responsive::{OnWorkbenchStage, Responsive};
use crate::routes::{
    APP_SETTINGS_ROUTE, Nav, PageMark, SETTINGS_ROUTE, THEME_CREDITS_ROUTE, THEME_ROUTE,
    add_server_location, app_nav, settings_section_location, theme_location,
};
use crate::ui::dialogs::confirm_dialog;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::{SheetHandle, show_sheet};
use crate::ui::themes::{self, ThemeInfo, ThemeMode};
use crate::ui::toasts::app_toasts;

use super::controller::{
    AppSettingsController, EpochFence, SavedServersController, saved_server_rows,
};
use super::pages::{connected_row, host_of};
use super::theme_page::{Access, families, installed_info, pick_theme};
use super::widgets::{
    self, FontPicker, FontRow, Pane, PickerKind, RowAction, RowHost, Section, ServerSheetActions,
    ThemesDetail,
};

/// The themes block's cards per line, where the detail has the room.
const THEME_GRID_COLUMNS: usize = 3;
const STORE_BUSY_TOAST: &str = "A store operation is already running";
const WORKBENCH_PREVIEW_LABEL: &str = "Workbench layout (preview)";
const WORKBENCH_PREVIEW_VALUE: &str = "develop builds, tablet windows";
pub const SHOW_ALL_PANES_LABEL: &str = "Show all panes";
pub const SHOW_ALL_PANES_VALUE: &str = "herdr and rex tabs, on the tablet layout";

/// An estimate of everything outside the scroll band, not imported from `ui::sheet`'s private
/// geometry; overestimating only shortens the band.
const SHEET_SCROLL_RESERVE_PX: f64 = 220.0;
const SHEET_SCROLL_FLOOR_PX: f64 = 240.0;

/// The band is a snapshot of `WindowMetrics` when the sheet opens, so a resize while it is open
/// does not re-size it.
fn sheet_band_height(metrics: &WindowMetrics, rows_height: f64) -> f64 {
    (metrics.size.height - SHEET_SCROLL_RESERVE_PX)
        .max(SHEET_SCROLL_FLOOR_PX)
        .min(rows_height)
}

pub fn app_settings_page(overlays: NavigatorController<AppState>) -> impl View<AppState> {
    app_settings_page_at(overlays, None)
}

/// `section` is the route's `section` query value: the two-pane layout's selection, or the phone's
/// sub page.
pub fn app_settings_page_at(
    overlays: NavigatorController<AppState>,
    section: Option<String>,
) -> impl View<AppState> {
    component(AppSettingsScreen {
        overlays,
        section,
        themes: None,
    })
}

pub struct AppSettingsScreen {
    overlays: NavigatorController<AppState>,
    section: Option<String>,
    /// The theme route: the appearance section's themes block, on the named brightness.
    themes: Option<Option<ThemeMode>>,
}

impl AppSettingsScreen {
    pub(super) fn at_themes(
        overlays: NavigatorController<AppState>,
        brightness: Option<ThemeMode>,
    ) -> Self {
        Self {
            overlays,
            section: None,
            themes: Some(brightness),
        }
    }
}

/// The navigation and connection the saved list was last read under; a change re-reads it.
type ServersSeen = (PageMark, Option<String>);

pub struct AppSettingsState {
    pub actions: AppActions,
    servers_seen: Option<ServersSeen>,
    pub(super) theme_tab: ThemeMode,
    theme_access: Access,
}

#[derive(Clone)]
pub struct AppActions {
    pub overlays: NavigatorController<AppState>,
    pub controller: Arc<AppSettingsController>,
    pub pro: Arc<ProController>,
    pub servers: ServerActions,
    pub workbench: WorkbenchPrefsHandle,
}

/// Saved-server actions, needing the device's store and keyring but no connection.
#[derive(Clone)]
pub struct ServerActions {
    pub overlays: NavigatorController<AppState>,
    pub app_nav: Nav,
    pub controller: Arc<SavedServersController>,
    pub connection: Arc<ConnectionController>,
    pub pro: Arc<ProController>,
}

impl Component for AppSettingsScreen {
    type State = AppSettingsState;

    fn init(&self) -> AppSettingsState {
        let controller = use_controller::<AppSettingsController, AppFailure>(|| {
            AppSettingsController::new(expect_preferences_repository(), expect_theme_selection())
        });

        use_failure_listener(controller.core().failures(), |failure: AppFailure| {
            app_toasts().raise(&failure);
        });

        let first_load = Arc::clone(&controller);
        spawn_local(async move { first_load.refresh().await });

        // Refreshed on every mount, so the plan row and `connect`'s gate never disagree.
        let pro = expect_pro_controller();
        let pro_refresh = Arc::clone(&pro);
        spawn_local(async move { pro_refresh.refresh().await });

        let servers = ServerActions::init(&self.overlays);
        let controller_theme_id = controller.effective_theme_id();

        AppSettingsState {
            actions: AppActions {
                overlays: self.overlays.clone(),
                controller,
                pro,
                servers,
                workbench: workbench_prefs_handle(),
            },
            servers_seen: None,
            theme_tab: self.themes.flatten().unwrap_or_else(|| {
                themes::find(&controller_theme_id)
                    .or_else(|| themes::find(themes::MUXR_DARK_ID))
                    .map_or(ThemeMode::Dark, |info| info.mode)
            }),
            theme_access: Access::Deciding,
        }
    }

    fn build(&self, state: &mut AppSettingsState) -> impl View<AppSettingsState> {
        let responsive = Responsive::of(use_context::<WindowMetrics>());
        let colors = Palette::from_theme(&active_theme());
        let staged = OnWorkbenchStage::of(use_context())
            || (responsive.is_tablet() && workbench_prefs().enabled);
        if staged || responsive.is_tablet() {
            return Either::Left(self.two_pane(state, responsive, staged, &colors));
        }
        Either::Right(self.phone(state, responsive, &colors))
    }
}

impl AppSettingsScreen {
    /// The phone's one page, or the sub page its `section` key names.
    fn phone(
        &self,
        state: &mut AppSettingsState,
        responsive: Responsive,
        colors: &Palette,
    ) -> AnyView<AppSettingsState> {
        let read = state.read();
        let (section, named) = Section::of_app(self.section.as_deref());
        let sub_page = named
            && matches!(
                section,
                Section::Behaviour | Section::Pro | Section::SavedServers | Section::About
            );
        let body = if sub_page {
            let mut body = vec![any(widgets::group_label(section.title(), colors))];
            body.extend(state.section_rows(section, &read, false, colors));
            body
        } else {
            let mut body = vec![widgets::preview_block(&read.appearance, colors)];
            for grouped in [Section::Terminal, Section::Appearance, Section::Spacing] {
                let rows = state.section_rows(grouped, &read, false, colors);
                body.push(widgets::section_card(Some(grouped.title()), rows, colors));
            }
            let plan = if read.entitlement.is_pro() {
                widgets::PRO_TAG_LABEL
            } else {
                "Free"
            };
            let links = widgets::section_links(plan, read.saved.len(), colors);
            body.push(widgets::section_card(None, links, colors));
            body
        };
        any(widgets::page_tone(
            widgets::phone_scroller(body, responsive.wide_clamp),
            colors,
        ))
    }

    /// The section list beside one section's rows. Only a `staged` page lists the server group:
    /// elsewhere `/settings` is not a two-pane page.
    fn two_pane(
        &self,
        state: &mut AppSettingsState,
        responsive: Responsive,
        staged: bool,
        colors: &Palette,
    ) -> AnyView<AppSettingsState> {
        let (section, open) = if self.themes.is_some() {
            (Section::Appearance, true)
        } else {
            Section::of_app(self.section.as_deref())
        };
        let read = state.read();
        let label = read
            .connected
            .as_deref()
            .filter(|_| staged)
            .map(|endpoint| {
                connected_row(&read.saved, Some(endpoint))
                    .map_or_else(|| host_of(endpoint), |server| server.label.clone())
            });

        let detail = if self.themes.is_some() {
            let window_width = use_context::<WindowMetrics>().map_or(0.0, |m| m.size.width);
            let catalogue = themes::all();
            let current = state.current_theme(&catalogue).id;
            widgets::themes_rows(
                &ThemesDetail {
                    current_theme: current,
                    tab: state.theme_tab,
                    themes: families(&catalogue, state.theme_tab)
                        .into_iter()
                        .flat_map(|(_, members)| members)
                        .collect(),
                    locked: state.theme_access != Access::Unlocked,
                    pro: read.entitlement.is_pro(),
                    grid_columns: widgets::grid_columns(window_width, responsive.is_full())
                        .min(THEME_GRID_COLUMNS),
                },
                colors,
            )
        } else {
            let mut rows = state.section_rows(section, &read, true, colors);
            if section == Section::Terminal {
                rows.insert(0, widgets::preview_block(&read.appearance, colors));
            }
            rows
        };
        let header = widgets::header_row(
            section.title(),
            section.subtitle(),
            widgets::DETAIL_PAD_X,
            colors,
        );
        let pane = Pane {
            server_label: label.as_deref(),
            selected: section,
            detail_open: open,
            full: responsive.is_full(),
        };
        let foot = label.is_some().then(|| {
            widgets::lock_button(|state: &mut AppSettingsState| state.open_disconnect_dialog())
        });
        any(widgets::two_pane(
            &pane,
            &state.actions.servers.app_nav,
            header,
            widgets::scrolled(detail, None),
            foot,
            colors,
        ))
    }
}

/// Every signal the settings rows read, tracked by the build that reads them.
struct Read {
    appearance: AppearancePrefs,
    poll: PollPrefs,
    restoring: bool,
    workbench: WorkbenchPrefs,
    entitlement: Entitlement,
    saved: Vec<SavedServer>,
    connected: Option<String>,
}

/// The saved servers, then the add row.
fn server_rows(
    saved: &[SavedServer],
    connected: Option<&str>,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    let mut rows = Vec::new(); // erasure: keep accumulator into Vec<AnyView>
    if saved.is_empty() {
        rows.push(widgets::no_saved_servers_row(colors));
    }
    rows.extend(
        saved_server_rows(saved, connected)
            .iter()
            .map(|row| widgets::saved_server_item(row, colors)),
    );
    rows
}

impl AppSettingsState {
    fn read(&mut self) -> Read {
        let appearance = self.actions.controller.appearance.get();
        let poll = self.actions.controller.poll.get();
        let restoring = self.actions.controller.restoring.get();
        let workbench = self.actions.workbench.get();
        let entitlement = self.actions.pro.entitlement.get();
        let saved = self.actions.servers.controller.saved.get();
        let connected = self.actions.servers.connected_endpoint();
        self.reread_servers_on_change(connected.clone());
        self.theme_access = Access::of(&self.actions.pro);
        Read {
            appearance,
            poll,
            restoring,
            workbench,
            entitlement,
            saved,
            connected,
        }
    }

    fn current_theme(&self, catalogue: &[ThemeInfo]) -> ThemeInfo {
        installed_info(catalogue, &self.actions.controller.effective_theme_id())
    }

    /// One app section's rows, the same on a phone and a tablet but for the tablet's switches.
    fn section_rows(
        &self,
        section: Section,
        read: &Read,
        tablet: bool,
        colors: &Palette,
    ) -> Vec<AnyView<AppSettingsState>> {
        match section {
            Section::Terminal => widgets::terminal_rows(&read.appearance, colors),
            Section::Appearance => {
                widgets::appearance_rows(&self.current_theme(&themes::all()), colors)
            }
            Section::Spacing => widgets::spacing_rows(&read.appearance, colors),
            Section::Behaviour => {
                let mut extra = Vec::new(); // erasure: keep accumulator into Vec<AnyView>
                if tablet {
                    extra.push(Self::show_all_panes_row(read.workbench, colors));
                    if is_develop_build() {
                        extra.push(Self::switch_row(
                            PANE_MARK,
                            WORKBENCH_PREVIEW_LABEL,
                            WORKBENCH_PREVIEW_VALUE,
                            read.workbench.enabled,
                            colors,
                            |state: &mut AppSettingsState| state.actions.toggle_workbench(),
                        ));
                    }
                }
                widgets::behaviour_rows(&read.poll, extra, colors)
            }
            Section::Pro => widgets::pro_rows(read.entitlement, read.restoring, colors),
            Section::SavedServers => server_rows(&read.saved, read.connected.as_deref(), colors),
            Section::About => widgets::about_rows(colors),
            Section::Connection | Section::Tokens | Section::Lock => Vec::new(),
        }
    }

    /// Pushes the phone's sub page for the section `key` names.
    pub(super) fn open_section(&self, key: &str) {
        self.actions
            .servers
            .app_nav
            .push(&settings_section_location(APP_SETTINGS_ROUTE, key));
    }

    /// Installs the current theme's counterpart where its family has one, else opens the theme
    /// page on that brightness.
    pub(super) fn choose_brightness(&mut self, mode: ThemeMode) {
        let catalogue = themes::all();
        let current = self.current_theme(&catalogue);
        if current.mode == mode {
            return;
        }
        match widgets::counterpart(&catalogue, &current) {
            Some(id) => self.pick_theme(id),
            None => self
                .actions
                .servers
                .app_nav
                .push(&theme_location(widgets::brightness_key(mode))),
        }
    }

    fn show_all_panes_row(prefs: WorkbenchPrefs, colors: &Palette) -> AnyView<Self> {
        Self::switch_row(
            PANE_MARK,
            SHOW_ALL_PANES_LABEL,
            SHOW_ALL_PANES_VALUE,
            prefs.show_all_panes,
            colors,
            |state: &mut AppSettingsState| state.actions.toggle_show_all_panes(),
        )
    }

    fn open_disconnect_dialog(&self) {
        let servers = &self.actions.servers;
        super::pages::confirm_disconnect(
            &servers.overlays,
            Arc::clone(&servers.connection),
            expect_keyring(),
            servers.app_nav.clone(),
        );
    }

    pub(super) fn pick_theme(&self, id: &'static str) {
        pick_theme(
            &self.actions.overlays,
            &self.actions.controller,
            &self.actions.pro,
            self.theme_access,
            id,
        );
    }

    /// A return to this page (a pop above it, a pushed add page closing) or a server switch
    /// re-reads the store, which another screen may have written; read off this build.
    fn reread_servers_on_change(&mut self, connected: Option<String>) {
        let seen = (self.actions.servers.app_nav.mark_top(), connected);
        if self.servers_seen.as_ref() == Some(&seen) {
            return;
        }
        self.servers_seen = Some(seen);
        let servers = Arc::clone(&self.actions.servers.controller);
        spawn_local(async move { servers.refresh_saved_servers() });
    }
}

impl RowHost for AppSettingsState {
    fn row_tapped(&mut self, action: RowAction) {
        match action {
            RowAction::Picker(kind) => self.actions.open_picker(kind),
            RowAction::UpgradeSheet => self.actions.open_upgrade_sheet(),
            RowAction::GettingStarted => open_getting_started(&self.actions.overlays),
            RowAction::Theme => self.actions.servers.app_nav.push(THEME_ROUTE),
            RowAction::ThemeCredits => self.actions.servers.app_nav.push(THEME_CREDITS_ROUTE),
            // Unreachable: this screen renders no such row, and an inert row carries no gesture.
            RowAction::Static | RowAction::AppSettings | RowAction::AuthTokens => {}
        }
    }
}

impl AppActions {
    fn open_picker(&self, kind: PickerKind) {
        match kind {
            PickerKind::FontFamily => self.open_font_picker(),
        }
    }

    /// The catalog loads here, never at startup; `load` is single-flight.
    fn open_font_picker(&self) {
        let catalog = crate::fonts::catalog::font_catalog();
        spawn_local(async move { catalog.load().await });

        let actions = self.clone();
        show_sheet(&self.overlays, move |sheet| {
            let theme = active_theme();
            let colors = Palette::from_theme(&theme);
            let picker = actions.font_picker();
            let sheet = sheet.clone();
            let selecting = actions.clone();
            let downloading = actions.clone();
            widgets::font_picker_sheet(
                &picker,
                &colors,
                move |_app: &mut AppState, family: String| {
                    sheet.close();
                    selecting.pick_font_family(family);
                },
                move |_app: &mut AppState, family: String| downloading.download_font(&family),
            )
        });
    }

    /// Every read is tracked: a catalog landing or a download state change re-renders the rows.
    pub(super) fn font_picker(&self) -> FontPicker {
        let catalog = crate::fonts::catalog::font_catalog();
        let status = catalog.status();
        let stale = catalog.is_stale();
        let entries = catalog.entries();
        let selected = self.controller.appearance.get().font_family;

        let installed: Vec<FontRow> = crate::fonts::pickable_terminal_families()
            .into_iter()
            .map(|family| {
                let display = crate::fonts::display_name(&family);
                // Provenance, not name: a downloaded face whose display name matches its
                // family would otherwise read as "built-in".
                let meta = if crate::fonts::store::is_downloaded(&family) {
                    widgets::FONT_META_DOWNLOADED
                } else {
                    widgets::FONT_META_BUILT_IN
                };
                FontRow {
                    family,
                    display,
                    meta: meta.to_string(),
                    state: crate::fonts::catalog::FontState::Installed,
                    download_progress: None,
                }
            })
            .collect();

        let available: Vec<FontRow> = entries
            .iter()
            .filter_map(|entry| {
                let state = catalog.state_of(entry);
                if state == crate::fonts::catalog::FontState::Installed {
                    return None;
                }
                let download_progress = if state == crate::fonts::catalog::FontState::Downloading
                    && entry.total_bytes() > 0
                {
                    Some(catalog.progress_of_entry(entry).unwrap_or(0.0))
                } else {
                    None
                };
                Some(FontRow {
                    family: entry.family.clone(),
                    display: entry.display_name.clone(),
                    meta: format!("{} \u{b7} {}", entry.license, entry.size_label()),
                    state,
                    download_progress,
                })
            })
            .collect();

        let max_height = use_context::<WindowMetrics>()
            .map(|metrics| sheet_band_height(&metrics, f64::INFINITY));

        FontPicker {
            installed,
            available,
            selected,
            status,
            stale,
            max_height,
        }
    }

    pub(super) fn pick_font_family(&self, family: String) {
        let controller = Arc::clone(&self.controller);
        let next = AppearancePrefs {
            font_family: family,
            ..controller.appearance_untracked()
        };
        spawn_local(async move { controller.set_appearance(next).await });
    }

    pub(super) fn download_font(&self, family: &str) {
        let catalog = crate::fonts::catalog::font_catalog();
        let Some(entry) = catalog
            .entries_untracked()
            .iter()
            .find(|entry| entry.family == family)
            .cloned()
        else {
            return;
        };
        spawn_local(async move {
            if let Err(failure) = catalog.install(entry).await {
                app_toasts().raise(&failure);
            }
        });
    }

    /// Persists a size the stepper asked for; a value off the supported list is dropped.
    pub(super) fn set_font_size(&self, px: u32) {
        if !AppearancePrefs::FONT_SIZES_PX.contains(&px) {
            return;
        }
        let controller = Arc::clone(&self.controller);
        let next = AppearancePrefs {
            font_size_px: px,
            ..controller.appearance_untracked()
        };
        spawn_local(async move { controller.set_appearance(next).await });
    }

    /// An index outside the list is dropped, never clamped, since a guess is unchosen.
    pub(super) fn set_cursor_style(&self, index: usize) {
        let Some(style) = CursorStyle::ALL.get(index) else {
            return;
        };
        let controller = Arc::clone(&self.controller);
        let next = AppearancePrefs {
            cursor_style: *style,
            ..controller.appearance_untracked()
        };
        spawn_local(async move { controller.set_appearance(next).await });
    }

    /// Persists a gap the stepper asked for; the store clamps it to the stepper's range.
    pub(super) fn set_pane_gap(&self, px: u32) {
        let controller = Arc::clone(&self.controller);
        let next = AppearancePrefs {
            pane_gap_px: px,
            ..controller.appearance_untracked()
        };
        spawn_local(async move { controller.set_appearance(next).await });
    }

    /// Persists a padding the stepper asked for, clamped as the gap is.
    pub(super) fn set_pane_inset(&self, px: u32) {
        let controller = Arc::clone(&self.controller);
        let next = AppearancePrefs {
            pane_inset_px: px,
            ..controller.appearance_untracked()
        };
        spawn_local(async move { controller.set_appearance(next).await });
    }

    pub(super) fn set_refresh(&self, index: usize) {
        let Some(secs) = PollPrefs::REFRESH_CHOICES_SECS.get(index) else {
            return;
        };
        let controller = Arc::clone(&self.controller);
        let next = PollPrefs {
            layout_refresh_secs: *secs,
            ..controller.poll_untracked()
        };
        spawn_local(async move { controller.set_poll_prefs(next).await });
    }

    pub fn toggle_bell(&self) {
        let controller = Arc::clone(&self.controller);
        let current = controller.poll_untracked();
        let next = PollPrefs {
            bell_notifications: !current.bell_notifications,
            ..current
        };
        spawn_local(async move { controller.set_poll_prefs(next).await });
    }

    pub fn toggle_touch_feedback(&self) {
        let controller = Arc::clone(&self.controller);
        let current = controller.poll_untracked();
        let next = PollPrefs {
            touch_feedback: !current.touch_feedback,
            ..current
        };
        spawn_local(async move { controller.set_poll_prefs(next).await });
    }

    /// Flips only the switch, keeping the live rail memory; the shell follows once it is stored.
    pub fn toggle_workbench(&self) {
        let current = self.workbench.get_untracked();
        self.store_workbench(WorkbenchPrefs {
            enabled: !current.enabled,
            ..current
        });
    }

    /// The stage's mirrors follow once it is stored.
    pub fn toggle_show_all_panes(&self) {
        let current = self.workbench.get_untracked();
        self.store_workbench(WorkbenchPrefs {
            show_all_panes: !current.show_all_panes,
            ..current
        });
    }

    fn store_workbench(&self, next: WorkbenchPrefs) {
        let controller = Arc::clone(&self.controller);
        let live = self.workbench;
        spawn_local(async move {
            if let Some(stored) = controller.set_workbench_prefs(next).await {
                live.publish(stored);
            }
        });
    }

    pub fn restore_purchases(&self) {
        let pro = Arc::clone(&self.pro);
        let restoring = self.controller.restoring;
        spawn_local(async move {
            // Only a restore the controller accepts owns the flag, so a refused tap never clears
            // the one in flight. This check and `restore`'s own guard run in the same poll.
            let accepted = !pro.busy.get_untracked();
            if accepted {
                restoring.set(true);
            }
            let outcome = pro.restore().await;
            if accepted {
                restoring.set(false);
            }
            match outcome {
                RestoreOutcome::Pending => app_toasts().show(PENDING_TOAST),
                RestoreOutcome::NothingToRestore => app_toasts().show(NOTHING_TO_RESTORE_TOAST),
                RestoreOutcome::Unavailable => app_toasts().show(UNAVAILABLE_COPY),
                // The app already bridges the pro controller's failure sink to a toast.
                RestoreOutcome::Failed(_) => {}
                RestoreOutcome::Busy => app_toasts().show(STORE_BUSY_TOAST),
                RestoreOutcome::Restored => {}
            }
        });
    }

    /// `on_unlocked` is a no-op: this screen has no blocked dial to resume.
    pub fn open_upgrade_sheet(&self) {
        show_upgrade_sheet(
            &self.overlays,
            Arc::clone(&self.pro),
            UpgradeContext {
                on_unlocked: Rc::new(|| {}),
                server_limit: None,
            },
        );
    }
}

pub(super) fn restore_purchases(state: &mut AppSettingsState) {
    state.actions.restore_purchases();
}

pub(super) fn open_saved_server(state: &mut AppSettingsState, endpoint: &str) {
    state.actions.servers.open_server(endpoint);
}

pub(super) fn open_add_server(state: &mut AppSettingsState) {
    state.actions.servers.open_add_server(None);
}

impl ServerActions {
    /// Mounts the device's saved-server controller under the calling screen, so it must run in
    /// that screen's `Component::init`; the list is read once here and re-read by the screen.
    pub fn init(overlays: &NavigatorController<AppState>) -> Self {
        let connection = expect_connection_controller();
        let controller = use_controller::<SavedServersController, AppFailure>({
            let connection = Arc::clone(&connection);
            move || {
                SavedServersController::new(
                    expect_auth_tokens_repository(),
                    expect_saved_servers(),
                    expect_credential_service(),
                    expect_keyring(),
                    connection,
                )
            }
        });
        use_failure_listener(controller.core().failures(), |failure: AppFailure| {
            app_toasts().raise(&failure);
        });
        controller.refresh_saved_servers();
        ServerActions {
            overlays: overlays.clone(),
            app_nav: app_nav(),
            controller,
            connection,
            pro: expect_pro_controller(),
        }
    }

    /// Untracked: names the endpoint a press acts on, never a build.
    pub fn connected_endpoint_untracked(&self) -> Option<String> {
        if !self.connection.connected.get_untracked() {
            return None;
        }
        self.connection
            .server_info
            .get_untracked()
            .map(|info| info.endpoint)
    }

    /// Tracked: a connect, switch or teardown re-renders the rows.
    pub fn connected_endpoint(&self) -> Option<String> {
        if !self.connection.connected.get() {
            return None;
        }
        self.connection.server_info.get().map(|info| info.endpoint)
    }

    pub fn open_server(&self, endpoint: &str) {
        if self.controller.is_connected_endpoint(endpoint) {
            self.app_nav.push(SETTINGS_ROUTE);
        } else {
            self.open_sheet(endpoint);
        }
    }

    pub fn open_add_server(&self, endpoint: Option<&str>) {
        self.app_nav.push(&add_server_location(endpoint));
    }

    /// The body re-reads the store's row on every navigator rebuild.
    fn open_sheet(&self, endpoint: &str) {
        let actions = self.clone();
        let endpoint = endpoint.to_string();
        show_sheet(&self.overlays, move |sheet| {
            let theme = active_theme();
            let colors = Palette::from_theme(&theme);
            let saved = actions.controller.saved.get();
            let server = saved.iter().find(|server| server.endpoint() == endpoint);
            let on = |run: fn(&ServerActions, &str, &SheetHandle)| {
                let actions = actions.clone();
                let endpoint = endpoint.clone();
                let sheet = sheet.clone();
                Rc::new(move |_app: &mut AppState| run(&actions, &endpoint, &sheet))
                    as widgets::SheetAction
            };
            let sheet_actions = ServerSheetActions {
                on_switch: on(ServerActions::switch_server),
                on_delete_credential: on(ServerActions::open_delete_credential_dialog),
                on_forget: on(ServerActions::open_forget_server_dialog),
            };
            widgets::server_sheet(server, &colors, &sheet_actions)
        });
    }

    /// The verdict comes first, so a blocked row raises the paywall and no unlock prompt; a row
    /// with no credential closes the sheet onto the add page, prefilled.
    pub fn switch_server(&self, endpoint: &str, sheet: &SheetHandle) {
        if self.controller.is_connected_endpoint(endpoint)
            || self.controller.switching.get_untracked()
            || self.connection.connecting.get_untracked()
        {
            return;
        }
        let saved = self.controller.saved.get_untracked();
        let Some(server) = saved.iter().find(|server| server.endpoint() == endpoint) else {
            return;
        };
        if !server.has_credential {
            let actions = self.clone();
            let endpoint = endpoint.to_string();
            sheet.close_then(move || actions.open_add_server(Some(&endpoint)));
            return;
        }
        if let ServerLimitVerdict::Blocked { .. } = self.pro.verdict_for(&saved, endpoint) {
            let retry = self.clone();
            let endpoint = endpoint.to_string();
            let sheet = sheet.clone();
            show_upgrade_sheet(
                &self.overlays,
                Arc::clone(&self.pro),
                UpgradeContext {
                    on_unlocked: Rc::new(move || retry.switch_server(&endpoint, &sheet)),
                    server_limit: None,
                },
            );
            return;
        }
        let controller = Arc::clone(&self.controller);
        let sheet = sheet.clone();
        let nav = self.app_nav.clone();
        let mark = nav.mark_top();
        self.controller.switch_server(
            endpoint.to_string(),
            Box::new(move || {
                controller.refresh_saved_servers();
                // After the exit: the sheet's body reads this page's signals, which a pop disposes.
                let later = nav.clone();
                if !sheet.close_then(move || later.land_on_sessions(&mark)) {
                    nav.land_on_sessions(&mark);
                }
            }),
        );
    }

    /// No read-only guard: deleting a device-local credential is not a server mutation.
    pub fn open_delete_credential_dialog(&self, endpoint: &str, sheet: &SheetHandle) {
        let sheet = sheet.clone();
        self.confirm_delete_credential(endpoint, Rc::new(move || _ = sheet.close()));
    }

    /// `on_deleted` runs once the credential is gone, where the host closes what it opened.
    pub fn confirm_delete_credential(&self, endpoint: &str, on_deleted: Rc<dyn Fn()>) {
        let fence = EpochFence::capture(self.connection.connection_epoch);
        let revokes = self.controller.is_connected_endpoint(endpoint);
        let token_clause = if revokes {
            " and its token revoked on the server"
        } else {
            ". Its token stays valid on that server until revoked there"
        };
        let message = format!(
            "The credential saved for {endpoint} is removed from this device{token_clause}. \
             The saved server itself is kept."
        );
        let controller = Arc::clone(&self.controller);
        let endpoint = endpoint.to_string();
        confirm_dialog(
            &self.overlays,
            "Delete credential?",
            message,
            "Delete",
            move |_app: &mut AppState| {
                let handle = Arc::clone(&controller);
                let endpoint = endpoint.clone();
                let on_deleted = Rc::clone(&on_deleted);
                let confirmation = format!("Deleted the credential for {endpoint}");
                spawn_local(async move {
                    if handle.delete_credential(endpoint, fence).await {
                        on_deleted();
                        app_toasts().show(confirmation);
                    }
                });
            },
        );
    }

    pub fn open_forget_server_dialog(&self, endpoint: &str, sheet: &SheetHandle) {
        let sheet = sheet.clone();
        self.confirm_forget_server(endpoint, Rc::new(move || _ = sheet.close()));
    }

    /// `on_forgotten` runs once the profile is gone, where the host closes what it opened.
    pub fn confirm_forget_server(&self, endpoint: &str, on_forgotten: Rc<dyn Fn()>) {
        let fence = EpochFence::capture(self.connection.connection_epoch);
        let has_credential = self
            .controller
            .saved
            .get_untracked()
            .iter()
            .any(|server| server.endpoint() == endpoint && server.has_credential);
        let credential_clause = match (
            has_credential,
            self.controller.is_connected_endpoint(endpoint),
        ) {
            (false, _) => "",
            (true, true) => ", along with its saved credential",
            (true, false) => {
                ", along with its saved credential. Its token stays valid on that server until \
                 revoked there"
            }
        };
        let message = format!(
            "The saved profile for {endpoint} is deleted{credential_clause}. You will need its \
             address and a token to connect again."
        );
        let controller = Arc::clone(&self.controller);
        let endpoint = endpoint.to_string();
        confirm_dialog(
            &self.overlays,
            "Forget server?",
            message,
            "Forget",
            move |_app: &mut AppState| {
                let handle = Arc::clone(&controller);
                let endpoint = endpoint.clone();
                let on_forgotten = Rc::clone(&on_forgotten);
                let confirmation = format!("Forgot {endpoint}");
                spawn_local(async move {
                    if handle.forget_server(endpoint, fence).await {
                        on_forgotten();
                        app_toasts().show(confirmation);
                    }
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frust::authoring::WindowInsets;
    use kurbo::Size;

    fn window(height: f64) -> WindowMetrics {
        WindowMetrics::new(Size::new(800.0, height), 1.0, WindowInsets::default())
    }

    #[test]
    fn a_short_window_holds_the_band_at_its_floor() {
        let band = sheet_band_height(&window(390.0), f64::INFINITY);
        assert_eq!(band, SHEET_SCROLL_FLOOR_PX);
    }

    #[test]
    fn a_tall_window_leaves_the_reserve_and_never_outgrows_its_rows() {
        let metrics = window(1200.0);
        assert_eq!(
            sheet_band_height(&metrics, f64::INFINITY),
            1200.0 - SHEET_SCROLL_RESERVE_PX
        );
        assert_eq!(sheet_band_height(&metrics, 192.0), 192.0);
    }
}
