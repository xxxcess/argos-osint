//! Apps and the BBK game: state, boundary effects and the confirm-before-spend gate.
//!
//! The companion is authoritative. This module keeps only presentation state: the
//! listed apps (healthy ones only), the setup rosters, the projected live view, the
//! traced movement path and the pending AP spend. Every AP-spending action becomes a
//! [`PendingSpend`] first; only [`State::bbk_confirm_spend`] sends it. End Turn is not
//! an AP spend and sends directly.

#[path = "bbk_lab.rs"]
pub(crate) mod lab;

use std::future::Future;

use fleetworks_contracts::bbk::ActionKind;
use fleetworks_contracts::bbk::AppsStatus;
use fleetworks_contracts::bbk::AutopilotAvailability;
use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::AutopilotProgressQuery;
use fleetworks_contracts::bbk::AutopilotRequest;
use fleetworks_contracts::bbk::BoardEnvironment;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::CommandReceipt;
use fleetworks_contracts::bbk::CommandRequest;
use fleetworks_contracts::bbk::ControlRequest;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::HistoryPage;
use fleetworks_contracts::bbk::HistoryQuery;
use fleetworks_contracts::bbk::RememberedContact;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionCreateRequest;
use fleetworks_contracts::bbk::SessionQuery;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionSummary;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::SessionsPage;
use fleetworks_contracts::bbk::SessionsQuery;
use fleetworks_contracts::bbk::SimulationConfig;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::Trace;
use fleetworks_contracts::bbk::TraceStop;
use fleetworks_contracts::bbk::TurnRecord;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::UnitView;
use fleetworks_contracts::bbk::BBK_LEGACY_CAPABILITY;
use fleetworks_contracts::bbk::BBK_MOE_CAPABILITY;
use fleetworks_contracts::bbk::BBK_PLANNER_CAPABILITY;
use fleetworks_contracts::bbk::BBK_PROTOCOL_VERSION;
use fleetworks_contracts::bbk::BBK_PUBLIC_VIEW_CAPABILITY;
use fleetworks_contracts::bbk::BBK_SIMULATION_CAPABILITY;
use fleetworks_contracts::bbk::RULESET_V4;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;

use crate::app::Load;
use crate::app::State;
use crate::bbk_narration::Details;
use crate::bbk_narration::Narration;
use crate::bbk_narration::TURN_WINDOW;
use crate::connection::RequestTask;

/// Seconds between Apps health reads while Apps are visible.
pub(crate) const APPS_REFRESH_SECS: f64 = 5.0;
const PROGRESS_POLL_SECS: f64 = 0.075;
/// Seconds per turn during timeline playback at 1×.
pub(crate) const PLAYBACK_SECS: f64 = 1.2;

/// The active BBK detail view.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Screen {
    #[default]
    Catalog,
    Setup,
    Game,
}

/// The board selected by the viewer, independent of which player is active.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Viewer {
    Player(Team),
    Public,
}

impl Viewer {
    const fn team(self) -> Team {
        match self {
            Self::Player(team) => team,
            Self::Public => Team::P1,
        }
    }

    const fn public(self) -> bool {
        matches!(self, Self::Public)
    }

    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Player(Team::P1) => 0,
            Self::Player(Team::P2) => 1,
            Self::Public => 2,
        }
    }

    pub(crate) const fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Player(Team::P2),
            2 => Self::Public,
            _ => Self::Player(Team::P1),
        }
    }

    pub(crate) const fn labels(public_supported: bool) -> &'static [&'static str] {
        if public_supported {
            &["P1 view", "P2 view", "Public"]
        } else {
            &["P1 view", "P2 view"]
        }
    }
}

async fn read_bbk_view(
    client: &Client,
    session: String,
    viewer: Viewer,
) -> Result<SessionView, ClientError> {
    let view = client
        .bbk_session(&SessionQuery {
            session: session.clone(),
            perspective: viewer.team(),
            public_view: viewer.public(),
        })
        .await?;
    if view.session != session
        || view.perspective != viewer.team()
        || view.public_view != viewer.public()
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(view)
}

/// How a board press is read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum BoardMode {
    #[default]
    Move,
    /// Choosing a target for Attack, Plant bomb or Throw bomb.
    Target(ActionKind),
}

/// An AP spend waiting for the player's confirmation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PendingSpend {
    pub(crate) kind: ActionKind,
    pub(crate) unit: String,
    pub(crate) commands: Vec<Command>,
    pub(crate) ap_cost: u8,
    pub(crate) ap_left: u8,
    pub(crate) summary: String,
}

/// Two locked-order rosters, each row with its own Auto pilot switch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Setup {
    pub(crate) rosters: [Vec<RosterEntry>; 2],
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            rosters: [
                vec![
                    RosterEntry::new(UnitKind::Knight, false),
                    RosterEntry::new(UnitKind::Bomber, false),
                    RosterEntry::new(UnitKind::Banner, false),
                ],
                vec![
                    RosterEntry::new(UnitKind::Knight, false),
                    RosterEntry::new(UnitKind::Bomber, false),
                    RosterEntry::new(UnitKind::Banner, false),
                ],
            ],
        }
    }
}

impl Setup {
    pub(crate) fn all_autopilot(&self) -> bool {
        self.rosters.iter().flatten().all(|entry| entry.autopilot)
    }
}

/// Data → BBK → session timeline.
#[derive(Clone, Debug, Default)]
pub(crate) struct Timeline {
    pub(crate) session: String,
    pub(crate) name: String,
    known_finished: bool,
    pub(crate) turns: Vec<TurnRecord>,
    pub(crate) next_after_turn: Option<u32>,
    pub(crate) live_revision: u64,
    /// Selected turn index into `turns`.
    pub(crate) selected: usize,
    /// Selected event index inside the selected turn.
    pub(crate) event: Option<usize>,
    pub(crate) playing: bool,
    pub(crate) speed: f64,
    pub(crate) next_step_at: f64,
    /// Revision of the Auto pilot decision whose input and output row is expanded.
    pub(crate) expanded: Option<u64>,
    pub(crate) board_focused: bool,
    /// Compare the selected policy route on its own pre-choice observation only.
    pub(crate) decision_revision: Option<u64>,
    pub(crate) preview_route: Option<usize>,
    pub(crate) details_only: bool,
    /// Turn numbers only. Bookmarks expire with this replay or perspective.
    pub(crate) saved_turns: Vec<u32>,
    pub(crate) jumping: bool,
    /// A recorded turn to restore when a new perspective finishes loading.
    restore_turn: Option<u32>,
    pub(crate) unavailable_turn: Option<u32>,
}

impl Timeline {
    #[must_use]
    pub(crate) fn current(&self) -> Option<&TurnRecord> {
        Some(self.chapter()?.selected)
    }

    pub(crate) fn chapter(&self) -> Option<crate::presentation::Chapter<'_, TurnRecord>> {
        if self.restore_turn.is_some() && self.next_after_turn.is_some() {
            return None;
        }
        crate::presentation::Chapter::at(&self.turns, self.selected)
    }

    fn select_loaded_turn(&mut self, first_page: bool) {
        if let Some(turn) = self.restore_turn {
            if let Some(index) = self.turns.iter().position(|record| record.turn == turn) {
                self.selected = index;
                self.restore_turn = None;
            } else if self.next_after_turn.is_none() {
                self.selected = self.turns.len().saturating_sub(1);
                self.restore_turn = None;
                self.unavailable_turn = Some(turn);
            }
        } else if first_page {
            self.selected = self.turns.len().saturating_sub(1);
        }
    }

    pub(crate) fn reset_preview(&mut self) {
        self.decision_revision = None;
        self.preview_route = None;
        self.expanded = None;
    }

    pub(crate) fn select_turn(&mut self, index: usize) {
        if index < self.turns.len() {
            self.reset_preview();
            self.selected = index;
            self.event = None;
            self.playing = false;
            self.jumping = false;
            self.unavailable_turn = None;
        }
    }

    pub(crate) fn step(&mut self, delta: i32) {
        self.reset_preview();
        if self.turns.is_empty() {
            return;
        }
        let last = self.turns.len() - 1;
        self.selected = if delta < 0 {
            self.selected.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            (self.selected + delta as usize).min(last)
        };
        self.event = None;
        self.unavailable_turn = None;
    }

    pub(crate) fn step_event(&mut self, delta: i32) {
        let Some(turn) = self.current() else {
            return;
        };
        let count = turn.events.len();
        if count == 0 || turn.end.public_view || turn.end.environment.is_some() {
            return;
        }
        self.reset_preview();
        self.event = Some(match (self.event, delta < 0) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(index), false) => (index + 1).min(count - 1),
            (Some(index), true) => index.saturating_sub(1),
        });
    }

    /// Use the saved end-of-turn projection. Legacy games can also step their recorded events.
    #[must_use]
    pub(crate) fn frame(&self) -> Option<SessionView> {
        let current = self.current()?;
        let mut frame = if let (None, Some(event), Some(previous)) = (
            &current.end.environment,
            self.event.filter(|_| !current.end.public_view),
            self.selected
                .checked_sub(1)
                .and_then(|index| self.turns.get(index)),
        ) {
            let mut frame = previous.end.clone();
            for record in current.events.iter().take(event + 1) {
                frame.apply_recorded(&record.kind);
            }
            frame
        } else {
            current.end.clone()
        };
        if !frame.public_view && !self.is_finished() {
            hide_archived_opponent_bombs(&mut frame);
        }
        Some(frame)
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.known_finished
            || self
                .turns
                .last()
                .is_some_and(|turn| turn.end.status == SessionStatus::Finished)
    }

    #[must_use]
    pub(crate) fn at_end(&self) -> bool {
        self.selected + 1 >= self.turns.len() && self.next_after_turn.is_none()
    }

    pub(crate) fn can_resume(&self) -> bool {
        self.turns.first().is_some_and(|turn| is_classic(&turn.end))
    }
}

/// A closed turn in an active game must not reveal an opponent's planted squares.
pub(crate) fn hide_archived_opponent_bombs(view: &mut SessionView) {
    view.bombs.retain(|bomb| bomb.team == view.perspective);
}

/// A pre-V4 game also uses the Classic objective.
pub(crate) fn is_classic(view: &SessionView) -> bool {
    view.environment
        .as_ref()
        .is_none_or(|environment| environment.mode == GameMode::Classic)
}

/// All Apps and BBK presentation state.
#[derive(Default)]
pub(crate) struct BbkState {
    pub(crate) guide: crate::guided::review::Selection,
    pub(crate) lab: lab::Lab,
    pub(crate) apps: Load<AppsStatus>,
    apps_request: Option<RequestTask>,
    pub(crate) apps_refresh_at: f64,
    pub(crate) screen: Screen,
    launched_from_resume: bool,
    pub(crate) setup: Setup,
    pub(crate) view: Option<SessionView>,
    viewer: Option<Viewer>,
    pub(crate) trace: Option<Trace>,
    pub(crate) trace_stop: Option<TraceStop>,
    pub(crate) dragging: bool,
    pub(crate) mode: BoardMode,
    pub(crate) cursor: Option<Cell>,
    pub(crate) pending: Option<PendingSpend>,
    pub(crate) busy: bool,
    game_request: Option<RequestTask>,
    pub(crate) notice: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) recent: Vec<EventRecord>,
    pub(crate) narration: Narration,
    pub(crate) details: Details,
    /// Committed actions observed while the final receipt is still in flight.
    pub(crate) progress_frame: Option<SessionView>,
    progress: Option<AutopilotProgressQuery>,
    progress_request: Option<RequestTask>,
    progress_at: f64,
    pending_viewer: Option<Viewer>,
    pending_pause: Option<bool>,
    pub(crate) sessions: Load<Vec<SessionSummary>>,
    pub(crate) sessions_cursor: Option<String>,
    sessions_request: Option<RequestTask>,
    sessions_request_generation: u64,
    pub(crate) data_open: bool,
    pub(crate) timeline: Option<Timeline>,
    pub(crate) timeline_error: Option<String>,
    history_request: Option<RequestTask>,
    history_request_generation: u64,
    timeline_viewer: Option<Viewer>,
    /// Fixture only: commands the confirm gate released (no effects run in fixtures).
    pub(crate) fixture_sent: Vec<Vec<Command>>,
}

impl BbkState {
    pub(crate) fn loading_history(&self) -> bool {
        self.history_request.is_some()
    }

    /// The displayed player or neutral observer.
    #[must_use]
    pub(crate) fn viewer(&self) -> Viewer {
        self.viewer
            .or_else(|| {
                let view = self.view.as_ref()?;
                if view.public_view {
                    Some(Viewer::Public)
                } else if view.environment.is_some() {
                    Some(Viewer::Player(view.perspective))
                } else {
                    view.active().map(|unit| Viewer::Player(unit.team))
                }
            })
            .unwrap_or(Viewer::Player(Team::P1))
    }

    fn clear_progress(&mut self) {
        self.progress = None;
        self.progress_request = None;
        self.progress_frame = None;
    }

    fn clear_board_input(&mut self) {
        self.trace = None;
        self.trace_stop = None;
        self.dragging = false;
        self.mode = BoardMode::Move;
        self.pending = None;
    }

    /// The active unit when this client may drive it manually.
    #[must_use]
    pub(crate) fn manual_unit(&self) -> Option<&UnitView> {
        let view = self.view.as_ref()?;
        if view.status != SessionStatus::Active
            || view.public_view
            || !is_classic(view)
            || self.busy
            || self.narration.selected.is_some()
        {
            return None;
        }
        view.active()
            .filter(|unit| unit.alive && unit.controller == Controller::Manual)
    }
}

