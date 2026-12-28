//! A read-only projection of a completed check. Only typed action labels,
//! bounded model scores and coverage counts leave the Vigil broker.
use fleetworks_contracts::watch::{Action, Decision, InferenceReason};

use crate::cloud::Source;
use crate::telemetry::LiveDecision;

fn probability(millionths: u32) -> f64 {
    f64::from(millionths) / 1_000_000.
}

pub(super) fn project(id: u64, decision: &Decision) -> Option<LiveDecision> {
    let receipt = decision.inference.as_ref()?;
    let scores = receipt.scores.as_ref()?;
    let pair = scores.competition.as_ref()?;
    let leader = scores.top_action;
    let runner = pair.runner_up_action;
    let chosen = decision.selected;
    if receipt.version != 1
        || receipt.cutoff_id != id
        || decision.ranked.first() != Some(&chosen)
        || !decision.ranked.contains(&leader)
        || !decision.ranked.contains(&runner)
        || leader == runner
        || scores.confidence_millionths > 1_000_000
        || pair.runner_up_confidence_millionths > scores.confidence_millionths
        || pair.wait_confidence_millionths > scores.confidence_millionths
        || scores.threshold_millionths > 1_000_000
    {
        return None;
    }
    // The rule ran before rounding to millionths. Use its recorded outcome
    // even when the displayed confidence and threshold round to the same value.
    let outcome = match receipt.reason {
        InferenceReason::LowConfidence if chosen == Action::Wait => {
            "Confidence fell below the cutoff. Vigil waited for more evidence.".into()
        }
        InferenceReason::ModelWait if chosen == leader && chosen == Action::Wait => {
            "The model preferred to wait and met the cutoff.".into()
        }
        InferenceReason::ModelSelected if chosen == leader && chosen != Action::Wait => {
            format!("Vigil ran the local check “{}”.", chosen.label())
        }
        _ => return None,
    };
    let first = probability(scores.confidence_millionths);
    let second = probability(pair.runner_up_confidence_millionths);
    // A low-confidence fallback may promote a third or fourth choice. In that
    // case the comparison is leader versus Wait. Name the actual runner-up too.
    let revised = chosen != leader;
    let (other, value) = if revised {
        (chosen, probability(pair.wait_confidence_millionths))
    } else {
        (runner, second)
    };
    Some(LiveDecision {
        source: Source::Vigil,
        task: "Vigil",
        options: [leader.label().into(), other.label().into()],
        before: Some([first, value]),
        after: None,
        initial: Some(0),
        winner: usize::from(revised),
        story: [
            format!("“{}” ranked first at {:.2}%.", leader.label(), first * 100.),
            format!(
                "“{}” ranked second at {:.2}%.",
                runner.label(),
                second * 100.
            ),
            outcome,
        ],
        influence: format!(
            "The model used {} earlier observations. The confidence cutoff was {:.2}%.",
            receipt.coverage.retained,
            probability(scores.threshold_millionths) * 100.
        ),
    })
}
