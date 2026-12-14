//! Pure BBK transition engine: `state + command + recorded randomness → next state + events`.
//!
//! The engine owns no I/O, wall clock or global state. Randomness comes from the
//! state's own [`Rng`] checkpoint, so replaying a recorded command on the same
//! state reproduces the same draws; recovery never rerolls. A rejected command
//! returns before the state is cloned for mutation, so it spends no AP and
//! draws no RNG.

use fleetworks_contracts::bbk::ActionKind;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::ExplosionCause;
use fleetworks_contracts::bbk::GhostTrigger;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::RejectionCode;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SimulationConfig;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitControl;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::RULESET_V4;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use super::environment::Environment;

/// Engine version recorded with every snapshot.
pub const ENGINE_VERSION: u16 = 1;
/// Version of the serialized [`GameState`].
pub const STATE_SCHEMA_VERSION: u16 = 1;

/// Deterministic random source checkpoint (SplitMix64 over a draw counter).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Rng {
    pub seed: u64,
    pub draws: u64,
}

impl Rng {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self { seed, draws: 0 }
    }

    pub(super) fn next_u64(&mut self) -> u64 {
        let mut z = self.seed.wrapping_add(
            self.draws
                .wrapping_add(1)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15),
        );
        self.draws += 1;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// The next `0..100` roll without consuming it.
    #[must_use]
    pub fn peek_percent(self) -> u8 {
        let mut copy = self;
        copy.percent()
    }

    /// A roll in `0..100`.
    fn percent(&mut self) -> u8 {
        u8::try_from(self.next_u64() % 100).expect("a value below 100 fits in u8")
    }
}

/// One stable ghost slot. Reactivating a field cannot create fresh charges.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Ghost {
    pub slot: u8,
    pub ready: bool,
    pub reset_epoch: u32,
    /// Newly acquired and unable to attack until its Banner's next own turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

/// Authoritative unit state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Unit {
    pub id: String,
    pub team: Team,
    pub kind: UnitKind,
    pub cell: Cell,
    pub health: u8,
    pub shield: u8,
    pub ap: u8,
    pub alive: bool,
    pub controller: Controller,
    pub fright_pending: bool,
    pub fright_active: bool,
    pub damaged_this_turn: bool,
    pub free_steps: u8,
    /// Knight attacks this own turn; only counted when the ruleset caps them, so states
    /// recorded under an uncapped ruleset serialize (and hash) exactly as before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attacks_this_turn: u8,
    pub field_active: bool,
    pub ghosts: Vec<Ghost>,
}

fn is_zero(value: &u8) -> bool {
    *value == 0
}

fn is_zero_turn(value: &u32) -> bool {
    *value == 0
}

/// A planted bomb. Bombs never block movement or planting.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Bomb {
    pub id: String,
    pub team: Team,
    pub planter: String,
    pub cell: Cell,
    pub planted_turn: u32,
    pub fuse_ends_turn: u32,
}

/// Complete authoritative game state. Private: never serialized to a client.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GameState {
    pub schema: u16,
    pub engine: u16,
    pub ruleset: u16,
    pub revision: u64,
    /// Global unit-turn counter, starting at 1.
    pub turn: u32,
    pub event_seq: u64,
    pub status: SessionStatus,
    pub first_team: Team,
    /// Locked unit order per team, `[P1, P2]`.
    pub order: [Vec<String>; 2],
    /// Index into `order` of the next unit to consider for each team.
    pub cursor: [usize; 2],
    pub active_team: Team,
    pub active_unit: Option<String>,
    pub units: Vec<Unit>,
    pub bombs: Vec<Bomb>,
    pub next_bomb: u32,
    pub outcome: Option<Outcome>,
    pub controller_epoch: u64,
    pub rng: Rng,
    /// Sudden-death field shrink applied so far (v2+). Omitted when zero, so earlier
    /// states serialize and hash as before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub field_shrink: u8,
    /// Last global turn with any shield or health loss (tracked only with sudden death).
    #[serde(default, skip_serializing_if = "is_zero_turn")]
    pub last_damage_turn: u32,
    /// Version-4 terrain, score, clock and private observation history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) environment: Option<Environment>,
}

/// Who sends a command and what it expects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Actor<'a> {
    pub unit: &'a str,
    pub expected_revision: u64,
    pub controller_epoch: u64,
    pub source: DecisionSource,
}

/// A turn closed by a step, with its end snapshot taken before the next start phase.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosedTurn {
    pub turn: u32,
    pub unit: String,
    pub snapshot: GameState,
}

/// The result of one accepted command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    pub state: GameState,
    pub events: Vec<EventRecord>,
    pub closed: Option<ClosedTurn>,
    /// The acting unit took damage, was defeated, or the game ended.
    pub interrupted: bool,
    /// Surviving enemy hits eligible for Frighten (simulation only; zero in real play).
    pub expected_frights: u32,
}

/// Whether randomness is drawn (real play) or replaced by expectation (planning).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Real,
    Simulate,
}

