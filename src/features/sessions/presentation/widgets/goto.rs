//! The phone's Go to sheet, and the switch it may leave waiting for another server's list.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use frust::{
    Axis, ButtonStyle, Component, CrossAxisAlignment, Either, FlexView, Get, GetUntracked,
    SizedBox, View, any, button, column, component, container, flexible, inflexible, scroll_view,
    semantics, spawn_local, text,
};
use frust_glyph::{glyph_search_field, section_header};

use crate::agents::AgentStatus;
use crate::connection::{ConnectionController, host_of};
use crate::features::attention::di::AttentionController;
use crate::features::servers::di::{
    LastSeenHandle, ReconnectBanner, ServersSwitcherController, SwitchGate, use_last_seen,
};
use crate::features::servers::domain::entities::FaceKind;
use crate::features::sessions::di::ShellSessions;
use crate::features::sessions::domain::goto::{
    Connected, GotoServer, Row, SectionKind, Target, build_goto,
};
use crate::features::sessions::domain::home::build_home;
use crate::ui::agent_marks::status_dot;
use crate::ui::feedback;
use crate::ui::list_row::list_row;
use crate::ui::paint::RADIUS_FULL;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_sheet};
use crate::ui::spacing;

use super::super::pages::Actions;
use super::{dialing_host, open_needs_you_sheet, shell_responsive, shell_window_metrics};

const PLACEHOLDER: &str = "Session, tab, pane or server";
const CANCEL: &str = "Cancel";
const NO_MATCHES: &str = "No matches";
const ROW_HEIGHT: f64 = 52.0;
const TITLE_SIZE: f32 = 14.0;
const NOTE_SIZE: f32 = 11.5;
const FIELD_HEIGHT: f64 = 44.0;
const FIELD_RADIUS: f64 = 12.0;
const FIELD_TEXT: f32 = 14.0;
const MARK_SLOT: f64 = 14.0;
const DOT: f64 = 8.0;
/// Glyph's handle strip and `ui::sheet`'s foot padding.
const HANDLE_STRIP: f64 = 44.0;
const SHEET_FOOT: f64 = 20.0;
const FALLBACK_HEIGHT: f64 = 600.0;

/// A session on another server, to attach once that server's list arrives.
struct Pending {
    endpoint: String,
    session: String,
    /// The switcher's seed and failed dials as the switch was asked for.
    seed: u64,
    held_failures: u64,
    seeded: bool,
    dialed: bool,
    /// The list's stamp when the server first answered; a later one is its own list.
    stamp: Option<u64>,
    /// The shallowest page stack seen since: deeper means the user opened something else.
    rest: usize,
}

#[derive(Clone, Default)]
pub(in crate::features::sessions::presentation) struct GotoSwitch(Rc<RefCell<Option<Pending>>>);

impl GotoSwitch {
    pub(in crate::features::sessions::presentation) fn cancel(&self) {
        self.0.borrow_mut().take();
    }

    /// Switches as the server sheet does; a paywall or an add-server page ends the wait.
    fn begin(
        &self,
        switcher: &Arc<ServersSwitcherController>,
        gate: &SwitchGate,
        endpoint: String,
        session: String,
    ) {
        *self.0.borrow_mut() = Some(Pending {
            endpoint: endpoint.clone(),
            session,
            seed: switcher.seed.get_untracked().map_or(0, |s| s.generation),
            held_failures: switcher.held_failures.get_untracked(),
            seeded: false,
            dialed: false,
            stamp: None,
            rest: usize::MAX,
        });
        let mut gate = gate.clone();
        let (waiting, paywall) = (self.clone(), Rc::clone(&gate.paywall));
        gate.paywall = Rc::new(move |retry| {
            waiting.cancel();
            paywall(retry);
        });
        let (waiting, add_server) = (self.clone(), Rc::clone(&gate.add_server));
        gate.add_server = Rc::new(move |endpoint| {
            waiting.cancel();
            add_server(endpoint);
        });
        switcher.select_endpoint(endpoint, &gate);
    }

