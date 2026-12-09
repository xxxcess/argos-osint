//! A deterministic teacher and fallback for the simulation ruleset.
//!
//! The planner only accepts an observation. Public geometry guides exploration,
//! while only visible cells and units may enter a primitive action's parameters.

use std::cmp::Reverse;
use std::collections::VecDeque;

use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::UnitView;
use fleetworks_contracts::bbk::MAX_AUTOPILOT_PLANS;
use serde::Serialize;

use super::perspective::UnitObservation;

/// The candidate order, descriptors, and scoring contract recorded by the simulator.
pub const VERSION: u16 = 2;

/// Bounds repeated free actions even if the ruleset budget changes.
pub const MAX_ACTIONS_PER_TURN: usize = 12;

/// One primitive decision, its heuristic value, and what made it eligible.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct PrimitiveCandidate {
    pub command: Command,
    pub posture: Posture,
    pub score: i64,
    pub reason: &'static str,
}

impl PrimitiveCandidate {
    fn new(command: Command, posture: Posture, score: i64, reason: &'static str) -> Self {
        Self {
            command,
            posture,
            score,
            reason,
        }
    }
}

/// Check whether a command's target belongs to the actor's present observation.
#[must_use]
pub fn observes_target(observation: &UnitObservation, command: &Command) -> bool {
    match command {
        Command::Attack { target } => observation
            .units
            .iter()
            .any(|unit| unit.alive && unit.team != observation.unit.team && &unit.id == target),
        Command::Move { to }
        | Command::PlantBomb { cell: to }
        | Command::ThrowBomb { cell: to } => observation.board.visible_cells.contains(to),
        Command::FieldOn | Command::FieldOff | Command::EndTurn => true,
    }
}

/// Highest priority first, with End Turn always present. Ties keep the stable
/// generation order. Only a caller holding the authoritative state can execute.
#[must_use]
pub fn candidates(observation: &UnitObservation) -> Vec<PrimitiveCandidate> {
    let mut options = vec![PrimitiveCandidate::new(
        Command::EndTurn,
        Posture::EndTurn,
        0,
        "No higher-priority action is needed",
    )];
    let Some(rules) = Ruleset::for_version(observation.ruleset) else {
        return options;
    };
    let unit = &observation.unit;
    if !unit.cell.in_board(rules.board_size) || !unit.alive {
        return options;
    }
    let grid = Grid::new(observation, rules.board_size);
    let enemies: Vec<_> = observation
        .units
        .iter()
        .filter(|other| other.alive && other.team != unit.team)
        .collect();
    let field_active = unit.field.as_ref().is_some_and(|field| field.active);
    let holding = observation.board.mode == GameMode::Control
        && observation.board.control_zone.contains(&unit.cell);

    match unit.kind {
        UnitKind::Knight => knight_options(&mut options, unit, rules, &enemies),
        UnitKind::Bomber => bomber_options(&mut options, observation, &grid, rules, &enemies),
        UnitKind::Banner => banner_options(&mut options, unit, rules, &enemies, holding),
    }

    let move_cost = if unit.kind == UnitKind::Knight && unit.free_steps > 0 {
        0
    } else {
        rules.move_cost
    };
    if unit.ap >= move_cost && !field_active {
        movement_options(&mut options, observation, &grid, &enemies, holding);
    }

    options.sort_by_key(|option| Reverse(option.score));
    if options.len() > MAX_AUTOPILOT_PLANS {
        let end = options
            .iter()
            .position(|option| option.command == Command::EndTurn)
            .expect("End Turn is always a candidate");
        if end >= MAX_AUTOPILOT_PLANS {
            let end = options.remove(end);
            options.truncate(MAX_AUTOPILOT_PLANS - 1);
            options.push(end);
        } else {
            options.truncate(MAX_AUTOPILOT_PLANS);
        }
    }
    options
}

fn knight_options(
    options: &mut Vec<PrimitiveCandidate>,
    unit: &UnitView,
    rules: &Ruleset,
    enemies: &[&UnitView],
) {
    if unit.ap < rules.knight_attack_cost || unit.attacks >= rules.knight_max_attacks {
        return;
    }
    for target in enemies {
        if unit.cell.distance(target.cell) <= rules.knight_attack_range {
            let lethal = target.health.saturating_add(target.shield) <= rules.knight_attack_damage;
            options.push(PrimitiveCandidate::new(
                Command::Attack {
                    target: target.id.clone(),
                },
                Posture::Advance,
                if lethal { 150 } else { 100 },
                "An observed opponent is within attack range",
            ));
        }
    }
}

