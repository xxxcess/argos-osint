//! Analysis receipts live on the same transactional fence as their Jobs task.

use anyhow::Result;
use fleetworks_contracts::analysis::AnalysisCoverage;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::EvidenceResolution;
use fleetworks_contracts::analysis::EvidenceUnavailableReason;
use fleetworks_contracts::analysis::ExplorationContext;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::FindingProvenance;
use fleetworks_contracts::analysis::ProductBuildAttempt;
use fleetworks_contracts::analysis::ProductBuildPlan;
use fleetworks_contracts::analysis::ProductBuildPublication;
use fleetworks_contracts::analysis::PublishedProduct;
use fleetworks_contracts::analysis::SelectionProducer;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::OPERATOR_SELECTED_EXPLORATION_POLICY;
use fleetworks_contracts::analysis::UNKNOWN_PROVENANCE;
use fleetworks_contracts::analysis::{AnalysisRun, AnalysisScope, Lens, RunStatus, StageStatus};
use fleetworks_contracts::context::ActivityScope;
use surrealdb::types::{RecordId, SurrealValue};

use super::super::job_dispatch::{self, DeliveryLease};
use super::super::jobs::{self, rid, run as query, take};
use super::super::jobs_view;
use super::super::repo::Repository;
use super::super::tx::{run_tx, RetryPolicy, Tx, TxError};
use super::{graph, hash, scoped_dataset_in, SOURCE_CHANGED};

const ALGORITHM_VERSION: &str = "deterministic-v4";
const MAX_ACTIVE_RUNS: i64 = 8;
const MAX_ARTIFACT_BYTES: usize = 2 * 1024 * 1024;
const MAX_BUILD_PLAN_BYTES: usize = 32 * 1024;

fn scope_key(scope: &AnalysisScope) -> Result<String, TxError> {
    scope_key_for(scope, ALGORITHM_VERSION)
}

fn scope_key_for(scope: &AnalysisScope, version: &str) -> Result<String, TxError> {
    let encoded = serde_json::to_string(scope).map_err(|_| invalid("analysis_scope_invalid"))?;
    Ok(hash(&[version, &encoded]))
}

fn compatible_scope_keys(scope: &AnalysisScope) -> Result<Vec<String>, TxError> {
    Ok(vec![
        scope_key(scope)?,
        scope_key_for(scope, "deterministic-v3")?,
        scope_key_for(scope, "deterministic-v2")?,
        scope_key_for(scope, "deterministic-v1")?,
    ])
}

fn source_key(scope: &AnalysisScope) -> Result<String, TxError> {
    let source =
        serde_json::to_string(&scope.dataset).map_err(|_| invalid("analysis_scope_invalid"))?;
    Ok(hash(&["analysis-source-v1", &source, &scope.revision]))
}

fn invalid(reason: &str) -> TxError {
    TxError::Abort(reason.to_owned())
}

fn encode(run: &AnalysisRun) -> Result<String, TxError> {
    let encoded = serde_json::to_string(run).map_err(|_| invalid("analysis_artifact_invalid"))?;
    if encoded.len() > MAX_ARTIFACT_BYTES {
        return Err(invalid("analysis_artifact_limit"));
    }
    Ok(encoded)
}

// Findings already present in an admitted or recovered checkpoint were
// computed earlier. Do not assign them this worker's producer metadata.
fn preserve_legacy_provenance(run: &mut AnalysisRun) {
    for finding in &mut run.findings {
        if finding.provenance.is_none() {
            finding.provenance = Some(finding.resolved_provenance());
        }
    }
}

fn covered_stages(run: &AnalysisRun) -> i64 {
    run.receipts
        .iter()
        .take_while(|receipt| {
            matches!(receipt.status, StageStatus::Complete | StageStatus::Skipped)
        })
        .count() as i64
}

/// Create the initial checkpoint in the transaction admitting its Jobs task.
pub async fn insert_run_in(tx: &Tx, owner: &str, run: &AnalysisRun) -> Result<(), TxError> {
    insert_run_with_plan(tx, owner, run, None, None).await
}

/// Create the Jobs checkpoint and confirmed plan under the profile fence.
pub async fn insert_confirmed_build_in(
    tx: &Tx,
    owner: &str,
    run: &AnalysisRun,
    profile_key: &str,
    plan: &ProductBuildPlan,
) -> Result<(), TxError> {
    insert_run_with_plan(tx, owner, run, Some((profile_key, plan)), None).await
}

/// Persist the initial profile-backed graph and selected action under the same
/// fence that admits its Jobs task.
pub async fn insert_exploration_in(
    tx: &Tx,
    owner: &str,
    run: &AnalysisRun,
    profile_key: &str,
    plan: &ProductBuildPlan,
    context: &ExplorationContext,
    previous: Option<&AnalysisExploration>,
) -> Result<(), TxError> {
    if context.profile_job_id != plan.config.profile_job_id
        || !context.eligible_lenses.contains(&run.lens)
        || context.previous_job_id.as_deref()
            != previous.map(|previous| previous.run.job_id.as_str())
    {
        return Err(invalid("analysis_plan_mismatch"));
    }
    if let Some(previous) = previous {
        confirm_exploration_predecessor(tx, owner, run, context, previous).await?;
    }
    let mut encoded =
        serde_json::to_string(context).map_err(|_| invalid("analysis_plan_invalid"))?;
    if encoded.len() > MAX_BUILD_PLAN_BYTES {
        let mut compact = context.clone();
        // Retain the incumbent profile views and admission budget first.
        compact.roadmap = None;
        if let Some(receipt) = &mut compact.selection_receipt {
            receipt.evidence = None;
        }
        encoded = serde_json::to_string(&compact).map_err(|_| invalid("analysis_plan_invalid"))?;
        if encoded.len() > MAX_BUILD_PLAN_BYTES && !compact.histograms.is_empty() {
            compact.histograms.clear();
            compact.scatter.clear();
            encoded =
                serde_json::to_string(&compact).map_err(|_| invalid("analysis_plan_invalid"))?;
        }
    }
    if encoded.len() > MAX_BUILD_PLAN_BYTES {
        return Err(invalid("analysis_plan_limit"));
    }
    insert_run_with_plan(tx, owner, run, Some((profile_key, plan)), Some(encoded)).await
}

