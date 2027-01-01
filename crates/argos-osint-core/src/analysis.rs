//! Deterministic analysis over an owner-authorized dataset revision.

use std::collections::BTreeSet;

pub use crate::analysis_decoding::*;
use fleetworks_contracts::analysis::StudioDecoding;

use fleetworks_contracts::analysis::AnalysisCoverage;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::CoverageMethod;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::FindingProvenance;
use fleetworks_contracts::analysis::FindingRole;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::VerificationReceipt;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_COLUMNS;
use fleetworks_contracts::analysis::MAX_ANALYSIS_FIELDS;
use fleetworks_contracts::analysis::UNKNOWN_PROVENANCE;
use sha2::Digest;
use sha2::Sha256;

// The offline fixture runner includes this pure module without the datastore.
#[path = "analysis/composition.rs"]
mod composition;
#[cfg(feature = "nlp")]
#[path = "analysis/data_vision.rs"]
mod data_vision;
#[path = "analysis/deep_sets.rs"]
pub mod deep_sets;
#[path = "analysis/history.rs"]
mod history;
#[path = "analysis/learned_pulse.rs"]
mod learned_pulse;
#[path = "analysis/learned_resolve.rs"]
mod learned_resolve;
#[path = "analysis/learned_sentinel.rs"]
mod learned_sentinel;
#[path = "analysis/oracle.rs"]
mod oracle;
#[path = "analysis/pca.rs"]
mod pca;
#[path = "analysis/profile.rs"]
mod profile;
#[path = "analysis/qualified_mlp.rs"]
mod qualified_mlp;
#[path = "analysis/relations.rs"]
mod relations;
#[path = "analysis/stream.rs"]
mod stream;
#[cfg(test)]
#[path = "analysis/tests.rs"]
mod tests;
#[path = "analysis/text_review.rs"]
pub mod text_review;

pub(crate) use history::date_time;
pub(crate) const MAX_ATTRIBUTE_BYTES: usize = relations::MAX_ATTRIBUTE_BYTES;
pub use stream::FullSource;

/// Hard cap applied to the ordered source window before computation.
pub const MAX_ANALYSIS_ROWS: usize = 4_096;
/// Hard cap on the aggregate raw values read into an analysis window.
pub const MAX_ANALYSIS_BYTES: usize = 16 * 1024 * 1024;
/// Marks receipts produced by the full revision reducer instead of a window.
pub const FULL_SOURCE_RECEIPT: &str = "Scanned the complete stored revision.";
const EVIDENCE_LIMIT: usize = 8;
pub(crate) const TABLE_LIMIT: usize = 12;

/// Maximum proposals per lens for automatic Dataset Studio ranking.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum ProposalLimit {
    #[default]
    One,
    Three,
}

/// The receipt and new findings for an independently computed stage.
#[non_exhaustive]
pub struct StageOutput {
    pub receipt: StageReceipt,
    pub findings: Vec<Finding>,
}

/// Assign stable run-scoped identities to new, deterministic findings.
///
/// The hash includes the observation and its run. The ID, ordering, and
/// provenance attached to the observation are excluded.
pub fn identify_findings(job_id: &str, findings: &mut [Finding]) -> serde_json::Result<()> {
    for finding in findings {
        if finding.id.is_some() {
            continue;
        }
        let provenance = finding.provenance.take();
        let encoded = serde_json::to_vec(&("analysis-finding-v1", job_id, &*finding));
        finding.provenance = provenance;
        let encoded = encoded?;
        finding.id = Some(format!("{:x}", Sha256::digest(encoded)));
    }
    Ok(())
}

/// Validates the pinned dataset and that user-selected columns exist in its schema.
pub fn validate_scope(scope: &AnalysisScope, dataset: &DatasetRef) -> Result<(), &'static str> {
    if scope.dataset != dataset.key || scope.revision != dataset.revision {
        return Err("The dataset revision changed. Select the current revision to run analysis.");
    }
    if dataset.fields.is_empty() || dataset.fields.len() > MAX_ANALYSIS_FIELDS {
        return Err("Analysis supports a schema with 1 to 64 columns.");
    }
    let selected: BTreeSet<&str> = scope.fields.iter().map(String::as_str).collect();
    if selected.len() != scope.fields.len() {
        return Err("Select each analysis field only once.");
    }
    let known: BTreeSet<&str> = dataset.fields.iter().map(String::as_str).collect();
    if !selected.is_subset(&known)
        || [
            scope.group_field.as_deref(),
            scope.order_field.as_deref(),
            scope.target_field.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|field| !known.contains(field))
    {
        return Err("A selected analysis field is missing from this revision.");
    }
    Ok(())
}

