//! Per-decision disclosure probes for held-out Classic matches.

use anyhow::ensure;
use anyhow::Context as _;
use anyhow::Result;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Ruleset;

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
    if let Some(index) = state
        .units
        .iter()
        .position(|unit| unit.alive && unit.team != actor.team && !visible(unit.cell))
    {
        let mut unseen_enemy = state.clone();
        unseen_enemy.units[index].health = other_health(unseen_enemy.units[index].health);
        check_hidden(&unseen_enemy, "enemy health")?;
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
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::SimulationConfig;
    use fleetworks_contracts::bbk::UnitKind;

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
            assert_eq!(audit(0, &state, &observation, &choices, forced).unwrap(), 3);
        }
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