async fn confirm_exploration_predecessor(
    tx: &Tx,
    owner: &str,
    run: &AnalysisRun,
    context: &ExplorationContext,
    previous: &AnalysisExploration,
) -> Result<(), TxError> {
    if !previous.can_advance()
        || previous.context.profile_job_id != context.profile_job_id
        || context.eligible_lenses.iter().any(|lens| {
            *lens == previous.run.lens || !previous.context.eligible_lenses.contains(lens)
        })
    {
        return Err(invalid("analysis_exploration_changed"));
    }
    let id = &previous.run.job_id;
    jobs::bump(tx, "job_guard", id).await?;
    let mut reply = query(
        tx,
        tx.query(
            "SELECT VALUE true FROM ONLY $row WHERE owner=$owner AND source_hash=$source
             AND exploration != NONE AND published=true AND $job.state='completed'
             AND !record::exists($retired)",
        )
        .bind(("row", rid("analysis_run", id)))
        .bind(("job", rid("job", id)))
        .bind(("retired", rid("job_retirement", id)))
        .bind(("owner", owner.to_owned()))
        .bind(("source", source_key(&run.scope)?)),
    )
    .await?;
    if take::<Option<bool>>(&mut reply, 0)? != Some(true) {
        return Err(invalid("analysis_exploration_changed"));
    }
    Ok(())
}

async fn insert_run_with_plan(
    tx: &Tx,
    owner: &str,
    run: &AnalysisRun,
    confirmed: Option<(&str, &ProductBuildPlan)>,
    exploration: Option<String>,
) -> Result<(), TxError> {
    lock_admission_in(tx, owner).await?;
    if scoped_dataset_in(tx, owner, &run.scope).await?.is_none() {
        return Err(invalid(SOURCE_CHANGED));
    }
    let build_plan = if let Some((profile_key, plan)) = confirmed {
        if run.scope != plan.config.scope
            || run.lens != plan.config.lens
            || run.mode != plan.config.mode
        {
            return Err(invalid("analysis_plan_mismatch"));
        }
        super::profile::confirm_profile_in(tx, owner, profile_key, &plan.config.profile_job_id)
            .await?;
        if exploration.is_none() {
            let encoded =
                serde_json::to_string(plan).map_err(|_| invalid("analysis_plan_invalid"))?;
            if encoded.len() > MAX_BUILD_PLAN_BYTES {
                return Err(invalid("analysis_plan_limit"));
            }
            Some(encoded)
        } else {
            None
        }
    } else {
        None
    };
    check_admission_in(tx, owner).await?;
    let payload = if run
        .findings
        .iter()
        .any(|finding| finding.provenance.is_none())
    {
        let mut checkpoint = run.clone();
        preserve_legacy_provenance(&mut checkpoint);
        encode(&checkpoint)?
    } else {
        encode(run)?
    };
    query(
        tx,
        tx.query(
            "CREATE $row SET owner=$owner, scope_hash=$scope, source_hash=$source,
             lens=$lens, covered=$covered, published=false,
             saved_at=time::now(), payload=$payload, build_plan=$build_plan,
             exploration=$exploration RETURN NONE",
        )
        .bind(("row", rid("analysis_run", &run.job_id)))
        .bind(("owner", owner.to_owned()))
        .bind(("scope", scope_key(&run.scope)?))
        .bind(("source", source_key(&run.scope)?))
        .bind(("lens", run.lens.id()))
        .bind(("covered", covered_stages(run)))
        .bind(("payload", payload))
        .bind(("build_plan", build_plan))
        .bind(("exploration", exploration)),
    )
    .await?;
    Ok(())
}

pub(super) async fn lock_admission_in(tx: &Tx, owner: &str) -> Result<(), TxError> {
    jobs::bump(tx, "job_guard", &format!("analysis-admission-{owner}")).await
}

