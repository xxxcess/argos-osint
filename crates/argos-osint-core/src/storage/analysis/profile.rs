//! A revision-scoped SurrealDB profile under the analysis lane's delivery fence.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use anyhow::Result;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::ExplorationContext;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildConfig;
use fleetworks_contracts::analysis::ProductBuildPlan;
use fleetworks_contracts::analysis::RunStatus;
use surrealdb::types::RecordId;
use surrealdb::types::SurrealValue;

use crate::analysis::deep_sets::DeepSetsPolicy;
use crate::analysis::ProposalLimit;
use crate::osint::manual::DurableToolOutcome;

use super::super::job_dispatch;
use super::super::job_dispatch::DeliveryLease;
use super::super::job_resources::{CpuSlice, Grant};
use super::super::jobs;
use super::super::jobs::rid;
use super::super::jobs::run as query;
use super::super::jobs::take;
use super::super::repo::Repository;
use super::super::tx::run_tx;
use super::super::tx::RetryPolicy;
use super::super::tx::Tx;
use super::super::tx::TxError;
use super::csv_row_key;
use super::hash;
use super::record_range;
use super::scoped_dataset_in;
use super::ScopeError;
use super::MAX_ANALYSIS_PAGE_ROWS;
use super::SOURCE_CHANGED;

mod checkpoint;
mod continuation;
mod eligibility;
mod recommendation;
use checkpoint::Checkpoint;
use checkpoint::POLICY_VERSION;
use continuation::rank_product;
use continuation::select_explicit_lens;
use continuation::select_exploration;
use eligibility::ColumnFacts;

/// Dataset reconnaissance on the same lease and bulk pool as analysis jobs.
pub const PROFILE_OPERATION: &str = "dataset_profile";
const CHECKPOINT_ROWS: u64 = 1_024;
const MAX_PROFILE_BYTES: usize = 768 * 1_024;
const COVERAGE_MISMATCH: &str = "dataset_profile_coverage_mismatch";

impl Checkpoint {
    fn view(self, state: &str) -> DatasetProfile {
        let status = match state {
            "running" | "reconciling" => RunStatus::Running,
            "completed" => RunStatus::Completed,
            "failed" => RunStatus::Failed,
            "cancelled" => RunStatus::Cancelled,
            _ => RunStatus::Queued,
        };
        let products = recommendation::profile_products(&self, status == RunStatus::Completed);
        let mut profile = DatasetProfile::new(self.job_id, self.total_rows, &[]);
        profile.status = status;
        profile.rows_profiled = self.rows_profiled;
        profile.columns = self.columns.iter().map(ColumnFacts::view).collect();
        profile.products = products;
        profile.failure_reason = match status {
            RunStatus::Failed => {
                Some("Profiling stopped before the dataset was verified.".to_owned())
            }
            RunStatus::Cancelled => Some("Profiling was cancelled.".to_owned()),
            _ => None,
        };
        profile
    }

    fn encode(&self) -> Result<String, TxError> {
        let mut payload =
            serde_json::to_string(self).map_err(|_| abort("dataset_profile_invalid"))?;
        // A guide is optional and must never crowd out a viable checkpoint.
        if payload.len() > MAX_PROFILE_BYTES {
            let mut original: Self =
                serde_json::from_str(&payload).map_err(|_| abort("dataset_profile_invalid"))?;
            // Optional row-week details must never cost an existing profile its guide.
            original.joint_sample.drop_week_detail();
            payload =
                serde_json::to_string(&original).map_err(|_| abort("dataset_profile_invalid"))?;
            if payload.len() > MAX_PROFILE_BYTES && original.distributions.take().is_some() {
                payload = serde_json::to_string(&original)
                    .map_err(|_| abort("dataset_profile_invalid"))?;
            }
        }
        if payload.len() > MAX_PROFILE_BYTES {
            return Err(abort("dataset_profile_exceeds_budget"));
        }
        Ok(payload)
    }
}

fn abort(message: &str) -> TxError {
    TxError::Abort(message.to_owned())
}

