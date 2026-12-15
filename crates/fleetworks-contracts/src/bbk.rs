//! BBK (Bombs, Banners & Knights) wire contract.
//!
//! The versioned ruleset, typed commands, projected session views, events, and
//! the movement trace preview shared by the native client and the Embedded
//! companion. Every view here is already projected for one player: it never
//! carries the private RNG checkpoint, the canonical state hash, or bombs the
//! viewer may not see. BBK is served by the Embedded companion over private
//! IPC only; Distributed HTTP gateways do not route these paths.

use std::fmt;

use serde::Deserialize;
use serde::Serialize;

pub use crate::apps::AppEntry;
pub use crate::apps::AppPhase;
pub use crate::apps::AppsStatus;
pub use crate::apps::APPS_PATH;

/// Stable app identifier listed by [`APPS_PATH`].
pub const BBK_APP_ID: &str = "bbk";
/// Companion support for version-4 simulation requests and projections.
pub const BBK_SIMULATION_CAPABILITY: &str = "bbk.simulation.v4";
/// Owner-scoped neutral board available for the live game and recorded turns.
pub const BBK_PUBLIC_VIEW_CAPABILITY: &str = "bbk.public-view.v1";
/// Configured policy at startup. Replay identifies the actual decision source.
pub const BBK_MOE_CAPABILITY: &str = "bbk.autopilot.moe";
/// Legacy imitation checkpoint configured at startup.
pub const BBK_LEGACY_CAPABILITY: &str = "bbk.autopilot.legacy";
/// No checkpoint configured. Only the deterministic planner is available.
pub const BBK_PLANNER_CAPABILITY: &str = "bbk.autopilot.planner";
/// Display title of the BBK app.
pub const BBK_TITLE: &str = "BBK";
/// Full display name of the BBK app.
pub const BBK_SUBTITLE: &str = "Bombs, Banners & Knights";
/// Version of the BBK command and view protocol.
pub const BBK_PROTOCOL_VERSION: u16 = 1;

/// Create a BBK session.
pub const BBK_SESSION_CREATE_PATH: &str = "/api/v1/apps/bbk/sessions/create";
/// Page through BBK sessions owned by the registered workstation.
pub const BBK_SESSIONS_PATH: &str = "/api/v1/apps/bbk/sessions";
/// Read the live head of one BBK session for one perspective.
pub const BBK_SESSION_PATH: &str = "/api/v1/apps/bbk/session";
/// Page through recorded turns of one BBK session.
pub const BBK_HISTORY_PATH: &str = "/api/v1/apps/bbk/history";
/// Read the deterministic plan shortlist for the active unit.
pub const BBK_CANDIDATES_PATH: &str = "/api/v1/apps/bbk/candidates";
/// Submit one manual command batch.
pub const BBK_COMMANDS_PATH: &str = "/api/v1/apps/bbk/commands";
/// Run the active unit's Auto pilot turn.
pub const BBK_AUTOPILOT_PATH: &str = "/api/v1/apps/bbk/autopilot";
/// Read progress for a specific Auto pilot turn while it is running.
pub const BBK_AUTOPILOT_PROGRESS_PATH: &str = "/api/v1/apps/bbk/autopilot/progress";
/// Pause a session.
pub const BBK_PAUSE_PATH: &str = "/api/v1/apps/bbk/pause";
/// Resume a session, optionally changing unit controllers.
pub const BBK_RESUME_PATH: &str = "/api/v1/apps/bbk/resume";

/// Maximum sessions returned by one [`BBK_SESSIONS_PATH`] page.
pub const MAX_SESSIONS_PAGE: u16 = 50;
/// Maximum turns returned by one [`BBK_HISTORY_PATH`] page.
pub const MAX_HISTORY_PAGE: u16 = 40;
/// Maximum commands in one batch (a traced path on the 14×14 board).
pub const MAX_COMMAND_BATCH: usize = 16;
/// Maximum length of request IDs and session names.
pub const MAX_LABEL_LEN: usize = 80;

/// Planner limits, versioned with the ruleset.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlannerLimits {
    pub beam_width: u16,
    pub max_expansions: u16,
    pub max_steps: u8,
    pub max_plans: u8,
}

/// Every BBK game number in one versioned value.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Ruleset {
    pub version: u16,
    pub board_size: u8,
    pub max_units: u8,
    pub start_health: u8,
    pub turn_ap: u8,
    /// AP of the very first unit turn of a match (global turn 1).
    pub first_turn_ap: u8,
    pub move_cost: u8,
    pub knight_free_steps: u8,
    pub knight_start_shield: u8,
    pub knight_max_shield: u8,
    pub knight_attack_cost: u8,
    pub knight_attack_range: u8,
    pub knight_attack_damage: u8,
    /// Knight attacks allowed per own turn; `u8::MAX` means no cap (ruleset v1).
    pub knight_max_attacks: u8,
    pub bomber_plant_cost: u8,
    pub bomber_throw_cost: u8,
    /// Plant range.
    pub bomber_range: u8,
    pub bomber_throw_range: u8,
    /// A bomb's center hit (planted center or thrown target) removes all Knight shields first.
    pub bomb_center_strips_shield: bool,
    /// Knight shield recovery requires that it took no damage that turn (v1 rule).
    pub knight_recovery_requires_no_damage: bool,
    /// Knight shield recovery requires that it made no attack that turn (v2 rule).
    pub knight_recovery_requires_no_attack: bool,
    pub throw_damage: u8,
    pub throw_splash_damage: u8,
    pub throw_splash_radius: u8,
    pub bomb_center_damage: u8,
    pub bomb_splash_damage: u8,
    pub bomb_splash_radius: u8,
    /// Completed unit turns after placement before a bomb expires.
    pub bomb_fuse_turns: u8,
    pub field_on_cost: u8,
    pub field_off_cost: u8,
    pub field_radius: u8,
    pub ghosts_per_banner: u8,
    pub ghost_damage: u8,
    /// Surviving Banners gain a ghost for every unit defeated in their active field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub acquires_ghosts: bool,
    pub frighten_percent: u8,
    pub frighten_ap_loss: u8,
    /// Global unit turn from which sudden death applies; 0 disables it.
    pub sudden_death_turn: u32,
    /// In sudden death, a match with no damage for this many rounds (2 unit turns each)
    /// ends by total remaining health; equal totals are a draw.
    pub sudden_death_quiet_rounds: u8,
    pub planner: PlannerLimits,
}

/// Version 1: the confirmed mechanics plus the proposed v1 defaults. Kept for replaying
/// sessions recorded under it.
pub const RULESET_V1: Ruleset = Ruleset {
    version: 1,
    board_size: 14,
    max_units: 3,
    start_health: 5,
    turn_ap: 5,
    first_turn_ap: 5,
    move_cost: 1,
    knight_free_steps: 1,
    knight_start_shield: 1,
    knight_max_shield: 5,
    knight_attack_cost: 1,
    knight_attack_range: 1,
    knight_attack_damage: 1,
    knight_max_attacks: u8::MAX,
    bomber_plant_cost: 3,
    bomber_throw_cost: 3,
    bomber_range: 2,
    bomber_throw_range: 2,
    bomb_center_strips_shield: false,
    knight_recovery_requires_no_damage: true,
    knight_recovery_requires_no_attack: false,
    throw_damage: 1,
    throw_splash_damage: 1,
    throw_splash_radius: 1,
    bomb_center_damage: 2,
    bomb_splash_damage: 1,
    bomb_splash_radius: 1,
    bomb_fuse_turns: 2,
    field_on_cost: 3,
    field_off_cost: 1,
    field_radius: 3,
    ghosts_per_banner: 2,
    ghost_damage: 1,
    acquires_ghosts: false,
    frighten_percent: 30,
    frighten_ap_loss: 1,
    sudden_death_turn: 0,
    sudden_death_quiet_rounds: 0,
    planner: PlannerLimits {
        beam_width: 12,
        max_expansions: 2048,
        max_steps: 6,
        max_plans: 6,
    },
};

