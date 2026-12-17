//! Read-only triage over the same private activity and health observations as Inbox QA.

use std::borrow::Cow;
use std::time::Duration;

use argos_osint_core::jobs_view::progress_percentage;
use argos_osint_core::jobs_view::JobFilter;
use argos_osint_core::jobs_view::JobRow;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::inbox_qa as store;
use argos_osint_core::storage::jobs::MAX_WORKER_RECOVERIES;
use argos_osint_core::storage::jobs_view;
use chrono::Utc;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaRelatedActivity;
use fleetworks_contracts::chat::QaRelatedActivityRequest;
use fleetworks_contracts::chat::QaRelationshipReason;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::readiness::ReadinessCheckId;
use tokio::time::Instant;

use super::analysis_evidence;
use super::analysis_evidence::selection;
use super::question::ProductTopic;
use super::require;
use super::storage_error;
use super::QaTarget;
use crate::activity as activity_api;
use crate::request_context::ResolvedRequest;
use crate::ApiError;
use crate::ApiState;

const MAX_CANDIDATES: usize = 8;

const OPERATIONS: [(ReadinessCheckId, &str); 3] = [
    (ReadinessCheckId::ActorCatalog, "actor_seed"),
    (ReadinessCheckId::ActorSearch, "actor_reindex"),
    (ReadinessCheckId::ClassifierTraining, "classifier_train"),
];

pub(super) struct ActivityFact<'a> {
    pub(super) label: &'a str,
    pub(super) status: &'static str,
    pub(super) check: Option<ReadinessCheckId>,
    reason: Option<Cow<'static, str>>,
    progress: Option<JobProgress>,
}

struct JobProgress {
    done: u64,
    measured: Option<MeasuredProgress>,
    unit: &'static str,
}

struct MeasuredProgress {
    total: u64,
    percent: u8,
}

impl JobProgress {
    fn from_job(job: &JobRow) -> Option<Self> {
        let done = u64::try_from(job.progress_done?).ok()?;
        let measured = match job.progress_total {
            Some(total) => {
                let total = u64::try_from(total).ok()?;
                let percent = progress_percentage(done, total)?;
                Some(MeasuredProgress { total, percent })
            }
            None => None,
        };
        let unit = match job.operation.as_str() {
            "actor_seed" => " actor rows processed",
            "actor_reindex" => " actor rows scanned",
            "index_actor_catalog" => " actor projection events acknowledged",
            _ => "",
        };
        Some(Self {
            done,
            measured,
            unit,
        })
    }
}

impl ActivityFact<'_> {
    pub(super) fn has_progress(&self) -> bool {
        self.progress.is_some()
    }

    pub(super) fn explanation(&self) -> String {
        let mut text = format!("{} is {}.", self.label, self.status);
        if let Some(reason) = &self.reason {
            text.push(' ');
            text.push_str(reason);
        } else if self.status == "failed" {
            text.push_str(" No verified cause was recorded for this job.");
        }
        text
    }

    pub(super) fn progress_explanation(&self, report_missing_progress: bool) -> String {
        let status = format!("{} is {}.", self.label, self.status);
        let Some(JobProgress {
            done,
            measured,
            unit,
        }) = self.progress.as_ref()
        else {
            return if report_missing_progress {
                format!("{status} No verified progress has been recorded for this job.")
            } else {
                status
            };
        };
        match measured {
            Some(MeasuredProgress { total, percent }) => {
                format!("{status} Recorded progress is {done} of {total}{unit} ({percent}%).")
            }
            None => format!("{status} Recorded progress is {done}{unit}. Total is unavailable."),
        }
    }

    pub(super) async fn read_failure_reason(
        &mut self,
        state: &ApiState,
        context: &ResolvedRequest,
        source: &ChatSourceReference,
        deadline: Instant,
    ) {
        if self.status != "failed" || self.reason.is_some() {
            return;
        }
        let read = crate::operational_logs::qa_job_memory_exhausted(state, context, &source.id);
        if matches!(
            tokio::time::timeout_at(
                deadline.min(Instant::now() + Duration::from_millis(350)),
                read
            )
            .await,
            Ok(Ok(true))
        ) {
            self.reason = Some(Cow::Borrowed(
                "The job log recorded worker memory exhaustion.",
            ));
        }
    }
}

