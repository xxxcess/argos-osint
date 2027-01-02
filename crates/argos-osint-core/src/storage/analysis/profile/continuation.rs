//! Deterministic follow-ups over the last authorized, published exploration.

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildPlan;
use fleetworks_contracts::analysis::SelectionCounts;
use fleetworks_contracts::analysis::SelectionFunnel;
use fleetworks_contracts::analysis::SelectionProducer;
use fleetworks_contracts::analysis::SelectionReceipt;
use fleetworks_contracts::analysis::SelectionStage;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::OPERATOR_SELECTED_EXPLORATION_POLICY;
use fleetworks_contracts::evidence::LensComparison;

use anyhow::Result;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ExplorationContext;
use fleetworks_contracts::analysis::ProductBuildConfig;
use fleetworks_contracts::analysis::RunMode;

use super::eligibility::ColumnFacts;
use super::recommendation;
use super::Checkpoint;
use crate::analysis::deep_sets::DeepSetsPolicy;
use crate::analysis::ProposalLimit;

const MAX_EXPLORATION_LENSES: usize = 3;

#[path = "roadmap.rs"]
mod roadmap;

pub(super) fn select_exploration(
    profile: Checkpoint,
    scope: &AnalysisScope,
    source_title: String,
    policy: Option<&DeepSetsPolicy>,
    proposals: ProposalLimit,
    previous: Option<&AnalysisExploration>,
) -> Result<Option<(ProductBuildPlan, ExplorationContext)>> {
    if previous.is_some_and(|prior| !can_use_profile(&profile, prior)) {
        return Ok(None);
    }
    let eligible = |lens| previous.is_none_or(|prior| is_unused_lens(prior, lens));
    let mut rules = rule_exploration(&profile, scope, eligible)?;
    let follow_up = previous.and_then(|prior| prefer(prior, &rules));
    // A finding can reorder already validated plans, never admit a new one.
    let (ranked, mut receipt, comparison) = if let Some((index, _)) = follow_up {
        let receipt = selection_receipt(&profile, policy, SelectionProducer::FindingsContinuation);
        let order = (rules.len() > 1).then(|| LensComparison::Finding {
            first_rule: rules[0].config.lens,
        });
        (Some((rules.remove(index), Vec::new())), receipt, order)
    } else {
        rank_product(&profile, policy, proposals, eligible)?
    };
    let (selected, ranked_lenses) = if let Some(ranked) = ranked {
        ranked
    } else if rules.is_empty() {
        return Ok(None);
    } else {
        (rules.remove(0), Vec::new())
    };
    let mut alternatives = ranked_lenses;
    alternatives.extend(rules.iter().map(|plan| plan.config.lens));
    // Neural ordering can admit another lens through a different validated
    // configuration. Present the actual plan that an explicit choice will use.
    let missing = |lens| {
        lens != selected.config.lens
            && alternatives.contains(&lens)
            && !rules.iter().any(|plan| plan.config.lens == lens)
    };
    if alternatives.iter().copied().any(missing) {
        let additional = recommendation::validated_candidates_with_options(
            &profile,
            enumeration_options(proposals),
            missing,
            None,
        )?;
        rules.extend(additional);
    }
    let reason = follow_up.map_or_else(|| selected.reason.clone(), |(_, why)| why.to_owned());
    attach_evidence(&profile, &selected, &mut receipt, comparison);
    let mut exploration = selection_context(
        profile,
        source_title,
        &selected,
        alternatives,
        &rules,
        reason,
        previous,
    );
    if follow_up.is_some() {
        exploration.policy_version = "findings-based-v1".to_owned();
    } else if receipt.producer == SelectionProducer::NeuralPolicy {
        if let Some(identity) = &receipt.used_model {
            exploration.policy_version.clone_from(identity);
        }
    }
    exploration.selection_receipt = Some(receipt);
    Ok(Some((selected, exploration)))
}

