//! Apps and the BBK game: state, boundary effects and the confirm-before-spend gate.
//!
//! The companion is authoritative. This module keeps only presentation state: the
//! listed apps (healthy ones only), the setup rosters, the projected live view, the
//! traced movement path and the pending AP spend. Every AP-spending action becomes a
//! [`PendingSpend`] first; only [`State::bbk_confirm_spend`] sends it. End Turn is not
//! an AP spend and sends directly.

use std::future::Future;

use fleetworks_contracts::bbk::ActionKind;
use fleetworks_contracts::bbk::AppsStatus;
use fleetworks_contracts::bbk::AutopilotAvailability;
use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::AutopilotRequest;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::CommandReceipt;
use fleetworks_contracts::bbk::CommandRequest;
use fleetworks_contracts::bbk::ControlRequest;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::HistoryPage;
use fleetworks_contracts::bbk::HistoryQuery;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionCreateRequest;
use fleetworks_contracts::bbk::SessionQuery;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionSummary;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::SessionsPage;
use fleetworks_contracts::bbk::SessionsQuery;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::Trace;
use fleetworks_contracts::bbk::TraceStop;
use fleetworks_contracts::bbk::TurnRecord;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::UnitView;
use fleetworks_contracts::bbk::BBK_PROTOCOL_VERSION;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;

use crate::app::Load;
use crate::app::State;
use crate::connection::RequestTask;

/// Seconds between Apps health reads while Apps are visible.
pub(crate) const APPS_REFRESH_SECS: f64 = 5.0;
/// Pause before an Auto pilot turn runs, so the "Deciding" state is visible.
pub(crate) const AUTOPILOT_DELAY_SECS: f64 = 0.6;
/// Seconds per turn during timeline playback at 1×.
pub(crate) const PLAYBACK_SECS: f64 = 1.2;

/// What the Apps tab shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Screen {
    #[default]
    List,
    Setup,
    Game,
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

/// Data → BBK → session timeline.
#[derive(Clone, Debug, Default)]
pub(crate) struct Timeline {
    pub(crate) session: String,
    pub(crate) name: String,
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
}

impl Timeline {
    #[must_use]
    pub(crate) fn current(&self) -> Option<&TurnRecord> {
        self.turns.get(self.selected)
    }

    pub(crate) fn step(&mut self, delta: i32) {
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
    }

    pub(crate) fn step_event(&mut self, delta: i32) {
        let Some(turn) = self.current() else {
            return;
        };
        let count = turn.events.len();
        if count == 0 {
            return;
        }
        self.event = Some(match (self.event, delta < 0) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(index), false) => (index + 1).min(count - 1),
            (Some(index), true) => index.saturating_sub(1),
        });
    }

    /// The board to show: the turn's end snapshot, or, while stepping events, the previous
    /// turn's end with this turn's recorded events applied up to the selected one.
    #[must_use]
    pub(crate) fn frame(&self) -> Option<SessionView> {
        let current = self.current()?;
        let (Some(event), Some(previous)) = (
            self.event,
            self.selected
                .checked_sub(1)
                .and_then(|index| self.turns.get(index)),
        ) else {
            return Some(current.end.clone());
        };
        let mut frame = previous.end.clone();
        for record in current.events.iter().take(event + 1) {
            frame.apply_recorded(&record.kind);
        }
        Some(frame)
    }

    #[must_use]
    pub(crate) fn at_end(&self) -> bool {
        self.selected + 1 >= self.turns.len() && self.next_after_turn.is_none()
    }
}

