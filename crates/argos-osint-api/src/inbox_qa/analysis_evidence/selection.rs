//! Bounded explanations of an exploration's saved selection receipt.

use std::fmt::Write;

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::SelectionFunnel;
use fleetworks_contracts::analysis::SelectionProducer;
use fleetworks_contracts::analysis::SelectionReceipt;
use fleetworks_contracts::analysis::SelectionStage;

use fleetworks_contracts::analysis::OPERATOR_SELECTED_EXPLORATION_POLICY;

use crate::inbox_qa::question::ProductTopic;

pub(in crate::inbox_qa) const UNAVAILABLE: &str =
    "Saved Studio selection evidence is unavailable for this job.";

/// Use only the typed receipt and bounded, saved exploration facts. Free text
/// in the exploration, raw input fields and model artifact strings stay private.
pub(in crate::inbox_qa) fn explanation(
    exploration: &AnalysisExploration,
    job_id: &str,
    topic: ProductTopic,
) -> Option<String> {
    if exploration.run.job_id != job_id {
        return None;
    }
    let context = &exploration.context;
    let lens = exploration.run.lens;
    if !context.eligible_lenses.contains(&lens) {
        return None;
    }
    // An explicit continuation records the operator policy and parent job,
    // without ranking candidates or copying a previous selection receipt.
    if context.policy_version == OPERATOR_SELECTED_EXPLORATION_POLICY {
        let parent = context.previous_job_id.as_deref()?.trim();
        if parent.is_empty()
            || parent == job_id
            || context.selection_receipt.is_some()
            || context.eligible_lenses.first() != Some(&lens)
        {
            return None;
        }
        let mut text = format!("You chose {} from the eligible lenses.", lens.label());
        match topic {
            ProductTopic::Selection => text.push_str(" No model ranked this choice."),
            ProductTopic::Alternatives => append_alternatives(&mut text, exploration),
            _ => return None,
        }
        return Some(text);
    }
    let receipt = context.selection_receipt.as_ref()?;
    if receipt.schema_version != 1 {
        return None;
    }
    let funnel = validated_funnel(receipt, context.rows_profiled);
    let producer = match receipt.producer {
        SelectionProducer::NeuralPolicy => "The learned policy",
        SelectionProducer::DeterministicRule => "The rules",
        SelectionProducer::FindingsContinuation => "Verified findings from the earlier analysis",
        _ => return None,
    };
    let mut text = format!("{producer} selected {}.", lens.label());
    match topic {
        ProductTopic::Selection => {
            if receipt.producer == SelectionProducer::DeterministicRule {
                if let Some(reason) = fallback_reason(receipt.model_stage) {
                    let _ = write!(text, " {reason}");
                }
            }
            if let Some(funnel) = funnel {
                let _ = write!(
                    text,
                    " The profile sample held {} of {} rows.",
                    funnel.sample_count, context.rows_profiled
                );
            } else {
                text.push_str(" Selection coverage is unavailable.");
            }
        }
        ProductTopic::Alternatives => {
            append_alternatives(&mut text, exploration);
            if let Some(counts) = funnel.map(|funnel| funnel.counts) {
                if counts.configurations > 0 {
                    let _ = write!(
                        text,
                        " Plan validation accepted {} of {} proposals.",
                        counts.plans, counts.configurations
                    );
                }
                if counts.scores > 0 {
                    let _ = write!(
                        text,
                        " {} of {} scored plans cleared the cutoff.",
                        counts.above_threshold, counts.scores
                    );
                }
            }
            text.push_str(" Individual candidate rejection reasons are unavailable.");
        }
        _ => return None,
    }
    Some(text)
}

fn append_alternatives(text: &mut String, exploration: &AnalysisExploration) {
    let mut lenses = Vec::new();
    for alternative in &exploration.context.eligible_lenses {
        let label = alternative.label();
        if *alternative != exploration.run.lens && !lenses.contains(&label) {
            lenses.push(label);
        }
        if lenses.len() == 2 {
            break;
        }
    }
    if lenses.is_empty() {
        text.push_str(" The analysis lists no other eligible lenses.");
    } else {
        let _ = write!(
            text,
            " Other eligible lenses include {}.",
            lenses.join(" and ")
        );
    }
}

fn validated_funnel(receipt: &SelectionReceipt, rows_profiled: u64) -> Option<&SelectionFunnel> {
    let funnel = receipt.model_funnel.as_ref()?;
    let counts = funnel.counts;
    (funnel.sample_count > 0
        && funnel.sample_count as u64 <= rows_profiled
        && counts.above_threshold <= counts.scores
        && counts.scores <= counts.score_calls
        && counts.score_calls <= counts.observations
        && counts.observations <= counts.plans
        && counts.plans <= counts.configurations)
        .then_some(funnel)
}

