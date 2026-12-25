//! The [`PreferencesRepository`] over `frust-shared-preferences`.
//!
//! A missing, wrong-typed or out-of-range stored value falls back to that field's default instead of failing the load.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use frust::spawn_blocking;
use frust_shared_preferences::{PrefsError, SharedPreferences};

use crate::failure::AppFailure;
use crate::features::settings::domain::entities::{
    AppearancePrefs, CursorStyle, HintPrefs, PANE_GAP_MAX_PX, PANE_INSET_MAX_PX, PollPrefs,
    Preferences, RailMemory, RailState, WorkbenchPrefs,
};
use crate::features::settings::domain::repositories::PreferencesRepository;

// Key names match the Flutter app's preference names.
const KEY_LAYOUT_REFRESH_SECONDS: &str = "pref_layout_refresh_seconds";
const KEY_FONT_SIZE: &str = "pref_font_size";
const KEY_CURSOR_STYLE: &str = "pref_cursor_style";
const KEY_BELL_NOTIFICATIONS: &str = "pref_bell_notifications";
const KEY_TOUCH_FEEDBACK: &str = "pref_touch_feedback";
const KEY_FONT_FAMILY: &str = "pref_font_family";
const KEY_THEME_ID: &str = "pref_theme_id";
const KEY_PANE_GAP: &str = "pref_pane_gap";
const KEY_PANE_INSET: &str = "pref_pane_inset";
const KEY_WORKBENCH_ENABLED: &str = "pref_workbench_enabled";
const KEY_WORKBENCH_RAIL_LANDSCAPE: &str = "pref_workbench_rail_landscape";
const KEY_WORKBENCH_RAIL_PORTRAIT: &str = "pref_workbench_rail_portrait";
const KEY_WORKBENCH_SHOW_ALL_PANES: &str = "pref_workbench_show_all_panes";
const KEY_HINT_PANE_LONG_PRESS_SEEN: &str = "pref_hint_pane_long_press_seen";

/// A zero period would spin the sessions poll.
const MIN_LAYOUT_REFRESH_SECS: u32 = 1;

/// Orders workbench saves: each takes a ticket when called, and a write only lands if no newer
/// ticket has landed, so the pool running two jobs out of order still leaves the last change on disk.
#[derive(Default)]
struct WorkbenchWrites {
    next_ticket: AtomicU64,
    last_written: Mutex<u64>,
}

impl WorkbenchWrites {
    fn ticket(&self) -> u64 {
        self.next_ticket.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Serialised by the lock; a write older than one already landed is dropped.
    fn write(&self, ticket: u64, write: impl FnOnce()) {
        let mut last = self
            .last_written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if ticket > *last {
            write();
            *last = ticket;
        }
    }
}

pub struct PrefsRepository {
    store: SharedPreferences,
    workbench_writes: Arc<WorkbenchWrites>,
}

impl PrefsRepository {
    pub fn standard() -> Result<Self, PrefsError> {
        Ok(Self {
            store: SharedPreferences::standard()?,
            workbench_writes: Arc::default(),
        })
    }

    /// Synchronous, so a launch can install the chosen theme before the first frame.
    pub fn stored_theme_id(&self) -> String {
        read_theme_id(&self.store)
    }

    /// `(touch, bell)`, synchronous so the haptic gate is right before the first tap.
    pub fn stored_feedback(&self) -> (bool, bool) {
        let defaults = Preferences::defaults().poll;
        let read = |key: &str, fallback: bool| self.store.get_bool(key).unwrap_or(fallback);
        (
            read(KEY_TOUCH_FEEDBACK, defaults.touch_feedback),
            read(KEY_BELL_NOTIFICATIONS, defaults.bell_notifications),
        )
    }