/// Version 2 (owner balance rulings, 2026-12-05, then calibrated by seeded self-play;
/// see docs/wiki/code/bbk.md): at most 2 Knight attacks per own turn; bomb center hits
/// strip Knight shields; Knight recovery needs only that it made no attack; Knight max
/// shield 3; fuse 3 turns; throw range 3; plant 2 AP; Frighten 40%; field off free; the
/// match's first unit turn has reduced AP; sudden death from global turn 60. Calibrated:
/// first-turn AP 3, throw damage 2, Knight start shield 0, field radius 2.
pub const RULESET_V2: Ruleset = Ruleset {
    version: 2,
    knight_max_attacks: 2,
    knight_max_shield: 3,
    bomber_plant_cost: 2,
    bomber_throw_range: 3,
    bomb_fuse_turns: 3,
    bomb_center_strips_shield: true,
    knight_recovery_requires_no_damage: false,
    knight_recovery_requires_no_attack: true,
    frighten_percent: 40,
    field_off_cost: 0,
    first_turn_ap: 3,
    throw_damage: 2,
    knight_start_shield: 0,
    field_radius: 2,
    sudden_death_turn: 60,
    sudden_death_quiet_rounds: 5,
    ..RULESET_V1
};

/// Version 3 starts Banners with one ghost and lets active fields gain ghosts on defeat.
pub const RULESET_V3: Ruleset = Ruleset {
    version: 3,
    ghosts_per_banner: 1,
    acquires_ghosts: true,
    frighten_percent: 25,
    ..RULESET_V2
};

/// Version 4 adds the optional, unit-observed simulation environment.
pub const RULESET_V4: Ruleset = Ruleset {
    version: 4,
    ..RULESET_V3
};

impl Ruleset {
    /// The ruleset used when a request omits its simulation configuration.
    #[must_use]
    pub fn current() -> &'static Self {
        &RULESET_V3
    }

    /// The ruleset a recorded session was created with.
    #[must_use]
    pub fn for_version(version: u16) -> Option<&'static Self> {
        match version {
            1 => Some(&RULESET_V1),
            2 => Some(&RULESET_V2),
            3 => Some(&RULESET_V3),
            4 => Some(&RULESET_V4),
            _ => None,
        }
    }

    /// AP an action costs, or `None` for an action that is not an AP spend.
    #[must_use]
    pub fn action_cost(&self, kind: ActionKind) -> Option<u8> {
        match kind {
            ActionKind::Move => Some(self.move_cost),
            ActionKind::Attack => Some(self.knight_attack_cost),
            ActionKind::PlantBomb => Some(self.bomber_plant_cost),
            ActionKind::ThrowBomb => Some(self.bomber_throw_cost),
            ActionKind::FieldOn => Some(self.field_on_cost),
            ActionKind::FieldOff => Some(self.field_off_cost),
            ActionKind::EndTurn => None,
        }
    }
}

/// One of the two local players.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Team {
    P1,
    P2,
}

impl Team {
    pub const BOTH: [Self; 2] = [Self::P1, Self::P2];

    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::P1 => Self::P2,
            Self::P2 => Self::P1,
        }
    }

    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::P1 => 0,
            Self::P2 => 1,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::P1 => "P1",
            Self::P2 => "P2",
        }
    }
}

/// Unit type.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitKind {
    Bomber,
    Banner,
    Knight,
}

impl UnitKind {
    pub const ALL: [Self; 3] = [Self::Bomber, Self::Banner, Self::Knight];

    /// Letter used in stable unit IDs (`P1-K1`).
    #[must_use]
    pub fn letter(self) -> char {
        match self {
            Self::Bomber => 'B',
            Self::Banner => 'F',
            Self::Knight => 'K',
        }
    }

    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Bomber => "Bomber",
            Self::Banner => "Banner",
            Self::Knight => "Knight",
        }
    }
}

/// A zero-based board cell, serialized as `[x, y]`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(from = "[u8; 2]", into = "[u8; 2]")]
pub struct Cell {
    pub x: u8,
    pub y: u8,
}

impl From<[u8; 2]> for Cell {
    fn from([x, y]: [u8; 2]) -> Self {
        Self { x, y }
    }
}

impl From<Cell> for [u8; 2] {
    fn from(cell: Cell) -> Self {
        [cell.x, cell.y]
    }
}

impl fmt::Display for Cell {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "[{}, {}]", self.x, self.y)
    }
}

impl Cell {
    #[must_use]
    pub fn new(x: u8, y: u8) -> Self {
        Self { x, y }
    }

    /// Manhattan distance, the only range measure on the open field.
    #[must_use]
    pub fn distance(self, other: Self) -> u8 {
        self.x.abs_diff(other.x) + self.y.abs_diff(other.y)
    }

    /// Whether `other` is one orthogonal step away.
    #[must_use]
    pub fn is_adjacent(self, other: Self) -> bool {
        self.distance(other) == 1
    }

    #[must_use]
    pub fn in_board(self, board_size: u8) -> bool {
        self.x < board_size && self.y < board_size
    }

    /// Orthogonal neighbours inside the board, in a stable order (up, right, down, left).
    #[must_use]
    pub fn neighbors(self, board_size: u8) -> Vec<Self> {
        let mut out = Vec::with_capacity(4);
        if self.y > 0 {
            out.push(Self::new(self.x, self.y - 1));
        }
        if self.x + 1 < board_size {
            out.push(Self::new(self.x + 1, self.y));
        }
        if self.y + 1 < board_size {
            out.push(Self::new(self.x, self.y + 1));
        }
        if self.x > 0 {
            out.push(Self::new(self.x - 1, self.y));
        }
        out
    }

    /// One orthogonal step toward `target`, along x first.
    #[must_use]
    pub fn step_toward(self, target: Self) -> Self {
        if self.x < target.x {
            Self::new(self.x + 1, self.y)
        } else if self.x > target.x {
            Self::new(self.x - 1, self.y)
        } else if self.y < target.y {
            Self::new(self.x, self.y + 1)
        } else if self.y > target.y {
            Self::new(self.x, self.y - 1)
        } else {
            self
        }
    }

    /// Whether the line between cell centers reaches `target` without crossing a blocker.
    ///
    /// The target cell itself can be seen even when it blocks the line. On diagonal
    /// corner crossings, either orthogonal cell can occlude the diagonal.
    #[must_use]
    pub fn has_clear_line(self, target: Self, blocked: impl Fn(Self) -> bool) -> bool {
        let steps_x = u32::from(self.x.abs_diff(target.x));
        let steps_y = u32::from(self.y.abs_diff(target.y));
        let delta_x = match target.x.cmp(&self.x) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        };
        let delta_y = match target.y.cmp(&self.y) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        };
        let mut cell = self;
        let (mut passed_x, mut passed_y) = (0, 0);
        while cell != target {
            let horizontal = (2 * passed_x + 1) * steps_y;
            let vertical = (2 * passed_y + 1) * steps_x;
            // Each step stays in the rectangle between the two endpoints.
            let step_x = |x: u8| x.checked_add_signed(delta_x).expect("between endpoints");
            let step_y = |y: u8| y.checked_add_signed(delta_y).expect("between endpoints");
            match horizontal.cmp(&vertical) {
                std::cmp::Ordering::Less => {
                    cell.x = step_x(cell.x);
                    passed_x += 1;
                }
                std::cmp::Ordering::Greater => {
                    cell.y = step_y(cell.y);
                    passed_y += 1;
                }
                std::cmp::Ordering::Equal => {
                    let x = step_x(cell.x);
                    let y = step_y(cell.y);
                    if blocked(Self::new(x, cell.y)) || blocked(Self::new(cell.x, y)) {
                        return false;
                    }
                    cell = Self::new(x, y);
                    passed_x += 1;
                    passed_y += 1;
                }
            }
            if cell != target && blocked(cell) {
                return false;
            }
        }
        true
    }
}

/// Who chooses a unit's actions.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Controller {
    #[default]
    Manual,
    Autopilot,
}

/// Where a recorded action came from.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionSource {
    #[default]
    Manual,
    /// Auto pilot chose a shortlisted plan.
    Autopilot,
    /// Auto pilot used the top deterministic plan (no model choice, timeout or bad output).
    Fallback,
    /// The engine closed the turn (the active unit was defeated).
    Engine,
}

