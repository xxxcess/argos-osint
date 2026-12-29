//! Use only lens enums, measured scores and validated ordering. Source labels,
//! field roles, plan text and worker identifiers never enter the cloud.
use fleetworks_contracts::analysis::{
    AnalysisExploration, Lens, ProductBuildPlan, SelectionProducer, SelectionReceipt,
    SelectionStage, OPERATOR_SELECTED_EXPLORATION_POLICY,
};
use fleetworks_contracts::evidence::LensComparison;

use crate::cloud::Source;
use crate::telemetry::LiveDecision;

use super::Progress;

fn comparison(receipt: &SelectionReceipt) -> Option<LensComparison> {
    receipt
        .evidence
        .as_ref()?
        .lens_comparison
        .as_deref()
        .copied()
}

fn model(selected: Lens, receipt: &SelectionReceipt, task: &'static str) -> Option<LiveDecision> {
    let learned = receipt.producer == SelectionProducer::NeuralPolicy
        && receipt.model_stage == Some(SelectionStage::Selected);
    let (options, scores, winner, influence) = match comparison(receipt)? {
        LensComparison::Scored {
            selected: top,
            rival,
            logits_micros,
        } if learned && selected == top && logits_micros[0] >= logits_micros[1] => {
            let labels = if top == rival {
                [format!("{} A", top.label()), format!("{} B", rival.label())]
            } else {
                [top.label().into(), rival.label().into()]
            };
            (
                labels,
                logits_micros,
                0,
                "Both proposals passed their cutoffs. The selector kept the first ranked plan.",
            )
        }
        LensComparison::Threshold {
            candidate,
            logit_micros,
            cutoff_micros,
        } => {
            let fallback = receipt.producer == SelectionProducer::DeterministicRule
                && receipt.model_stage == Some(SelectionStage::AllScoresBelowThreshold);
            if !(learned && candidate == selected && logit_micros >= cutoff_micros
                || fallback && logit_micros <= cutoff_micros)
            {
                return None;
            }
            let reason = if fallback {
                "No model proposal cleared its cutoff. A validated rule supplied the plan."
            } else {
                "This proposal cleared its cutoff. No other proposal qualified."
            };
            (
                [candidate.label().into(), "Model cutoff".into()],
                [logit_micros, cutoff_micros],
                usize::from(fallback),
                reason,
            )
        }
        _ => return None,
    };
    Some(LiveDecision {
        source: Source::Studio,
        task,
        options,
        before: None,
        after: Some(scores.map(|s| s as f64 / 1_000_000.0)),
        initial: None,
        winner,
        story: [
            "Studio validated configurations against the current profile.".into(),
            "The selector compared model logits with the required cutoffs.".into(),
            format!("Studio selected {}.", selected.label()),
        ],
        influence: influence.into(),
    })
}

fn exploration(snapshot: &AnalysisExploration) -> Option<LiveDecision> {
    let context = &snapshot.context;
    let selected = snapshot.run.lens;
    if context.eligible_lenses.first() != Some(&selected) {
        return None;
    }
    let receipt = context.selection_receipt.as_ref();
    if let Some(decision) = receipt.and_then(|r| model(selected, r, "Studio · Lens selection")) {
        return Some(decision);
    }
    let other = *context
        .eligible_lenses
        .iter()
        .find(|&&lens| lens != selected)?;
    let manual = context.policy_version == OPERATOR_SELECTED_EXPLORATION_POLICY;
    let mut first = None;
    let reason = if manual {
        "The operator chose an eligible lens. No model score was used for this selection."
    } else {
        match receipt?.producer {
            SelectionProducer::FindingsContinuation => {
                if let Some(LensComparison::Finding { first_rule }) = receipt.and_then(comparison) {
                    if first_rule == selected || first_rule == other {
                        first = Some(first_rule);
                    }
                }
                match first {
                    Some(lens) if lens != selected => {
                        "A prior finding moved another validated lens ahead of the first rule plan."
                    }
                    Some(_) => "A prior finding supported the first rule plan.",
                    None => {
                        "A prior finding guided the selection. The original order is unavailable."
                    }
                }
            }
            SelectionProducer::DeterministicRule => {
                "A validated rule supplied the lens. No comparable scores were recorded."
            }
            SelectionProducer::NeuralPolicy => {
                "The model selected the lens. The receipt contains no comparable scores."
            }
            _ => return None,
        }
    };
    let changed = first == Some(other);
    let options = if changed {
        [other, selected]
    } else {
        [selected, other]
    };
    Some(LiveDecision {
        source: Source::Studio,
        task: if manual {
            "Studio · Operator choice"
        } else {
            "Studio · Lens selection"
        },
        options: options.map(|lens| lens.label().to_owned()),
        before: None,
        after: None,
        initial: first.map(|_| 0),
        winner: usize::from(changed),
        story: [
            "Studio checked which lenses were available for the next step.".into(),
            format!(
                "{} and {} were both available.",
                options[0].label(),
                options[1].label()
            ),
            format!("{} was admitted for this run.", selected.label()),
        ],
        influence: reason.into(),
    })
}

impl Progress {
    pub(in crate::analysis) fn recommendation(
        &mut self,
        plan: &ProductBuildPlan,
    ) -> Option<LiveDecision> {
        let id = &plan.config.profile_job_id;
        if self.recommended.contains(id) {
            return None;
        }
        let result = model(
            plan.config.lens,
            plan.selection_receipt.as_ref()?,
            "Studio · Recommendation",
        )?;
        if self.recommended.len() >= 64 {
            self.recommended.pop_front();
        }
        self.recommended.push_back(id.clone());
        Some(result)
    }