/// Retain lifecycle, recorded progress and allowlisted stage reasons.
pub(super) async fn activity(
    state: &ApiState,
    context: &ResolvedRequest,
    source: &ChatSourceReference,
    topic: Option<ProductTopic>,
    finding_id: Option<&str>,
) -> Result<ActivityFact<'static>, ApiError> {
    let scope = activity_api::scope_for_request(&state.repo, context, None).await?;
    let row = activity_api::authorized_job(&state.repo, context, &scope, &source.id).await?;
    if !row.private_details_available {
        return Err(crate::missing());
    }
    let label = if source.kind == ChatSourceKind::Cycle {
        if fleetworks_contracts::AtlasCycleReceipt::from_job_id(&row.job.id).is_none() {
            return Err(crate::missing());
        }
        "Selected cycle"
    } else {
        match row.job.operation.as_str() {
            analysis::POOL => "Dataset analysis job",
            "actor_reindex" => "Actor indexing job",
            "index_actor_catalog" => "Actor index projection job",
            "actor_seed" => "Actor catalog seed job",
            "classifier_train" => "Classifier training job",
            _ => "Selected job",
        }
    };
    let mut fact = activity_projection(&row.job, label);
    let analysis_job = source.kind == ChatSourceKind::Job && row.job.operation == analysis::POOL;
    let selection_topic = topic.filter(|topic| topic.is_selection());
    if finding_id.is_some() && (!analysis_job || fact.status != "completed") {
        return Err(crate::missing());
    }
    if analysis_job
        && fact.status == "completed"
        && (finding_id.is_some() || selection_topic.is_none())
    {
        let owner = &context.registered()?.workstation_id;
        let read = analysis::read_run(&state.repo, owner, &source.id);
        fact.reason = match tokio::time::timeout(Duration::from_millis(350), read).await {
            Ok(Ok(Some(run))) if run.job_id == source.id => {
                super::require_analysis_source_revision(state, owner, &run.scope).await?;
                let topic = topic.unwrap_or(ProductTopic::Summary);
                let evidence = if let Some(finding_id) = finding_id {
                    analysis_evidence::finding_explanation(&run, finding_id, topic)
                } else {
                    analysis_evidence::explanation(&run, topic)
                };
                if evidence.is_some() {
                    fact.label = if finding_id.is_some() {
                        analysis_evidence::PUBLISHED
                    } else {
                        analysis_evidence::publication_label(&run)
                    };
                }
                evidence.map(Cow::Owned)
            }
            _ => None,
        };
        context.revalidate(&state.repo).await?;
        if finding_id.is_some() && fact.reason.is_none() {
            return Err(crate::missing());
        }
    }
    if let Some(topic) = selection_topic {
        fact.reason = Some(Cow::Borrowed(selection::UNAVAILABLE));
        if analysis_job {
            let owner = &context.registered()?.workstation_id;
            let read = analysis::read_exploration(&state.repo, owner, &source.id);
            if let Ok(Ok(Some(exploration))) =
                tokio::time::timeout(Duration::from_millis(350), read).await
            {
                if let Some(text) = selection::explanation(&exploration, &source.id, topic) {
                    fact.reason = Some(Cow::Owned(text));
                }
            }
            let authorized =
                activity_api::authorized_job(&state.repo, context, &scope, &source.id).await?;
            if !authorized.private_details_available || authorized.job.operation != analysis::POOL {
                return Err(crate::missing());
            }
        }
    }
    Ok(fact)
}

