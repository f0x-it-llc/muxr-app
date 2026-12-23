//! The workbench's commands: one registry of id, label, chord, group and enabled rule, and the
//! [`Runner`] that carries one out. The frame binds every chord globally; a focused terminal
//! still answers the keys it takes (every Ctrl chord and any named key with a modifier) first.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use clean_signals::UseCase;
use frust::{GetUntracked, Set, Update, spawn_local};

use crate::features::settings::di::SharedPreferencesRepository;
use crate::features::settings::domain::entities::{Orientation, RailMemory, WorkbenchPrefs};
use crate::features::settings::domain::use_cases::UpdateWorkbenchPrefs;
use crate::features::terminal::di::{TerminalCommand, run_terminal_command, terminal_facts};
use crate::responsive::WidthBand;
use crate::routes::{Nav, is_empty_stage};

use super::mode::{self, StageMode, mode_of};
use super::presentation::WorkbenchPrefsHandle;
use super::shell::{WorkbenchUi, resumable_terminal};
use super::stage::mirrored_panes;
use super::state::{empty_stage_rail, shown_rail, toggle_focus, toggle_navigator};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    GoToAnything,
    FilterSessions,
    ToggleNavigator,
    Focus,
    Map,
    Monitor,
    Settings,
    NewTab,
    SplitRight,
    SplitDown,
    ZoomPane,
    FloatPane,
    ClosePane,
    NextPane,
    PreviousPane,
    /// One-based.
    Tab(u8),
    Inspector,
    Detach,
    RenameSession,
    RenameTab,
    ToggleKeyBar,
    Immersive,
    ShowAllPanes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Navigate,
    Panes,
    Tabs,
    Session,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Navigate, Group::Panes, Group::Tabs, Group::Session];

    pub fn name(self) -> &'static str {
        match self {
            Group::Navigate => "navigate",
            Group::Panes => "panes",
            Group::Tabs => "tabs",
            Group::Session => "session",
        }
    }
}

/// What decides whether a command may run right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandContext {
    pub mode: Option<StageMode>,
    /// A terminal is mounted with a live session.
    pub has_session: bool,
    pub read_only: bool,
    /// herdr and rex show one pane per attach: no zoom, no float.
    pub pane_attached: bool,
    pub has_pane: bool,
}

impl CommandContext {
    /// The session stage with a live terminal.
    fn live(&self) -> bool {
        self.has_session && self.mode == Some(StageMode::Session)
    }
}

pub struct Command {
    pub id: CommandId,
    pub label: &'static str,
    /// Frust chord syntax.
    pub chord: Option<&'static str>,
    pub group: Group,
    pub enabled: fn(&CommandContext) -> bool,
}

fn always(_: &CommandContext) -> bool {
    true
}

fn in_session(ctx: &CommandContext) -> bool {
    ctx.live()
}

fn on_pane(ctx: &CommandContext) -> bool {
    ctx.live() && ctx.has_pane
}

fn mutates_session(ctx: &CommandContext) -> bool {
    ctx.live() && !ctx.read_only
}

fn mutates_pane(ctx: &CommandContext) -> bool {
    on_pane(ctx) && !ctx.read_only
}

fn mutates_layout(ctx: &CommandContext) -> bool {
    mutates_pane(ctx) && !ctx.pane_attached
}

thread_local! {
    /// Set by [`Runner::context`]: the mounted stage mirrors panes, so zoom is its own view.
    static LOCAL_ZOOM: Cell<bool> = const { Cell::new(false) };
}

/// A server zoom, or the stage's own over its mirrors, which sends nothing.
fn zooms(ctx: &CommandContext) -> bool {
    mutates_layout(ctx) || (on_pane(ctx) && ctx.pane_attached && LOCAL_ZOOM.get())
}

macro_rules! command {
    ($id:expr, $label:expr, $chord:expr, $group:ident, $enabled:expr) => {
        Command {
            id: $id,
            label: $label,
            chord: Some($chord),
            group: Group::$group,
            enabled: $enabled,
        }
    };
}