/// Computes one stage from a bounded, ordered window of authorized source rows.
/// The job runner owns snapshot pinning, prerequisites and atomic publication.
#[must_use]
pub fn run_stage(
    stage: Stage,
    lens: Lens,
    scope: &AnalysisScope,
    dataset: &DatasetRef,
    rows: &[AnalysisRow],
    total_rows: Option<u64>,
    upstream_findings: &[Finding],
) -> StageOutput {
    let mut receipt = StageReceipt::new(stage, StageStatus::Complete);
    receipt.rows_read = rows.len() as u64;
    receipt.rows_total = total_rows;
    if stage == Stage::Verify {
        receipt.verification = Some(VerificationReceipt::NotRun);
    }
    let valid = validate_scope(scope, dataset);
    if let Err(reason) = valid {
        receipt.status = StageStatus::Failed;
        receipt.detail = Some(reason.to_owned());
        return StageOutput {
            receipt,
            findings: Vec::new(),
        };
    }
    if rows.len() > MAX_ANALYSIS_ROWS
        || total_rows.is_some_and(|total| total < rows.len() as u64)
        || rows
            .iter()
            .any(|row| row.values.len() != dataset.fields.len())
        || rows
            .iter()
            .try_fold(0usize, |bytes, row| {
                let bytes = row
                    .values
                    .iter()
                    .flatten()
                    .fold(bytes.saturating_add(row.id.len()), |sum, value| {
                        sum.saturating_add(value.len())
                    });
                (bytes <= MAX_ANALYSIS_BYTES).then_some(bytes)
            })
            .is_none()
    {
        receipt.status = StageStatus::Failed;
        receipt.detail = Some(
            "The source window does not match the pinned dataset schema or analysis budget."
                .to_owned(),
        );
        return StageOutput {
            receipt,
            findings: Vec::new(),
        };
    }
    let fields = if scope.fields.is_empty() {
        (0..dataset.fields.len()).collect()
    } else {
        dataset
            .fields
            .iter()
            .enumerate()
            .filter_map(|(index, field)| scope.fields.contains(field).then_some(index))
            .collect()
    };
    let source = Source {
        scope,
        dataset,
        rows,
        total_rows,
        fields,
    };
    receipt.coverage = Some(AnalysisCoverage::new(
        CoverageMethod::Window,
        receipt.rows_read,
        total_rows,
    ));
    let mut findings = match stage {
        Stage::Ingest | Stage::Extract | Stage::Vet | Stage::Organize | Stage::Analyze => {
            let result = compute(stage, lens, &source);
            match result {
                Ok(findings) => findings,
                Err(reason) => {
                    receipt.status = StageStatus::Skipped;
                    receipt.detail = Some(reason.to_owned());
                    vec![Finding::new(
                        lens.label().to_owned(),
                        reason.to_owned(),
                        "Eligibility v1".to_owned(),
                        Verification::Unsupported,
                    )]
                }
            }
        }
        Stage::Verify => match verify(lens, &source, upstream_findings) {
            Ok(finding) => {
                receipt.verification = Some(VerificationReceipt::Passed {
                    cited_rows: finding.evidence.len(),
                });
                vec![finding]
            }
            Err(reason) => {
                receipt.status = StageStatus::Failed;
                receipt.verification = Some(VerificationReceipt::Failed);
                receipt.detail = Some(reason.to_owned());
                vec![Finding::new(
                    "Verification failed".to_owned(),
                    reason.to_owned(),
                    "Source recomputation v1".to_owned(),
                    Verification::Rejected,
                )]
            }
        },
        Stage::Publish => {
            let verified = upstream_findings.iter().any(|finding| {
                finding.stage == Stage::Verify && finding.verification == Verification::Verified
            });
            if verified
                && (!lens.is_combined() || upstream_findings.iter().any(is_analysis_candidate))
            {
                let available = upstream_findings
                    .iter()
                    .filter(|finding| verification_candidate(finding))
                    .count();
                vec![source.finding(
                    "Published analysis",
                    format!(
                        "{} published {available} reproducible findings from {} source rows.",
                        lens.label(),
                        source.rows.len()
                    ),
                    "Deterministic report v1",
                    Verification::Observed,
                )]
            } else {
                receipt.status = StageStatus::Failed;
                receipt.detail = Some("Verify the analysis before publishing it.".to_owned());
                Vec::new()
            }
        }
        _ => {
            receipt.status = StageStatus::Skipped;
            receipt.detail = Some("This stage is unavailable in the current engine.".to_owned());
            Vec::new()
        }
    };
    for finding in &mut findings {
        finding.stage = stage;
        finding.coverage = receipt.coverage;
        if let Some(provenance) = &mut finding.provenance {
            provenance.coverage = finding.coverage;
        }
    }
    StageOutput { receipt, findings }
}

