//! Per-decision disclosure probes for held-out Classic matches.

use anyhow::ensure;
use anyhow::Context as _;
use anyhow::Result;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::Team;
use serde_json::Map;
use serde_json::Value;

use crate::bbk::neural_input;
use crate::bbk::observed_policy;
use crate::bbk::observed_policy::PrimitiveCandidate;
use crate::bbk::perspective;
use crate::bbk::perspective::UnitObservation;
use crate::bbk::GameState;
use crate::neural_benchmark;

/// Count distinct private-state probes that changed authoritative data without changing
/// either policy's input. Shadow requests stay in the trainer and leave worker history intact.
pub(super) fn audit(
    game: u32,
    state: &GameState,
    observation: &UnitObservation,
    choices: &[PrimitiveCandidate],
    forced: bool,
) -> Result<usize> {
    let actor = state.active().context("visibility audit has no actor")?;
    let rules = Ruleset::for_version(state.ruleset).context("unknown BBK ruleset")?;
    let board = &observation.board;
    let visible = |cell: Cell| {
        actor.cell.distance(cell) <= board.sight_radius && board.clear_line(actor.cell, cell)
    };
    ensure!(
        observation.unit.id == actor.id
            && observation.units.iter().map(|unit| &unit.id).eq(state
                .units
                .iter()
                .filter(|unit| unit.id == actor.id || (unit.alive && visible(unit.cell)))
                .map(|unit| &unit.id)),
        "actor received units outside its authorized view"
    );
    ensure!(
        observation.bombs.iter().all(|view| {
            visible(view.cell)
                && state.bombs.iter().any(|bomb| {
                    bomb.planted_turn == state.turn
                        && bomb.cell == view.cell
                        && bomb.team == view.team
                        && bomb.fuse_ends_turn == view.fuse_ends_turn
                        && view.id == format!("{}:{}:{}", bomb.team.label(), state.turn, bomb.cell)
                })
        }),
        "actor received a hidden bomb or its canonical identifier"
    );

    let baseline = worker_input(game, observation, choices, forced)?;
    let check_hidden = |shadow: &GameState, probe: &str| -> Result<()> {
        ensure!(shadow != state, "empty visibility audit probe: {probe}");
        let alternate = perspective::observe(shadow, &actor.id).context("missing shadow view")?;
        let alternate_choices = eligible_choices(&alternate, forced);
        ensure!(
            alternate == *observation,
            "hidden {probe} changed the actor observation"
        );
        ensure!(
            alternate_choices.as_slice() == choices,
            "hidden {probe} changed the ordered Planner choices"
        );
        ensure!(
            worker_input(game, &alternate, &alternate_choices, forced)? == baseline,
            "hidden {probe} changed the worker request or action index map"
        );
        Ok(())
    };

    let mut private_bookkeeping = state.clone();
    private_bookkeeping.rng.seed ^= 1;
    private_bookkeeping.rng.draws ^= 1;
    private_bookkeeping.event_seq = state.event_seq.saturating_add(1);
    private_bookkeeping.next_bomb = state.next_bomb.saturating_add(1);
    check_hidden(&private_bookkeeping, "engine bookkeeping")?;
    let mut probes = 1;

    let other_health = |health| if health > 1 { health - 1 } else { 2 };
    for team in Team::BOTH {
        if let Some(index) = state.units.iter().position(|unit| {
            unit.id != actor.id && unit.alive && unit.team == team && !visible(unit.cell)
        }) {
            let foreign = &state.units[index];
            let mut shadow = state.clone();
            shadow.units[index].health = other_health(foreign.health);
            let private_view =
                perspective::observe(&shadow, &foreign.id).context("missing foreign view")?;
            ensure!(
                private_view.unit.health == shadow.units[index].health
                    && private_view.unit.health != foreign.health,
                "visibility audit did not change the foreign unit's own observation"
            );
            check_hidden(&shadow, "foreign current observation")?;
            probes += 1;
        }
    }

    if let Some(shadow) = without_foreign_memory(state, &actor.id)? {
        check_hidden(&shadow, "foreign unit memory")?;
        probes += 1;
    }

    if let Some(index) = state
        .bombs
        .iter()
        .position(|bomb| bomb.planted_turn != state.turn || !visible(bomb.cell))
    {
        let mut hidden_bomb = state.clone();
        hidden_bomb.bombs.remove(index);
        check_hidden(&hidden_bomb, "bomb presence")?;
        probes += 1;
    }

    let mut visible_actor = state.clone();
    let visible_unit = visible_actor
        .units
        .iter_mut()
        .find(|unit| unit.id == actor.id)
        .context("visibility audit lost the active unit")?;
    visible_unit.health = other_health(visible_unit.health);
    ensure!(
        (1..=rules.start_health).contains(&visible_unit.health),
        "visibility control produced invalid actor health"
    );
    let control =
        perspective::observe(&visible_actor, &actor.id).context("missing control view")?;
    let control_choices = eligible_choices(&control, forced);
    ensure!(
        control.unit.health != observation.unit.health
            && worker_input(game, &control, &control_choices, forced)?.0 != baseline.0,
        "worker request failed to reflect a visible actor health change"
    );

    Ok(probes)
}