/// All Apps and BBK presentation state.
#[derive(Default)]
pub(crate) struct BbkState {
    pub(crate) apps: Load<AppsStatus>,
    apps_request: Option<RequestTask>,
    pub(crate) apps_refresh_at: f64,
    pub(crate) screen: Screen,
    pub(crate) setup: Setup,
    pub(crate) view: Option<SessionView>,
    pub(crate) perspective: Option<Team>,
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
    /// The latest Auto pilot decision of each side, as projected for the request's view.
    pub(crate) autopilot_last: Vec<AutopilotDecision>,
    /// The side panel's Auto pilot card is expanded.
    pub(crate) autopilot_open: bool,
    pub(crate) autopilot_at: Option<f64>,
    request_seq: u64,
    pub(crate) sessions: Load<Vec<SessionSummary>>,
    pub(crate) sessions_cursor: Option<String>,
    sessions_request: Option<RequestTask>,
    pub(crate) data_open: bool,
    pub(crate) timeline: Option<Timeline>,
    pub(crate) timeline_error: Option<String>,
    history_request: Option<RequestTask>,
    pub(crate) timeline_perspective: Option<Team>,
    /// Fixture only: commands the confirm gate released (no effects run in fixtures).
    pub(crate) fixture_sent: Vec<Vec<Command>>,
}

impl BbkState {
    /// Viewing perspective: the chosen one, else the active unit's player.
    #[must_use]
    pub(crate) fn perspective(&self) -> Team {
        self.perspective
            .or_else(|| {
                self.view
                    .as_ref()
                    .and_then(|view| view.active().map(|unit| unit.team))
            })
            .unwrap_or(Team::P1)
    }

    /// Keep each side's newest Auto pilot decision for the side panel card.
    pub(crate) fn remember_autopilot(&mut self, decisions: Vec<AutopilotDecision>) {
        for decision in decisions {
            self.autopilot_last
                .retain(|kept| kept.team != decision.team);
            self.autopilot_last.push(decision);
        }
    }

    /// The decision the card shows: the viewer's side's newest one.
    #[must_use]
    pub(crate) fn autopilot_card(&self) -> Option<&AutopilotDecision> {
        let viewer = self.perspective();
        self.autopilot_last
            .iter()
            .find(|decision| decision.team == viewer)
    }