/// Runs the shared stages once and evaluates every eligible lens at downstream stages.
#[must_use]
pub fn run_full_stage(
    stage: Stage,
    scope: &AnalysisScope,
    dataset: &DatasetRef,
    rows: &[AnalysisRow],
    total_rows: Option<u64>,
    upstream_findings: &[Finding],
) -> StageOutput {
    run_batch(
        stage,
        scope,
        dataset,
        rows,
        total_rows,
        upstream_findings,
        None,
    )
}

/// Combine a complete revision scan with a prefix for detailed algorithms.
/// Supply a newly reduced scan and prefix for verification.
#[must_use]
pub fn run_mixed_stage(
    stage: Stage,
    scope: &AnalysisScope,
    dataset: &DatasetRef,
    rows: &[AnalysisRow],
    scan: &FullSource,
    upstream_findings: &[Finding],
) -> StageOutput {
    run_batch(
        stage,
        scope,
        dataset,
        rows,
        Some(scan.rows_read()),
        upstream_findings,
        Some(scan),
    )
}

fn run_batch(
    stage: Stage,
    scope: &AnalysisScope,
    dataset: &DatasetRef,
    rows: &[AnalysisRow],
    total_rows: Option<u64>,
    upstream_findings: &[Finding],
    scan: Option<&FullSource>,
) -> StageOutput {
    if matches!(stage, Stage::Ingest | Stage::Extract | Stage::Vet) {
        if let Some(scan) = scan {
            return scan.run_stage(stage, Lens::Spectrum, upstream_findings);
        }
        return run_stage(
            stage,
            Lens::Spectrum,
            scope,
            dataset,
            rows,
            total_rows,
            upstream_findings,
        );
    }
    let mut receipt = StageReceipt::new(stage, StageStatus::Complete);
    receipt.rows_read = rows.len() as u64;
    receipt.rows_total = total_rows;
    if let Some(scan) = scan {
        receipt.rows_read = scan.rows_read();
        receipt.coverage = Some(AnalysisCoverage::new(
            CoverageMethod::Mixed,
            receipt.rows_read,
            total_rows,
        ));
    }
    let mut findings = Vec::new();
    let (mut complete, mut skipped, mut failed) = (0, 0, 0);
    let mut ran_verifier = false;
    for lens in Lens::ALL {
        let relevant: Vec<_> = upstream_findings
            .iter()
            // Shared findings come from Spectrum. Only its verifier can
            // reproduce every distribution from the full revision.
            .filter(|finding| {
                finding.lens == Some(lens)
                    || (finding.lens.is_none() && (scan.is_none() || lens == Lens::Spectrum))
            })
            .map(|finding| {
                let mut untagged = finding.clone();
                untagged.lens = None;
                untagged
            })
            .collect();
        if scan.is_some()
            && matches!(stage, Stage::Verify | Stage::Publish)
            && !relevant.iter().any(verification_candidate)
        {
            // A lens without supported results has nothing to verify or publish.
            skipped += 1;
            continue;
        }
        let mut output = match scan {
            Some(scan)
                if matches!(
                    lens,
                    Lens::Spectrum | Lens::Sentinel | Lens::Pulse | Lens::Ensemble
                ) =>
            {
                scan.run_stage_with_window(stage, lens, &relevant, rows)
            }
            _ => run_stage(stage, lens, scope, dataset, rows, total_rows, &relevant),
        };
        if receipt.coverage.is_none() {
            receipt.coverage = output.receipt.coverage;
        }
        ran_verifier |= matches!(
            output.receipt.verification,
            Some(VerificationReceipt::Passed { .. } | VerificationReceipt::Failed)
        );
        match output.receipt.status {
            StageStatus::Complete => complete += 1,
            StageStatus::Skipped => skipped += 1,
            _ => failed += 1,
        }
        for finding in &mut output.findings {
            finding.lens = Some(lens);
        }
        findings.extend(output.findings);
    }
    receipt.status = if failed > 0 {
        StageStatus::Failed
    } else if complete == 0 {
        StageStatus::Skipped
    } else {
        StageStatus::Complete
    };
    if stage == Stage::Verify {
        receipt.verification = Some(if !ran_verifier {
            VerificationReceipt::NotRun
        } else if receipt.status == StageStatus::Complete {
            let cited_rows = findings
                .iter()
                .flat_map(|finding| &finding.evidence)
                .collect::<BTreeSet<_>>()
                .len();
            VerificationReceipt::Passed { cited_rows }
        } else {
            VerificationReceipt::Failed
        });
    }
    receipt.detail = Some(format!(
        "{complete} lenses complete, {skipped} skipped, {failed} failed."
    ));
    StageOutput { receipt, findings }
}

