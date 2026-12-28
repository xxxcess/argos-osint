//! Project a real shortlist to a pair of anonymous, observation-only options.
//! No game state, simulation, logging or transport belongs in this projection.
use fleetworks_bbk_contracts::telemetry::{Basis, Choice, Decision, Mode};
use fleetworks_bbk_contracts::{Command, GameMode};

use super::observed_policy::PrimitiveCandidate;
use super::planner::Plan;

/// Map the actual V4 objective. The separate target-search experiment supplies
/// its own mode because its observations share the Discovery encoding.
#[must_use]
pub fn mode(game: GameMode) -> Mode {
    match game {
        GameMode::Classic => Mode::Classic,
        GameMode::Control => Mode::Control,
        GameMode::Discovery => Mode::Discovery,
    }
}

/// Retain the action class only. Never publish targets, cells or receipt text.
#[must_use]
pub fn choice(command: &Command) -> Choice {
    match command {
        Command::Move { .. } => Choice::Move,
        Command::Attack { .. } => Choice::Attack,
        Command::PlantBomb { .. } => Choice::Plant,
        Command::ThrowBomb { .. } => Choice::Throw,
        Command::FieldOn => Choice::Field,
        Command::FieldOff => Choice::Release,
        Command::EndTurn => Choice::EndTurn,
    }
}

fn ranked(
    mode: Mode,
    selected: usize,
    option: impl Fn(usize) -> Option<(Choice, i64)>,
) -> Option<Decision> {
    // Validation may skip more than one proposal. Keep the actual winner,
    // not necessarily the second-ranked alternative.
    let (first, left) = option(0)?;
    let (second, right) = option(selected.max(1))?;
    let rejected = selected != 0;
    let scores = [left as f64, right as f64];
    let decision = Decision {
        mode,
        options: [first, second],
        before: rejected.then_some(scores),
        after: (!rejected).then_some(scores),
        initial: rejected.then_some(0),
        winner: u8::from(rejected),
        basis: if rejected {
            Basis::Legality
        } else if left == right {
            Basis::TieBreak
        } else {
            Basis::Planner
        },
    };
    decision.is_valid().then_some(decision)
}

/// Compare the planner's preferred alternative with the accepted primitive
/// or runner-up. Singletons have no competing alternative.
#[must_use]
pub fn planner(
    game: GameMode,
    candidates: &[PrimitiveCandidate],
    selected: usize,
) -> Option<Decision> {
    ranked(mode(game), selected, |index| {
        let candidate = candidates.get(index)?;
        Some((choice(&candidate.command), candidate.score))
    })
}

/// Project the recorded V1–V3 planner's belief-based routes. Scores apply
/// to whole routes, so describe the competing options as routes.
#[must_use]
pub fn legacy(plans: &[Plan], selected: usize) -> Option<Decision> {
    ranked(Mode::Classic, selected, |index| {
        let plan = plans.get(index)?;
        let option = match plan.commands.first()? {
            Command::EndTurn => Choice::EndTurn,
            _ => Choice::Route,
        };
        Some((option, plan.score))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_compares_original_leader_with_actual_winner_only() {
        let plans = [9, 5, 2].map(|score| Plan {
            commands: vec![Command::Attack {
                target: "private".into(),
            }],
            score,
        });
        let observed = legacy(&plans, 2).unwrap();
        assert_eq!(observed.options, [Choice::Route; 2]);
        assert_eq!(observed.before, Some([9., 2.]));
        assert_eq!(observed.after, None);
        assert_eq!(observed.initial, Some(0));
        assert_eq!(observed.winner, 1);
        assert_eq!(observed.basis, Basis::Legality);
        assert!(legacy(&plans[..1], 0).is_none());
        assert!(legacy(&plans, 3).is_none());
    }

    #[test]
    fn a_single_pass_has_no_invented_earlier_scores() {
        let d = ranked(Mode::Control, 0, |_| Some((Choice::Move, 12))).unwrap();
        assert_eq!(d.basis, Basis::TieBreak);
        assert_eq!(d.after, Some([12., 12.]));
        assert_eq!(d.initial, None);
        assert_eq!(d.before, None);
        assert_eq!(d.winner, 0);
    }
}