    pub fn over_store_for_tests(store: SharedPreferences) -> Self {
        Self {
            store,
            workbench_writes: Arc::default(),
        }
    }
}

/// A missing or blank value is the default; an id the catalogue does not know is kept as stored.
fn read_theme_id(store: &SharedPreferences) -> String {
    store
        .get_string(KEY_THEME_ID)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| Preferences::defaults().appearance.theme_id)
}

fn font_size_bounds() -> (u32, u32) {
    let sizes = AppearancePrefs::FONT_SIZES_PX;
    (
        *sizes.iter().min().expect("FONT_SIZES_PX is non-empty"),
        *sizes.iter().max().expect("FONT_SIZES_PX is non-empty"),
    )
}

fn cursor_style_to_key(style: CursorStyle) -> &'static str {
    style.label()
}

fn cursor_style_from_key(key: &str) -> Option<CursorStyle> {
    CursorStyle::ALL
        .into_iter()
        .find(|style| style.label() == key)
}

fn clamp_appearance(prefs: AppearancePrefs) -> AppearancePrefs {
    let (min, max) = font_size_bounds();
    let defaults = Preferences::defaults();
    AppearancePrefs {
        font_family: non_blank(prefs.font_family, defaults.appearance.font_family),
        font_size_px: prefs.font_size_px.clamp(min, max),
        cursor_style: prefs.cursor_style,
        theme_id: non_blank(prefs.theme_id, defaults.appearance.theme_id),
        pane_gap_px: prefs.pane_gap_px.min(PANE_GAP_MAX_PX),
        pane_inset_px: prefs.pane_inset_px.min(PANE_INSET_MAX_PX),
    }
}

/// The only font-family and theme validation: installed faces and the catalogue are not this layer's to know.
fn non_blank(value: String, fallback: String) -> String {
    if value.trim().is_empty() {
        fallback
    } else {
        value
    }
}

fn clamp_poll(prefs: PollPrefs) -> PollPrefs {
    PollPrefs {
        layout_refresh_secs: prefs.layout_refresh_secs.max(MIN_LAYOUT_REFRESH_SECS),
        bell_notifications: prefs.bell_notifications,
        touch_feedback: prefs.touch_feedback,
    }
}

fn write_appearance(store: &SharedPreferences, prefs: AppearancePrefs) {
    if let Err(err) = store.set_string(KEY_FONT_FAMILY, prefs.font_family) {
        log::warn!("preferences: failed to persist font family: {err}");
    }
    if let Err(err) = store.set_i64(KEY_FONT_SIZE, i64::from(prefs.font_size_px)) {
        log::warn!("preferences: failed to persist font size: {err}");
    }
    if let Err(err) = store.set_string(KEY_CURSOR_STYLE, cursor_style_to_key(prefs.cursor_style)) {
        log::warn!("preferences: failed to persist cursor style: {err}");
    }
    if let Err(err) = store.set_i64(KEY_PANE_GAP, i64::from(prefs.pane_gap_px)) {
        log::warn!("preferences: failed to persist pane gap: {err}");
    }
    if let Err(err) = store.set_i64(KEY_PANE_INSET, i64::from(prefs.pane_inset_px)) {
        log::warn!("preferences: failed to persist pane inset: {err}");
    }
}

fn rail_to_key(state: RailState) -> &'static str {
    match state {
        RailState::Shown => "expanded",
        RailState::Hidden => "hidden",
    }
}

/// `strip` is what an earlier version wrote for a collapsed, still visible rail.
fn rail_from_key(key: &str) -> Option<RailState> {
    match key {
        "expanded" | "strip" => Some(RailState::Shown),
        "hidden" => Some(RailState::Hidden),
        _ => None,
    }
}