macro_rules! tab_command {
    ($n:expr, $label:expr, $chord:expr) => {
        command!(CommandId::Tab($n), $label, $chord, Tabs, in_session)
    };
}

macro_rules! unbound {
    ($id:expr, $label:expr, $group:ident, $enabled:expr) => {
        Command {
            id: $id,
            label: $label,
            chord: None,
            group: Group::$group,
            enabled: $enabled,
        }
    };
}

/// Shift on `\` reads as `|` on a keyboard, and a chord ignores Shift on a symbol key, so focus
/// is bound to `Mod+|`: `Mod+Shift+\` would be the same chord as the navigator toggle.
pub static COMMANDS: &[Command] = &[
    command!(
        CommandId::GoToAnything,
        "Go to anything",
        "Mod+K",
        Navigate,
        always
    ),
    command!(
        CommandId::FilterSessions,
        "Filter sessions",
        "Mod+P",
        Navigate,
        always
    ),
    command!(
        CommandId::ToggleNavigator,
        "Toggle navigator",
        "Mod+\\",
        Navigate,
        always
    ),
    command!(
        CommandId::Focus,
        "Focus (hide rail)",
        "Mod+|",
        Navigate,
        always
    ),
    command!(CommandId::Map, "Map", "Mod+Shift+M", Navigate, always),
    command!(CommandId::Monitor, "Monitor", "Mod+Alt+M", Navigate, always),
    command!(CommandId::Settings, "Settings", "Mod+,", Navigate, always),
    command!(
        CommandId::SplitRight,
        "Split right",
        "Mod+D",
        Panes,
        mutates_pane
    ),
    command!(
        CommandId::SplitDown,
        "Split down",
        "Mod+Shift+D",
        Panes,
        mutates_pane
    ),
    command!(
        CommandId::ZoomPane,
        "Zoom pane",
        "Mod+Shift+Enter",
        Panes,
        zooms
    ),
    command!(
        CommandId::FloatPane,
        "Float pane",
        "Mod+Shift+F",
        Panes,
        mutates_layout
    ),
    command!(
        CommandId::ClosePane,
        "Close pane",
        "Mod+W",
        Panes,
        mutates_pane
    ),
    command!(CommandId::NextPane, "Next pane", "Mod+]", Panes, on_pane),
    command!(
        CommandId::PreviousPane,
        "Previous pane",
        "Mod+[",
        Panes,
        on_pane
    ),
    command!(CommandId::NewTab, "New tab", "Mod+T", Tabs, mutates_session),
    tab_command!(1, "Tab 1", "Mod+1"),
    tab_command!(2, "Tab 2", "Mod+2"),
    tab_command!(3, "Tab 3", "Mod+3"),
    tab_command!(4, "Tab 4", "Mod+4"),
    tab_command!(5, "Tab 5", "Mod+5"),
    tab_command!(6, "Tab 6", "Mod+6"),
    tab_command!(7, "Tab 7", "Mod+7"),
    tab_command!(8, "Tab 8", "Mod+8"),
    tab_command!(9, "Tab 9", "Mod+9"),
    command!(
        CommandId::Inspector,
        "Inspector",
        "Mod+I",
        Session,
        in_session
    ),
    command!(
        CommandId::Detach,
        "Detach",
        "Mod+Shift+E",
        Session,
        in_session
    ),
    command!(
        CommandId::RenameSession,
        "Rename session",
        "Mod+R",
        Session,
        mutates_session
    ),
    unbound!(CommandId::RenameTab, "Rename tab", Tabs, mutates_session),
    unbound!(CommandId::ToggleKeyBar, "Key bar", Session, in_session),
    unbound!(CommandId::Immersive, "Immersive", Session, in_session),
    unbound!(CommandId::ShowAllPanes, "Show all panes", Panes, in_session),
];

pub fn command(id: CommandId) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.id == id)
}