fn memory_map(snapshot: &mut Value) -> Result<&mut Map<String, Value>> {
    snapshot
        .pointer_mut("/environment/memories")
        .and_then(Value::as_object_mut)
        .context("visibility audit cannot read V4 snapshot memories")
}

fn without_foreign_memory(state: &GameState, actor: &str) -> Result<Option<GameState>> {
    // Environment owns the private map. Edit only its saved representation in
    // the shadow snapshot, leaving the real engine and the acting unit intact.
    let mut snapshot = serde_json::to_value(state)?;
    let memories = memory_map(&mut snapshot)?;
    let before = memories.len();
    memories.retain(|unit, _| unit == actor);
    if memories.len() == before {
        return Ok(None);
    }
    Ok(Some(serde_json::from_value(snapshot)?))
}

fn eligible_choices(observation: &UnitObservation, forced: bool) -> Vec<PrimitiveCandidate> {
    let mut choices = observed_policy::candidates(observation);
    if forced {
        choices.retain(|candidate| candidate.command == Command::EndTurn);
    }
    choices
}

fn worker_input(
    game: u32,
    observation: &UnitObservation,
    choices: &[PrimitiveCandidate],
    forced: bool,
) -> Result<(Vec<u8>, Vec<usize>)> {
    let (request, order) = neural_input::request(game, observation, choices, forced)?;
    let mut framed = Vec::new();
    neural_benchmark::write_message(&mut framed, &request)?;
    Ok((framed, order))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bbk::rules::Bomb;
    use crate::bbk::rules::Unit;
    use fleetworks_contracts::bbk::RememberedBomb;
    use fleetworks_contracts::bbk::RememberedContact;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::SimulationConfig;
    use fleetworks_contracts::bbk::UnitKind;
    use fleetworks_contracts::bbk::RULESET_V4;

    fn hidden_contact_match() -> GameState {
        let roster = [RosterEntry::new(UnitKind::Bomber, true)];
        let mut state =
            GameState::new_with_simulation(&roster, &roster, 42, SimulationConfig::default()).0;
        let active = state.active_team;
        for unit in &mut state.units {
            unit.cell = if unit.team == active {
                Cell::new(0, 0)
            } else {
                Cell::new(13, 13)
            };
        }
        let enemy = state.units.iter().find(|unit| unit.team != active).unwrap();
        state.bombs.push(Bomb {
            id: "BM1".to_owned(),
            team: enemy.team,
            planter: enemy.id.clone(),
            cell: Cell::new(13, 12),
            planted_turn: state.turn,
            fuse_ends_turn: state.turn + 3,
        });
        state.next_bomb = 2;
        state
    }

    #[test]
    fn counts_hidden_probes_with_and_without_a_forced_end_turn() {
        let state = hidden_contact_match();
        let unit = state.active().unwrap();
        let observation = perspective::observe(&state, &unit.id).unwrap();
        for forced in [false, true] {
            let choices = eligible_choices(&observation, forced);
            assert_eq!(audit(0, &state, &observation, &choices, forced).unwrap(), 4);
        }
    }

    fn memory_for(contact: &Unit, cell: Cell, turn: u32) -> Value {
        let mut known = [0_u16; RULESET_V4.board_size as usize];
        known[usize::from(cell.y)] = 1 << cell.x;
        let sighting = RememberedContact {
            unit: contact.id.clone(),
            team: contact.team,
            kind: contact.kind,
            cell,
            turn,
        };
        let bomb = RememberedBomb {
            cell,
            team: contact.team,
            turn,
            fuse_ends_turn: turn + u32::from(RULESET_V4.bomb_fuse_turns),
        };
        serde_json::json!({
            "known": known,
            "contacts": { (&contact.id): sighting },
            "bombs": [bomb],
        })
    }

    #[test]
    fn foreign_memories_and_private_views_do_not_change_actor_inputs() {
        let roster = [RosterEntry::new(UnitKind::Bomber, true); 2];
        let mut state =
            GameState::new_with_simulation(&roster, &roster, 42, SimulationConfig::default()).0;
        let actor = state.active().unwrap().id.clone();
        for (index, unit) in state.units.iter_mut().enumerate() {
            unit.cell = if unit.id == actor {
                Cell::new(0, 0)
            } else {
                Cell::new(13, 13 - index as u8)
            };
        }

        let board = perspective::observe(&state, &actor).unwrap().board;
        let witness_cells: Vec<_> = (0..RULESET_V4.board_size)
            .flat_map(|y| (0..RULESET_V4.board_size).map(move |x| Cell::new(x, y)))
            .filter(|&cell| {
                !board.is_structure(cell)
                    && state
                        .units
                        .iter()
                        .all(|unit| unit.cell.distance(cell) > board.sight_radius)
            })
            .take(2)
            .collect();
        let [own_cell, foreign_cell] = witness_cells.as_slice() else {
            panic!("the fixture requires two cells outside every current view");
        };

        // Inject prior sightings into the persisted memory shape. Both teams
        // have contacts and bombs that their present view cannot reveal.
        let mut snapshot = serde_json::to_value(&state).unwrap();
        let memories = memory_map(&mut snapshot).unwrap();
        let active = state.active().unwrap();
        let enemy = state
            .units
            .iter()
            .find(|unit| unit.team != active.team)
            .unwrap();
        memories.insert(actor.clone(), memory_for(enemy, *own_cell, state.turn));
        for unit in state.units.iter().filter(|unit| unit.id != actor) {
            memories.insert(
                unit.id.clone(),
                memory_for(active, *foreign_cell, state.turn),
            );
        }
        let state: GameState = serde_json::from_value(snapshot).unwrap();
        let shadow = without_foreign_memory(&state, &actor).unwrap().unwrap();
        let before = perspective::observe(&state, &actor).unwrap();
        assert!(before.board.known_cells.contains(own_cell));
        assert_eq!(before.board.last_seen[0].cell, *own_cell);
        assert_eq!(before.board.last_seen_bombs[0].cell, *own_cell);
        assert_eq!(perspective::observe(&shadow, &actor).unwrap(), before);
        assert!(without_foreign_memory(&shadow, &actor).unwrap().is_none());

        for unit in state.units.iter().filter(|unit| unit.id != actor) {
            let private = perspective::observe(&state, &unit.id).unwrap().board;
            let cleared = perspective::observe(&shadow, &unit.id).unwrap().board;
            assert!(private.known_cells.contains(foreign_cell));
            assert_eq!(private.last_seen[0].cell, *foreign_cell);
            assert_eq!(private.last_seen_bombs[0].cell, *foreign_cell);
            assert!(!cleared.known_cells.contains(foreign_cell));
            assert!(cleared.last_seen.is_empty() && cleared.last_seen_bombs.is_empty());
        }
        let choices = eligible_choices(&before, false);
        assert_eq!(audit(0, &state, &before, &choices, false).unwrap(), 4);

        // Removing the acting unit's own memory must change the worker frame.
        let control = without_foreign_memory(&state, &enemy.id).unwrap().unwrap();
        let control_view = perspective::observe(&control, &actor).unwrap();
        let control_choices = eligible_choices(&control_view, false);
        assert!(control_view.board.last_seen.is_empty());
        assert_ne!(
            worker_input(0, &before, &choices, false).unwrap().0,
            worker_input(0, &control_view, &control_choices, false)
                .unwrap()
                .0,
        );
    }

    #[test]
    fn rejects_hidden_bomb_leaks_and_changed_planner_candidates() {
        let state = hidden_contact_match();
        let unit = state.active().unwrap();
        let mut observation = perspective::observe(&state, &unit.id).unwrap();
        let mut choices = eligible_choices(&observation, false);
        let bomb = &state.bombs[0];
        observation.bombs.push(fleetworks_contracts::bbk::BombView {
            id: bomb.id.clone(),
            team: bomb.team,
            cell: bomb.cell,
            fuse_ends_turn: bomb.fuse_ends_turn,
            public: true,
        });
        let error = audit(0, &state, &observation, &choices, false).unwrap_err();
        assert!(error.to_string().contains("actor received a hidden bomb"));

        observation.bombs.clear();
        choices[0].score += 1;
        let error = audit(0, &state, &observation, &choices, false).unwrap_err();
        assert!(error
            .to_string()
            .contains("changed the ordered Planner choices"));
    }
}