/// One roster row: unit type and its own Auto pilot switch.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RosterEntry {
    pub kind: UnitKind,
    #[serde(default)]
    pub autopilot: bool,
}

impl RosterEntry {
    #[must_use]
    pub fn new(kind: UnitKind, autopilot: bool) -> Self {
        Self { kind, autopilot }
    }
}

/// Objective for a game using the unit-observed ruleset.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    #[default]
    Classic,
    Control,
    /// Offline simulation objective based on accumulated board coverage.
    Discovery,
}

impl GameMode {
    /// Objectives in the default Classic and Control calibration suite.
    pub const ALL: [Self; 2] = [Self::Classic, Self::Control];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Control => "Control",
            Self::Discovery => "Discovery",
        }
    }
}

/// Selects the version-4 environment. Older requests omit this configuration.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct SimulationConfig {
    pub mode: GameMode,
    /// An even hour from 0 through 22, where 0 is midnight.
    pub initial_hour: u8,
}

impl Default for SimulationConfig {
    fn default() -> Self {
        Self {
            mode: GameMode::Classic,
            initial_hour: 12,
        }
    }
}

impl SimulationConfig {
    #[must_use]
    pub fn valid_hour(self) -> bool {
        self.initial_hour < 24 && self.initial_hour.is_multiple_of(2)
    }
}

/// Create a session from two locked rosters. Order is the locked turn order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionCreateRequest {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub p1: Vec<RosterEntry>,
    pub p2: Vec<RosterEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation: Option<SimulationConfig>,
}

/// Why a request was malformed before it reached the engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestError {
    InvalidLabel,
    InvalidRoster,
    InvalidBatch,
    InvalidVersion,
    InvalidLimit,
    InvalidStartHour,
    InvalidGameMode,
}

impl fmt::Display for RequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidLabel => "request ID or name is empty or too long",
            Self::InvalidRoster => "each roster needs 1 to 3 units",
            Self::InvalidBatch => "a command batch needs 1 to 16 commands",
            Self::InvalidVersion => "unsupported BBK protocol version",
            Self::InvalidLimit => "page limit is out of range",
            Self::InvalidStartHour => "starting hour must be even and between 0 and 22",
            Self::InvalidGameMode => "game mode is unavailable in workstation sessions",
        })
    }
}

fn valid_label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_LABEL_LEN && !value.chars().any(char::is_control)
}

impl SessionCreateRequest {
    /// Check shape before the companion touches storage.
    pub fn validate(&self, rules: &Ruleset) -> Result<(), RequestError> {
        if !valid_label(&self.request_id) || self.name.as_deref().is_some_and(|n| !valid_label(n)) {
            return Err(RequestError::InvalidLabel);
        }
        let max = usize::from(rules.max_units);
        if [&self.p1, &self.p2]
            .iter()
            .any(|roster| roster.is_empty() || roster.len() > max)
        {
            return Err(RequestError::InvalidRoster);
        }
        if self.simulation.is_some_and(|config| !config.valid_hour()) {
            return Err(RequestError::InvalidStartHour);
        }
        if self
            .simulation
            .is_some_and(|config| !GameMode::ALL.contains(&config.mode))
        {
            return Err(RequestError::InvalidGameMode);
        }
        Ok(())
    }
}

/// One BBK command. Coordinates are zero-based `[x, y]`; MOVE is one orthogonal step.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Command {
    Move { to: Cell },
    Attack { target: String },
    PlantBomb { cell: Cell },
    ThrowBomb { cell: Cell },
    FieldOn,
    FieldOff,
    EndTurn,
}

impl Command {
    #[must_use]
    pub fn kind(&self) -> ActionKind {
        match self {
            Self::Move { .. } => ActionKind::Move,
            Self::Attack { .. } => ActionKind::Attack,
            Self::PlantBomb { .. } => ActionKind::PlantBomb,
            Self::ThrowBomb { .. } => ActionKind::ThrowBomb,
            Self::FieldOn => ActionKind::FieldOn,
            Self::FieldOff => ActionKind::FieldOff,
            Self::EndTurn => ActionKind::EndTurn,
        }
    }

    /// Stable text used for tie-breaking and logs.
    #[must_use]
    pub fn canonical(&self) -> String {
        match self {
            Self::Move { to } => format!("MOVE {} {}", to.x, to.y),
            Self::Attack { target } => format!("ATTACK {target}"),
            Self::PlantBomb { cell } => format!("PLANT_BOMB {} {}", cell.x, cell.y),
            Self::ThrowBomb { cell } => format!("THROW_BOMB {} {}", cell.x, cell.y),
            Self::FieldOn => "FIELD_ON".to_owned(),
            Self::FieldOff => "FIELD_OFF".to_owned(),
            Self::EndTurn => "END_TURN".to_owned(),
        }
    }
}

/// Action kind, the AP-spend classification the client's confirm step uses.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Move,
    Attack,
    PlantBomb,
    ThrowBomb,
    FieldOn,
    FieldOff,
    EndTurn,
}

impl ActionKind {
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Move => "Move",
            Self::Attack => "Attack",
            Self::PlantBomb => "Plant bomb",
            Self::ThrowBomb => "Throw bomb",
            Self::FieldOn => "Field on",
            Self::FieldOff => "Field off",
            Self::EndTurn => "End turn",
        }
    }

    /// Whether this action is a board action that needs a confirm step (all but End Turn).
    #[must_use]
    pub fn spends_ap(self) -> bool {
        self != Self::EndTurn
    }
}

/// A manual command batch for the active unit. Commands run in order and stop at the
/// first rejection or material interruption (the unit took damage or the game ended).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CommandRequest {
    pub v: u16,
    pub session: String,
    /// Perspective of the returned view.
    pub perspective: Team,
    pub unit: String,
    pub expected_revision: u64,
    pub request_id: String,
    pub controller_epoch: u64,
    pub commands: Vec<Command>,
}

impl CommandRequest {
    pub fn validate(&self) -> Result<(), RequestError> {
        if self.v != BBK_PROTOCOL_VERSION {
            return Err(RequestError::InvalidVersion);
        }
        if !valid_label(&self.request_id) || !valid_label(&self.session) || !valid_label(&self.unit)
        {
            return Err(RequestError::InvalidLabel);
        }
        if self.commands.is_empty() || self.commands.len() > MAX_COMMAND_BATCH {
            return Err(RequestError::InvalidBatch);
        }
        Ok(())
    }
}

/// Run the active Auto pilot unit's turn (server-chosen plan).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutopilotRequest {
    pub session: String,
    pub perspective: Team,
    pub expected_revision: u64,
    pub request_id: String,
    pub controller_epoch: u64,
}

/// Read the progress produced by the turn starting at `revision`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutopilotProgressQuery {
    pub session: String,
    pub perspective: Team,
    pub revision: u64,
}

/// Ordered progress for one Auto pilot turn. Polls return the accumulated events.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutopilotProgress {
    pub session: String,
    pub revision: u64,
    pub turn: u32,
    pub unit: String,
    pub team: Team,
    pub events: Vec<AutopilotProgressEvent>,
}

/// Live turn markers from the engine and the local policy. Execution events have committed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum AutopilotProgressEvent {
    Observe {
        view: Option<Box<SessionView>>,
    },
    Posture {
        stage: Option<DecisionStage>,
    },
    Route {
        decision: Option<Box<AutopilotDecision>>,
    },
    Execute {
        revision: u64,
        events: Vec<EventRecord>,
    },
    Published {
        revision: u64,
        interrupted: bool,
        rejection: Option<Rejection>,
    },
}

/// Change one unit's controller while resuming.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UnitControl {
    pub unit: String,
    pub controller: Controller,
}

/// Pause or resume a session.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ControlRequest {
    pub session: String,
    pub perspective: Team,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controllers: Vec<UnitControl>,
}

/// Read one session as a player or as a neutral observer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionQuery {
    pub session: String,
    pub perspective: Team,
    /// Request a read-only board independent of either player's observation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public_view: bool,
}

/// Page sessions, newest first.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionsQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
}