struct Ctx<'r> {
    state: GameState,
    rules: &'r Ruleset,
    events: Vec<EventRecord>,
    mode: Mode,
    mover: Option<String>,
    interrupted: bool,
    closed: Option<ClosedTurn>,
    expected_frights: u32,
    acting_team: Team,
    /// Defeats in the current damage phase, with the event sequence for each cause.
    defeats: Vec<(usize, u64)>,
}

impl GameState {
    /// Deploy both rosters, draw the first player once, and start turn 1.
    ///
    /// Units deploy point-symmetrically: P1 on row `board - 2`, P2 on row 1.
    #[must_use]
    pub fn new(
        rules: &Ruleset,
        p1: &[RosterEntry],
        p2: &[RosterEntry],
        seed: u64,
    ) -> (Self, Vec<EventRecord>) {
        let simulation = (rules.version == RULESET_V4.version).then(SimulationConfig::default);
        Self::deploy(rules, p1, p2, seed, simulation)
    }

    /// Start a version-4 match with the selected objective and clock phase.
    ///
    /// # Panics
    ///
    /// Panics if the initial hour is odd or outside the clock's 24-hour range.
    #[must_use]
    pub fn new_with_simulation(
        p1: &[RosterEntry],
        p2: &[RosterEntry],
        seed: u64,
        config: SimulationConfig,
    ) -> (Self, Vec<EventRecord>) {
        assert!(
            config.valid_hour(),
            "the simulation requires an even starting hour below 24"
        );
        Self::deploy(&RULESET_V4, p1, p2, seed, Some(config))
    }

    fn deploy(
        rules: &Ruleset,
        p1: &[RosterEntry],
        p2: &[RosterEntry],
        seed: u64,
        simulation: Option<SimulationConfig>,
    ) -> (Self, Vec<EventRecord>) {
        let board = rules.board_size;
        let mut units = Vec::new();
        let mut order: [Vec<String>; 2] = [Vec::new(), Vec::new()];
        for (team, roster) in [(Team::P1, p1), (Team::P2, p2)] {
            let columns = deploy_columns(roster.len(), board);
            let mut counts = [0_u8; 3];
            for (index, entry) in roster.iter().enumerate() {
                let kind_index = UnitKind::ALL
                    .iter()
                    .position(|kind| *kind == entry.kind)
                    .expect("every kind is listed");
                counts[kind_index] += 1;
                let id = format!(
                    "{}-{}{}",
                    team.label(),
                    entry.kind.letter(),
                    counts[kind_index]
                );
                let p1_cell = Cell::new(columns[index], board - 2);
                let cell = match team {
                    Team::P1 => p1_cell,
                    Team::P2 => Cell::new(board - 1 - p1_cell.x, board - 1 - p1_cell.y),
                };
                order[team.index()].push(id.clone());
                units.push(Unit {
                    id,
                    team,
                    kind: entry.kind,
                    cell,
                    health: rules.start_health,
                    shield: if entry.kind == UnitKind::Knight {
                        rules.knight_start_shield
                    } else {
                        0
                    },
                    ap: 0,
                    alive: true,
                    controller: if entry.autopilot {
                        Controller::Autopilot
                    } else {
                        Controller::Manual
                    },
                    fright_pending: false,
                    fright_active: false,
                    damaged_this_turn: false,
                    free_steps: 0,
                    attacks_this_turn: 0,
                    field_active: false,
                    ghosts: (0..rules.ghosts_per_banner)
                        .filter(|_| entry.kind == UnitKind::Banner)
                        .map(|slot| Ghost {
                            slot,
                            ready: true,
                            reset_epoch: 0,
                            pending: false,
                        })
                        .collect(),
                });
            }
        }
        let mut rng = Rng::new(seed);
        let roll = rng.next_u64();
        let first_team = if roll.is_multiple_of(2) {
            Team::P1
        } else {
            Team::P2
        };
        let state = Self {
            schema: STATE_SCHEMA_VERSION,
            engine: ENGINE_VERSION,
            ruleset: rules.version,
            revision: 1,
            turn: 0,
            event_seq: 0,
            status: SessionStatus::Active,
            first_team,
            order,
            cursor: [0, 0],
            active_team: first_team,
            active_unit: None,
            units,
            bombs: Vec::new(),
            next_bomb: 1,
            outcome: None,
            controller_epoch: 1,
            rng,
            field_shrink: 0,
            last_damage_turn: 0,
            environment: simulation.map(|config| Environment::new(config, seed)),
        };
        let mut ctx = Ctx::new(state, rules, Mode::Real, first_team);
        ctx.emit(
            None,
            EventKind::SessionCreated {
                first_team,
                roll: u32::try_from(roll % 2).expect("0 or 1"),
            },
        );
        ctx.start_turn(first_team);
        (ctx.state, ctx.events)
    }

    #[must_use]
    pub fn unit(&self, id: &str) -> Option<&Unit> {
        self.units.iter().find(|unit| unit.id == id)
    }

    fn unit_index(&self, id: &str) -> Option<usize> {
        self.units.iter().position(|unit| unit.id == id)
    }

    #[must_use]
    pub fn active(&self) -> Option<&Unit> {
        self.active_unit.as_deref().and_then(|id| self.unit(id))
    }

    /// Whether the current rules give each unit its own board observation.
    #[must_use]
    pub fn has_unit_observations(&self) -> bool {
        self.ruleset == RULESET_V4.version
    }