fn fallback_reason(stage: Option<SelectionStage>) -> Option<&'static str> {
    match stage? {
        SelectionStage::ProfileIneligible => {
            Some("The profile was ineligible for learned ranking.")
        }
        SelectionStage::ModelUnavailable => Some("The ranking model was unavailable."),
        SelectionStage::NoConfiguration => {
            Some("Learned ranking found no candidate configuration.")
        }
        SelectionStage::AllPlansRejected => {
            Some("Plan validation rejected every ranking proposal.")
        }
        SelectionStage::NoValidObservation => Some("The ranker produced no valid score."),
        SelectionStage::AllScoresBelowThreshold => Some("No ranking score cleared the cutoff."),
        SelectionStage::Error => Some("Learned ranking ended with an error."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::{
        AnalysisRun, AnalysisScope, DatasetKey, ExplorationContext, Lens, RunMode, SelectionCounts,
    };

    use super::*;

    fn exploration() -> AnalysisExploration {
        let run = AnalysisRun::new(
            "selected-job".into(),
            AnalysisScope::new(
                DatasetKey::Csv {
                    id: "private-csv-id".into(),
                },
                "private-revision".into(),
            ),
            Lens::ChangeInvestigation,
            RunMode::Continue,
        );
        let mut context = ExplorationContext::new(
            "private file title".into(),
            "private-profile-job".into(),
            vec![],
            400,
            vec![
                Lens::ChangeInvestigation,
                Lens::EntityLinkReview,
                Lens::Spectrum,
            ],
            "private selection reason".into(),
        );
        context.policy_version = "private policy version".into();
        let mut receipt = SelectionReceipt::new(SelectionProducer::DeterministicRule);
        receipt.model_stage = Some(SelectionStage::AllScoresBelowThreshold);
        receipt.used_model = Some("private artifact identity".into());
        receipt.model_funnel = Some(SelectionFunnel::new(
            SelectionCounts {
                configurations: 4,
                plans: 2,
                observations: 2,
                score_calls: 2,
                scores: 2,
                above_threshold: 0,
            },
            256,
            "private sample scheme".into(),
        ));
        context.selection_receipt = Some(receipt);
        AnalysisExploration::new(run, context)
    }

    #[test]
    fn only_the_exact_saved_job_supplies_a_selection_receipt() {
        let mut saved = exploration();
        assert_eq!(
            explanation(&saved, "other-job", ProductTopic::Selection),
            None
        );
        let answer = explanation(&saved, "selected-job", ProductTopic::Selection).unwrap();
        assert!(answer.contains("The rules selected Change investigation."));
        assert!(answer.contains("No ranking score cleared the cutoff."));
        assert!(answer.contains("The profile sample held 256 of 400 rows."));
        assert!(!answer.contains("private"));
        saved.context.selection_receipt = None;
        assert_eq!(
            explanation(&saved, "selected-job", ProductTopic::Selection),
            None
        );
    }

    #[test]
    fn alternatives_report_recorded_eligibility_and_counts_without_inventing_rejections() {
        let mut saved = exploration();
        let answer = explanation(&saved, "selected-job", ProductTopic::Alternatives).unwrap();
        assert!(answer.contains(Lens::EntityLinkReview.label()));
        assert!(answer.contains(Lens::Spectrum.label()));
        assert!(answer.contains("Plan validation accepted 2 of 4 proposals."));
        assert!(answer.contains("0 of 2 scored plans cleared the cutoff."));
        assert!(answer.contains("Individual candidate rejection reasons are unavailable."));
        assert!(!answer.contains("private"));
        assert!(answer.split_whitespace().count() <= super::super::WORD_BUDGET);

        let funnel = saved
            .context
            .selection_receipt
            .as_mut()
            .unwrap()
            .model_funnel
            .as_mut()
            .unwrap();
        funnel.counts.scores = 9;
        let answer = explanation(&saved, "selected-job", ProductTopic::Alternatives).unwrap();
        assert!(!answer.contains("scored plans cleared the cutoff"));
    }

    #[test]
    fn explicit_selection_requires_matching_saved_continuation() {
        let mut saved = exploration();
        saved.context.policy_version = OPERATOR_SELECTED_EXPLORATION_POLICY.into();
        saved.context.previous_job_id = Some("private-parent".into());
        let selected =
            |s: &AnalysisExploration| explanation(s, "selected-job", ProductTopic::Selection);
        assert!(selected(&saved).is_none());
        saved.context.selection_receipt = None;
        assert_eq!(
            selected(&saved).unwrap(),
            "You chose Change investigation from the eligible lenses. No model ranked this choice."
        );
        let alternatives = explanation(&saved, "selected-job", ProductTopic::Alternatives).unwrap();
        assert!(alternatives.contains(Lens::Spectrum.label()));
        assert!(!alternatives.contains("private"));
        assert!(!alternatives.contains("cutoff"));
        assert!(explanation(&saved, "other", ProductTopic::Alternatives).is_none());
        for invalid in [None, Some(" ".into()), Some("selected-job".into())] {
            saved.context.previous_job_id = invalid;
            assert!(selected(&saved).is_none());
        }
        saved.context.previous_job_id = Some("private-parent".into());
        saved.context.eligible_lenses.swap(0, 1);
        assert!(selected(&saved).is_none());
    }
}