impl SessionsQuery {
    pub fn validate(&self) -> Result<u16, RequestError> {
        match self.limit {
            None => Ok(20),
            Some(limit) if (1..=MAX_SESSIONS_PAGE).contains(&limit) => Ok(limit),
            Some(_) => Err(RequestError::InvalidLimit),
        }
    }
}

/// Page recorded turns, oldest first, from `after_turn` (exclusive).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HistoryQuery {
    pub session: String,
    pub perspective: Team,
    /// Request neutral boards and public events for all recorded turns.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public_view: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
}

impl HistoryQuery {
    pub fn validate(&self) -> Result<u16, RequestError> {
        match self.limit {
            None => Ok(MAX_HISTORY_PAGE),
            Some(limit) if (1..=MAX_HISTORY_PAGE).contains(&limit) => Ok(limit),
            Some(_) => Err(RequestError::InvalidLimit),
        }
    }
}

/// Ask for the active unit's deterministic shortlist.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CandidatesQuery {
    pub session: String,
}

/// A planted bomb as the viewer may see it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BombView {
    pub id: String,
    pub team: Team,
    pub cell: Cell,
    /// Global turn whose end detonates the bomb.
    pub fuse_ends_turn: u32,
    /// Visible during its planting turn under the selected observation rules.
    pub public: bool,
}

/// One ghost slot of a Banner.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GhostView {
    pub slot: u8,
    /// Entry charge available.
    pub ready: bool,
    /// Cannot attack until the Banner's next own turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

/// A Banner's field.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FieldView {
    pub active: bool,
    pub radius: u8,
    pub ghosts: Vec<GhostView>,
}

/// Frightened state of a unit.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fright {
    #[default]
    None,
    /// Applies on the unit's next own turn.
    Pending,
    /// Applied to the current own turn.
    Active,
    /// Active now, and another instance is pending for the next own turn.
    ActiveAndPending,
}

/// Public unit state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UnitView {
    pub id: String,
    pub team: Team,
    pub kind: UnitKind,
    pub cell: Cell,
    pub health: u8,
    pub shield: u8,
    pub ap: u8,
    pub alive: bool,
    pub controller: Controller,
    pub fright: Fright,
    /// Knight free steps left this turn.
    pub free_steps: u8,
    /// Knight attacks used this own turn.
    #[serde(default)]
    pub attacks: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FieldView>,
}

/// Session lifecycle.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Active,
    Paused,
    Finished,
}

/// Final result.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Winner { team: Team },
    Draw,
}

/// Whether the local BBK service accepts Auto pilot turns.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutopilotAvailability {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl AutopilotAvailability {
    /// A healthy BBK service can always use at least its deterministic planner.
    #[must_use]
    pub fn ready() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }
}

/// A previously observed location, with no claim that the unit remains there.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RememberedContact {
    pub unit: String,
    pub team: Team,
    pub kind: UnitKind,
    pub cell: Cell,
    pub turn: u32,
}

/// A bomb seen during its planting turn. Its continued presence is uncertain.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RememberedBomb {
    pub cell: Cell,
    pub team: Team,
    pub turn: u32,
    pub fuse_ends_turn: u32,
}

/// Public environment and the selected unit's observation, when available.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BoardEnvironment {
    pub mode: GameMode,
    pub hour: u8,
    pub completed_turns: u32,
    pub sight_radius: u8,
    pub structures: Vec<Vec<Cell>>,
    pub control_zone: Vec<Cell>,
    pub visible_cells: Vec<Cell>,
    pub known_cells: Vec<Cell>,
    pub last_seen: Vec<RememberedContact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_seen_bombs: Vec<RememberedBomb>,
    /// Control points, indexed by team.
    pub scores: [u16; 2],
    pub observer: Option<String>,
    pub active_controller: Option<Controller>,
}

impl BoardEnvironment {
    #[must_use]
    pub fn is_structure(&self, cell: Cell) -> bool {
        self.structures
            .iter()
            .any(|structure| structure.contains(&cell))
    }

    #[must_use]
    pub fn clear_line(&self, from: Cell, to: Cell) -> bool {
        from.has_clear_line(to, |cell| self.is_structure(cell))
    }
}

/// A session board projected for a player or neutral observer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionView {
    pub v: u16,
    pub session: String,
    pub name: String,
    pub created_at: String,
    pub ruleset_version: u16,
    pub revision: u64,
    pub turn: u32,
    pub status: SessionStatus,
    pub perspective: Team,
    /// The board shows both rosters without either side's private observations.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public_view: bool,
    pub first_team: Team,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_unit: Option<String>,
    /// Locked unit orders, `[P1, P2]`.
    pub order: [Vec<String>; 2],
    /// Upcoming units after the active one.
    pub upcoming: Vec<String>,
    pub units: Vec<UnitView>,
    pub bombs: Vec<BombView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    pub controller_epoch: u64,
    #[serde(default)]
    pub autopilot: AutopilotAvailability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<BoardEnvironment>,
}

impl SessionView {
    #[must_use]
    pub fn unit(&self, id: &str) -> Option<&UnitView> {
        self.units.iter().find(|unit| unit.id == id)
    }

    #[must_use]
    pub fn active(&self) -> Option<&UnitView> {
        self.active_unit.as_deref().and_then(|id| self.unit(id))
    }

    /// The alive unit standing on `cell`.
    #[must_use]
    pub fn occupant(&self, cell: Cell) -> Option<&UnitView> {
        self.units
            .iter()
            .find(|unit| unit.alive && unit.cell == cell)
    }

    /// Advance a replay frame by one recorded event (timeline only).
    ///
    /// This applies recorded outcomes to the board the viewer already saw; it computes no
    /// randomness and no rules. Bombs appear only when their planting was public, which it
    /// always is during the planting turn.
    pub fn apply_recorded(&mut self, kind: &EventKind) {
        match kind {
            EventKind::TurnStarted {
                unit: id,
                ap,
                frightened,
            } => {
                self.active_unit = Some(id.clone());
                let restores_ghosts = Ruleset::for_version(self.ruleset_version)
                    .is_some_and(|rules| rules.acquires_ghosts);
                if let Some(unit) = unit_mut(&mut self.units, id) {
                    unit.ap = *ap;
                    if *frightened {
                        unit.fright = Fright::Active;
                    }
                    if let Some(field) = unit.field.as_mut().filter(|_| restores_ghosts) {
                        for ghost in &mut field.ghosts {
                            ghost.ready = true;
                            ghost.pending = false;
                        }
                    }
                }
            }
            EventKind::Action {
                unit: id, ap_left, ..
            } => {
                if let Some(unit) = unit_mut(&mut self.units, id) {
                    unit.ap = *ap_left;
                }
            }
            EventKind::Moved { unit: id, to, .. } => {
                if let Some(unit) = unit_mut(&mut self.units, id) {
                    unit.cell = *to;
                }
            }
            EventKind::BombPlanted {
                unit: id,
                bomb,
                cell,
            } => {
                let team = self.unit(id).map(|unit| unit.team);
                if let Some(team) = team {
                    if !self.bombs.iter().any(|known| &known.id == bomb) {
                        self.bombs.push(BombView {
                            id: bomb.clone(),
                            team,
                            cell: *cell,
                            fuse_ends_turn: self.turn,
                            public: true,
                        });
                    }
                }
            }
            EventKind::Explosion {
                bomb: Some(bomb), ..
            } => {
                self.bombs.retain(|known| &known.id != bomb);
            }
            EventKind::Damage {
                target,
                health,
                shield,
                ..
            } => {
                if let Some(unit) = unit_mut(&mut self.units, target) {
                    unit.health = *health;
                    unit.shield = *shield;
                }
            }
            EventKind::UnitDefeated { unit: id } => {
                if let Some(unit) = unit_mut(&mut self.units, id) {
                    unit.alive = false;
                    if let Some(field) = unit.field.as_mut() {
                        field.active = false;
                    }
                }
            }
            EventKind::FieldChanged { unit: id, active } => {
                if let Some(field) =
                    unit_mut(&mut self.units, id).and_then(|unit| unit.field.as_mut())
                {
                    field.active = *active;
                }
            }
            EventKind::GhostAttack {
                banner,
                ghost,
                trigger: GhostTrigger::Entry,
                ..
            } => {
                if let Some(slot) = unit_mut(&mut self.units, banner)
                    .and_then(|unit| unit.field.as_mut())
                    .and_then(|field| field.ghosts.iter_mut().find(|slot| slot.slot == *ghost))
                {
                    slot.ready = false;
                }
            }
            EventKind::GhostAcquired { banner, ghost, .. } => {
                if let Some(field) = unit_mut(&mut self.units, banner)
                    .and_then(|unit| unit.field.as_mut())
                    .filter(|field| !field.ghosts.iter().any(|slot| slot.slot == *ghost))
                {
                    field.ghosts.push(GhostView {
                        slot: *ghost,
                        ready: false,
                        pending: true,
                    });
                }
            }
            EventKind::FrightenRoll {
                target,
                success: true,
                ..
            } => {
                if let Some(unit) = unit_mut(&mut self.units, target) {
                    unit.fright = match unit.fright {
                        Fright::Active | Fright::ActiveAndPending => Fright::ActiveAndPending,
                        _ => Fright::Pending,
                    };
                }
            }
            EventKind::ShieldRecovered { unit: id, shield } => {
                if let Some(unit) = unit_mut(&mut self.units, id) {
                    unit.shield = *shield;
                }
            }
            EventKind::FrightExpired { unit: id } => {
                if let Some(unit) = unit_mut(&mut self.units, id) {
                    unit.fright = match unit.fright {
                        Fright::ActiveAndPending => Fright::Pending,
                        _ => Fright::None,
                    };
                }
            }
            EventKind::SuddenDeath { field_radius } => {
                for field in self.units.iter_mut().filter_map(|unit| unit.field.as_mut()) {
                    field.radius = *field_radius;
                }
            }
            EventKind::GameOver { outcome } => {
                self.outcome = Some(*outcome);
                self.status = SessionStatus::Finished;
                self.active_unit = None;
            }
            _ => {}
        }
    }

