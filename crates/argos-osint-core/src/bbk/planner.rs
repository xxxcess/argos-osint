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
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;

use super::rules::Actor;
use super::rules::GameState;
use super::rules::Unit;

/// Version of the scoring weights below.
pub const SCORING_VERSION: u16 = 2;

const WIN: i64 = 100_000;
const DRAW: i64 = -1_000;
const UNIT_ALIVE: i64 = 1_000;
const HIT_POINT: i64 = 100;
const BOMB_EXPOSURE: i64 = 150;
const FIELD_EXPOSURE: i64 = 60;
const GHOST_EXPOSURE: i64 = 30;
const GHOST_STRENGTH: i64 = 40;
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
pub(super) fn candidate_commands(
    state: &GameState,
    rules: &Ruleset,
    include_friendly_throws: bool,
) -> Vec<Command> {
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
            let targets = state.units.iter().filter(|other| {
                other.alive
                    && other.id != unit.id
                    && (other.team != unit.team || include_friendly_throws)
            });
            for target in targets {
                if unit.cell.distance(target.cell) <= rules.bomber_throw_range {
                    out.push(Command::ThrowBomb { cell: target.cell });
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
        if rules.acquires_ghosts {
            let extra_ghosts = unit
                .ghosts
                .len()
                .saturating_sub(usize::from(rules.ghosts_per_banner));
            score += sign * GHOST_STRENGTH * extra_ghosts as i64;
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
        score -= field_exposure(state, rules, unit);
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
    let fright_value = FRIGHT * i64::from(frights);
    score
        + if rules.acquires_ghosts {
            fright_value * i64::from(rules.frighten_percent) / 100
        } else {
            fright_value
        }
}

fn state_key(state: &GameState) -> String {
    serde_json::to_string(&(&state.units, &state.bombs, &state.outcome, &state.turn))
        .expect("planner state serializes")
}

/// Every distinct end-of-turn plan the bounded beam finds, best first by `objective`
/// (ties on canonical command text), each with its final state.
fn search(
    belief: &GameState,
    rules: &Ruleset,
    objective: &dyn Fn(&Node) -> i64,
    alternate: &[&dyn Fn(&Node) -> i64],
) -> Vec<(Plan, GameState)> {
    let Some(unit) = belief
        .active()
        .filter(|_| belief.status == SessionStatus::Active)
    else {
        return Vec::new();
    };
    let unit_id = unit.id.clone();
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
            let commands = candidate_commands(&node.state, rules, !alternate.is_empty());
            for command in commands {
                if expansions >= u32::from(limits.max_expansions) {
                    break 'search;
                }
                expansions += 1;
                if let Some(child) = step(node, rules, &unit_id, &command) {
                    let score = objective(&child);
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
        beam = select_beam(&next, alternate, usize::from(limits.beam_width));
        finished.extend(beam.iter().cloned());
    }
    let mut plans: Vec<(Plan, GameState, String)> = Vec::new();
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
        let score = objective(&final_node);
        let key = state_key(&final_node.state);
        plans.push((
            Plan {
                commands: final_node.commands,
                score,
            },
            final_node.state,
            key,
        ));
    }
    plans.sort_by(|a, b| {
        b.0.score
            .cmp(&a.0.score)
            .then_with(|| a.0.canonical().cmp(&b.0.canonical()))
    });
    let mut seen = BTreeSet::new();
    plans.retain(|(_, _, key)| seen.insert(key.clone()));
    plans
        .into_iter()
        .map(|(plan, state, _)| (plan, state))
        .collect()
}

/// Reserve part of a single beam for each alternate tactical objective. Legality is
/// checked once per expansion, and the remaining slots preserve the primary ranking.
fn select_beam(
    ordered: &[(i64, String, Node)],
    alternate: &[&dyn Fn(&Node) -> i64],
    width: usize,
) -> Vec<Node> {
    let mut selected = Vec::with_capacity(width);
    let mut seen = BTreeSet::new();
    let quota = width / (alternate.len() + 1);
    for score in alternate {
        let mut by_score: Vec<_> = ordered
            .iter()
            .enumerate()
            .map(|(index, (_, _, node))| (score(node), index))
            .collect();
        by_score.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let limit = selected.len() + quota;
        for (_, index) in by_score {
            if selected.len() == limit {
                break;
            }
            let node = &ordered[index].2;
            if seen.insert(state_key(&node.state)) {
                selected.push(node.clone());
            }
        }
    }
    for (_, _, node) in ordered {
        if selected.len() == width {
            break;
        }
        if seen.insert(state_key(&node.state)) {
            selected.push(node.clone());
        }
    }
    selected
}

/// Generate full turns for the numerical policy. Its offensive, defensive and
/// damage-first beams share the same rule engine and never reject a route solely
/// because its projected end is dangerous for the acting unit.
pub(super) fn policy_routes(belief: &GameState, rules: &Ruleset) -> Vec<(Plan, GameState)> {
    let Some(unit) = belief.active() else {
        return Vec::new();
    };
    let team = unit.team;
    let initial_enemy_health = enemy_health(belief, team);
    let tactical = |node: &Node| evaluate(&node.state, team, rules, node.frights);
    let defensive = |node: &Node| withdrawal_value(&node.state, rules, unit);
    let sacrifice = |node: &Node| {
        let dealt = initial_enemy_health - enemy_health(&node.state, team);
        let distance = node
            .state
            .unit(&unit.id)
            .and_then(|next| nearest(&node.state, next, true))
            .unwrap_or(0);
        let spent = node
            .state
            .unit(&unit.id)
            .map_or(0, |next| i64::from(unit.ap.saturating_sub(next.ap)));
        HIT_POINT * dealt - DISTANCE * distance + spent
    };
    search(belief, rules, &tactical, &[&defensive, &sacrifice])
}

/// Relative safety of a projected position, including counterattack potential.
pub(super) fn withdrawal_value(state: &GameState, rules: &Ruleset, before: &Unit) -> i64 {
    let Some(unit) = state.unit(&before.id).filter(|unit| unit.alive) else {
        return -WIN;
    };
    let gap = nearest(state, unit, true).unwrap_or(0);
    let ally = nearest(state, unit, false).map_or(0, |distance| distance.min(DISTANCE_CAP));
    HIT_POINT * i64::from(unit.health + unit.shield) - THREAT * threat(state, rules, unit)
        + SAFE_DISTANCE * gap.min(DISTANCE_CAP)
        - ALLY_COVER * ally
}

/// Up to `max_plans` distinct plans for the active unit, best first. Always includes
/// "End turn".
#[must_use]
pub fn shortlist(belief: &GameState, rules: &Ruleset) -> Vec<Plan> {
    let Some(team) = belief.active().map(|unit| unit.team) else {
        return Vec::new();
    };
    let objective = |node: &Node| evaluate(&node.state, team, rules, node.frights);
    let plans: Vec<Plan> = search(belief, rules, &objective, &[])
        .into_iter()
        .map(|(plan, _)| plan)
        .collect();
    let max = usize::from(rules.planner.max_plans).max(1);
    let end_only = |plan: &Plan| plan.commands == [Command::EndTurn];
    let mut out: Vec<Plan> = plans.iter().take(max).cloned().collect();
    if !out.iter().any(end_only) {
        if let Some(plan) = plans.iter().find(|plan| end_only(plan)) {
            out.truncate(max - 1);
            out.push(plan.clone());
        }
    }
    out
}

// ---- Two-stage Auto pilot: posture, then distinct routes ---------------------------

/// Version of the posture objectives and route rules below.
pub const ROUTE_VERSION: u16 = 1;
/// Routes offered for a posture when space allows.
pub const MIN_ROUTES: usize = 3;
/// Most routes offered for a posture.
pub const MAX_ROUTES: usize = 4;

/// Per point of damage the unit could take before its next turn (own view).
const THREAT: i64 = 120;
/// Advance: per cell closer to the nearest enemy than at the start.
const ADVANCE_CLOSE: i64 = 25;
/// Retreat: per cell between the unit and the nearest enemy (capped).
const SAFE_DISTANCE: i64 = 40;
/// Retreat: per cell away from the nearest ally (capped).
const ALLY_COVER: i64 = 15;
const DISTANCE_CAP: i64 = 8;

/// Damage `unit` could take before its next turn, from what its team can see: enemy
/// reach this coming turn. No RNG and no hidden bombs (the belief state has none).
pub(super) fn threat(state: &GameState, rules: &Ruleset, unit: &Unit) -> i64 {
    let reach = |cost: u8, range: u8| rules.turn_ap.saturating_sub(cost) + range;
    let mut damage = 0_i64;
    for enemy in state
        .units
        .iter()
        .filter(|other| other.alive && other.team != unit.team)
    {
        let distance = enemy.cell.distance(unit.cell);
        let knight_reach =
            reach(rules.knight_attack_cost, rules.knight_attack_range) + rules.knight_free_steps;
        let bomber_reach = reach(rules.bomber_throw_cost, rules.bomber_throw_range);
        damage += match enemy.kind {
            UnitKind::Knight if distance <= knight_reach => {
                i64::from(rules.knight_attack_damage)
                    * i64::from(rules.knight_max_attacks.min(rules.turn_ap))
            }
            UnitKind::Bomber if distance <= bomber_reach => i64::from(rules.throw_damage),
            UnitKind::Banner if enemy.field_active && distance <= state.field_radius(rules) => {
                let ghosts = if rules.acquires_ghosts {
                    enemy.ghosts.len() as i64
                } else {
                    i64::from(rules.ghosts_per_banner)
                };
                ghosts * i64::from(rules.ghost_damage)
            }
            _ => 0,
        };
    }
    for bomb in state.bombs.iter().filter(|bomb| bomb.team != unit.team) {
        let distance = bomb.cell.distance(unit.cell);
        if distance == 0 {
            damage += i64::from(rules.bomb_center_damage);
        } else if distance <= rules.bomb_splash_radius {
            damage += i64::from(rules.bomb_splash_damage);
        }
    }
    damage
}

fn nearest(state: &GameState, unit: &Unit, enemies: bool) -> Option<i64> {
    state
        .units
        .iter()
        .filter(|other| other.alive && other.id != unit.id && (other.team != unit.team) == enemies)
        .map(|other| i64::from(other.cell.distance(unit.cell)))
        .min()
}

fn enemy_health(state: &GameState, team: Team) -> i64 {
    state
        .units
        .iter()
        .filter(|unit| unit.alive && unit.team != team)
        .map(|unit| i64::from(unit.health + unit.shield))
        .sum()
}

fn field_exposure(state: &GameState, rules: &Ruleset, unit: &Unit) -> i64 {
    let mut fields = state.units.iter().filter(|other| {
        other.alive
            && other.team != unit.team
            && other.field_active
            && other.cell.distance(unit.cell) <= state.field_radius(rules)
    });
    if rules.acquires_ghosts {
        // Pending ghosts are included in future exposure: they mature at that Banner's turn.
        fields.map(|banner| banner.ghosts.len() as i64).sum::<i64>() * GHOST_EXPOSURE
    } else if fields.next().is_some() {
        FIELD_EXPOSURE
    } else {
        0
    }
}

/// The posture objective of a (partial or final) plan. `None` rejects it.
fn posture_score(
    start: &GameState,
    node: &Node,
    rules: &Ruleset,
    unit_id: &str,
    posture: Posture,
) -> Option<i64> {
    let before = start.unit(unit_id)?;
    let team = before.team;
    let Some(unit) = node.state.unit(unit_id).filter(|unit| unit.alive) else {
        return Some(-WIN);
    };
    let threat = threat(&node.state, rules, unit);
    let start_gap = nearest(start, before, true).unwrap_or(0);
    let gap = nearest(&node.state, unit, true).unwrap_or(0);
    match posture {
        Posture::Advance => {
            let dealt = enemy_health(start, team) - enemy_health(&node.state, team);
            let acts = node
                .commands
                .iter()
                .any(|command| !matches!(command, Command::Move { .. } | Command::EndTurn));
            let lethal = threat >= i64::from(unit.health + unit.shield);
            let progress = gap < start_gap || dealt > 0 || acts;
            // An advance makes progress, and never ends at expected lethal risk.
            if lethal || !progress {
                return None;
            }
            Some(
                evaluate(&node.state, team, rules, node.frights)
                    + ADVANCE_CLOSE * (start_gap - gap)
                    - THREAT * threat,
            )
        }
        Posture::Retreat => {
            let moved = node
                .commands
                .iter()
                .any(|command| *command != Command::EndTurn);
            if gap < start_gap || !moved {
                return None;
            }
            let ally = nearest(&node.state, unit, false).map_or(0, |gap| gap.min(DISTANCE_CAP));
            let field = field_exposure(&node.state, rules, unit);
            Some(
                HIT_POINT * i64::from(unit.health + unit.shield) - THREAT * threat
                    + SAFE_DISTANCE * gap.min(DISTANCE_CAP)
                    - ALLY_COVER * ally
                    - field,
            )
        }
        Posture::EndTurn => Some(evaluate(&node.state, team, rules, node.frights)),
    }
}

/// Which side of the line to the target a route ends on: -1, 0 (straight) or 1.
fn path_class(start: Cell, end: Cell, target: Option<Cell>) -> i8 {
    let Some(target) = target else { return 0 };
    let (sx, sy) = (i32::from(start.x), i32::from(start.y));
    let cross = (i32::from(end.x) - sx) * (i32::from(target.y) - sy)
        - (i32::from(end.y) - sy) * (i32::from(target.x) - sx);
    match cross.signum() {
        -1 => -1,
        1 => 1,
        _ => 0,
    }
}

fn actions_of(plan: &Plan) -> String {
    plan.commands
        .iter()
        .filter(|command| !matches!(command, Command::Move { .. } | Command::EndTurn))
        .map(Command::canonical)
        .collect::<Vec<_>>()
        .join(";")
}

fn end_cell(plan: &Plan, start: Cell) -> Cell {
    plan.commands
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::Move { to } => Some(*to),
            _ => None,
        })
        .unwrap_or(start)
}

/// The distinct routes for one posture, best first, and why there are fewer than
/// [`MIN_ROUTES`] when that happens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Routes {
    pub posture: Posture,
    pub routes: Vec<Plan>,
    /// Team value of the best route's end state: the posture's planner score.
    pub value: Option<i64>,
    pub note: Option<String>,
}