/// Separate product-policy revisions and authenticated activity scopes.
pub fn profile_key(
    authority_scope: &str,
    deployment: &str,
    owner: &str,
    scope: &AnalysisScope,
) -> Result<String> {
    profile_key_with_proposals(
        authority_scope,
        deployment,
        owner,
        scope,
        ProposalLimit::One,
    )
}

/// Key a profile to the proposal mode under which it can feed new selections.
pub fn profile_key_with_proposals(
    authority_scope: &str,
    deployment: &str,
    owner: &str,
    scope: &AnalysisScope,
    proposals: ProposalLimit,
) -> Result<String> {
    let scope = serde_json::to_string(scope)?;
    let baseline = [POLICY_VERSION, authority_scope, deployment, owner, &scope];
    let mut parts = baseline.to_vec();
    if proposals == ProposalLimit::Three {
        parts.push("three-proposals");
    }
    let decoding = crate::analysis::decoding();
    let tag;
    if !decoding.is_baseline() {
        tag = serde_json::to_string(&decoding)?;
        parts.extend(["studio-decoding-v1", &tag]);
    }
    Ok(hash(&parts))
}

#[derive(SurrealValue)]
struct VisibleProfile {
    payload: String,
    state: String,
}

async fn visible_profile_in(
    tx: &Tx,
    owner: &str,
    key: &str,
) -> Result<Option<VisibleProfile>, TxError> {
    let mut output = query(
        tx,
        tx.query(
            "SELECT payload, type::record('job', record::id(id)).state AS state
             FROM analysis_profile WHERE owner=$owner AND scope_hash=$key
             AND record::exists(type::record('job', record::id(id)))
             AND !record::exists(type::record('job_retirement', record::id(id))) LIMIT 1",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("key", key.to_owned())),
    )
    .await?;
    let mut profiles: Vec<VisibleProfile> = take(&mut output, 0)?;
    Ok(profiles.pop())
}

/// Read the last committed profile checkpoint after checking its pinned source.
pub async fn read_profile(
    repo: &Repository,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
) -> Result<Option<DatasetProfile>> {
    checkpoint_for_scope(repo, owner, key, scope)
        .await?
        .map(|row| Ok(serde_json::from_str::<Checkpoint>(&row.payload)?.view(&row.state)))
        .transpose()
}

async fn checkpoint_for_scope(
    repo: &Repository,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
) -> Result<Option<VisibleProfile>> {
    scope.validate()?;
    let profile = run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        if scoped_dataset_in(&tx, owner, scope).await?.is_none() {
            return Ok(None);
        }
        visible_profile_in(&tx, owner, key).await
    })
    .await
    .map_err(super::scope_error)?;
    Ok(profile.value)
}

async fn completed_checkpoint(
    repo: &Repository,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
) -> Result<Option<Checkpoint>> {
    checkpoint_for_scope(repo, owner, key, scope)
        .await?
        .filter(|row| row.state == "completed")
        .map(|row| Ok(serde_json::from_str(&row.payload)?))
        .transpose()
}

fn trace_candidate_selection(
    profile: &Checkpoint,
    diagnostics: &recommendation::SelectionDiagnostics,
) {
    for candidate in &diagnostics.candidates {
        tracing::debug!(
            target: "fleetworks::studio",
            profile_job_id = %profile.job_id,
            candidate_id = %candidate.candidate_id,
            lens = candidate.lens.id(),
            rejection_stage = ?candidate.rejection_stage,
            selected = diagnostics.selected_candidate_id.as_deref() == Some(candidate.candidate_id.as_str()),
            "Dataset Studio proposal evaluated"
        );
    }
}

/// Select a configuration from the current authorized profile, if usable.
pub async fn recommend_product(
    repo: &Repository,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
) -> Result<Option<ProductBuildPlan>> {
    recommend_product_with_policy(repo, owner, key, scope, None, ProposalLimit::One).await
}

