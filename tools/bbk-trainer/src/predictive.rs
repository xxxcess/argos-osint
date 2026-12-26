//! Conservative, observation-only movement hypotheses for the offline MoE experiment.

use anyhow::Result;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::RememberedBomb;
use fleetworks_contracts::bbk::RememberedContact;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::UnitKind;
use serde::Deserialize;
use serde::Serialize;

use crate::bbk::neural_input;
use crate::bbk::neural_input::NeuralRequest;
use crate::bbk::observed_policy;
use crate::bbk::observed_policy::PrimitiveCandidate;
use crate::bbk::perspective::UnitObservation;

#[derive(Serialize)]
pub(crate) struct Branch {
    pub(crate) root_index: usize,
    request: serde_json::Value,
    productive: Vec<usize>,
    #[serde(skip)]
    pub(crate) candidate_count: usize,
}

#[derive(Serialize)]
pub(crate) struct Packet<'a> {
    #[serde(flatten)]
    pub(crate) root: NeuralRequest<'a>,
    pub(crate) lookahead: Vec<Branch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    pub(crate) selected: usize,
    pub(crate) greedy: usize,
    pub(crate) evaluated_branches: usize,
    #[serde(default)]
    pub(crate) evaluated_branch_candidates: Option<usize>,
}

/// Hypothesize only a same-turn adjacent move with no known entry hazard.
/// Never query the authoritative game, reveal newly visible cells, predict damage,
/// advance the clock or invent a newly discovered contact.
fn project_move(observation: &UnitObservation, to: Cell) -> Option<UnitObservation> {
    let rules = Ruleset::for_version(observation.ruleset)?;
    let unit = &observation.unit;
    let board = &observation.board;
    let free = unit.kind == UnitKind::Knight && unit.free_steps > 0;
    let cost = if free { 0 } else { rules.move_cost };
    if !unit.alive
        || !to.in_board(rules.board_size)
        || !unit.cell.is_adjacent(to)
        || !board.visible_cells.contains(&to)
        || board.is_structure(to)
        || unit.ap < cost
        || unit.field.as_ref().is_some_and(|field| field.active)
        || observation.units.iter().any(|other| {
            other.alive
                && (other.cell == to
                    || (other.team != unit.team
                        && other.field.as_ref().is_some_and(|field| {
                            field.active && other.cell.distance(to) <= field.radius
                        })))
        })
        || observation.bombs.iter().any(|bomb| bomb.cell == to)
        || board.last_seen_bombs.iter().any(|bomb| bomb.cell == to)
    {
        return None;
    }
    let mut next = observation.clone();
    next.unit.cell = to;
    next.unit.ap -= cost;
    if free {
        next.unit.free_steps -= 1;
    }
    next.board
        .visible_cells
        .retain(|&cell| to.distance(cell) <= board.sight_radius && board.clear_line(to, cell));
    let visible = &next.board.visible_cells;
    let turn = board.completed_turns.saturating_add(1);
    for other in &observation.units {
        if other.id != unit.id && other.alive && !visible.contains(&other.cell) {
            next.board
                .last_seen
                .retain(|contact| contact.unit != other.id);
            next.board.last_seen.push(RememberedContact {
                unit: other.id.clone(),
                team: other.team,
                kind: other.kind,
                cell: other.cell,
                turn,
            });
        }
    }
    for bomb in &observation.bombs {
        if !visible.contains(&bomb.cell) {
            next.board
                .last_seen_bombs
                .retain(|old| old.cell != bomb.cell);
            next.board.last_seen_bombs.push(RememberedBomb {
                cell: bomb.cell,
                team: bomb.team,
                turn,
                fuse_ends_turn: bomb.fuse_ends_turn,
            });
        }
    }
    let actor = &next.unit;
    next.units.retain_mut(|other| {
        if other.id == actor.id {
            *other = actor.clone();
            true
        } else {
            visible.contains(&other.cell)
        }
    });
    next.bombs.retain(|bomb| visible.contains(&bomb.cell));
    Some(next)
}

pub(crate) fn branches(
    game: u32,
    observation: &UnitObservation,
    candidates: &[PrimitiveCandidate],
    order: &[usize],
    forced: bool,
) -> Result<Vec<Branch>> {
    let mut result = Vec::new();
    if forced {
        return Ok(result);
    }
    for (root_index, &index) in order.iter().enumerate() {
        let Command::Move { to } = candidates[index].command else {
            continue;
        };
        let Some(next) = project_move(observation, to) else {
            continue;
        };
        let options = observed_policy::candidates(&next);
        let (request, order) = neural_input::request(game, &next, &options, false)?;
        let productive = order
            .iter()
            .enumerate()
            .filter_map(|(wire, &index)| (options[index].score > 0).then_some(wire))
            .collect();
        result.push(Branch {
            root_index,
            request: serde_json::to_value(request)?,
            productive,
            candidate_count: options.len(),
        });
        if result.len() == 4 {
            break;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::bbk::GameMode;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::SimulationConfig;

    use super::*;
    use crate::bbk::perspective;
    use crate::bbk::GameState;

    #[test]
    fn projected_move_spends_ap_without_revealing_cells_or_contacts() {
        let roster = [RosterEntry::new(UnitKind::Knight, true)];
        let (state, _) = GameState::new_with_simulation(
            &roster,
            &roster,
            42,
            SimulationConfig {
                mode: GameMode::Classic,
                initial_hour: 0,
            },
        );
        let actor = state.active().unwrap();
        let observation = perspective::observe(&state, &actor.id).unwrap();
        let (to, next) = observed_policy::candidates(&observation)
            .iter()
            .find_map(|candidate| {
                if let Command::Move { to } = candidate.command {
                    project_move(&observation, to).map(|next| (to, next))
                } else {
                    None
                }
            })
            .expect("starting Knight has a safe movement hypothesis");
        assert_eq!(next.unit.cell, to);
        assert_eq!(next.unit.free_steps + 1, observation.unit.free_steps);
        assert_eq!(next.unit.ap, observation.unit.ap);
        assert_eq!(next.board.known_cells, observation.board.known_cells);
        assert_eq!(next.board.scores, observation.board.scores);
        assert!(next
            .board
            .visible_cells
            .iter()
            .all(|cell| observation.board.visible_cells.contains(cell)));
        assert!(next
            .units
            .iter()
            .all(|unit| observation.units.iter().any(|old| old.id == unit.id)));

        let mut hazard = observation;
        hazard.board.last_seen_bombs.push(RememberedBomb {
            cell: to,
            team: hazard.unit.team,
            turn: 1,
            fuse_ends_turn: 2,
        });
        assert!(project_move(&hazard, to).is_none());
    }
}