    /// Whether this game uses the Classic objective, including all games before V4.
    #[must_use]
    pub fn is_classic(&self) -> bool {
        self.environment.as_ref().is_none_or(Environment::classic)
    }

    fn structure_at(&self, cell: Cell) -> bool {
        self.environment
            .as_ref()
            .is_some_and(|environment| environment.blocked(cell))
    }

    fn clear_line(&self, from: Cell, to: Cell) -> bool {
        self.environment
            .as_ref()
            .is_none_or(|environment| environment.clear_line(from, to))
    }

    fn in_field(&self, origin: Cell, cell: Cell, radius: u8) -> bool {
        origin.distance(cell) <= radius && self.clear_line(origin, cell)
    }

    /// Banner field radius after any sudden-death shrink (never below 1).
    #[must_use]
    pub fn field_radius(&self, rules: &Ruleset) -> u8 {
        rules.field_radius.saturating_sub(self.field_shrink).max(1)
    }

    /// The alive unit standing on `cell`.
    #[must_use]
    pub fn occupant(&self, cell: Cell) -> Option<&Unit> {
        self.units
            .iter()
            .find(|unit| unit.alive && unit.cell == cell)
    }

    /// SHA-256 of the canonical serialized state (private; never sent to clients).
    #[must_use]
    pub fn canonical_hash(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("game state serializes");
        let digest = Sha256::digest(bytes);
        digest
            .iter()
            .fold(String::with_capacity(64), |mut out, byte| {
                use std::fmt::Write as _;
                write!(out, "{byte:02x}").expect("writing to a String cannot fail");
                out
            })
    }

    /// Upcoming units after the active one, following the locked orders.
    #[must_use]
    pub fn upcoming(&self, count: usize) -> Vec<String> {
        let mut out = Vec::new();
        if self.status == SessionStatus::Finished {
            return out;
        }
        let mut cursor = self.cursor;
        let mut team = self.active_team;
        for _ in 0..count {
            team = team.other();
            let Some((index, id)) = self.next_alive(team, cursor[team.index()]) else {
                break;
            };
            cursor[team.index()] = (index + 1) % self.order[team.index()].len();
            out.push(id);
        }
        out
    }

    fn next_alive(&self, team: Team, cursor: usize) -> Option<(usize, String)> {
        let order = &self.order[team.index()];
        (0..order.len())
            .map(|offset| (cursor + offset) % order.len())
            .find(|&index| self.unit(&order[index]).is_some_and(|unit| unit.alive))
            .map(|index| (index, order[index].clone()))
    }

    /// Validate and apply one command. A rejection leaves `self` untouched.
    pub fn apply(
        &self,
        rules: &Ruleset,
        actor: &Actor<'_>,
        command: &Command,
    ) -> Result<Step, RejectionCode> {
        self.apply_mode(rules, actor, command, Mode::Real)
    }

    /// Apply with expected randomness for planning; never draws RNG.
    pub(crate) fn simulate(
        &self,
        rules: &Ruleset,
        actor: &Actor<'_>,
        command: &Command,
    ) -> Result<Step, RejectionCode> {
        self.apply_mode(rules, actor, command, Mode::Simulate)
    }

