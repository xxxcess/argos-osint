//! Classic V4 residual fitted against the local planner. Coefficients are in
//! student logit units. Only the visible observation can affect the adjustment.
use fleetworks_bbk_contracts::{Cell, Command, UnitKind};
use fleetworks_bbk_engine::perspective::UnitObservation;

pub(super) struct Tactics<'a> {
    view: &'a UnitObservation,
    nearest: Option<i32>,
}

fn distance(view: &UnitObservation, cell: Cell) -> Option<i32> {
    view.units
        .iter()
        .filter(|u| u.alive && u.team != view.unit.team)
        .map(|u| i32::from(u.cell.distance(cell)))
        .min()
}

impl<'a> Tactics<'a> {
    pub(super) fn new(view: &'a UnitObservation) -> Self {
        Self {
            view,
            nearest: distance(view, view.unit.cell),
        }
    }

    pub(super) fn adjust(&self, mut score: f32, command: &Command) -> f32 {
        let actor = &self.view.unit;
        let Some(d) = self.nearest else { return score };
        match *command {
            Command::Attack { .. } => score += 30.,
            Command::FieldOn if d <= 2 => score += 25.,
            Command::FieldOff if d <= 2 => score -= 25.,
            Command::ThrowBomb { .. } => score += 17.457518,
            Command::PlantBomb { .. } => score += 0.37465394,
            Command::Move { to } => {
                let next = distance(self.view, to).unwrap_or(d);
                let movement = match actor.kind {
                    UnitKind::Knight
                        if actor.attacks >= 2 || (actor.ap <= 1 && actor.free_steps == 0) =>
                    {
                        -16.771675
                    }
                    UnitKind::Knight if d > i32::from(actor.ap) + i32::from(actor.free_steps) => {
                        -8.961792
                    }
                    UnitKind::Knight => 3.1274626,
                    UnitKind::Bomber if actor.ap <= 3 => -17.238476,
                    UnitKind::Bomber => 12.598766,
                    UnitKind::Banner if actor.ap <= 3 => -7.373747,
                    UnitKind::Banner => 2.462666,
                };
                score += (d - next) as f32 * movement;
                if next <= 2
                    && self.view.units.iter().any(|u| {
                        u.alive
                            && u.team != actor.team
                            && u.kind == UnitKind::Banner
                            && u.cell.distance(to) <= 2
                    })
                {
                    score += 1.1969147;
                }
                if self.view.bombs.iter().any(|v| v.cell.distance(to) <= 1) {
                    score -= 12.;
                }
            }
            Command::EndTurn => {
                score += if actor.kind == UnitKind::Bomber {
                    -3.5927866
                } else {
                    5.590606
                }
            }
            _ => {}
        }
        score
    }
}

#[cfg(test)]
mod tests {
    use crate::game::{self, Input, Pilot, Setup};
    use fleetworks_bbk_contracts::Outcome;

    #[test]
    fn qualified_opening_matches_both_sides() -> anyhow::Result<()> {
        // This paired seed distinguishes the selected policy from the extra Bomber rules.
        for (side, expected) in [44, 43].into_iter().enumerate() {
            let mut setup = Setup::new(true);
            for slot in 0..3 {
                setup.set_pilot(0, slot, Pilot::Planner);
            }
            let mut state = setup.start(9_100_000)?.state;
            let mut calls = 0;
            while state.outcome.is_none() {
                assert!(state.revision < 3000);
                let neural = state.active_team.index() == side;
                let (frame, _) =
                    game::scored_transition(&state, state.revision, Input::Plan, neural)?;
                if neural {
                    assert!(frame.receipt.unwrap().starts_with("BBK neural net"));
                    calls += 1;
                }
                state = frame.state;
            }
            assert_eq!(calls, expected);
            assert!(matches!(state.outcome,Some(Outcome::Winner{team}) if team.index()==side));
        }
        Ok(())
    }
}