struct Source<'a> {
    scope: &'a AnalysisScope,
    dataset: &'a DatasetRef,
    rows: &'a [AnalysisRow],
    total_rows: Option<u64>,
    fields: Vec<usize>,
}

impl Source<'_> {
    fn field(&self, name: Option<&str>) -> Option<usize> {
        self.dataset
            .fields
            .iter()
            .position(|field| Some(field.as_str()) == name)
    }

    fn finding(
        &self,
        title: &str,
        detail: String,
        method: &str,
        verification: Verification,
    ) -> Finding {
        let mut finding = Finding::new(title.to_owned(), detail, method.to_owned(), verification);
        finding.denominator = Some(self.rows.len() as u64);
        match self.total_rows {
            Some(total) if total > self.rows.len() as u64 => {
                finding.limitations.push(format!(
                    "Coverage is the first {} of {total} rows in source order.",
                    self.rows.len()
                ));
            }
            None => {
                finding.limitations.push(
                    "Total source coverage is unknown. Counts apply to the window read.".to_owned(),
                );
            }
            Some(_) => {}
        }
        finding
    }
}

// A model may augment a complete revision, never extrapolate a truncated window.
fn learned_finding(lens: Lens, source: &Source<'_>) -> Option<Finding> {
    if source.rows.is_empty() || source.total_rows != Some(source.rows.len() as u64) {
        return None;
    }
    let (mut finding, label) = match lens {
        Lens::Sentinel => (
            learned_sentinel::analyze(source)?,
            "Autoencoder reconstruction error",
        ),
        Lens::Resolve => (
            learned_resolve::analyze(source)?,
            "Neural field compatibility",
        ),
        Lens::Pulse => (learned_pulse::analyze(source)?, "One-step neural forecast"),
        _ => return None,
    };
    let (model, sha256) = finding.method.split_once(':')?;
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    let producer = FindingProducer::NeuralAnalysis {
        model: model.to_owned(),
        sha256: sha256.to_owned(),
    };
    finding.method = label.to_owned();
    finding.stage = Stage::Analyze;
    record_computation(
        &mut finding,
        source.scope,
        scope_roles(source.scope),
        producer,
    );
    Some(finding)
}