fn bomber_options(
    options: &mut Vec<PrimitiveCandidate>,
    observation: &UnitObservation,
    grid: &Grid,
    rules: &Ruleset,
    enemies: &[&UnitView],
) {
    let unit = &observation.unit;
    if unit.ap >= rules.bomber_throw_cost {
        for target in enemies {
            if unit.cell.distance(target.cell) > rules.bomber_throw_range {
                continue;
            }
            let allied_nearby = observation.units.iter().any(|ally| {
                ally.alive
                    && ally.team == unit.team
                    && ally.cell.distance(target.cell) <= rules.bomb_splash_radius
            });
            options.push(PrimitiveCandidate::new(
                Command::ThrowBomb { cell: target.cell },
                Posture::Advance,
                if allied_nearby { -6 } else { 110 },
                "An observed opponent is within throw range",
            ));
        }
    }
    if unit.ap < rules.bomber_plant_cost || enemies.is_empty() {
        return;
    }
    // Compare observed approach cells. Avoid known bombs and visible ally splash.
    for &cell in &observation.board.visible_cells {
        if !grid.passable(cell)
            || cell == unit.cell
            || unit.cell.distance(cell) > rules.bomber_range
            || observation.bombs.iter().any(|bomb| bomb.cell == cell)
            || observation.units.iter().any(|ally| {
                ally.alive
                    && ally.team == unit.team
                    && ally.cell.distance(cell) <= rules.bomb_splash_radius
            })
            || !enemies
                .iter()
                .any(|enemy| enemy.cell.distance(cell) <= rules.bomb_splash_radius)
        {
            continue;
        }
        options.push(PrimitiveCandidate::new(
            Command::PlantBomb { cell },
            Posture::Advance,
            26,
            "An observed approach cell is within planting range",
        ));
    }
}

fn banner_options(
    options: &mut Vec<PrimitiveCandidate>,
    unit: &UnitView,
    rules: &Ruleset,
    enemies: &[&UnitView],
    holding: bool,
) {
    let Some(field) = &unit.field else {
        return;
    };
    let contact = enemies
        .iter()
        .any(|enemy| unit.cell.distance(enemy.cell) <= field.radius);
    if field.active && unit.ap >= rules.field_off_cost {
        let relocating = !holding && !contact && unit.ap > rules.field_off_cost;
        options.push(PrimitiveCandidate::new(
            Command::FieldOff,
            Posture::Retreat,
            if relocating { 30 } else { -1 },
            "Release the field to reposition when needed",
        ));
    } else if !field.active && unit.ap >= rules.field_on_cost {
        let useful = field.ghosts.iter().any(|ghost| ghost.ready) && (contact || holding);
        options.push(PrimitiveCandidate::new(
            Command::FieldOn,
            Posture::Advance,
            if useful { 45 } else { -1 },
            "The field can cover observed contacts or hold the objective",
        ));
    }
}

fn movement_options(
    options: &mut Vec<PrimitiveCandidate>,
    observation: &UnitObservation,
    grid: &Grid,
    enemies: &[&UnitView],
    holding: bool,
) {
    let unit = &observation.unit;
    let (goals, reason) = movement_goals(observation, grid, enemies);
    let distance = grid.distances(&goals);
    for to in unit.cell.neighbors(grid.size) {
        if !grid.visible(to) || !grid.passable(to) {
            continue;
        }
        let old_distance = distance[grid.index(unit.cell)];
        let new_distance = distance[grid.index(to)];
        let approach = new_distance < old_distance;
        let leaving_objective = holding && !observation.board.control_zone.contains(&to);
        let known_hazard = observation.bombs.iter().any(|bomb| bomb.cell == to);
        let score = if known_hazard || leaving_objective {
            -15
        } else if approach {
            12
        } else {
            -1
        };
        options.push(PrimitiveCandidate::new(
            Command::Move { to },
            if score > 0 {
                Posture::Advance
            } else {
                Posture::Retreat
            },
            score,
            reason,
        ));
    }
}