pub(super) fn select_explicit_lens(
    profile: Checkpoint,
    scope: &AnalysisScope,
    prior: &AnalysisExploration,
    proposals: ProposalLimit,
    lens: Lens,
) -> Result<Option<(ProductBuildPlan, ExplorationContext)>> {
    if !can_use_profile(&profile, prior) || !is_unused_lens(prior, lens) {
        return Ok(None);
    }
    let eligible = |lens| is_unused_lens(prior, lens);
    let mut plans = rule_exploration(&profile, scope, eligible)?;
    // A lens admitted through a bounded alternative configuration need not
    // have a rule plan. Validate those same candidates without scoring lenses.
    let additional = recommendation::validated_candidates_with_options(
        &profile,
        enumeration_options(proposals),
        |lens| eligible(lens) && !plans.iter().any(|plan| plan.config.lens == lens),
        None,
    )?;
    plans.extend(additional);
    let Some(index) = plans.iter().position(|plan| plan.config.lens == lens) else {
        return Ok(None);
    };
    let selected = plans.remove(index);
    let alternatives = prior
        .context
        .eligible_lenses
        .iter()
        .copied()
        .filter(|lens| plans.iter().any(|plan| plan.config.lens == *lens));
    let mut context = selection_context(
        profile,
        prior.context.source_title.clone(),
        &selected,
        alternatives,
        &plans,
        "The operator selected this eligible lens.".to_owned(),
        Some(prior),
    );
    context.policy_version = OPERATOR_SELECTED_EXPLORATION_POLICY.to_owned();
    Ok(Some((selected, context)))
}

fn can_use_profile(profile: &Checkpoint, prior: &AnalysisExploration) -> bool {
    profile.job_id == prior.context.profile_job_id
        && profile.scope.dataset == prior.run.scope.dataset
        && profile.scope.revision == prior.run.scope.revision
        && prior.can_advance()
}

fn is_unused_lens(prior: &AnalysisExploration, lens: Lens) -> bool {
    lens != prior.run.lens && prior.context.eligible_lenses.contains(&lens)
}

fn selection_context(
    profile: Checkpoint,
    source_title: String,
    selected: &ProductBuildPlan,
    alternatives: impl IntoIterator<Item = Lens>,
    plans: &[ProductBuildPlan],
    reason: String,
    previous: Option<&AnalysisExploration>,
) -> ExplorationContext {
    let mut eligible_lenses = vec![selected.config.lens];
    for lens in alternatives {
        if !eligible_lenses.contains(&lens) {
            eligible_lenses.push(lens);
        }
    }
    eligible_lenses.truncate(MAX_EXPLORATION_LENSES);
    let admission = fleetworks_contracts::adaptive::Admission {
        schema: 1,
        domain: fleetworks_contracts::adaptive::Domain::Workstation,
        revision: Some(profile.scope.revision.clone()),
        arrival_cutoff: None,
        event_cutoff_ms: None,
        eligible: eligible_lenses
            .iter()
            .map(|lens| lens.id().to_owned())
            .collect(),
        support: profile.rows_profiled,
        // This admission authorizes one staged lens, not the whole roadmap.
        work_units: 1,
    };
    let mut context = ExplorationContext::new(
        source_title,
        profile.job_id.clone(),
        profile.columns.iter().map(ColumnFacts::view).collect(),
        profile.rows_profiled,
        eligible_lenses,
        reason,
    );
    context.admission = Some(admission);
    let mut roadmap = roadmap::build(&profile, &context, selected, plans, previous);
    if let Some(distributions) = profile.distributions {
        distributions.attach(&mut context);
    }
    roadmap::attach_numeric(&context, &mut roadmap, profile.total_rows);
    context.roadmap = Some(roadmap);
    context.previous_job_id = previous.map(|prior| prior.run.job_id.clone());
    context
}

fn enumeration_options(proposals: ProposalLimit) -> recommendation::EnumerationOptions {
    match proposals {
        ProposalLimit::One => recommendation::EnumerationOptions::BASELINE_K1,
        ProposalLimit::Three => recommendation::EnumerationOptions::BOUNDED_K3,
    }
}

fn selection_receipt(
    profile: &Checkpoint,
    policy: Option<&DeepSetsPolicy>,
    producer: SelectionProducer,
) -> SelectionReceipt {
    let mut receipt = SelectionReceipt::new(producer);
    receipt.model = policy.map(|policy| policy.profile_activation(profile.rows_profiled).clone());
    receipt
}