pub(super) async fn check_admission_in(tx: &Tx, owner: &str) -> Result<(), TxError> {
    let mut active = query(
        tx,
        tx.query(
            "SELECT VALUE id FROM analysis_run WHERE owner=$owner AND
             type::record('job', record::id(id)).state IN ['queued','running','reconciling']
             LIMIT $limit;
             SELECT VALUE id FROM analysis_profile WHERE owner=$owner AND
             type::record('job', record::id(id)).state IN ['queued','running','reconciling']
             LIMIT $limit",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("limit", MAX_ACTIVE_RUNS)),
    )
    .await?;
    let running =
        take::<Vec<RecordId>>(&mut active, 0)?.len() + take::<Vec<RecordId>>(&mut active, 1)?.len();
    if running >= MAX_ACTIVE_RUNS as usize {
        return Err(invalid("analysis_admission_busy"));
    }
    Ok(())
}

#[derive(SurrealValue)]
struct VisibleRun {
    payload: String,
    state: String,
}

impl VisibleRun {
    fn decode(self) -> Result<AnalysisRun> {
        let mut run: AnalysisRun = serde_json::from_str(&self.payload)?;
        preserve_legacy_provenance(&mut run);
        run.status = match self.state.as_str() {
            "running" | "reconciling" => RunStatus::Running,
            "completed" => RunStatus::Completed,
            "failed" => RunStatus::Failed,
            "cancelled" => RunStatus::Cancelled,
            _ => RunStatus::Queued,
        };
        let next = run
            .receipts
            .iter_mut()
            .find(|stage| matches!(stage.status, StageStatus::Pending | StageStatus::Running));
        if let Some(stage) = next {
            match run.status {
                RunStatus::Cancelled => {
                    stage.status = StageStatus::Cancelled;
                    stage.detail = Some("Job cancelled.".to_owned());
                }
                RunStatus::Failed => {
                    stage.status = StageStatus::Failed;
                    stage.detail = Some("The job ended before this stage could finish.".to_owned());
                }
                RunStatus::Queued if stage.status == StageStatus::Running => {
                    stage.status = StageStatus::Pending;
                    stage.detail = Some("Waiting for the worker to resume.".to_owned());
                }
                _ => {}
            }
        }
        Ok(run)
    }
}

const READ_RUN: &str = "SELECT payload, $job.state AS state FROM ONLY $row
     WHERE owner=$owner AND record::exists($job) AND !record::exists($retired)";

/// Project current Jobs lifecycle state onto this registered owner's receipt.
pub async fn read_run(repo: &Repository, owner: &str, job_id: &str) -> Result<Option<AnalysisRun>> {
    let mut output = repo
        .db()
        .query(READ_RUN)
        .bind(("row", rid("analysis_run", job_id)))
        .bind(("job", rid("job", job_id)))
        .bind(("retired", rid("job_retirement", job_id)))
        .bind(("owner", owner.to_owned()))
        .await?
        .check()?;
    let row: Option<VisibleRun> = output.take(0)?;
    row.map(VisibleRun::decode).transpose()
}

pub(in crate::storage) async fn read_run_in(
    tx: &Tx,
    owner: &str,
    job_id: &str,
) -> Result<Option<AnalysisRun>, TxError> {
    let mut output = query(
        tx,
        tx.query(READ_RUN)
            .bind(("row", rid("analysis_run", job_id)))
            .bind(("job", rid("job", job_id)))
            .bind(("retired", rid("job_retirement", job_id)))
            .bind(("owner", owner.to_owned())),
    )
    .await?;
    let row: Option<VisibleRun> = take(&mut output, 0)?;
    row.map(VisibleRun::decode)
        .transpose()
        .map_err(|_| TxError::Abort("invalid stored analysis run".to_owned()))
}

#[derive(SurrealValue)]
struct VisibleBuild {
    payload: String,
    state: String,
    build_plan: String,
    published: bool,
    phase: String,
    failure_reason: String,
}

impl VisibleBuild {
    fn decode(self) -> Result<ProductBuildAttempt> {
        let plan: ProductBuildPlan = serde_json::from_str(&self.build_plan)?;
        let run = VisibleRun {
            payload: self.payload,
            state: self.state,
        }
        .decode()?;
        anyhow::ensure!(
            run.scope == plan.config.scope
                && run.lens == plan.config.lens
                && run.mode == plan.config.mode,
            "confirmed product and saved run differ"
        );
        let mut attempt = ProductBuildAttempt::new(run, &plan);
        attempt.phase = (!self.phase.is_empty()).then_some(self.phase);
        attempt.failure_reason = (!self.failure_reason.is_empty()).then_some(self.failure_reason);
        if self.published && attempt.run.status == RunStatus::Completed {
            let verified = attempt.run.receipts.iter().any(|receipt| {
                receipt.stage == Stage::Verify && receipt.status == StageStatus::Complete
            });
            let published = attempt.run.receipts.iter().find(|receipt| {
                receipt.stage == Stage::Publish && receipt.status == StageStatus::Complete
            });
            if let Some(receipt) = published.filter(|_| verified) {
                attempt.publication = Some(ProductBuildPublication::new(
                    &attempt,
                    receipt.rows_read,
                    receipt.rows_total,
                ));
            }
        }
        Ok(attempt)
    }
}

/// Read an exact confirmed attempt after the API authorizes its saved request.
pub async fn read_build_attempt(
    repo: &Repository,
    owner: &str,
    job_id: &str,
) -> Result<Option<ProductBuildAttempt>> {
    let mut output = repo
        .db()
        .query(
            "SELECT payload, build_plan, (published ?? false) AS published, $job.state AS state,
         $job.phase AS phase, $job.error_summary AS failure_reason FROM ONLY $row
         WHERE owner=$owner AND build_plan != NONE AND record::exists($job)
         AND !record::exists($retired)",
        )
        .bind(("row", rid("analysis_run", job_id)))
        .bind(("job", rid("job", job_id)))
        .bind(("retired", rid("job_retirement", job_id)))
        .bind(("owner", owner.to_owned()))
        .await?
        .check()?;
    let row: Option<VisibleBuild> = output.take(0)?;
    row.map(VisibleBuild::decode).transpose()
}

#[derive(SurrealValue)]
struct VisibleExploration {
    payload: String,
    state: String,
    exploration: String,
    published: bool,
}

impl VisibleExploration {
    fn decode(self) -> Result<AnalysisExploration> {
        let run = VisibleRun {
            payload: self.payload,
            state: self.state,
        }
        .decode()?;
        let context = serde_json::from_str::<ExplorationContext>(&self.exploration)?;
        anyhow::ensure!(
            context.eligible_lenses.contains(&run.lens),
            "exploration choice and saved run differ"
        );
        let mut exploration = AnalysisExploration::new(run, context);
        if self.published && exploration.run.status == RunStatus::Completed {
            exploration.publication = Some(PublishedProduct::new(
                exploration.run.lens,
                exploration.run.job_id.clone(),
            ));
        }
        Ok(exploration)
    }
}

/// Read the pinned graph and current snapshot from one already-authorized job.
pub async fn read_exploration(
    repo: &Repository,
    owner: &str,
    job_id: &str,
) -> Result<Option<AnalysisExploration>> {
    let mut output = repo
        .db()
        .query(
            "SELECT payload, exploration, (published ?? false) AS published, $job.state AS state
             FROM ONLY $row WHERE owner=$owner AND exploration != NONE
             AND record::exists($job) AND !record::exists($retired)",
        )
        .bind(("row", rid("analysis_run", job_id)))
        .bind(("job", rid("job", job_id)))
        .bind(("retired", rid("job_retirement", job_id)))
        .bind(("owner", owner.to_owned()))
        .await?
        .check()?;
    let row: Option<VisibleExploration> = output.take(0)?;
    row.map(VisibleExploration::decode).transpose()
}

/// Find the newest authorized exploration for the selected dataset revision.
/// Lens-selected roles do not alter this revision-level lookup.
pub async fn latest_exploration(
    repo: &Repository,
    authority_scope: &str,
    activity_scope: &ActivityScope,
    scope: &AnalysisScope,
) -> Result<Option<AnalysisExploration>> {
    scope.validate()?;
    jobs_view::validate_activity_scope(authority_scope, activity_scope)?;
    let membership = jobs_view::activity_membership();
    let private = jobs_view::activity_private();
    let mut output = repo
        .db()
        .query(format!(
            "SELECT id, saved_at, payload, exploration, (published ?? false) AS published,
                type::record('job', record::id(id)).state AS state FROM analysis_run
             WHERE owner=$activity_node AND source_hash=$source AND exploration != NONE
             AND record::exists(type::record('job', record::id(id)))
             AND !record::exists(type::record('job_retirement', record::id(id)))
             AND ({membership}) AND ({private}) ORDER BY saved_at DESC, id ASC LIMIT 1"
        ))
        .bind(("source", source_key(scope)?))
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", activity_scope.deployment_id.clone()))
        .bind(("activity_node", activity_scope.workstation_id.clone()))
        .await?
        .check()?;
    let rows: Vec<VisibleExploration> = output.take(0)?;
    rows.into_iter()
        .next()
        .map(VisibleExploration::decode)
        .transpose()
}

async fn find_run(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    lens: Lens,
    reusable: bool,
) -> Result<Option<AnalysisRun>> {
    scope.validate()?;
    let ordering = if reusable {
        "covered DESC, saved_at DESC, id ASC"
    } else {
        "saved_at DESC, id ASC"
    };
    let scopes = if reusable {
        vec![scope_key(scope)?]
    } else {
        compatible_scope_keys(scope)?
    };
    let mut output = repo
        .db()
        .query(format!(
            "SELECT id, covered, saved_at, payload, type::record('job',record::id(id)).state AS state
             FROM analysis_run WHERE owner=$owner AND scope_hash IN $scopes AND lens=$lens
             AND record::exists(type::record('job',record::id(id)))
             AND !record::exists(type::record('job_retirement',record::id(id)))
             ORDER BY {ordering} LIMIT 1"
        ))
        .bind(("owner", owner.to_owned()))
        .bind(("scopes", scopes))
        .bind(("lens", lens.id()))
        .await?
        .check()?;
    let rows: Vec<VisibleRun> = output.take(0)?;
    rows.into_iter().next().map(VisibleRun::decode).transpose()
}

/// Restore the most recently updated job for this exact lens and scope.
pub async fn latest_run(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    lens: Lens,
) -> Result<Option<AnalysisRun>> {
    find_run(repo, owner, scope, lens, false).await
}

/// Find at most one authorized verified publication per lens without loading
/// run payloads or constraining the field choices used to produce a result.
pub async fn latest_publications(
    repo: &Repository,
    authority_scope: &str,
    activity_scope: &ActivityScope,
    scope: &AnalysisScope,
) -> Result<Vec<PublishedProduct>> {
    use std::fmt::Write;

    scope.validate()?;
    jobs_view::validate_activity_scope(authority_scope, activity_scope)?;
    let membership = jobs_view::activity_membership();
    let private = jobs_view::activity_private();
    let mut script = String::new();
    for (index, _) in Lens::products().enumerate() {
        write!(
            script,
            "SELECT id, saved_at, record::id(id) AS job_id FROM analysis_run
             WHERE owner=$activity_node AND source_hash=$source AND lens=$lens{index} AND published=true
             AND type::record('job', record::id(id)).state='completed'
             AND !record::exists(type::record('job_retirement', record::id(id)))
             AND ({membership}) AND ({private}) ORDER BY saved_at DESC, id ASC LIMIT 1;"
        )?;
    }
    let mut lookup = repo
        .db()
        .query(script)
        .bind(("source", source_key(scope)?))
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", activity_scope.deployment_id.clone()))
        .bind(("activity_node", activity_scope.workstation_id.clone()));
    for (index, lens) in Lens::products().enumerate() {
        lookup = lookup.bind((format!("lens{index}"), lens.id()));
    }
    #[derive(SurrealValue)]
    struct ProductRow {
        job_id: String,
    }
    let mut output = lookup.await?.check()?;
    let mut published = Vec::new();
    for (index, lens) in Lens::products().enumerate() {
        let rows: Vec<ProductRow> = output.take(index)?;
        if let Some(row) = rows.into_iter().next() {
            published.push(PublishedProduct::new(lens, row.job_id));
        }
    }
    Ok(published)
}

/// Check private publications in the exact scope for a cited row.
pub async fn published_evidence_cites(
    repo: &Repository,
    authority_scope: &str,
    activity_scope: &ActivityScope,
    scope: &AnalysisScope,
    row_id: &str,
) -> Result<bool> {
    const PAGE_SIZE: i64 = 8;
    scope.validate()?;
    jobs_view::validate_activity_scope(authority_scope, activity_scope)?;
    let source = source_key(scope)?;
    let scopes = compatible_scope_keys(scope)?;
    let encoded_row_id = serde_json::to_string(row_id)?;
    let membership = jobs_view::activity_membership();
    let private = jobs_view::activity_private();

    #[derive(SurrealValue)]
    struct Publication {
        id: RecordId,
        payload: String,
    }

    let mut after = None::<RecordId>;
    loop {
        let cursor = if after.is_some() {
            "AND id > $after"
        } else {
            ""
        };
        let mut page = repo.db().query(format!(
            "SELECT id, payload FROM analysis_run
             WHERE owner=$activity_node AND source_hash=$source AND scope_hash IN $scopes AND published=true
             AND type::record('job', record::id(id)).state='completed'
             AND !record::exists(type::record('job_retirement', record::id(id)))
             AND ({membership}) AND ({private}) AND string::contains(payload, $row_id)
             {cursor} ORDER BY id ASC LIMIT $limit"
        ))
        .bind(("source", source.clone()))
        .bind(("scopes", scopes.clone()))
        .bind(("row_id", encoded_row_id.clone()))
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", activity_scope.deployment_id.clone()))
        .bind(("activity_node", activity_scope.workstation_id.clone()))
        .bind(("limit", PAGE_SIZE));
        if let Some(last_id) = after {
            page = page.bind(("after", last_id));
        }
        let mut output = page.await?.check()?;
        let publications: Vec<Publication> = output.take(0)?;
        if publications.len() == PAGE_SIZE as usize {
            after = publications
                .last()
                .map(|publication| publication.id.clone());
        } else {
            after = None;
        }
        for publication in publications {
            // The indexed scope narrows the search and the serialized ID only
            // screens payloads. Authorize the exact scope and citation here.
            let run: AnalysisRun = serde_json::from_str(&publication.payload)?;
            if run.scope == *scope
                && run.findings.iter().any(|finding| {
                    finding
                        .collected_evidence_ids()
                        .iter()
                        .any(|id| id == row_id)
                })
            {
                return Ok(true);
            }
        }
        if after.is_none() {
            return Ok(false);
        }
    }
}

/// Find the longest reusable stage prefix, including interrupted checkpoints.
pub async fn reusable_run(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    lens: Lens,
) -> Result<Option<AnalysisRun>> {
    find_run(repo, owner, scope, lens, true).await
}

/// Load the stored plan for a trusted worker operating a durable delivery.
/// Public reads use owner-bound read_run and are projected from Jobs.
pub async fn run_for_worker(
    repo: &Repository,
    job_id: &str,
) -> Result<Option<(String, AnalysisRun)>> {
    #[derive(SurrealValue)]
    struct StoredRun {
        owner: String,
        payload: String,
    }

    let mut output = repo
        .db()
        .query("SELECT owner, payload FROM ONLY $row WHERE record::exists($job)")
        .bind(("row", rid("analysis_run", job_id)))
        .bind(("job", rid("job", job_id)))
        .await?
        .check()?;
    let row: Option<StoredRun> = output.take(0)?;
    row.map(|row| {
        let mut run = serde_json::from_str(&row.payload)?;
        preserve_legacy_provenance(&mut run);
        Ok((row.owner, run))
    })
    .transpose()
}

fn phase(run: &AnalysisRun) -> &'static str {
    run.receipts
        .iter()
        .find(|receipt| matches!(receipt.status, StageStatus::Running | StageStatus::Failed))
        .or_else(|| {
            run.receipts.iter().rev().find(|receipt| {
                matches!(receipt.status, StageStatus::Complete | StageStatus::Skipped)
            })
        })
        .map(|receipt| receipt.stage.label())
        .unwrap_or("Analysis")
}

