//! The observation-only decision protocol shared by BBK inference and training.

use anyhow::ensure;
use anyhow::Context as _;
use anyhow::Result;
use fleetworks_contracts::bbk::ActionKind;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::MAX_AUTOPILOT_PLANS;
use serde::Deserialize;
use serde::Serialize;

use super::observed_policy;
use super::observed_policy::PrimitiveCandidate;
use super::perspective::UnitObservation;

/// One unit-local decision and its canonically ordered action descriptors.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NeuralRequest<'a> {
    event: &'static str,
    game: u32,
    observation: &'a UnitObservation,
    actions: Vec<Action<'a>>,
    actor_route_steps: Option<u16>,
    #[serde(skip_serializing_if = "is_false")]
    forced: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Action<'a> {
    kind: ActionKind,
    cell: ActionCell,
    target: Option<&'a str>,
    ap_cost: u8,
    route_steps: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct ActionCell {
    x: u8,
    y: u8,
}

/// Encode an observed decision and map each wire index back to the original candidate list.
///
/// Supply the legal candidates from the same observation. For an engine-forced turn end,
/// supply only the effective End Turn command and pass `forced = true`.
pub fn request<'a>(
    game: u32,
    observation: &'a UnitObservation,
    candidates: &'a [PrimitiveCandidate],
    forced: bool,
) -> Result<(NeuralRequest<'a>, Vec<usize>)> {
    ensure!(
        (1..=MAX_AUTOPILOT_PLANS).contains(&candidates.len()),
        "invalid BBK neural shortlist size"
    );
    ensure!(
        !forced || (candidates.len() == 1 && candidates[0].command == Command::EndTurn),
        "a forced BBK decision must contain only End Turn"
    );
    let rules = Ruleset::for_version(observation.ruleset).context("unknown BBK ruleset")?;
    let actor = &observation.unit;
    let size = usize::from(rules.board_size);
    let routes = observed_policy::route_distances(observation).context("no BBK route map")?;
    let route_steps = |cell: Cell| {
        routes
            .get(usize::from(cell.y) * size + usize::from(cell.x))
            .copied()
            .filter(|&steps| steps != u16::MAX)
    };

    // Remove the planner's ranking while preserving one-to-one engine indices.
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by_cached_key(|&index| candidates[index].command.canonical());
    let mut actions = Vec::with_capacity(order.len());
    for &index in &order {
        let command = &candidates[index].command;
        let (cell, target) = match command {
            Command::Move { to } => (*to, None),
            Command::PlantBomb { cell } | Command::ThrowBomb { cell } => (*cell, None),
            Command::Attack { target } => {
                let unit = observation
                    .units
                    .iter()
                    .find(|unit| unit.alive && unit.id == *target)
                    .context("attack target is absent from the unit observation")?;
                (unit.cell, Some(target.as_str()))
            }
            Command::FieldOn | Command::FieldOff | Command::EndTurn => (actor.cell, None),
        };
        let kind = command.kind();
        let ap_cost = match command {
            Command::Move { .. } if actor.free_steps > 0 => 0,
            _ => rules.action_cost(kind).unwrap_or_default(),
        };
        actions.push(Action {
            kind,
            cell: ActionCell {
                x: cell.x,
                y: cell.y,
            },
            target,
            ap_cost,
            route_steps: route_steps(cell),
        });
    }
    let request = NeuralRequest {
        event: "decision",
        game,
        observation,
        actions,
        actor_route_steps: route_steps(actor.cell),
        forced,
    };
    Ok((request, order))
}

/// The selected canonical index, with a behavior probability only for sampled rollouts.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NeuralReply {
    selected: usize,
    log_probability: Option<f64>,
}

impl NeuralReply {
    /// Return the index into the canonical wire shortlist.
    #[must_use]
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Map the selected index back to the rule engine's candidate order.
    pub fn original_index(&self, order: &[usize]) -> Result<usize> {
        order
            .get(self.selected)
            .copied()
            .context("worker chose an illegal index")
    }

    /// Validate a greedy reply and map the selection back to the original candidate order.
    pub fn greedy_index(&self, order: &[usize]) -> Result<usize> {
        ensure!(
            self.log_probability.is_none(),
            "greedy worker returned a sampled-action log probability"
        );
        self.original_index(order)
    }

    /// Validate the behavior log probability reported by a sampled training rollout.
    pub fn sampled_log_probability(&self) -> Result<f64> {
        self.log_probability
            .filter(|value| value.is_finite() && *value <= 1e-7)
            .context("worker omitted a valid sampled-action log probability")
    }
}

#[cfg(test)]
mod tests {
    use super::NeuralReply;

    #[test]
    fn neural_reply_resolves_only_eligible_greedy_choices() {
        let reply: NeuralReply = serde_json::from_str(r#"{"selected":0}"#).unwrap();
        assert_eq!(reply.greedy_index(&[2, 0, 1]).unwrap(), 2);
        assert!(reply.greedy_index(&[]).is_err());
        let sampled: NeuralReply =
            serde_json::from_str(r#"{"selected":1,"log_probability":-0.5}"#).unwrap();
        assert!(sampled.greedy_index(&[2, 0, 1]).is_err());
        assert_eq!(sampled.original_index(&[2, 0, 1]).unwrap(), 0);
        assert_eq!(sampled.sampled_log_probability().unwrap(), -0.5);
        assert!(reply.sampled_log_probability().is_err());
    }
}