pub(super) fn attach_evidence(
    profile: &Checkpoint,
    plan: &ProductBuildPlan,
    receipt: &mut SelectionReceipt,
    comparison: Option<LensComparison>,
) {
    let mut evidence = roadmap::selection_evidence(plan, profile, receipt);
    evidence.lens_comparison = comparison.map(Box::new);
    receipt.evidence = Some(evidence);
}

type RankedProduct = Option<(ProductBuildPlan, Vec<Lens>)>;

pub(super) fn rank_product(
    profile: &Checkpoint,
    policy: Option<&DeepSetsPolicy>,
    proposals: ProposalLimit,
    eligible: impl Fn(Lens) -> bool,
) -> Result<(RankedProduct, SelectionReceipt, Option<LensComparison>)> {
    let mut receipt = selection_receipt(profile, policy, SelectionProducer::DeterministicRule);
    let Some(policy) = policy.filter(|policy| {
        policy
            .profile_activation(profile.rows_profiled)
            .loaded
            .is_some()
    }) else {
        receipt.model_stage = Some(SelectionStage::ModelUnavailable);
        return Ok((None, receipt, None));
    };
    let mut diagnostics = recommendation::SelectionDiagnostics::default();
    let ranked = recommendation::model_ranked_with_options(
        profile,
        policy,
        enumeration_options(proposals),
        eligible,
        Some(&mut diagnostics),
    );
    super::trace_candidate_selection(profile, &diagnostics);
    let ranked = ranked?;
    if ranked.is_some() {
        receipt.producer = SelectionProducer::NeuralPolicy;
    }
    let comparison = diagnostics.comparison();
    receipt.model_stage = Some(diagnostics.stage);
    receipt.used_model = diagnostics.used_model;
    if let (Some(used), Some(activation)) = (&receipt.used_model, &receipt.model) {
        if activation.loaded.as_ref() == Some(used) {
            receipt
                .used_model_digest
                .clone_from(&activation.loaded_digest);
        }
    }
    receipt.model_funnel = Some(SelectionFunnel::new(
        SelectionCounts {
            configurations: diagnostics.configurations,
            plans: diagnostics.plans,
            observations: diagnostics.observations,
            score_calls: diagnostics.score_calls,
            scores: diagnostics.scores,
            above_threshold: diagnostics.above_threshold,
        },
        diagnostics.sample_count,
        recommendation::SelectionDiagnostics::SAMPLE_ID_SCHEME.to_owned(),
    ));
    // Preserve the neural threshold trace when a statistical rule supplies the plan.
    let ranked = ranked.or_else(|| diagnostics.change_fallback.map(|plan| (plan, Vec::new())));
    Ok((ranked, receipt, comparison))
}

fn rule_exploration(
    profile: &Checkpoint,
    scope: &AnalysisScope,
    eligible: impl Fn(Lens) -> bool,
) -> Result<Vec<ProductBuildPlan>> {
    let mut plans = Vec::new();
    if let Some(recommended) = recommendation::suggest(profile)? {
        if eligible(recommended.config.lens) {
            plans.push(recommended);
        }
    }
    for config in recommendation::combined_configs(profile).filter(|config| eligible(config.lens)) {
        if plans.iter().any(|plan| plan.config.lens == config.lens) {
            continue;
        }
        if let Ok(plan) = recommendation::plan(profile, config)? {
            plans.push(plan);
        }
    }
    for lens in [Lens::Sentinel, Lens::Spectrum] {
        if !eligible(lens) || plans.iter().any(|plan| plan.config.lens == lens) {
            continue;
        }
        let config = ProductBuildConfig::new(
            scope.clone(),
            lens,
            RunMode::Continue,
            profile.job_id.clone(),
        );
        if let Ok(plan) = recommendation::plan(profile, config)? {
            plans.push(plan);
        }
    }
    Ok(plans)
}