fn compute(stage: Stage, lens: Lens, source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let baseline = match (stage, lens) {
        (Stage::Ingest, _) => {
            let mut finding = source.finding(
                "Pinned source",
                format!(
                    "Read {} source rows and {} selected fields.",
                    source.rows.len(),
                    source.fields.len()
                ),
                "Authorized revision window v1",
                Verification::Observed,
            );
            finding.evidence = source
                .rows
                .iter()
                .take(EVIDENCE_LIMIT)
                .map(|row| row.id.clone())
                .collect();
            Ok(vec![finding])
        }
        (Stage::Extract, _) => Ok(profile::extract(source)),
        (Stage::Vet, _) => Ok(profile::vet(source)),
        (Stage::Organize, Lens::Nexus) => relations::graph(source),
        (Stage::Organize, Lens::Resolve | Lens::EntityLinkReview) => {
            relations::index_summary(source)
        }
        (Stage::Organize, Lens::Ensemble) => profile::groups(source, false),
        (Stage::Organize, Lens::Pulse) => history::sequence(source, false),
        (Stage::Organize, _) => Err("This lens does not require a graph, group or sequence index."),
        (Stage::Analyze, Lens::Spectrum) => profile::features(source),
        (Stage::Analyze, Lens::Sentinel) => profile::outliers(source),
        (Stage::Analyze, Lens::Resolve) => relations::resolve(source),
        (Stage::Analyze, Lens::Nexus) => relations::graph_metrics(source),
        (Stage::Analyze, Lens::Ensemble) => profile::groups(source, true),
        (Stage::Analyze, Lens::Pulse) => history::sequence(source, true),
        (Stage::Analyze, Lens::Oracle) => oracle::prediction(source),
        (Stage::Analyze, Lens::ChangeInvestigation) => composition::change_investigation(source),
        (Stage::Analyze, Lens::EntityLinkReview) => composition::entity_link_review(source),
        (Stage::Analyze, Lens::ModelReadiness) => composition::model_readiness(source),
        _ => Err("This lens is unavailable in the current engine."),
    };
    let learned = if stage == Stage::Analyze {
        learned_finding(lens, source)
    } else {
        None
    };
    let mut findings = match (baseline, learned) {
        (Ok(mut findings), extra) => {
            findings.extend(extra);
            findings
        }
        (Err(_), Some(finding)) => vec![finding],
        (Err(reason), None) => return Err(reason),
    };
    #[cfg(feature = "nlp")]
    if stage == Stage::Analyze && lens == Lens::Sentinel {
        findings.extend(data_vision::analyze(source));
    }
    for finding in &mut findings {
        finding.stage = stage;
    }
    Ok(findings)
}

fn verification_candidate(finding: &Finding) -> bool {
    matches!(
        finding.verification,
        Verification::Observed | Verification::Estimated | Verification::Inferred
    )
}

fn is_analysis_candidate(finding: &Finding) -> bool {
    finding.stage == Stage::Analyze && verification_candidate(finding)
}

pub(crate) fn scope_roles(scope: &AnalysisScope) -> Vec<FindingRole> {
    let mut roles = Vec::new();
    if let Some(order) = &scope.order_field {
        roles.push(FindingRole::new("order".to_owned(), order.clone()));
    }
    if let Some(group) = &scope.group_field {
        roles.push(FindingRole::new("group".to_owned(), group.clone()));
    }
    if let Some(target) = &scope.target_field {
        roles.push(FindingRole::new("target".to_owned(), target.clone()));
    }
    for field in &scope.fields {
        roles.push(FindingRole::new("field".to_owned(), field.clone()));
    }
    roles
}

// The worker supplies the owner from its authorized run before saving.
fn record_computation(
    finding: &mut Finding,
    scope: &AnalysisScope,
    roles: Vec<FindingRole>,
    producer: FindingProducer,
) {
    finding.provenance = Some(FindingProvenance::new(
        UNKNOWN_PROVENANCE.to_owned(),
        scope.revision.clone(),
        finding.method.clone(),
        roles,
        finding.coverage,
        finding.collected_evidence_ids(),
        producer,
    ));
}