/// Prefer a supported policy decision and retain the same build validation.
pub async fn recommend_product_with_policy(
    repo: &Repository,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
    policy: Option<&DeepSetsPolicy>,
    proposals: ProposalLimit,
) -> Result<Option<ProductBuildPlan>> {
    let Some(profile) = completed_checkpoint(repo, owner, key, scope).await? else {
        return Ok(None);
    };
    let (ranked, mut receipt, comparison) = rank_product(&profile, policy, proposals, |_| true)?;
    let plan = match ranked {
        Some((plan, _)) => Some(plan),
        None => recommendation::suggest(&profile)?,
    };
    Ok(plan.map(|mut plan| {
        if comparison.is_some() {
            continuation::attach_evidence(&profile, &plan, &mut receipt, comparison);
        }
        plan.selection_receipt = Some(receipt);
        plan
    }))
}

/// Select one eligible lens from the pinned profile using the same bounded
/// recommendation policy and role validation as a direct product build.
pub async fn plan_exploration(
    repo: &Repository,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
    source_title: String,
) -> Result<Option<(ProductBuildPlan, ExplorationContext)>> {
    plan_exploration_with_policy(
        repo,
        owner,
        key,
        scope,
        source_title,
        None,
        ProposalLimit::One,
    )
    .await
}

/// Choose one validated lens with an optional portable ranking checkpoint.
pub async fn plan_exploration_with_policy(
    repo: &Repository,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
    source_title: String,
    policy: Option<&DeepSetsPolicy>,
    proposals: ProposalLimit,
) -> Result<Option<(ProductBuildPlan, ExplorationContext)>> {
    let Some(profile) = completed_checkpoint(repo, owner, key, scope).await? else {
        return Ok(None);
    };
    select_exploration(profile, scope, source_title, policy, proposals, None)
}

/// Choose only from distinct lenses in the previous run's pinned exploration.
pub async fn plan_next_exploration(
    repo: &Repository,
    owner: &str,
    key: &str,
    previous: &AnalysisExploration,
    lens: Option<Lens>,
    policy: Option<&DeepSetsPolicy>,
    proposals: ProposalLimit,
) -> Result<Option<(ProductBuildPlan, ExplorationContext)>> {
    let scope = AnalysisScope::new(
        previous.run.scope.dataset.clone(),
        previous.run.scope.revision.clone(),
    );
    let Some(profile) = completed_checkpoint(repo, owner, key, &scope).await? else {
        return Ok(None);
    };
    if let Some(lens) = lens {
        return select_explicit_lens(profile, &scope, previous, proposals, lens);
    }
    select_exploration(
        profile,
        &scope,
        previous.context.source_title.clone(),
        policy,
        proposals,
        Some(previous),
    )
}

/// Validate an edited configuration against the same completed profile.
pub async fn validate_product(
    repo: &Repository,
    owner: &str,
    key: &str,
    config: ProductBuildConfig,
) -> Result<Result<ProductBuildPlan, &'static str>> {
    let Some(profile) = completed_checkpoint(repo, owner, key, &config.scope).await? else {
        return Ok(Err(
            "Wait for the current dataset profile, then review the build again.",
        ));
    };
    if profile.job_id != config.profile_job_id {
        return Ok(Err(
            "The dataset profile changed. Review the refreshed build configuration.",
        ));
    }
    let mut validated = recommendation::plan(&profile, config)?;
    if let Ok(plan) = &mut validated {
        if let Some((target, order)) = recommendation::preview_fields(&profile, &plan.config) {
            // The sample is keyed by hash, not by observation order. Only an
            // explicit small CSV readiness request needs the pinned source.
            let mut rows = Vec::new();
            let mut cursor = None;
            while rows.len() < profile.rows_profiled as usize {
                let page = super::rows(
                    repo,
                    owner,
                    &profile.scope,
                    cursor.as_deref(),
                    MAX_ANALYSIS_PAGE_ROWS,
                )
                .await?;
                if page.rows.is_empty() || page.next_cursor.is_some() && page.next_cursor == cursor
                {
                    break;
                }
                rows.extend(page.rows);
                cursor = page.next_cursor;
                if cursor.is_none() {
                    break;
                }
            }
            if rows.len() as u64 != profile.rows_profiled || cursor.is_some() {
                return Ok(Err(
                    "The source changed. Refresh the profile before reviewing this holdout.",
                ));
            }
            if let Some(reason) = crate::analysis::temporal_baseline_limit(&rows, target, order) {
                plan.reason = format!("Coverage review only. {reason}");
            }
        }
    }
    Ok(validated)
}

