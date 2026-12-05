//! Deterministic plan shortlist for one unit's turn.
//!
//! The planner searches the unit's belief state (see [`super::perspective::belief_state`]) with a
//! bounded beam. Random effects count as expectations; the planner never draws or inspects RNG.
//! Scores are integers and ties break on the plan's canonical command text, so identical
//! observations always give identical shortlists.

use std::collections::BTreeSet;

use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::PlanView;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;

use super::rules::Actor;
use super::rules::GameState;

/// Version of the scoring weights below.
pub const SCORING_VERSION: u16 = 1;

const WIN: i64 = 100_000;
const DRAW: i64 = -1_000;
const UNIT_ALIVE: i64 = 1_000;
const HIT_POINT: i64 = 100;
const BOMB_EXPOSURE: i64 = 150;
const FIELD_EXPOSURE: i64 = 60;
const FRIGHT: i64 = 30;
const DISTANCE: i64 = 10;

/// One shortlisted plan: commands ending in END_TURN.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub commands: Vec<Command>,
    pub score: i64,
}

impl Plan {
    fn canonical(&self) -> String {
        self.commands
            .iter()
            .map(Command::canonical)
            .collect::<Vec<_>>()
            .join(";")
    }

    /// Short human-readable description.
    #[must_use]
    pub fn summary(&self) -> String {
        let actions: Vec<String> = self
            .commands
            .iter()
            .filter(|command| !matches!(command, Command::EndTurn))
            .map(|command| match command {
                Command::Move { to } => format!("move to {to}"),
                Command::Attack { target } => format!("attack {target}"),
                Command::PlantBomb { cell } => format!("plant at {cell}"),
                Command::ThrowBomb { cell } => format!("throw at {cell}"),
                Command::FieldOn => "field on".to_owned(),
                Command::FieldOff => "field off".to_owned(),
                Command::EndTurn => String::new(),
            })
            .collect();
        if actions.is_empty() {
            "End turn".to_owned()
        } else {
            let mut moves = 0;
            let mut compact = Vec::new();
            for action in actions {
                if action.starts_with("move") {
                    moves += 1;
                    if let Some(last) = compact
                        .last_mut()
                        .filter(|last: &&mut String| last.starts_with("move"))
                    {
                        *last = action;
                        continue;
                    }
                }
                compact.push(action);
            }
            let mut text = compact.join(", then ");
            if moves > 1 {
                text = format!("{text} ({moves} steps)");
            }
            let mut chars = text.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => text,
            }
        }
    }

    /// Wire form with a choice ID (`C1`..).
    #[must_use]
    pub fn to_view(&self, index: usize) -> PlanView {
        PlanView {
            choice: format!("C{}", index + 1),
            commands: self.commands.clone(),
            score: self.score,
            summary: self.summary(),
        }
    }
}

#[derive(Clone)]
struct Node {
    state: GameState,
    commands: Vec<Command>,
    frights: u32,
}

/// Legal non-END_TURN commands the planner considers for the active unit.
fn candidate_commands(state: &GameState, rules: &Ruleset) -> Vec<Command> {
    let Some(unit) = state.active() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let board = rules.board_size;
    for cell in unit.cell.neighbors(board) {
        if state.occupant(cell).is_none() {
            out.push(Command::Move { to: cell });
        }
    }
    match unit.kind {
        UnitKind::Knight if unit.attacks_this_turn < rules.knight_max_attacks => {
            for enemy in state
                .units
                .iter()
                .filter(|other| other.alive && other.team != unit.team)
            {
                if unit.cell.distance(enemy.cell) <= rules.knight_attack_range {
                    out.push(Command::Attack {
                        target: enemy.id.clone(),
                    });
                }
            }
        }
        UnitKind::Knight => {}
        UnitKind::Bomber => {
            let range = rules.bomber_range;
            for enemy in state
                .units
                .iter()
                .filter(|other| other.alive && other.team != unit.team)
            {
                if unit.cell.distance(enemy.cell) <= rules.bomber_throw_range {
                    out.push(Command::ThrowBomb { cell: enemy.cell });
                }
            }
            // Plant on cells next to enemies' likely approach: every empty cell in range.
            for dx in -i16::from(range)..=i16::from(range) {
                for dy in -i16::from(range)..=i16::from(range) {
                    if dx.abs() + dy.abs() > i16::from(range) || (dx == 0 && dy == 0) {
                        continue;
                    }
                    let x = i16::from(unit.cell.x) + dx;
                    let y = i16::from(unit.cell.y) + dy;
                    let (Ok(x), Ok(y)) = (u8::try_from(x), u8::try_from(y)) else {
                        continue;
                    };
                    let cell = Cell::new(x, y);
                    if cell.in_board(board) && state.occupant(cell).is_none() {
                        out.push(Command::PlantBomb { cell });
                    }
                }
            }
        }
        UnitKind::Banner => {
            out.push(if unit.field_active {
                Command::FieldOff
            } else {
                Command::FieldOn
            });
        }
    }
    out
}

fn step(node: &Node, rules: &Ruleset, unit: &str, command: &Command) -> Option<Node> {
    let actor = Actor {
        unit,
        expected_revision: node.state.revision,
        controller_epoch: node.state.controller_epoch,
        source: DecisionSource::Autopilot,
    };
    let result = node.state.simulate(rules, &actor, command).ok()?;
    let mut commands = node.commands.clone();
    commands.push(command.clone());
    Some(Node {
        state: result.state,
        commands,
        frights: node.frights + result.expected_frights,
    })
}