/// Return only a validated candidate index and a fixed explanation. Source
/// labels, free text, estimates and unverified results never become instructions.
fn prefer(
    previous: &AnalysisExploration,
    plans: &[ProductBuildPlan],
) -> Option<(usize, &'static str)> {
    let run = &previous.run;
    if !run.findings.iter().any(|finding| {
        finding.stage == Stage::Verify && finding.verification == Verification::Verified
    }) {
        return None;
    }
    let next = |lens, reason| {
        plans
            .iter()
            .position(|plan| {
                let scope = &plan.config.scope;
                plan.config.lens == lens
                    && (!matches!(lens, Lens::ChangeInvestigation | Lens::Pulse)
                        || scope.target_field == run.scope.target_field
                            && scope.order_field == run.scope.order_field
                            && scope.group_field == run.scope.group_field)
            })
            .map(|index| (index, reason))
    };
    for finding in &run.findings {
        if finding.lens.is_some_and(|lens| lens != run.lens)
            || finding.denominator.unwrap_or_default() == 0
        {
            continue;
        }
        if finding.stage == Stage::Analyze
            && run.lens == Lens::EntityLinkReview
            && finding.verification == Verification::Inferred
            && matches!(&finding.data, Some(FindingData::Graph { edges, .. })
                if edges.iter().any(|edge| edge.kind == GraphEdgeKind::Candidate))
        {
            return next(Lens::Sentinel,
                "Candidate links remain unresolved. Check field quality before deciding whether the records match.");
        }
        if finding.verification != Verification::Observed {
            continue;
        }
        let Some(chart) = &finding.chart else {
            continue;
        };
        if finding.stage == Stage::Vet
            && chart.kind == ChartKind::Bars
            && chart.unit == "Missing (%)"
            && chart.marks.iter().any(|mark| {
                matches!((mark.count, mark.denominator),
                (Some(count), Some(total)) if count > 0 && count <= total)
            })
        {
            if let Some(choice) = next(Lens::Sentinel,
                "The previous check found missing values. Review data quality before interpreting differences.")
            {
                return Some(choice);
            }
        }
        if finding.stage != Stage::Analyze || run.scope.target_field.is_none() {
            continue;
        }
        match (run.lens, chart.kind) {
            (Lens::Pulse, ChartKind::Line) => match weekly_change(&chart.marks) {
                Some(true) => return next(Lens::ChangeInvestigation,
                    "Weekly means changed within a series. Compare within-group changes with shifts in group shares."),
                Some(false) => return next(Lens::Sentinel,
                    "The displayed adjacent weekly means match within each comparable series. Check the underlying data quality."),
                None => {}
            },
            (Lens::ChangeInvestigation, ChartKind::Paired) if chart.marks.iter().any(|mark| {
                mark.comparison.as_ref().is_some_and(|before| before != &mark.value)
            }) => return next(Lens::Pulse,
                "The previous comparison found a change in means. Inspect the same measure over time."),
            _ => {}
        }
    }
    None
}