    /// Whether the active unit is controlled by Auto pilot right now.
    #[must_use]
    pub fn autopilot_turn(&self) -> bool {
        self.status == SessionStatus::Active
            && self.autopilot.available
            && self
                .environment
                .as_ref()
                .and_then(|environment| environment.active_controller)
                .or_else(|| self.active().map(|unit| unit.controller))
                .is_some_and(|controller| controller == Controller::Autopilot)
    }
}

fn unit_mut<'a>(units: &'a mut [UnitView], id: &str) -> Option<&'a mut UnitView> {
    units.iter_mut().find(|unit| unit.id == id)
}

/// Why an explosion happened.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExplosionCause {
    Entry,
    Fuse,
    Throw,
}

/// Why a ghost attacked.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GhostTrigger {
    Entry,
    TurnEnd,
}

/// One recorded event. Unit-observed games project permitted events before delivery.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EventKind {
    SessionCreated {
        first_team: Team,
        roll: u32,
    },
    TurnStarted {
        unit: String,
        ap: u8,
        frightened: bool,
    },
    Action {
        unit: String,
        action: ActionKind,
        ap_cost: u8,
        ap_left: u8,
        controller: Controller,
        source: DecisionSource,
    },
    Moved {
        unit: String,
        from: Cell,
        to: Cell,
        free_step: bool,
    },
    BombPlanted {
        unit: String,
        bomb: String,
        cell: Cell,
    },
    Explosion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bomb: Option<String>,
        cell: Cell,
        cause: ExplosionCause,
    },
    GhostAttack {
        banner: String,
        ghost: u8,
        target: String,
        trigger: GhostTrigger,
    },
    /// A surviving Banner gained a persistent ghost from a defeat inside its active field.
    GhostAcquired {
        banner: String,
        defeated: String,
        ghost: u8,
        count: usize,
    },
    Damage {
        target: String,
        shield_loss: u8,
        health_loss: u8,
        health: u8,
        shield: u8,
    },
    FrightenRoll {
        target: String,
        roll: u8,
        success: bool,
    },
    FieldChanged {
        unit: String,
        active: bool,
    },
    ShieldRecovered {
        unit: String,
        shield: u8,
    },
    FrightExpired {
        unit: String,
    },
    UnitDefeated {
        unit: String,
    },
    TurnEnded {
        unit: String,
    },
    GameOver {
        outcome: Outcome,
    },
    Paused,
    Resumed {
        controller_epoch: u64,
    },
    /// Sudden death: every Banner field shrinks to this radius.
    SuddenDeath {
        field_radius: u8,
    },
    ControllerChanged {
        unit: String,
        controller: Controller,
    },
}

/// An event with its order and causal parent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EventRecord {
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
    pub turn: u32,
    pub revision: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// Structured rejection codes. A rejected command spends no AP and draws no RNG.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionCode {
    StaleRevision,
    StaleController,
    AttackLimit,
    NotActiveUnit,
    NotYourController,
    Paused,
    GameOver,
    InsufficientAp,
    OutOfBoard,
    NotAdjacent,
    StructureBlocked,
    Occupied,
    OutOfRange,
    InvalidTarget,
    WrongUnitKind,
    Rooted,
    FieldAlreadyOn,
    FieldAlreadyOff,
    AutopilotUnavailable,
    UnknownSession,
    UnknownUnit,
}

impl RejectionCode {
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::StaleRevision => "The game moved on. Showing the latest board",
            Self::StaleController => "Controls changed. Showing the latest board",
            Self::AttackLimit => "This Knight has used its attacks for this turn",
            Self::NotActiveUnit => "It is another unit's turn",
            Self::NotYourController => "This unit is on Auto pilot",
            Self::Paused => "The game is paused",
            Self::GameOver => "The game is over",
            Self::InsufficientAp => "Not enough AP",
            Self::OutOfBoard => "That cell is off the board",
            Self::NotAdjacent => "Move one cell at a time, up, down, left or right",
            Self::StructureBlocked => "That cell has a structure",
            Self::Occupied => "A unit is standing there",
            Self::OutOfRange => "Out of range",
            Self::InvalidTarget => "Not a valid target",
            Self::WrongUnitKind => "This unit cannot do that",
            Self::Rooted => "The Banner's field roots it. Turn the field off to move",
            Self::FieldAlreadyOn => "The field is already on",
            Self::FieldAlreadyOff => "The field is already off",
            Self::AutopilotUnavailable => "Auto pilot is unavailable. Units play manually",
            Self::UnknownSession => "Game not found",
            Self::UnknownUnit => "Unit not found",
        }
    }
}

/// A rejected command.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Rejection {
    pub code: RejectionCode,
    pub message: String,
}

impl From<RejectionCode> for Rejection {
    fn from(code: RejectionCode) -> Self {
        Self {
            code,
            message: code.message().to_owned(),
        }
    }
}

/// Result of a command batch or Auto pilot turn.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CommandReceipt {
    /// Commands applied from the batch.
    pub accepted: u16,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<Rejection>,
    /// The batch stopped early after a material reaction.
    #[serde(default)]
    pub interrupted: bool,
    /// The receipt replays an earlier request with the same request ID.
    #[serde(default)]
    pub replayed: bool,
    pub source: DecisionSource,
    pub events: Vec<EventRecord>,
    pub view: SessionView,
    /// Auto pilot selections in this turn, projected for the request's perspective.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub autopilot: Vec<AutopilotDecision>,
}

/// One shortlisted plan.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlanView {
    pub choice: String,
    pub commands: Vec<Command>,
    pub score: i64,
    pub summary: String,
}

/// The deterministic shortlist for the active unit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Candidates {
    pub decision: String,
    pub session: String,
    pub unit: String,
    pub revision: u64,
    pub plans: Vec<PlanView>,
}

/// Tactical posture of a candidate route.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Posture {
    /// Close on the best target, set up or deal damage, never end at expected lethal risk.
    Advance,
    /// Maximize the unit's own survival: leave threat ranges, fields and bomb cells.
    Retreat,
    /// Do nothing this turn.
    EndTurn,
}

impl Posture {
    pub const ALL: [Self; 3] = [Self::Advance, Self::Retreat, Self::EndTurn];