fn stage_coverage(run: &AnalysisRun, stage: Stage) -> Option<AnalysisCoverage> {
    run.receipts
        .iter()
        .find(|receipt| receipt.stage == stage && receipt.coverage.is_some())
        .and_then(|receipt| receipt.coverage)
}

fn producer_for_run(exploration: Option<&str>) -> FindingProducer {
    let Some(raw) = exploration else {
        return FindingProducer::ExplicitRun;
    };
    let Ok(context) = serde_json::from_str::<ExplorationContext>(raw) else {
        return FindingProducer::Unknown;
    };
    if context.policy_version == OPERATOR_SELECTED_EXPLORATION_POLICY {
        return FindingProducer::ExplicitRun;
    }
    let Some(receipt) = context
        .selection_receipt
        .filter(|receipt| receipt.schema_version == 1)
    else {
        return FindingProducer::Unknown;
    };
    let model_or_policy = match receipt.producer {
        SelectionProducer::DeterministicRule => Some(context.policy_version),
        SelectionProducer::NeuralPolicy => receipt.used_model,
        _ => None,
    };
    FindingProducer::from_selection(
        receipt.producer,
        model_or_policy.filter(|identity| !identity.trim().is_empty()),
        context.previous_job_id.filter(|id| !id.trim().is_empty()),
    )
}