/// Up to [`MAX_ROUTES`] distinct routes for `posture`: each a full turn ending in
/// END_TURN, ranked by the posture objective. Distinct means a different end cell and
/// either a different path class (left, right or straight of the nearest enemy) or
/// different actions. END_TURN alone is never a route; it is always its own option.
#[must_use]
pub fn routes(belief: &GameState, rules: &Ruleset, posture: Posture) -> Routes {
    let none = |note: Option<String>| Routes {
        posture,
        routes: Vec::new(),
        value: None,
        note,
    };
    let Some(unit) = belief.active().cloned() else {
        return none(Some("no unit is acting".to_owned()));
    };
    if posture == Posture::EndTurn {
        return none(None);
    }
    let target = belief
        .units
        .iter()
        .filter(|other| other.alive && other.team != unit.team)
        .min_by_key(|other| (other.cell.distance(unit.cell), other.id.clone()))
        .map(|other| other.cell);
    let objective =
        |node: &Node| posture_score(belief, node, rules, &unit.id, posture).unwrap_or(-WIN);
    let candidates: Vec<(Plan, GameState)> = search(belief, rules, &objective, &[])
        .into_iter()
        .filter(|(plan, _)| plan.score > -WIN && plan.commands != [Command::EndTurn])
        .collect();
    let mut chosen: Vec<(Plan, GameState, Cell, i8, String)> = Vec::new();
    for (plan, state) in &candidates {
        let end = end_cell(plan, unit.cell);
        let class = path_class(unit.cell, end, target);
        let actions = actions_of(plan);
        // Back on the start cell with no action is END_TURN in disguise.
        if end == unit.cell && actions.is_empty() {
            continue;
        }
        let distinct = chosen
            .iter()
            .all(|(_, _, other_end, other_class, other_actions)| {
                *other_end != end && (*other_class != class || *other_actions != actions)
            });
        if distinct {
            chosen.push((plan.clone(), state.clone(), end, class, actions));
            if chosen.len() == MAX_ROUTES {
                break;
            }
        }
    }
    let name = if posture == Posture::Advance {
        "advance"
    } else {
        "retreat"
    };
    let note = if chosen.is_empty() {
        Some(if posture == Posture::Advance {
            "no advance route: every advance ends at lethal risk or makes no progress".to_owned()
        } else {
            "no retreat route: every move ends closer to an enemy or the unit cannot move"
                .to_owned()
        })
    } else if chosen.len() < MIN_ROUTES {
        let ends: BTreeSet<(u8, u8)> = candidates
            .iter()
            .map(|(plan, _)| {
                let end = end_cell(plan, unit.cell);
                (end.x, end.y)
            })
            .collect();
        let why = if ends.len() < MIN_ROUTES {
            "few reachable cells (blocked by units, the board edge or AP)"
        } else {
            "the other routes share an end cell or path class"
        };
        Some(format!(
            "only {} distinct {name} routes: {why}",
            chosen.len()
        ))
    } else {
        None
    };
    let value = chosen
        .first()
        .map(|(_, state, ..)| evaluate(state, unit.team, rules, 0));
    Routes {
        posture,
        routes: chosen.into_iter().map(|(plan, ..)| plan).collect(),
        value,
        note,
    }
}

