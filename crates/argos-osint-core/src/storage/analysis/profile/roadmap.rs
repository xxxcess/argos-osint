//! Presentation receipts over already validated plans and bounded profile aggregates.

use chrono::Utc;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::ExplorationCandidate;
use fleetworks_contracts::analysis::ExplorationContext;
use fleetworks_contracts::analysis::ExplorationFieldRoles;
use fleetworks_contracts::analysis::ExplorationRoadmap;
use fleetworks_contracts::analysis::FieldRelationship;
use fleetworks_contracts::analysis::FieldRelationshipSupport;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::PreviousExplorationVerification;
use fleetworks_contracts::analysis::ProductBuildPlan;
use fleetworks_contracts::analysis::SelectionProducer;
use fleetworks_contracts::analysis::SelectionReceipt;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::evidence::EvidenceCoverage;
use fleetworks_contracts::evidence::EvidenceCutoff;
use fleetworks_contracts::evidence::EvidenceMetadata;
use fleetworks_contracts::evidence::EvidenceProducer;
use fleetworks_contracts::evidence::VerificationState;

use super::super::recommendation::repeated_field_link;
use super::super::Checkpoint;
use super::MAX_EXPLORATION_LENSES;

pub(super) fn selection_evidence(
    plan: &ProductBuildPlan,
    profile: &Checkpoint,
    receipt: &SelectionReceipt,
) -> EvidenceMetadata {
    let model_selected =
        receipt.producer == SelectionProducer::NeuralPolicy && receipt.used_model.is_some();
    let rows = plan.coverage.evaluated_rows;
    let usable = plan.coverage.eligible_rows;
    let mut evidence = EvidenceMetadata::new(
        "analysis-profile-selection-v1",
        if model_selected {
            EvidenceProducer::Model
        } else {
            EvidenceProducer::Deterministic
        },
        EvidenceCutoff::new(
            Utc::now().timestamp_millis().max(0) as u64,
            profile.rows_profiled,
        ),
        EvidenceCoverage::new(
            count(usable),
            count(profile.rows_profiled.saturating_sub(rows)),
            0,
            count(rows.saturating_sub(usable)),
        ),
    );
    if model_selected {
        evidence.model.clone_from(&receipt.used_model);
        evidence
            .artifact_sha256
            .clone_from(&receipt.used_model_digest);
    }
    evidence
}

fn count(rows: u64) -> u32 {
    u32::try_from(rows).unwrap_or(u32::MAX)
}

fn candidate(
    context: &ExplorationContext,
    plan: &ProductBuildPlan,
    reason: &str,
) -> ExplorationCandidate {
    let index = |name: &str| {
        context
            .observed_fields
            .iter()
            .position(|field| field.name == name)
    };
    let scope = &plan.config.scope;
    ExplorationCandidate {
        lens: plan.config.lens,
        roles: ExplorationFieldRoles {
            fields: scope.fields.iter().filter_map(|name| index(name)).collect(),
            group: scope.group_field.as_deref().and_then(index),
            order: scope.order_field.as_deref().and_then(index),
            target: scope.target_field.as_deref().and_then(index),
        },
        reason: reason.to_owned(),
        coverage: plan.coverage.clone(),
        lens_cost: 1,
    }
}

pub(super) fn build(
    profile: &Checkpoint,
    context: &ExplorationContext,
    selected: &ProductBuildPlan,
    plans: &[ProductBuildPlan],
    previous: Option<&AnalysisExploration>,
) -> ExplorationRoadmap {
    let selected = candidate(context, selected, &context.selection_reason);
    let alternatives: Vec<_> = context
        .eligible_lenses
        .iter()
        .skip(1)
        .filter_map(|lens| plans.iter().find(|plan| plan.config.lens == *lens))
        .map(|plan| candidate(context, plan, &plan.reason))
        .collect();
    let cap = previous.map_or(MAX_EXPLORATION_LENSES, |prior| {
        prior.context.roadmap.as_ref().map_or_else(
            || prior.context.eligible_lenses.len().saturating_sub(1),
            |roadmap| usize::from(roadmap.remaining_lenses),
        )
    });
    let mut relationships = Vec::new();
    if let Some(link) = std::iter::once(&selected)
        .chain(&alternatives)
        .find(|step| step.lens == Lens::EntityLinkReview)
    {
        if let &[left, right] = link.roles.fields.as_slice() {
            if let Some(mut relationship) = repeated_field_link(profile, [left, right]) {
                relationship.evidence = Some(provenance(
                    &relationship,
                    "repeated-profile-value-blocks-v1",
                    "A bounded profile comparison proposed this relationship. Review source records in Entity Link Review.",
                ));
                relationships.push(relationship);
            }
        }
    }
    ExplorationRoadmap {
        selected,
        alternatives,
        remaining_lenses: cap.saturating_sub(1) as u8,
        previous_verification: previous.and_then(|snapshot| {
            let receipt = snapshot
                .run
                .receipts
                .iter()
                .find(|receipt| receipt.stage == Stage::Verify)?;
            Some(PreviousExplorationVerification {
                job_id: snapshot.run.job_id.clone(),
                lens: snapshot.run.lens,
                receipt: receipt.clone(),
            })
        }),
        relationships,
    }
}