fn movement_goals(
    observation: &UnitObservation,
    grid: &Grid,
    enemies: &[&UnitView],
) -> (Vec<Cell>, &'static str) {
    let unit = &observation.unit;
    if observation.board.mode == GameMode::Control {
        (
            observation.board.control_zone.clone(),
            "Move toward the control zone",
        )
    } else if observation.board.mode != GameMode::Discovery && !enemies.is_empty() {
        (
            enemies.iter().map(|enemy| enemy.cell).collect(),
            "Approach an observed opponent",
        )
    } else if let Some(frontier) = grid.frontier(unit.cell) {
        (frontier, "Reveal unexplored cells")
    } else {
        (
            observation
                .board
                .last_seen
                .iter()
                .filter(|contact| contact.team != unit.team && !grid.visible(contact.cell))
                .map(|contact| contact.cell)
                .collect(),
            "Check the vicinity of a last-seen opponent",
        )
    }
}

/// Passable distance to the observed movement goal, indexed by row then column.
/// Unreachable cells have value `u16::MAX`.
#[must_use]
pub fn route_distances(observation: &UnitObservation) -> Option<Vec<u16>> {
    let rules = Ruleset::for_version(observation.ruleset)?;
    let grid = Grid::new(observation, rules.board_size);
    let enemies: Vec<_> = observation
        .units
        .iter()
        .filter(|other| other.alive && other.team != observation.unit.team)
        .collect();
    let (goals, _) = movement_goals(observation, &grid, &enemies);
    Some(grid.distances(&goals))
}

struct Grid {
    size: u8,
    blockers: Vec<bool>,
    occupied: Vec<bool>,
    visible: Vec<bool>,
    known: Vec<bool>,
}

impl Grid {
    fn new(observation: &UnitObservation, size: u8) -> Self {
        let count = usize::from(size).pow(2);
        let mut grid = Self {
            size,
            blockers: vec![false; count],
            occupied: vec![false; count],
            visible: vec![false; count],
            known: vec![false; count],
        };
        for &cell in observation.board.structures.iter().flatten() {
            let index = grid.index(cell);
            grid.blockers[index] = true;
        }
        for other in &observation.units {
            if other.alive && other.id != observation.unit.id {
                let index = grid.index(other.cell);
                grid.occupied[index] = true;
            }
        }
        for &cell in &observation.board.visible_cells {
            let index = grid.index(cell);
            grid.visible[index] = true;
        }
        for &cell in &observation.board.known_cells {
            let index = grid.index(cell);
            grid.known[index] = true;
        }
        grid
    }

    fn index(&self, cell: Cell) -> usize {
        usize::from(cell.y) * usize::from(self.size) + usize::from(cell.x)
    }

    fn passable(&self, cell: Cell) -> bool {
        let index = self.index(cell);
        !self.blockers[index] && !self.occupied[index]
    }

    fn visible(&self, cell: Cell) -> bool {
        self.visible[self.index(cell)]
    }

    fn frontier(&self, start: Cell) -> Option<Vec<Cell>> {
        let reachable = self.distances(&[start]);
        let mut goals = Vec::new();
        for y in 0..self.size {
            for x in 0..self.size {
                let cell = Cell::new(x, y);
                let index = self.index(cell);
                if !self.known[index] && !self.visible[index] && reachable[index] != u16::MAX {
                    goals.push(cell);
                }
            }
        }
        (!goals.is_empty()).then_some(goals)
    }

    fn distances(&self, targets: &[Cell]) -> Vec<u16> {
        let mut distance = vec![u16::MAX; self.blockers.len()];
        let mut queue = VecDeque::new();
        for &cell in targets {
            let index = self.index(cell);
            if !self.blockers[index] && distance[index] == u16::MAX {
                distance[index] = 0;
                queue.push_back(cell);
            }
        }
        while let Some(cell) = queue.pop_front() {
            for neighbor in cell.neighbors(self.size) {
                let index = self.index(neighbor);
                if self.passable(neighbor) && distance[index] == u16::MAX {
                    distance[index] = distance[self.index(cell)] + 1;
                    queue.push_back(neighbor);
                }
            }
        }
        distance
    }
}