    fn apply_mode(
        &self,
        rules: &Ruleset,
        actor: &Actor<'_>,
        command: &Command,
        mode: Mode,
    ) -> Result<Step, RejectionCode> {
        match self.status {
            SessionStatus::Finished => return Err(RejectionCode::GameOver),
            SessionStatus::Paused => return Err(RejectionCode::Paused),
            SessionStatus::Active => {}
        }
        if actor.expected_revision != self.revision {
            return Err(RejectionCode::StaleRevision);
        }
        if actor.controller_epoch != self.controller_epoch {
            return Err(RejectionCode::StaleController);
        }
        let index = self
            .unit_index(actor.unit)
            .ok_or(RejectionCode::UnknownUnit)?;
        if self.active_unit.as_deref() != Some(actor.unit) {
            return Err(RejectionCode::NotActiveUnit);
        }
        let unit = &self.units[index];
        let cost = self.validate(rules, unit, command)?;
        let mut ctx = Ctx::new(self.clone(), rules, mode, unit.team);
        ctx.state.revision += 1;
        ctx.mover = Some(unit.id.clone());
        let ap_left = unit.ap - cost;
        let controller = unit.controller;
        let action = ctx.emit(
            None,
            EventKind::Action {
                unit: unit.id.clone(),
                action: command.kind(),
                ap_cost: cost,
                ap_left,
                controller,
                source: actor.source,
            },
        );
        ctx.state.units[index].ap = ap_left;
        match command {
            Command::Move { to } => {
                let unit = &mut ctx.state.units[index];
                let free = unit.kind == UnitKind::Knight && unit.free_steps > 0;
                if free {
                    unit.free_steps -= 1;
                }
                let from = unit.cell;
                unit.cell = *to;
                let id = unit.id.clone();
                ctx.emit(
                    Some(action),
                    EventKind::Moved {
                        unit: id,
                        from,
                        to: *to,
                        free_step: free,
                    },
                );
                ctx.resolve_entry(action, index, from, *to);
            }
            Command::Attack { target } => {
                if rules.knight_max_attacks < u8::MAX || rules.knight_recovery_requires_no_attack {
                    ctx.state.units[index].attacks_this_turn += 1;
                }
                let target = ctx.state.unit_index(target).expect("validated target");
                ctx.damage(target, rules.knight_attack_damage, action);
            }
            Command::PlantBomb { cell } => {
                let id = format!("BM{}", ctx.state.next_bomb);
                ctx.state.next_bomb += 1;
                let unit = &ctx.state.units[index];
                let bomb = Bomb {
                    id: id.clone(),
                    team: unit.team,
                    planter: unit.id.clone(),
                    cell: *cell,
                    planted_turn: ctx.state.turn,
                    fuse_ends_turn: ctx.state.turn + u32::from(rules.bomb_fuse_turns),
                };
                let planter = unit.id.clone();
                ctx.state.bombs.push(bomb);
                ctx.emit(
                    Some(action),
                    EventKind::BombPlanted {
                        unit: planter,
                        bomb: id,
                        cell: *cell,
                    },
                );
            }
            Command::ThrowBomb { cell } => {
                ctx.explode(*cell, None, ExplosionCause::Throw, action);
            }
            Command::FieldOn | Command::FieldOff => {
                let active = matches!(command, Command::FieldOn);
                let unit = &mut ctx.state.units[index];
                unit.field_active = active;
                let id = unit.id.clone();
                ctx.emit(Some(action), EventKind::FieldChanged { unit: id, active });
            }
            Command::EndTurn => {
                ctx.end_turn(action);
            }
        }
        if !matches!(command, Command::EndTurn) && ctx.state.status != SessionStatus::Finished {
            ctx.acquire_ghosts();
            if let Some(outcome) = ctx.state.evaluate_outcome() {
                ctx.complete_environment_turn();
                ctx.finish(outcome, action);
            } else if !ctx.state.units[index].alive {
                // The active unit fell mid-action: close its turn exactly once.
                ctx.end_turn(action);
            } else {
                ctx.refresh_environment();
            }
        }
        if ctx.state.status == SessionStatus::Finished {
            ctx.interrupted = true;
        }
        Ok(ctx.into_step())
    }

    /// Check legality and return the AP cost. Hidden bombs never matter here.
    fn validate(
        &self,
        rules: &Ruleset,
        unit: &Unit,
        command: &Command,
    ) -> Result<u8, RejectionCode> {
        let board = rules.board_size;
        let need = |cost: u8| {
            if unit.ap < cost {
                Err(RejectionCode::InsufficientAp)
            } else {
                Ok(cost)
            }
        };
        let require_kind = |kind: UnitKind| {
            if unit.kind == kind {
                Ok(())
            } else {
                Err(RejectionCode::WrongUnitKind)
            }
        };
        match command {
            Command::Move { to } => {
                if unit.kind == UnitKind::Banner && unit.field_active {
                    return Err(RejectionCode::Rooted);
                }
                if !to.in_board(board) {
                    return Err(RejectionCode::OutOfBoard);
                }
                if !unit.cell.is_adjacent(*to) {
                    return Err(RejectionCode::NotAdjacent);
                }
                if self.structure_at(*to) {
                    return Err(RejectionCode::StructureBlocked);
                }
                if self.occupant(*to).is_some() {
                    return Err(RejectionCode::Occupied);
                }
                let free = unit.kind == UnitKind::Knight && unit.free_steps > 0;
                need(if free { 0 } else { rules.move_cost })
            }
            Command::Attack { target } => {
                require_kind(UnitKind::Knight)?;
                let target = self
                    .unit(target)
                    .filter(|target| target.alive && target.team != unit.team)
                    .ok_or(RejectionCode::InvalidTarget)?;
                if self.has_unit_observations()
                    && !self.in_field(unit.cell, target.cell, rules.knight_attack_range)
                {
                    // A named contact outside the legal observation cannot be probed for range.
                    return Err(RejectionCode::InvalidTarget);
                }
                if unit.cell.distance(target.cell) > rules.knight_attack_range {
                    return Err(RejectionCode::OutOfRange);
                }
                if unit.attacks_this_turn >= rules.knight_max_attacks {
                    return Err(RejectionCode::AttackLimit);
                }
                need(rules.knight_attack_cost)
            }
            Command::PlantBomb { cell } => {
                require_kind(UnitKind::Bomber)?;
                if !cell.in_board(board) {
                    return Err(RejectionCode::OutOfBoard);
                }
                if unit.cell.distance(*cell) > rules.bomber_range {
                    return Err(RejectionCode::OutOfRange);
                }
                if self.structure_at(*cell) || !self.clear_line(unit.cell, *cell) {
                    return Err(RejectionCode::InvalidTarget);
                }
                if self.occupant(*cell).is_some() {
                    return Err(RejectionCode::Occupied);
                }
                need(rules.bomber_plant_cost)
            }
            Command::ThrowBomb { cell } => {
                require_kind(UnitKind::Bomber)?;
                if !cell.in_board(board) {
                    return Err(RejectionCode::OutOfBoard);
                }
                if self.has_unit_observations()
                    && !self.in_field(unit.cell, *cell, rules.bomber_throw_range)
                {
                    return Err(RejectionCode::InvalidTarget);
                }
                if *cell == unit.cell || self.occupant(*cell).is_none() {
                    return Err(RejectionCode::InvalidTarget);
                }
                if unit.cell.distance(*cell) > rules.bomber_throw_range {
                    return Err(RejectionCode::OutOfRange);
                }
                need(rules.bomber_throw_cost)
            }
            Command::FieldOn => {
                require_kind(UnitKind::Banner)?;
                if unit.field_active {
                    return Err(RejectionCode::FieldAlreadyOn);
                }
                need(rules.field_on_cost)
            }
            Command::FieldOff => {
                require_kind(UnitKind::Banner)?;
                if !unit.field_active {
                    return Err(RejectionCode::FieldAlreadyOff);
                }
                need(rules.field_off_cost)
            }
            Command::EndTurn => Ok(0),
        }
    }

