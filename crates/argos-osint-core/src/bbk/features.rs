//! Input schema shared by training and inference. The encoder is private to the
//! candidate pipeline so it cannot accidentally receive authoritative hidden data.

use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::UnitKind;

use super::autopilot::RouteEvidence;
use super::planner::Plan;
use super::policy::INPUTS;
use super::rules::GameState;
use super::rules::Unit;

/// Increment when the order, meaning or scaling of any feature changes.
pub const FEATURE_SCHEMA_VERSION: u16 = 1;

const UNIT_FIELDS: usize = 24;
const UNIT_SLOTS: usize = 6;
const BOMB_FIELDS: usize = 5;
const BOMB_SLOTS: usize = 6;
const COMMAND_FIELDS: usize = 8;
const COMMAND_SLOTS: usize = 7;
const BOMBS_START: usize = UNIT_SLOTS * UNIT_FIELDS;
const COMMANDS_START: usize = BOMBS_START + BOMB_SLOTS * BOMB_FIELDS + 2;
const CONTEXT_START: usize = COMMANDS_START + COMMAND_SLOTS * COMMAND_FIELDS;

pub(super) fn encode(
    belief: &GameState,
    rules: &Ruleset,
    active: &Unit,
    plan: &Plan,
    posture: Posture,
    evidence: RouteEvidence,
) -> [f32; INPUTS] {
    let mut features = [0.0; INPUTS];
    let board = Board {
        max_axis: rules.board_size - 1,
        rotate: active.team.index() != 0,
    };
    let upcoming = belief.upcoming(UNIT_SLOTS);
    let ally_order = &belief.order[active.team.index()];
    let enemy_order = &belief.order[active.team.other().index()];
    let allies = ally_order
        .iter()
        .filter_map(|id| belief.unit(id))
        .filter(|unit| unit.alive && unit.id != active.id)
        .take(2);
    let enemies = enemy_order
        .iter()
        .filter_map(|id| belief.unit(id))
        .filter(|unit| unit.alive)
        .take(3);
    // Fixed layout: actor, two allied slots and three enemy slots in locked order.
    let units = std::iter::once((0, active))
        .chain((1..).zip(allies))
        .chain((3..).zip(enemies));
    let ghost_limit = maximum_ghosts(rules);
    for (slot, unit) in units {
        let (x, y) = board.absolute(unit.cell);
        let (dx, dy) = board.relative(unit.cell, active.cell);
        let ready = unit
            .ghosts
            .iter()
            .filter(|ghost| ghost.ready && !ghost.pending)
            .count();
        let pending = unit.ghosts.iter().filter(|ghost| ghost.pending).count();
        let order = &belief.order[unit.team.index()];
        let order_index = order
            .iter()
            .position(|id| id == &unit.id)
            .unwrap_or(order.len());
        let next_index = upcoming
            .iter()
            .position(|id| id == &unit.id)
            .map_or(0.0, |index| 1.0 - fraction(index, UNIT_SLOTS));
        let unit_features = [
            1.0,
            indicator(unit.kind == UnitKind::Knight),
            indicator(unit.kind == UnitKind::Bomber),
            indicator(unit.kind == UnitKind::Banner),
            x,
            y,
            dx,
            dy,
            fraction(usize::from(unit.health), usize::from(rules.start_health)),
            fraction(usize::from(unit.ap), usize::from(rules.turn_ap)),
            fraction(
                usize::from(unit.shield),
                usize::from(rules.knight_max_shield),
            ),
            indicator(unit.fright_active),
            indicator(unit.fright_pending),
            fraction(
                usize::from(unit.free_steps),
                usize::from(rules.knight_free_steps),
            ),
            fraction(
                usize::from(unit.attacks_this_turn),
                usize::from(rules.turn_ap),
            ),
            indicator(unit.field_active),
            if unit.kind == UnitKind::Banner {
                fraction(
                    usize::from(belief.field_radius(rules)),
                    usize::from(rules.field_radius),
                )
            } else {
                0.0
            },
            fraction(unit.ghosts.len(), ghost_limit),
            fraction(ready, ghost_limit),
            fraction(pending, ghost_limit),
            fraction(unit.ghosts.len() - ready - pending, ghost_limit),
            fraction(order_index, usize::from(rules.max_units)),
            next_index,
            board.distance(evidence.destination, unit.cell),
        ];
        features[slot * UNIT_FIELDS..(slot + 1) * UNIT_FIELDS].copy_from_slice(&unit_features);
    }

    let mut bombs: Vec<_> = belief.bombs.iter().collect();
    bombs.sort_by_key(|bomb| {
        let cell = board.orient(bomb.cell);
        (
            bomb.cell
                .distance(active.cell)
                .min(bomb.cell.distance(evidence.destination)),
            cell.x,
            cell.y,
            bomb.team != active.team,
            bomb.fuse_ends_turn,
        )
    });
    for (slot, bomb) in bombs.iter().take(BOMB_SLOTS).enumerate() {
        let (dx, dy) = board.relative(bomb.cell, active.cell);
        let values = [
            1.0,
            indicator(bomb.team == active.team),
            dx,
            dy,
            fraction(
                bomb.fuse_ends_turn.saturating_sub(belief.turn) as usize,
                usize::from(rules.bomb_fuse_turns),
            ),
        ];
        let start = BOMBS_START + slot * BOMB_FIELDS;
        features[start..start + BOMB_FIELDS].copy_from_slice(&values);
    }
    features[COMMANDS_START - 2] = fraction(bombs.len(), BOMB_SLOTS);
    let blast_exposure = bombs
        .iter()
        .filter(|bomb| bomb.cell.distance(evidence.destination) <= rules.bomb_splash_radius)
        .count();
    features[COMMANDS_START - 1] = fraction(blast_exposure, BOMB_SLOTS);

    for (index, command) in plan.commands.iter().take(COMMAND_SLOTS).enumerate() {
        let target = match command {
            Command::Move { to } => Some(*to),
            Command::Attack { target } => belief.unit(target).map(|unit| unit.cell),
            Command::PlantBomb { cell } | Command::ThrowBomb { cell } => Some(*cell),
            Command::FieldOn | Command::FieldOff | Command::EndTurn => None,
        };
        let (x, y) = target.map_or((0.0, 0.0), |cell| board.relative(cell, active.cell));
        let values = [
            1.0,
            indicator(matches!(command, Command::Move { .. })),
            indicator(matches!(command, Command::Attack { .. })),
            indicator(matches!(command, Command::PlantBomb { .. })),
            indicator(matches!(command, Command::ThrowBomb { .. })),
            match command {
                Command::FieldOn => 1.0,
                Command::FieldOff => -1.0,
                _ => 0.0,
            },
            x,
            y,
        ];
        let start = COMMANDS_START + index * COMMAND_FIELDS;
        features[start..start + COMMAND_FIELDS].copy_from_slice(&values);
    }

    let (x, y) = board.absolute(evidence.destination);
    let roster_limit = usize::from(rules.max_units);
    let max_health = roster_limit * usize::from(rules.start_health + rules.knight_max_shield);
    let ghost_award_limit = roster_limit * (2 * roster_limit - 1);
    let alive = |enemy: bool| {
        belief
            .units
            .iter()
            .filter(|unit| unit.alive && (unit.team != active.team) == enemy)
            .count()
    };
    let in_field = |enemy: bool| {
        belief
            .units
            .iter()
            .filter(|unit| {
                unit.alive
                    && unit.field_active
                    && (unit.team != active.team) == enemy
                    && unit.cell.distance(evidence.destination) <= belief.field_radius(rules)
            })
            .count()
    };
    let threat = planner_threat_limit(rules);
    let context = [
        x,
        y,
        board.distance(active.cell, evidence.destination),
        fraction(usize::from(evidence.ap_cost), usize::from(rules.turn_ap)),
        fraction(usize::from(evidence.enemy_damage), max_health),
        fraction(usize::from(evidence.ally_damage), max_health),
        fraction(usize::from(evidence.incoming_threat), threat),
        indicator(evidence.survives),
        fraction(usize::from(evidence.enemy_deaths), roster_limit),
        fraction(usize::from(evidence.ally_deaths), roster_limit),
        fraction(usize::from(evidence.allied_ghosts), ghost_award_limit),
        fraction(usize::from(evidence.enemy_ghosts), ghost_award_limit),
        fraction(
            usize::from(evidence.allied_ghosts) * usize::from(rules.ghost_damage),
            threat,
        ),
        fraction(
            usize::from(evidence.enemy_ghosts) * usize::from(rules.ghost_damage),
            threat,
        ),
        indicator(posture == Posture::Advance),
        indicator(posture == Posture::Retreat),
        indicator(posture == Posture::EndTurn),
        fraction(alive(false), roster_limit),
        fraction(alive(true), roster_limit),
        fraction(in_field(false), roster_limit),
        fraction(in_field(true), roster_limit),
        fraction(
            belief.turn as usize,
            rules.sudden_death_turn.max(60) as usize,
        ),
        indicator(rules.sudden_death_turn != 0 && belief.turn >= rules.sudden_death_turn),
        indicator(active.team == belief.first_team),
    ];
    features[CONTEXT_START..].copy_from_slice(&context);
    features
}