fn bind_finding_provenance(run: &mut AnalysisRun, owner: &str, producer: &FindingProducer) {
    let roles = crate::analysis::scope_roles(&run.scope);
    let revision = run.scope.revision.clone();
    let fallback_coverages: Vec<Option<AnalysisCoverage>> = run
        .findings
        .iter()
        .map(|finding| {
            finding
                .coverage
                .or_else(|| stage_coverage(run, finding.stage))
        })
        .collect();
    for (finding, coverage) in run.findings.iter_mut().zip(fallback_coverages) {
        if let Some(provenance) = &mut finding.provenance {
            // Computation receipts are written before the authorized owner is available.
            if provenance.revision == revision && provenance.owner == UNKNOWN_PROVENANCE {
                provenance.owner = owner.to_owned();
            }
            continue;
        }
        let method = if finding.method.trim().is_empty() {
            UNKNOWN_PROVENANCE.to_owned()
        } else {
            finding.method.clone()
        };
        let evidence_ids = finding.collected_evidence_ids();
        finding.provenance = Some(FindingProvenance::new(
            owner.to_owned(),
            revision.clone(),
            method,
            roles.clone(),
            coverage,
            evidence_ids,
            producer.clone(),
        ));
    }
}

/// Resolve a cited evidence row with an explicit `Unavailable` status when
/// the source has expired, been removed, or changed revision. Never substitutes
/// another source, revision, or owner.
pub async fn resolve_evidence(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    row_id: &str,
) -> Result<EvidenceResolution> {
    match super::evidence(repo, owner, scope, row_id).await {
        Ok(Some(row)) => Ok(EvidenceResolution::available(row)),
        Err(error) => match error.downcast_ref::<super::ScopeError>() {
            Some(super::ScopeError::SourceChanged) => Ok(EvidenceResolution::unavailable(
                EvidenceUnavailableReason::RevisionChanged,
                row_id.to_owned(),
                scope.revision.clone(),
            )),
            Some(super::ScopeError::Missing) => Ok(EvidenceResolution::unavailable(
                EvidenceUnavailableReason::SourceExpiredOrRemoved,
                row_id.to_owned(),
                scope.revision.clone(),
            )),
            _ => Err(error),
        },
        Ok(None) => match super::dataset_for_scope(repo, owner, scope).await {
            Ok(Some(_)) => Ok(EvidenceResolution::unavailable(
                EvidenceUnavailableReason::RowMissing,
                row_id.to_owned(),
                scope.revision.clone(),
            )),
            Ok(None) => Ok(EvidenceResolution::unavailable(
                EvidenceUnavailableReason::SourceExpiredOrRemoved,
                row_id.to_owned(),
                scope.revision.clone(),
            )),
            Err(error)
                if error.downcast_ref::<super::ScopeError>()
                    == Some(&super::ScopeError::SourceChanged) =>
            {
                Ok(EvidenceResolution::unavailable(
                    EvidenceUnavailableReason::RevisionChanged,
                    row_id.to_owned(),
                    scope.revision.clone(),
                ))
            }
            Err(error) => Err(error),
        },
    }
}