/// The value of ending the turn now, for the acting unit's team.
#[must_use]
pub fn end_turn_value(belief: &GameState, rules: &Ruleset) -> Option<i64> {
    let unit = belief.active()?;
    let root = Node {
        state: belief.clone(),
        commands: Vec::new(),
        frights: 0,
    };
    step(&root, rules, &unit.id, &Command::EndTurn)
        .map(|ended| evaluate(&ended.state, unit.team, rules, 0))
}

/// The planner's posture: the one whose best route leaves the team best off, with
/// ending the turn as the bar (ties keep END_TURN, then ADVANCE). Also returns the
/// route sets so callers do not search twice.
#[must_use]
pub fn best_posture(belief: &GameState, rules: &Ruleset) -> (Posture, Routes, Routes, Option<i64>) {
    let advance = routes(belief, rules, Posture::Advance);
    let retreat = routes(belief, rules, Posture::Retreat);
    let idle = end_turn_value(belief, rules);
    let mut best = (Posture::EndTurn, idle.unwrap_or(i64::MIN));
    for (posture, value) in [
        (Posture::Advance, advance.value),
        (Posture::Retreat, retreat.value),
    ] {
        if let Some(value) = value.filter(|value| *value > best.1) {
            best = (posture, value);
        }
    }
    (best.0, advance, retreat, idle)
}