    /// The label shown and recorded (`ADVANCE`, `RETREAT`, `END_TURN`).
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Advance => "ADVANCE",
            Self::Retreat => "RETREAT",
            Self::EndTurn => "END_TURN",
        }
    }

    /// Route label prefix: `A1`.. for Advance, `R1`.. for Retreat.
    #[must_use]
    pub fn route_prefix(self) -> &'static str {
        match self {
            Self::Advance => "A",
            Self::Retreat => "R",
            Self::EndTurn => "",
        }
    }
}

/// Version of the stored [`AutopilotDecision`] numerical policy record.
pub const AUTOPILOT_RECORD_VERSION: u16 = 3;
/// Version of the GPT-2 decision records written by earlier builds.
pub const LEGACY_AUTOPILOT_RECORD_VERSION: u16 = 2;
/// Cap on the recorded view packet text, so storage and IPC stay small.
pub const MAX_AUTOPILOT_PACKET_BYTES: usize = 8 * 1024;
/// Cap on recorded shortlist plans.
pub const MAX_AUTOPILOT_PLANS: usize = 12;

/// Why Auto pilot used the top deterministic plan instead of a model choice.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReason {
    /// The shared worker was answering an Inbox turn.
    Busy,
    /// The model did not answer within its limit.
    Timeout,
    /// The answer was not one of the issued labels.
    Malformed,
    /// The worker did not negotiate constrained choice.
    NotNegotiated,
    /// No ready model was attached.
    Unavailable,
    /// The shortlist had a single plan, so there was nothing to choose.
    SinglePlan,
    /// Any other worker or prompt failure.
    Error,
    /// No weights have been installed for BBK.
    MissingPolicy,
    /// The policy file was unreadable or failed validation.
    InvalidPolicy,
    /// The installed policy does not support this ruleset or feature schema.
    IncompatiblePolicy,
}

impl FallbackReason {
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Busy => "worker busy",
            Self::Timeout => "timed out",
            Self::Malformed => "malformed answer",
            Self::NotNegotiated => "choice not negotiated",
            Self::Unavailable => "model unavailable",
            Self::SinglePlan => "single plan",
            Self::Error => "error",
            Self::MissingPolicy => "policy weights unavailable",
            Self::InvalidPolicy => "policy weights invalid",
            Self::IncompatiblePolicy => "policy version incompatible",
        }
    }
}

impl fmt::Display for FallbackReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.text())
    }
}

impl std::error::Error for FallbackReason {}

/// Which part of Auto pilot decision-making a stage describes.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    /// Call 1: ADVANCE, RETREAT or END_TURN.
    Posture,
    /// Call 2: one of the posture's routes, or END_TURN.
    Route,
}

/// One option a stage offered, with the planner's and the model's view of it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StageOption {
    /// `ADVANCE`, `RETREAT`, `END_TURN`, or a route `A1`.. / `R1`..
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// The deterministic planner's score, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planner_score: Option<i64>,
    /// Raw numerical policy score × 1000, or the first-token logit in a legacy record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logit_milli: Option<i32>,
    /// Softmax over this stage's options, in thousandths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probability_permille: Option<u16>,
}

/// One model call: what it received, thought and wrote.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DecisionStage {
    pub stage: StageKind,
    /// Received: the prompt exactly as sent, capped at [`MAX_AUTOPILOT_PACKET_BYTES`].
    /// `None` when no request was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Thought: every option with its planner and model scores.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<StageOption>,
    /// The option that was used (a model pick, or the planner's on fallback).
    pub choice: String,
    pub source: DecisionSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FallbackReason>,
    /// Wrote: the worker's answer exactly as returned (the option label).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_label: Option<String>,
    /// Wrote: the validated record, e.g. `{"v":2,"decision":"D7_0","stage":"route","choice":"A2"}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
    /// Prompt tokens as the worker's tokenizer counted them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u16>,
    /// The model's context limit (positions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_limit: Option<u16>,
    /// Why fewer options than usual exist (told to the model too).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Evidence estimated from a single legal candidate in the acting unit's view.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RouteProjection {
    pub choice: String,
    pub ap_cost: u8,
    pub enemy_damage: u16,
    pub ally_damage: u16,
    pub incoming_threat: u16,
    pub allied_ghosts: u8,
    pub enemy_ghosts: u8,
    /// Shortest decimal representation that round-trips to the original FP32 score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_score: Option<String>,
    /// Exact normalized FP32 inputs in feature-schema order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

/// Provenance for one local policy or fallback selection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PolicyDecision {
    pub model_version: Option<u16>,
    pub checksum: Option<String>,
    pub feature_schema: u16,
    pub ruleset: u16,
    pub planner_version: u16,
    pub latency_ms: u32,
    pub fallback: Option<FallbackReason>,
    pub routes: Vec<RouteProjection>,
    /// The actual acting-side observation captured for this decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<Box<SessionView>>,
}

/// One Auto pilot selection and its posture and route rankings. The acting side
/// can review the decision. Opponents receive its public identity and source.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutopilotDecision {
    pub v: u16,
    /// `D<revision>_<epoch>`, the ID both model calls were bound to.
    pub decision: String,
    pub turn: u32,
    /// Revision the decision was taken at; the route's actions follow it.
    pub revision: u64,
    pub unit: String,
    pub team: Team,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture: Option<Posture>,
    /// Posture stage, then the route stage when a posture other than END_TURN won.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<DecisionStage>,
    /// The posture's routes (`A1`.. or `R1`..) with their steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<PlanView>,
    /// The route that ran, or `END_TURN`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    /// `autopilot` when both stages were the model's picks, else `fallback`.
    pub source: DecisionSource,
    /// Steps of the chosen route that ran; the rest were cut short.
    #[serde(default)]
    pub ran: u16,
    /// The route stopped early (interruption, rejection or the unit's turn ended).
    #[serde(default)]
    pub cut_short: bool,
    /// The viewer is the other side: everything else is withheld.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The model's short written reason for the route (plain text, one sentence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_text: Option<String>,
    /// Why no reason was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_missing: Option<FallbackReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_ms: Option<u32>,
    /// Tokens the reason may add after the route prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_max_tokens: Option<u16>,
    /// Numerical policy provenance. Legacy GPT-2 records omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<PolicyDecision>,
}

impl AutopilotDecision {
    /// The record as `viewer` may see it.
    #[must_use]
    pub fn project(&self, viewer: Team) -> Self {
        if self.team == viewer && !self.hidden {
            return self.clone();
        }
        Self {
            v: self.v,
            decision: self.decision.clone(),
            turn: self.turn,
            revision: self.revision,
            unit: self.unit.clone(),
            team: self.team,
            posture: None,
            stages: Vec::new(),
            plans: Vec::new(),
            choice: None,
            source: self.source,
            ran: 0,
            cut_short: false,
            hidden: true,
            reason_text: None,
            reason_missing: None,
            reason_ms: None,
            reason_max_tokens: None,
            policy: None,
        }
    }

    /// The chosen route, when visible (none for END_TURN).
    #[must_use]
    pub fn chosen(&self) -> Option<&PlanView> {
        let choice = self.choice.as_deref()?;
        self.plans.iter().find(|plan| plan.choice == choice)
    }

    /// One stage, when it ran and is visible.
    #[must_use]
    pub fn stage(&self, kind: StageKind) -> Option<&DecisionStage> {
        self.stages.iter().find(|stage| stage.stage == kind)
    }
}

/// Cap a packet at [`MAX_AUTOPILOT_PACKET_BYTES`] on a character boundary.
#[must_use]
pub fn cap_packet(mut text: String) -> String {
    if text.len() > MAX_AUTOPILOT_PACKET_BYTES {
        let mut end = MAX_AUTOPILOT_PACKET_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// One session row in Data → BBK.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionSummary {
    pub session: String,
    pub name: String,
    pub created_at: String,
    pub status: SessionStatus,
    pub turns: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// Units that started on Auto pilot.
    pub autopilot_units: u8,
}

/// A page of sessions.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionsPage {
    pub sessions: Vec<SessionSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// One recorded unit turn: the board at its end, and the events inside it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TurnRecord {
    pub turn: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub controller: Controller,
    pub source: DecisionSource,
    pub end: SessionView,
    pub events: Vec<EventRecord>,
    /// Recorded Auto pilot selections, projected for the page's perspective. Empty for
    /// manual turns and for sessions recorded before decision records existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub autopilot: Vec<AutopilotDecision>,
}