/// Absent or unreadable values keep the default, field by field.
fn read_workbench(store: &SharedPreferences) -> WorkbenchPrefs {
    let defaults = WorkbenchPrefs::default();
    let rail_for = |key: &str, fallback: RailState| {
        store
            .get_string(key)
            .and_then(|value| rail_from_key(&value))
            .unwrap_or(fallback)
    };
    WorkbenchPrefs {
        enabled: store
            .get_bool(KEY_WORKBENCH_ENABLED)
            .unwrap_or(defaults.enabled),
        rail: RailMemory::new(
            rail_for(KEY_WORKBENCH_RAIL_LANDSCAPE, defaults.rail.landscape),
            rail_for(KEY_WORKBENCH_RAIL_PORTRAIT, defaults.rail.portrait),
        ),
        show_all_panes: store
            .get_bool(KEY_WORKBENCH_SHOW_ALL_PANES)
            .unwrap_or(defaults.show_all_panes),
    }
}

fn write_workbench(store: &SharedPreferences, prefs: WorkbenchPrefs) {
    if let Err(err) = store.set_bool(KEY_WORKBENCH_ENABLED, prefs.enabled) {
        log::warn!("preferences: failed to persist workbench switch: {err}");
    }
    if let Err(err) = store.set_string(
        KEY_WORKBENCH_RAIL_LANDSCAPE,
        rail_to_key(prefs.rail.landscape),
    ) {
        log::warn!("preferences: failed to persist landscape rail: {err}");
    }
    if let Err(err) = store.set_string(
        KEY_WORKBENCH_RAIL_PORTRAIT,
        rail_to_key(prefs.rail.portrait),
    ) {
        log::warn!("preferences: failed to persist portrait rail: {err}");
    }
    if let Err(err) = store.set_bool(KEY_WORKBENCH_SHOW_ALL_PANES, prefs.show_all_panes) {
        log::warn!("preferences: failed to persist the pane mirrors switch: {err}");
    }
}