    /// Run by every page build: attaches when the list is in, or gives the wait up.
    pub(in crate::features::sessions::presentation) fn follow(
        &self,
        actions: &Actions,
        connection: &ConnectionController,
        switcher: Option<&ServersSwitcherController>,
        depth: usize,
    ) {
        let mut slot = self.0.borrow_mut();
        let (Some(pending), Some(switcher)) = (slot.as_mut(), switcher) else {
            return;
        };
        pending.rest = pending.rest.min(depth);
        let busy = switcher.busy.get();
        let seed = switcher.seed.get().filter(|s| s.generation > pending.seed);
        let banner = switcher.banner.get();
        let live = connection.connected.get()
            && connection
                .server_info
                .get()
                .is_some_and(|info| info.endpoint == pending.endpoint);
        let elsewhere = busy.as_ref().is_some_and(|at| *at != pending.endpoint)
            || seed
                .as_ref()
                .is_some_and(|s| s.endpoint != pending.endpoint);
        pending.seeded |= seed.is_some();
        // A dial the keyring prompt ended: the claim is gone with nothing to show for it.
        let abandoned = pending.dialed && busy.is_none() && !pending.seeded && !live;
        pending.dialed |= busy.is_some();
        let failed = switcher.held_failures.get() != pending.held_failures
            || pending.seeded && matches!(banner, Some(ReconnectBanner::Failed { .. }));
        let left = shell_responsive().is_tablet()
            || depth > pending.rest
            || !actions.app_nav.on_sessions();
        if left || elsewhere || abandoned || failed {
            slot.take();
            return;
        }
        if !live || actions.controller.is_offline() {
            return;
        }
        let stamp = actions.controller.list_stamp();
        let Some(before) = pending.stamp else {
            pending.stamp = Some(stamp);
            return;
        };
        if before == stamp || !actions.controller.loaded.get() {
            return;
        }
        let Some(Pending { session, .. }) = slot.take() else {
            return;
        };
        let listed = actions.controller.sessions.get_untracked();
        if listed.iter().any(|s| s.id == session) {
            let actions = actions.clone();
            spawn_local(async move {
                if !actions.page_left() {
                    actions.attach(&session);
                }
            });
        }
    }
}

/// What the sheet reads, taken where the page's owner is ambient.
#[derive(Clone)]
struct GotoEnv {
    actions: Actions,
    attention: Arc<AttentionController>,
    connection: Arc<ConnectionController>,
    switcher: Option<Arc<ServersSwitcherController>>,
    last_seen: Option<LastSeenHandle>,
    gate: SwitchGate,
    switch: GotoSwitch,
}

/// Opens the sheet at the window's full height; a wait left by an earlier one ends.
pub(in crate::features::sessions::presentation) fn open_goto(
    actions: &Actions,
    attention: &Arc<AttentionController>,
    connection: &Arc<ConnectionController>,
    switcher: Option<&Arc<ServersSwitcherController>>,
    gate: &SwitchGate,
    switch: &GotoSwitch,
) {
    switch.cancel();
    let env = GotoEnv {
        actions: actions.clone(),
        attention: Arc::clone(attention),
        connection: Arc::clone(connection),
        switcher: switcher.cloned(),
        last_seen: use_last_seen(),
        gate: gate.clone(),
        switch: switch.clone(),
    };
    show_sheet(&actions.overlays, move |sheet| {
        component(GotoSheet {
            env: env.clone(),
            sheet: sheet.clone(),
        })
    });
}

struct GotoSheet {
    env: GotoEnv,
    sheet: SheetHandle,
}

#[derive(Default)]
struct GotoState {
    query: String,
}

impl Component for GotoSheet {
    type State = GotoState;

    fn init(&self) -> GotoState {
        GotoState::default()
    }

    fn build(&self, state: &mut GotoState) -> impl View<GotoState> {
        if shell_responsive().is_tablet() || self.env.actions.page_left() {
            self.sheet.close();
            return Either::Right(SizedBox::<GotoState>(None, None));
        }
        let colors = Palette::from_theme(&active_theme());
        let field = glyph_search_field(state.query.clone(), |state: &mut GotoState, query| {
            state.query = query;
        })
        .placeholder(PLACEHOLDER)
        .autofocus(true)
        .height(FIELD_HEIGHT)
        .corner_radius(FIELD_RADIUS)
        .text_size(FIELD_TEXT);
        let sheet = self.sheet.clone();
        let cancel = button(CANCEL, move |_: &mut GotoState| {
            sheet.close();
        })
        .style(ButtonStyle::Ghost);
        let bar = FlexView::new(
            Axis::Horizontal,
            vec![flexible(1, field), inflexible(cancel)],
        )
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);

        let metrics = shell_window_metrics();
        let (height, keyboard) = metrics.map_or((FALLBACK_HEIGHT, 0.0), |metrics| {
            let padding = metrics.insets.view_padding;
            let room =
                metrics.size.height - padding.top - padding.bottom - HANDLE_STRIP - SHEET_FOOT;
            let keyboard = metrics.insets.view_insets.bottom - padding.bottom - SHEET_FOOT;
            (room.max(0.0), keyboard.max(0.0))
        });
        let list = column::<GotoState>()
            .children(self.sections(&state.query, &colors))
            .cross_axis(CrossAxisAlignment::Stretch);
        let body = FlexView::new(
            Axis::Vertical,
            vec![
                inflexible(bar),
                flexible(1, scroll_view(list)),
                inflexible(SizedBox::<GotoState>(None, Some(keyboard))),
            ],
        )
        .gap(spacing::XS)
        .cross_axis(CrossAxisAlignment::Stretch);
        Either::Left(SizedBox::<GotoState>(None, Some(height)).child(body))
    }
}