/// A page of recorded turns. Turn 0 is the deployed board before the first turn.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HistoryPage {
    pub session: String,
    pub perspective: Team,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public_view: bool,
    pub live_revision: u64,
    pub turns: Vec<TurnRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after_turn: Option<u32>,
}

/// Why a traced path cannot grow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TraceStop {
    /// The next step would cost more AP than the unit has.
    Budget,
    /// A unit stands on the cell.
    Blocked,
    /// A public structure blocks the cell.
    StructureBlocked,
    /// The cell is not one orthogonal step from the path's end.
    NotAdjacent,
    OutOfBoard,
    /// A Banner with an active field cannot move.
    Rooted,
}

impl TraceStop {
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::Budget => "Out of AP",
            Self::Blocked => "Blocked by a unit",
            Self::StructureBlocked => "Blocked by a structure",
            Self::NotAdjacent => "Trace one cell at a time",
            Self::OutOfBoard => "Off the board",
            Self::Rooted => "Field is on: the Banner cannot move",
        }
    }
}

/// A movement path traced cell by cell, priced live against the unit's AP.
///
/// Pricing follows the engine: the Knight's free steps come first, then each step costs
/// `move_cost`. The trace never passes through a unit and stops at the AP budget. It only
/// reads the projected view, so hidden bombs never change it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Trace {
    pub unit: String,
    pub origin: Cell,
    pub cells: Vec<Cell>,
    pub ap_cost: u8,
    pub free_steps_used: u8,
    pub budget: u8,
    free_steps: u8,
    move_cost: u8,
    board_size: u8,
    pub stop: Option<TraceStop>,
}

impl Trace {
    /// Start a trace on the active unit. `None` when `unit` is not the active alive unit.
    #[must_use]
    pub fn start(view: &SessionView, unit: &str, rules: &Ruleset) -> Option<Self> {
        let active = view
            .active()
            .filter(|active| active.id == unit && active.alive)?;
        let rooted = active.field.as_ref().is_some_and(|field| field.active);
        Some(Self {
            unit: active.id.clone(),
            origin: active.cell,
            cells: Vec::new(),
            ap_cost: 0,
            free_steps_used: 0,
            budget: active.ap,
            free_steps: active.free_steps,
            move_cost: rules.move_cost,
            board_size: rules.board_size,
            stop: rooted.then_some(TraceStop::Rooted),
        })
    }

    /// The path's last cell (the unit's cell when empty).
    #[must_use]
    pub fn end(&self) -> Cell {
        self.cells.last().copied().unwrap_or(self.origin)
    }

    /// AP left after the traced path.
    #[must_use]
    pub fn ap_left(&self) -> u8 {
        self.budget.saturating_sub(self.ap_cost)
    }

    fn step_cost(&self, index: usize) -> (u8, bool) {
        if index < usize::from(self.free_steps) {
            (0, true)
        } else {
            (self.move_cost, false)
        }
    }

    fn reprice(&mut self) {
        self.ap_cost = 0;
        self.free_steps_used = 0;
        for index in 0..self.cells.len() {
            let (cost, free) = self.step_cost(index);
            self.ap_cost += cost;
            self.free_steps_used += u8::from(free);
        }
    }

    /// Extend the path by one orthogonal step. Stepping back onto the previous cell
    /// shortens the path instead, so dragging back undoes.
    pub fn push(&mut self, view: &SessionView, cell: Cell) -> Result<(), TraceStop> {
        if self.stop == Some(TraceStop::Rooted) {
            return Err(TraceStop::Rooted);
        }
        if cell == self.end() {
            return Ok(());
        }
        let previous = if self.cells.len() >= 2 {
            Some(self.cells[self.cells.len() - 2])
        } else if self.cells.len() == 1 {
            Some(self.origin)
        } else {
            None
        };
        if previous == Some(cell) {
            self.cells.pop();
            self.reprice();
            self.stop = None;
            return Ok(());
        }
        let result = self.check(view, cell);
        if let Err(stop) = result {
            self.stop = Some(stop);
            return Err(stop);
        }
        self.cells.push(cell);
        self.reprice();
        self.stop = None;
        Ok(())
    }

    fn check(&self, view: &SessionView, cell: Cell) -> Result<(), TraceStop> {
        if !cell.in_board(self.board_size) {
            return Err(TraceStop::OutOfBoard);
        }
        if !self.end().is_adjacent(cell) {
            return Err(TraceStop::NotAdjacent);
        }
        if view
            .environment
            .as_ref()
            .is_some_and(|board| board.is_structure(cell))
        {
            return Err(TraceStop::StructureBlocked);
        }
        let mover_left = cell == self.origin;
        if !mover_left && view.occupant(cell).is_some() {
            return Err(TraceStop::Blocked);
        }
        let (cost, _) = self.step_cost(self.cells.len());
        if self.ap_cost + cost > self.budget {
            return Err(TraceStop::Budget);
        }
        Ok(())
    }

    /// Follow the pointer to `cell`, one orthogonal step at a time, stopping at the
    /// first step that cannot be taken. Returns the stop reason, if any.
    pub fn drag_to(&mut self, view: &SessionView, cell: Cell) -> Option<TraceStop> {
        let mut guard = 0;
        while self.end() != cell && guard < 64 {
            guard += 1;
            let next = self.end().step_toward(cell);
            if let Err(stop) = self.push(view, next) {
                return Some(stop);
            }
        }
        None
    }