fn indicator(value: bool) -> f32 {
    f32::from(u8::from(value))
}

fn fraction(value: usize, maximum: usize) -> f32 {
    value.min(maximum) as f32 / maximum.max(1) as f32
}

fn maximum_ghosts(rules: &Ruleset) -> usize {
    usize::from(rules.ghosts_per_banner) + (2 * usize::from(rules.max_units) - 1)
}

fn planner_threat_limit(rules: &Ruleset) -> usize {
    let banner = maximum_ghosts(rules) * usize::from(rules.ghost_damage);
    let knight =
        usize::from(rules.knight_max_attacks.min(rules.turn_ap) * rules.knight_attack_damage);
    let maximum_unit_damage = banner.max(knight).max(usize::from(rules.throw_damage));
    usize::from(rules.max_units) * maximum_unit_damage
        + BOMB_SLOTS * usize::from(rules.bomb_center_damage)
}

struct Board {
    max_axis: u8,
    rotate: bool,
}

impl Board {
    fn orient(&self, cell: Cell) -> Cell {
        if self.rotate {
            Cell::new(self.max_axis - cell.x, self.max_axis - cell.y)
        } else {
            cell
        }
    }

    fn absolute(&self, cell: Cell) -> (f32, f32) {
        let cell = self.orient(cell);
        let axis = f32::from(self.max_axis);
        (f32::from(cell.x) / axis, f32::from(cell.y) / axis)
    }

    fn relative(&self, cell: Cell, origin: Cell) -> (f32, f32) {
        let cell = self.orient(cell);
        let origin = self.orient(origin);
        let axis = f32::from(self.max_axis);
        (
            f32::from(i16::from(cell.x) - i16::from(origin.x)) / axis,
            f32::from(i16::from(cell.y) - i16::from(origin.y)) / axis,
        )
    }

    fn distance(&self, from: Cell, to: Cell) -> f32 {
        f32::from(from.distance(to)) / (2.0 * f32::from(self.max_axis))
    }
}