    /// The other side's newest decision, shown only as hidden.
    #[must_use]
    pub(crate) fn autopilot_opponent(&self) -> Option<&AutopilotDecision> {
        let viewer = self.perspective();
        self.autopilot_last
            .iter()
            .find(|decision| decision.team != viewer)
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
        if view.status != SessionStatus::Active || self.busy {
            return None;
        }
        view.active().filter(|unit| {
            unit.alive && (unit.controller == Controller::Manual || !view.autopilot.available)
        })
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
    fn bbk_launch<T, Fut>(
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
        let future = op(client);
        let task = services.runtime.spawn(async move {
            let result = future.await.map_err(|error| error.to_string());
            ui.update(move |state, _| {
                if state.connection.epoch == epoch {
                    apply(state, result);
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    fn bbk_next_request_id(&mut self, prefix: &str) -> String {
        self.bbk.request_seq += 1;
        format!(
            "{prefix}-{}-{}",
            self.connection.epoch, self.bbk.request_seq
        )
    }

    /// Apps are only served by an Embedded companion to a registered workstation.
    pub(crate) fn apps_supported(&self) -> bool {
        self.connected()
            && self.is_local_backend()
            && self.registration.context.is_some()
            && self.permission(Permission::ReadWorkstationActivity)
    }

    /// Auto pilot availability before a game exists, from the Assistant setting.
    pub(crate) fn bbk_setup_autopilot(&self) -> AutopilotAvailability {
        AutopilotAvailability::from_assistant(self.inbox_qa_settings())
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
        let visible = matches!(
            self.page,
            crate::app::Page::Workstation | crate::app::Page::Apps
        );
        if visible && self.apps_supported() && !self.fixture {
            if now >= self.bbk.apps_refresh_at {
                self.refresh_apps();
                changed = true;
            }
            tx.wake_after(std::time::Duration::from_secs_f64(APPS_REFRESH_SECS));
        }
        let autopilot_turn = self.page == crate::app::Page::Apps
            && self.bbk.screen == Screen::Game
            && !self.bbk.busy
            && self
                .bbk
                .view
                .as_ref()
                .is_some_and(SessionView::autopilot_turn);
        if autopilot_turn {
            match self.bbk.autopilot_at {
                None => {
                    self.bbk.autopilot_at = Some(now + AUTOPILOT_DELAY_SECS);
                    tx.wake_after(std::time::Duration::from_secs_f64(AUTOPILOT_DELAY_SECS));
                    changed = true;
                }
                Some(at) if now >= at => {
                    self.bbk.autopilot_at = None;
                    self.bbk_run_autopilot();
                    changed = true;
                }
                Some(at) => tx.wake_after(std::time::Duration::from_secs_f64((at - now).max(0.05))),
            }
        } else if self.bbk.autopilot_at.take().is_some() {
            changed = true;
        }
        if let Some(timeline) = self.bbk.timeline.as_mut() {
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

    /// Open an app from the Apps tab or the Workstation Status row.
    pub(crate) fn open_bbk(&mut self, resume: Option<String>, tx: &mut rune::Tx) {
        let launchable = listed_apps(&self.bbk.apps)
            .iter()
            .any(|app| app.id == fleetworks_contracts::bbk::BBK_APP_ID);
        if !launchable {
            return;
        }
        self.navigate_destination(crate::app::Page::Apps, tx);
        self.bbk.clear_board_input();
        self.bbk.notice = None;
        self.bbk.error = None;
        self.bbk.autopilot_last.clear();
        match resume {
            Some(session) => {
                self.bbk.screen = Screen::Game;
                self.bbk_load_session(session);
                tx.focus("bbk-board", tx.focus_visible());
            }
            None => {
                self.bbk.screen = Screen::Setup;
                tx.focus("bbk-start", tx.focus_visible());
            }
        }
    }

    pub(crate) fn bbk_back_to_list(&mut self) {
        self.bbk.screen = Screen::List;
        self.bbk.clear_board_input();
        self.bbk.game_request = None;
        self.bbk.busy = false;
        self.bbk.autopilot_at = None;
    }

    /// Change a roster: add a type (capped at the ruleset's maximum) or remove a row.
    pub(crate) fn bbk_add_unit(&mut self, team: Team, kind: UnitKind) {
        let roster = &mut self.bbk.setup.rosters[team.index()];
        if roster.len() < usize::from(Ruleset::current().max_units) {
            roster.push(RosterEntry::new(kind, false));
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
        let request = SessionCreateRequest {
            request_id: self.bbk_next_request_id("bbk-create"),
            name: None,
            p1,
            p2,
        };
        self.bbk.busy = true;
        self.bbk.error = None;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move { client.bbk_create_session(&request).await },
            |state, result| {
                state.bbk.busy = false;
                state.bbk.game_request = None;
                match result {
                    Ok(view) => {
                        state.bbk.perspective = None;
                        state.bbk.view = Some(view);
                        state.bbk.screen = Screen::Game;
                        state.bbk.recent.clear();
                        state.bbk.autopilot_last.clear();
                        state.refresh_apps();
                    }
                    Err(error) => state.bbk.error = Some(error),
                }
            },
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    pub(crate) fn bbk_load_session(&mut self, session: String) {
        let perspective = self.bbk.perspective();
        self.bbk.busy = true;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move {
                client
                    .bbk_session(&SessionQuery {
                        session,
                        perspective,
                    })
                    .await
            },
            |state, result| {
                state.bbk.busy = false;
                state.bbk.game_request = None;
                match result {
                    Ok(view) => {
                        state.bbk.view = Some(view);
                        state.bbk.error = None;
                    }
                    Err(error) => state.bbk.error = Some(error),
                }
            },
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    /// P1/P2 view switch: changes only what this client shows.
    pub(crate) fn bbk_set_perspective(&mut self, team: Team) {
        self.bbk.perspective = Some(team);
        self.bbk.clear_board_input();
        if let Some(session) = self.bbk.view.as_ref().map(|view| view.session.clone()) {
            self.bbk_load_session(session);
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
        let board = Ruleset::current().board_size;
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
        let Some(view) = self.bbk.view.as_ref() else {
            return;
        };
        if self.fixture {
            self.bbk.fixture_sent.push(commands);
            return;
        }
        let request = CommandRequest {
            v: BBK_PROTOCOL_VERSION,
            session: view.session.clone(),
            perspective: self.bbk.perspective(),
            unit,
            expected_revision: view.revision,
            request_id: String::new(),
            controller_epoch: view.controller_epoch,
            commands,
        };
        let request = CommandRequest {
            request_id: self.bbk_next_request_id("bbk-command"),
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
        let request = AutopilotRequest {
            session: view.session.clone(),
            perspective: self.bbk.perspective(),
            expected_revision: view.revision,
            request_id: String::new(),
            controller_epoch: view.controller_epoch,
        };
        let request = AutopilotRequest {
            request_id: self.bbk_next_request_id("bbk-autopilot"),
            ..request
        };
        self.bbk.busy = true;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move { client.bbk_autopilot(&request).await },
            State::bbk_receipt,
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    fn bbk_receipt(state: &mut State, result: Result<CommandReceipt, String>) {
        state.bbk.busy = false;
        state.bbk.game_request = None;
        match result {
            Ok(receipt) => {
                state.bbk.notice = receipt.rejection.as_ref().map(|r| r.message.clone());
                state.bbk.recent.extend(receipt.events);
                let excess = state.bbk.recent.len().saturating_sub(40);
                state.bbk.recent.drain(..excess);
                state.bbk.remember_autopilot(receipt.autopilot);
                state.bbk.view = Some(receipt.view);
                state.bbk.error = None;
            }
            Err(error) => state.bbk.error = Some(error),
        }
    }

    pub(crate) fn bbk_pause(&mut self, pause: bool) {
        let Some(view) = self.bbk.view.as_ref() else {
            return;
        };
        let request = ControlRequest {
            session: view.session.clone(),
            perspective: self.bbk.perspective(),
            request_id: String::new(),
            controllers: Vec::new(),
        };
        let request = ControlRequest {
            request_id: self.bbk_next_request_id("bbk-control"),
            ..request
        };
        self.bbk.busy = true;
        self.bbk.game_request = self.bbk_launch(
            move |client| async move {
                if pause {
                    client.bbk_pause(&request).await
                } else {
                    client.bbk_resume(&request).await
                }
            },
            |state, result| {
                state.bbk.busy = false;
                state.bbk.game_request = None;
                match result {
                    Ok(view) => state.bbk.view = Some(view),
                    Err(error) => state.bbk.error = Some(error),
                }
            },
        );
        if self.bbk.game_request.is_none() {
            self.bbk.busy = false;
        }
    }

    // ---- Data → BBK ----------------------------------------------------------------------

    pub(crate) fn open_bbk_data(&mut self) {
        self.bbk.data_open = true;
        self.bbk.timeline = None;
        self.bbk.sessions = Load::Loading;
        self.bbk.sessions_cursor = None;
        self.bbk_load_sessions();
    }

    pub(crate) fn close_bbk_data(&mut self) {
        self.bbk.data_open = false;
        self.bbk.timeline = None;
        self.bbk.sessions_request = None;
        self.bbk.history_request = None;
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
        self.bbk.sessions_request = self.bbk_launch(
            move |client| async move { client.bbk_sessions(&query).await },
            move |state, result: Result<SessionsPage, String>| {
                state.bbk.sessions_request = None;
                match result {
                    Ok(page) => {
                        let mut rows = match std::mem::take(&mut state.bbk.sessions) {
                            Load::Ready(rows) if append => rows,
                            _ => Vec::new(),
                        };
                        for row in page.sessions {
                            if !rows.iter().any(|known| known.session == row.session) {
                                rows.push(row);
                            }
                        }
                        state.bbk.sessions = Load::Ready(rows);
                        state.bbk.sessions_cursor = page.next_cursor;
                    }
                    Err(error) => state.bbk.sessions = Load::Failed(error),
                }
            },
        );
        if self.bbk.sessions_request.is_none() && !self.fixture {
            self.bbk.sessions = Load::Failed("Apps need the Embedded backend".to_owned());
        }
    }

    pub(crate) fn bbk_open_timeline(&mut self, summary: &SessionSummary) {
        self.bbk.timeline = Some(Timeline {
            session: summary.session.clone(),
            name: summary.name.clone(),
            speed: 1.0,
            ..Timeline::default()
        });
        self.bbk.timeline_error = None;
        self.bbk_load_history(None);
    }

    pub(crate) fn bbk_timeline_perspective(&self) -> Team {
        self.bbk.timeline_perspective.unwrap_or(Team::P1)
    }

    pub(crate) fn bbk_set_timeline_perspective(&mut self, team: Team) {
        self.bbk.timeline_perspective = Some(team);
        if let Some(timeline) = self.bbk.timeline.as_mut() {
            let selected = timeline.selected;
            timeline.turns.clear();
            timeline.next_after_turn = None;
            timeline.selected = selected;
        }
        self.bbk_load_history(None);
    }

    /// Load recorded turns. Playback never computes, rolls or spends anything.
    pub(crate) fn bbk_load_history(&mut self, after_turn: Option<u32>) {
        let Some(timeline) = self.bbk.timeline.as_ref() else {
            return;
        };
        if self.fixture {
            return;
        }
        let query = HistoryQuery {
            session: timeline.session.clone(),
            perspective: self.bbk_timeline_perspective(),
            after_turn,
            limit: None,
        };
        self.bbk.history_request = self.bbk_launch(
            move |client| async move { client.bbk_history(&query).await },
            move |state, result: Result<HistoryPage, String>| {
                state.bbk.history_request = None;
                let Some(timeline) = state.bbk.timeline.as_mut() else {
                    return;
                };
                match result {
                    Ok(page) if page.session == timeline.session => {
                        let first_page = after_turn.is_none();
                        if first_page {
                            timeline.turns.clear();
                        }
                        timeline.turns.extend(page.turns);
                        timeline.next_after_turn = page.next_after_turn;
                        timeline.live_revision = page.live_revision;
                        if first_page {
                            // Open on the latest recorded state.
                            timeline.selected = timeline.turns.len().saturating_sub(1);
                        }
                        state.bbk.timeline_error = None;
                        if let Some(next) = page.next_after_turn {
                            state.bbk_load_history(Some(next));
                        }
                    }
                    Ok(_) => {}
                    Err(error) => state.bbk.timeline_error = Some(error),
                }
            },
        );
    }

    /// "Resume current game" opens the authoritative live head, never the scrubbed past.
    pub(crate) fn bbk_resume_from_timeline(&mut self, tx: &mut rune::Tx) {
        let Some(session) = self.bbk.timeline.as_ref().map(|t| t.session.clone()) else {
            return;
        };
        self.open_bbk(Some(session), tx);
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
            ghosts: vec![
                fleetworks_contracts::bbk::GhostView {
                    slot: 0,
                    ready: true,
                },
                fleetworks_contracts::bbk::GhostView {
                    slot: 1,
                    ready: true,
                },
            ],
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
        field.ghosts[1].ready = false;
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
        ruleset_version: 2,
        revision: 21,
        turn: 6,
        status: SessionStatus::Active,
        perspective,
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
        autopilot: AutopilotAvailability {
            available: autopilot,
            reason: (!autopilot)
                .then(|| "Assistant is off. Turn it on in Settings to use Auto pilot".to_owned()),
        },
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
        v: fleetworks_contracts::bbk::AUTOPILOT_RECORD_VERSION,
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
    }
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
        };
        self.bbk.apps = Load::Ready(AppsStatus {
            apps: vec![app(AppPhase::Ready)],
        });
        let game = |state: &mut State, view: SessionView| {
            state.page = crate::app::Page::Apps;
            state.bbk.screen = Screen::Game;
            state.bbk.perspective = Some(view.perspective);
            state.bbk.view = Some(view);
        };
        match scene {
            "workstation" => self.page = crate::app::Page::Workstation,
            "apps" => self.page = crate::app::Page::Apps,
            "apps-starting" => {
                self.bbk.apps = Load::Ready(AppsStatus {
                    apps: vec![app(AppPhase::Starting)],
                });
                self.page = crate::app::Page::Apps;
            }
            "setup" => {
                self.page = crate::app::Page::Apps;
                self.bbk.screen = Screen::Setup;
                self.bbk.setup.rosters[1] = vec![
                    RosterEntry::new(UnitKind::Knight, false),
                    RosterEntry::new(UnitKind::Knight, false),
                ];
            }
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
            "autopilot" => game(self, fixture_view(Team::P1, "P1-B1", true)),
            "autopilot-io" | "autopilot-io-route" => {
                // P1's Bomber just ran its model-chosen plan; a ghost hit cut it short.
                game(self, fixture_view(Team::P1, "P2-B1", true));
                let opponent =
                    fixture_decision(fleetworks_contracts::bbk::DecisionSource::Autopilot)
                        .project(Team::P2);
                self.bbk.remember_autopilot(vec![
                    AutopilotDecision {
                        unit: "P2-B1".into(),
                        team: Team::P2,
                        turn: 4,
                        ..opponent
                    },
                    fixture_decision(fleetworks_contracts::bbk::DecisionSource::Autopilot),
                ]);
                self.bbk.autopilot_open = true;
                if scene == "autopilot-io-route" {
                    // Scroll so stage 2's Thought and Wrote are in frame; stage 1 sits above it.
                    self.reveal_control("bbk-autopilot-route-source");
                }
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
                // burst on P2's Knight, and the Knight traces its escape from the field (the
                // confirm card itself is the bbk-confirm scene; its scrim would hide the board).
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
                self.bbk_board_down(Cell::new(5, 10));
                for cell in [Cell::new(6, 10), Cell::new(7, 10), Cell::new(7, 9)] {
                    self.bbk_board_drag(cell);
                }
            }
            "autopilot-io-timeline" => {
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
                self.reveal_control("bbk-decision-18-route-source");
            }
            "sessions" | "timeline" => {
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
                    let turns = (0..3)
                        .map(|turn| TurnRecord {
                            turn,
                            unit: (turn > 0).then(|| "P1-K1".to_owned()),
                            controller: Controller::Manual,
                            source: fleetworks_contracts::bbk::DecisionSource::Manual,
                            end: fixture_view(Team::P1, "P2-K1", false),
                            events: Vec::new(),
                            autopilot: Vec::new(),
                        })
                        .collect();
                    self.bbk.timeline = Some(Timeline {
                        session: summary.session.clone(),
                        name: summary.name.clone(),
                        turns,
                        selected: 2,
                        speed: 1.0,
                        ..Timeline::default()
                    });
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
    use fleetworks_contracts::bbk::FieldView;
    use fleetworks_contracts::bbk::Fright;
    use fleetworks_contracts::bbk::BBK_APP_ID;
    use fleetworks_contracts::chat::QaPhase;
    use fleetworks_contracts::chat::QaSettings;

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
            autopilot: AutopilotAvailability {
                available,
                reason: (!available).then(|| "Assistant is off".to_owned()),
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
    fn autopilot_units_fall_back_to_manual_when_the_assistant_is_off() {
        let off = game_state(fixture_view(Controller::Autopilot, false));
        assert!(
            off.bbk.manual_unit().is_some(),
            "manual control while Auto pilot is unavailable"
        );
        let on = game_state(fixture_view(Controller::Autopilot, true));
        assert!(
            on.bbk.manual_unit().is_none(),
            "Auto pilot drives its own unit"
        );
        assert!(on.bbk.view.as_ref().unwrap().autopilot_turn());
    }

    #[test]
    fn setup_switches_are_disabled_without_the_assistant_and_rosters_cap_at_three() {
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
        let _ = QaSettings::new(true, QaPhase::Ready, 1, 1, true);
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
    fn apps_tab_and_workstation_row_list_bbk_only_when_its_service_is_healthy() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let workstation = runtime("workstation", size);
            assert!(workstation.find("workstation-apps").is_some(), "{size:?}");
            assert!(
                workstation.find("workstation-app-open").is_some(),
                "{size:?}"
            );
            let apps = runtime("apps", size);
            assert!(apps.find("apps-app-open").is_some(), "{size:?}");
            assert!(apps.find("apps-app-resume").is_some(), "{size:?}");
            assert!(
                apps.find("nav-apps").is_some() || apps.find("top-tab-apps").is_some(),
                "Apps is a navigation destination at {size:?}"
            );
            let starting = runtime("apps-starting", size);
            assert!(starting.find("apps-app-open").is_none(), "{size:?}");
            assert!(starting.find("apps-empty").is_some(), "{size:?}");
        }
    }

    #[test]
    fn bbk_scenes_render_setup_board_confirm_and_timeline_at_both_sizes() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let setup = runtime("setup", size);
            assert!(setup.find("bbk-start").is_some());
            assert!(setup.find("bbk-autopilot-unavailable").is_some());
            assert!(runtime("game", size).find("bbk-board-cell-13-13").is_some());
            assert!(runtime("trace", size).find("bbk-trace-label").is_some());
            let confirm = runtime("confirm", size);
            assert!(confirm.find("bbk-confirm").is_some());
            assert!(confirm.find("bbk-confirm-cost").is_some());
            assert!(runtime("autopilot", size).find("bbk-deciding").is_some());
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
                .find("bbk-autopilot-card")
                .is_some());
            assert!(runtime("autopilot-io-route", size)
                .find("bbk-autopilot-route")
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
    fn autopilot_card_shows_both_stages_received_thought_wrote_and_hides_the_opponents() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = runtime("autopilot-io", size);
            // Stage 1, posture. Received: the prompt as sent, no move list, a copy action.
            let posture = text_of(&runtime, "bbk-autopilot-posture-prompt").expect("posture");
            assert!(posture.contains("Choose a posture for P1-B1"), "{size:?}");
            assert!(posture.ends_with("Posture:") && !posture.contains("Routes:"));
            for key in ["bbk-autopilot-posture-copy", "bbk-autopilot-route-copy"] {
                assert!(runtime.elements().iter().any(|element| {
                    element.key.as_deref() == Some(key) && element.role == "button"
                }));
            }
            // Thought: options ranked by the model, planner score beside, tokens.
            let lines: Vec<String> = runtime
                .elements()
                .into_iter()
                .filter_map(|element| element.text)
                .filter(|text| text.contains("% · logit"))
                .collect();
            assert_eq!(
                &lines[..3],
                [
                    "ADVANCE · 54.6% · logit 1.83 · planner -130 (chosen)",
                    "RETREAT · 29.3% · logit 1.21 · planner -170",
                    "END_TURN · 16.1% · logit 0.61 · planner -170",
                ]
            );
            assert_eq!(
                text_of(&runtime, "bbk-autopilot-posture-tokens").as_deref(),
                Some("Tokens: 118/1024")
            );
            // Wrote: the raw answer and the validated record.
            assert_eq!(
                text_of(&runtime, "bbk-autopilot-posture-raw").as_deref(),
                Some(
                    r#"Answer advance -> {"v":2,"decision":"D18_2","stage":"posture","choice":"ADVANCE"}"#
                )
            );
            // Stage 2, route: routes A1..A3 plus END_TURN, the reason, tokens with reason room.
            let route = text_of(&runtime, "bbk-autopilot-route-prompt").expect("route");
            assert!(route.contains("3. A3: Plant at [8, 10]\n0. End turn\nBest route number:"));
            assert_eq!(
                &lines[3..],
                [
                    "A2 · 47.3% · logit 1.75 · planner -65 · Move to [7, 10] (2 steps), then throw at [5, 9] (chosen)",
                    "A1 · 33.3% · logit 1.40 · planner -30 · Move to [6, 11] (2 steps)",
                    "A3 · 10.1% · logit 0.40 · planner -100 · Plant at [8, 10]",
                    "END_TURN · 8.3% · logit 0.20 · End turn",
                ]
            );
            assert_eq!(
                text_of(&runtime, "bbk-autopilot-route-reason").as_deref(),
                Some(
                    "Reason (model text): The throw hits the enemy Knight while it has no shield."
                )
            );
            assert!(
                runtime.find("bbk-autopilot-posture-reason").is_none(),
                "one reason per turn"
            );
            assert_eq!(
                text_of(&runtime, "bbk-autopilot-route-tokens").as_deref(),
                Some("Tokens: 164/1024 (+40 for the reason)")
            );
            assert_eq!(
                text_of(&runtime, "bbk-autopilot-route-latency").as_deref(),
                Some("Latency: choice 290 ms · reason 640 ms")
            );
            assert_eq!(
                text_of(&runtime, "bbk-autopilot-route-source").as_deref(),
                Some("A2 · model · 290 ms")
            );
            // Steps that ran.
            let steps: Vec<String> = runtime
                .elements()
                .into_iter()
                .filter_map(|element| element.text)
                .filter(|text| text.contains(" · ran") || text.contains(" · cut short"))
                .collect();
            assert_eq!(
                steps,
                [
                    "1. MOVE [8, 10] · ran",
                    "2. MOVE [7, 10] · ran",
                    "3. THROW [5, 9] · cut short",
                    "4. END TURN · cut short",
                ]
            );
            assert!(runtime.find("bbk-autopilot-cut").is_some());
            assert_eq!(
                text_of(&runtime, "bbk-autopilot-opponent").as_deref(),
                Some("Turn 4 · P2-B1: hidden (opponent's Auto pilot)")
            );
            // Keyboard: Space on the focused toggle collapses the card.
            press_with_keyboard(&mut runtime, "bbk-autopilot-toggle");
            assert!(!runtime.state.bbk.autopilot_open);
            assert!(
                runtime.find("bbk-autopilot-route-prompt").is_none(),
                "{size:?}"
            );
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("bbk-autopilot-toggle")
                    && element.label.as_deref()
                        == Some(
                            "Auto pilot input and output: turn 5 · P1-B1 · ADVANCE · A2 · model",
                        )
            }));
        }
    }

    #[test]
    fn autopilot_card_names_each_stage_fallback_and_follows_the_viewer() {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_bbk_fixture("autopilot-io"));
        state.bbk.autopilot_last = vec![fixture_decision(
            fleetworks_contracts::bbk::DecisionSource::Fallback,
        )];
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
        assert_eq!(
            text_of(&runtime, "bbk-autopilot-posture-source").as_deref(),
            Some("ADVANCE · fallback (worker busy) · 0 ms")
        );
        assert_eq!(
            text_of(&runtime, "bbk-autopilot-route-source").as_deref(),
            Some("A1 · fallback (worker busy) · 0 ms")
        );
        assert_eq!(
            text_of(&runtime, "bbk-autopilot-posture-prompt").as_deref(),
            Some("No prompt sent (worker busy).")
        );
        assert_eq!(
            text_of(&runtime, "bbk-autopilot-route-reason").as_deref(),
            Some("No reason: worker busy")
        );
        assert!(runtime.find("bbk-autopilot-route-scores-only").is_some());
        assert_eq!(
            text_of(&runtime, "bbk-autopilot-route-raw").as_deref(),
            Some("No model answer.")
        );
        // From P2's view, P1's decision is the opponent's: nothing of it shows.
        runtime.update(|state, _| state.bbk.perspective = Some(Team::P2));
        runtime.frame(0.2);
        assert!(runtime.find("bbk-autopilot-route-prompt").is_none());
        assert_eq!(
            text_of(&runtime, "bbk-autopilot-opponent").as_deref(),
            Some("Turn 5 · P1-B1: hidden (opponent's Auto pilot)")
        );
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