    /// The MOVE commands this path sends once confirmed.
    #[must_use]
    pub fn commands(&self) -> Vec<Command> {
        self.cells.iter().map(|&to| Command::Move { to }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autopilot_decisions_hide_from_the_other_side_cap_packets_and_round_trip() {
        let stage = |kind: StageKind, choice: &str| DecisionStage {
            stage: kind,
            prompt: Some(cap_packet("é".repeat(MAX_AUTOPILOT_PACKET_BYTES))),
            options: vec![StageOption {
                label: choice.to_owned(),
                summary: String::new(),
                planner_score: Some(3),
                logit_milli: Some(2500),
                probability_permille: Some(1000),
            }],
            choice: choice.to_owned(),
            source: DecisionSource::Autopilot,
            reason: None,
            raw_label: Some("1".to_owned()),
            wrote: Some(r#"{"v":2,"decision":"D18_2","stage":"route","choice":"A1"}"#.to_owned()),
            latency_ms: Some(300),
            prompt_tokens: Some(240),
            token_limit: Some(1024),
            note: Some("only 1 distinct advance routes: few reachable cells".to_owned()),
        };
        let record = AutopilotDecision {
            v: AUTOPILOT_RECORD_VERSION,
            decision: "D18_2".to_owned(),
            turn: 5,
            revision: 18,
            unit: "P1-B1".to_owned(),
            team: Team::P1,
            posture: Some(Posture::Advance),
            stages: vec![
                stage(StageKind::Posture, "ADVANCE"),
                stage(StageKind::Route, "A1"),
            ],
            plans: vec![PlanView {
                choice: "A1".to_owned(),
                commands: vec![Command::EndTurn],
                score: 3,
                summary: "End turn".to_owned(),
            }],
            choice: Some("A1".to_owned()),
            source: DecisionSource::Autopilot,
            ran: 1,
            cut_short: false,
            hidden: false,
            reason_text: Some("It is the only safe cell.".to_owned()),
            reason_missing: None,
            reason_ms: Some(640),
            reason_max_tokens: Some(40),
            policy: None,
        };
        let prompt = record.stages[0].prompt.as_deref().unwrap();
        assert!(prompt.len() <= MAX_AUTOPILOT_PACKET_BYTES && prompt.chars().all(|c| c == 'é'));
        assert_eq!(record.project(Team::P1), record);
        assert_eq!(record.chosen().map(|plan| plan.score), Some(3));
        assert_eq!(
            record
                .stage(StageKind::Route)
                .map(|stage| stage.choice.as_str()),
            Some("A1")
        );
        let hidden = record.project(Team::P2);
        assert!(hidden.hidden && hidden.chosen().is_none() && hidden.stages.is_empty());
        let wire = serde_json::to_value(&hidden).unwrap();
        for field in [
            "posture",
            "stages",
            "plans",
            "choice",
            "reason_text",
            "reason_ms",
            "reason_max_tokens",
        ] {
            assert!(wire.get(field).is_none(), "{field} leaks: {wire}");
        }
        assert_eq!(hidden.project(Team::P1), hidden, "hidden stays hidden");
        let round: AutopilotDecision =
            serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(round, record);
        assert_eq!(
            serde_json::to_value(FallbackReason::NotNegotiated).unwrap(),
            "not_negotiated"
        );
        assert_eq!(serde_json::to_value(Posture::EndTurn).unwrap(), "END_TURN");
        assert_eq!(serde_json::to_value(StageKind::Route).unwrap(), "route");
    }

    fn unit(id: &str, team: Team, kind: UnitKind, cell: Cell, ap: u8) -> UnitView {
        UnitView {
            id: id.to_owned(),
            team,
            kind,
            cell,
            health: 5,
            shield: 0,
            ap,
            alive: true,
            controller: Controller::Manual,
            fright: Fright::None,
            free_steps: if kind == UnitKind::Knight { 1 } else { 0 },
            attacks: 0,
            field: (kind == UnitKind::Banner).then(|| FieldView {
                active: false,
                radius: 3,
                ghosts: Vec::new(),
            }),
        }
    }

    fn view(units: Vec<UnitView>) -> SessionView {
        SessionView {
            v: 1,
            session: "S1".into(),
            name: "Game".into(),
            created_at: String::new(),
            ruleset_version: 1,
            revision: 1,
            turn: 1,
            status: SessionStatus::Active,
            perspective: Team::P1,
            public_view: false,
            first_team: Team::P1,
            active_unit: Some(units[0].id.clone()),
            order: [Vec::new(), Vec::new()],
            upcoming: Vec::new(),
            units,
            bombs: Vec::new(),
            outcome: None,
            controller_epoch: 1,
            autopilot: AutopilotAvailability::default(),
            environment: None,
        }
    }

    #[test]
    fn knight_trace_prices_the_free_step_and_stops_at_the_budget() {
        let board = view(vec![unit(
            "P1-K1",
            Team::P1,
            UnitKind::Knight,
            Cell::new(5, 5),
            5,
        )]);
        let mut trace = Trace::start(&board, "P1-K1", Ruleset::current()).unwrap();
        assert_eq!(
            trace.drag_to(&board, Cell::new(5, 12)),
            Some(TraceStop::Budget)
        );
        // One free step plus five paid steps.
        assert_eq!(trace.cells.len(), 6);
        assert_eq!(
            (trace.ap_cost, trace.free_steps_used, trace.ap_left()),
            (5, 1, 0)
        );
        assert_eq!(trace.commands().len(), 6);
    }

    #[test]
    fn trace_refuses_occupied_cells_and_drag_back_shortens() {
        let board = view(vec![
            unit("P1-B1", Team::P1, UnitKind::Bomber, Cell::new(5, 5), 5),
            unit("P2-K1", Team::P2, UnitKind::Knight, Cell::new(7, 5), 5),
        ]);
        let mut trace = Trace::start(&board, "P1-B1", Ruleset::current()).unwrap();
        assert_eq!(
            trace.drag_to(&board, Cell::new(8, 5)),
            Some(TraceStop::Blocked)
        );
        assert_eq!(trace.cells, vec![Cell::new(6, 5)]);
        assert_eq!(trace.ap_cost, 1);
        trace.push(&board, Cell::new(5, 5)).unwrap();
        assert!(trace.cells.is_empty());
        assert_eq!(trace.ap_cost, 0);
        assert_eq!(
            trace.push(&board, Cell::new(7, 7)),
            Err(TraceStop::NotAdjacent)
        );
    }

    #[test]
    fn rooted_banner_cannot_trace_and_non_active_units_cannot_start() {
        let mut banner = unit("P1-F1", Team::P1, UnitKind::Banner, Cell::new(0, 0), 5);
        banner.field.as_mut().unwrap().active = true;
        let board = view(vec![
            banner,
            unit("P2-K1", Team::P2, UnitKind::Knight, Cell::new(9, 9), 5),
        ]);
        let mut trace = Trace::start(&board, "P1-F1", Ruleset::current()).unwrap();
        assert_eq!(trace.push(&board, Cell::new(1, 0)), Err(TraceStop::Rooted));
        assert!(Trace::start(&board, "P2-K1", Ruleset::current()).is_none());
    }

    #[test]
    fn command_wire_format_matches_the_protocol() {
        let move_json = serde_json::to_value(Command::Move {
            to: Cell::new(6, 7),
        })
        .unwrap();
        assert_eq!(move_json, serde_json::json!({"type": "MOVE", "to": [6, 7]}));
        let end: Command = serde_json::from_value(serde_json::json!({"type": "END_TURN"})).unwrap();
        assert_eq!(end, Command::EndTurn);
        assert!(!ActionKind::EndTurn.spends_ap());
        assert!(ActionKind::FieldOff.spends_ap());
    }

    #[test]
    fn replay_frames_apply_recorded_outcomes_without_rules_or_randomness() {
        let mut frame = view(vec![
            unit("P1-K1", Team::P1, UnitKind::Knight, Cell::new(5, 5), 5),
            unit("P2-B1", Team::P2, UnitKind::Bomber, Cell::new(5, 7), 5),
        ]);
        frame.apply_recorded(&EventKind::Moved {
            unit: "P1-K1".into(),
            from: Cell::new(5, 5),
            to: Cell::new(5, 6),
            free_step: true,
        });
        frame.apply_recorded(&EventKind::Damage {
            target: "P2-B1".into(),
            shield_loss: 0,
            health_loss: 5,
            health: 0,
            shield: 0,
        });
        frame.apply_recorded(&EventKind::UnitDefeated {
            unit: "P2-B1".into(),
        });
        frame.apply_recorded(&EventKind::GameOver {
            outcome: Outcome::Winner { team: Team::P1 },
        });
        assert_eq!(frame.unit("P1-K1").unwrap().cell, Cell::new(5, 6));
        assert!(!frame.unit("P2-B1").unwrap().alive);
        assert_eq!(frame.status, SessionStatus::Finished);
        assert!(frame.active_unit.is_none());
    }

    #[test]
    fn only_ready_apps_are_listed() {
        let entry = |phase| AppEntry {
            id: BBK_APP_ID.into(),
            title: BBK_TITLE.into(),
            subtitle: BBK_SUBTITLE.into(),
            phase,
            detail: None,
            resume_session: None,
            capabilities: Vec::new(),
        };
        let status = AppsStatus {
            apps: vec![entry(AppPhase::Starting), entry(AppPhase::Unavailable)],
        };
        assert_eq!(status.listed().count(), 0);
        let status = AppsStatus {
            apps: vec![entry(AppPhase::Ready)],
        };
        assert_eq!(status.listed().count(), 1);
    }

    #[test]
    fn requests_validate_shape() {
        let mut create = SessionCreateRequest {
            request_id: "R1".into(),
            name: None,
            p1: vec![RosterEntry::new(UnitKind::Knight, false)],
            p2: vec![RosterEntry::new(UnitKind::Knight, true); 3],
            simulation: None,
        };
        assert!(create.validate(Ruleset::current()).is_ok());
        create.simulation = Some(SimulationConfig {
            mode: GameMode::Discovery,
            initial_hour: 12,
        });
        assert_eq!(
            create.validate(&RULESET_V4),
            Err(RequestError::InvalidGameMode)
        );
        create.simulation = None;
        create.p2.push(RosterEntry::new(UnitKind::Bomber, false));
        assert_eq!(
            create.validate(Ruleset::current()),
            Err(RequestError::InvalidRoster)
        );
        let command = CommandRequest {
            v: 1,
            session: "S1".into(),
            perspective: Team::P1,
            unit: "P1-K1".into(),
            expected_revision: 1,
            request_id: "R2".into(),
            controller_epoch: 1,
            commands: Vec::new(),
        };
        assert_eq!(command.validate(), Err(RequestError::InvalidBatch));
    }
}