/// Resolve an authorized index job or re-read the exact job from a verified earlier exchange.
pub(super) async fn indexing_activity(
    state: &ApiState,
    context: &ResolvedRequest,
    previous: Option<&store::Observation>,
    deadline: Instant,
) -> Option<(ChatSourceReference, ActivityFact<'static>)> {
    let check = ReadinessCheckId::ActorSearch;
    let observed = async {
        let source = if let Some(previous) = previous {
            previous.source.clone()
        } else {
            let Some(QaRelatedActivity::Found { target, .. }) =
                jobs_for_check(state, context, check.as_str()).await.ok()?
            else {
                return None;
            };
            target
        };
        let mut fact = activity(state, context, &source, None, None).await.ok()?;
        if fact.check != Some(check) || fact.status == "unknown" {
            return None;
        }
        // A historical job of the same operation alone cannot explain a live readiness check.
        if previous.is_none()
            && !matches!(
                fact.status,
                "queued" | "running" | "waiting to retry" | "reconciling"
            )
        {
            return None;
        }
        fact.read_failure_reason(state, context, &source, deadline)
            .await;
        Some((source, fact))
    };
    tokio::time::timeout_at(deadline, observed)
        .await
        .ok()
        .flatten()
}

pub(super) fn activity_projection<'a>(job: &JobRow, label: &'a str) -> ActivityFact<'a> {
    let status = match job.state.as_str() {
        "queued" => "queued",
        "running" => "running",
        "retry_scheduled" => "waiting to retry",
        "reconciling" => "reconciling",
        "succeeded" | "completed" => "completed",
        "failed" => "failed",
        "cancelled" | "canceled" => "canceled",
        "partial" => "partially completed",
        "paused" => "paused",
        _ => "unknown",
    };
    let check = OPERATIONS
        .into_iter()
        .find_map(|(check, operation)| (job.operation == operation).then_some(check));
    let reason = if status == "failed" && check.is_some() {
        [job.error_category.as_str(), job.error_summary.as_str()]
            .into_iter()
            .find_map(public_reason)
    } else {
        None
    };
    ActivityFact {
        label,
        status,
        check,
        reason,
        progress: JobProgress::from_job(job),
    }
}

fn public_reason(code: &str) -> Option<Cow<'static, str>> {
    let reason = match code {
        "lease_expired" | "Task lease expired after maximum worker recoveries" => {
            return Some(Cow::Owned(format!(
                "The task lease expired after reaching the worker recovery limit of {MAX_WORKER_RECOVERIES}."
            )));
        }
        "setup_worker_memory_pressure" => "The recorded reason was worker memory pressure.",
        "setup_worker_disk_pressure" => "The recorded reason was low workspace disk space.",
        "setup_worker_pressure_unavailable" => "The worker could not verify available resources.",
        "setup_worker_resource_pressure" => "The worker reached its resource limit.",
        "setup_worker_pressure_timeout" => {
            "The worker stayed under resource pressure for 30 minutes."
        }
        "setup_worker_parser_headroom" => {
            "The worker lacked memory headroom to validate the dataset."
        }
        "setup_dataset_resource_budget" => "The dataset exceeded an input resource limit.",
        "setup_interrupted" | "actor_reindex_interrupted" => "The worker recorded an interruption.",
        _ => return None,
    };
    Some(Cow::Borrowed(reason))
}