/// Commit the checkpoint under the exact lease, operation and Jobs guard.
/// Final output visibility and the finished task commit together.
pub async fn save_run_for_worker(
    repo: &Repository,
    lease: &DeliveryLease,
    run: &AnalysisRun,
    complete: bool,
) -> Result<bool, TxError> {
    if run.job_id != lease.task.job_id || lease.task.operation != super::POOL {
        return Err(invalid("analysis_lease_mismatch"));
    }
    let payload = encode(run)?;
    let scopes = compatible_scope_keys(&run.scope)?;
    let source = source_key(&run.scope)?;
    let product_stage = match run.lens {
        Lens::Spectrum => Stage::Extract,
        Lens::Sentinel => Stage::Vet,
        Lens::Nexus => Stage::Organize,
        _ => Stage::Analyze,
    };
    let published = complete
        && run.receipts.iter().any(|receipt| {
            receipt.stage == product_stage && receipt.status == StageStatus::Complete
        })
        && [Stage::Verify, Stage::Publish].into_iter().all(|stage| {
            run.receipts
                .iter()
                .any(|receipt| receipt.stage == stage && receipt.status == StageStatus::Complete)
        })
        && run.findings.iter().any(|finding| {
            finding.stage == Stage::Verify && finding.verification == Verification::Verified
        });
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let mut payload = payload.clone();
        let scopes = scopes.clone();
        let source = source.clone();
        async move {
            let now = jobs::ts(chrono::Utc::now());
            jobs::bump(&tx, "job_guard", &lease.task.root_id).await?;
            if !job_dispatch::holds_delivery(&tx, lease, &now).await? {
                return Ok(false);
            }
            let row = rid("analysis_run", &run.job_id);
            #[derive(SurrealValue)]
            struct RunMeta {
                owner: String,
                exploration: Option<String>,
            }
            let mut meta_out = query(
                &tx,
                tx.query("SELECT owner, exploration FROM ONLY $row")
                    .bind(("row", row.clone())),
            )
            .await?;
            let meta = take::<Option<RunMeta>>(&mut meta_out, 0)?
                .ok_or_else(|| invalid("analysis_plan_missing"))?;
            let producer = producer_for_run(meta.exploration.as_deref());
            let mut published_run = run.clone();
            if complete {
                if scoped_dataset_in(&tx, &meta.owner, &run.scope)
                    .await?
                    .is_none()
                {
                    return Err(invalid(SOURCE_CHANGED));
                }
                if run.receipts.iter().any(|receipt| {
                    receipt.stage == Stage::Publish && receipt.status == StageStatus::Complete
                }) {
                    let mut findings = Box::pin(graph::publish_in(&tx, &meta.owner, run)).await?;
                    if !findings.is_empty() {
                        crate::analysis::identify_findings(&run.job_id, &mut findings)
                            .map_err(|_| invalid("analysis_payload_invalid"))?;
                        findings.retain(|finding| {
                            !published_run
                                .findings
                                .iter()
                                .any(|saved| saved.id == finding.id)
                        });
                        published_run.findings.extend(findings);
                    }
                }
            }
            if !published_run.findings.is_empty() {
                bind_finding_provenance(&mut published_run, &meta.owner, &producer);
                payload = encode(&published_run)?;
            }
            let mut changed = query(
                &tx,
                tx.query(
                    "UPDATE $row SET payload=$payload, covered=$covered, source_hash=$source,
                     published=$published, saved_at=<datetime>$now
                     WHERE scope_hash IN $scopes AND lens=$lens RETURN VALUE id",
                )
                .bind(("row", row))
                .bind(("payload", payload))
                .bind(("covered", covered_stages(run)))
                .bind(("source", source))
                .bind(("published", published))
                .bind(("scopes", scopes))
                .bind(("lens", run.lens.id()))
                .bind(("now", now.clone())),
            )
            .await?;
            if take::<Vec<RecordId>>(&mut changed, 0)?.len() != 1 {
                return Err(invalid("analysis_plan_mismatch"));
            }
            query(
                &tx,
                tx.query(
                    "UPDATE $job SET progress_done=$done, progress_total=$total,
                     phase=$phase, updated_at=<datetime>$now RETURN NONE",
                )
                .bind(("job", rid("job", &run.job_id)))
                .bind(("done", covered_stages(run)))
                .bind(("total", run.receipts.len() as i64))
                .bind(("phase", phase(run)))
                .bind(("now", now.clone())),
            )
            .await?;
            if complete {
                job_dispatch::complete_delivery_in(
                    &tx,
                    &lease.task,
                    &format!("analysis:{}", run.job_id),
                    &now,
                )
                .await?;
            }
            Ok(true)
        }
    })
    .await
    .map(|committed| committed.value)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::CoverageMethod;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::Finding;
    use fleetworks_contracts::analysis::RunMode;
    use fleetworks_contracts::analysis::SelectionReceipt;
    use fleetworks_contracts::analysis::SelectionStage;
    use fleetworks_contracts::analysis::StageReceipt;

    use super::*;

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn published_evidence_finds_older_private_citation_after_a_full_page() {
        use fleetworks_contracts::analysis::{DatasetKey, Finding, RunMode};
        use fleetworks_contracts::connect::RegistrationEnsureRequest;
        use fleetworks_contracts::context::{JobOrigin, OriginSource, RegisteredContext};

        use crate::storage::analysis::POOL;
        use crate::storage::connect_registry::{self, RegistryAuthority};
        use crate::storage::job_context::InteractiveAdmission;
        use crate::storage::open::Target;

        async fn register(
            repo: &Repository,
            authority: &RegistryAuthority,
            node: &str,
        ) -> RegisteredContext {
            let receipt = connect_registry::ensure(
                repo,
                authority,
                &RegistrationEnsureRequest::new(
                    format!("evidence-replay-{node}"),
                    None,
                    format!("evidence-replay-{node}-installation"),
                ),
            )
            .await
            .unwrap()
            .receipt;
            connect_registry::registration_context(
                repo,
                authority,
                &receipt.registration_id,
                receipt.revision,
            )
            .await
            .unwrap()
        }

        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: directory.path().join("db"),
            },
            "fixture",
            "evidence_replay",
        )
        .await
        .unwrap();
        let db = repo.db();
        crate::storage::bootstrap::ensure_network_identity(db)
            .await
            .unwrap();
        connect_registry::initialize_control(db).await.unwrap();
        job_dispatch::enable_pool(db, POOL).await.unwrap();
        let authority =
            RegistryAuthority::new("fixture-scope", "fixture-native", "fixture-access").unwrap();
        let owner = register(&repo, &authority, "owner").await;
        let other = register(&repo, &authority, "other").await;
        assert_ne!(owner.workstation_id, other.workstation_id);
        let activity_scope = ActivityScope::for_workstation(&owner);
        let scope = AnalysisScope::new(DatasetKey::Actors, "fixture-revision".to_owned());

        let admission = |context: &RegisteredContext, request_id: &str| {
            InteractiveAdmission::native(
                authority.clone(),
                context.clone(),
                JobOrigin::new(
                    context,
                    OriginSource::Native,
                    request_id.to_owned(),
                    chrono::Utc::now().to_rfc3339(),
                    0,
                    Vec::new(),
                ),
            )
            .unwrap()
        };

        let scope_hash = scope_key(&scope).unwrap();
        let source_hash = source_key(&scope).unwrap();
        for index in 0..=8 {
            let id = format!("publication-{index:02}");
            let created_at = chrono::Utc::now();
            job_dispatch::submit_interactive(
                db,
                &jobs::NewJob {
                    id: &id,
                    parent: None,
                    kind: "analysis",
                    operation: POOL,
                    created_at,
                },
                &jobs::NewTask {
                    id: &format!("{id}-pipeline"),
                    job: &id,
                    pool: POOL,
                    operation: POOL,
                    input_hash: "fixture",
                    priority: 0,
                    deps: Vec::new(),
                    created_at,
                },
                &admission(&owner, &id),
            )
            .await
            .unwrap();
            let mut run =
                AnalysisRun::new(id.clone(), scope.clone(), Lens::Spectrum, RunMode::Continue);
            run.status = RunStatus::Completed;
            // A title matching the sought ID is a prefilter hit, but only the
            // older publication cites it. The first page contains eight hits.
            let mut finding = Finding::new(
                "expired-row".to_owned(),
                String::new(),
                "Fixture method".to_owned(),
                Verification::Observed,
            );
            let saved_at = if index == 8 {
                finding.evidence.push("expired-row".to_owned());
                "2026-12-01T00:00:00Z"
            } else {
                "2026-12-02T00:00:00Z"
            };
            run.findings.push(finding);
            db.query(
                "CREATE $run SET owner=$owner, scope_hash=$scope, source_hash=$source, lens=$lens,
                 covered=7, saved_at=<datetime>$saved_at, payload=$payload, published=true RETURN NONE;
                 UPDATE $job SET state='completed' RETURN NONE;",
            )
            .bind(("run", rid("analysis_run", &id)))
            .bind(("job", rid("job", &id)))
            .bind(("owner", owner.workstation_id.clone()))
            .bind(("scope", scope_hash.clone()))
            .bind(("source", source_hash.clone()))
            .bind(("lens", run.lens.id()))
            .bind(("saved_at", saved_at))
            .bind(("payload", encode(&run).unwrap()))
            .await
            .unwrap()
            .check()
            .unwrap();
        }

        assert!(published_evidence_cites(
            &repo,
            authority.scope_id(),
            &activity_scope,
            &scope,
            "expired-row"
        )
        .await
        .unwrap());
        let mut adjacent = scope.clone();
        adjacent.fields.push("other-field".to_owned());
        assert!(!published_evidence_cites(
            &repo,
            authority.scope_id(),
            &activity_scope,
            &adjacent,
            "expired-row"
        )
        .await
        .unwrap());
        assert!(!published_evidence_cites(
            &repo,
            authority.scope_id(),
            &ActivityScope::for_workstation(&other),
            &scope,
            "expired-row",
        )
        .await
        .unwrap());

        let shared = admission(&other, "shared-publication");
        run_tx(db, RetryPolicy::default(), |tx| {
            let shared = &shared;
            async move { shared.record_in(&tx, "publication-08", POOL, false).await }
        })
        .await
        .unwrap();
        assert!(!published_evidence_cites(
            &repo,
            authority.scope_id(),
            &activity_scope,
            &scope,
            "expired-row"
        )
        .await
        .unwrap());
    }

    #[test]
    fn finding_provenance_uses_the_rule_policy_when_a_scoring_model_abstains() {
        let mut context = ExplorationContext::new(
            "Fixture source".to_owned(),
            "fixture-profile".to_owned(),
            vec![],
            24,
            vec![Lens::Spectrum],
            "Fixture policy".to_owned(),
        );
        let mut receipt = SelectionReceipt::new(SelectionProducer::DeterministicRule);
        receipt.used_model = Some("attempted-neural-model".to_owned());
        receipt.model_stage = Some(SelectionStage::AllScoresBelowThreshold);
        context.selection_receipt = Some(receipt);

        let saved = serde_json::to_string(&context).unwrap();
        assert_eq!(
            producer_for_run(Some(&saved)),
            FindingProducer::DeterministicRule {
                policy_version: Some(context.policy_version.clone()),
            }
        );

        let mut receipt = SelectionReceipt::new(SelectionProducer::NeuralPolicy);
        receipt.used_model = Some("selected-neural-model".to_owned());
        context.selection_receipt = Some(receipt);
        let saved = serde_json::to_string(&context).unwrap();
        assert_eq!(
            producer_for_run(Some(&saved)),
            FindingProducer::NeuralPolicy {
                model: Some("selected-neural-model".to_owned()),
            }
        );

        context.selection_receipt = None;
        let saved = serde_json::to_string(&context).unwrap();
        assert_eq!(producer_for_run(Some(&saved)), FindingProducer::Unknown);
        assert_eq!(producer_for_run(None), FindingProducer::ExplicitRun);
    }

    #[test]
    fn finding_provenance_preserves_unknown_model_identity_on_incomplete_receipts() {
        let mut context = ExplorationContext::new(
            "Fixture source".to_owned(),
            "fixture-profile".to_owned(),
            vec![],
            24,
            vec![Lens::Spectrum],
            "Fixture policy".to_owned(),
        );
        let mut receipt = SelectionReceipt::new(SelectionProducer::NeuralPolicy);
        receipt.model_stage = Some(SelectionStage::Selected);
        context.selection_receipt = Some(receipt.clone());
        let saved = serde_json::to_string(&context).unwrap();
        assert_eq!(
            producer_for_run(Some(&saved)),
            FindingProducer::NeuralPolicy { model: None }
        );

        receipt.schema_version = u8::MAX;
        receipt.used_model = Some("unrecognized-model".to_owned());
        context.selection_receipt = Some(receipt);
        let saved = serde_json::to_string(&context).unwrap();
        assert_eq!(producer_for_run(Some(&saved)), FindingProducer::Unknown);
    }

    #[test]
    fn finding_provenance_never_borrows_coverage_from_another_stage() {
        let scope = AnalysisScope::new(DatasetKey::Actors, "fixture-revision".to_owned());
        let mut run = AnalysisRun::new(
            "fixture-job".to_owned(),
            scope,
            Lens::Spectrum,
            RunMode::Continue,
        );
        let stage_coverage = AnalysisCoverage::new(CoverageMethod::FullScan, 60, Some(60));
        let mut extract = StageReceipt::new(Stage::Extract, StageStatus::Complete);
        extract.coverage = Some(stage_coverage);
        run.receipts = vec![
            extract,
            StageReceipt::new(Stage::Analyze, StageStatus::Complete),
        ];
        for stage in [Stage::Extract, Stage::Analyze] {
            run.findings.push(
                Finding::new(
                    "Fixture finding".to_owned(),
                    String::new(),
                    "Fixture method v1".to_owned(),
                    Verification::Observed,
                )
                .with_stage(stage),
            );
        }
        bind_finding_provenance(&mut run, "fixture-owner", &FindingProducer::ExplicitRun);
        assert_eq!(
            run.findings[0].resolved_provenance().coverage,
            Some(stage_coverage)
        );
        assert_eq!(run.findings[1].resolved_provenance().coverage, None);
    }
}