pub(super) fn attach_numeric(
    context: &ExplorationContext,
    roadmap: &mut ExplorationRoadmap,
    total_rows: Option<u64>,
) {
    // The saved grids were accumulated on the pinned profile, without row IDs.
    // Their geometry is bounded to six pairs of four profiled numeric columns.
    let source_rows = total_rows.unwrap_or(context.rows_profiled);
    for grid in &context.scatter {
        if roadmap.relationships.iter().any(|relationship| {
            relationship.fields == [grid.x, grid.y] || relationship.fields == [grid.y, grid.x]
        }) {
            continue;
        }
        let Some((jointly_usable_rows, binned_pearson_milli)) = binned_correlation(&grid.counts)
        else {
            continue;
        };
        let mut relationship = FieldRelationship {
            fields: [grid.x, grid.y],
            support: FieldRelationshipSupport::NumericAssociation {
                binned_pearson_milli,
            },
            jointly_usable_rows,
            examined_rows: context.rows_profiled,
            source_rows,
            evidence: None,
        };
        relationship.evidence = Some(provenance(
            &relationship,
            "profile-pair-grid-pearson-v1",
            "This statistic describes the jointly numeric profile bins. Independent source verification is pending.",
        ));
        roadmap.relationships.push(relationship);
    }
}

fn provenance(relationship: &FieldRelationship, schema: &str, reason: &str) -> EvidenceMetadata {
    // Arrival is a row-count cutoff within the pinned profile. Time records
    // when the companion creates this projection, since datasets need no time field.
    EvidenceMetadata::new(
        schema,
        EvidenceProducer::Statistical,
        EvidenceCutoff::new(
            Utc::now().timestamp_millis().max(0) as u64,
            relationship.examined_rows,
        ),
        EvidenceCoverage::new(
            count(relationship.jointly_usable_rows),
            count(
                relationship
                    .source_rows
                    .saturating_sub(relationship.examined_rows),
            ),
            0,
            count(
                relationship
                    .examined_rows
                    .saturating_sub(relationship.jointly_usable_rows),
            ),
        ),
    )
    .with_verification(VerificationState::Unresolved, reason)
}

fn binned_correlation(counts: &[u64]) -> Option<(u64, i16)> {
    const BINS: usize = 8;
    if counts.len() != BINS * BINS {
        return None;
    }
    let total = counts
        .iter()
        .try_fold(0_u64, |sum, &count| sum.checked_add(count))?;
    if total < 3 {
        return None;
    }
    let n = total as f64;
    let mut mean_x = 0.0;
    let mut mean_y = 0.0;
    let mut seen_x = 0_u8;
    let mut seen_y = 0_u8;
    for (i, &count) in counts.iter().enumerate() {
        if count == 0 {
            continue;
        }
        seen_x |= 1 << (i % BINS);
        seen_y |= 1 << (i / BINS);
        let fraction = count as f64 / n;
        mean_x += fraction * (i % BINS) as f64;
        mean_y += fraction * (i / BINS) as f64;
    }
    if seen_x.count_ones() < 2 || seen_y.count_ones() < 2 {
        return None;
    }
    let mut variance_x = 0.0;
    let mut variance_y = 0.0;
    let mut covariance = 0.0;
    for (i, &count) in counts.iter().enumerate() {
        let fraction = count as f64 / n;
        let dx = (i % BINS) as f64 - mean_x;
        let dy = (i / BINS) as f64 - mean_y;
        variance_x += fraction * dx * dx;
        variance_y += fraction * dy * dy;
        covariance += fraction * dx * dy;
    }
    let value = covariance / (variance_x * variance_y).sqrt();
    value
        .is_finite()
        .then(|| (total, (value.clamp(-1.0, 1.0) * 1000.0).round() as i16))
}

#[cfg(test)]
mod tests {
    use super::binned_correlation;

    #[test]
    fn relationship_requires_joint_numeric_variation() {
        let mut grid = [0; 64];
        grid[0] = 3;
        grid[1] = 5;
        assert_eq!(binned_correlation(&grid), None);
        grid[1] = 0;
        grid[9] = 5;
        assert_eq!(binned_correlation(&grid), Some((8, 1000)));
        grid[0] = 0;
        grid[2] = 3;
        assert_eq!(binned_correlation(&grid), Some((8, -1000)));
        assert_eq!(binned_correlation(&grid[..8]), None);
    }
}