/// Points are interleaved by group. Neither different groups nor a gap in
/// the weekly sequence establishes a week-to-week change.
fn weekly_change(marks: &[ChartMark]) -> Option<bool> {
    let mut comparable = None;
    for earlier in marks {
        let Some(later_position) = earlier.position.and_then(|value| value.checked_add(1)) else {
            continue;
        };
        for later in marks {
            if later.position == Some(later_position) && earlier.section == later.section {
                if earlier.value != later.value {
                    return Some(true);
                }
                comparable = Some(false);
            }
        }
    }
    comparable
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis;
    use fleetworks_contracts::analysis::AnalysisRow;
    use fleetworks_contracts::analysis::AnalysisRun;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::DatasetRef;
    use fleetworks_contracts::analysis::ExplorationContext;
    use fleetworks_contracts::analysis::PublishedProduct;
    use fleetworks_contracts::analysis::RunMode;
    use fleetworks_contracts::analysis::RunStatus;
    use fleetworks_contracts::analysis::StageStatus;

    // Swapping regional values in week two keeps all column marginals identical.
    fn published_pulse(swap: bool, blank: bool) -> (Checkpoint, AnalysisExploration) {
        let key = DatasetKey::Csv {
            id: "series".to_owned(),
        };
        let scope = AnalysisScope::new(key.clone(), "revision".to_owned());
        let dataset = DatasetRef::new(
            key,
            "Deliveries".to_owned(),
            scope.revision.clone(),
            vec!["date".to_owned(), "region".to_owned(), "minutes".to_owned()],
        );
        let mut profile = Checkpoint::new(scope.clone(), &dataset, "profile".to_owned());
        let mut rows = Vec::new();
        for i in 0..20 {
            let week = i / 10;
            let region = i % 2;
            let level = if swap && week == 1 {
                1 - region
            } else {
                region
            };
            let row = AnalysisRow::new(
                i.to_string(),
                vec![
                    Some(["2026-08-17", "2026-08-24"][week].to_owned()),
                    Some(["North", "South"][region].to_owned()),
                    (!(blank && i == 0)).then(|| ["50", "100"][level].to_owned()),
                ],
            );
            profile.joint_sample.observe(&mut profile.columns, &row);
            rows.push(row);
        }
        profile.rows_profiled = rows.len() as u64;
        profile.total_rows = Some(profile.rows_profiled);
        let plan = recommendation::suggest(&profile).unwrap().unwrap();
        assert_eq!(plan.config.lens, Lens::Pulse);
        let context = ExplorationContext::new(
            dataset.title.clone(),
            profile.job_id.clone(),
            Vec::new(),
            profile.rows_profiled,
            vec![Lens::Pulse, Lens::ChangeInvestigation, Lens::Sentinel],
            plan.reason,
        );
        let mut run = AnalysisRun::new(
            "prior".to_owned(),
            plan.config.scope,
            Lens::Pulse,
            RunMode::Continue,
        );
        for stage in Stage::ALL {
            let output = analysis::run_stage(
                stage,
                run.lens,
                &run.scope,
                &dataset,
                &rows,
                profile.total_rows,
                &run.findings,
            );
            assert_eq!(output.receipt.status, StageStatus::Complete, "{stage:?}");
            run.receipts.push(output.receipt);
            run.findings.extend(output.findings);
        }
        run.status = RunStatus::Completed;
        let mut prior = AnalysisExploration::new(run, context);
        prior.publication = Some(PublishedProduct::new(
            prior.run.lens,
            prior.run.job_id.clone(),
        ));
        (profile, prior)
    }

    fn select(
        profile: Checkpoint,
        prior: &AnalysisExploration,
    ) -> Option<(ProductBuildPlan, ExplorationContext)> {
        let scope = profile.scope.clone();
        select_exploration(
            profile,
            &scope,
            "Deliveries".to_owned(),
            None,
            ProposalLimit::One,
            Some(prior),
        )
        .unwrap()
    }

    #[test]
    fn selection_receipt_binds_only_the_model_that_scored() {
        use sha2::Digest;
        use sha2::Sha256;

        let complete =
            include_bytes!("../../../../../../services/api-host/models/analysis-deep-sets.json");
        let sampled =
            include_bytes!("../../../../../../services/api-host/models/analysis-sampled.json");
        let mut policy = DeepSetsPolicy::from_json(complete).unwrap();
        policy.install_sampled(sampled).unwrap();
        for (row_count, bytes) in [(256, complete.as_slice()), (384, sampled.as_slice())] {
            let key = DatasetKey::Csv { id: "pairs".into() };
            let scope = AnalysisScope::new(key.clone(), "revision".into());
            let dataset = DatasetRef::new(
                key,
                "Pairs".into(),
                scope.revision.clone(),
                vec!["a".into(), "b".into()],
            );
            let mut profile = Checkpoint::new(scope, &dataset, "profile".into());
            for i in 0..row_count {
                let row = AnalysisRow::new(
                    format!("row-{i}"),
                    vec![Some(format!("E{}", i / 3)), Some(format!("C{}", i / 3))],
                );
                profile.joint_sample.observe(&mut profile.columns, &row);
            }
            profile.rows_profiled = row_count;
            profile.total_rows = Some(row_count);

            let expected_digest = format!("{:x}", Sha256::digest(bytes));
            let (ranked, receipt, _) =
                rank_product(&profile, Some(&policy), ProposalLimit::One, |_| true).unwrap();
            assert_eq!(
                receipt.producer,
                if ranked.is_some() {
                    SelectionProducer::NeuralPolicy
                } else {
                    SelectionProducer::DeterministicRule
                }
            );
            assert_eq!(
                receipt.used_model_digest.as_deref(),
                Some(expected_digest.as_str())
            );
            assert_eq!(
                receipt.used_model.as_deref(),
                receipt.model.as_ref().unwrap().loaded.as_deref()
            );
            let serialized = serde_json::to_string(&receipt).unwrap();
            assert_eq!(
                serde_json::from_str::<SelectionReceipt>(&serialized).unwrap(),
                receipt
            );

            let (ranked, receipt, _) =
                rank_product(&profile, Some(&policy), ProposalLimit::One, |_| false).unwrap();
            assert!(ranked.is_none());
            assert_eq!(receipt.producer, SelectionProducer::DeterministicRule);
            assert_eq!(
                receipt.model.unwrap().loaded_digest.as_deref(),
                Some(expected_digest.as_str())
            );
            assert!(receipt.used_model.is_none());
            assert!(receipt.used_model_digest.is_none());
        }
    }

    #[test]
    fn sampled_abstention_keeps_the_deterministic_fallback() -> anyhow::Result<()> {
        let sampled =
            include_bytes!("../../../../../../services/api-host/models/analysis-sampled.json");
        let mut artifact: serde_json::Value = serde_json::from_slice(sampled)?;
        // Keep the shipped fixture unchanged. A constant score below its
        // thresholds makes the loaded model abstain after scoring.
        artifact["scorer"] = serde_json::json!({"weights": [vec![0.0_f32; 16]], "bias": [0.0]});
        for probe in artifact["probes"].as_array_mut().unwrap() {
            probe["logit"] = serde_json::json!(0.0);
        }
        let mut policy = DeepSetsPolicy::unavailable();
        policy.install_sampled(&serde_json::to_vec(&artifact)?)?;

        let key = DatasetKey::Csv { id: "pairs".into() };
        let scope = AnalysisScope::new(key.clone(), "revision".into());
        let dataset = DatasetRef::new(
            key,
            "Pairs".into(),
            scope.revision.clone(),
            vec!["a".into(), "b".into()],
        );
        let empty = Checkpoint::new(scope.clone(), &dataset, "profile".into());
        assert!(select_exploration(
            empty,
            &scope,
            dataset.title.clone(),
            Some(&policy),
            ProposalLimit::One,
            None,
        )?
        .is_none());

        let mut profile = Checkpoint::new(scope.clone(), &dataset, "profile".into());
        for i in 0..384 {
            let row = AnalysisRow::new(
                format!("row-{i}"),
                vec![Some(format!("E{}", i / 3)), Some(format!("C{}", i / 3))],
            );
            profile.joint_sample.observe(&mut profile.columns, &row);
        }
        profile.rows_profiled = 384;
        profile.total_rows = Some(profile.rows_profiled);

        let (plan, context) = select_exploration(
            profile,
            &scope,
            dataset.title,
            Some(&policy),
            ProposalLimit::One,
            None,
        )?
        .expect("validated Spectrum fallback");
        assert_eq!(plan.config.lens, Lens::Spectrum);
        let receipt = context.selection_receipt.expect("selection receipt");
        assert_eq!(receipt.producer, SelectionProducer::DeterministicRule);
        assert_eq!(
            receipt.model_stage,
            Some(SelectionStage::AllScoresBelowThreshold)
        );
        assert_eq!(
            receipt.used_model_digest,
            policy.sampled_activation().loaded_digest
        );
        assert!(matches!(
            receipt
                .evidence
                .as_ref()
                .and_then(|e| e.lens_comparison.as_deref()),
            Some(LensComparison::Threshold {
                logit_micros: 0,
                ..
            })
        ));
        let counts = receipt.model_funnel.expect("scoring counts").counts;
        assert!(counts.score_calls > 0);
        assert_eq!(counts.above_threshold, 0);
        Ok(())
    }

    #[test]
    fn published_weekly_evidence_reorders_the_same_unused_plans() {
        for (swap, blank, lens, explanation) in [
            (
                true,
                false,
                Lens::ChangeInvestigation,
                "Weekly means changed",
            ),
            (false, false, Lens::Sentinel, "weekly means match"),
            (true, true, Lens::Sentinel, "missing values"),
        ] {
            let (profile, prior) = published_pulse(swap, blank);
            let (plan, context) = select(profile, &prior).unwrap();
            assert_eq!(plan.config.lens, lens);
            assert_eq!(context.policy_version, "findings-based-v1");
            let receipt = context.selection_receipt.as_ref().unwrap();
            assert_eq!(receipt.producer, SelectionProducer::FindingsContinuation);
            assert!(matches!(
                receipt
                    .evidence
                    .as_ref()
                    .and_then(|e| e.lens_comparison.as_deref()),
                Some(LensComparison::Finding {
                    first_rule: Lens::ChangeInvestigation
                })
            ));
            assert!(receipt.model_stage.is_none());
            assert!(receipt.used_model.is_none());
            assert!(context.selection_reason.contains(explanation));
            assert!(!context.selection_reason.contains("North"));
            assert_eq!(context.previous_job_id.as_deref(), Some("prior"));
            assert_eq!(context.eligible_lenses.len(), 2);
            assert_eq!(context.eligible_lenses.first(), Some(&lens));
            assert!(!context.eligible_lenses.contains(&Lens::Pulse));
        }
    }

    #[test]
    fn explicit_lens_overrides_the_findings_order_and_retains_the_remaining_choice() {
        let (profile, prior) = published_pulse(true, false);
        let (automatic, _) = select(profile, &prior).unwrap();
        assert_eq!(automatic.config.lens, Lens::ChangeInvestigation);

        let (profile, prior) = published_pulse(true, false);
        let scope = profile.scope.clone();
        let (chosen, context) =
            select_explicit_lens(profile, &scope, &prior, ProposalLimit::One, Lens::Sentinel)
                .unwrap()
                .unwrap();
        assert_eq!(chosen.config.lens, Lens::Sentinel);
        assert_eq!(chosen.config.profile_job_id, prior.context.profile_job_id);
        assert_eq!(
            context.eligible_lenses,
            [Lens::Sentinel, Lens::ChangeInvestigation]
        );
        assert_eq!(context.previous_job_id.as_deref(), Some("prior"));
        assert_eq!(context.policy_version, OPERATOR_SELECTED_EXPLORATION_POLICY);
        assert!(context.selection_receipt.is_none());
    }

    #[test]
    fn explicit_lens_requires_the_pinned_profile_and_a_still_valid_unspent_choice() {
        for lens in [Lens::Pulse, Lens::Oracle] {
            let (profile, prior) = published_pulse(true, false);
            let scope = profile.scope.clone();
            assert!(
                select_explicit_lens(profile, &scope, &prior, ProposalLimit::One, lens)
                    .unwrap()
                    .is_none()
            );
        }

        let (profile, mut prior) = published_pulse(true, false);
        let scope = profile.scope.clone();
        prior.context.eligible_lenses.push(Lens::Oracle);
        assert!(
            select_explicit_lens(profile, &scope, &prior, ProposalLimit::One, Lens::Oracle)
                .unwrap()
                .is_none()
        );
        let (profile, mut prior) = published_pulse(true, false);
        let scope = profile.scope.clone();
        prior.context.profile_job_id = "stale".to_owned();
        assert!(
            select_explicit_lens(profile, &scope, &prior, ProposalLimit::One, Lens::Sentinel)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn stale_or_unpublished_results_cannot_drive_another_run() {
        let (profile, mut prior) = published_pulse(true, false);
        prior.run.scope.revision = "different".to_owned();
        assert!(select(profile, &prior).is_none());
        let (profile, mut prior) = published_pulse(true, false);
        prior.publication = None;
        assert!(select(profile, &prior).is_none());
    }

    #[test]
    fn missing_verification_or_unavailable_lens_preserves_profile_fallback() {
        let (profile, mut prior) = published_pulse(false, false);
        prior
            .run
            .findings
            .retain(|finding| finding.stage != Stage::Verify);
        let (plan, context) = select(profile, &prior).unwrap();
        assert_eq!(plan.config.lens, Lens::ChangeInvestigation);
        assert_eq!(context.policy_version, "rule-based-v1");
        let receipt = context.selection_receipt.as_ref().unwrap();
        assert_eq!(receipt.producer, SelectionProducer::DeterministicRule);
        assert_eq!(receipt.model_stage, Some(SelectionStage::ModelUnavailable));

        let (profile, mut prior) = published_pulse(true, false);
        prior
            .context
            .eligible_lenses
            .retain(|lens| *lens != Lens::ChangeInvestigation);
        let (_, context) = select(profile, &prior).unwrap();
        assert_eq!(context.eligible_lenses, [Lens::Sentinel]);
        assert_eq!(context.policy_version, "rule-based-v1");
    }
}
