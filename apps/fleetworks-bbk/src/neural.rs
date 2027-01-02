//! CPU-only Classic V4 student. The caller still submits the selected command
//! to the authoritative engine. Neither planner scores nor rank are features.
use std::sync::LazyLock;

use fleetworks_bbk_contracts::{Cell, Command, GameMode, UnitKind, RULESET_V4};
use fleetworks_bbk_engine::{
    observed_policy::{observes_target, route_distances, PrimitiveCandidate},
    perspective::UnitObservation,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Network {
    version: u8,
    teacher_sha256: String,
    hidden: [[f32; 22]; 24],
    bias: [f32; 24],
    output: [f32; 24],
    intercept: f32,
}

static MODEL: LazyLock<Option<Network>> = LazyLock::new(|| {
    let model: Network = serde_json::from_slice(include_bytes!("neural-v1.json")).ok()?;
    (model.version == 1
        && model.teacher_sha256.len() == 64
        && model.teacher_sha256.bytes().all(|c| c.is_ascii_hexdigit()))
    .then_some(model)
});

impl Network {
    fn score(&self, input: [f32; 22]) -> Option<f32> {
        let mut score = self.intercept;
        for (i, weights) in self.hidden.iter().enumerate() {
            let hidden = self.bias[i] + weights.iter().zip(input).map(|(w, x)| w * x).sum::<f32>();
            score += self.output[i] * hidden.max(0.);
        }
        score.is_finite().then_some(score)
    }
}

pub fn scores(
    observation: &UnitObservation,
    candidates: &[PrimitiveCandidate],
) -> Option<Vec<f32>> {
    if observation.ruleset != RULESET_V4.version
        || observation.board.mode != GameMode::Classic
        || candidates.is_empty()
    {
        return None;
    }
    let model = MODEL.as_ref()?;
    let actor = &observation.unit;
    let tactics = crate::tactics::Tactics::new(observation);
    let routes = route_distances(observation)?;
    let distance = |cell: Cell| {
        routes
            .get(usize::from(cell.y) * usize::from(RULESET_V4.board_size) + usize::from(cell.x))
            .copied()
            .filter(|d| *d != u16::MAX)
    };
    let start = distance(actor.cell);
    let enemies = || {
        observation
            .units
            .iter()
            .filter(|u| u.alive && u.team != actor.team)
    };
    let flag = |value: bool| f32::from(u8::from(value));
    candidates
        .iter()
        .map(|candidate| {
            if !observes_target(observation, &candidate.command) {
                return None;
            }
            let (kind, cell) = match &candidate.command {
                Command::Move { to } => (0, *to),
                Command::Attack { target } => (1, enemies().find(|u| &u.id == target)?.cell),
                Command::PlantBomb { cell } => (2, *cell),
                Command::ThrowBomb { cell } => (3, *cell),
                Command::FieldOn => (4, actor.cell),
                Command::FieldOff => (5, actor.cell),
                Command::EndTurn => (6, actor.cell),
            };
            let route = distance(cell);
            let gain = start
                .zip(route)
                .map_or(0., |(s, r)| (f32::from(s) - f32::from(r)).clamp(-1., 1.));
            let target = enemies().find(|u| u.cell == cell);
            // Keep this order aligned with distill_classic.py::features.
            let mut x = [0.; 22];
            x[kind] = 1.;
            x[match actor.kind {
                UnitKind::Knight => 7,
                UnitKind::Bomber => 8,
                UnitKind::Banner => 9,
            }] = 1.;
            x[10..].copy_from_slice(&[
                f32::from(cell.x) - f32::from(actor.cell.x),
                f32::from(cell.y) - f32::from(actor.cell.y),
                gain,
                flag(route.is_some()),
                f32::from(route.unwrap_or_default()) / 14.,
                f32::from(actor.ap) / 5.,
                f32::from(actor.health) / 5.,
                flag(observation.bombs.iter().any(|b| b.cell == cell)),
                target.map_or(0., |u| f32::from(u.health) / 5.),
                target.map_or(0., |u| f32::from(u.shield) / 5.),
                flag(enemies().next().is_some()),
                flag(actor.free_steps > 0),
            ]);
            Some(tactics.adjust(model.score(x)?, &candidate.command))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_bomber_move_matches_python() {
        let x = [
            1.,
            0.,
            0.,
            0.,
            0.,
            0.,
            0.,
            0.,
            1.,
            0.,
            -1.,
            0.,
            1.,
            1.,
            5. / 14.,
            3. / 5.,
            1.,
            0.,
            0.,
            0.,
            0.,
            0.,
        ];
        let score = MODEL.as_ref().unwrap().score(x).unwrap();
        assert!((score - 3.083_379_5).abs() < 0.0001);
    }

    #[test]
    fn reversing_candidate_order_only_reverses_scores() {
        let frame = crate::game::Setup::new(true).start(17).unwrap();
        let actor = frame.state.active().unwrap();
        let view = fleetworks_bbk_engine::perspective::observe(&frame.state, &actor.id).unwrap();
        let mut candidates = fleetworks_bbk_engine::observed_policy::candidates(&view);
        let mut expected = scores(&view, &candidates).unwrap();
        assert!(expected.len() > 1);
        expected.reverse();
        candidates.reverse();
        assert_eq!(scores(&view, &candidates).unwrap(), expected);
        assert!(scores(&view, &[]).is_none());
    }
}