/// Score a state for `team`. Higher is better.
#[must_use]
pub fn evaluate(state: &GameState, team: Team, rules: &Ruleset, frights: u32) -> i64 {
    match state.outcome {
        Some(Outcome::Winner { team: winner }) if winner == team => return WIN,
        Some(Outcome::Winner { .. }) => return -WIN,
        Some(Outcome::Draw) => return DRAW,
        None => {}
    }
    let mut score = 0;
    for unit in state.units.iter().filter(|unit| unit.alive) {
        let sign = if unit.team == team { 1 } else { -1 };
        score += sign * (UNIT_ALIVE + HIT_POINT * i64::from(unit.health + unit.shield));
        if unit.fright_pending {
            score -= sign * FRIGHT;
        }
        if unit.team != team {
            continue;
        }
        let exposed_to_bomb = state.bombs.iter().any(|bomb| {
            bomb.team != team && bomb.cell.distance(unit.cell) <= rules.bomb_splash_radius
        });
        if exposed_to_bomb {
            score -= BOMB_EXPOSURE;
        }
        let in_enemy_field = state.units.iter().any(|other| {
            other.alive
                && other.team != team
                && other.field_active
                && other.cell.distance(unit.cell) <= state.field_radius(rules)
        });
        if in_enemy_field {
            score -= FIELD_EXPOSURE;
        }
        let nearest = state
            .units
            .iter()
            .filter(|other| other.alive && other.team != team)
            .map(|other| i64::from(other.cell.distance(unit.cell)))
            .min()
            .unwrap_or(0);
        let ideal = match unit.kind {
            UnitKind::Knight => 1,
            UnitKind::Bomber => i64::from(rules.bomber_throw_range),
            UnitKind::Banner => i64::from(state.field_radius(rules)),
        };
        score -= DISTANCE * (nearest - ideal).abs();
    }
    score + FRIGHT * i64::from(frights)
}

fn state_key(state: &GameState) -> String {
    serde_json::to_string(&(&state.units, &state.bombs, &state.outcome, &state.turn))
        .expect("planner state serializes")
}

/// Up to `max_plans` distinct plans for the active unit, best first. Always includes
/// "End turn".
#[must_use]
pub fn shortlist(belief: &GameState, rules: &Ruleset) -> Vec<Plan> {
    let Some(unit) = belief
        .active()
        .filter(|_| belief.status == SessionStatus::Active)
    else {
        return Vec::new();
    };
    let unit_id = unit.id.clone();
    let team = unit.team;
    let limits = rules.planner;
    let root = Node {
        state: belief.clone(),
        commands: Vec::new(),
        frights: 0,
    };
    let mut finished: Vec<Node> = vec![root.clone()];
    let mut beam = vec![root];
    let mut expansions = 0_u32;
    'search: for _ in 0..limits.max_steps {
        let mut next: Vec<(i64, String, Node)> = Vec::new();
        for node in &beam {
            if node.state.active_unit.as_deref() != Some(unit_id.as_str())
                || node.state.status != SessionStatus::Active
            {
                continue;
            }
            for command in candidate_commands(&node.state, rules) {
                if expansions >= u32::from(limits.max_expansions) {
                    break 'search;
                }
                expansions += 1;
                if let Some(child) = step(node, rules, &unit_id, &command) {
                    let score = evaluate(&child.state, team, rules, child.frights);
                    let canonical = Plan {
                        commands: child.commands.clone(),
                        score,
                    }
                    .canonical();
                    next.push((score, canonical, child));
                }
            }
        }
        if next.is_empty() {
            break;
        }
        next.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut seen = BTreeSet::new();
        next.retain(|(_, _, node)| seen.insert(state_key(&node.state)));
        next.truncate(usize::from(limits.beam_width));
        beam = next.into_iter().map(|(_, _, node)| node).collect();
        finished.extend(beam.iter().cloned());
    }
    let mut plans: Vec<(Plan, String)> = Vec::new();
    for node in finished {
        let mut final_node = node.clone();
        if node.state.active_unit.as_deref() == Some(unit_id.as_str())
            && node.state.status == SessionStatus::Active
        {
            match step(&node, rules, &unit_id, &Command::EndTurn) {
                Some(ended) => final_node = ended,
                None => continue,
            }
        }
        let score = evaluate(&final_node.state, team, rules, final_node.frights);
        let plan = Plan {
            commands: final_node.commands,
            score,
        };
        let key = state_key(&final_node.state);
        plans.push((plan, key));
    }
    plans.sort_by(|a, b| {
        b.0.score
            .cmp(&a.0.score)
            .then_with(|| a.0.canonical().cmp(&b.0.canonical()))
    });
    let mut seen = BTreeSet::new();
    plans.retain(|(_, key)| seen.insert(key.clone()));
    let max = usize::from(limits.max_plans).max(1);
    let end_only = |plan: &Plan| plan.commands == [Command::EndTurn];
    let mut out: Vec<Plan> = plans
        .iter()
        .map(|(plan, _)| plan.clone())
        .take(max)
        .collect();
    if !out.iter().any(end_only) {
        if let Some((plan, _)) = plans.iter().find(|(plan, _)| end_only(plan)) {
            out.truncate(max - 1);
            out.push(plan.clone());
        }
    }
    out
}