/// Keep a validated build tied to its completed profile through admission.
pub(super) async fn confirm_profile_in(
    tx: &Tx,
    owner: &str,
    key: &str,
    profile_job_id: &str,
) -> Result<(), TxError> {
    jobs::bump(tx, "job_guard", profile_job_id).await?;
    let visible = visible_profile_in(tx, owner, key).await?;
    if let Some(row) = visible.filter(|row| row.state == "completed") {
        let profile: Checkpoint =
            serde_json::from_str(&row.payload).map_err(|_| abort("dataset_profile_invalid"))?;
        if profile.job_id == profile_job_id {
            return Ok(());
        }
    }
    Err(abort("analysis_profile_changed"))
}

/// At most one current profile job per owner and pinned dataset revision.
pub enum ProfileAdmission {
    Existing,
    New(DatasetRef),
}

/// Resolve repeat admissions and reserve a DB-fenced slot for new work.
pub async fn prepare_profile_in(
    tx: &Tx,
    owner: &str,
    key: &str,
    scope: &AnalysisScope,
) -> Result<ProfileAdmission, TxError> {
    super::runs::lock_admission_in(tx, owner).await?;
    let dataset = scoped_dataset_in(tx, owner, scope)
        .await?
        .ok_or_else(|| abort("dataset_profile_source_missing"))?;
    if visible_profile_in(tx, owner, key).await?.is_some() {
        return Ok(ProfileAdmission::Existing);
    }
    super::runs::check_admission_in(tx, owner).await?;
    Ok(ProfileAdmission::New(dataset))
}

/// Attach the initial checkpoint to a newly admitted profile job.
pub async fn insert_profile_in(
    tx: &Tx,
    owner: &str,
    key: &str,
    scope: AnalysisScope,
    dataset: &DatasetRef,
    job_id: &str,
) -> Result<(), TxError> {
    let checkpoint = Checkpoint::new(scope, dataset, job_id.to_owned());
    query(
        tx,
        tx.query("CREATE $row SET owner=$owner, scope_hash=$key, payload=$payload RETURN NONE")
            .bind(("row", rid("analysis_profile", job_id)))
            .bind(("owner", owner.to_owned()))
            .bind(("key", key.to_owned()))
            .bind(("payload", checkpoint.encode()?)),
    )
    .await?;
    Ok(())
}

async fn for_delivery(repo: &Repository, job_id: &str) -> Result<Option<(String, Checkpoint)>> {
    #[derive(SurrealValue)]
    struct StoredProfile {
        owner: String,
        payload: String,
    }

    let mut output = repo
        .db()
        .query("SELECT owner, payload FROM ONLY $row")
        .bind(("row", rid("analysis_profile", job_id)))
        .await?
        .check()?;
    let row: Option<StoredProfile> = output.take(0)?;
    row.map(|row| Ok((row.owner, serde_json::from_str(&row.payload)?)))
        .transpose()
}

async fn reconcile_csv_chunk(
    tx: &Tx,
    dataset: &str,
    from: u64,
    through: u64,
) -> Result<(), TxError> {
    if from == through {
        return Ok(());
    }
    // Record IDs embed the zero-padded logical row number. This bounded
    // aggregate independently reconciles the exact interval just profiled.
    let mut output = query(
        tx,
        tx.query("SELECT VALUE count() FROM array::first([$range]) GROUP ALL")
            .bind((
                "range",
                record_range(
                    "analysis_csv_row",
                    &csv_row_key(dataset, from),
                    Some(&csv_row_key(dataset, through + 1)),
                ),
            )),
    )
    .await?;
    let counts: Vec<i64> = take(&mut output, 0)?;
    if counts.as_slice() != [(through - from) as i64] {
        return Err(abort(COVERAGE_MISMATCH));
    }
    Ok(())
}