fn reproduces_finding(
    recomputed: &Finding,
    saved: &Finding,
    revision: &str,
    roles: &[FindingRole],
) -> bool {
    if recomputed.stage != saved.stage || recomputed.title != saved.title {
        return false;
    }
    // Existing Oracle checkpoints recorded a prose identity with the run producer.
    let legacy_oracle = recomputed.oracle_evaluation.is_some()
        && saved.oracle_evaluation.is_none()
        && saved.provenance.as_ref().is_none_or(|bound| {
            matches!(
                bound.producer,
                FindingProducer::Unknown
                    | FindingProducer::ExplicitRun
                    | FindingProducer::DeterministicRule { .. }
                    | FindingProducer::NeuralPolicy { .. }
                    | FindingProducer::FindingsContinuation { .. }
            )
        });
    // A typed fit receipt, chart and computation producer must reproduce exactly.
    if !legacy_oracle
        && (recomputed.is_learned_analysis() || recomputed.oracle_evaluation.is_some())
    {
        let Some(bound) = &saved.provenance else {
            return false;
        };
        let mut expected = recomputed.clone();
        expected.id.clone_from(&saved.id);
        if let Some(p) = &mut expected.provenance {
            p.owner.clone_from(&bound.owner);
            p.coverage = expected.coverage;
        }
        return expected == *saved;
    }
    // Check the reproducible fields against the pinned source and checkpoint.
    // Older checkpoints recorded selection provenance and the run's scope roles.
    if saved.provenance.as_ref().is_some_and(|bound| {
        let evidence_ids = saved.collected_evidence_ids();
        let matches_roles_and_producer = match &bound.producer {
            FindingProducer::Unknown
            | FindingProducer::ExplicitRun
            | FindingProducer::DeterministicRule { .. }
            | FindingProducer::NeuralPolicy { .. }
            | FindingProducer::FindingsContinuation { .. } => bound.roles == roles,
            _ => recomputed.provenance.as_ref().is_some_and(|expected| {
                bound.roles == expected.roles && bound.producer == expected.producer
            }),
        };
        let matches_provenance = bound.revision == revision
            && matches_roles_and_producer
            && bound.method == recomputed.method
            && bound.coverage == recomputed.coverage
            && bound.evidence_ids == evidence_ids;
        // The canonical fallback records the absence of provenance on a
        // legacy checkpoint. The original finding still has to recompute.
        !matches_provenance
            && (bound.revision != UNKNOWN_PROVENANCE
                || *bound
                    != FindingProvenance::unknown(
                        saved.method.clone(),
                        saved.coverage,
                        evidence_ids,
                    ))
    }) {
        return false;
    }
    if recomputed == saved {
        return true;
    }
    let mut expected = recomputed.clone();
    expected.id.clone_from(&saved.id);
    expected.provenance.clone_from(&saved.provenance);
    if legacy_oracle {
        expected.oracle_evaluation = None;
    }
    if saved.coverage.is_none() {
        // Older group and history summaries used the examined population.
        if matches!(
            saved.title.as_str(),
            "Explicitly ordered history" | "Weekly trend" | "Group membership" | "Group comparison"
        ) && saved.denominator == expected.coverage.map(|input| input.rows_examined)
        {
            expected.denominator = saved.denominator;
        }
        expected.coverage = None;
    }
    if saved.chart.is_none() {
        // Checkpoints written before charts can still verify their original output.
        expected.chart = None;
    } else if saved.id.is_none()
        && saved.method == composition::WEEKLY_CHANGE_METHOD
        && saved
            .chart
            .as_ref()
            .is_some_and(|chart| chart.kind == ChartKind::Paired && chart.x_label.is_none())
    {
        // Older weekly comparisons recorded the same chart without its group axis label.
        if let Some(chart) = &mut expected.chart {
            chart.x_label = None;
        }
    }
    if saved.method == composition::WEEKLY_CHANGE_METHOD {
        if let (
            Some(FindingData::Table {
                columns: legacy, ..
            }),
            Some(FindingData::Table { columns, rows }),
        ) = (&saved.data, &mut expected.data)
        {
            // Existing checkpoints omitted the period sums. Compare every fact
            // they did retain, while requiring totals on newer checkpoints to match.
            if legacy == &CHANGE_COMPARISON_COLUMNS {
                columns.truncate(legacy.len());
                for row in rows {
                    row.truncate(legacy.len());
                }
            }
        }
    }
    expected == *saved
}