    /// Last player with a surviving unit wins; simultaneous elimination is a draw.
    #[must_use]
    pub fn evaluate_outcome(&self) -> Option<Outcome> {
        let alive = |team| {
            self.units
                .iter()
                .any(|unit| unit.alive && unit.team == team)
        };
        match (alive(Team::P1), alive(Team::P2)) {
            (true, true) => None,
            (true, false) => Some(Outcome::Winner { team: Team::P1 }),
            (false, true) => Some(Outcome::Winner { team: Team::P2 }),
            (false, false) => Some(Outcome::Draw),
        }
    }

    /// Pause: finish nothing new and invalidate outstanding decisions.
    pub fn pause(&self) -> Result<(Self, Vec<EventRecord>), RejectionCode> {
        match self.status {
            SessionStatus::Finished => Err(RejectionCode::GameOver),
            SessionStatus::Paused => Ok((self.clone(), Vec::new())),
            SessionStatus::Active => {
                let rules =
                    Ruleset::for_version(self.ruleset).ok_or(RejectionCode::UnknownSession)?;
                let mut ctx = Ctx::new(self.clone(), rules, Mode::Real, self.active_team);
                ctx.state.revision += 1;
                ctx.state.controller_epoch += 1;
                ctx.state.status = SessionStatus::Paused;
                ctx.emit(None, EventKind::Paused);
                Ok((ctx.state, ctx.events))
            }
        }
    }

    /// Resume with the current AP and statuses (never a new turn), applying controller changes.
    pub fn resume(
        &self,
        controls: &[UnitControl],
    ) -> Result<(Self, Vec<EventRecord>), RejectionCode> {
        if self.status == SessionStatus::Finished {
            return Err(RejectionCode::GameOver);
        }
        if controls
            .iter()
            .any(|control| self.unit(&control.unit).is_none())
        {
            return Err(RejectionCode::UnknownUnit);
        }
        let rules = Ruleset::for_version(self.ruleset).ok_or(RejectionCode::UnknownSession)?;
        let mut ctx = Ctx::new(self.clone(), rules, Mode::Real, self.active_team);
        ctx.state.revision += 1;
        ctx.state.controller_epoch += 1;
        ctx.state.status = SessionStatus::Active;
        let parent = ctx.emit(
            None,
            EventKind::Resumed {
                controller_epoch: ctx.state.controller_epoch,
            },
        );
        for control in controls {
            let index = ctx.state.unit_index(&control.unit).expect("checked above");
            if ctx.state.units[index].controller != control.controller {
                ctx.state.units[index].controller = control.controller;
                ctx.emit(
                    Some(parent),
                    EventKind::ControllerChanged {
                        unit: control.unit.clone(),
                        controller: control.controller,
                    },
                );
            }
        }
        Ok((ctx.state, ctx.events))
    }
}

/// Columns for `count` units on the P1 row, mirrored for P2.
fn deploy_columns(count: usize, board: u8) -> Vec<u8> {
    let middle = board / 2;
    match count {
        0 => Vec::new(),
        1 => vec![middle - 1],
        2 => vec![middle - 3, middle + 1],
        _ => (0..count)
            .map(|index| {
                let index = u8::try_from(index).expect("rosters are small");
                (middle - 4 + 3 * index).min(board - 1)
            })
            .collect(),
    }
}

impl<'r> Ctx<'r> {
    fn new(state: GameState, rules: &'r Ruleset, mode: Mode, acting_team: Team) -> Self {
        Self {
            state,
            rules,
            events: Vec::new(),
            mode,
            mover: None,
            interrupted: false,
            closed: None,
            expected_frights: 0,
            acting_team,
            defeats: Vec::new(),
        }
    }

    fn into_step(self) -> Step {
        Step {
            state: self.state,
            events: self.events,
            closed: self.closed,
            interrupted: self.interrupted,
            expected_frights: self.expected_frights,
        }
    }

    fn emit(&mut self, parent: Option<u64>, kind: EventKind) -> u64 {
        self.state.event_seq += 1;
        let seq = self.state.event_seq;
        self.events.push(EventRecord {
            seq,
            parent,
            turn: self.state.turn,
            revision: self.state.revision,
            kind,
        });
        seq
    }