/// Carries commands out. Built when the frame is, so a press handler resolves nothing itself.
pub struct Runner {
    nav: Nav,
    ui: WorkbenchUi,
    prefs: WorkbenchPrefsHandle,
    store: SharedPreferencesRepository,
    /// Written by the rail's layout, so a rotation is seen without a rebuild.
    orientation: Rc<Cell<Orientation>>,
    /// Written by the frame's build with the window's band: the Collapsed band has a drawer, not a rail.
    band: Rc<Cell<WidthBand>>,
    /// Counts preference changes; only the newest one's save may republish.
    rail_saves: Rc<Cell<u64>>,
}

impl Runner {
    pub fn new(
        nav: Nav,
        ui: WorkbenchUi,
        prefs: WorkbenchPrefsHandle,
        store: SharedPreferencesRepository,
        orientation: Rc<Cell<Orientation>>,
        band: Rc<Cell<WidthBand>>,
    ) -> Runner {
        Runner {
            nav,
            ui,
            prefs,
            store,
            orientation,
            band,
            rail_saves: Rc::new(Cell::new(0)),
        }
    }

    pub fn context(&self) -> CommandContext {
        let mode = mode_of(&self.nav.route_observer().path());
        let facts = terminal_facts();
        let pane_attached = facts.is_some_and(|facts| facts.pane_attached);
        LOCAL_ZOOM.set(mirrored_panes(pane_attached, self.prefs()).is_some());
        match facts {
            Some(facts) => CommandContext {
                mode,
                has_session: true,
                read_only: facts.read_only,
                pane_attached: facts.pane_attached,
                has_pane: facts.has_pane,
            },
            None => CommandContext {
                mode,
                has_session: false,
                read_only: false,
                pane_attached: false,
                has_pane: false,
            },
        }
    }

    pub fn ui(&self) -> WorkbenchUi {
        self.ui
    }

    /// The live workbench preference.
    pub fn prefs(&self) -> WorkbenchPrefs {
        self.prefs.get_untracked()
    }

    pub fn enabled_in(&self, id: CommandId, ctx: &CommandContext) -> bool {
        command(id).is_some_and(|command| (command.enabled)(ctx))
    }

    /// Whether the command was enabled and ran.
    pub fn run(&self, id: CommandId) -> bool {
        let Some(command) = command(id) else {
            return false;
        };
        let ctx = self.context();
        if !(command.enabled)(&ctx) {
            return false;
        }
        match id {
            CommandId::GoToAnything => self.ui.palette_open.set(true),
            CommandId::FilterSessions => self.ui.filter_focus_requests.update(|n| *n += 1),
            CommandId::Inspector => self.ui.inspector_open.update(|open| *open = !*open),
            CommandId::ToggleNavigator if self.band.get() == WidthBand::Collapsed => {
                self.ui.toggle_overlay();
            }
            CommandId::ToggleNavigator => self.update_rail(toggle_navigator),
            CommandId::Focus => self.update_rail(toggle_focus),
            CommandId::Map => self.go(StageMode::Map, &ctx),
            CommandId::Monitor => self.go(StageMode::Monitor, &ctx),
            CommandId::Settings => self.go(StageMode::Settings, &ctx),
            CommandId::NewTab => return run_terminal_command(TerminalCommand::NewTab),
            CommandId::SplitRight => return run_terminal_command(TerminalCommand::SplitRight),
            CommandId::SplitDown => return run_terminal_command(TerminalCommand::SplitDown),
            CommandId::ZoomPane => return run_terminal_command(TerminalCommand::ZoomPane),
            CommandId::FloatPane => return run_terminal_command(TerminalCommand::FloatPane),
            CommandId::ClosePane => return run_terminal_command(TerminalCommand::ClosePane),
            CommandId::NextPane => return run_terminal_command(TerminalCommand::NextPane),
            CommandId::PreviousPane => {
                return run_terminal_command(TerminalCommand::PreviousPane);
            }
            CommandId::Tab(n) => {
                return run_terminal_command(TerminalCommand::GoToTab(usize::from(n)));
            }
            CommandId::Detach => return run_terminal_command(TerminalCommand::Detach),
            CommandId::RenameSession => {
                return run_terminal_command(TerminalCommand::RenameSession);
            }
            CommandId::RenameTab => return run_terminal_command(TerminalCommand::RenameActiveTab),
            CommandId::ToggleKeyBar => return run_terminal_command(TerminalCommand::ToggleKeyBar),
            CommandId::Immersive => {
                return run_terminal_command(TerminalCommand::ToggleImmersive);
            }
            CommandId::ShowAllPanes => self.toggle_show_all_panes(),
        }
        true
    }