fn write_theme_id(store: &SharedPreferences, id: String) {
    if let Err(err) = store.set_string(KEY_THEME_ID, id) {
        log::warn!("preferences: failed to persist theme: {err}");
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl PreferencesRepository for PrefsRepository {
    async fn load_preferences(&self) -> Result<Preferences, AppFailure> {
        let defaults = Preferences::defaults();
        let (min_size, max_size) = font_size_bounds();

        let font_family = self
            .store
            .get_string(KEY_FONT_FAMILY)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(defaults.appearance.font_family);

        let font_size_px = self
            .store
            .get_i64(KEY_FONT_SIZE)
            .and_then(|value| u32::try_from(value).ok())
            .map(|value| value.clamp(min_size, max_size))
            .unwrap_or(defaults.appearance.font_size_px);

        let cursor_style = self
            .store
            .get_string(KEY_CURSOR_STYLE)
            .and_then(|value| cursor_style_from_key(&value))
            .unwrap_or(defaults.appearance.cursor_style);

        let theme_id = read_theme_id(&self.store);

        let pane_gap_px = self
            .store
            .get_i64(KEY_PANE_GAP)
            .and_then(|value| u32::try_from(value).ok())
            .map(|value| value.min(PANE_GAP_MAX_PX))
            .unwrap_or(defaults.appearance.pane_gap_px);

        let pane_inset_px = self
            .store
            .get_i64(KEY_PANE_INSET)
            .and_then(|value| u32::try_from(value).ok())
            .map(|value| value.min(PANE_INSET_MAX_PX))
            .unwrap_or(defaults.appearance.pane_inset_px);

        let layout_refresh_secs = self
            .store
            .get_i64(KEY_LAYOUT_REFRESH_SECONDS)
            .and_then(|value| u32::try_from(value).ok())
            .map(|value| value.max(MIN_LAYOUT_REFRESH_SECS))
            .unwrap_or(defaults.poll.layout_refresh_secs);

        let (touch_feedback, bell_notifications) = self.stored_feedback();

        Ok(Preferences {
            appearance: AppearancePrefs {
                font_family,
                font_size_px,
                cursor_style,
                theme_id,
                pane_gap_px,
                pane_inset_px,
            },
            poll: PollPrefs {
                layout_refresh_secs,
                bell_notifications,
                touch_feedback,
            },
            workbench: read_workbench(&self.store),
            hint: HintPrefs {
                pane_long_press_seen: self
                    .store
                    .get_bool(KEY_HINT_PANE_LONG_PRESS_SEEN)
                    .unwrap_or(defaults.hint.pane_long_press_seen),
            },
        })
    }

    // Savers return the clamped value synchronously and persist via `spawn_blocking`; write failures are logged, not surfaced.
    async fn save_appearance(&self, prefs: AppearancePrefs) -> Result<AppearancePrefs, AppFailure> {
        let saved = AppearancePrefs {
            theme_id: read_theme_id(&self.store),
            ..clamp_appearance(prefs)
        };
        let store = self.store.clone();
        let persisted = saved.clone();
        spawn_blocking(move || write_appearance(&store, persisted));
        Ok(saved)
    }

    async fn save_theme_id(&self, id: String) -> Result<String, AppFailure> {
        let saved = non_blank(id, Preferences::defaults().appearance.theme_id);
        let store = self.store.clone();
        let persisted = saved.clone();
        spawn_blocking(move || write_theme_id(&store, persisted));
        Ok(saved)
    }

    async fn save_poll_prefs(&self, prefs: PollPrefs) -> Result<PollPrefs, AppFailure> {
        let clamped = clamp_poll(prefs);
        let store = self.store.clone();
        spawn_blocking(move || {
            if let Err(err) = store.set_i64(
                KEY_LAYOUT_REFRESH_SECONDS,
                i64::from(clamped.layout_refresh_secs),
            ) {
                log::warn!("preferences: failed to persist layout refresh: {err}");
            }
            if let Err(err) = store.set_bool(KEY_BELL_NOTIFICATIONS, clamped.bell_notifications) {
                log::warn!("preferences: failed to persist bell notifications: {err}");
            }
            if let Err(err) = store.set_bool(KEY_TOUCH_FEEDBACK, clamped.touch_feedback) {
                log::warn!("preferences: failed to persist touch feedback: {err}");
            }
        });
        Ok(clamped)
    }

    async fn save_workbench_prefs(
        &self,
        prefs: WorkbenchPrefs,
    ) -> Result<WorkbenchPrefs, AppFailure> {
        let store = self.store.clone();
        let writes = Arc::clone(&self.workbench_writes);
        let ticket = writes.ticket();
        spawn_blocking(move || writes.write(ticket, || write_workbench(&store, prefs)));
        Ok(prefs)
    }

    async fn save_hint_prefs(&self, prefs: HintPrefs) -> Result<HintPrefs, AppFailure> {
        let store = self.store.clone();
        spawn_blocking(move || {
            if let Err(err) =
                store.set_bool(KEY_HINT_PANE_LONG_PRESS_SEEN, prefs.pane_long_press_seen)
            {
                log::warn!("preferences: failed to persist the long-press hint: {err}");
            }
        });
        Ok(prefs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::settings::domain::entities::{
        DEFAULT_THEME_ID, FONT_SIZE_MAX_PX, FONT_SIZE_MIN_PX,
    };

    #[test]
    fn font_size_bounds_are_the_domains_own_min_and_max() {
        assert_eq!(font_size_bounds(), (FONT_SIZE_MIN_PX, FONT_SIZE_MAX_PX));
    }

    #[test]
    fn cursor_style_keys_round_trip_for_every_variant() {
        for style in CursorStyle::ALL {
            let key = cursor_style_to_key(style);
            assert_eq!(cursor_style_from_key(key), Some(style));
        }
    }

    #[test]
    fn an_unrecognized_cursor_style_key_is_none() {
        assert_eq!(cursor_style_from_key("diamond"), None);
    }

    #[test]
    fn clamp_appearance_keeps_a_downloaded_family_and_clamps_the_size() {
        // A downloaded family is in no compile-time list and must survive the clamp.
        let clamped = clamp_appearance(AppearancePrefs {
            font_family: "FiraCode Nerd Font Mono".to_string(),
            font_size_px: 72,
            cursor_style: CursorStyle::Bar,
            theme_id: DEFAULT_THEME_ID.to_string(),
            pane_gap_px: 12,
            pane_inset_px: 6,
        });
        assert_eq!(
            clamped.font_family, "FiraCode Nerd Font Mono",
            "the family is stored as given"
        );
        assert_eq!(
            clamped.font_size_px, FONT_SIZE_MAX_PX,
            "clamped to the domain's own max"
        );
        assert_eq!(clamped.cursor_style, CursorStyle::Bar, "left alone");
    }

    #[test]
    fn clamp_appearance_clamps_oversized_and_undersized_font_sizes() {
        let over_clamped = clamp_appearance(AppearancePrefs {
            font_family: "JetBrains Mono".to_string(),
            font_size_px: 30,
            cursor_style: CursorStyle::Block,
            theme_id: DEFAULT_THEME_ID.to_string(),
            pane_gap_px: 12,
            pane_inset_px: 6,
        });
        assert_eq!(
            over_clamped.font_size_px, FONT_SIZE_MAX_PX,
            "clamped to the domain's max"
        );

        let under_clamped = clamp_appearance(AppearancePrefs {
            font_family: "JetBrains Mono".to_string(),
            font_size_px: 6,
            cursor_style: CursorStyle::Block,
            theme_id: DEFAULT_THEME_ID.to_string(),
            pane_gap_px: 12,
            pane_inset_px: 6,
        });
        assert_eq!(
            under_clamped.font_size_px, FONT_SIZE_MIN_PX,
            "clamped to the domain's min"
        );
    }

    #[test]
    fn clamp_appearance_replaces_an_empty_family_with_the_shipped_default() {
        for blank in ["", "   "] {
            let clamped = clamp_appearance(AppearancePrefs {
                font_family: blank.to_string(),
                font_size_px: 11,
                cursor_style: CursorStyle::Underline,
                theme_id: DEFAULT_THEME_ID.to_string(),
                pane_gap_px: 12,
                pane_inset_px: 6,
            });
            assert_eq!(
                clamped.font_family,
                Preferences::defaults().appearance.font_family
            );
            assert_eq!(clamped.font_size_px, 11);
        }
    }

    fn over(store: &SharedPreferences) -> PrefsRepository {
        PrefsRepository::over_store_for_tests(store.clone())
    }

    fn loaded_theme_id(store: &SharedPreferences) -> String {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a current-thread runtime")
            .block_on(over(store).load_preferences())
            .expect("loading never fails")
            .appearance
            .theme_id
    }

    #[test]
    fn a_saved_theme_reads_back_through_the_load_and_the_launch_read() {
        let store = SharedPreferences::in_memory();
        write_theme_id(&store, "dracula".to_string());

        assert_eq!(store.get_string(KEY_THEME_ID).as_deref(), Some("dracula"));
        assert_eq!(loaded_theme_id(&store), "dracula");
        assert_eq!(over(&store).stored_theme_id(), "dracula");
    }

    #[test]
    fn a_missing_or_blank_theme_reads_as_the_default() {
        let missing = SharedPreferences::in_memory();
        assert_eq!(loaded_theme_id(&missing), DEFAULT_THEME_ID);
        assert_eq!(over(&missing).stored_theme_id(), DEFAULT_THEME_ID);

        for blank in ["", "  "] {
            let store = SharedPreferences::in_memory();
            store
                .set_string(KEY_THEME_ID, blank)
                .expect("in-memory write");
            assert_eq!(loaded_theme_id(&store), DEFAULT_THEME_ID, "{blank:?}");
            assert_eq!(
                over(&store).stored_theme_id(),
                DEFAULT_THEME_ID,
                "{blank:?}"
            );
        }
    }

    #[test]
    fn an_unknown_theme_is_kept_as_stored() {
        let store = SharedPreferences::in_memory();
        store
            .set_string(KEY_THEME_ID, "retired-scheme")
            .expect("in-memory write");

        assert_eq!(loaded_theme_id(&store), "retired-scheme");
        assert_eq!(
            store.get_string(KEY_THEME_ID).as_deref(),
            Some("retired-scheme"),
            "reading never rewrites it"
        );
    }

    /// The savers persist on `frust::spawn_blocking`'s pool, which needs the reactive runtime.
    fn save_through_the_repository<T>(save: impl std::future::Future<Output = T>) -> T {
        frust_reactive::ReactiveRuntime::init(std::sync::Arc::new(|| {}));
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a current-thread runtime")
            .block_on(save)
    }

    fn await_write(what: &str, landed: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !landed() {
            assert!(std::time::Instant::now() < deadline, "{what} never landed");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn an_appearance_save_carrying_another_theme_leaves_the_stored_theme_untouched() {
        let store = SharedPreferences::in_memory();
        store
            .set_string(KEY_THEME_ID, "gruvbox-dark")
            .expect("in-memory write");

        let saved = save_through_the_repository(over(&store).save_appearance(AppearancePrefs {
            font_family: "Space Mono".to_string(),
            font_size_px: 14,
            cursor_style: CursorStyle::Bar,
            theme_id: DEFAULT_THEME_ID.to_string(),
            pane_gap_px: 12,
            pane_inset_px: 6,
        }))
        .expect("saving never fails");
        await_write("the cursor style", || {
            store.get_string(KEY_CURSOR_STYLE).as_deref() == Some(CursorStyle::Bar.label())
        });

        assert_eq!(
            saved.theme_id, "gruvbox-dark",
            "the returned theme is the stored one"
        );
        assert_eq!(
            store.get_string(KEY_THEME_ID).as_deref(),
            Some("gruvbox-dark")
        );
        assert_eq!(
            store.get_string(KEY_FONT_FAMILY).as_deref(),
            Some("Space Mono")
        );
        assert_eq!(store.get_i64(KEY_FONT_SIZE), Some(14));
    }

    #[test]
    fn a_theme_save_leaves_the_font_and_cursor_keys_untouched() {
        let store = SharedPreferences::in_memory();
        write_appearance(
            &store,
            AppearancePrefs {
                font_family: "Space Mono".to_string(),
                font_size_px: 14,
                cursor_style: CursorStyle::Bar,
                ..Preferences::defaults().appearance
            },
        );

        let saved = save_through_the_repository(over(&store).save_theme_id("dracula".to_string()))
            .expect("saving never fails");
        await_write("the theme", || {
            store.get_string(KEY_THEME_ID).as_deref() == Some("dracula")
        });

        assert_eq!(saved, "dracula");
        assert_eq!(
            store.get_string(KEY_FONT_FAMILY).as_deref(),
            Some("Space Mono")
        );
        assert_eq!(store.get_i64(KEY_FONT_SIZE), Some(14));
        assert_eq!(
            store.get_string(KEY_CURSOR_STYLE).as_deref(),
            Some(CursorStyle::Bar.label())
        );
    }

    #[test]
    fn clamp_appearance_keeps_an_unknown_theme_and_defaults_a_blank_one() {
        let unknown = clamp_appearance(AppearancePrefs {
            theme_id: "retired-scheme".to_string(),
            ..Preferences::defaults().appearance
        });
        assert_eq!(unknown.theme_id, "retired-scheme");

        let blank = clamp_appearance(AppearancePrefs {
            theme_id: " ".to_string(),
            ..Preferences::defaults().appearance
        });
        assert_eq!(blank.theme_id, DEFAULT_THEME_ID);
    }

    #[test]
    fn a_store_from_before_the_pane_gap_loads_the_design_gap() {
        let store = SharedPreferences::in_memory();
        store.set_i64(KEY_FONT_SIZE, 14).expect("in-memory write");
        let loaded = save_through_the_repository(over(&store).load_preferences())
            .expect("loading never fails");
        assert_eq!(loaded.appearance.font_size_px, 14);
        assert_eq!(loaded.appearance.pane_gap_px, 12);
    }

    #[test]
    fn a_stored_pane_gap_past_the_cap_loads_as_the_cap() {
        let store = SharedPreferences::in_memory();
        store.set_i64(KEY_PANE_GAP, 500).expect("in-memory write");
        let loaded = save_through_the_repository(over(&store).load_preferences())
            .expect("loading never fails");
        assert_eq!(loaded.appearance.pane_gap_px, PANE_GAP_MAX_PX);
    }

    #[test]
    fn a_store_without_the_pane_inset_loads_six_and_keeps_its_gap() {
        let store = SharedPreferences::in_memory();
        store.set_i64(KEY_PANE_GAP, 20).expect("in-memory write");
        let loaded = save_through_the_repository(over(&store).load_preferences())
            .expect("loading never fails");
        assert_eq!(loaded.appearance.pane_inset_px, 6);
        assert_eq!(loaded.appearance.pane_gap_px, 20);
    }

    #[test]
    fn a_pane_inset_past_the_cap_loads_and_saves_as_the_cap() {
        let store = SharedPreferences::in_memory();
        store.set_i64(KEY_PANE_INSET, 500).expect("in-memory write");
        let loaded = save_through_the_repository(over(&store).load_preferences())
            .expect("loading never fails");
        assert_eq!(loaded.appearance.pane_inset_px, PANE_INSET_MAX_PX);

        let clamped = clamp_appearance(AppearancePrefs {
            pane_inset_px: 500,
            ..Preferences::defaults().appearance
        });
        assert_eq!(clamped.pane_inset_px, PANE_INSET_MAX_PX);
    }

    #[test]
    fn the_pane_gap_and_inset_round_trip_apart() {
        let store = SharedPreferences::in_memory();
        for (pane_gap_px, pane_inset_px) in [(12, 20), (4, 20), (4, 0)] {
            let edited = AppearancePrefs {
                pane_gap_px,
                pane_inset_px,
                ..Preferences::defaults().appearance
            };
            save_through_the_repository(over(&store).save_appearance(edited.clone()))
                .expect("saving never fails");
            await_write("the inset", || {
                store.get_i64(KEY_PANE_GAP) == Some(i64::from(pane_gap_px))
                    && store.get_i64(KEY_PANE_INSET) == Some(i64::from(pane_inset_px))
            });
            let loaded = save_through_the_repository(over(&store).load_preferences())
                .expect("loading never fails");
            assert_eq!(loaded.appearance, edited);
        }
    }

    #[test]
    fn rail_keys_load_old_values_and_write_only_the_two_new_ones() {
        assert_eq!(rail_from_key("expanded"), Some(RailState::Shown));
        assert_eq!(rail_from_key("strip"), Some(RailState::Shown));
        assert_eq!(rail_from_key("hidden"), Some(RailState::Hidden));
        assert_eq!(rail_from_key("floating"), None);
        assert_eq!(rail_to_key(RailState::Shown), "expanded");
        assert_eq!(rail_to_key(RailState::Hidden), "hidden");
    }

    #[test]
    fn a_stored_strip_is_rewritten_as_expanded_on_the_next_save() {
        let store = SharedPreferences::in_memory();
        store
            .set_string(KEY_WORKBENCH_RAIL_LANDSCAPE, "strip")
            .expect("in-memory write");
        write_workbench(&store, read_workbench(&store));
        assert_eq!(
            store.get_string(KEY_WORKBENCH_RAIL_LANDSCAPE).as_deref(),
            Some("expanded")
        );
    }

    #[test]
    fn workbench_prefs_round_trip_through_the_codec() {
        let store = SharedPreferences::in_memory();
        let prefs = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Hidden, RailState::Shown),
            ..WorkbenchPrefs::default()
        };
        write_workbench(&store, prefs);
        assert_eq!(read_workbench(&store), prefs);

        let off = WorkbenchPrefs {
            show_all_panes: false,
            ..prefs
        };
        write_workbench(&store, off);
        assert_eq!(read_workbench(&store), off);
    }

    #[test]
    fn a_store_from_the_previous_version_loads_the_workbench_defaults() {
        let store = SharedPreferences::in_memory();
        write_appearance(
            &store,
            AppearancePrefs {
                font_size_px: 14,
                ..Preferences::defaults().appearance
            },
        );
        let loaded = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a current-thread runtime")
            .block_on(over(&store).load_preferences())
            .expect("loading never fails");

        assert_eq!(loaded.workbench, WorkbenchPrefs::default());
        assert_eq!(loaded.appearance.font_size_px, 14);
    }

    #[test]
    fn an_unreadable_workbench_value_falls_back_per_field() {
        let store = SharedPreferences::in_memory();
        store
            .set_string(KEY_WORKBENCH_ENABLED, "yes")
            .expect("in-memory write");
        store
            .set_string(KEY_WORKBENCH_RAIL_LANDSCAPE, "floating")
            .expect("in-memory write");
        store
            .set_string(KEY_WORKBENCH_RAIL_PORTRAIT, "strip")
            .expect("in-memory write");

        let read = read_workbench(&store);
        assert!(!read.enabled);
        assert_eq!(read.rail.landscape, RailState::Shown);
        assert_eq!(read.rail.portrait, RailState::Shown);
        assert!(read.show_all_panes, "a store without the field keeps it on");
    }

    #[test]
    fn saving_workbench_prefs_persists_through_the_repository() {
        let store = SharedPreferences::in_memory();
        let prefs = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Hidden, RailState::Shown),
            ..WorkbenchPrefs::default()
        };
        let saved = save_through_the_repository(over(&store).save_workbench_prefs(prefs))
            .expect("saving never fails");
        await_write("the portrait rail", || {
            store.get_string(KEY_WORKBENCH_RAIL_PORTRAIT).as_deref() == Some("expanded")
        });
        await_write("the switch", || {
            store.get_bool(KEY_WORKBENCH_ENABLED) == Some(true)
        });
        await_write("the landscape rail", || {
            store.get_string(KEY_WORKBENCH_RAIL_LANDSCAPE).as_deref() == Some("hidden")
        });
        assert_eq!(saved, prefs);
        assert_eq!(read_workbench(&store), prefs);
    }

    #[test]
    fn workbench_writes_land_in_call_order_even_when_the_jobs_run_reversed() {
        let store = SharedPreferences::in_memory();
        let writes = WorkbenchWrites::default();
        let first = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Shown, RailState::Hidden),
            ..WorkbenchPrefs::default()
        };
        let second = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
            ..WorkbenchPrefs::default()
        };
        let (a, b) = (writes.ticket(), writes.ticket());
        writes.write(b, || write_workbench(&store, second));
        writes.write(a, || write_workbench(&store, first));
        assert_eq!(read_workbench(&store), second, "the older save is dropped");
    }

    #[test]
    fn clamp_poll_floors_layout_refresh_at_one_second() {
        let clamped = clamp_poll(PollPrefs {
            layout_refresh_secs: 0,
            bell_notifications: false,
            touch_feedback: true,
        });
        assert_eq!(clamped.layout_refresh_secs, MIN_LAYOUT_REFRESH_SECS);
        assert!(!clamped.bell_notifications, "left alone");
    }

    #[test]
    fn clamp_poll_leaves_an_already_valid_interval_alone() {
        let clamped = clamp_poll(PollPrefs {
            layout_refresh_secs: 10,
            bell_notifications: true,
            touch_feedback: true,
        });
        assert_eq!(clamped.layout_refresh_secs, 10);
    }
}