#[cfg(all(test, feature = "embedded"))]
tokio::task_local! {
    static EXIT_BEFORE_PROFILE_COMMIT: ();
}

#[cfg(all(test, feature = "embedded"))]
pub(super) async fn crash_before_profile_commit<T>(
    future: impl std::future::Future<Output = T>,
) -> T {
    EXIT_BEFORE_PROFILE_COMMIT.scope((), future).await
}

async fn save(
    repo: &Repository,
    lease: &DeliveryLease,
    owner: &str,
    checkpoint: &Checkpoint,
    previously_saved: u64,
    complete: bool,
) -> Result<bool, TxError> {
    let payload = checkpoint.encode()?;
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let payload = payload.as_str();
        async move {
            let now = jobs::ts(chrono::Utc::now());
            jobs::bump(&tx, "job_guard", &lease.task.root_id).await?;
            if !job_dispatch::holds_delivery(&tx, lease, &now).await? {
                return Ok(false);
            }
            if scoped_dataset_in(&tx, owner, &checkpoint.scope)
                .await?
                .is_none()
            {
                return Err(abort(SOURCE_CHANGED));
            }
            if let DatasetKey::Csv { id } = &checkpoint.scope.dataset {
                reconcile_csv_chunk(&tx, id, previously_saved, checkpoint.rows_profiled).await?;
            }
            let row = rid("analysis_profile", &checkpoint.job_id);
            let mut changed = query(
                &tx,
                tx.query("UPDATE $row SET payload=$payload WHERE owner=$owner RETURN VALUE id")
                    .bind(("row", row))
                    .bind(("owner", owner.to_owned()))
                    .bind(("payload", payload.to_owned())),
            )
            .await?;
            if take::<Vec<RecordId>>(&mut changed, 0)?.len() != 1 {
                return Err(abort("dataset_profile_missing"));
            }
            query(
                &tx,
                tx.query(
                    "UPDATE $job SET progress_done=$done, progress_total=$total,
                     phase='Profiling stored data', updated_at=<datetime>$now RETURN NONE",
                )
                .bind(("job", rid("job", &checkpoint.job_id)))
                .bind(("done", checkpoint.rows_profiled as i64))
                .bind(("total", checkpoint.total_rows.unwrap_or(0) as i64))
                .bind(("now", now.clone())),
            )
            .await?;
            if complete {
                job_dispatch::complete_delivery_in(
                    &tx,
                    &lease.task,
                    &format!("dataset-profile:{}", checkpoint.job_id),
                    &now,
                )
                .await?;
                #[cfg(all(test, feature = "embedded"))]
                if EXIT_BEFORE_PROFILE_COMMIT.try_with(|()| ()).is_ok() {
                    std::process::exit(86);
                }
            }
            Ok(true)
        }
    })
    .await
    .map(|committed| committed.value)
}

/// Profile the exact source in bounded pages. Restart and retries resume the
/// previously committed cursor and counters on the same delivery job.
pub async fn execute_profile(
    repo: &Repository,
    lease: &DeliveryLease,
    cancel: &AtomicBool,
) -> Result<DurableToolOutcome> {
    execute_profile_with_resources(repo, lease, cancel, None).await
}

/// Apply the execution host's CPU grant at each bounded profile page.
pub async fn execute_profile_with_resources(
    repo: &Repository,
    lease: &DeliveryLease,
    cancel: &AtomicBool,
    grant: Option<&Grant>,
) -> Result<DurableToolOutcome> {
    let job_id = &lease.task.job_id;
    let Some((owner, checkpoint)) = for_delivery(repo, job_id).await? else {
        return Ok(DurableToolOutcome::Failed {
            reason: "dataset_profile_missing",
        });
    };
    if lease.task.operation != PROFILE_OPERATION || checkpoint.job_id != *job_id {
        return Ok(DurableToolOutcome::Failed {
            reason: "dataset_profile_invalid",
        });
    }
    crate::analysis::with_decoding(
        checkpoint.decoding,
        resume_profile(repo, lease, cancel, grant, owner, checkpoint),
    )
    .await
}