    /// Through [`mode::go`]: a `go` would re-place the shell, remounting the frame and its navigator
    /// source, and a push would stack one leaf on another.
    fn go(&self, mode: StageMode, ctx: &CommandContext) {
        mode::go(&self.nav, mode, ctx.has_session, resumable_terminal());
    }

    /// The new rail applies at once; the store catches up, and what it answers is the live value.
    fn update_rail(&self, change: fn(RailMemory, Orientation) -> RailMemory) {
        let current = self.prefs.get_untracked();
        let orientation = self.orientation.get();
        // A revealed Strip reads as Expanded, and so does any rail on the empty stage: the change
        // starts from what the user sees.
        let mut seen = shown_rail(
            current.rail.get(orientation),
            self.ui.rail_revealed.get_untracked(),
        );
        let here = self.nav.route_observer().current();
        if here.as_ref().is_some_and(is_empty_stage) && self.band.get() == WidthBand::Full {
            let folded = self.ui.empty_stage_folded;
            seen = empty_stage_rail(seen, WidthBand::Full, folded.get_untracked());
            folded.set(true);
        }
        let next = WorkbenchPrefs {
            rail: change(current.rail.with(orientation, seen), orientation),
            ..current
        };
        self.ui.rail_revealed.set(false);
        self.ui.close_overlay();
        self.save_prefs(next);
    }

    fn toggle_show_all_panes(&self) {
        let current = self.prefs.get_untracked();
        self.save_prefs(WorkbenchPrefs {
            show_all_panes: !current.show_all_panes,
            ..current
        });
    }

    fn save_prefs(&self, next: WorkbenchPrefs) {
        self.prefs.publish(next);
        let save = UpdateWorkbenchPrefs::new(Arc::clone(&self.store));
        let live = self.prefs;
        let saves = Rc::clone(&self.rail_saves);
        let ticket = saves.get() + 1;
        saves.set(ticket);
        spawn_local(async move {
            save_rail(&save, next, ticket, &saves, |stored| live.publish(stored)).await;
        });
    }
}

