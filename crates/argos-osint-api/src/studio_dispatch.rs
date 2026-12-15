//! Studio's registered admission and source projection for HTTP and private IPC.

use argos_osint_core::storage::analysis;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::studio;
use argos_osint_core::storage::studio::Owner;
use argos_osint_core::storage::studio::StoredCase;
use argos_osint_core::storage::tx::TxError;
use argos_osint_core::storage::watch;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Extension;
use axum::Json;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::CredentialPurpose;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::studio::Availability;
use fleetworks_contracts::studio::Case;
use fleetworks_contracts::studio::CaseChange;
use fleetworks_contracts::studio::FindingRef;
use fleetworks_contracts::studio::Member;
use fleetworks_contracts::studio::ReviewPage;
use fleetworks_contracts::studio::ReviewSummary;
use fleetworks_contracts::studio::Source;
use fleetworks_contracts::studio::StudioRequest;
use fleetworks_contracts::studio::StudioResponse;

use crate::activity;
use crate::request_context::ContextFailure;
use crate::request_context::ResolvedRequest;
use crate::ApiError;
use crate::ApiState;

pub(crate) async fn http(
    State(state): State<ApiState>,
    Extension(context): Extension<ResolvedRequest>,
    Json(request): Json<StudioRequest>,
) -> Result<Json<StudioResponse>, ApiError> {
    // Distributed can resolve retained analysis already present in its own store.
    // Its gateway has no local Vigil collection scope.
    Box::pin(dispatch(&state.repo, &context, request, true, false))
        .await
        .map(Json)
}

pub(crate) async fn dispatch(
    repo: &Repository,
    context: &ResolvedRequest,
    request: StudioRequest,
    can_read_analysis: bool,
    can_read_watch: bool,
) -> Result<StudioResponse, ApiError> {
    if !request.is_valid() {
        return Err(crate::bad());
    }
    if context.purpose() != CredentialPurpose::Native
        || !context.permits(Permission::ReadWorkstationActivity)
        || (request.is_write() && !context.permits(Permission::SubmitInteractive))
    {
        return Err(ContextFailure::forbidden().into());
    }
    context.revalidate(repo).await?;
    let registration = context.registered()?;
    let scope = ActivityScope::for_workstation(registration);
    let owner = Owner::new(context.authority(), registration).map_err(storage_error)?;
    let resolver = Sources {
        repo,
        context,
        scope,
        can_read_analysis,
        can_read_watch,
    };
    let response = match &request {
        StudioRequest::List { after, limit } => StudioResponse::Cases(
            studio::list(repo, &owner, after.as_deref(), *limit)
                .await
                .map_err(storage_error)?,
        ),
        StudioRequest::Get { case_id } => {
            let case = studio::get(repo, &owner, case_id)
                .await
                .map_err(storage_error)?;
            StudioResponse::Case(resolver.case(case).await?)
        }
        StudioRequest::Create { .. } | StudioRequest::Update { .. } => {
            let source = match &request {
                StudioRequest::Create { source, .. }
                | StudioRequest::Update {
                    change: CaseChange::Add { source },
                    ..
                } => Some(source),
                _ => None,
            };
            let source_available = match source {
                Some(source) => resolver.source(source).await?.0 == Availability::Available,
                None => true,
            };
            let case = studio::write_case(repo, &owner, &request, source_available)
                .await
                .map_err(storage_error)?;
            StudioResponse::Case(resolver.case(case).await?)
        }
        StudioRequest::GetReview { finding } => {
            resolver.require_finding(finding).await?;
            StudioResponse::Review(
                studio::review(repo, &owner, finding)
                    .await
                    .map_err(storage_error)?,
            )
        }
        StudioRequest::ListReviews { after, limit }
        | StudioRequest::ListReviewProgress { after, limit } => {
            let progress = matches!(&request, StudioRequest::ListReviewProgress { .. });
            let page = studio::list_dispositions(repo, &owner, after.as_deref(), *limit, progress)
                .await
                .map_err(storage_error)?;
            let mut reviews = Vec::with_capacity(page.reviews.len());
            for review in page.reviews {
                let key = &review.finding;
                let Some(resolved) = resolver
                    .run(&key.dataset, &key.revision, &key.job_id)
                    .await?
                else {
                    continue;
                };
                let run = resolved.run;
                let Some(finding) = run.finding(&key.finding_id) else {
                    continue;
                };
                let mut summary = ReviewSummary::new(review, finding.title.clone());
                if progress {
                    summary.reviewable = Some(
                        run.findings
                            .iter()
                            .filter_map(|item| item.id.as_deref())
                            .filter(|id| run.finding(id).is_some())
                            .count(),
                    );
                }
                reviews.push(summary);
            }
            StudioResponse::Reviews(ReviewPage::new(reviews, page.next_cursor))
        }
        StudioRequest::SetReview { finding, .. } => {
            resolver.require_finding(finding).await?;
            StudioResponse::Review(
                studio::write_review(repo, &owner, &request)
                    .await
                    .map_err(storage_error)?,
            )
        }
        _ => return Err(crate::bad()),
    };
    context.revalidate(repo).await?;
    Ok(response)
}

struct SourceMetadata {
    label: String,
    recorded_at_ms: Option<u64>,
}

impl SourceMetadata {
    fn untimed(label: String) -> Self {
        Self {
            label,
            recorded_at_ms: None,
        }
    }
}