    /// Stable ID order over unit indices.
    fn ordered_units(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.state.units.len()).collect();
        indices.sort_by(|a, b| self.state.units[*a].id.cmp(&self.state.units[*b].id));
        indices
    }

    fn resolve_entry(&mut self, parent: u64, mover: usize, from: Cell, to: Cell) {
        // Bombs on the entered cell, in planting order.
        let (triggered, kept): (Vec<Bomb>, Vec<Bomb>) = std::mem::take(&mut self.state.bombs)
            .into_iter()
            .partition(|bomb| bomb.cell == to);
        self.state.bombs = kept;
        for bomb in triggered {
            self.explode(bomb.cell, Some(bomb.id), ExplosionCause::Entry, parent);
        }
        self.acquire_ghosts();
        // Enemy fields crossed outside → inside, in stable Banner ID order.
        let mover_team = self.state.units[mover].team;
        for banner in self.ordered_units() {
            if !self.state.units[mover].alive {
                break;
            }
            let field = &self.state.units[banner];
            if field.team == mover_team || !field.alive || !field.field_active {
                continue;
            }
            let radius = self.state.field_radius(self.rules);
            let entered = !self.state.in_field(field.cell, from, radius)
                && self.state.in_field(field.cell, to, radius);
            if !entered {
                continue;
            }
            let Some(ghost) = field
                .ghosts
                .iter()
                .position(|ghost| ghost.ready && !ghost.pending)
            else {
                continue;
            };
            self.state.units[banner].ghosts[ghost].ready = false;
            let slot = self.state.units[banner].ghosts[ghost].slot;
            let attack = self.emit(
                Some(parent),
                EventKind::GhostAttack {
                    banner: self.state.units[banner].id.clone(),
                    ghost: slot,
                    target: self.state.units[mover].id.clone(),
                    trigger: GhostTrigger::Entry,
                },
            );
            self.ghost_hit(mover, attack);
        }
    }

    fn explode(&mut self, cell: Cell, bomb: Option<String>, cause: ExplosionCause, parent: u64) {
        let rules = self.rules;
        let (center, splash, radius) = match cause {
            ExplosionCause::Throw => (
                rules.throw_damage,
                rules.throw_splash_damage,
                rules.throw_splash_radius,
            ),
            ExplosionCause::Entry | ExplosionCause::Fuse => (
                rules.bomb_center_damage,
                rules.bomb_splash_damage,
                rules.bomb_splash_radius,
            ),
        };
        let explosion = self.emit(Some(parent), EventKind::Explosion { bomb, cell, cause });
        let victims: Vec<(usize, u8)> = self
            .ordered_units()
            .into_iter()
            .filter(|&index| self.state.units[index].alive)
            .filter_map(|index| match self.state.units[index].cell.distance(cell) {
                0 => Some((index, center)),
                _ if self
                    .state
                    .in_field(cell, self.state.units[index].cell, radius) =>
                {
                    Some((index, splash))
                }
                _ => None,
            })
            .collect();
        for (index, amount) in victims {
            let center = self.state.units[index].cell == cell;
            if center
                && rules.bomb_center_strips_shield
                && self.state.units[index].kind == UnitKind::Knight
            {
                self.damage_stripping_shield(index, amount, explosion);
            } else {
                self.damage(index, amount, explosion);
            }
        }
    }

    fn ghost_hit(&mut self, target: usize, parent: u64) {
        self.damage(target, self.rules.ghost_damage, parent);
        if !self.state.units[target].alive {
            return;
        }
        match self.mode {
            Mode::Simulate => {
                if self.state.units[target].team != self.acting_team {
                    self.expected_frights += 1;
                }
            }
            Mode::Real => {
                let roll = self.state.rng.percent();
                let success = roll < self.rules.frighten_percent;
                let id = self.state.units[target].id.clone();
                self.emit(
                    Some(parent),
                    EventKind::FrightenRoll {
                        target: id,
                        roll,
                        success,
                    },
                );
                if success {
                    self.state.units[target].fright_pending = true;
                }
            }
        }
    }

    /// Shield absorbs before health. Shield or health loss counts as taking damage.
    fn damage(&mut self, index: usize, amount: u8, parent: u64) {
        self.apply_damage(index, amount, false, parent);
    }

    /// A bomb center hit on a Knight (v2): every shield is removed, then the full amount
    /// hits health.
    fn damage_stripping_shield(&mut self, index: usize, amount: u8, parent: u64) {
        self.apply_damage(index, amount, true, parent);
    }

    fn apply_damage(&mut self, index: usize, amount: u8, strip_shield: bool, parent: u64) {
        let unit = &mut self.state.units[index];
        if !unit.alive || amount == 0 {
            return;
        }
        let stripped = if strip_shield { unit.shield } else { 0 };
        unit.shield -= stripped;
        let absorbed = unit.shield.min(amount);
        unit.shield -= absorbed;
        let shield_loss = absorbed + stripped;
        let health_loss = unit.health.min(amount - absorbed);
        unit.health -= health_loss;
        let damaged = shield_loss + health_loss > 0;
        if damaged {
            unit.damaged_this_turn = true;
        }
        let defeated = unit.health == 0;
        if defeated {
            unit.alive = false;
            unit.field_active = false;
        }
        let (id, health, shield) = (unit.id.clone(), unit.health, unit.shield);
        if damaged && self.rules.sudden_death_turn > 0 {
            self.state.last_damage_turn = self.state.turn;
        }
        if self.mover.as_deref() == Some(id.as_str()) {
            self.interrupted = true;
        }
        let damage = self.emit(
            Some(parent),
            EventKind::Damage {
                target: id.clone(),
                shield_loss,
                health_loss,
                health,
                shield,
            },
        );
        if defeated {
            let event = self.emit(Some(damage), EventKind::UnitDefeated { unit: id });
            if self.rules.acquires_ghosts {
                self.defeats.push((index, event));
            }
        }
    }

    /// Award ghosts after all damage on the same timing boundary has resolved.
    fn acquire_ghosts(&mut self) {
        if self.defeats.is_empty() {
            return;
        }
        let radius = self.state.field_radius(self.rules);
        let banners: Vec<_> = self
            .ordered_units()
            .into_iter()
            .filter(|&index| {
                let unit = &self.state.units[index];
                unit.kind == UnitKind::Banner && unit.alive && unit.field_active
            })
            .collect();
        for (defeated, event) in std::mem::take(&mut self.defeats) {
            let cell = self.state.units[defeated].cell;
            for &banner in &banners {
                if !self
                    .state
                    .in_field(self.state.units[banner].cell, cell, radius)
                {
                    continue;
                }
                let unit = &mut self.state.units[banner];
                let slot = u8::try_from(unit.ghosts.len()).expect("BBK rosters are small");
                unit.ghosts.push(Ghost {
                    slot,
                    ready: false,
                    reset_epoch: 0,
                    pending: true,
                });
                let banner_id = unit.id.clone();
                let count = unit.ghosts.len();
                self.emit(
                    Some(event),
                    EventKind::GhostAcquired {
                        banner: banner_id,
                        defeated: self.state.units[defeated].id.clone(),
                        ghost: slot,
                        count,
                    },
                );
            }
        }
    }

    fn refresh_environment(&mut self) {
        if let Some(environment) = &mut self.state.environment {
            environment.refresh(&self.state.units, &self.state.bombs, self.state.turn);
        }
    }

    fn complete_environment_turn(&mut self) {
        if let Some(environment) = &mut self.state.environment {
            environment.refresh(&self.state.units, &self.state.bombs, self.state.turn);
            environment.complete_turn(&self.state.units);
            self.refresh_environment();
        }
    }

    fn finish(&mut self, outcome: Outcome, parent: u64) {
        let unit = self.state.active_unit.take().unwrap_or_default();
        self.state.outcome = Some(outcome);
        self.state.status = SessionStatus::Finished;
        self.emit(Some(parent), EventKind::GameOver { outcome });
        self.closed = Some(ClosedTurn {
            turn: self.state.turn,
            unit,
            snapshot: self.state.clone(),
        });
    }

    /// Turn end: Banner attacks, expiring bombs, Knight recovery, status expiry, outcome.
    fn end_turn(&mut self, parent: u64) {
        let Some(active_id) = self.state.active_unit.clone() else {
            return;
        };
        let index = self
            .state
            .unit_index(&active_id)
            .expect("active unit exists");
        let rules = self.rules;
        if self.state.units[index].alive
            && self.state.units[index].kind == UnitKind::Banner
            && self.state.units[index].field_active
        {
            let slots: Vec<u8> = self.state.units[index]
                .ghosts
                .iter()
                .filter(|ghost| !ghost.pending)
                .map(|g| g.slot)
                .collect();
            let radius = self.state.field_radius(rules);
            for slot in slots {
                let banner = &self.state.units[index];
                let center = banner.cell;
                let team = banner.team;
                let target = self
                    .ordered_units()
                    .into_iter()
                    .filter(|&other| {
                        let unit = &self.state.units[other];
                        unit.alive
                            && unit.team != team
                            && self.state.in_field(center, unit.cell, radius)
                    })
                    .min_by_key(|&other| {
                        let unit = &self.state.units[other];
                        (
                            unit.health + unit.shield,
                            unit.cell.distance(center),
                            unit.id.clone(),
                        )
                    });
                let Some(target) = target else {
                    continue;
                };
                let attack = self.emit(
                    Some(parent),
                    EventKind::GhostAttack {
                        banner: active_id.clone(),
                        ghost: slot,
                        target: self.state.units[target].id.clone(),
                        trigger: GhostTrigger::TurnEnd,
                    },
                );
                self.ghost_hit(target, attack);
            }
        }
        self.acquire_ghosts();
        let turn = self.state.turn;
        let (expiring, kept): (Vec<Bomb>, Vec<Bomb>) = std::mem::take(&mut self.state.bombs)
            .into_iter()
            .partition(|bomb| bomb.fuse_ends_turn <= turn);
        self.state.bombs = kept;
        for bomb in expiring {
            self.explode(bomb.cell, Some(bomb.id), ExplosionCause::Fuse, parent);
        }
        self.acquire_ghosts();
        let unit = &mut self.state.units[index];
        if unit.alive
            && unit.kind == UnitKind::Knight
            && !(rules.knight_recovery_requires_no_damage && unit.damaged_this_turn)
            && !(rules.knight_recovery_requires_no_attack && unit.attacks_this_turn > 0)
            && unit.shield < rules.knight_max_shield
        {
            unit.shield += 1;
            let (id, shield) = (unit.id.clone(), unit.shield);
            self.emit(
                Some(parent),
                EventKind::ShieldRecovered { unit: id, shield },
            );
        }
        let unit = &mut self.state.units[index];
        if unit.fright_active {
            unit.fright_active = false;
            let id = unit.id.clone();
            self.emit(Some(parent), EventKind::FrightExpired { unit: id });
        }
        self.state.units[index].ap = 0;
        self.state.units[index].free_steps = 0;
        self.state.units[index].attacks_this_turn = 0;
        self.emit(
            Some(parent),
            EventKind::TurnEnded {
                unit: active_id.clone(),
            },
        );
        self.complete_environment_turn();
        if let Some(outcome) = self.state.evaluate_outcome() {
            self.finish(outcome, parent);
            return;
        }
        if let Some(outcome) = self
            .state
            .environment
            .as_ref()
            .and_then(Environment::objective_outcome)
        {
            self.finish(outcome, parent);
            return;
        }
        if let Some(outcome) = self.quiet_sudden_death() {
            self.finish(outcome, parent);
            return;
        }
        self.closed = Some(ClosedTurn {
            turn,
            unit: active_id,
            snapshot: self.state.clone(),
        });
        let next = self.state.active_team.other();
        self.start_turn(next);
    }

    /// In sudden death, a quiet stretch (no damage for the configured rounds) ends the
    /// match by total remaining health; equal totals are a draw.
    fn quiet_sudden_death(&self) -> Option<Outcome> {
        if !self.state.is_classic() {
            return None;
        }
        let rules = self.rules;
        let start = rules.sudden_death_turn;
        let turn = self.state.turn;
        if start == 0 || rules.sudden_death_quiet_rounds == 0 || turn < start {
            return None;
        }
        let quiet_since = self.state.last_damage_turn.max(start - 1);
        if turn - quiet_since < 2 * u32::from(rules.sudden_death_quiet_rounds) {
            return None;
        }
        let health = |team| {
            self.state
                .units
                .iter()
                .filter(|unit| unit.alive && unit.team == team)
                .map(|unit| u32::from(unit.health))
                .sum::<u32>()
        };
        Some(match health(Team::P1).cmp(&health(Team::P2)) {
            std::cmp::Ordering::Greater => Outcome::Winner { team: Team::P1 },
            std::cmp::Ordering::Less => Outcome::Winner { team: Team::P2 },
            std::cmp::Ordering::Equal => Outcome::Draw,
        })
    }

    /// Own-turn start: AP with pending Frighten, reset flags, refresh ghost charges.
    fn start_turn(&mut self, team: Team) {
        let Some((order_index, id)) = self.state.next_alive(team, self.state.cursor[team.index()])
        else {
            return;
        };
        let len = self.state.order[team.index()].len();
        self.state.cursor[team.index()] = (order_index + 1) % len;
        self.state.turn += 1;
        self.state.active_team = team;
        self.state.active_unit = Some(id.clone());
        let rules = self.rules;
        // Sudden death: fields shrink by 1 at the start of every round (2 unit turns).
        let start = rules.sudden_death_turn;
        if start > 0 && self.state.turn >= start && (self.state.turn - start).is_multiple_of(2) {
            let before = self.state.field_radius(rules);
            self.state.field_shrink = self.state.field_shrink.saturating_add(1);
            let field_radius = self.state.field_radius(rules);
            if field_radius < before || self.state.turn == start {
                self.emit(None, EventKind::SuddenDeath { field_radius });
            }
        }
        let first_turn = self.state.turn == 1;
        let index = self.state.unit_index(&id).expect("ordered unit exists");
        let unit = &mut self.state.units[index];
        let frightened = unit.fright_pending;
        unit.ap = if first_turn {
            rules.first_turn_ap
        } else {
            rules.turn_ap
        };
        if frightened {
            unit.fright_pending = false;
            unit.fright_active = true;
            unit.ap = unit.ap.saturating_sub(rules.frighten_ap_loss);
        }
        unit.damaged_this_turn = false;
        unit.attacks_this_turn = 0;
        unit.free_steps = if unit.kind == UnitKind::Knight {
            rules.knight_free_steps
        } else {
            0
        };
        for ghost in &mut unit.ghosts {
            ghost.ready = true;
            ghost.pending = false;
            ghost.reset_epoch += 1;
        }
        let ap = unit.ap;
        self.emit(
            None,
            EventKind::TurnStarted {
                unit: id,
                ap,
                frightened,
            },
        );
        self.refresh_environment();
    }
}

/// The action kind's AP cost for this unit right now, as the confirm step shows it.
#[must_use]
pub fn preview_cost(rules: &Ruleset, unit: &Unit, kind: ActionKind) -> u8 {
    match kind {
        ActionKind::Move if unit.kind == UnitKind::Knight && unit.free_steps > 0 => 0,
        other => rules.action_cost(other).unwrap_or(0),
    }
}