fn verify(
    lens: Lens,
    source: &Source<'_>,
    upstream_findings: &[Finding],
) -> Result<Finding, &'static str> {
    let candidates: Vec<&Finding> = upstream_findings
        .iter()
        .filter(|finding| verification_candidate(finding))
        .collect();
    if candidates.is_empty() {
        return Err("Run a supported stage before verification.");
    }
    if lens.is_combined() && !upstream_findings.iter().any(is_analysis_candidate) {
        return Err("The selected fields could not produce the requested dataset product.");
    }
    let mut recomputed: Vec<Finding> = [
        Stage::Ingest,
        Stage::Extract,
        Stage::Vet,
        Stage::Organize,
        Stage::Analyze,
    ]
    .into_iter()
    .filter_map(|stage| compute(stage, lens, source).ok())
    .flatten()
    .collect();
    if lens == Lens::Spectrum
        && candidates
            .iter()
            .any(|finding| finding.method == pca::LEGACY_METHOD)
    {
        recomputed.extend(profile::legacy_projection(source));
    }
    for finding in &mut recomputed {
        finding.coverage = Some(AnalysisCoverage::new(
            CoverageMethod::Window,
            source.rows.len() as u64,
            source.total_rows,
        ));
    }
    let authorized_ids: BTreeSet<&str> = source.rows.iter().map(|row| row.id.as_str()).collect();
    let roles = scope_roles(source.scope);
    if candidates.iter().any(|candidate| {
        !recomputed
            .iter()
            .any(|expected| reproduces_finding(expected, candidate, &source.scope.revision, &roles))
            || candidate
                .evidence
                .iter()
                .chain(
                    candidate
                        .chart
                        .iter()
                        .flat_map(|chart| chart.marks.iter().flat_map(|mark| &mark.evidence)),
                )
                .any(|id| !authorized_ids.contains(id.as_str()))
    }) {
        return Err(
            "A finding or its evidence could not be reproduced from this revision and scope.",
        );
    }
    let mut finding = source.finding(
        "Source verification",
        format!(
            "Recomputed {} findings and checked all cited row IDs in the pinned window.",
            candidates.len()
        ),
        "Source recomputation v1",
        Verification::Verified,
    );
    finding.evidence = candidates
        .iter()
        .flat_map(|candidate| candidate.evidence.iter())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(EVIDENCE_LIMIT)
        .cloned()
        .collect();
    Ok(finding)
}

fn table(columns: &[&str], rows: Vec<Vec<String>>) -> Option<FindingData> {
    Some(FindingData::Table {
        columns: columns.iter().map(|column| preview(column)).collect(),
        rows,
    })
}

fn cell(row: &AnalysisRow, field: usize) -> Option<&str> {
    row.values
        .get(field)?
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn decode_options() -> history::TypedDecodeOptions {
    let mode = decoding();
    history::TypedDecodeOptions {
        typed_calendar: matches!(
            mode,
            StudioDecoding::Calendar | StudioDecoding::CalendarNumeric
        ),
        typed_numeric: matches!(
            mode,
            StudioDecoding::Numeric | StudioDecoding::CalendarNumeric
        ),
        ..Default::default()
    }
}

pub(crate) fn numeric(value: &str) -> Option<f64> {
    if value.contains(',') {
        let options = decode_options();
        // A single comma without a decimal point can be a decimal separator.
        // Leave units, mixed conventions and ambiguous values for explicit scope.
        if !options.typed_numeric || (!value.contains('.') && value.matches(',').count() == 1) {
            return None;
        }
        let body = value.strip_prefix(['+', '-']).unwrap_or(value);
        if !body
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b',' | b'.'))
            || body.ends_with('.')
        {
            return None;
        }
        return history::decode_numeric(value, options)
            .ok()
            .map(|number| number.value);
    }
    // A finite magnitude bound leaves room to compute squared distances and sums.
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.abs() <= 1e100)
}

// Match the table precision before JSON persistence. Model qualification and
// hashing use full precision, while charts must replay exactly across readers.
fn model_mark(
    label: impl Into<String>,
    value: f64,
) -> Option<fleetworks_contracts::analysis::ChartMark> {
    let shown = serde_json::from_str::<f64>(&number(value)).ok()?;
    fleetworks_contracts::analysis::ChartMark::numeric(label, shown)
}

fn number(value: f64) -> String {
    if value == 0.0 || (0.001..10_000.0).contains(&value.abs()) {
        format!("{value:.3}")
    } else {
        format!("{value:.3e}")
    }
}

fn preview(value: &str) -> String {
    let mut chars = value.chars();
    let mut display: String = chars
        .by_ref()
        .take(80)
        .map(|char| if char.is_control() { ' ' } else { char })
        .collect();
    if chars.next().is_some() {
        display.push('…');
    }
    display
}