/// Healthy apps, the only ones listed or launchable.
#[must_use]
pub(crate) fn listed_apps(apps: &Load<AppsStatus>) -> Vec<fleetworks_contracts::bbk::AppEntry> {
    match apps {
        Load::Ready(status) => status.listed().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Build the confirm card for a non-move action. `None` when the action cannot apply.
#[must_use]
pub(crate) fn spend_for(
    view: &SessionView,
    unit: &UnitView,
    kind: ActionKind,
    target: Option<Cell>,
    rules: &Ruleset,
) -> Option<PendingSpend> {
    // Costs and ranges follow the session's own ruleset version.
    let rules = Ruleset::for_version(view.ruleset_version).unwrap_or(rules);
    let cost = rules.action_cost(kind)?;
    if unit.ap < cost {
        return None;
    }
    if let (Some(environment), Some(cell)) = (&view.environment, target) {
        if environment.is_structure(cell) || !environment.clear_line(unit.cell, cell) {
            return None;
        }
    }
    let (command, summary) = match kind {
        ActionKind::Attack => {
            if attacks_left(view, unit) == 0 {
                return None;
            }
            let enemy = view
                .occupant(target?)
                .filter(|other| other.team != unit.team)?;
            if unit.cell.distance(enemy.cell) > rules.knight_attack_range {
                return None;
            }
            (
                Command::Attack {
                    target: enemy.id.clone(),
                },
                format!(
                    "Attack {} for {} damage",
                    enemy.id, rules.knight_attack_damage
                ),
            )
        }
        ActionKind::PlantBomb => {
            let cell = target?;
            if view.occupant(cell).is_some() || unit.cell.distance(cell) > rules.bomber_range {
                return None;
            }
            (
                Command::PlantBomb { cell },
                format!("Plant a bomb at {cell}"),
            )
        }
        ActionKind::ThrowBomb => {
            let cell = target?;
            if cell == unit.cell
                || view.occupant(cell).is_none()
                || unit.cell.distance(cell) > rules.bomber_throw_range
            {
                return None;
            }
            (
                Command::ThrowBomb { cell },
                format!("Throw a bomb at {cell}"),
            )
        }
        ActionKind::FieldOn => (Command::FieldOn, "Turn the field on".to_owned()),
        ActionKind::FieldOff => (Command::FieldOff, "Turn the field off".to_owned()),
        ActionKind::Move | ActionKind::EndTurn => return None,
    };
    Some(PendingSpend {
        kind,
        unit: unit.id.clone(),
        commands: vec![command],
        ap_cost: cost,
        ap_left: unit.ap - cost,
        summary,
    })
}

/// The ruleset the session was created with (v1 sessions keep v1 costs and ranges).
#[must_use]
pub(crate) fn rules_of(view: &SessionView) -> &'static Ruleset {
    Ruleset::for_version(view.ruleset_version).unwrap_or(Ruleset::current())
}

/// Knight attacks left this turn under the session's own ruleset version.
#[must_use]
pub(crate) fn attacks_left(view: &SessionView, unit: &UnitView) -> u8 {
    rules_of(view)
        .knight_max_attacks
        .saturating_sub(unit.attacks)
}

/// Confirm card for a traced path. `None` for an empty path.
#[must_use]
pub(crate) fn spend_for_trace(trace: &Trace) -> Option<PendingSpend> {
    if trace.cells.is_empty() {
        return None;
    }
    let steps = trace.cells.len();
    let free = if trace.free_steps_used > 0 {
        " (Knight free step)"
    } else {
        ""
    };
    Some(PendingSpend {
        kind: ActionKind::Move,
        unit: trace.unit.clone(),
        commands: trace.commands(),
        ap_cost: trace.ap_cost,
        ap_left: trace.ap_left(),
        summary: format!(
            "Move {steps} {} to {}{free}",
            if steps == 1 { "cell" } else { "cells" },
            trace.end()
        ),
    })
}

/// Live label shown while tracing.
#[must_use]
pub(crate) fn trace_label(trace: &Trace, stop: Option<TraceStop>) -> String {
    let mut label = format!("Path {} AP of {}", trace.ap_cost, trace.budget);
    if trace.free_steps_used > 0 {
        label.push_str(" · Knight free step");
    }
    if let Some(stop) = stop {
        label.push_str(" · ");
        label.push_str(stop.message());
    }
    label
}

impl State {
    fn bbk_client(&self) -> Option<Client> {
        let client = self.client.as_ref()?;
        let context = self.registration.context.as_ref()?;
        client.with_registered_context(context).ok()
    }

    /// Run one companion request and apply its result on the UI thread, fenced by epoch.
    pub(crate) fn bbk_launch<T, Fut>(
        &self,
        op: impl FnOnce(Client) -> Fut,
        apply: impl FnOnce(&mut State, Result<T, String>) + Send + 'static,
    ) -> Option<RequestTask>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T, ClientError>> + Send + 'static,
    {
        let services = self.services.as_ref()?;
        let ui = services.ui.get().cloned()?;
        let client = self.bbk_client()?;
        let epoch = self.connection.epoch;
        let origin = self.origin_revision();
        let registration = self.registration.context.clone()?;
        let future = op(client);
        let task = services.runtime.spawn(async move {
            let result = future.await.map_err(|error| error.to_string());
            ui.update(move |state, _| {
                if state.connection.epoch == epoch
                    && state.origin_revision() == origin
                    && state.apps_supported()
                    && state
                        .registration
                        .context
                        .as_ref()
                        .is_some_and(|current| current.same_request_context(&registration))
                {
                    apply(state, result);
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    fn bbk_request_id(&mut self) -> Option<String> {
        match crate::platform::request_id() {
            Ok(id) => Some(id),
            Err(error) => {
                self.bbk.error = Some(error.to_string());
                None
            }
        }
    }

    /// Apps are only served by an Embedded companion to a registered workstation.
    pub(crate) fn apps_supported(&self) -> bool {
        self.connected()
            && self.is_local_backend()
            && self.registration.context.is_some()
            && self.permission(Permission::ReadWorkstationActivity)
    }

    /// A ready Embedded BBK service can play with either the policy or the planner.
    pub(crate) fn bbk_setup_autopilot(&self) -> AutopilotAvailability {
        if (self.apps_supported() || self.fixture)
            && listed_apps(&self.bbk.apps)
                .iter()
                .any(|app| app.id == fleetworks_contracts::bbk::BBK_APP_ID)
        {
            AutopilotAvailability::ready()
        } else {
            AutopilotAvailability {
                available: false,
                reason: Some("The Embedded BBK service is unavailable".to_owned()),
            }
        }
    }

    pub(crate) fn bbk_setup_policy(&self) -> &'static str {
        if let Load::Ready(status) = &self.bbk.apps {
            for app in status
                .listed()
                .filter(|app| app.id == fleetworks_contracts::bbk::BBK_APP_ID)
            {
                for capability in &app.capabilities {
                    match capability.as_str() {
                        BBK_MOE_CAPABILITY => return "Auto pilot · Fleetworks MoE configured · Checked on first use with Planner fallback",
                        BBK_LEGACY_CAPABILITY => return "Auto pilot · Legacy checkpoint configured · Checked on first use with Planner fallback",
                        BBK_PLANNER_CAPABILITY => return "Auto pilot · Planner only · No model pack configured",
                        _ => {}
                    }
                }
            }
        }
        "Auto pilot · Planner available · Companion did not report model status"
    }

    /// Select the Classic V4 environment when the companion supports V4.
    pub(crate) fn bbk_classic_config(&self) -> Option<SimulationConfig> {
        matches!(&self.bbk.apps, Load::Ready(status) if status.listed().any(|app| {
            app.id == fleetworks_contracts::bbk::BBK_APP_ID
                && app.capabilities.iter().any(|capability| capability == BBK_SIMULATION_CAPABILITY)
        }))
        .then(SimulationConfig::default)
    }

    pub(crate) fn bbk_public_view_supported(&self) -> bool {
        matches!(&self.bbk.apps, Load::Ready(status) if status.listed().any(|app| {
            app.id == fleetworks_contracts::bbk::BBK_APP_ID
                && app.capabilities.iter().any(|capability| capability == BBK_PUBLIC_VIEW_CAPABILITY)
        }))
    }

    pub(crate) fn refresh_apps(&mut self) {
        if !self.apps_supported() {
            if !self.fixture {
                self.bbk.apps = Load::Idle;
            }
            return;
        }
        self.bbk.apps_refresh_at = self.clock + APPS_REFRESH_SECS;
        if self.bbk.apps_request.is_some() || self.fixture {
            return;
        }
        if !matches!(self.bbk.apps, Load::Ready(_)) {
            self.bbk.apps = Load::Loading;
        }
        self.bbk.apps_request = self.bbk_launch(
            |client| async move { client.apps().await },
            |state, result| {
                state.bbk.apps_request = None;
                match result {
                    Ok(apps) => state.bbk.apps = Load::Ready(apps),
                    // A failed refresh keeps a previous health reading; a first failure lists nothing.
                    Err(error) if !matches!(state.bbk.apps, Load::Ready(_)) => {
                        state.bbk.apps = Load::Failed(error);
                    }
                    Err(_) => {}
                }
            },
        );
    }

    /// Poll Apps health while Apps are visible, and run due Auto pilot turns.
    pub(crate) fn poll_bbk(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        let mut changed = false;
        if let Some(key) = tx.focused().filter(|key| key.starts_with("bbk-route-")) {
            if self.bbk.details.focused_route.as_deref() != Some(key) {
                self.bbk.details.focused_route = Some(key.to_owned());
                changed = true;
            }
        } else if self.bbk.details.focused_route.take().is_some() {
            changed = true;
        }
        let visible = matches!(
            self.page,
            crate::app::Page::Workstation | crate::app::Page::Bbk
        );
        if visible && self.apps_supported() && !self.fixture {
            if now >= self.bbk.apps_refresh_at {
                self.refresh_apps();
                changed = true;
            }
            tx.wake_after(std::time::Duration::from_secs_f64(APPS_REFRESH_SECS));
        }
        let autopilot_turn = !self.fixture
            && self.apps_supported()
            && self.page == crate::app::Page::Bbk
            && self.bbk.screen == Screen::Game
            && !self.bbk.busy
            && self.bbk.error.is_none()
            && self
                .bbk
                .view
                .as_ref()
                .is_some_and(|view| is_classic(view) && view.autopilot_turn());
        if autopilot_turn {
            self.bbk_run_autopilot();
            changed = true;
        }
        if self.bbk.progress.is_some() {
            if now >= self.bbk.progress_at && self.bbk.progress_request.is_none() {
                self.bbk_poll_progress();
                self.bbk.progress_at = now + PROGRESS_POLL_SECS;
            }
            tx.wake_after(std::time::Duration::from_secs_f64(PROGRESS_POLL_SECS));
        }
        let replay_visible = self.bbk_canvas_focused();
        if let Some(timeline) = self.bbk.timeline.as_mut() {
            if !replay_visible && timeline.playing {
                timeline.playing = false;
                changed = true;
            }
            if timeline.playing {
                if now >= timeline.next_step_at {
                    if timeline.at_end() {
                        timeline.playing = false;
                    } else {
                        timeline.step(1);
                        timeline.next_step_at = now + PLAYBACK_SECS / timeline.speed.max(0.25);
                    }
                    changed = true;
                }
                tx.wake_after(std::time::Duration::from_secs_f64(0.1));
            }
        }
        changed
    }

    /// Open a new game or resume a saved session.
    pub(crate) fn open_bbk(&mut self, resume: Option<String>, tx: &mut rune::Tx) {
        let launchable = listed_apps(&self.bbk.apps)
            .iter()
            .any(|app| app.id == fleetworks_contracts::bbk::BBK_APP_ID);
        if !launchable {
            return;
        }
        if self.handoff_app(
            crate::workspace_navigation::WorkspaceRoute::Bbk,
            resume.clone(),
        ) {
            return;
        }
        self.bbk.launched_from_resume = resume.is_some();
        self.navigate_destination(crate::app::Page::Bbk, tx);
        self.bbk.timeline = None;
        self.bbk.lab = lab::Lab::default();
        self.bbk.clear_board_input();
        self.bbk.notice = None;
        self.bbk.error = None;
        self.bbk.clear_progress();
        self.bbk.narration = Narration::default();
        self.bbk.details = Details::default();
        self.bbk.recent.clear();
        self.bbk.view = None;
        match resume {
            Some(session) => {
                self.bbk.screen = Screen::Game;
                self.bbk_load_session(session);
                tx.focus("bbk-back", tx.focus_visible());
            }
            None => {
                self.bbk.screen = Screen::Setup;
                tx.focus("bbk-start", tx.focus_visible());
            }
        }
    }

    /// Browse the registered workstation's BBK sessions without starting a game.
    pub(crate) fn open_bbk_destination(&mut self, tx: &mut rune::Tx) {
        if self.page != crate::app::Page::Bbk {
            self.navigate_destination(crate::app::Page::Bbk, tx);
        }
        self.bbk.screen = Screen::Catalog;
        self.bbk.timeline = None;
        self.bbk.lab = lab::Lab::default();
        if self.apps_supported() {
            self.refresh_apps();
            if matches!(self.bbk.sessions, Load::Idle) {
                self.bbk.sessions = Load::Loading;
                self.bbk_load_sessions();
            }
        }
    }

    /// Live Classic and the recorded board use the available window canvas.
    pub(crate) fn bbk_canvas_focused(&self) -> bool {
        let direct = self.page == crate::app::Page::Bbk;
        let legacy_replay = self.page == crate::app::Page::Brain && self.bbk.data_open;
        !self.bbk.lab.open
            && ((direct && self.bbk.screen == Screen::Game)
                || ((direct || legacy_replay) && self.bbk.timeline.is_some()))
    }

    pub(crate) fn bbk_back_to_apps(&mut self, tx: &mut rune::Tx) {
        self.bbk.screen = Screen::Catalog;
        self.bbk.clear_board_input();
        self.bbk.game_request = None;
        self.bbk.busy = false;
        self.bbk.clear_progress();
        self.bbk.pending_viewer = None;
        self.bbk.pending_pause = None;
        self.show_bbk_apps(self.bbk.launched_from_resume, tx);
    }

    pub(crate) fn bbk_replay_back_to_apps(&mut self, tx: &mut rune::Tx) {
        let session = self
            .bbk
            .timeline
            .as_ref()
            .map(|timeline| timeline.session.clone());
        self.show_bbk_apps(true, tx);
        if let (Some(id), Load::Ready(sessions)) = (session, &self.bbk.sessions) {
            if sessions.iter().any(|session| session.session == id) {
                let opener = format!("bbk-session-{id}");
                tx.scroll_into_view(&opener);
                tx.focus(opener, tx.focus_visible());
            }
        }
    }

    fn show_bbk_apps(&mut self, prefer_resume: bool, tx: &mut rune::Tx) {
        self.open_bbk_destination(tx);
        // The catalog can change while a game is open.
        let apps = listed_apps(&self.bbk.apps);
        let target = match apps
            .iter()
            .find(|app| app.id == fleetworks_contracts::bbk::BBK_APP_ID)
            .filter(|_| self.apps_supported())
        {
            Some(app) if prefer_resume && app.resume_session.is_some() => "workstation-app-resume",
            Some(_) => "workstation-app-open",
            None if matches!(self.bbk.apps, Load::Failed(_)) => "apps-retry",
            None => "bbk-destination-heading",
        };
        tx.scroll_to_y("bbk-data-scroll", 0.0);
        tx.focus(target, tx.focus_visible());
    }

    /// Change a roster: add a type (capped at the ruleset's maximum) or remove a row.
    pub(crate) fn bbk_add_unit(&mut self, team: Team, kind: UnitKind) {
        let autopilot = self.bbk.setup.all_autopilot() && self.bbk_setup_autopilot().available;
        let roster = &mut self.bbk.setup.rosters[team.index()];
        if roster.len() < usize::from(Ruleset::current().max_units) {
            roster.push(RosterEntry::new(kind, autopilot));
        }
    }

    pub(crate) fn bbk_remove_unit(&mut self, team: Team, index: usize) {
        let roster = &mut self.bbk.setup.rosters[team.index()];
        if roster.len() > 1 && index < roster.len() {
            roster.remove(index);
        }
    }

    /// Keyboard reorder: settings stay with their row.
    pub(crate) fn bbk_move_unit(&mut self, team: Team, index: usize, up: bool) {
        let roster = &mut self.bbk.setup.rosters[team.index()];
        let other = if up {
            index.checked_sub(1)
        } else {
            (index + 1 < roster.len()).then_some(index + 1)
        };
        if let Some(other) = other {
            roster.swap(index, other);
        }
    }

    pub(crate) fn bbk_toggle_autopilot(&mut self, team: Team, index: usize) {
        if !self.bbk_setup_autopilot().available {
            return;
        }
        if let Some(entry) = self.bbk.setup.rosters[team.index()].get_mut(index) {
            entry.autopilot = !entry.autopilot;
        }
    }

    pub(crate) fn bbk_toggle_all_autopilot(&mut self) {
        if self.bbk.busy || !self.bbk_setup_autopilot().available {
            return;
        }
        let enabled = !self.bbk.setup.all_autopilot();
        for entry in self.bbk.setup.rosters.iter_mut().flatten() {
            entry.autopilot = enabled;
        }
    }

    /// Lock rosters and start. Auto pilot switches only carry while Auto pilot is available.
    pub(crate) fn bbk_start(&mut self) {
        if self.bbk.busy {
            return;
        }
        let available = self.bbk_setup_autopilot().available;
        let [p1, p2] = self.bbk.setup.rosters.clone().map(|roster| {
            roster
                .into_iter()
                .map(|entry| RosterEntry::new(entry.kind, entry.autopilot && available))
                .collect::<Vec<_>>()
        });
        let Some(request_id) = self.bbk_request_id() else {
            return;
        };
        let simulation = self.bbk_classic_config();
        let expects_v4 = simulation.is_some();
        let request = SessionCreateRequest {
            request_id,
            name: None,
            p1,
            p2,
            simulation,
        };
        self.bbk.busy = true;
        self.bbk.error = None;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move { client.bbk_create_session(&request).await },
            move |state, result| {
                state.bbk.busy = false;
                state.bbk.game_request = None;
                match result {
                    Ok(view) => {
                        if expects_v4 && view.environment.is_none() {
                            state.bbk.notice = Some(
                                "This game uses legacy rules. Update the Embedded companion for terrain and unit sight."
                                    .to_owned(),
                            );
                        }
                        state.bbk.viewer = None;
                        state.bbk.view = Some(view);
                        state.bbk.screen = Screen::Game;
                        state.bbk.recent.clear();
                        state.bbk.narration = Narration::default();
                        state.bbk.details = Details::default();
                        state.refresh_apps();
                    }
                    Err(error) => state.bbk.error = Some(error),
                }
                state.bbk_apply_pending_perspective();
            },
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    pub(crate) fn bbk_load_session(&mut self, session: String) {
        if self.handoff_app(
            crate::workspace_navigation::WorkspaceRoute::Bbk,
            Some(session.clone()),
        ) {
            return;
        }
        let viewer = self.bbk.viewer();
        let viewer = if viewer.public() && !self.bbk_public_view_supported() {
            Viewer::Player(Team::P1)
        } else {
            viewer
        };
        self.bbk_load_projected_session(session, viewer);
    }

    fn bbk_load_projected_session(&mut self, session: String, viewer: Viewer) {
        if self.fixture {
            self.bbk.viewer = Some(viewer);
            self.bbk.narration = Narration::default();
            self.bbk.details = Details::default();
            self.bbk.clear_progress();
            if let Some(view) = self.bbk.view.as_mut() {
                view.perspective = viewer.team();
                view.public_view = viewer.public();
                if viewer.public() {
                    clear_fixture_player_observation(view);
                } else {
                    view.bombs
                        .retain(|bomb| bomb.public || bomb.team == viewer.team());
                }
            }
            return;
        }
        self.bbk.busy = true;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move {
                let view = read_bbk_view(&client, session.clone(), viewer).await?;
                let history = if viewer.public() {
                    None
                } else {
                    client
                        .bbk_history(&HistoryQuery {
                            session,
                            perspective: viewer.team(),
                            public_view: false,
                            after_turn: Some(view.turn.saturating_sub(TURN_WINDOW as u32)),
                            limit: Some(TURN_WINDOW as u16),
                        })
                        .await
                        .ok()
                };
                Ok((view, history))
            },
            move |state, result| {
                state.bbk.busy = false;
                state.bbk.game_request = None;
                match result {
                    Ok((view, history)) => {
                        state.bbk.viewer = Some(viewer);
                        state.bbk.clear_progress();
                        state.bbk.recent.clear();
                        state.bbk.narration = Narration::default();
                        state.bbk.details = Details::default();
                        if let Some(history) = history {
                            state.bbk.narration.restore(&view, history.turns);
                        }
                        state.bbk.view = Some(view);
                        state.bbk.error = None;
                    }
                    Err(error) => state.bbk.error = Some(error),
                }
                state.bbk_apply_pending_perspective();
            },
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    pub(crate) fn bbk_set_perspective(&mut self, team: Team) {
        self.bbk_set_viewer(Viewer::Player(team));
    }

    /// Change only the displayed board. Public is a read-only observer.
    pub(crate) fn bbk_set_viewer(&mut self, viewer: Viewer) {
        if viewer.public() && !self.bbk_public_view_supported() {
            return;
        }
        if self.bbk.busy {
            self.bbk.pending_viewer = Some(viewer);
            return;
        }
        if self.bbk.viewer() == viewer {
            return;
        }
        self.bbk.clear_board_input();
        if let Some(session) = self.bbk.view.as_ref().map(|view| view.session.clone()) {
            self.bbk_load_projected_session(session, viewer);
        }
    }

    fn bbk_apply_pending_perspective(&mut self) {
        if let Some(viewer) = self.bbk.pending_viewer.take() {
            self.bbk_set_viewer(viewer);
        }
        if !self.bbk.busy {
            if let Some(pause) = self.bbk.pending_pause.take() {
                self.bbk_pause(pause);
            }
        }
    }

    pub(crate) fn bbk_select_narration_turn(&mut self, turn: u32) {
        let Some(view) = self.bbk.view.as_ref() else {
            return;
        };
        if turn == view.turn
            || self
                .bbk
                .narration
                .turns
                .iter()
                .any(|record| record.turn == turn)
        {
            self.bbk.narration.selected = (turn != view.turn).then_some(turn);
            self.bbk.clear_board_input();
        }
    }

    // ---- Board input -------------------------------------------------------------------

    /// Pointer down on `cell`. On the active unit it starts a trace.
    pub(crate) fn bbk_board_down(&mut self, cell: Cell) {
        self.bbk.notice = None;
        if self.bbk.pending.is_some() || self.bbk.mode != BoardMode::Move {
            return;
        }
        let (Some(view), Some(unit)) = (self.bbk.view.as_ref(), self.bbk.manual_unit()) else {
            return;
        };
        if unit.cell != cell {
            return;
        }
        self.bbk.trace = Trace::start(view, &unit.id, rules_of(view));
        self.bbk.trace_stop = self.bbk.trace.as_ref().and_then(|trace| trace.stop);
        self.bbk.dragging = self.bbk.trace.is_some();
    }

    /// Pointer moved over `cell` while pressed: grow or shorten the trace, priced live.
    pub(crate) fn bbk_board_drag(&mut self, cell: Cell) {
        if !self.bbk.dragging {
            return;
        }
        let (Some(view), Some(trace)) = (self.bbk.view.as_ref(), self.bbk.trace.as_mut()) else {
            return;
        };
        self.bbk.trace_stop = trace.drag_to(view, cell);
    }

    /// Release. A traced path opens its confirm card; releasing never moves.
    pub(crate) fn bbk_board_up(&mut self, cell: Cell, dragged: bool) {
        if self.bbk.dragging {
            self.bbk.dragging = false;
            if dragged {
                self.bbk.pending = self.bbk.trace.as_ref().and_then(spend_for_trace);
                if self.bbk.pending.is_none() {
                    self.bbk.trace = None;
                }
                return;
            }
            self.bbk.trace = None;
        }
        self.bbk_board_click(cell);
    }

    /// A click (or Enter on the cursor): target an action, or trace a path to the cell.
    pub(crate) fn bbk_board_click(&mut self, cell: Cell) {
        self.bbk.cursor = Some(cell);
        if self.bbk.pending.is_some() {
            return;
        }
        let (Some(view), Some(unit)) = (self.bbk.view.as_ref(), self.bbk.manual_unit()) else {
            return;
        };
        let rules = rules_of(view);
        match self.bbk.mode {
            BoardMode::Target(kind) => match spend_for(view, unit, kind, Some(cell), rules) {
                Some(spend) => self.bbk.pending = Some(spend),
                None => self.bbk.notice = Some(format!("{} cannot target {cell}", kind.title())),
            },
            BoardMode::Move => {
                if cell == unit.cell {
                    return;
                }
                let Some(mut trace) = Trace::start(view, &unit.id, rules) else {
                    return;
                };
                let stop = trace.drag_to(view, cell);
                self.bbk.trace_stop = stop;
                self.bbk.pending = spend_for_trace(&trace);
                self.bbk.trace = Some(trace);
                if self.bbk.pending.is_none() {
                    self.bbk.notice = stop.map(|stop| stop.message().to_owned());
                }
            }
        }
    }

    /// Keyboard alternative: arrows move the cursor (and extend a path in Move mode).
    pub(crate) fn bbk_board_arrow(&mut self, dx: i8, dy: i8) {
        let Some(view) = self.bbk.view.as_ref() else {
            return;
        };
        let board = rules_of(view).board_size;
        let Some(origin) = self
            .bbk
            .cursor
            .or_else(|| self.bbk.manual_unit().map(|unit| unit.cell))
        else {
            return;
        };
        let x = i16::from(origin.x) + i16::from(dx);
        let y = i16::from(origin.y) + i16::from(dy);
        let (Ok(x), Ok(y)) = (u8::try_from(x), u8::try_from(y)) else {
            return;
        };
        let cell = Cell::new(x, y);
        if !cell.in_board(board) {
            return;
        }
        self.bbk.cursor = Some(cell);
        if self.bbk.mode == BoardMode::Move && self.bbk.pending.is_none() {
            if self.bbk.trace.is_none() {
                let start = self
                    .bbk
                    .view
                    .as_ref()
                    .zip(self.bbk.manual_unit())
                    .and_then(|(view, unit)| Trace::start(view, &unit.id, rules_of(view)));
                self.bbk.trace = start;
            }
            if let (Some(view), Some(trace)) = (self.bbk.view.as_ref(), self.bbk.trace.as_mut()) {
                self.bbk.trace_stop = trace.drag_to(view, cell);
                if self.bbk.trace_stop.is_some() {
                    self.bbk.cursor = Some(trace.end());
                }
            }
        }
    }

    /// Enter on the board: confirm card for the traced path or the targeted cell.
    pub(crate) fn bbk_board_enter(&mut self) {
        if self.bbk.mode == BoardMode::Move {
            if let Some(trace) = self.bbk.trace.as_ref() {
                self.bbk.pending = spend_for_trace(trace);
            }
        } else if let Some(cell) = self.bbk.cursor {
            self.bbk_board_click(cell);
        }
    }

    pub(crate) fn bbk_board_escape(&mut self) -> bool {
        let had = self.bbk.trace.is_some()
            || self.bbk.pending.is_some()
            || self.bbk.mode != BoardMode::Move;
        self.bbk.clear_board_input();
        had
    }

    /// Choose an action button. Targeted actions enter target mode; field toggles open
    /// their confirm card. Nothing is sent here.
    pub(crate) fn bbk_choose_action(&mut self, kind: ActionKind) {
        self.bbk.notice = None;
        self.bbk.trace = None;
        self.bbk.trace_stop = None;
        let (Some(view), Some(unit)) = (self.bbk.view.as_ref(), self.bbk.manual_unit()) else {
            return;
        };
        let rules = rules_of(view);
        let field = spend_for(view, unit, kind, None, rules);
        let (unit_ap, unit_cell) = (unit.ap, unit.cell);
        let no_attacks_left = attacks_left(view, unit) == 0;
        match kind {
            ActionKind::FieldOn | ActionKind::FieldOff => self.bbk.pending = field,
            ActionKind::Attack | ActionKind::PlantBomb | ActionKind::ThrowBomb => {
                let cost = rules.action_cost(kind).unwrap_or(0);
                if kind == ActionKind::Attack && no_attacks_left {
                    self.bbk.notice = Some(
                        fleetworks_contracts::bbk::RejectionCode::AttackLimit
                            .message()
                            .to_owned(),
                    );
                } else if unit_ap < cost {
                    self.bbk.notice = Some(format!("{} needs {cost} AP", kind.title()));
                } else {
                    self.bbk.mode = BoardMode::Target(kind);
                    self.bbk.cursor = Some(unit_cell);
                }
            }
            ActionKind::Move | ActionKind::EndTurn => self.bbk.mode = BoardMode::Move,
        }
    }

    pub(crate) fn bbk_cancel_spend(&mut self) {
        self.bbk.clear_board_input();
    }

    /// The only path that sends an AP spend.
    pub(crate) fn bbk_confirm_spend(&mut self) {
        let Some(spend) = self.bbk.pending.take() else {
            return;
        };
        self.bbk.trace = None;
        self.bbk.trace_stop = None;
        self.bbk.mode = BoardMode::Move;
        self.bbk_send(spend.unit, spend.commands);
    }

    /// End Turn is not an AP spend: it sends without a confirm card.
    pub(crate) fn bbk_end_turn(&mut self) {
        let Some(unit) = self.bbk.manual_unit().map(|unit| unit.id.clone()) else {
            return;
        };
        self.bbk.clear_board_input();
        self.bbk_send(unit, vec![Command::EndTurn]);
    }

    fn bbk_send(&mut self, unit: String, commands: Vec<Command>) {
        let Some(view) = self
            .bbk
            .view
            .as_ref()
            .filter(|view| !view.public_view && is_classic(view))
        else {
            return;
        };
        if self.fixture {
            self.bbk.fixture_sent.push(commands);
            return;
        }
        let request = CommandRequest {
            v: BBK_PROTOCOL_VERSION,
            session: view.session.clone(),
            perspective: self.bbk.viewer().team(),
            unit,
            expected_revision: view.revision,
            request_id: String::new(),
            controller_epoch: view.controller_epoch,
            commands,
        };
        let Some(request_id) = self.bbk_request_id() else {
            return;
        };
        let request = CommandRequest {
            request_id,
            ..request
        };
        self.bbk.busy = true;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move { client.bbk_command(&request).await },
            State::bbk_receipt,
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    fn bbk_run_autopilot(&mut self) {
        let Some(view) = self.bbk.view.as_ref() else {
            return;
        };
        if self.fixture {
            return;
        }
        let public_view = view.public_view;
        let perspective = if public_view {
            let Some(unit) = view.active() else {
                return;
            };
            // The opposite side receives a redacted receipt while the companion drives
            // the active unit. The displayed board is independently reloaded as Public.
            unit.team.other()
        } else {
            self.bbk.viewer().team()
        };
        let request = AutopilotRequest {
            session: view.session.clone(),
            perspective,
            expected_revision: view.revision,
            request_id: String::new(),
            controller_epoch: view.controller_epoch,
        };
        let Some(request_id) = self.bbk_request_id() else {
            return;
        };
        let request = AutopilotRequest {
            request_id,
            ..request
        };
        let progress = AutopilotProgressQuery {
            session: request.session.clone(),
            perspective: request.perspective,
            revision: request.expected_revision,
        };
        self.bbk.busy = true;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move {
                let mut receipt = client.bbk_autopilot(&request).await?;
                if public_view {
                    receipt.view = read_bbk_view(&client, request.session, Viewer::Public).await?;
                    receipt.events.clear();
                    receipt.autopilot.clear();
                }
                Ok(receipt)
            },
            State::bbk_receipt,
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
            self.bbk.error = Some("The Embedded BBK service is unavailable".to_owned());
        } else if !public_view {
            self.bbk.progress = Some(progress);
            self.bbk.progress_at = self.clock;
        }
    }

    fn bbk_poll_progress(&mut self) {
        let Some(query) = self.bbk.progress.clone() else {
            return;
        };
        let expected = query.clone();
        self.bbk.progress_request = self.bbk_launch(
            move |client| async move { client.bbk_autopilot_progress(&query).await },
            move |state, result| {
                state.bbk.progress_request = None;
                if state.bbk.progress.as_ref() != Some(&expected) {
                    return;
                }
                if let (Ok(Some(progress)), Some(view)) = (result, state.bbk.view.as_ref()) {
                    if let Some(frame) = state.bbk.narration.progress(view, &progress) {
                        state.bbk.progress_frame = Some(frame);
                    }
                }
            },
        );
    }

    fn bbk_receipt(state: &mut State, result: Result<CommandReceipt, String>) {
        state.bbk.busy = false;
        state.bbk.game_request = None;
        state.bbk.clear_progress();
        match result {
            Ok(receipt) => {
                state.bbk.notice = receipt.rejection.as_ref().map(|r| r.message.clone());
                if let Some(before) = state
                    .bbk
                    .view
                    .as_ref()
                    .filter(|_| !receipt.view.public_view)
                {
                    state.bbk.narration.receipt(before, &receipt);
                }
                state.bbk.recent.extend(receipt.events);
                state.bbk.recent.sort_by_key(|event| event.seq);
                state.bbk.recent.dedup_by_key(|event| event.seq);
                let excess = state.bbk.recent.len().saturating_sub(40);
                state.bbk.recent.drain(..excess);
                state
                    .bbk
                    .details
                    .trim_live(&receipt.view, state.bbk.narration.selected);
                state.bbk.view = Some(receipt.view);
                state.bbk.error = None;
            }
            Err(error) => state.bbk.error = Some(error),
        }
        state.bbk_apply_pending_perspective();
    }

    pub(crate) fn bbk_pause(&mut self, pause: bool) {
        if self.bbk.busy {
            self.bbk.pending_pause = Some(pause);
            return;
        }
        let Some(view) = self.bbk.view.as_ref() else {
            return;
        };
        if view.status == SessionStatus::Finished || !is_classic(view) {
            return;
        }
        let public_view = view.public_view;
        let request = ControlRequest {
            session: view.session.clone(),
            perspective: self.bbk.viewer().team(),
            request_id: String::new(),
            controllers: Vec::new(),
        };
        let Some(request_id) = self.bbk_request_id() else {
            return;
        };
        let request = ControlRequest {
            request_id,
            ..request
        };
        self.bbk.busy = true;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move {
                let view = if pause {
                    client.bbk_pause(&request).await?
                } else {
                    client.bbk_resume(&request).await?
                };
                if public_view {
                    read_bbk_view(&client, request.session, Viewer::Public).await
                } else {
                    Ok(view)
                }
            },
            |state, result| {
                state.bbk.busy = false;
                state.bbk.game_request = None;
                match result {
                    Ok(view) => state.bbk.view = Some(view),
                    Err(error) => state.bbk.error = Some(error),
                }
                state.bbk_apply_pending_perspective();
            },
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    // ---- Data → BBK ----------------------------------------------------------------------

    pub(crate) fn open_bbk_data(&mut self) {
        if self.handoff_bbk_studio() {
            return;
        }
        self.close_bbk_data();
        self.bbk.data_open = true;
        self.bbk.sessions = Load::Loading;
        self.refresh_apps();
        self.bbk_load_sessions();
    }

    pub(crate) fn close_bbk_data(&mut self) {
        self.bbk.lab = lab::Lab::default();
        self.bbk.data_open = false;
        self.bbk.sessions = Load::Idle;
        self.bbk.sessions_cursor = None;
        self.bbk.timeline = None;
        self.bbk.timeline_error = None;
        self.bbk.sessions_request = None;
        self.bbk.sessions_request_generation = self.bbk.sessions_request_generation.wrapping_add(1);
        self.bbk.history_request = None;
        self.bbk.history_request_generation = self.bbk.history_request_generation.wrapping_add(1);
    }

    pub(crate) fn reset_bbk_authority(&mut self) {
        self.bbk = BbkState::default();
    }

    pub(crate) fn bbk_load_sessions(&mut self) {
        if self.bbk.sessions_request.is_some() || self.fixture {
            return;
        }
        let query = SessionsQuery {
            cursor: self.bbk.sessions_cursor.clone(),
            limit: Some(20),
        };
        let append = query.cursor.is_some();
        self.bbk.sessions_request_generation = self.bbk.sessions_request_generation.wrapping_add(1);
        let generation = self.bbk.sessions_request_generation;
        self.bbk.sessions_request = self.bbk_launch(
            move |client| async move { client.bbk_sessions(&query).await },
            move |state, result| state.bbk_complete_sessions(generation, append, result),
        );
        if self.bbk.sessions_request.is_none() && !self.fixture {
            self.bbk.sessions = Load::Failed("Apps need the Embedded backend".to_owned());
        }
    }

    fn bbk_complete_sessions(
        &mut self,
        generation: u64,
        append: bool,
        result: Result<SessionsPage, String>,
    ) {
        if self.bbk.sessions_request_generation != generation || !self.apps_supported() {
            return;
        }
        self.bbk.sessions_request = None;
        match result {
            Ok(page) => {
                let mut rows = match std::mem::take(&mut self.bbk.sessions) {
                    Load::Ready(rows) if append => rows,
                    _ => Vec::new(),
                };
                for row in page.sessions {
                    if !rows.iter().any(|known| known.session == row.session) {
                        rows.push(row);
                    }
                }
                self.bbk.sessions = Load::Ready(rows);
                self.bbk.sessions_cursor = page.next_cursor;
            }
            Err(error) => self.bbk.sessions = Load::Failed(error),
        }
    }

    pub(crate) fn bbk_open_timeline(&mut self, summary: &SessionSummary) {
        if self.handoff_app(
            crate::workspace_navigation::WorkspaceRoute::Bbk,
            Some(summary.session.clone()),
        ) {
            return;
        }
        if self.bbk_timeline_viewer().public() && !self.bbk_public_view_supported() {
            self.bbk.timeline_viewer = None;
        }
        self.bbk.details = Details::default();
        self.bbk.timeline = Some(Timeline {
            session: summary.session.clone(),
            name: summary.name.clone(),
            known_finished: summary.status == SessionStatus::Finished,
            speed: 1.0,
            ..Timeline::default()
        });
        self.bbk.timeline_error = None;
        self.bbk_load_history(None);
    }

    pub(crate) fn bbk_timeline_viewer(&self) -> Viewer {
        self.bbk.timeline_viewer.unwrap_or(Viewer::Player(Team::P1))
    }

    pub(crate) fn bbk_set_timeline_viewer(&mut self, viewer: Viewer) {
        if viewer == self.bbk_timeline_viewer()
            || (viewer.public() && !self.bbk_public_view_supported())
        {
            return;
        }
        self.bbk.timeline_viewer = Some(viewer);
        self.bbk.details = Details::default();
        if let Some(timeline) = self.bbk.timeline.as_mut() {
            timeline.restore_turn = timeline
                .current()
                .map(|record| record.turn)
                .or(timeline.restore_turn);
            timeline.turns.clear();
            timeline.next_after_turn = None;
            timeline.selected = 0;
            timeline.event = None;
            timeline.playing = false;
            timeline.reset_preview();
            timeline.details_only = false;
            timeline.jumping = false;
            timeline.saved_turns.clear();
            timeline.unavailable_turn = None;
        }
        self.bbk_load_history(None);
    }

    /// Load recorded turns. Playback never computes, rolls or spends anything.
    pub(crate) fn bbk_load_history(&mut self, after_turn: Option<u32>) {
        self.bbk.timeline_error = None;
        let Some(timeline) = self.bbk.timeline.as_ref() else {
            return;
        };
        if self.fixture {
            return;
        }
        let viewer = self.bbk_timeline_viewer();
        let query = HistoryQuery {
            session: timeline.session.clone(),
            perspective: viewer.team(),
            public_view: viewer.public(),
            after_turn,
            limit: None,
        };
        self.bbk.history_request_generation = self.bbk.history_request_generation.wrapping_add(1);
        let generation = self.bbk.history_request_generation;
        self.bbk.history_request = self.bbk_launch(
            move |client| async move { client.bbk_history(&query).await },
            move |state, result| state.bbk_complete_history(generation, viewer, after_turn, result),
        );
    }

    fn bbk_complete_history(
        &mut self,
        generation: u64,
        viewer: Viewer,
        after_turn: Option<u32>,
        result: Result<HistoryPage, String>,
    ) {
        if self.bbk.history_request_generation != generation || !self.apps_supported() {
            return;
        }
        self.bbk.history_request = None;
        let Some(timeline) = self.bbk.timeline.as_mut() else {
            return;
        };
        match result {
            Ok(page)
                if page.session == timeline.session
                    && page.perspective == viewer.team()
                    && page.public_view == viewer.public()
                    && page.turns.iter().all(|turn| {
                        turn.end.public_view == viewer.public()
                            && turn.end.perspective == viewer.team()
                            && turn.end.session == timeline.session
                    }) =>
            {
                let first_page = after_turn.is_none();
                if first_page {
                    timeline.turns.clear();
                }
                timeline.turns.extend(page.turns);
                timeline.known_finished = timeline.is_finished();
                timeline.next_after_turn = page.next_after_turn;
                timeline.live_revision = page.live_revision;
                timeline.select_loaded_turn(first_page);
                self.bbk.timeline_error = None;
                if let Some(next) = page.next_after_turn {
                    self.bbk_load_history(Some(next));
                }
            }
            Ok(_) => {
                self.bbk.timeline_error =
                    Some("The companion returned a different board view.".to_owned());
            }
            Err(error) => self.bbk.timeline_error = Some(error),
        }
    }

    /// "Resume current game" opens the authoritative live head, never the scrubbed past.
    pub(crate) fn bbk_resume_from_timeline(&mut self, tx: &mut rune::Tx) {
        let Some(timeline) = self.bbk.timeline.as_ref().filter(|t| t.can_resume()) else {
            return;
        };
        self.open_bbk(Some(timeline.session.clone()), tx);
    }
}

fn fixture_unit(
    id: &str,
    team: Team,
    kind: UnitKind,
    cell: Cell,
    controller: Controller,
) -> UnitView {
    UnitView {
        id: id.to_owned(),
        team,
        kind,
        cell,
        health: 5,
        shield: u8::from(kind == UnitKind::Knight),
        ap: 5,
        alive: true,
        controller,
        fright: fleetworks_contracts::bbk::Fright::None,
        free_steps: u8::from(kind == UnitKind::Knight),
        attacks: 0,
        field: (kind == UnitKind::Banner).then(|| fleetworks_contracts::bbk::FieldView {
            active: false,
            radius: Ruleset::current().field_radius,
            ghosts: vec![fleetworks_contracts::bbk::GhostView {
                slot: 0,
                ready: true,
                pending: false,
            }],
        }),
    }
}

/// Synthetic live view for fixtures and tests: three units a side, one hidden bomb each.
pub(crate) fn fixture_view(perspective: Team, active: &str, autopilot: bool) -> SessionView {
    let mut units = vec![
        fixture_unit(
            "P1-K1",
            Team::P1,
            UnitKind::Knight,
            Cell::new(5, 10),
            Controller::Manual,
        ),
        fixture_unit(
            "P1-B1",
            Team::P1,
            UnitKind::Bomber,
            Cell::new(8, 11),
            Controller::Autopilot,
        ),
        fixture_unit(
            "P1-F1",
            Team::P1,
            UnitKind::Banner,
            Cell::new(2, 11),
            Controller::Manual,
        ),
        fixture_unit(
            "P2-K1",
            Team::P2,
            UnitKind::Knight,
            Cell::new(5, 6),
            Controller::Manual,
        ),
        fixture_unit(
            "P2-B1",
            Team::P2,
            UnitKind::Bomber,
            Cell::new(9, 3),
            Controller::Autopilot,
        ),
        fixture_unit(
            "P2-F1",
            Team::P2,
            UnitKind::Banner,
            Cell::new(11, 2),
            Controller::Manual,
        ),
    ];
    if let Some(field) = units[5].field.as_mut() {
        field.active = true;
        field.ghosts.push(fleetworks_contracts::bbk::GhostView {
            slot: 1,
            ready: false,
            pending: false,
        });
    }
    if !autopilot {
        if let Some(unit) = units.iter_mut().find(|unit| unit.id == active) {
            unit.controller = Controller::Manual;
        }
    }
    units[3].shield = 0;
    units[3].health = 4;
    units[3].fright = fleetworks_contracts::bbk::Fright::Pending;
    let bombs = [
        fleetworks_contracts::bbk::BombView {
            id: "BM1".into(),
            team: Team::P1,
            cell: Cell::new(6, 7),
            fuse_ends_turn: 7,
            public: false,
        },
        fleetworks_contracts::bbk::BombView {
            id: "BM2".into(),
            team: Team::P2,
            cell: Cell::new(4, 8),
            fuse_ends_turn: 8,
            public: false,
        },
    ]
    .into_iter()
    .filter(|bomb| bomb.team == perspective)
    .collect();
    SessionView {
        v: BBK_PROTOCOL_VERSION,
        session: "bbk-fixture".into(),
        name: "Game 2026-12-05 10:30".into(),
        created_at: "2026-12-05T15:30:00Z".into(),
        ruleset_version: Ruleset::current().version,
        revision: 21,
        turn: 6,
        status: SessionStatus::Active,
        perspective,
        public_view: false,
        first_team: Team::P1,
        active_unit: Some(active.to_owned()),
        order: [
            vec!["P1-K1".into(), "P1-B1".into(), "P1-F1".into()],
            vec!["P2-K1".into(), "P2-B1".into(), "P2-F1".into()],
        ],
        upcoming: vec!["P2-B1".into(), "P1-F1".into(), "P2-F1".into()],
        units,
        bombs,
        outcome: None,
        controller_epoch: 2,
        environment: None,
        autopilot: AutopilotAvailability::ready(),
    }
}

/// Synthetic unit projection from the handoff board at either of its two clock phases.
fn fixture_v4_view(midnight: bool, autopilot: bool, mode: GameMode) -> SessionView {
    fixture_v4_board(midnight, autopilot, mode, Viewer::Player(Team::P1))
}

fn fixture_v4_board(
    midnight: bool,
    autopilot: bool,
    mode: GameMode,
    viewer: Viewer,
) -> SessionView {
    let mut view = fixture_view(Team::P1, "P1-B1", autopilot);
    view.name = "Visibility field".into();
    view.ruleset_version = RULESET_V4.version;
    let positions = [[2, 11], [4, 9], [3, 11], [11, 9], [9, 6], [3, 6]];
    for (unit, cell) in view.units.iter_mut().zip(positions) {
        unit.cell = Cell::from(cell);
    }
    let observer = view.active().expect("the fixture keeps its observer");
    let origin = observer.cell;
    let structures = [
        [[8, 4], [8, 5], [8, 6], [8, 7], [9, 4], [9, 5]],
        [[1, 2], [2, 2], [3, 2], [1, 3], [2, 3], [3, 3]],
    ]
    .into_iter()
    .map(|structure| structure.into_iter().map(Cell::from).collect())
    .collect();
    let control_zone = if mode == GameMode::Control {
        [[6, 6], [6, 7], [7, 6], [7, 7]]
            .into_iter()
            .map(Cell::from)
            .collect()
    } else {
        Vec::new()
    };
    let mut environment = BoardEnvironment {
        mode,
        hour: if midnight { 0 } else { 12 },
        completed_turns: if midnight { 18 } else { 12 },
        sight_radius: if midnight { 5 } else { 8 },
        structures,
        control_zone,
        visible_cells: Vec::new(),
        known_cells: Vec::new(),
        last_seen: Vec::new(),
        last_seen_bombs: Vec::new(),
        scores: if mode == GameMode::Control {
            [3, 2]
        } else {
            [0, 0]
        },
        observer: Some(observer.id.clone()),
        active_controller: Some(observer.controller),
    };
    for y in 0..RULESET_V4.board_size {
        for x in 0..RULESET_V4.board_size {
            let cell = Cell::new(x, y);
            let distance = origin.distance(cell);
            if distance <= 8 && environment.clear_line(origin, cell) {
                environment.known_cells.push(cell);
                if distance <= environment.sight_radius {
                    environment.visible_cells.push(cell);
                }
            }
        }
    }
    if !viewer.public() {
        view.units.retain(|unit| {
            if environment.visible_cells.contains(&unit.cell) {
                return true;
            }
            if environment.known_cells.contains(&unit.cell) {
                environment.last_seen.push(RememberedContact {
                    unit: unit.id.clone(),
                    team: unit.team,
                    kind: unit.kind,
                    cell: unit.cell,
                    turn: 13,
                });
            }
            false
        });
    }
    view.bombs.clear();
    view.upcoming.clear();
    view.turn = environment.completed_turns + 1;
    view.revision += u64::from(environment.completed_turns);
    view.environment = Some(environment);
    if viewer.public() {
        clear_fixture_player_observation(&mut view);
        view.public_view = true;
    }
    view
}

fn clear_fixture_player_observation(view: &mut SessionView) {
    view.bombs.clear();
    if let Some(environment) = &mut view.environment {
        environment.observer = None;
        environment.visible_cells.clear();
        environment.known_cells.clear();
        environment.last_seen.clear();
        environment.last_seen_bombs.clear();
    }
}

/// Fixture only: a recorded Auto pilot decision for P1's Bomber, as the companion would
/// project it for P1. `source` picks a model choice or a fallback with its reason.
pub(crate) fn fixture_decision(
    source: fleetworks_contracts::bbk::DecisionSource,
) -> AutopilotDecision {
    use fleetworks_contracts::bbk::DecisionSource;
    use fleetworks_contracts::bbk::DecisionStage;
    use fleetworks_contracts::bbk::FallbackReason;
    use fleetworks_contracts::bbk::PlanView;
    use fleetworks_contracts::bbk::Posture;
    use fleetworks_contracts::bbk::StageKind;
    use fleetworks_contracts::bbk::StageOption;
    let model = source == DecisionSource::Autopilot;
    let plan = |choice: &str, score: i64, summary: &str, commands: Vec<Command>| PlanView {
        choice: choice.into(),
        commands,
        score,
        summary: summary.into(),
    };
    let plans = vec![
        plan(
            "A1",
            -30,
            "Move to [6, 11] (2 steps)",
            vec![
                Command::Move {
                    to: Cell::new(7, 11),
                },
                Command::Move {
                    to: Cell::new(6, 11),
                },
                Command::EndTurn,
            ],
        ),
        plan(
            "A2",
            -65,
            "Move to [7, 10] (2 steps), then throw at [5, 9]",
            vec![
                Command::Move {
                    to: Cell::new(8, 10),
                },
                Command::Move {
                    to: Cell::new(7, 10),
                },
                Command::ThrowBomb {
                    cell: Cell::new(5, 9),
                },
                Command::EndTurn,
            ],
        ),
        plan(
            "A3",
            -100,
            "Plant at [8, 10]",
            vec![
                Command::PlantBomb {
                    cell: Cell::new(8, 10),
                },
                Command::EndTurn,
            ],
        ),
    ];
    let view = "BBK tactics on a 14x14 grid. TASK for P1-B1, a bomber of team P1.\n\
        You: cell 8,11 health 5 shield 0 AP 5.\n\
        Units:\n\
        - ally knight at 5,10 health 5 shield 1\n\
        - ally banner at 2,11 health 5 shield 0\n\
        - enemy knight at 5,6 health 4 shield 0\n\
        - enemy bomber at 9,3 health 5 shield 0\n\
        - enemy banner at 11,2 health 5 shield 0 field on\n\
        - your bomb at 6,7\n";
    let posture_prompt = format!(
        "{}Postures:\n\
         - advance: close in, set up or deal damage, never end at lethal risk\n\
         - retreat: get safe, leave threat ranges, fields and bomb cells\n\
         - end: end the turn now and do nothing\nPosture:",
        view.replace("TASK", "Choose a posture")
    );
    let route_prompt = format!(
        "{}Posture: ADVANCE\nRoutes:\n\
         1. A1: Move to [6, 11] (2 steps)\n\
         2. A2: Move to [7, 10] (2 steps), then throw at [5, 9]\n\
         3. A3: Plant at [8, 10]\n\
         0. End turn\nBest route number:",
        view.replace("TASK", "Choose a route")
    );
    let option = |label: &str, summary: &str, planner: Option<i64>, scored: Option<(i32, u16)>| {
        StageOption {
            label: label.into(),
            summary: summary.into(),
            planner_score: planner,
            logit_milli: scored.map(|(logit, _)| logit),
            probability_permille: scored.map(|(_, share)| share),
        }
    };
    let scored = |logit: i32, share: u16| model.then_some((logit, share));
    let stage =
        |kind: StageKind, prompt: String, options: Vec<StageOption>, choice: &str, raw: &str| {
            DecisionStage {
                stage: kind,
                prompt: model.then_some(prompt),
                options,
                choice: choice.into(),
                source,
                reason: (!model).then_some(FallbackReason::Busy),
                raw_label: model.then(|| raw.into()),
                wrote: model.then(|| {
                    let name = if kind == StageKind::Posture {
                        "posture"
                    } else {
                        "route"
                    };
                    format!(r#"{{"v":2,"decision":"D18_2","stage":"{name}","choice":"{choice}"}}"#)
                }),
                latency_ms: Some(if model { 290 } else { 0 }),
                prompt_tokens: model.then_some(if kind == StageKind::Posture { 118 } else { 164 }),
                token_limit: model.then_some(1024),
                note: None,
            }
        };
    let stages = vec![
        stage(
            StageKind::Posture,
            posture_prompt,
            vec![
                option("ADVANCE", "", Some(-130), scored(1830, 546)),
                option("RETREAT", "", Some(-170), scored(1210, 293)),
                option("END_TURN", "", Some(-170), scored(610, 161)),
            ],
            "ADVANCE",
            "advance",
        ),
        stage(
            StageKind::Route,
            route_prompt,
            vec![
                option(
                    "A1",
                    "Move to [6, 11] (2 steps)",
                    Some(-30),
                    scored(1400, 333),
                ),
                option(
                    "A2",
                    "Move to [7, 10] (2 steps), then throw at [5, 9]",
                    Some(-65),
                    scored(1750, 473),
                ),
                option("A3", "Plant at [8, 10]", Some(-100), scored(400, 101)),
                option("END_TURN", "End turn", None, scored(200, 83)),
            ],
            if model { "A2" } else { "A1" },
            "2",
        ),
    ];
    AutopilotDecision {
        v: 2,
        decision: "D18_2".into(),
        turn: 5,
        revision: 18,
        unit: "P1-B1".into(),
        team: Team::P1,
        posture: Some(Posture::Advance),
        stages,
        plans,
        choice: Some(if model { "A2" } else { "A1" }.into()),
        source,
        ran: if model { 2 } else { 3 },
        cut_short: model,
        hidden: false,
        reason_text: model
            .then(|| "The throw hits the enemy Knight while it has no shield.".into()),
        reason_missing: (!model).then_some(FallbackReason::Busy),
        reason_ms: model.then_some(640),
        reason_max_tokens: model.then_some(40),
        policy: None,
    }
}

fn fixture_policy(fallback: bool) -> AutopilotDecision {
    use fleetworks_contracts::bbk::DecisionSource;
    use fleetworks_contracts::bbk::FallbackReason;
    use fleetworks_contracts::bbk::PolicyDecision;
    use fleetworks_contracts::bbk::RouteProjection;

    let source = if fallback {
        DecisionSource::Fallback
    } else {
        DecisionSource::Autopilot
    };
    let mut decision = fixture_decision(source);
    for stage in &mut decision.stages {
        stage.prompt = None;
        stage.raw_label = None;
        stage.wrote = None;
        stage.prompt_tokens = None;
        stage.token_limit = None;
        stage.reason = fallback.then_some(FallbackReason::MissingPolicy);
        for option in &mut stage.options {
            option.probability_permille = None;
        }
        stage.options.sort_by_key(|option| {
            std::cmp::Reverse(if fallback {
                option.planner_score
            } else {
                option.logit_milli.map(i64::from)
            })
        });
    }
    decision.v = fleetworks_contracts::bbk::AUTOPILOT_RECORD_VERSION;
    decision.turn = 6;
    decision.revision = 21;
    decision.ran = 0;
    decision.cut_short = false;
    decision.reason_text = None;
    decision.reason_missing = None;
    decision.reason_ms = None;
    decision.reason_max_tokens = None;
    decision.policy = Some(PolicyDecision {
        model_version: (!fallback).then_some(1),
        checksum: None,
        feature_schema: 1,
        ruleset: 3,
        planner_version: 1,
        latency_ms: 10,
        fallback: fallback.then_some(FallbackReason::MissingPolicy),
        observation: Some(Box::new(fixture_view(Team::P1, "P1-B1", true))),
        routes: vec![
            RouteProjection {
                choice: "A1".into(),
                ap_cost: 2,
                enemy_damage: 0,
                ally_damage: 0,
                incoming_threat: 1,
                allied_ghosts: 0,
                enemy_ghosts: 0,
                raw_score: None,
                features: Vec::new(),
            },
            RouteProjection {
                choice: "A2".into(),
                ap_cost: 4,
                enemy_damage: 3,
                ally_damage: 0,
                incoming_threat: 2,
                allied_ghosts: 1,
                enemy_ghosts: 1,
                raw_score: (!fallback).then(|| "1.7504238".to_owned()),
                features: vec!["0.3846154".to_owned(), "0.84615386".to_owned()],
            },
            RouteProjection {
                choice: "A3".into(),
                ap_cost: 2,
                enemy_damage: 0,
                ally_damage: 0,
                incoming_threat: 3,
                allied_ghosts: 0,
                enemy_ghosts: 0,
                raw_score: None,
                features: Vec::new(),
            },
            RouteProjection {
                choice: "END_TURN".into(),
                ap_cost: 0,
                enemy_damage: 0,
                ally_damage: 0,
                incoming_threat: 2,
                allied_ghosts: 0,
                enemy_ghosts: 0,
                raw_score: None,
                features: Vec::new(),
            },
        ],
    });
    decision
}

impl State {
    /// Fixture only: seed a synthetic Apps/BBK scene with no companion. Unknown names
    /// return `false`.
    pub fn seed_bbk_fixture(&mut self, scene: &str) -> bool {
        use fleetworks_contracts::bbk::AppEntry;
        use fleetworks_contracts::bbk::AppPhase;
        use fleetworks_contracts::bbk::BBK_APP_ID;

        if !self.fixture {
            return false;
        }
        self.backend_kind = fleetworks_workstation::native::BackendKind::Local;
        let app = |phase: AppPhase| AppEntry {
            id: BBK_APP_ID.into(),
            title: fleetworks_contracts::bbk::BBK_TITLE.into(),
            subtitle: fleetworks_contracts::bbk::BBK_SUBTITLE.into(),
            phase,
            detail: (phase == AppPhase::Starting).then(|| "BBK is starting".to_owned()),
            resume_session: (phase == AppPhase::Ready).then(|| "bbk-fixture".to_owned()),
            capabilities: vec![
                BBK_SIMULATION_CAPABILITY.to_owned(),
                BBK_PUBLIC_VIEW_CAPABILITY.to_owned(),
                BBK_PLANNER_CAPABILITY.to_owned(),
            ],
        };
        self.bbk.apps = Load::Ready(AppsStatus {
            apps: vec![app(AppPhase::Ready)],
        });
        let game = |state: &mut State, view: SessionView| {
            state.page = crate::app::Page::Bbk;
            state.bbk.screen = Screen::Game;
            state.bbk.viewer = Some(if view.public_view {
                Viewer::Public
            } else {
                Viewer::Player(view.perspective)
            });
            state.bbk.view = Some(view);
        };
        match scene {
            "workstation" | "apps" => {
                self.advertise_watch_fixture();
                self.page = crate::app::Page::Workstation;
            }
            "catalog" => {
                self.page = crate::app::Page::Bbk;
                self.bbk.screen = Screen::Catalog;
                self.bbk.sessions = Load::Ready(Vec::new());
            }
            "apps-starting" => {
                self.bbk.apps = Load::Ready(AppsStatus {
                    apps: vec![app(AppPhase::Starting)],
                });
                self.page = crate::app::Page::Bbk;
                self.bbk.screen = Screen::Catalog;
                self.bbk.sessions = Load::Ready(Vec::new());
            }
            "setup" => {
                self.page = crate::app::Page::Bbk;
                self.bbk.screen = Screen::Setup;
                self.bbk.setup.rosters[1] = vec![
                    RosterEntry::new(UnitKind::Knight, false),
                    RosterEntry::new(UnitKind::Knight, false),
                ];
            }
            "v4-setup" => {
                self.page = crate::app::Page::Bbk;
                self.bbk.screen = Screen::Setup;
                self.bbk_toggle_autopilot(Team::P1, 1);
                self.bbk_toggle_autopilot(Team::P2, 0);
            }
            "v4-noon" | "v4-midnight" => {
                game(
                    self,
                    fixture_v4_view(scene == "v4-midnight", false, GameMode::Classic),
                );
            }
            "v4-public" => game(
                self,
                fixture_v4_board(false, false, GameMode::Classic, Viewer::Public),
            ),
            "game" => game(self, fixture_view(Team::P1, "P1-K1", false)),
            "trace" => {
                game(self, fixture_view(Team::P1, "P1-K1", false));
                self.bbk_board_down(Cell::new(5, 10));
                for cell in [Cell::new(6, 10), Cell::new(7, 10), Cell::new(7, 9)] {
                    self.bbk_board_drag(cell);
                }
            }
            "confirm" => {
                game(self, fixture_view(Team::P1, "P1-K1", false));
                self.bbk_board_down(Cell::new(5, 10));
                for cell in [Cell::new(6, 10), Cell::new(7, 10), Cell::new(7, 9)] {
                    self.bbk_board_drag(cell);
                }
                self.bbk_board_up(Cell::new(7, 9), true);
            }
            "target" => {
                game(self, fixture_view(Team::P1, "P1-B1", false));
                self.bbk_choose_action(ActionKind::PlantBomb);
            }
            "autopilot"
            | "autopilot-io"
            | "autopilot-io-route"
            | "autopilot-execute"
            | "autopilot-published"
            | "autopilot-fallback"
            | "autopilot-opponent"
            | "turn-transition"
            | "autopilot-expanded" => {
                use fleetworks_contracts::bbk::AutopilotProgress;
                use fleetworks_contracts::bbk::AutopilotProgressEvent;
                use fleetworks_contracts::bbk::EventKind;
                use fleetworks_contracts::bbk::StageKind;

                let opponent = scene == "autopilot-opponent";
                let unit_id = if opponent { "P2-B1" } else { "P1-B1" };
                let view = fixture_view(Team::P1, unit_id, true);
                let mut decision = fixture_policy(scene == "autopilot-fallback");
                if opponent {
                    decision.team = Team::P2;
                    decision.unit = unit_id.to_owned();
                }
                let mut events = vec![AutopilotProgressEvent::Observe {
                    view: (!opponent).then(|| Box::new(view.clone())),
                }];
                if scene != "autopilot" {
                    events.push(AutopilotProgressEvent::Posture {
                        stage: (!opponent)
                            .then(|| decision.stage(StageKind::Posture).unwrap().clone()),
                    });
                }
                if !matches!(scene, "autopilot" | "autopilot-io") {
                    events.push(AutopilotProgressEvent::Route {
                        decision: (!opponent).then(|| Box::new(decision.clone())),
                    });
                }
                if matches!(
                    scene,
                    "autopilot-execute"
                        | "autopilot-published"
                        | "autopilot-expanded"
                        | "turn-transition"
                ) {
                    let record = |seq, kind| EventRecord {
                        seq,
                        parent: None,
                        turn: 6,
                        revision: 22,
                        kind,
                    };
                    events.push(AutopilotProgressEvent::Execute {
                        revision: 22,
                        events: vec![
                            record(
                                41,
                                EventKind::Moved {
                                    unit: unit_id.to_owned(),
                                    from: Cell::new(8, 11),
                                    to: Cell::new(7, 11),
                                    free_step: false,
                                },
                            ),
                            record(
                                42,
                                EventKind::Explosion {
                                    bomb: None,
                                    cell: Cell::new(5, 6),
                                    cause: fleetworks_contracts::bbk::ExplosionCause::Throw,
                                },
                            ),
                            record(
                                43,
                                EventKind::Damage {
                                    target: "P2-K1".to_owned(),
                                    health_loss: 4,
                                    shield_loss: 0,
                                    health: 0,
                                    shield: 0,
                                },
                            ),
                            record(
                                44,
                                EventKind::UnitDefeated {
                                    unit: "P2-K1".to_owned(),
                                },
                            ),
                        ],
                    });
                }
                if matches!(
                    scene,
                    "autopilot-published" | "autopilot-expanded" | "turn-transition"
                ) {
                    events.push(AutopilotProgressEvent::Published {
                        revision: 22,
                        interrupted: true,
                        rejection: None,
                    });
                }
                let progress = AutopilotProgress {
                    session: view.session.clone(),
                    revision: view.revision,
                    turn: view.turn,
                    unit: unit_id.to_owned(),
                    team: if opponent { Team::P2 } else { Team::P1 },
                    events,
                };
                game(self, view.clone());
                self.bbk.progress_frame = self.bbk.narration.progress(&view, &progress);
                if matches!(
                    scene,
                    "autopilot-published" | "autopilot-expanded" | "turn-transition"
                ) {
                    let mut next = self.bbk.progress_frame.take().unwrap_or(view);
                    next.turn = 7;
                    next.active_unit = Some("P2-B1".to_owned());
                    self.bbk.view = Some(next);
                    if scene != "turn-transition" {
                        self.bbk.narration.selected = Some(6);
                    }
                    if scene == "autopilot-expanded" {
                        for (row, revision) in [
                            ("bbk-stage-route", 21),
                            ("bbk-route-A2", 21),
                            ("bbk-committed-43", 22),
                            ("bbk-stage-published", 21),
                        ] {
                            crate::bbk_narration::expand_fixture(self, 6, revision, row);
                        }
                    }
                }
            }
            "finished" => {
                let mut view = fixture_view(Team::P1, "P1-K1", false);
                view.active_unit = None;
                view.status = SessionStatus::Finished;
                view.outcome = Some(fleetworks_contracts::bbk::Outcome::Winner { team: Team::P1 });
                game(self, view);
            }
            "ghost-acquired" => {
                use fleetworks_contracts::bbk::EventKind;
                let mut view = fixture_view(Team::P1, "P1-F1", false);
                view.units[2].cell = Cell::new(5, 6);
                view.units[5].cell = Cell::new(7, 6);
                view.units[3].cell = Cell::new(6, 6);
                let field = view.units[2].field.as_mut().expect("Banner fixture");
                field.active = true;
                view.units[3].alive = false;
                view.units[3].health = 0;
                let acquired = EventRecord {
                    seq: 48,
                    parent: Some(47),
                    turn: 6,
                    revision: 21,
                    kind: EventKind::GhostAcquired {
                        banner: "P1-F1".into(),
                        defeated: "P2-K1".into(),
                        ghost: 1,
                        count: 2,
                    },
                };
                let overlap = EventRecord {
                    seq: 49,
                    parent: Some(47),
                    turn: 6,
                    revision: 21,
                    kind: EventKind::GhostAcquired {
                        banner: "P2-F1".into(),
                        defeated: "P2-K1".into(),
                        ghost: 2,
                        count: 3,
                    },
                };
                for event in [&acquired, &overlap] {
                    view.apply_recorded(&event.kind);
                }
                game(self, view.clone());
                self.bbk.recent = vec![acquired, overlap];
                self.bbk.narration.receipt(
                    &view,
                    &CommandReceipt {
                        accepted: 1,
                        revision: 21,
                        rejection: None,
                        interrupted: false,
                        replayed: false,
                        source: fleetworks_contracts::bbk::DecisionSource::Manual,
                        events: self.bbk.recent.clone(),
                        view: view.clone(),
                        autopilot: Vec::new(),
                    },
                );
            }
            "hidden-bomb-p2" => game(self, fixture_view(Team::P2, "P2-K1", false)),
            "ghost-entry" => {
                game(self, fixture_view(Team::P1, "P1-K1", false));
                self.bbk.recent = vec![
                    EventRecord {
                        seq: 40,
                        parent: None,
                        turn: 6,
                        revision: 21,
                        kind: fleetworks_contracts::bbk::EventKind::GhostAttack {
                            banner: "P2-F1".into(),
                            ghost: 1,
                            target: "P1-K1".into(),
                            trigger: fleetworks_contracts::bbk::GhostTrigger::Entry,
                        },
                    },
                    EventRecord {
                        seq: 41,
                        parent: Some(40),
                        turn: 6,
                        revision: 21,
                        kind: fleetworks_contracts::bbk::EventKind::FrightenRoll {
                            target: "P1-K1".into(),
                            roll: 12,
                            success: true,
                        },
                    },
                ];
            }
            "showcase" => {
                use fleetworks_contracts::bbk::EventKind;
                // Mid-battle: a ghost hits the Knight on entry, P1's thrown bomb has just
                // burst on P2's Knight, and the Knight traces its escape from the field.
                // The bbk-confirm scene captures the controls after that release.
                let mut view = fixture_view(Team::P1, "P1-K1", false);
                view.units[3].health = 2;
                view.units[0].health = 4;
                view.units[0].fright = fleetworks_contracts::bbk::Fright::Pending;
                view.units[5].cell = Cell::new(5, 12);
                game(self, view);
                let record = |seq: u64, parent: Option<u64>, kind: EventKind| EventRecord {
                    seq,
                    parent,
                    turn: 6,
                    revision: 21,
                    kind,
                };
                self.bbk.recent = vec![
                    record(
                        36,
                        None,
                        EventKind::Explosion {
                            bomb: None,
                            cell: Cell::new(5, 6),
                            cause: fleetworks_contracts::bbk::ExplosionCause::Throw,
                        },
                    ),
                    record(
                        37,
                        Some(36),
                        EventKind::Damage {
                            target: "P2-K1".into(),
                            shield_loss: 0,
                            health_loss: 2,
                            health: 2,
                            shield: 0,
                        },
                    ),
                    record(
                        40,
                        None,
                        EventKind::GhostAttack {
                            banner: "P2-F1".into(),
                            ghost: 1,
                            target: "P1-K1".into(),
                            trigger: fleetworks_contracts::bbk::GhostTrigger::Entry,
                        },
                    ),
                    record(
                        41,
                        Some(40),
                        EventKind::Damage {
                            target: "P1-K1".into(),
                            shield_loss: 0,
                            health_loss: 1,
                            health: 4,
                            shield: 0,
                        },
                    ),
                    record(
                        42,
                        Some(40),
                        EventKind::FrightenRoll {
                            target: "P1-K1".into(),
                            roll: 12,
                            success: true,
                        },
                    ),
                ];
                if let Some(view) = self.bbk.view.as_ref() {
                    self.bbk.narration.receipt(
                        view,
                        &CommandReceipt {
                            accepted: 1,
                            revision: 21,
                            rejection: None,
                            interrupted: false,
                            replayed: false,
                            source: fleetworks_contracts::bbk::DecisionSource::Manual,
                            events: self.bbk.recent.clone(),
                            view: view.clone(),
                            autopilot: Vec::new(),
                        },
                    );
                }
                self.bbk_board_down(Cell::new(5, 10));
                for cell in [Cell::new(6, 10), Cell::new(7, 10), Cell::new(7, 9)] {
                    self.bbk_board_drag(cell);
                }
            }
            "studio-laboratory" | "studio-results" => {
                self.page = crate::app::Page::Brain;
                self.bbk.data_open = true;
                return lab::seed(self, scene.trim_start_matches("studio-"));
            }
            "autopilot-io-timeline"
            | "studio-why"
            | "studio-long-name"
            | "studio-alternative"
            | "studio-unavailable" => {
                // Data → BBK: P1's Bomber turn with its recorded decision expanded. Turn 4
                // predates decision records and says so.
                use fleetworks_contracts::bbk::DecisionSource;
                use fleetworks_contracts::bbk::EventKind;
                self.page = crate::app::Page::Brain;
                self.bbk.data_open = true;
                let event = |seq: u64, revision: u64, kind: EventKind| EventRecord {
                    seq,
                    parent: None,
                    turn: 5,
                    revision,
                    kind,
                };
                let action = |seq: u64, revision: u64, ap_cost: u8, ap_left: u8| {
                    event(
                        seq,
                        revision,
                        EventKind::Action {
                            unit: "P1-B1".into(),
                            action: ActionKind::Move,
                            ap_cost,
                            ap_left,
                            controller: Controller::Autopilot,
                            source: DecisionSource::Autopilot,
                        },
                    )
                };
                let moved = |seq: u64, revision: u64, from: Cell, to: Cell| {
                    event(
                        seq,
                        revision,
                        EventKind::Moved {
                            unit: "P1-B1".into(),
                            from,
                            to,
                            free_step: false,
                        },
                    )
                };
                let events = vec![
                    event(
                        30,
                        18,
                        EventKind::TurnStarted {
                            unit: "P1-B1".into(),
                            ap: 5,
                            frightened: false,
                        },
                    ),
                    action(31, 19, 1, 4),
                    moved(32, 19, Cell::new(8, 11), Cell::new(8, 10)),
                    action(33, 20, 1, 3),
                    moved(34, 20, Cell::new(8, 10), Cell::new(7, 10)),
                    event(
                        35,
                        20,
                        EventKind::GhostAttack {
                            banner: "P2-F1".into(),
                            ghost: 1,
                            target: "P1-B1".into(),
                            trigger: fleetworks_contracts::bbk::GhostTrigger::Entry,
                        },
                    ),
                    event(
                        36,
                        21,
                        EventKind::TurnEnded {
                            unit: "P1-B1".into(),
                        },
                    ),
                ];
                let record = |turn: u32, source: DecisionSource, events, autopilot| TurnRecord {
                    turn,
                    unit: Some(if turn == 5 { "P1-B1" } else { "P2-B1" }.to_owned()),
                    controller: Controller::Autopilot,
                    source,
                    end: fixture_view(Team::P1, "P2-B1", true),
                    events,
                    autopilot,
                };
                let decision = fixture_decision(DecisionSource::Autopilot);
                self.bbk.timeline = Some(Timeline {
                    session: "bbk-fixture".into(),
                    name: "Game 2026-12-05 10:30".into(),
                    turns: vec![
                        record(4, DecisionSource::Fallback, Vec::new(), Vec::new()),
                        record(5, DecisionSource::Autopilot, events, vec![decision.clone()]),
                    ],
                    selected: 1,
                    speed: 1.0,
                    expanded: Some(decision.revision),
                    ..Timeline::default()
                });
                if scene == "autopilot-io-timeline" {
                    self.reveal_control("bbk-decision-18-route-source");
                } else if let Some(timeline) = &mut self.bbk.timeline {
                    timeline.expanded = None;
                    let turn = &mut timeline.turns[1];
                    let mut recorded = fixture_policy(false);
                    recorded.turn = turn.turn;
                    recorded.revision = 18;
                    recorded.ran = 2;
                    recorded.cut_short = true;
                    if let Some(policy) = &mut recorded.policy {
                        policy.ruleset = turn.end.ruleset_version;
                        policy.routes[1].ap_cost = 5;
                        policy.routes[1].enemy_damage = 0;
                        if let Some(view) = &mut policy.observation {
                            view.turn = turn.turn;
                            view.revision = recorded.revision;
                            timeline.turns[0].end = view.as_ref().clone();
                        }
                    }
                    let turn = &mut timeline.turns[1];
                    turn.end.units[1].cell = Cell::new(7, 10);
                    turn.end.units[1].ap = 3;
                    turn.autopilot = vec![recorded];
                    match scene {
                        "studio-unavailable" => turn.autopilot.clear(),
                        "studio-long-name" => {
                            timeline.name = "W".repeat(fleetworks_contracts::bbk::MAX_LABEL_LEN);
                        }
                        "studio-alternative" => {
                            timeline.decision_revision = Some(18);
                            timeline.preview_route = Some(0);
                        }
                        _ => {}
                    }
                }
            }
            "studio-replay" => {
                use fleetworks_contracts::bbk::DecisionSource;
                self.page = crate::app::Page::Brain;
                self.bbk.data_open = true;
                self.bbk.timeline_viewer = Some(Viewer::Public);
                let turns: Vec<_> = [
                    (0, [4, 9], None),
                    (1, [4, 8], Some("P1-K1")),
                    (2, [4, 8], Some("P2-F1")),
                    (4, [4, 8], Some("P2-K1")),
                    (5, [4, 8], Some("P2-B1")),
                    (6, [3, 7], Some("P1-K1")),
                ]
                .into_iter()
                .map(|(turn, cell, unit)| {
                    let mut end = fixture_v4_board(false, false, GameMode::Classic, Viewer::Public);
                    end.name = "Classic replay".to_owned();
                    end.turn = turn + 1;
                    end.revision = u64::from(turn) * 3 + 1;
                    if let Some(environment) = &mut end.environment {
                        environment.completed_turns = turn;
                        environment.hour = ((12 + turn * 2) % 24) as u8;
                    }
                    if let Some(knight) = end.units.iter_mut().find(|knight| knight.id == "P1-K1") {
                        knight.cell = Cell::from(cell);
                    }
                    TurnRecord {
                        turn,
                        unit: unit.map(str::to_owned),
                        controller: Controller::Manual,
                        source: DecisionSource::Manual,
                        end,
                        events: Vec::new(),
                        autopilot: Vec::new(),
                    }
                })
                .collect();
                self.bbk.sessions = Load::Ready(vec![SessionSummary {
                    session: turns[0].end.session.clone(),
                    name: turns[0].end.name.clone(),
                    created_at: turns[0].end.created_at.clone(),
                    status: SessionStatus::Active,
                    turns: 6,
                    outcome: None,
                    autopilot_units: 0,
                }]);
                self.bbk.timeline = Some(Timeline {
                    session: turns[0].end.session.clone(),
                    name: turns[0].end.name.clone(),
                    selected: turns.len() - 1,
                    turns,
                    speed: 1.0,
                    ..Timeline::default()
                });
            }
            "v4-timeline" | "v4-public-timeline" => {
                use fleetworks_contracts::bbk::DecisionSource;
                self.page = crate::app::Page::Brain;
                self.bbk.data_open = true;
                let viewer = if scene == "v4-public-timeline" {
                    Viewer::Public
                } else {
                    Viewer::Player(Team::P1)
                };
                self.bbk.timeline_viewer = Some(viewer);
                let turns = [false, true].map(|midnight| {
                    let mut end = fixture_v4_board(midnight, true, GameMode::Control, viewer);
                    end.turn -= 1;
                    if viewer.public() && midnight {
                        end.active_unit = Some("P2-B1".to_owned());
                    }
                    TurnRecord {
                        turn: end.turn,
                        unit: end.active_unit.clone(),
                        controller: Controller::Autopilot,
                        source: DecisionSource::Fallback,
                        end,
                        events: Vec::new(),
                        autopilot: Vec::new(),
                    }
                });
                self.bbk.sessions = Load::Ready(vec![SessionSummary {
                    session: turns[0].end.session.clone(),
                    name: turns[0].end.name.clone(),
                    created_at: turns[0].end.created_at.clone(),
                    status: SessionStatus::Active,
                    turns: turns[1].turn,
                    outcome: None,
                    autopilot_units: 6,
                }]);
                self.bbk.timeline = Some(Timeline {
                    session: turns[0].end.session.clone(),
                    name: turns[0].end.name.clone(),
                    turns: Vec::from(turns),
                    selected: 1,
                    speed: 1.0,
                    ..Timeline::default()
                });
            }
            "sessions" | "timeline" => {
                use fleetworks_contracts::bbk::DecisionSource;
                use fleetworks_contracts::bbk::EventKind;

                self.page = crate::app::Page::Brain;
                self.bbk.data_open = true;
                let summary = SessionSummary {
                    session: "bbk-fixture".into(),
                    name: "Game 2026-12-05 10:30".into(),
                    created_at: "2026-12-05T15:30:00Z".into(),
                    status: SessionStatus::Active,
                    turns: 6,
                    outcome: None,
                    autopilot_units: 2,
                };
                self.bbk.sessions = Load::Ready(vec![summary.clone()]);
                if scene == "timeline" {
                    let mut initial = fixture_policy(false);
                    initial.decision = "D21_2".into();
                    initial.ran = 1;
                    initial.cut_short = true;
                    let mut replanned = fixture_policy(false);
                    replanned.decision = "D22_2".into();
                    replanned.revision = 22;
                    if let Some(view) = replanned
                        .policy
                        .as_mut()
                        .and_then(|policy| policy.observation.as_mut())
                    {
                        view.revision = replanned.revision;
                    }
                    if let Some(route) = replanned.policy.as_mut().and_then(|policy| {
                        policy.routes.iter_mut().find(|route| route.choice == "A2")
                    }) {
                        route.raw_score = Some("1.2501234".into());
                    }
                    let before = fixture_view(Team::P1, "P1-B1", true);
                    let mut end = fixture_view(Team::P1, "P2-K1", false);
                    end.turn = 7;
                    end.revision = 23;
                    let record = TurnRecord {
                        turn: initial.turn,
                        unit: Some(initial.unit.clone()),
                        controller: Controller::Autopilot,
                        source: DecisionSource::Autopilot,
                        end,
                        events: vec![
                            EventRecord {
                                seq: 45,
                                parent: None,
                                turn: initial.turn,
                                revision: 22,
                                kind: EventKind::BombPlanted {
                                    unit: "P2-B1".into(),
                                    bomb: "BM2".into(),
                                    cell: Cell::new(7, 3),
                                },
                            },
                            EventRecord {
                                seq: 46,
                                parent: None,
                                turn: initial.turn,
                                revision: 23,
                                kind: EventKind::TurnEnded {
                                    unit: initial.unit.clone(),
                                },
                            },
                        ],
                        autopilot: vec![initial, replanned],
                    };
                    for row in ["bbk-decision-21", "bbk-route-A2"] {
                        self.bbk.details.open_recorded(&record, 21, row);
                    }
                    self.bbk.timeline = Some(Timeline {
                        session: summary.session.clone(),
                        name: summary.name.clone(),
                        turns: vec![
                            TurnRecord {
                                turn: 5,
                                unit: Some("P1-K1".to_owned()),
                                controller: Controller::Manual,
                                source: DecisionSource::Manual,
                                end: before,
                                events: Vec::new(),
                                autopilot: Vec::new(),
                            },
                            record,
                        ],
                        selected: 1,
                        speed: 1.0,
                        ..Timeline::default()
                    });
                    self.reveal_control("bbk-decision-21-route-A2-score");
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::bbk::AppEntry;
    use fleetworks_contracts::bbk::AppPhase;
    use fleetworks_contracts::bbk::BombView;
    use fleetworks_contracts::bbk::DecisionSource;
    use fleetworks_contracts::bbk::EventKind;
    use fleetworks_contracts::bbk::FieldView;
    use fleetworks_contracts::bbk::Fright;
    use fleetworks_contracts::bbk::BBK_APP_ID;

    use super::*;

    fn unit(id: &str, team: Team, kind: UnitKind, cell: Cell, controller: Controller) -> UnitView {
        UnitView {
            id: id.to_owned(),
            team,
            kind,
            cell,
            health: 5,
            shield: u8::from(kind == UnitKind::Knight),
            ap: 5,
            alive: true,
            controller,
            fright: Fright::None,
            free_steps: u8::from(kind == UnitKind::Knight),
            attacks: 0,
            field: (kind == UnitKind::Banner).then(|| FieldView {
                active: false,
                radius: 3,
                ghosts: Vec::new(),
            }),
        }
    }

    pub(crate) fn fixture_view(active: Controller, available: bool) -> SessionView {
        SessionView {
            v: 1,
            session: "bbk-fixture".into(),
            name: "Fixture".into(),
            created_at: "2026-12-05T10:00:00Z".into(),
            ruleset_version: 2,
            revision: 7,
            turn: 3,
            status: SessionStatus::Active,
            perspective: Team::P1,
            public_view: false,
            first_team: Team::P1,
            active_unit: Some("P1-K1".into()),
            order: [vec!["P1-K1".into(), "P1-B1".into()], vec!["P2-K1".into()]],
            upcoming: vec!["P2-K1".into()],
            units: vec![
                unit(
                    "P1-K1",
                    Team::P1,
                    UnitKind::Knight,
                    Cell::new(5, 10),
                    active,
                ),
                unit(
                    "P1-B1",
                    Team::P1,
                    UnitKind::Bomber,
                    Cell::new(8, 12),
                    Controller::Manual,
                ),
                unit(
                    "P2-K1",
                    Team::P2,
                    UnitKind::Knight,
                    Cell::new(5, 6),
                    Controller::Manual,
                ),
            ],
            bombs: Vec::new(),
            outcome: None,
            controller_epoch: 2,
            environment: None,
            autopilot: AutopilotAvailability {
                available,
                reason: (!available).then(|| "BBK is unavailable".to_owned()),
            },
        }
    }

    fn game_state(view: SessionView) -> State {
        let mut state = State::fixture();
        state.bbk.view = Some(view);
        state.bbk.screen = Screen::Game;
        state
    }

    #[test]
    fn drag_trace_prices_live_against_ap_and_release_opens_confirm_without_sending() {
        let mut state = game_state(fixture_view(Controller::Manual, false));
        state.bbk_board_down(Cell::new(5, 10));
        assert!(state.bbk.dragging);
        state.bbk_board_drag(Cell::new(5, 9));
        state.bbk_board_drag(Cell::new(5, 8));
        let trace = state.bbk.trace.as_ref().expect("live trace");
        assert_eq!(
            (trace.cells.len(), trace.ap_cost),
            (2, 1),
            "Knight free step first"
        );
        assert_eq!(
            trace_label(trace, state.bbk.trace_stop),
            "Path 1 AP of 5 · Knight free step"
        );
        // The enemy at (5,6) blocks the path at (5,7)→(5,6).
        state.bbk_board_drag(Cell::new(5, 6));
        assert_eq!(state.bbk.trace_stop, Some(TraceStop::Blocked));
        state.bbk_board_up(Cell::new(5, 7), true);
        let pending = state.bbk.pending.clone().expect("confirm card");
        assert_eq!(pending.kind, ActionKind::Move);
        assert_eq!(pending.commands.len(), 3);
        assert_eq!((pending.ap_cost, pending.ap_left), (2, 3));
        assert!(state.bbk.fixture_sent.is_empty(), "releasing never moves");
        state.bbk_confirm_spend();
        assert_eq!(state.bbk.fixture_sent.len(), 1);
        assert!(state.bbk.pending.is_none());
    }

    #[test]
    fn every_ap_spend_waits_for_confirm_and_end_turn_does_not() {
        let mut view = fixture_view(Controller::Manual, false);
        view.units[2].cell = Cell::new(5, 9);
        let mut state = game_state(view);
        state.bbk_choose_action(ActionKind::Attack);
        assert_eq!(state.bbk.mode, BoardMode::Target(ActionKind::Attack));
        assert!(state.bbk.fixture_sent.is_empty());
        state.bbk_board_click(Cell::new(5, 9));
        let pending = state.bbk.pending.clone().expect("attack confirm");
        assert_eq!((pending.ap_cost, pending.ap_left), (1, 4));
        assert!(state.bbk.fixture_sent.is_empty());
        state.bbk_cancel_spend();
        assert!(state.bbk.pending.is_none() && state.bbk.fixture_sent.is_empty());
        state.bbk_end_turn();
        assert_eq!(state.bbk.fixture_sent, vec![vec![Command::EndTurn]]);
    }

    #[test]
    fn attack_is_refused_with_a_reason_after_the_knights_second_attack() {
        let mut view = fixture_view(Controller::Manual, false);
        view.ruleset_version = 2;
        view.units[2].cell = Cell::new(5, 9);
        view.units[0].attacks = 2;
        let mut state = game_state(view);
        state.bbk_choose_action(ActionKind::Attack);
        assert_eq!(state.bbk.mode, BoardMode::Move);
        assert!(state
            .bbk
            .notice
            .as_deref()
            .is_some_and(|notice| notice.contains("attacks")));
        assert!(state.bbk.pending.is_none());
        let view = state.bbk.view.clone().unwrap();
        assert_eq!(attacks_left(&view, &view.units[0]), 0);
        let mut v1 = view.clone();
        v1.ruleset_version = 1;
        assert!(
            attacks_left(&v1, &v1.units[0]) > 0,
            "v1 sessions keep no cap"
        );
    }

    #[test]
    fn field_toggle_and_bomb_targets_open_confirm_cards() {
        let mut view = fixture_view(Controller::Manual, false);
        view.active_unit = Some("P1-B1".into());
        let mut state = game_state(view);
        state.bbk_choose_action(ActionKind::PlantBomb);
        state.bbk_board_click(Cell::new(8, 10));
        let pending = state.bbk.pending.clone().expect("plant confirm");
        assert_eq!(
            pending.commands,
            vec![Command::PlantBomb {
                cell: Cell::new(8, 10)
            }]
        );
        assert_eq!(
            (pending.ap_cost, pending.ap_left),
            (2, 3),
            "ruleset v2 plant costs 2 AP"
        );
        state.bbk_cancel_spend();
        state.bbk_choose_action(ActionKind::PlantBomb);
        state.bbk_board_click(Cell::new(8, 7));
        assert!(state.bbk.pending.is_none(), "out of range");
        assert!(state.bbk.notice.is_some());
        assert!(state.bbk.fixture_sent.is_empty());
    }

    #[test]
    fn autopilot_owned_units_never_accept_human_controls() {
        let off = game_state(fixture_view(Controller::Autopilot, false));
        assert!(
            off.bbk.manual_unit().is_none(),
            "Auto pilot ownership stays private even when its service is unavailable"
        );
        let on = game_state(fixture_view(Controller::Autopilot, true));
        assert!(
            on.bbk.manual_unit().is_none(),
            "Auto pilot drives its own unit"
        );
        assert!(on.bbk.view.as_ref().unwrap().autopilot_turn());
    }

    #[test]
    fn setup_switches_follow_bbk_readiness_and_rosters_cap_at_three() {
        let mut state = State::fixture();
        state.bbk_toggle_autopilot(Team::P1, 0);
        assert!(!state.bbk.setup.rosters[0][0].autopilot);
        assert!(!state.bbk_setup_autopilot().available);
        state.bbk_add_unit(Team::P1, UnitKind::Knight);
        assert_eq!(state.bbk.setup.rosters[0].len(), 3);
        state.bbk_move_unit(Team::P1, 0, false);
        assert_eq!(state.bbk.setup.rosters[0][1].kind, UnitKind::Knight);
        state.bbk_remove_unit(Team::P1, 0);
        state.bbk_remove_unit(Team::P1, 0);
        state.bbk_remove_unit(Team::P1, 0);
        assert_eq!(
            state.bbk.setup.rosters[0].len(),
            1,
            "a roster keeps one unit"
        );
        assert!(state.seed_bbk_fixture("setup"));
        state.bbk_toggle_autopilot(Team::P1, 0);
        assert!(state.bbk.setup.rosters[0][0].autopilot);
        assert!(state.bbk_setup_autopilot().available);
    }

    #[test]
    fn classic_setup_uses_v4_and_applies_autopilot_to_both_rosters() {
        let mut state = State::fixture();
        assert!(state.seed_bbk_fixture("setup"));
        assert_eq!(
            state.bbk_classic_config(),
            Some(SimulationConfig {
                mode: GameMode::Classic,
                initial_hour: 12,
            })
        );
        state.bbk_toggle_all_autopilot();
        assert!(state.bbk.setup.all_autopilot());
        state.bbk_add_unit(Team::P2, UnitKind::Banner);
        assert!(state.bbk.setup.all_autopilot());
        state.bbk_toggle_all_autopilot();
        assert!(state
            .bbk
            .setup
            .rosters
            .iter()
            .flatten()
            .all(|entry| !entry.autopilot));
        let Load::Ready(apps) = &mut state.bbk.apps else {
            panic!("BBK catalog fixture is available");
        };
        apps.apps[0].capabilities.clear();
        assert!(state.bbk_classic_config().is_none());
        assert!(
            state.bbk_setup_autopilot().available,
            "legacy companion remains usable"
        );
    }

    #[test]
    fn apps_are_listed_only_when_healthy() {
        let entry = |phase| AppEntry {
            id: BBK_APP_ID.into(),
            title: "BBK".into(),
            subtitle: "Bombs, Banners & Knights".into(),
            phase,
            detail: None,
            resume_session: None,
            capabilities: Vec::new(),
        };
        let starting = Load::Ready(AppsStatus {
            apps: vec![entry(AppPhase::Starting)],
        });
        assert!(listed_apps(&starting).is_empty());
        assert!(listed_apps(&Load::Loading).is_empty());
        let ready = Load::Ready(AppsStatus {
            apps: vec![entry(AppPhase::Ready)],
        });
        assert_eq!(listed_apps(&ready).len(), 1);
    }

    fn runtime(scene: &str, size: (f32, f32)) -> rune::Runtime<State> {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_bbk_fixture(scene), "{scene}");
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            size,
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(0.1);
        runtime
    }

    #[test]
    fn bbk_destination_exposes_launch_controls_only_when_classic_is_ready() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let catalog = runtime("catalog", size);
            assert_eq!(catalog.state.page, crate::app::Page::Bbk);
            assert_eq!(catalog.state.bbk.screen, Screen::Catalog);
            assert!(catalog.find("workstation-app-open").is_some());
            assert!(catalog.find("workstation-app-resume").is_some());
            assert!(catalog.find("bbk-lab-open").is_some());
            assert!(catalog.state.bbk.fixture_sent.is_empty());

            let mut starting = runtime("apps-starting", size);
            assert!(starting.find("workstation-app-open").is_none());
            assert!(starting.find("workstation-app-resume").is_none());
            assert!(starting.find("workstation-apps-empty").is_some());
            assert!(starting.find("apps-retry").is_none());
            starting.update(|state, _| state.bbk.apps = Load::Failed("Unavailable".into()));
            starting.frame(0.2);
            assert!(starting.find("apps-retry").is_some());
        }
    }

    #[test]
    fn authority_change_retires_the_ready_resume_and_visible_game() {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_bbk_fixture("game"));
        assert!(state.bbk.view.is_some());
        assert!(listed_apps(&state.bbk.apps)
            .iter()
            .any(|app| { app.resume_session.is_some() }));

        state.invalidate_origin();

        assert!(listed_apps(&state.bbk.apps).is_empty());
        assert!(state.bbk.view.is_none());
        assert!(state.bbk.timeline.is_none());
        assert_eq!(state.bbk.screen, Screen::Catalog);
    }

    #[test]
    fn back_returns_keyboard_focus_to_the_bbk_catalog() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            for opener in ["workstation-app-open", "workstation-app-resume"] {
                let mut app = runtime("catalog", size);
                press_with_keyboard(&mut app, opener);
                assert_eq!(app.state.page, crate::app::Page::Bbk);
                press_with_keyboard(&mut app, "bbk-back");
                assert_eq!(app.state.page, crate::app::Page::Bbk);
                assert_eq!(app.state.bbk.screen, Screen::Catalog);
                assert!(
                    app.elements()
                        .iter()
                        .any(|el| el.key.as_deref() == Some(opener) && el.focused),
                    "{opener} at {size:?}"
                );
            }
        }
    }

    fn assert_launcher_focus(app: &rune::Runtime<State>, target: &str) {
        let elements = app.elements();
        let focused = elements.iter().find(|element| element.focused);
        assert_eq!(
            focused.and_then(|element| element.key.as_deref()),
            Some(target)
        );
        let control = focused.unwrap();
        assert!(
            control.visible[3] > 0.0,
            "{target} is off screen at {:?}, visible {:?}",
            control.rect,
            control.visible
        );
    }

    fn launcher_key(app: &mut rune::Runtime<State>, key: rune::Key, shift: bool, target: &str) {
        app.key(rune::KeyEvent {
            key,
            mods: rune::Mods {
                shift,
                ..Default::default()
            },
        });
        app.frame(0.1);
        assert_launcher_focus(app, target);
    }

    #[test]
    fn bbk_modes_keep_keyboard_focus_without_full_keyboard_access() {
        use rune::Key;

        const OPEN: &str = "workstation-app-open";
        const RESUME: &str = "workstation-app-resume";
        for size in [(1200.0, 800.0), (640.0, 480.0)] {
            let mut app = runtime("catalog", size);
            app.set_full_keyboard_access(false);
            app.set_system_reduced_motion(true);
            app.update(|_, tx| {
                tx.focus(OPEN, true);
                tx.scroll_into_view(OPEN);
            });
            app.frame(0.1);
            assert_launcher_focus(&app, OPEN);
            app.repeat_key(rune::KeyEvent {
                key: Key::Enter,
                mods: rune::Mods::default(),
            });
            app.frame(0.1);
            assert_launcher_focus(&app, OPEN);
            launcher_key(&mut app, Key::Enter, false, "bbk-start");
            launcher_key(&mut app, Key::Tab, true, "bbk-back");
            launcher_key(&mut app, Key::Tab, false, "bbk-start");
            launcher_key(&mut app, Key::Tab, true, "bbk-back");
            launcher_key(&mut app, Key::Text(" ".into()), false, OPEN);
            launcher_key(&mut app, Key::Tab, false, RESUME);
            launcher_key(&mut app, Key::Text(" ".into()), false, "bbk-back");
            assert!(app.state.bbk_canvas_focused());
            app.repeat_key(rune::KeyEvent {
                key: Key::Text(" ".into()),
                mods: rune::Mods::default(),
            });
            app.frame(0.1);
            assert_launcher_focus(&app, "bbk-back");
            app.update(|state, _| assert!(state.seed_bbk_fixture("game")));
            app.frame(0.1);
            assert_launcher_focus(&app, "bbk-back");
            launcher_key(&mut app, Key::Enter, false, RESUME);
            assert!(!app.state.bbk_canvas_focused());
            launcher_key(&mut app, Key::Tab, true, OPEN);
        }
    }

    #[test]
    fn bbk_keyboard_handles_missing_sessions_and_failed_health_reads() {
        use rune::Key;

        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut app = runtime("catalog", size);
            app.set_full_keyboard_access(false);
            app.set_system_reduced_motion(true);
            press_with_keyboard(&mut app, "workstation-app-resume");
            app.update(|state, _| {
                let Load::Ready(status) = &mut state.bbk.apps else {
                    panic!("expected ready catalog");
                };
                status.apps[0].resume_session = None;
            });
            app.frame(0.1);
            launcher_key(&mut app, Key::Enter, false, "workstation-app-open");
            launcher_key(&mut app, Key::Enter, false, "bbk-start");
            launcher_key(&mut app, Key::Tab, true, "bbk-back");
            app.update(|state, _| state.bbk.apps = Load::Failed("Unavailable".into()));
            app.frame(0.1);
            launcher_key(&mut app, Key::Enter, false, "apps-retry");
            app.update(|state, _| state.bbk.apps_refresh_at = 0.0);
            app.frame(0.1);
            launcher_key(&mut app, Key::Enter, false, "apps-retry");
            assert!(app.state.bbk.apps_refresh_at > app.state.clock);
        }
    }

    #[test]
    fn setup_reports_configured_policy_without_claiming_a_verified_decision() {
        let mut runtime = runtime("v4-setup", (1280.0, 800.0));
        for (index, (capability, expected)) in [
            (BBK_PLANNER_CAPABILITY, "Planner only"),
            (BBK_MOE_CAPABILITY, "Fleetworks MoE configured"),
            (BBK_LEGACY_CAPABILITY, "Legacy checkpoint configured"),
            ("unknown", "did not report"),
        ]
        .into_iter()
        .enumerate()
        {
            runtime.update(move |state, _| {
                let Load::Ready(status) = &mut state.bbk.apps else {
                    panic!("fixture apps")
                };
                status.apps[0].capabilities =
                    vec![BBK_SIMULATION_CAPABILITY.to_owned(), capability.to_owned()];
            });
            runtime.frame(0.2 + index as f64 * 0.1);
            assert!(text_of(&runtime, "bbk-setup-policy")
                .unwrap()
                .contains(expected));
        }
    }

    #[test]
    fn replay_reports_planner_fallback_regardless_of_action_order() {
        for (opening, closing) in [
            (DecisionSource::Autopilot, DecisionSource::Fallback),
            (DecisionSource::Fallback, DecisionSource::Autopilot),
        ] {
            let mut replay = runtime("v4-timeline", (1280.0, 800.0));
            replay.update(move |state, _| {
                let Load::Ready(status) = &mut state.bbk.apps else {
                    panic!("fixture apps");
                };
                // Replay still uses the saved actions when the current catalog
                // reports a different pack configuration.
                status.apps[0]
                    .capabilities
                    .retain(|capability| capability != BBK_PLANNER_CAPABILITY);
                status.apps[0].capabilities.push(BBK_MOE_CAPABILITY.into());
                let timeline = state.bbk.timeline.as_mut().unwrap();
                let turn = &mut timeline.turns[timeline.selected];
                let unit = turn.unit.as_ref().unwrap();
                let action = |seq, action, ap_cost, source| EventRecord {
                    seq,
                    parent: None,
                    turn: turn.turn,
                    revision: seq,
                    kind: EventKind::Action {
                        unit: unit.clone(),
                        action,
                        ap_cost,
                        ap_left: 4,
                        controller: Controller::Autopilot,
                        source,
                    },
                };
                turn.events = vec![
                    action(1, ActionKind::Move, 1, opening),
                    action(2, ActionKind::EndTurn, 0, closing),
                ];
                turn.source = closing;
            });
            replay.frame(0.3);
            let expected = "Auto pilot · Planner fallback used";
            assert!(text_of(&replay, "bbk-timeline-label")
                .unwrap()
                .ends_with(expected));
            let turn = replay
                .state
                .bbk
                .timeline
                .as_ref()
                .unwrap()
                .current()
                .unwrap();
            let tick_key = format!("bbk-turn-{}", turn.turn);
            assert!(replay.elements().iter().any(|element| {
                element.key.as_deref() == Some(tick_key.as_str())
                    && element
                        .label
                        .as_deref()
                        .is_some_and(|label| label.ends_with(expected))
            }));
            assert!(replay.state.bbk.fixture_sent.is_empty());
        }
    }

    #[test]
    fn classic_sight_and_saved_control_replay_render_at_both_sizes() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut setup = runtime("v4-setup", size);
            assert!(!setup
                .elements()
                .iter()
                .any(|element| element.label.as_deref() == Some("Game mode")));
            assert!(setup.find("bbk-all-autopilot").is_some());
            assert_eq!(
                text_of(&setup, "bbk-opening-hour").as_deref(),
                Some("12:00 · Noon")
            );
            let switch = "bbk-P1-row-0-autopilot";
            assert!(setup.find("bbk-P2-row-0-autopilot").is_some());
            assert!(!setup.state.bbk.setup.rosters[0][0].autopilot);
            setup.update(|_, tx| {
                tx.scroll_into_view(switch);
                tx.focus(switch, true);
            });
            setup.frame(0.2);
            assert!(setup.elements().iter().any(|element| {
                element.key.as_deref() == Some(switch)
                    && element.focused
                    && element.role == "switch"
            }));
            setup.key(rune::KeyEvent {
                key: rune::Key::Text(" ".into()),
                mods: rune::Mods::default(),
            });
            setup.frame(0.3);
            assert!(setup.state.bbk.setup.rosters[0][0].autopilot);
            let noon = runtime("v4-noon", size);
            assert!(noon.find("bbk-clock").is_some());
            assert!(noon.find("bbk-score-P1").is_none());
            assert!(noon.find("bbk-manual-controls").is_some());
            assert!(noon.find("bbk-board-structure-8-5").is_some());
            assert!(noon.find("P2-K1-avatar").is_some());
            assert!(
                noon.find("P2-B1-avatar").is_none(),
                "terrain occludes the Bomber"
            );
            let midnight = runtime("v4-midnight", size);
            assert!(midnight.find("bbk-board-remembered-11-9").is_some());
            assert!(
                midnight.find("P2-K1-avatar").is_none(),
                "memory is uncertain"
            );
            let timeline = runtime("v4-timeline", size);
            assert!(timeline.find("bbk-replay-board-remembered-11-9").is_some());
            assert!(timeline.find("bbk-score-P1").is_some());
            assert!(timeline.find("bbk-timeline-play").is_some());
            assert!(timeline.find("bbk-timeline-resume").is_none());
            assert!(timeline.find("bbk-timeline-next-event").is_none());
        }
    }

    #[test]
    fn studio_preview_uses_the_observation_then_restores_the_recorded_outcome() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut replay = runtime("studio-why", size);
            assert!(replay.find("bbk-why-ap-budget").is_some());
            let original = replay.state.bbk.timeline.as_ref().unwrap().frame().unwrap();
            assert!(text_of(&replay, "bbk-why-observation")
                .unwrap()
                .contains("5 AP"));
            assert!(text_of(&replay, "bbk-why-estimate")
                .unwrap()
                .contains("0 AP left"));
            assert!(text_of(&replay, "bbk-why-outcome")
                .unwrap()
                .contains("interrupted"));
            if size.0 == 640.0 {
                press_with_keyboard(&mut replay, "bbk-replay-details");
                assert!(replay.find("bbk-replay-board-cell-0-0").is_none());
                assert!(replay.find("bbk-why").is_some());
            }
            press_with_keyboard(&mut replay, "bbk-why-compare");
            assert!(text_of(&replay, "bbk-timeline-label")
                .unwrap()
                .contains("before decision r18"));
            press_with_keyboard(&mut replay, "bbk-why-route-0");
            assert!(text_of(&replay, "bbk-timeline-label")
                .unwrap()
                .contains("Unplayed alternative"));
            assert!(text_of(&replay, "bbk-why-preview-facts")
                .unwrap()
                .contains("2 AP"));
            press_with_keyboard(&mut replay, "bbk-why-compare");
            assert_eq!(
                replay.state.bbk.timeline.as_ref().unwrap().frame(),
                Some(original)
            );
            assert!(replay.state.bbk.fixture_sent.is_empty());
            assert!(replay.find("bbk-why-preview").is_none());
        }
    }

    #[test]
    fn studio_view_record_opens_the_saved_decision_at_both_sizes() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut replay = runtime("studio-why", size);
            assert!(replay.find("bbk-why-ap-budget").is_some());
            if size.0 == 640.0 {
                press_with_keyboard(&mut replay, "bbk-replay-details");
            }
            assert!(replay.find("bbk-decision-18-stage-route").is_none());
            press_with_keyboard(&mut replay, "bbk-why-record");
            assert!(replay.elements().iter().any(|element| {
                element.key.as_deref() == Some("bbk-decision-18-stage-route")
                    && element.visible[3] == element.rect[3]
                    && element.visible[3] > 0.0
            }));
            assert!(replay.elements().iter().any(|element| {
                element.key.as_deref() == Some("bbk-decision-18") && element.focused
            }));
            assert!(replay.state.bbk.fixture_sent.is_empty());
        }
    }

    #[test]
    fn replay_wraps_a_maximum_length_session_name_inside_the_compact_header() {
        let replay = runtime("studio-long-name", (640.0, 480.0));
        let elements = replay.elements();
        let title = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("bbk-timeline-name"))
            .expect("session title");
        let timeline = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("bbk-timeline"))
            .expect("replay");
        assert_eq!(
            title.text.as_ref().map(String::len),
            Some(fleetworks_contracts::bbk::MAX_LABEL_LEN)
        );
        assert!(title.rect[0] + title.rect[2] <= timeline.rect[0] + timeline.rect[2]);
        assert!(title.rect[3] > 24.0);
    }

    #[test]
    fn studio_bookmarks_are_local_to_the_open_perspective() {
        let mut replay = runtime("studio-why", (1280.0, 800.0));
        press_with_keyboard(&mut replay, "bbk-save-place");
        press_with_keyboard(&mut replay, "bbk-timeline-prev");
        press_with_keyboard(&mut replay, "bbk-jump");
        press_with_keyboard(&mut replay, "bbk-jump-saved-5");
        assert_eq!(replay.state.bbk.timeline.as_ref().unwrap().selected, 1);
        replay.update(|state, _| state.bbk_set_timeline_viewer(Viewer::Player(Team::P2)));
        assert!(replay
            .state
            .bbk
            .timeline
            .as_ref()
            .unwrap()
            .saved_turns
            .is_empty());
        assert!(replay.state.bbk.fixture_sent.is_empty());
    }

    #[test]
    fn studio_drops_stale_or_unauthorized_explanations() {
        for scene in ["studio-unavailable", "v4-public-timeline"] {
            let replay = runtime(scene, (1280.0, 800.0));
            assert!(replay.find("bbk-why-unavailable").is_some());
            assert!(replay.find("bbk-why-compare").is_none());
        }
        let mut replay = runtime("studio-alternative", (1280.0, 800.0));
        assert!(replay.find("bbk-why-preview").is_some());
        replay.update(|state, _| {
            let timeline = state.bbk.timeline.as_mut().unwrap();
            let decision = &mut timeline.turns[1].autopilot[0];
            let view = decision
                .policy
                .as_mut()
                .unwrap()
                .observation
                .as_mut()
                .unwrap();
            view.session = "other-session".into();
        });
        replay.frame(0.6);
        assert!(replay.find("bbk-why-preview").is_none());
        assert!(replay.find("bbk-why-choice").is_none());
        assert!(replay.find("bbk-decision-18").is_none());
        press_with_keyboard(&mut replay, "bbk-timeline-prev");
        assert!(replay
            .state
            .bbk
            .timeline
            .as_ref()
            .unwrap()
            .preview_route
            .is_none());
        let mut manual = runtime("timeline", (1280.0, 800.0));
        press_with_keyboard(&mut manual, "bbk-timeline-prev");
        assert!(text_of(&manual, "bbk-why-unavailable")
            .unwrap()
            .contains("Manual turn"));
        assert!(manual.find("bbk-why-compare").is_none());
    }

    #[test]
    fn studio_prices_v4_options_without_inventing_legacy_projections() {
        let mut replay = runtime("studio-why", (1280.0, 800.0));
        replay.update(|state, _| {
            let timeline = state.bbk.timeline.as_mut().unwrap();
            let turn = &mut timeline.turns[1];
            let mut observed = fixture_v4_view(false, true, GameMode::Classic);
            observed.turn = turn.turn;
            observed.revision = 18;
            turn.end = observed.clone();
            let decision = &mut turn.autopilot[0];
            let policy = decision.policy.as_mut().unwrap();
            policy.ruleset = observed.ruleset_version;
            policy.observation = Some(Box::new(observed));
            policy.routes.clear();
            decision.plans[1].commands = vec![Command::Move {
                to: Cell::new(4, 8),
            }];
            decision.plans[0].commands = vec![Command::EndTurn];
        });
        replay.frame(0.4);
        assert_eq!(
            text_of(&replay, "bbk-why-estimate").as_deref(),
            Some("Projected · 4 AP left")
        );
        assert!(text_of(&replay, "bbk-why-tradeoff")
            .unwrap()
            .contains("0 AP"));
        let fallback = runtime("autopilot-fallback", (1280.0, 800.0));
        assert!(text_of(&fallback, "bbk-why-source")
            .unwrap()
            .contains("Planner"));
        assert!(runtime("autopilot-opponent", (1280.0, 800.0))
            .find("bbk-live-why")
            .is_none());
    }

    #[test]
    fn replay_keeps_evidence_below_playback_and_restores_it_after_focus() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut replay = runtime("v4-timeline", size);
            let inspector = replay.find("bbk-replay-inspector-heading").unwrap();
            let controls = replay.find("bbk-timeline-controls").unwrap();
            let evidence = replay.find("bbk-turn-evidence").unwrap();
            assert!(evidence.1 > controls.1);
            if size.0 >= 1280.0 {
                assert!(inspector.0 > controls.0 && inspector.1 < controls.1);
            } else {
                assert!(inspector.1 > controls.1);
            }
            let original_turn = text_of(&replay, "bbk-timeline-label");
            press_with_keyboard(&mut replay, "bbk-replay-focus");
            assert!(replay.find("bbk-replay-inspector").is_none());
            assert!(replay.find("bbk-turn-evidence").is_none());
            assert!(replay.find("bbk-timeline-play").is_some());
            assert!(replay.find("bbk-replay-board-cell-0-0").is_some());
            assert_eq!(text_of(&replay, "bbk-timeline-label"), original_turn);
            press_with_keyboard(&mut replay, "bbk-replay-focus");
            assert!(replay.find("bbk-replay-inspector").is_some());
            assert!(replay.find("bbk-turn-evidence").is_some());
        }
    }

    #[test]
    fn public_board_keeps_both_sides_visible_through_a_live_handoff() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = runtime("v4-public", size);
            assert!(runtime.find("bbk-public-board").is_some());
            assert!(runtime.find("P1-B1-avatar").is_some());
            assert!(runtime.find("P2-B1-avatar").is_some());
            assert!(runtime.find("bbk-manual-controls").is_none());
            assert!(runtime.find("bbk-stage-observe").is_none());
            runtime.update(|state, _| {
                state.bbk_board_click(Cell::new(2, 11));
                state.bbk_end_turn();
                state.bbk_send("P1-B1".to_owned(), vec![Command::EndTurn]);
                let mut next = state.bbk.view.clone().expect("Public fixture board");
                next.active_unit = Some("P2-B1".to_owned());
                next.turn += 1;
                next.revision += 1;
                State::bbk_receipt(
                    state,
                    Ok(CommandReceipt {
                        accepted: 1,
                        revision: next.revision,
                        rejection: None,
                        interrupted: false,
                        replayed: false,
                        source: DecisionSource::Fallback,
                        events: Vec::new(),
                        view: next,
                        autopilot: Vec::new(),
                    }),
                );
            });
            runtime.frame(0.3);
            assert_eq!(runtime.state.bbk.viewer(), Viewer::Public);
            assert!(runtime.state.bbk.fixture_sent.is_empty());
            assert!(runtime.state.bbk.pending.is_none());
            assert!(runtime.find("P1-B1-avatar").is_some());
            assert!(runtime.find("P2-B1-avatar").is_some());
            assert!(runtime.find("bbk-manual-controls").is_none());
        }
    }

    #[test]
    fn public_timeline_steps_between_players_without_changing_viewer() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut replay = runtime("v4-public-timeline", size);
            let late = text_of(&replay, "bbk-timeline-label").expect("latest turn");
            assert!(late.contains("P2-B1"));
            assert!(replay.find("P1-B1-avatar").is_some());
            assert!(replay.find("P2-B1-avatar").is_some());
            assert!(replay.find("bbk-timeline-next-event").is_none());
            press_with_keyboard(&mut replay, "bbk-timeline-prev");
            let early = text_of(&replay, "bbk-timeline-label").expect("earlier turn");
            assert!(early.contains("P1-B1"));
            assert_eq!(replay.state.bbk_timeline_viewer(), Viewer::Public);
            assert!(replay.find("bbk-public-board").is_some());
            assert!(replay.find("P1-B1-avatar").is_some());
            assert!(replay.find("P2-B1-avatar").is_some());
        }
    }

    #[test]
    fn guided_replay_and_lab_only_read_recorded_evidence() {
        for size in [(390.0, 1150.0), (640.0, 480.0), (1360.0, 960.0)] {
            for scene in ["studio-results", "studio-replay"] {
                let mut view = runtime(scene, size);
                press_with_keyboard(&mut view, "review-open");
                let [x, _, width, _] = view.presented("guided-review").unwrap().0;
                assert!(x >= 0.0 && x + width <= size.0, "{scene} {size:?}");
                press_with_keyboard(&mut view, "review-item-1");
                press_with_keyboard(&mut view, "review-continue");
                let expected = if scene == "studio-results" {
                    "0.81 ms"
                } else {
                    "Decision evidence"
                };
                assert!(
                    view.elements().iter().any(|e| e
                        .text
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(expected))),
                    "{scene}"
                );
                press_with_keyboard(&mut view, "review-close");
                assert!(view.state.bbk.fixture_sent.is_empty());
            }
        }
    }

    #[test]
    fn studio_replay_keeps_the_board_clock_and_public_positions_together() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut replay = runtime("studio-replay", size);
            if size.0 < 760.0 {
                replay.set_system_reduced_motion(true);
                replay.frame(0.2);
                let elements = replay.elements();
                for key in [
                    "bbk-timeline-name",
                    "bbk-replay-back-to-apps",
                    "bbk-timeline-controls",
                    "bbk-clock",
                    "bbk-replay-board",
                    "bbk-position-6-value",
                ] {
                    let element = elements
                        .iter()
                        .find(|element| element.key.as_deref() == Some(key))
                        .unwrap_or_else(|| panic!("missing {key}"));
                    assert!(
                        element.rect[3] > 0.0 && element.visible[3] >= element.rect[3] - 1.0,
                        "{key} is clipped in the first viewport: {:?} of {:?}",
                        element.visible,
                        element.rect
                    );
                }
            }
            let board = replay.find("bbk-replay-board-cell-13-0").unwrap();
            let overview = replay.find("bbk-replay-positions").unwrap();
            assert!(
                overview.0 > board.0,
                "positions sit beside the board at {size:?}"
            );
            assert_eq!(
                text_of(&replay, "bbk-position-6-value").as_deref(),
                Some("Turn 6 · D8")
            );
            assert_eq!(
                text_of(&replay, "bbk-position-6-clock").as_deref(),
                Some("00:00 · Midnight")
            );
            assert_eq!(
                text_of(&replay, "bbk-position-gap-3-3").as_deref(),
                Some("Turn 3 · Snapshot unavailable")
            );
            assert!(replay.find("bbk-position-2-value").is_some());
            assert!(replay.find("bbk-replay-board-position-4-8").is_some());
            assert!(replay.find("bbk-replay-board-position-4-9").is_none());

            press_with_keyboard(&mut replay, "bbk-timeline-prev");
            assert!(replay.find("bbk-position-6-value").is_none());
            assert_eq!(
                text_of(&replay, "bbk-position-5-clock").as_deref(),
                Some("22:00")
            );
            press_with_keyboard(&mut replay, "bbk-timeline-next");
            assert!(replay.find("bbk-position-6-value").is_some());

            press_with_keyboard(&mut replay, "bbk-jump");
            press_with_keyboard(&mut replay, "bbk-jump-0");
            assert!(replay.elements().iter().any(|element| {
                element.key.as_deref() == Some("bbk-clock")
                    && element.label.as_deref() == Some("12:00 · Noon")
            }));
            assert!(replay.find("bbk-position-6-value").is_none());
            press_with_keyboard(&mut replay, "bbk-jump");
            press_with_keyboard(&mut replay, "bbk-jump-6");
            assert!(replay.find("bbk-position-6-value").is_some());

            press_with_keyboard(&mut replay, "bbk-replay-back-to-apps");
            assert_eq!(replay.state.page, crate::app::Page::Bbk);
            assert_eq!(replay.state.bbk.screen, Screen::Catalog);
            assert!(replay.state.bbk.timeline.is_none());
            assert_launcher_focus(&replay, "workstation-app-resume");
            assert!(replay.state.bbk.fixture_sent.is_empty());
        }
    }

    #[test]
    fn studio_position_history_omits_memories_and_other_projections() {
        let mut replay = runtime("v4-timeline", (1280.0, 800.0));
        replay.update(|state, _| {
            let timeline = state.bbk.timeline.as_mut().unwrap();
            let selected = timeline.current().unwrap();
            let selected_turn = selected.turn;
            let selected_unit = selected.unit.clone().unwrap();
            let current = selected.end.unit(&selected_unit).unwrap().clone();
            let mut prior = timeline.turns[0].clone();
            prior.turn = selected_turn - 1;
            prior.end.units.retain(|unit| unit.id != selected_unit);
            prior
                .end
                .environment
                .as_mut()
                .unwrap()
                .last_seen
                .push(RememberedContact {
                    unit: selected_unit,
                    team: current.team,
                    kind: current.kind,
                    cell: Cell::new(1, 1),
                    turn: prior.turn,
                });
            let mut other_projection = prior.clone();
            other_projection.turn -= 1;
            other_projection.end.public_view = true;
            other_projection.end.units.push(current);
            timeline.turns.splice(0..1, [other_projection, prior]);
            timeline.selected = 2;
        });
        replay.frame(0.6);
        for turn in [16, 17] {
            assert_eq!(
                text_of(&replay, &format!("bbk-position-{turn}-value")),
                Some(format!("Turn {turn} · Position unavailable"))
            );
        }
        assert!(replay.find("bbk-replay-board-position-1-1").is_none());
    }

    #[test]
    fn replay_scope_change_clears_frames_and_rejects_pending_reads() {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_bbk_fixture("studio-replay"));
        let Load::Ready(sessions) = &state.bbk.sessions else {
            panic!("fixture sessions");
        };
        let summary = sessions[0].clone();
        let sessions = SessionsPage {
            sessions: sessions.clone(),
            next_cursor: None,
        };
        let old_viewer = state.bbk_timeline_viewer();
        let history = HistoryPage {
            session: summary.session.clone(),
            perspective: old_viewer.team(),
            public_view: old_viewer.public(),
            live_revision: 20,
            turns: state.bbk.timeline.as_ref().unwrap().turns.clone(),
            next_after_turn: None,
        };
        let old_sessions_generation = state.bbk.sessions_request_generation;
        let old_history_generation = state.bbk.history_request_generation;
        let mut new_context = state.registration.context.clone().unwrap();
        new_context.scope_revision += 1;
        state.invalidate_origin();
        assert!(!state.bbk.data_open);
        assert!(state.bbk.timeline.is_none());
        assert!(matches!(state.bbk.sessions, Load::Idle));

        state.registration.context = Some(new_context);
        state.open_bbk_data();
        state.bbk_open_timeline(&summary);
        state.bbk_complete_sessions(old_sessions_generation, false, Ok(sessions.clone()));
        state.bbk_complete_history(
            old_history_generation,
            old_viewer,
            None,
            Ok(history.clone()),
        );
        assert!(matches!(state.bbk.sessions, Load::Loading));
        assert!(state.bbk.timeline.as_ref().unwrap().current().is_none());

        state.bbk_complete_sessions(state.bbk.sessions_request_generation, false, Ok(sessions));
        state.bbk_complete_history(
            state.bbk.history_request_generation,
            old_viewer,
            None,
            Ok(history),
        );
        assert!(matches!(state.bbk.sessions, Load::Ready(_)));
        assert_eq!(
            state.bbk.timeline.as_ref().unwrap().current().unwrap().turn,
            6
        );
    }

    #[test]
    fn replay_perspective_restores_the_selected_recorded_turn_across_pages() {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_bbk_fixture("v4-timeline"));
        let timeline = state.bbk.timeline.as_ref().expect("fixture timeline");
        let mut turns = timeline.turns.clone();
        let selected_turn = timeline.current().expect("selected fixture turn").turn;
        for record in &mut turns {
            record.end.perspective = Team::P2;
        }

        state.bbk_set_timeline_viewer(Viewer::Player(Team::P2));
        let timeline = state.bbk.timeline.as_mut().expect("reloading timeline");
        assert!(timeline.current().is_none(), "prior projection is cleared");
        let older = turns.remove(0);
        timeline.next_after_turn = Some(older.turn);
        timeline.turns.push(older);
        timeline.select_loaded_turn(true);
        assert!(
            timeline.current().is_none(),
            "selected turn is still loading"
        );

        timeline.turns.append(&mut turns);
        timeline.next_after_turn = None;
        timeline.select_loaded_turn(false);
        let record = timeline.current().expect("matching recorded turn");
        assert_eq!(record.turn, selected_turn);
        assert_eq!(record.end.perspective, Team::P2);
    }

    #[test]
    fn older_companion_nonclassic_games_render_read_only() {
        for mode in [GameMode::Control, GameMode::Discovery] {
            let mut runtime = runtime("v4-noon", (1280.0, 800.0));
            runtime.update(|state, _| {
                state.bbk.view = Some(fixture_v4_view(false, false, mode));
                state.bbk_board_click(Cell::new(4, 8));
                state.bbk_end_turn();
                state.bbk_send("P1-B1".into(), vec![Command::EndTurn]);
            });
            runtime.frame(0.2);
            assert!(runtime.find("bbk-archived-game").is_some());
            assert!(runtime.find("bbk-manual-controls").is_none());
            assert!(runtime.find("bbk-pause").is_none());
            assert!(runtime.state.bbk.pending.is_none());
            assert!(runtime.state.bbk.fixture_sent.is_empty());
        }
    }

    #[test]
    fn bbk_scenes_render_setup_board_confirm_and_timeline_at_both_sizes() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let setup = runtime("setup", size);
            assert!(setup.find("bbk-start").is_some());
            assert!(setup.find("bbk-autopilot-unavailable").is_none());
            assert!(runtime("game", size).find("bbk-board-cell-13-13").is_some());
            assert!(runtime("trace", size).find("bbk-trace-label").is_some());
            let confirm = runtime("confirm", size);
            let board = confirm
                .find("bbk-board-cell-13-13")
                .expect("unobscured board");
            let button = confirm.find("bbk-confirm").expect("confirmation button");
            assert!(
                board.1 < button.1 && button.0 < size.0 && button.1 < size.1,
                "confirmation fits below the board at {size:?}"
            );
            assert!(confirm.find("bbk-unit-controls-title").is_some());
            assert!(confirm.find("bbk-confirm-cost").is_some());
            assert!(confirm.find("bbk-spend-dialog").is_none());
            assert!(confirm.find("bbk-end-turn").is_none());
            assert!(runtime("autopilot", size)
                .find("bbk-stage-observe")
                .is_some());
            let showcase = runtime("showcase", size);
            assert!(showcase.find("bbk-trace-label").is_some());
            assert!(showcase.find("bbk-recent").is_some());
            assert!(runtime("sessions", size)
                .find("bbk-session-bbk-fixture")
                .is_some());
            assert!(runtime("timeline", size)
                .find("bbk-replay-board-cell-0-0")
                .is_some());
            assert!(runtime("autopilot-io", size)
                .find("bbk-stage-posture")
                .is_some());
            assert!(runtime("autopilot-io-route", size)
                .find("bbk-stage-route")
                .is_some());
            assert!(runtime("autopilot-io-timeline", size)
                .find("bbk-decision-18-detail")
                .is_some());
        }
    }

    fn text_of(runtime: &rune::Runtime<State>, key: &str) -> Option<String> {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .and_then(|element| element.text)
    }

    fn press_with_keyboard(runtime: &mut rune::Runtime<State>, key: &'static str) {
        runtime.update(|_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        runtime.frame(0.3);
        assert!(
            runtime
                .elements()
                .iter()
                .any(|element| element.key.as_deref() == Some(key)
                    && element.focused
                    && element.role == "button"),
            "{key} is a focusable button"
        );
        // Space presses a focused button (Return is for rows and links).
        runtime.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: rune::Mods::default(),
        });
        runtime.frame(0.5);
    }

    #[test]
    fn first_game_after_relaunch_has_a_new_request_identity() {
        let mut first = crate::tests::registered_fixture();
        let mut relaunched = crate::tests::registered_fixture();
        assert_ne!(
            first.bbk_request_id().expect("first game request"),
            relaunched
                .bbk_request_id()
                .expect("new game after relaunch")
        );
    }

    fn planting_turn(perspective: Team) -> TurnRecord {
        let mut end = super::fixture_view(perspective, "P2-B1", false);
        let planted = BombView {
            id: "fixture-plant".to_owned(),
            team: Team::P2,
            cell: Cell::new(7, 3),
            fuse_ends_turn: end.turn + 3,
            public: true,
        };
        let events = vec![
            EventRecord {
                seq: 90,
                parent: None,
                turn: end.turn,
                revision: end.revision,
                kind: EventKind::BombPlanted {
                    unit: "P2-B1".to_owned(),
                    bomb: planted.id.clone(),
                    cell: planted.cell,
                },
            },
            EventRecord {
                seq: 91,
                parent: None,
                turn: end.turn,
                revision: end.revision + 1,
                kind: EventKind::TurnEnded {
                    unit: "P2-B1".to_owned(),
                },
            },
        ];
        end.bombs.push(planted);
        TurnRecord {
            turn: end.turn,
            unit: Some("P2-B1".to_owned()),
            controller: Controller::Manual,
            source: DecisionSource::Manual,
            end,
            events,
            autopilot: Vec::new(),
        }
    }

    fn assert_plant_label(runtime: &rune::Runtime<State>, key: &str, shows_square: bool) {
        let label = if shows_square {
            "P2-B1 plants a bomb at [7, 3]"
        } else {
            "P2-B1 plants a bomb"
        };
        assert!(
            runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key)
                    && (element.label.as_deref() == Some(label)
                        || element.text.as_deref() == Some(label))
            }),
            "expected {label} in {key}"
        );
    }

    #[test]
    fn live_history_hides_the_opponents_bomb_in_labels_and_copied_payloads_after_handoff() {
        let mut runtime = runtime("game", (1280.0, 800.0));
        for (perspective, after_handoff) in [
            (Team::P1, false),
            (Team::P2, false),
            (Team::P2, true),
            (Team::P1, true),
            (Team::P2, true),
            (Team::P1, true),
        ] {
            runtime.update(|state, _| {
                state.bbk_set_perspective(perspective);
                let planted = planting_turn(perspective);
                let mut view = planted.end.clone();
                if after_handoff {
                    view.turn += 1;
                    view.revision += 2;
                    view.active_unit = Some("P1-K1".to_owned());
                    hide_archived_opponent_bombs(&mut view);
                }
                state.bbk.narration = Narration::default();
                state.bbk.details = Details::default();
                state.bbk.narration.restore(&view, vec![planted]);
                state.bbk.view = Some(view);
            });
            runtime.frame(0.2);
            if after_handoff {
                press_with_keyboard(&mut runtime, "bbk-live-turn-6");
            }

            let shows_square = !after_handoff || perspective == Team::P2;
            assert_plant_label(&runtime, "bbk-committed-90", shows_square);
            if shows_square {
                press_with_keyboard(&mut runtime, "bbk-committed-90");
                assert!(text_of(&runtime, "bbk-committed-90-raw")
                    .expect("visible planting event")
                    .contains("fixture-plant"));
            }
            assert_eq!(
                runtime.find("bbk-committed-90-copy").is_some(),
                shows_square
            );

            press_with_keyboard(&mut runtime, "bbk-stage-execute");
            let events =
                text_of(&runtime, "bbk-execute-raw").expect("committed event copy payload");
            assert_eq!(events.contains("fixture-plant"), shows_square);
            assert!(events.contains("turn_ended"));
            press_with_keyboard(&mut runtime, "bbk-stage-published");
            for key in ["bbk-publish-raw", "bbk-publish-events-raw"] {
                let raw = text_of(&runtime, key).expect("published copy payload");
                assert_eq!(raw.contains("fixture-plant"), shows_square, "{key}");
            }
        }
    }

    #[test]
    fn active_timeline_hides_opponent_plants_and_finished_replay_restores_them() {
        let mut runtime = runtime("timeline", (1280.0, 800.0));
        for (perspective, finished) in [
            (Team::P1, false),
            (Team::P2, false),
            (Team::P1, false),
            (Team::P1, true),
        ] {
            runtime.update(|state, _| {
                state.bbk_set_timeline_viewer(Viewer::Player(perspective));
                let timeline = state.bbk.timeline.as_mut().expect("game timeline");
                let planted = planting_turn(perspective);
                let mut before = planted.clone();
                before.turn -= 1;
                before.end.turn = before.turn;
                before.end.bombs.retain(|bomb| bomb.id != "fixture-plant");
                before.events.clear();
                timeline.turns = vec![before, planted];
                timeline.selected = 1;
                timeline.event = None;
                if finished {
                    let mut final_turn = timeline.turns[1].clone();
                    final_turn.turn += 1;
                    final_turn.end.turn = final_turn.turn;
                    final_turn.end.status = SessionStatus::Finished;
                    final_turn.events.clear();
                    timeline.turns.push(final_turn);
                }
            });
            runtime.frame(0.2);
            let shows_square = perspective == Team::P2 || finished;
            assert_plant_label(&runtime, "bbk-event-90", shows_square);
            for stepping in [false, true] {
                if stepping {
                    runtime.update(|state, _| {
                        state.bbk.timeline.as_mut().expect("timeline").step_event(1);
                    });
                    runtime.frame(0.3);
                }
                let frame = runtime
                    .state
                    .bbk
                    .timeline
                    .as_ref()
                    .unwrap()
                    .frame()
                    .unwrap();
                assert_eq!(
                    frame.bombs.iter().any(|bomb| bomb.id == "fixture-plant"),
                    shows_square,
                    "timeline replay frame while event stepping is {stepping}"
                );
            }
            if shows_square {
                press_with_keyboard(&mut runtime, "bbk-event-90");
                assert!(text_of(&runtime, "bbk-event-90-raw")
                    .expect("visible archived planting event")
                    .contains("fixture-plant"));
            }
            assert_eq!(runtime.find("bbk-event-90-copy").is_some(), shows_square);
        }
    }

    #[test]
    fn finished_timeline_shows_opponent_plants_on_a_partial_history_page() {
        let mut runtime = runtime("timeline", (1280.0, 800.0));
        runtime.update(|state, _| {
            let Load::Ready(sessions) = &state.bbk.sessions else {
                panic!("session list fixture");
            };
            let mut summary = sessions[0].clone();
            summary.status = SessionStatus::Finished;
            summary.turns = 8;
            state.bbk_open_timeline(&summary);

            let planted = planting_turn(Team::P1);
            let timeline = state.bbk.timeline.as_mut().expect("game timeline");
            timeline.next_after_turn = Some(planted.turn);
            timeline.turns.push(planted);
        });
        runtime.frame(0.2);
        assert_plant_label(&runtime, "bbk-event-90", true);
        press_with_keyboard(&mut runtime, "bbk-event-90");
        assert!(text_of(&runtime, "bbk-event-90-raw")
            .expect("visible archived planting event on the first page")
            .contains("fixture-plant"));
        assert!(runtime.find("bbk-event-90-copy").is_some());
    }

    #[test]
    fn progressive_narration_reveals_only_observed_stages_and_public_opponent_actions() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            for (scene, phase, next) in [
                ("autopilot", "observe", "posture"),
                ("autopilot-io", "posture", "route"),
                ("autopilot-io-route", "route", "execute"),
                ("autopilot-execute", "execute", "published"),
            ] {
                let runtime = runtime(scene, size);
                assert!(
                    runtime.find(&format!("bbk-stage-{phase}")).is_some(),
                    "{scene}"
                );
                assert!(
                    runtime.find(&format!("bbk-stage-{next}")).is_none(),
                    "{scene}"
                );
                assert!(runtime.find("bbk-manual-controls").is_none(), "{scene}");
            }
            let opponent = runtime("autopilot-opponent", size);
            assert!(opponent.find("bbk-autopilot-opponent").is_some());
            assert!(opponent.find("bbk-stage-route").is_none());
        }
    }

    #[test]
    fn live_turn_dots_review_a_completed_turn_without_changing_the_live_view() {
        let mut runtime = runtime("turn-transition", (1280.0, 800.0));
        let live = runtime.state.bbk.view.clone();
        press_with_keyboard(&mut runtime, "bbk-live-turn-6");
        assert_eq!(runtime.state.bbk.narration.selected, Some(6));
        assert!(runtime.find("bbk-stage-published").is_some());
        assert_eq!(runtime.state.bbk.view, live);
        press_with_keyboard(&mut runtime, "bbk-live-turn-7");
        assert_eq!(runtime.state.bbk.narration.selected, None);
        assert_eq!(runtime.state.bbk.view, live);
    }

    #[test]
    fn human_unit_controls_follow_the_board_at_both_sizes() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let runtime = runtime("game", size);
            let board = runtime
                .find("bbk-board-cell-13-13")
                .expect("last board cell");
            let end = runtime.find("bbk-end-turn").expect("manual End Turn");
            assert!(
                end.1 > board.1,
                "controls should be below the board at {size:?}"
            );
            assert!(
                board.0 < size.0 && end.0 < size.0 && board.1 < size.1 && end.1 < size.1,
                "the board and manual controls fit in the first frame at {size:?}"
            );
            assert!(runtime.find("bbk-unit-controls-title").is_some());
        }
    }

    #[test]
    fn below_two_column_width_unit_controls_stack_before_narration() {
        let runtime = runtime("game", (430.0, 480.0));
        let last_cell = runtime
            .find("bbk-board-cell-13-13")
            .expect("last board cell");
        let controls = runtime
            .find("bbk-unit-controls-title")
            .expect("Unit Controls");
        let narration = runtime.find("bbk-profile-detail").expect("unit profile");
        assert!(last_cell.1 < controls.1 && controls.1 < narration.1);
    }

    #[test]
    fn route_disclosures_keep_exact_scores_and_do_not_commit_or_leak_a_plan() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = runtime("autopilot-io-route", size);
            let live = runtime.state.bbk.view.clone();
            assert!(runtime.find("bbk-route-A2-raw").is_none());
            press_with_keyboard(&mut runtime, "bbk-route-A2");
            assert_eq!(
                text_of(&runtime, "bbk-route-A2-score").as_deref(),
                Some("Raw policy score · 1.7504238")
            );
            let raw = text_of(&runtime, "bbk-route-A2-raw").expect("original ordered route");
            assert!(raw.contains("\"choice\": \"A2\"") && raw.contains("END_TURN"));
            assert!(runtime.find("bbk-route-A2-copy").is_some());
            press_with_keyboard(&mut runtime, "bbk-route-A1");
            assert!(runtime.find("bbk-route-A1-raw").is_some());
            assert!(
                runtime.find("bbk-route-A2-raw").is_some(),
                "independent route disclosures"
            );
            assert!(runtime.state.bbk.fixture_sent.is_empty());
            assert_eq!(runtime.state.bbk.view, live);
            press_with_keyboard(&mut runtime, "bbk-route-A2");
            assert!(runtime.find("bbk-route-A2-raw").is_none());
            runtime.update(|state, _| state.bbk_set_perspective(Team::P2));
            runtime.frame(1.0);
            assert!(runtime.find("bbk-route-A1-raw").is_none());
            assert!(runtime.find("bbk-route-A2-copy").is_none());
        }
    }

    #[test]
    fn published_event_disclosure_provides_the_recorded_event_at_compact_size() {
        let mut runtime = runtime("autopilot-published", (640.0, 480.0));
        assert!(runtime.find("bbk-committed-43-raw").is_none());
        press_with_keyboard(&mut runtime, "bbk-committed-43");
        let raw = text_of(&runtime, "bbk-committed-43-raw").expect("typed damage event");
        assert!(raw.contains("\"revision\": 22") && raw.contains("\"health_loss\": 4"));
        assert!(runtime.find("bbk-committed-43-copy").is_some());
    }

    #[test]
    fn timeline_expands_recorded_decisions_and_marks_older_turns_not_recorded() {
        let mut runtime = runtime("autopilot-io-timeline", (1280.0, 800.0));
        assert!(runtime.find("bbk-decision-18-posture-prompt").is_some());
        assert_eq!(
            text_of(&runtime, "bbk-decision-18-route-source").as_deref(),
            Some("A2 · model · 290 ms")
        );
        press_with_keyboard(&mut runtime, "bbk-decision-18");
        assert!(runtime.find("bbk-decision-18-route-prompt").is_none());
        assert!(runtime.find("bbk-decision-18").is_some(), "the row stays");
        assert!(runtime.find("bbk-autopilot-not-recorded").is_none());
        runtime.update(|state, _| {
            if let Some(timeline) = state.bbk.timeline.as_mut() {
                timeline.step(-1);
            }
        });
        runtime.frame(0.6);
        assert!(runtime.find("bbk-autopilot-not-recorded").is_some());
    }

    #[test]
    fn archived_policy_decisions_keep_matching_routes_independent() {
        let mut runtime = runtime("timeline", (640.0, 480.0));
        assert_plant_label(&runtime, "bbk-event-45", false);
        let first_route = "bbk-decision-21-route-A2";
        let replanned_route = "bbk-decision-22-route-A2";
        assert_eq!(
            text_of(&runtime, "bbk-decision-21-route-A2-score").as_deref(),
            Some("Raw policy score · 1.7504238")
        );
        assert!(runtime.find(replanned_route).is_none());
        press_with_keyboard(&mut runtime, "bbk-decision-22");
        assert!(runtime.find("bbk-decision-21-stage-route").is_some());
        assert!(runtime.find("bbk-decision-22-stage-route").is_some());
        press_with_keyboard(&mut runtime, replanned_route);
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(replanned_route) && element.focused }));
        assert_eq!(
            text_of(&runtime, "bbk-decision-22-route-A2-score").as_deref(),
            Some("Raw policy score · 1.2501234")
        );
        let payload = text_of(&runtime, "bbk-decision-22-route-A2-raw").expect("ordered route");
        assert!(payload.contains("\"choice\": \"A2\"") && payload.contains("END_TURN"));
        assert!(runtime.find("bbk-decision-22-route-A2-copy").is_some());
        assert!(runtime.find("bbk-decision-22-route-prompt").is_none());
        press_with_keyboard(&mut runtime, first_route);
        assert!(runtime.find("bbk-decision-21-route-A2-raw").is_none());
        assert!(runtime.find("bbk-decision-22-route-A2-raw").is_some());
    }

    #[test]
    fn hidden_records_render_only_the_opponent_notice() {
        let hidden = fixture_decision(fleetworks_contracts::bbk::DecisionSource::Autopilot)
            .project(Team::P2);
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_bbk_fixture("autopilot-io-timeline"));
        if let Some(timeline) = state.bbk.timeline.as_mut() {
            timeline.turns[1].autopilot = vec![hidden];
        }
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (1280.0, 800.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(0.1);
        assert!(runtime.find("bbk-decision-18-hidden").is_some());
        assert!(runtime.find("bbk-decision-18-posture-prompt").is_none());
        assert!(runtime.find("bbk-decision-18-route-scores").is_none());
    }

    #[test]
    fn rendered_edge_cells_match_the_cursor_at_both_sizes() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            for (x, y) in [(0, 0), (13, 0), (0, 13), (13, 13)] {
                let mut runtime = runtime("game", size);
                let (px, py) = runtime
                    .find(&format!("bbk-board-cell-{x}-{y}"))
                    .expect("edge cell");
                assert!(px < size.0 && py < size.1);
                runtime.pointer_down(px, py);
                runtime.pointer_up(px, py);
                runtime.frame(0.2);
                assert_eq!(runtime.state.bbk.cursor, Some(Cell::new(x, y)));
                assert!(runtime.state.bbk.fixture_sent.is_empty());
            }
        }
    }

    #[test]
    fn pointer_drag_on_the_board_traces_live_and_only_confirm_sends() {
        let mut runtime = runtime("game", (1280.0, 800.0));
        let (x, y) = runtime.find("bbk-board-cell-5-10").expect("unit cell");
        runtime.pointer_down(x, y);
        for key in ["bbk-board-cell-5-9", "bbk-board-cell-5-8"] {
            let (x, y) = runtime.find(key).expect("board cell");
            runtime.pointer_move(x, y);
            runtime.frame(0.2);
        }
        assert_eq!(
            runtime
                .state
                .bbk
                .trace
                .as_ref()
                .map(|trace| trace.cells.len()),
            Some(2)
        );
        let (x, y) = runtime.find("bbk-board-cell-5-8").expect("board cell");
        runtime.pointer_up(x, y);
        runtime.frame(0.3);
        assert!(
            runtime.state.bbk.pending.is_some(),
            "release opens the confirm card"
        );
        assert!(
            runtime.state.bbk.fixture_sent.is_empty(),
            "release never moves"
        );
        let (x, y) = runtime.find("bbk-confirm").expect("confirm button");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.4);
        assert_eq!(runtime.state.bbk.fixture_sent.len(), 1);
    }

    #[test]
    fn board_keyboard_stages_inline_confirmation_and_cancel_restores_focus() {
        let mut runtime = runtime("game", (640.0, 480.0));
        runtime.update(|_, tx| tx.focus("bbk-board", true));
        runtime.frame(0.2);
        for key in [rune::Key::Up, rune::Key::Enter] {
            runtime.key(rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            });
            runtime.frame(0.2);
        }
        assert!(runtime.state.bbk.pending.is_some());
        assert!(runtime.state.bbk.fixture_sent.is_empty());
        press_with_keyboard(&mut runtime, "bbk-cancel");
        assert!(runtime.state.bbk.pending.is_none());
        assert!(runtime.state.bbk.fixture_sent.is_empty());
        assert!(runtime
            .elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("bbk-board") && element.focused));
    }

    #[test]
    fn timeline_steps_turns_and_events_without_passing_the_ends() {
        let view = fixture_view(Controller::Manual, false);
        let record = |turn| TurnRecord {
            turn,
            unit: Some("P1-K1".into()),
            controller: Controller::Manual,
            source: fleetworks_contracts::bbk::DecisionSource::Manual,
            end: view.clone(),
            events: Vec::new(),
            autopilot: Vec::new(),
        };
        let mut timeline = Timeline {
            turns: vec![record(0), record(1), record(2)],
            selected: 2,
            ..Timeline::default()
        };
        timeline.step(1);
        assert_eq!(timeline.selected, 2);
        assert!(timeline.at_end());
        timeline.step(-5);
        assert_eq!(timeline.selected, 0);
        timeline.step_event(1);
        assert_eq!(timeline.event, None, "no events to step");
    }

    #[test]
    fn timeline_event_frames_derive_from_the_previous_snapshot_and_recorded_events() {
        let start = fixture_view(Controller::Manual, false);
        let mut end = start.clone();
        end.units[0].cell = Cell::new(5, 8);
        let moved = |seq, to| EventRecord {
            seq,
            parent: None,
            turn: 1,
            revision: 8,
            kind: fleetworks_contracts::bbk::EventKind::Moved {
                unit: "P1-K1".into(),
                from: Cell::new(5, 10),
                to,
                free_step: false,
            },
        };
        let record = |turn, end: SessionView, events| TurnRecord {
            turn,
            unit: Some("P1-K1".into()),
            controller: Controller::Manual,
            source: fleetworks_contracts::bbk::DecisionSource::Manual,
            end,
            events,
            autopilot: Vec::new(),
        };
        let mut timeline = Timeline {
            turns: vec![
                record(0, start.clone(), Vec::new()),
                record(
                    1,
                    end.clone(),
                    vec![moved(1, Cell::new(5, 9)), moved(2, Cell::new(5, 8))],
                ),
            ],
            selected: 1,
            ..Timeline::default()
        };
        assert_eq!(
            timeline.frame().unwrap(),
            end,
            "no event selected: the end snapshot"
        );
        timeline.step_event(1);
        let first = timeline.frame().unwrap();
        assert_eq!(
            first.units[0].cell,
            Cell::new(5, 9),
            "first event on the start frame"
        );
        timeline.step_event(1);
        assert_eq!(timeline.frame().unwrap().units[0].cell, Cell::new(5, 8));
        assert_eq!(
            timeline.turns[0].end, start,
            "playback never mutates recorded turns"
        );
    }
}