struct AuthorizedRun {
    run: AnalysisRun,
    submitted_at_ms: Option<u64>,
}

struct Sources<'a> {
    repo: &'a Repository,
    context: &'a ResolvedRequest,
    scope: ActivityScope,
    can_read_analysis: bool,
    can_read_watch: bool,
}

impl Sources<'_> {
    async fn case(&self, case: StoredCase) -> Result<Case, ApiError> {
        let mut metadata = case.metadata;
        for member in case.members {
            let (availability, details) = self.source(&member.source).await?;
            let (label, timestamp) = details.map_or((None, None), |details| {
                (Some(details.label), details.recorded_at_ms)
            });
            metadata.members.push(
                Member::new(member.id, member.source, availability, label)
                    .with_recorded_at_ms(timestamp),
            );
        }
        Ok(metadata)
    }

    async fn source(
        &self,
        source: &Source,
    ) -> Result<(Availability, Option<SourceMetadata>), ApiError> {
        let owner = &self.scope.workstation_id;
        let details = match source {
            Source::Dataset { dataset, revision } if self.can_read_analysis => {
                let scope = AnalysisScope::new(dataset.clone(), revision.clone());
                match analysis::dataset_for_scope(self.repo, owner, &scope).await {
                    Ok(dataset) => dataset.map(|dataset| SourceMetadata::untimed(dataset.title)),
                    Err(error) if error.is::<analysis::ScopeError>() => None,
                    Err(error) => return Err(crate::internal(error)),
                }
            }
            Source::Run {
                dataset,
                revision,
                job_id,
            } => self
                .run(dataset, revision, job_id)
                .await?
                .map(|run| SourceMetadata {
                    label: run.run.lens.label().to_owned(),
                    recorded_at_ms: run.submitted_at_ms,
                }),
            Source::Finding(finding) => self.finding_metadata(finding).await?,
            Source::Observation { observation_id } if self.can_read_watch => {
                let observation = watch::observation(self.repo, owner, *observation_id)
                    .await
                    .map_err(crate::internal)?;
                return Ok(match observation {
                    Some(observation) => (
                        Availability::Available,
                        Some(SourceMetadata {
                            label: observation.subject,
                            recorded_at_ms: (observation.at_ms != 0).then_some(observation.at_ms),
                        }),
                    ),
                    None => (Availability::Expired, None),
                });
            }
            Source::Actor { actor_id } if self.context.permits(Permission::ReadBackend) => {
                argos_osint_core::storage::actor_dossier::exact_title(self.repo, actor_id)
                    .await
                    .map_err(crate::internal)?
                    .map(SourceMetadata::untimed)
            }
            _ => None,
        };
        Ok(match details {
            Some(details) => (Availability::Available, Some(details)),
            None => (Availability::Unavailable, None),
        })
    }

    async fn finding_metadata(
        &self,
        finding: &FindingRef,
    ) -> Result<Option<SourceMetadata>, ApiError> {
        let run = self
            .run(&finding.dataset, &finding.revision, &finding.job_id)
            .await?;
        Ok(run.and_then(|resolved| {
            resolved
                .run
                .finding(&finding.finding_id)
                .map(|finding| SourceMetadata {
                    label: finding.title.clone(),
                    recorded_at_ms: resolved.submitted_at_ms,
                })
        }))
    }

    async fn require_finding(&self, finding: &FindingRef) -> Result<(), ApiError> {
        self.finding_metadata(finding)
            .await?
            .map(|_| ())
            .ok_or_else(crate::missing)
    }

    async fn run(
        &self,
        dataset: &DatasetKey,
        revision: &str,
        job_id: &str,
    ) -> Result<Option<AuthorizedRun>, ApiError> {
        if !self.can_read_analysis {
            return Ok(None);
        }
        let job = activity::authorized_job(self.repo, self.context, &self.scope, job_id).await;
        let submitted_at_ms = match job {
            Ok(job) if job.job.operation == analysis::POOL && job.private_details_available => {
                chrono::DateTime::parse_from_rfc3339(&job.job.created_at)
                    .ok()
                    .and_then(|timestamp| u64::try_from(timestamp.timestamp_millis()).ok())
            }
            Ok(_) => return Ok(None),
            Err(error)
                if matches!(
                    error.status(),
                    StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
                ) =>
            {
                return Ok(None)
            }
            Err(error) => return Err(error.into()),
        };
        Ok(
            analysis::read_run(self.repo, &self.scope.workstation_id, job_id)
                .await
                .map_err(crate::internal)?
                .filter(|run| run.scope.dataset == *dataset && run.scope.revision == revision)
                .map(|run| AuthorizedRun {
                    run,
                    submitted_at_ms,
                }),
        )
    }
}

fn storage_error(error: TxError) -> ApiError {
    match &error {
        TxError::Abort(code) if code == studio::MISSING => crate::missing(),
        TxError::Abort(code) if code == studio::INVALID => crate::bad(),
        TxError::Abort(code) if code == studio::SOURCE_UNAVAILABLE => ApiError(
            StatusCode::NOT_FOUND,
            "Studio source is unavailable in this workstation",
        ),
        TxError::Abort(code) if code == studio::CONFLICT => ApiError(
            StatusCode::CONFLICT,
            "Studio record changed or request identity was already used",
        ),
        TxError::Abort(code) if code == studio::CONTEXT_CHANGED => ContextFailure::changed().into(),
        _ => crate::internal(error),
    }
}