async fn resume_profile(
    repo: &Repository,
    lease: &DeliveryLease,
    cancel: &AtomicBool,
    grant: Option<&Grant>,
    owner: String,
    mut checkpoint: Checkpoint,
) -> Result<DurableToolOutcome> {
    let job_id = &lease.task.job_id;
    if checkpoint
        .distributions
        .as_ref()
        .is_some_and(|summary| !summary.valid(checkpoint.columns.len(), checkpoint.rows_profiled))
    {
        checkpoint.distributions = None;
    }
    let mut previously_saved = checkpoint.rows_profiled;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(DurableToolOutcome::Failed {
                reason: "analysis_interrupted",
            });
        }
        let page = match super::rows(
            repo,
            &owner,
            &checkpoint.scope,
            checkpoint.next_cursor.as_deref(),
            MAX_ANALYSIS_PAGE_ROWS,
        )
        .await
        {
            Ok(page) => page,
            Err(error) if error.downcast_ref::<ScopeError>().is_some() => {
                return Ok(DurableToolOutcome::Failed {
                    reason: SOURCE_CHANGED,
                });
            }
            Err(error) => return Err(error),
        };
        if let Some(total) = page.total_rows {
            if checkpoint.total_rows.is_some_and(|known| known != total) {
                return Ok(DurableToolOutcome::Failed {
                    reason: COVERAGE_MISMATCH,
                });
            }
            checkpoint.total_rows = Some(total);
        }
        let cpu = CpuSlice::start(grant.map_or(1_000, Grant::checkpoint_cpu));
        for row in &page.rows {
            if row.values.len() != checkpoint.columns.len() {
                return Ok(DurableToolOutcome::Failed {
                    reason: COVERAGE_MISMATCH,
                });
            }
            checkpoint
                .joint_sample
                .observe(&mut checkpoint.columns, row);
            if let Some(summary) = &mut checkpoint.distributions {
                summary.observe(&row.values);
            }
            let record_bytes =
                row.id.len() + row.values.iter().flatten().map(String::len).sum::<usize>();
            checkpoint.stored_value_bytes += record_bytes as u64;
        }
        cpu.pace(cancel).await;
        checkpoint.rows_profiled += page.rows.len() as u64;
        let finished = page.next_cursor.is_none();
        if page.next_cursor.is_some() && page.next_cursor == checkpoint.next_cursor {
            return Ok(DurableToolOutcome::Failed {
                reason: COVERAGE_MISMATCH,
            });
        }
        checkpoint.next_cursor = page.next_cursor;
        if finished {
            if checkpoint
                .total_rows
                .is_some_and(|total| total != checkpoint.rows_profiled)
            {
                return Ok(DurableToolOutcome::Failed {
                    reason: COVERAGE_MISMATCH,
                });
            }
            checkpoint.total_rows = Some(checkpoint.rows_profiled);
        }
        if finished
            || previously_saved == 0
            || checkpoint.rows_profiled - previously_saved >= CHECKPOINT_ROWS
        {
            match save(repo, lease, &owner, &checkpoint, previously_saved, finished).await {
                Ok(true) => previously_saved = checkpoint.rows_profiled,
                Ok(false) => return Ok(DurableToolOutcome::Stale),
                Err(TxError::Abort(reason)) if reason == SOURCE_CHANGED => {
                    return Ok(DurableToolOutcome::Failed {
                        reason: SOURCE_CHANGED,
                    });
                }
                Err(TxError::Abort(reason)) if reason == COVERAGE_MISMATCH => {
                    return Ok(DurableToolOutcome::Failed {
                        reason: COVERAGE_MISMATCH,
                    });
                }
                Err(error) => return Err(error.into()),
            }
        }
        if finished {
            return Ok(DurableToolOutcome::Complete {
                result_ref: format!("dataset-profile:{job_id}"),
            });
        }
    }
}