/// Republishes what the store answered only while `ticket` is still the newest change, so a slow
/// answer to an older save never takes the live preference backwards.
async fn save_rail(
    save: &UpdateWorkbenchPrefs,
    next: WorkbenchPrefs,
    ticket: u64,
    latest: &Cell<u64>,
    publish: impl FnOnce(WorkbenchPrefs),
) {
    match save.execute(next).await {
        Ok(stored) if latest.get() == ticket => publish(stored),
        Ok(_) => {}
        Err(err) => log::warn!("workbench: the preference was not saved: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frust::Chord;

    #[test]
    fn a_late_answer_to_an_older_rail_save_never_republishes() {
        use crate::features::settings::di::MockPreferencesRepository;
        use crate::features::settings::domain::entities::RailState;

        let shared: SharedPreferencesRepository = Arc::new(MockPreferencesRepository::seeded());
        let save = UpdateWorkbenchPrefs::new(shared);
        let first = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Strip, RailState::Hidden),
            ..WorkbenchPrefs::default()
        };
        let second = WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
            ..WorkbenchPrefs::default()
        };
        let latest = Cell::new(2);
        let live = Cell::new(second);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a current-thread runtime");
        runtime.block_on(async {
            // The second change answers first; the first answers late and must not republish.
            save_rail(&save, second, 2, &latest, |stored| live.set(stored)).await;
            save_rail(&save, first, 1, &latest, |stored| live.set(stored)).await;
        });
        assert_eq!(live.get(), second);
    }

    fn ctx() -> CommandContext {
        CommandContext {
            mode: Some(StageMode::Session),
            has_session: true,
            read_only: false,
            pane_attached: false,
            has_pane: true,
        }
    }

    fn enabled(id: CommandId, ctx: &CommandContext) -> bool {
        (command(id).expect("registered").enabled)(ctx)
    }

    #[test]
    fn no_two_commands_share_an_id_or_a_chord() {
        for (i, a) in COMMANDS.iter().enumerate() {
            for b in &COMMANDS[i + 1..] {
                assert_ne!(a.id, b.id, "{}", a.label);
                if let (Some(x), Some(y)) = (a.chord, b.chord) {
                    assert_ne!(
                        Chord::parse(x).expect("parses"),
                        Chord::parse(y).expect("parses"),
                        "{} and {} collide",
                        a.label,
                        b.label
                    );
                }
            }
        }
    }

    #[test]
    fn every_chord_parses_and_every_group_is_one_of_the_four() {
        for command in COMMANDS {
            if let Some(chord) = command.chord {
                assert!(Chord::parse(chord).is_ok(), "{chord}");
            }
            assert!(Group::ALL.contains(&command.group));
        }
        let names: Vec<_> = Group::ALL.map(Group::name).to_vec();
        assert_eq!(names, ["navigate", "panes", "tabs", "session"]);
    }

    #[test]
    fn tabs_one_to_nine_are_registered() {
        for n in 1..=9u8 {
            assert!(command(CommandId::Tab(n)).is_some(), "tab {n}");
        }
    }

    #[test]
    fn a_live_session_enables_every_pane_tab_and_session_command() {
        let ctx = ctx();
        for command in COMMANDS {
            assert!((command.enabled)(&ctx), "{}", command.label);
        }
    }

    #[test]
    fn read_only_turns_off_what_mutates_and_keeps_what_navigates() {
        let ctx = CommandContext {
            read_only: true,
            ..ctx()
        };
        for id in [
            CommandId::SplitRight,
            CommandId::SplitDown,
            CommandId::ClosePane,
            CommandId::ZoomPane,
            CommandId::FloatPane,
            CommandId::NewTab,
            CommandId::RenameSession,
        ] {
            assert!(!enabled(id, &ctx), "{id:?}");
        }
        for id in [
            CommandId::NextPane,
            CommandId::PreviousPane,
            CommandId::Tab(2),
            CommandId::Detach,
            CommandId::Map,
        ] {
            assert!(enabled(id, &ctx), "{id:?}");
        }
    }

    #[test]
    fn a_pane_attached_backend_has_no_zoom_or_float() {
        let ctx = CommandContext {
            pane_attached: true,
            ..ctx()
        };
        assert!(!enabled(CommandId::ZoomPane, &ctx));
        assert!(!enabled(CommandId::FloatPane, &ctx));
        assert!(enabled(CommandId::SplitRight, &ctx));
        assert!(enabled(CommandId::ClosePane, &ctx));
    }

    #[test]
    fn without_a_session_only_the_navigate_commands_run() {
        let ctx = CommandContext {
            has_session: false,
            has_pane: false,
            ..ctx()
        };
        for command in COMMANDS {
            assert_eq!(
                (command.enabled)(&ctx),
                command.group == Group::Navigate,
                "{}",
                command.label
            );
        }
    }

    #[test]
    fn on_the_map_the_pane_and_tab_commands_are_off() {
        let ctx = CommandContext {
            mode: Some(StageMode::Map),
            ..ctx()
        };
        for command in COMMANDS {
            assert_eq!(
                (command.enabled)(&ctx),
                command.group == Group::Navigate,
                "{}",
                command.label
            );
        }
    }

    #[test]
    fn with_no_pane_in_front_the_pane_commands_are_off() {
        let ctx = CommandContext {
            has_pane: false,
            ..ctx()
        };
        assert!(!enabled(CommandId::SplitRight, &ctx));
        assert!(!enabled(CommandId::NextPane, &ctx));
        assert!(enabled(CommandId::Tab(1), &ctx));
    }
}