    pub(in crate::analysis) fn selection(
        &mut self,
        snapshot: &AnalysisExploration,
        submitted: bool,
        awaiting_roadmap: bool,
    ) -> Option<LiveDecision> {
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.id == snapshot.run.job_id)?;
        // The initial submission can omit evidence. Its authorized roadmap
        // refresh may arrive after completion. Never enroll restored results.
        job.selection_pending |= submitted || crate::analysis::active(&snapshot.run);
        if !job.selection_pending || job.selection_shown || awaiting_roadmap {
            return None;
        }
        let decision = exploration(snapshot)?;
        job.selection_shown = true;
        Some(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::{
        AnalysisRun, AnalysisScope, DatasetKey, ExplorationContext, ProductBuildConfig,
        ProductBuildCoverage, RunMode, RunStatus,
    };
    use fleetworks_contracts::evidence::{
        EvidenceCoverage, EvidenceCutoff, EvidenceMetadata, EvidenceProducer,
    };

    fn snapshot() -> AnalysisExploration {
        let mut run = AnalysisRun::new(
            "private-job".into(),
            AnalysisScope::new(DatasetKey::Actors, "private-revision".into()),
            Lens::Sentinel,
            RunMode::Continue,
        );
        run.status = RunStatus::Running;
        AnalysisExploration::new(
            run,
            ExplorationContext::new(
                "private-source".into(),
                "private-profile".into(),
                vec![],
                20,
                vec![Lens::Sentinel, Lens::Spectrum],
                "private-selection".into(),
            ),
        )
    }

    fn receipt(producer: SelectionProducer, comparison: LensComparison) -> SelectionReceipt {
        let mut evidence = EvidenceMetadata::new(
            "private-schema",
            EvidenceProducer::Model,
            EvidenceCutoff::new(0, 0),
            EvidenceCoverage::new(0, 0, 0, 0),
        );
        evidence.lens_comparison = Some(Box::new(comparison));
        let mut receipt = SelectionReceipt::new(producer);
        receipt.evidence = Some(evidence);
        receipt
    }

    #[test]
    fn finding_requires_original_order_to_show_a_change_and_ignores_history() {
        let mut snapshot = snapshot();
        snapshot.context.selection_receipt = Some(receipt(
            SelectionProducer::FindingsContinuation,
            LensComparison::Finding {
                first_rule: Lens::Spectrum,
            },
        ));
        let mut progress = Progress::default();
        snapshot.run.status = RunStatus::Completed;
        progress.changes(&snapshot.run, false, |_, _, _| {});
        assert!(progress.selection(&snapshot, false, false).is_none());
        progress.changes(&snapshot.run, true, |_, _, _| {});
        assert!(progress.selection(&snapshot, true, true).is_none());
        let event = progress.selection(&snapshot, false, false).unwrap();
        assert_eq!(event.initial, Some(0));
        assert_eq!(event.winner, 1);
        assert_eq!(event.options, ["Spectrum", "Sentinel"]);
        assert!(event.after.is_none());
        assert!(event.is_valid());
        assert!(!format!("{event:?}").contains("private"));
        assert!(progress.selection(&snapshot, true, false).is_none());
        snapshot
            .context
            .selection_receipt
            .as_mut()
            .unwrap()
            .evidence = None;
        assert_eq!(exploration(&snapshot).unwrap().initial, None);
    }

    #[test]
    fn operator_selection_has_no_generated_scores_or_previous_winner() {
        let mut snapshot = snapshot();
        snapshot.context.policy_version = OPERATOR_SELECTED_EXPLORATION_POLICY.to_owned();
        let event = exploration(&snapshot).unwrap();
        assert!(event.is_valid());
        assert!(event.before.is_none() && event.after.is_none() && event.initial.is_none());
        assert_eq!(event.options[event.winner], "Sentinel");
        snapshot.context.eligible_lenses.truncate(1);
        assert!(exploration(&snapshot).is_none());
    }

    #[test]
    fn recommendation_emits_once_for_anonymous_same_lens_configurations() {
        let scope = snapshot().run.scope;
        let mut plan = ProductBuildPlan::new(
            ProductBuildConfig::new(
                scope,
                Lens::Sentinel,
                RunMode::Continue,
                "private-profile".into(),
            ),
            ProductBuildCoverage::new(100, true, 100, 100),
        );
        let mut model = receipt(
            SelectionProducer::NeuralPolicy,
            LensComparison::Scored {
                selected: Lens::Sentinel,
                rival: Lens::Sentinel,
                logits_micros: [750_000, -500_000],
            },
        );
        model.model_stage = Some(SelectionStage::Selected);
        plan.selection_receipt = Some(model);
        let mut progress = Progress::default();
        let event = progress.recommendation(&plan).unwrap();
        assert!(event.is_valid());
        assert_eq!(event.after, Some([0.75, -0.5]));
        assert_eq!(event.initial, None);
        assert!(!format!("{event:?}").contains("private"));
        assert!(progress.recommendation(&plan).is_none());
    }

    #[test]
    fn fallback_uses_cutoff_without_scoring_the_rule() {
        let mut snapshot = snapshot();
        let mut model = receipt(
            SelectionProducer::DeterministicRule,
            LensComparison::Threshold {
                candidate: Lens::EntityLinkReview,
                logit_micros: -50_000,
                cutoff_micros: 20_000,
            },
        );
        model.model_stage = Some(SelectionStage::AllScoresBelowThreshold);
        snapshot.context.selection_receipt = Some(model);
        let event = exploration(&snapshot).unwrap();
        assert_eq!(event.after, Some([-0.05, 0.02]));
        assert_eq!(event.options[event.winner], "Model cutoff");
        assert!(event.story[2].contains("Sentinel"));
        assert!(event.is_valid());
    }
}