impl GotoSheet {
    // erasure: keep accumulator into Vec<AnyView>
    fn sections(&self, query: &str, colors: &Palette) -> Vec<frust::AnyView<GotoState>> {
        let env = &self.env;
        let controller = &env.actions.controller;
        let info = env.connection.server_info.get();
        let switcher = env.switcher.as_ref();
        let dialing = switcher.and_then(|s| dialing_host(s, &env.connection));
        let sessions = match dialing {
            Some(_) => Vec::new(),
            None => controller.sessions.get(),
        };
        let recency = controller.recency.get();
        let shell = ShellSessions {
            controller: Arc::clone(controller),
            connection: Arc::clone(&env.connection),
        };
        if !controller.is_offline() {
            env.attention.refresh(controller);
        }
        let waiting = env.attention.waiting(&shell);
        let endpoint = info.map(|info| info.endpoint);
        let host = endpoint
            .as_deref()
            .map(|endpoint| host_of(endpoint).to_string())
            .or_else(|| switcher.and_then(|s| s.offline_host()))
            .unwrap_or_default();
        let others = self.other_servers(endpoint.as_deref());
        let rows = build_home(&sessions, &recency);
        let connected = Connected {
            host: &host,
            sessions: &sessions,
            rows: &rows,
        };
        let found = build_goto(query, &waiting, &connected, &recency, &others);
        if found.is_empty() {
            let style = inked(&active_theme().type_scale.body_small, colors.fg_dim);
            return vec![any(text(NO_MATCHES).style(style))];
        }
        let mut children = Vec::new();
        for section in found {
            let header = section_header::<GotoState>(section.title.text).padding_x(spacing::MD);
            children.push(any(header));
            for row in section.rows {
                children.push(any(self.row(section.kind, row, colors)));
            }
        }
        children
    }

    /// The other saved servers' last lists; a locked server's stays unshown.
    fn other_servers(&self, live: Option<&str>) -> Vec<GotoServer> {
        let (Some(switcher), Some(last_seen)) = (&self.env.switcher, &self.env.last_seen) else {
            return Vec::new();
        };
        let seen = last_seen.snapshot();
        switcher
            .strip_faces()
            .into_iter()
            .filter(|face| !matches!(face.kind, FaceKind::Live | FaceKind::Locked))
            .filter(|face| Some(face.endpoint.as_str()) != live)
            .filter_map(|face| {
                let page = seen.get(&face.endpoint)?.page.as_ref()?;
                Some(GotoServer {
                    host: host_of(&face.endpoint).to_string(),
                    sessions: page.sessions.clone(),
                    endpoint: face.endpoint,
                })
            })
            .collect()
    }

    fn row(&self, kind: SectionKind, row: Row, colors: &Palette) -> impl View<GotoState> + use<> {
        let dot = (kind == SectionKind::Recent).then(|| {
            container(SizedBox::<GotoState>(Some(DOT), Some(DOT)))
                .radius(RADIUS_FULL)
                .fill(colors.success)
        });
        let mark = match (kind, dot) {
            (SectionKind::NeedsYou, _) => any(status_dot::<GotoState>(AgentStatus::Blocked)),
            (_, Some(dot)) => any(SizedBox::<GotoState>(Some(MARK_SLOT), None).child(dot)),
            (_, None) => any(SizedBox::<GotoState>(Some(MARK_SLOT), None)),
        };
        let note = inked(&active_theme().type_scale.label_small, colors.fg_dim);
        let label = [&row.title.text, &row.sub.text, &row.trailing.text]
            .into_iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let (env, sheet, target) = (self.env.clone(), self.sheet.clone(), row.target);
        let mut view = list_row::<GotoState>(row.title.text)
            .height(ROW_HEIGHT)
            .title_size(TITLE_SIZE)
            .leading(mark)
            .trailing(
                text(row.trailing.text)
                    .style(note.with_size(NOTE_SIZE))
                    .max_lines(1),
            )
            .on_press(move |_: &mut GotoState| {
                let (env, target) = (env.clone(), target.clone());
                if sheet.close_then(move || env.activate(&target)) {
                    feedback::tick();
                }
            });
        if !row.sub.text.is_empty() {
            view = view.sub(row.sub.text);
        }
        semantics(view).merged(true).button().label(label)
    }
}

impl GotoEnv {
    /// Run after the sheet's exit, which the page may not have outlived.
    fn activate(&self, target: &Target) {
        if self.actions.page_left() {
            return;
        }
        match target {
            Target::Waiting { key } => {
                open_needs_you_sheet(&self.actions, &self.attention, &self.connection, key);
            }
            Target::Attach { session } => self.actions.attach(session),
            Target::Switch { endpoint, session } => {
                if let Some(switcher) = &self.switcher {
                    self.switch
                        .begin(switcher, &self.gate, endpoint.clone(), session.clone());
                }
            }
        }
    }
}