/// Resolve only a current observation of the cited check.
pub(super) async fn current_status(
    target: &QaTarget,
    state: &ApiState,
    generation: i64,
    id: &str,
    deadline: Instant,
) -> Option<QaRelatedActivity> {
    let reference = ChatSourceReference::new(ChatSourceKind::Readiness, id.to_owned()).ok()?;
    let boundary = Utc::now().timestamp_millis() - store::MAX_EVIDENCE_AGE_MS;
    let sample = tokio::time::timeout_at(deadline, async {
        loop {
            if let Some(sample) = target
                .observe(state, generation, boundary, true)
                .await
                .ok()?
            {
                return Some(sample);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .ok()??;
    sample
        .facts
        .iter()
        .any(|fact| fact.id == id)
        .then_some(QaRelatedActivity::Found {
            target: reference,
            reason: QaRelationshipReason::CurrentStatus,
        })
}

/// Resolve a link without writing a transcript or a Jobs entry.
pub(crate) async fn related_activity_request(
    state: &ApiState,
    context: &ResolvedRequest,
    target: &QaTarget,
    request: QaRelatedActivityRequest,
) -> Result<QaRelatedActivity, ApiError> {
    request.validate().map_err(|_| crate::bad())?;
    let source = &request.source;
    let permission = super::source_kind_permission(source.kind).ok_or_else(crate::bad)?;
    require(context, permission, None)?;
    context.revalidate(&state.repo).await?;
    let setting = store::setting(&state.repo).await.map_err(storage_error)?;
    if !setting.enabled {
        return Ok(QaRelatedActivity::TriageUnavailable);
    }
    let Ok(_permit) = target.probes.try_acquire() else {
        return Ok(QaRelatedActivity::TriageUnavailable);
    };
    let deadline = Instant::now() + Duration::from_secs(4);
    let result = async {
        match source.kind {
            ChatSourceKind::Job => {
                let activity = activity(state, context, source, None, None).await?;
                let Some(check) = activity.check else {
                    return Ok(QaRelatedActivity::NoRelatedActivity);
                };
                if !context.permits(Permission::ReadBackend) {
                    return Ok(QaRelatedActivity::NoRelatedActivity);
                }
                let status =
                    current_status(target, state, setting.generation, check.as_str(), deadline)
                        .await;
                if status.is_some() {
                    self::activity(state, context, source, None, None).await?;
                }
                Ok(status.unwrap_or(QaRelatedActivity::TriageUnavailable))
            }
            ChatSourceKind::Readiness => {
                if crate::workstation::qa_readiness_label(&source.id).is_none() {
                    return Err(crate::missing());
                }
                let Some(status) =
                    current_status(target, state, setting.generation, &source.id, deadline).await
                else {
                    return Ok(QaRelatedActivity::TriageUnavailable);
                };
                if context.permits(Permission::ReadWorkstationActivity) {
                    if let Some(related) = jobs_for_check(state, context, &source.id).await? {
                        return Ok(related);
                    }
                }
                Ok(status)
            }
            _ => Err(crate::bad()),
        }
    };
    let result = tokio::time::timeout_at(deadline, result)
        .await
        .unwrap_or(Ok(QaRelatedActivity::TriageUnavailable))?;
    context.revalidate(&state.repo).await?;
    if let QaRelatedActivity::Found { target, .. } = &result {
        if target.kind == ChatSourceKind::Job {
            let scope = activity_api::scope_for_request(&state.repo, context, None).await?;
            let job =
                activity_api::authorized_job(&state.repo, context, &scope, &target.id).await?;
            if !job.private_details_available
                || !OPERATIONS.into_iter().any(|(check, operation)| {
                    check.as_str() == source.id && operation == job.job.operation
                })
            {
                return Ok(QaRelatedActivity::NoRelatedActivity);
            }
        }
    }
    let current = store::setting(&state.repo).await.map_err(storage_error)?;
    if !current.enabled || current.generation != setting.generation {
        return Ok(QaRelatedActivity::TriageUnavailable);
    }
    Ok(result)
}

pub(super) async fn jobs_for_check(
    state: &ApiState,
    context: &ResolvedRequest,
    id: &str,
) -> Result<Option<QaRelatedActivity>, ApiError> {
    let Some((_, operation)) = OPERATIONS
        .into_iter()
        .find(|(check, _)| check.as_str() == id)
    else {
        return Ok(None);
    };
    let scope = activity_api::scope_for_request(&state.repo, context, None).await?;
    let filter = JobFilter {
        operation: operation.to_owned(),
        ..JobFilter::default()
    };
    let rows = jobs_view::list_activity_jobs(
        state.repo.db(),
        context.scope_id(),
        &scope,
        &filter,
        MAX_CANDIDATES + 1,
    )
    .await
    .map_err(crate::internal)?;
    if rows.len() > MAX_CANDIDATES {
        return Ok(Some(QaRelatedActivity::TriageUnavailable));
    }
    let private = rows
        .iter()
        .filter(|row| row.private_details_available)
        .collect::<Vec<_>>();
    let row = match private.as_slice() {
        [] => return Ok(None),
        [row] => *row,
        _ => return Ok(Some(QaRelatedActivity::TriageUnavailable)),
    };
    let target = ChatSourceReference::new(ChatSourceKind::Job, row.job.id.clone())
        .map_err(|_| crate::bad())?;
    Ok(Some(QaRelatedActivity::Found {
        target,
        reason: QaRelationshipReason::SharedOperation,
    }))
}

#[cfg(test)]
mod tests {
    use super::activity_projection;
    use super::JobRow;

    #[test]
    fn explains_exhausted_worker_recoveries_from_the_recorded_failure() {
        let mut job = JobRow {
            operation: "actor_seed".into(),
            state: "failed".into(),
            error_category: "lease_expired".into(),
            error_summary: "https://private.example/user/secret".into(),
            ..JobRow::default()
        };
        let expected = format!(
            "Actor catalog seed job is failed. The task lease expired after reaching the worker recovery limit of {}.",
            super::MAX_WORKER_RECOVERIES,
        );
        let explanation =
            |job: &JobRow| activity_projection(job, "Actor catalog seed job").explanation();
        assert_eq!(explanation(&job), expected);

        job.error_category.clear();
        job.error_summary = "Task lease expired after maximum worker recoveries".into();
        assert_eq!(explanation(&job), expected);
    }

    #[test]
    fn projects_only_allowlisted_stage_evidence() {
        let mut job = JobRow {
            operation: "actor_reindex".into(),
            state: "failed".into(),
            error_summary: "https://private.example/user/secret".into(),
            ..JobRow::default()
        };
        assert_eq!(
            activity_projection(&job, "Actor indexing job").explanation(),
            "Actor indexing job is failed. No verified cause was recorded for this job."
        );
        job.error_summary = "setup_worker_memory_pressure".into();
        assert_eq!(
            activity_projection(&job, "Actor indexing job").explanation(),
            "Actor indexing job is failed. The recorded reason was worker memory pressure."
        );
    }

    #[test]
    fn actor_seed_progress_uses_the_latest_recorded_valid_counts() {
        let mut job = JobRow {
            operation: "actor_seed".into(),
            state: "running".into(),
            progress_done: Some(7),
            progress_total: Some(21),
            ..JobRow::default()
        };
        let progress = |job: &JobRow| {
            activity_projection(job, "Actor catalog seed job").progress_explanation(true)
        };
        for (state, done, percent) in [("running", 7, 33), ("paused", 14, 66), ("failed", 20, 95)] {
            job.state = state.into();
            job.progress_done = Some(done);
            assert_eq!(progress(&job), format!(
                "Actor catalog seed job is {state}. Recorded progress is {done} of 21 actor rows processed ({percent}%)."
            ));
        }
        job.progress_total = None;
        assert_eq!(
            progress(&job),
            "Actor catalog seed job is failed. Recorded progress is 20 actor rows processed. Total is unavailable."
        );

        let unavailable = "Actor catalog seed job is failed. No verified progress has been recorded for this job.";
        for (done, total) in [
            (None, Some(21)),
            (Some(-1), Some(21)),
            (Some(14), Some(-1)),
            (Some(14), Some(0)),
            (Some(14), Some(13)),
        ] {
            job.progress_done = done;
            job.progress_total = total;
            assert_eq!(progress(&job), unavailable);
        }
    }

    #[test]
    fn indexing_progress_keeps_the_unit_and_known_total_separate() {
        let project = |operation: &str, state: &str, done, total| {
            let job = JobRow {
                operation: operation.into(),
                state: state.into(),
                progress_done: Some(done),
                progress_total: total,
                ..JobRow::default()
            };
            activity_projection(&job, "Index job").progress_explanation(true)
        };
        assert_eq!(
            project("actor_reindex", "failed", 257, None),
            "Index job is failed. Recorded progress is 257 actor rows scanned. Total is unavailable."
        );
        assert_eq!(
            project("actor_reindex", "completed", 257, Some(257)),
            "Index job is completed. Recorded progress is 257 of 257 actor rows scanned (100%)."
        );
        assert_eq!(
            project("index_actor_catalog", "running", i64::MAX - 1, Some(i64::MAX)),
            format!("Index job is running. Recorded progress is {} of {} actor projection events acknowledged (99%).", i64::MAX - 1, i64::MAX)
        );
    }
}
