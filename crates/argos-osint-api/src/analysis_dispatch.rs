//! Dataset analysis is available only over registered Embedded IPC.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use argos_osint_core::analysis::decoding;
use argos_osint_core::analysis::validate_scope;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::job_actions::Action;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::jobs::NewJob;
use argos_osint_core::storage::jobs::NewTask;
use argos_osint_core::storage::tx::run_tx;
use argos_osint_core::storage::tx::RetryPolicy;
use argos_osint_core::storage::tx::TxError;
use axum::http::StatusCode;
use chrono::Utc;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::CsvUploadRequest;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::EvidenceResolution;
use fleetworks_contracts::analysis::EvidenceUnavailableReason;
use fleetworks_contracts::analysis::ExplorationContext;
use fleetworks_contracts::analysis::ExplorationRoadmapRequest;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildPlan;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::StudioDecoding;
use fleetworks_contracts::context::CredentialPurpose;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::ipc::IpcPayload;
use fleetworks_contracts::ipc::JobActionRequest;
use sha2::Digest;
use sha2::Sha256;
use tokio::sync::Mutex;

use super::check_upload_live;
use super::DispatchError;
use super::LocalGateway;
use super::UploadKind;
use super::UploadSession;
use super::UploadSessionEntry;
use super::MAX_LOCAL_UPLOAD_SESSIONS;
use crate::activity;
use crate::activity_actions;
use crate::datasets;
use crate::request_context::ContextFailure;
use crate::request_context::ContextRequirement;
use crate::request_context::ResolvedRequest;
use crate::AuthenticatedPrincipal;

const UPLOAD_LIFETIME: Duration = Duration::from_secs(60 * 60);
const IMPORT_TIMEOUT: Duration = Duration::from_secs(29 * 60);
const BUILD_SOURCE_CHANGED: &str = "Source revision changed. Reselect the dataset.";
const BUILD_PROFILE_CHANGED: &str =
    "The dataset profile changed. Review the current build configuration.";

#[path = "analysis_builds.rs"]
mod builds;
#[path = "analysis_exploration.rs"]
mod exploration;

#[derive(Clone, Copy)]
enum AnalysisAdmission<'a> {
    Direct,
    Confirmed(&'a str, &'a ProductBuildPlan),
    Exploration {
        key: &'a str,
        plan: &'a ProductBuildPlan,
        context: &'a ExplorationContext,
        previous: Option<&'a AnalysisExploration>,
    },
}

impl LocalGateway {
    pub(super) async fn dispatch_analysis(
        &self,
        principal: &AuthenticatedPrincipal,
        registration: Option<&RegisteredContext>,
        request: AnalysisRequest,
    ) -> Result<IpcPayload, DispatchError> {
        if principal.purpose() != CredentialPurpose::Native {
            return Err(ContextFailure::forbidden().into());
        }
        if !self.dataset_analysis {
            return Err(crate::missing().into());
        }
        request
            .validate()
            .map_err(|_| DispatchError::bad_request("Invalid analysis request"))?;
        let permission = match request {
            AnalysisRequest::Run { .. }
            | AnalysisRequest::Build { .. }
            | AnalysisRequest::ExplorationStart { .. }
            | AnalysisRequest::ExplorationNext { .. } => Permission::SubmitInteractive,
            AnalysisRequest::ExplorationStatus { .. }
            | AnalysisRequest::ExplorationJob { .. }
            | AnalysisRequest::LatestExploration { .. }
            | AnalysisRequest::ExplorationRoadmap(_) => Permission::ReadWorkstationActivity,
            AnalysisRequest::UploadStart(_) => Permission::MaintainBackend,
            _ => Permission::ReadWorkstationActivity,
        };
        let context = self
            .resolve(
                principal,
                registration,
                permission,
                ContextRequirement::Registered,
            )
            .await?;
        let owner = &context.registered()?.workstation_id;
        let repo = &self.state.repo;
        let roadmap_requested = matches!(request, AnalysisRequest::ExplorationRoadmap(_));
        let mut response = match request {
            AnalysisRequest::List => AnalysisResponse::Datasets(
                analysis::datasets(repo, owner)
                    .await
                    .map_err(analysis_error)?,
            ),
            AnalysisRequest::Dataset(key) => AnalysisResponse::Dataset(
                analysis::dataset(repo, owner, &key)
                    .await
                    .map_err(analysis_error)?
                    .ok_or_else(crate::missing)?,
            ),
            AnalysisRequest::Profile { scope } => {
                AnalysisResponse::Profile(self.ensure_profile(&context, &scope).await?)
            }
            AnalysisRequest::Recommend { scope } => {
                self.recommend_analysis(&context, &scope).await?
            }
            AnalysisRequest::ValidateBuild { config } => {
                self.validate_analysis_build(&context, config).await?
            }
            AnalysisRequest::Build {
                config,
                plan_id,
                request_id,
                registration_id,
            } => {
                self.submit_analysis_build(
                    &context,
                    config,
                    &plan_id,
                    &request_id,
                    &registration_id,
                )
                .await?
            }
            AnalysisRequest::BuildStatus {
                request_id,
                registration_id,
            } => {
                self.analysis_build_status(&context, &request_id, &registration_id)
                    .await?
            }
            AnalysisRequest::BuildStatusWithEvidence {
                request_id,
                registration_id,
            } => {
                let mut output = self
                    .analysis_build_status(&context, &request_id, &registration_id)
                    .await?;
                if let AnalysisResponse::BuildAttempt(Some(attempt)) = &mut output {
                    if let Some(publication) = &mut attempt.publication {
                        publication.source_verification = attempt
                            .run
                            .receipts
                            .iter()
                            .find(|receipt| {
                                receipt.stage == Stage::Verify
                                    && receipt.status == StageStatus::Complete
                                    && receipt.verification.is_some()
                            })
                            .cloned();
                    }
                }
                output
            }
            AnalysisRequest::ExplorationStart {
                scope,
                request_id,
                registration_id,
            } => {
                Box::pin(self.start_exploration(
                    &context,
                    exploration::ExplorationOrigin::Initial(&scope),
                    &request_id,
                    &registration_id,
                ))
                .await?
            }
            AnalysisRequest::ExplorationNext {
                previous_job_id,
                lens,
                request_id,
                registration_id,
            } => {
                Box::pin(self.start_exploration(
                    &context,
                    exploration::ExplorationOrigin::Next {
                        previous_job_id: &previous_job_id,
                        lens,
                    },
                    &request_id,
                    &registration_id,
                ))
                .await?
            }
            AnalysisRequest::ExplorationStatus {
                request_id,
                registration_id,
            } => {
                self.exploration_status(&context, &request_id, &registration_id)
                    .await?
            }
            AnalysisRequest::ExplorationJob { job_id } => {
                self.exploration_job(&context, &job_id).await?
            }
            AnalysisRequest::LatestExploration { scope } => {
                self.latest_exploration(&context, &scope).await?
            }
            AnalysisRequest::ExplorationRoadmap(lookup) => match lookup {
                ExplorationRoadmapRequest::Job { job_id } => {
                    self.exploration_job(&context, &job_id).await?
                }
                ExplorationRoadmapRequest::Latest { scope } => {
                    self.latest_exploration(&context, &scope).await?
                }
                ExplorationRoadmapRequest::Status {
                    request_id,
                    registration_id,
                } => {
                    self.exploration_status(&context, &request_id, &registration_id)
                        .await?
                }
                _ => return Err(DispatchError::bad_request("Unsupported exploration lookup")),
            },
            AnalysisRequest::Run {
                scope,
                lens,
                mode,
                request_id,
            } => AnalysisResponse::Run(
                self.submit_analysis(&context, scope, lens, mode, &request_id)
                    .await?,
            ),
            AnalysisRequest::Status { job_id } => {
                AnalysisResponse::Run(self.analysis_status(&context, &job_id).await?)
            }
            AnalysisRequest::Cancel { job_id, request_id } => {
                AnalysisResponse::Run(self.cancel_analysis(&context, &job_id, &request_id).await?)
            }
            AnalysisRequest::Latest { scope, lens } => {
                let latest = analysis::latest_run(repo, owner, &scope, lens)
                    .await
                    .map_err(analysis_error)?;
                if let Some(run) = latest.as_ref() {
                    self.authorize_dataset_job(&context, &run.job_id, analysis::POOL)
                        .await?;
                }
                AnalysisResponse::Latest(latest)
            }
            AnalysisRequest::Evidence { scope, row_id } => {
                match analysis::resolve_evidence(repo, owner, &scope, &row_id)
                    .await
                    .map_err(analysis_error)?
                {
                    EvidenceResolution::Available { row } => AnalysisResponse::Evidence(row),
                    EvidenceResolution::Unavailable {
                        reason: EvidenceUnavailableReason::RevisionChanged,
                        ..
                    } => return Err(analysis_error(analysis::ScopeError::SourceChanged.into())),
                    EvidenceResolution::Unavailable {
                        reason,
                        row_id,
                        revision,
                    } => {
                        let activity_scope =
                            activity::scope_for_request(repo, &context, None).await?;
                        if !analysis::published_evidence_cites(
                            repo,
                            context.scope_id(),
                            &activity_scope,
                            &scope,
                            &row_id,
                        )
                        .await
                        .map_err(analysis_error)?
                        {
                            return Err(crate::missing().into());
                        }
                        AnalysisResponse::EvidenceUnavailable {
                            reason,
                            row_id,
                            revision,
                        }
                    }
                    _ => return Err(crate::missing().into()),
                }
            }
            AnalysisRequest::UploadStart(request) => {
                self.begin_analysis_upload(&context, request).await?
            }
            _ => return Err(DispatchError::bad_request("Unsupported analysis operation")),
        };
        if !roadmap_requested {
            if let AnalysisResponse::Exploration(Some(snapshot)) = &mut response {
                snapshot.context.roadmap = None;
                if let Some(receipt) = &mut snapshot.context.selection_receipt {
                    receipt.evidence = None;
                }
            }
        }
        context.revalidate(repo).await?;
        Ok(IpcPayload::Analysis(response))
    }

    async fn authorize_dataset_job(
        &self,
        context: &ResolvedRequest,
        job_id: &str,
        operation: &str,
    ) -> Result<(), DispatchError> {
        let repo = &self.state.repo;
        let scope = activity::scope_for_request(repo, context, None).await?;
        let row = activity::authorized_job(repo, context, &scope, job_id).await?;
        if row.job.operation != operation || !row.private_details_available {
            return Err(crate::missing().into());
        }
        Ok(())
    }

    async fn ensure_profile(
        &self,
        context: &ResolvedRequest,
        scope: &AnalysisScope,
    ) -> Result<DatasetProfile, DispatchError> {
        let repo = &self.state.repo;
        let registration = context.registered()?;
        let owner = &registration.workstation_id;
        let key = self.analysis_profile_key(context, scope)?;
        if let Some(profile) = analysis::read_profile(repo, owner, &key, scope)
            .await
            .map_err(analysis_error)?
        {
            return self.present_profile(context, scope, profile).await;
        }
        if !context.permits(Permission::SubmitInteractive) {
            return Err(ContextFailure::forbidden().into());
        }

        // The revision key fences deduplication. A new identity after an
        // intentional Jobs history retirement cannot replay an old job.
        let now = Utc::now();
        let identity = format!("{key}:{}", now.to_rfc3339());
        let job_id = format!("profile-{:x}", Sha256::digest(identity.as_bytes()));
        let admission = crate::admission::capture(&self.state, context, &job_id).await?;
        let operation = analysis::PROFILE_OPERATION;
        let task_id = format!("{job_id}-scan");
        let job = NewJob {
            id: &job_id,
            kind: "analysis",
            operation,
            parent: None,
            created_at: now,
        };
        let task = NewTask {
            id: &task_id,
            job: &job_id,
            pool: analysis::POOL,
            operation,
            priority: 50,
            deps: Vec::new(),
            input_hash: &key,
            created_at: now,
        };
        run_tx(repo.db(), RetryPolicy::default(), |tx| {
            let (key, job, task, admission) = (&key, &job, &task, &admission);
            async move {
                let prepared = analysis::prepare_profile_in(&tx, owner, key, scope).await?;
                if let analysis::ProfileAdmission::New(dataset) = prepared {
                    let created = job_dispatch::submit_in(&tx, job, task).await?;
                    admission.record_in(&tx, job.id, operation, created).await?;
                    if created {
                        analysis::insert_profile_in(
                            &tx,
                            owner,
                            key,
                            scope.clone(),
                            &dataset,
                            job.id,
                        )
                        .await?;
                    }
                }
                Ok(())
            }
        })
        .await
        .map_err(|error| match &error {
            TxError::Abort(code) if code == "dataset_profile_source_missing" => {
                crate::missing().into()
            }
            TxError::Abort(code) if code == analysis::SOURCE_CHANGED => DispatchError::new(
                StatusCode::CONFLICT,
                "Source revision changed. Reselect the dataset.",
            ),
            TxError::Abort(code) if code == "analysis_admission_busy" => DispatchError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "Analysis queue is full. Finish or cancel a queued analysis.",
            ),
            _ => crate::internal(error).into(),
        })?;
        let profile = analysis::read_profile(repo, owner, &key, scope)
            .await
            .map_err(analysis_error)?
            .ok_or_else(crate::missing)?;
        self.present_profile(context, scope, profile).await
    }

    async fn present_profile(
        &self,
        context: &ResolvedRequest,
        scope: &AnalysisScope,
        mut profile: DatasetProfile,
    ) -> Result<DatasetProfile, DispatchError> {
        self.authorize_dataset_job(context, &profile.job_id, analysis::PROFILE_OPERATION)
            .await?;
        if profile.status == RunStatus::Completed {
            let repo = &self.state.repo;
            let activity = activity::scope_for_request(repo, context, None).await?;
            profile.published =
                analysis::latest_publications(repo, context.scope_id(), &activity, scope)
                    .await
                    .map_err(analysis_error)?;
        }
        Ok(profile)
    }

    async fn analysis_status(
        &self,
        context: &ResolvedRequest,
        job_id: &str,
    ) -> Result<AnalysisRun, DispatchError> {
        self.authorize_dataset_job(context, job_id, analysis::POOL)
            .await?;
        analysis::read_run(
            &self.state.repo,
            &context.registered()?.workstation_id,
            job_id,
        )
        .await
        .map_err(analysis_error)?
        .ok_or_else(|| crate::missing().into())
    }

    async fn submit_analysis(
        &self,
        context: &ResolvedRequest,
        scope: AnalysisScope,
        lens: Lens,
        mode: RunMode,
        request_id: &str,
    ) -> Result<AnalysisRun, DispatchError> {
        if !context.permits(Permission::ReadWorkstationActivity) {
            return Err(ContextFailure::forbidden().into());
        }
        let repo = &self.state.repo;
        let registration = context.registered()?;
        let owner = &registration.workstation_id;
        let origin = serde_json::to_vec(&(
            context.scope_id(),
            &registration.deployment_id,
            &registration.registration_id,
            request_id,
        ))
        .map_err(crate::internal)?;
        let job_id = format!("analysis-{:x}", Sha256::digest(origin));
        let present = analysis::read_run(repo, owner, &job_id)
            .await
            .map_err(analysis_error)?;
        if let Some(previous) = present {
            self.authorize_dataset_job(context, &job_id, analysis::POOL)
                .await?;
            return if previous.scope == scope && previous.lens == lens && previous.mode == mode {
                Ok(previous)
            } else {
                Err(request_conflict())
            };
        }

        let dataset = analysis::dataset_for_scope(repo, owner, &scope)
            .await
            .map_err(analysis_error)?
            .ok_or_else(crate::missing)?;
        validate_scope(&scope, &dataset).map_err(DispatchError::bad_request)?;
        let decode_mode = decoding();
        let mut prior = analysis::reusable_run(repo, owner, &scope, lens)
            .await
            .map_err(analysis_error)?
            .filter(|candidate| candidate.decoding == decode_mode);
        if let Some(candidate) = prior.as_ref() {
            if let Err(error) = self
                .authorize_dataset_job(context, &candidate.job_id, analysis::POOL)
                .await
            {
                if !matches!(error.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) {
                    return Err(error);
                }
                prior = None;
            }
        }
        let input = if decode_mode == StudioDecoding::Baseline {
            serde_json::to_vec(&(&scope, lens, mode))
        } else {
            serde_json::to_vec(&(&scope, lens, mode, decode_mode))
        }
        .map_err(crate::internal)?;
        let input_hash = format!("{:x}", Sha256::digest(input));
        let mut run = AnalysisRun::new(job_id.clone(), scope, lens, mode);
        run.decoding = decode_mode;
        plan_stages(&mut run, prior.as_ref())?;
        self.enqueue_analysis(
            context,
            &run,
            request_id,
            &input_hash,
            AnalysisAdmission::Direct,
        )
        .await?;
        self.analysis_status(context, &job_id).await
    }

    async fn enqueue_analysis(
        &self,
        context: &ResolvedRequest,
        run: &AnalysisRun,
        request_id: &str,
        input_hash: &str,
        origin: AnalysisAdmission<'_>,
    ) -> Result<(), DispatchError> {
        let repo = &self.state.repo;
        let owner = &context.registered()?.workstation_id;
        let job_id = &run.job_id;
        let admission = crate::admission::capture(&self.state, context, request_id).await?;
        let now = Utc::now();
        let task_id = format!("{job_id}-pipeline");
        let job = NewJob {
            id: job_id,
            kind: "analysis",
            operation: analysis::POOL,
            parent: None,
            created_at: now,
        };
        let task = NewTask {
            id: &task_id,
            job: job_id,
            pool: analysis::POOL,
            operation: analysis::POOL,
            priority: 50,
            deps: Vec::new(),
            input_hash,
            created_at: now,
        };
        run_tx(repo.db(), RetryPolicy::default(), |tx| {
            let (job, task, admission) = (&job, &task, &admission);
            async move {
                let created = job_dispatch::submit_in(&tx, job, task).await?;
                admission
                    .record_in(&tx, job.id, job.operation, created)
                    .await?;
                if created {
                    match origin {
                        AnalysisAdmission::Direct => {
                            analysis::insert_run_in(&tx, owner, run).await?
                        }
                        AnalysisAdmission::Confirmed(key, plan) => {
                            analysis::insert_confirmed_build_in(&tx, owner, run, key, plan).await?;
                        }
                        AnalysisAdmission::Exploration {
                            key,
                            plan,
                            context,
                            previous,
                        } => {
                            analysis::insert_exploration_in(
                                &tx, owner, run, key, plan, context, previous,
                            )
                            .await?;
                        }
                    }
                }
                Ok(())
            }
        })
        .await
        .map_err(|error| match &error {
            TxError::Abort(code)
                if matches!(
                    code.as_str(),
                    "dispatch_submission_conflict"
                        | "dispatch_submission_retired"
                        | "request identity already accepted for different work"
                ) =>
            {
                request_conflict()
            }
            TxError::Abort(code) if code == "analysis_admission_busy" => DispatchError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "Analysis queue is full. Finish or cancel a queued analysis.",
            ),
            TxError::Abort(code) if code == analysis::SOURCE_CHANGED => {
                DispatchError::new(StatusCode::CONFLICT, BUILD_SOURCE_CHANGED)
            }
            TxError::Abort(code) if code == "analysis_profile_changed" => {
                DispatchError::new(StatusCode::CONFLICT, BUILD_PROFILE_CHANGED)
            }
            TxError::Abort(code) if code == "analysis_exploration_changed" => DispatchError::new(
                StatusCode::CONFLICT,
                "The previous exploration is unavailable or has no eligible follow-up.",
            ),
            _ => crate::internal(error).into(),
        })?;
        Ok(())
    }

    async fn cancel_analysis(
        &self,
        context: &ResolvedRequest,
        job_id: &str,
        request_id: &str,
    ) -> Result<AnalysisRun, DispatchError> {
        let mut run = self.analysis_status(context, job_id).await?;
        for _ in 0..2 {
            let action = match run.status {
                RunStatus::Queued => Action::Cancel,
                RunStatus::Running => Action::Stop,
                _ => return Ok(run),
            };
            if !context.permits(action.permission()) {
                return Err(ContextFailure::forbidden().into());
            }
            let request = JobActionRequest::new(job_id.to_owned(), request_id.to_owned());
            let result =
                activity_actions::perform_request(&self.state, context, request, action).await;
            run = self.analysis_status(context, job_id).await?;
            if result.is_ok()
                || matches!(
                    run.status,
                    RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled
                )
            {
                return Ok(run);
            }
            if let Err(error) = result {
                if error.0 != StatusCode::CONFLICT {
                    return Err(error.into());
                }
            }
        }
        Err(DispatchError::new(
            StatusCode::CONFLICT,
            "Analysis changed while cancelling. Refresh the job and retry.",
        ))
    }

    async fn begin_analysis_upload(
        &self,
        context: &ResolvedRequest,
        request: CsvUploadRequest,
    ) -> Result<AnalysisResponse, DispatchError> {
        let store =
            self.services.datasets.as_ref().ok_or_else(|| {
                DispatchError::unavailable("Dataset staging store is unavailable")
            })?;
        let binding = datasets::upload_binding(context).ok_or_else(ContextFailure::forbidden)?;
        let (upload_id, part) = store
            .begin_analysis_part(request.size_bytes)
            .await
            .map_err(super::dataset_resource_error)?;
        let started_at = Instant::now();
        let entry = UploadSessionEntry {
            binding,
            analysis: true,
            expires_at: started_at + UPLOAD_LIFETIME,
            cancelled: Arc::new(AtomicBool::new(false)),
            session: Arc::new(Mutex::new(UploadSession {
                expected_sha256: request.sha256.to_ascii_lowercase(),
                expected_size_bytes: request.size_bytes,
                kind: UploadKind::Analysis(request),
                digest: Sha256::new(),
                written_bytes: 0,
                started_at,
                part: Some(part),
            })),
        };
        let mut sessions = self.upload_sessions.lock().await;
        sessions.retain(|_, transfer| transfer.expires_at > Instant::now());
        if sessions.len() >= MAX_LOCAL_UPLOAD_SESSIONS
            || sessions.values().any(|transfer| transfer.analysis)
        {
            return Err(DispatchError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "Finish or cancel the current CSV ingestion first",
            ));
        }
        sessions.insert(upload_id.clone(), entry);
        Ok(AnalysisResponse::UploadTicket { upload_id })
    }

    pub(super) async fn finish_analysis_upload(
        &self,
        context: &ResolvedRequest,
        entry: &UploadSessionEntry,
        request: &CsvUploadRequest,
        part: &datasets::LocalDatasetPart,
        written_sha256: &str,
    ) -> Result<IpcPayload, DispatchError> {
        check_upload_live(entry)?;
        if context.purpose() != CredentialPurpose::Native {
            return Err(ContextFailure::forbidden().into());
        }
        if !written_sha256.eq_ignore_ascii_case(&request.sha256) {
            return Err(DispatchError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "CSV checksum mismatch. Select the file again.",
            ));
        }
        let path = part
            .verified_path(request.size_bytes)
            .await
            .map_err(crate::internal)?;
        let repo = &self.state.repo;
        let registration = context.registered()?;
        const MIB: u64 = 1024 * 1024;
        let store =
            self.services.datasets.as_ref().ok_or_else(|| {
                DispatchError::unavailable("Dataset staging store is unavailable")
            })?;
        let grant = store
            .reserve_local_resources(
                format!("ingest:{}", argos_osint_core::store::new_id()),
                fleetworks_contracts::resource_admission::ResourceVector {
                    cpu_millicores: 300,
                    memory_bytes: 32 * MIB,
                    // The input file remains separately charged through its staging lease.
                    disk_bytes: request
                        .size_bytes
                        .saturating_mul(3)
                        .saturating_add(16 * MIB),
                },
            )
            .await
            .map_err(super::dataset_resource_error)?;
        let import = analysis::import_csv_with_resources(
            repo,
            &registration.workstation_id,
            request,
            path,
            Arc::clone(&entry.cancelled),
            Some((context.authority(), registration)),
            grant,
        );
        tokio::pin!(import);
        let dataset = tokio::select! {
            result = &mut import => result.map_err(analysis_error)?,
            () = tokio::time::sleep(IMPORT_TIMEOUT) => {
                entry.cancelled.store(true, Ordering::Release);
                // Let the importer settle its active batch transaction and join the parser.
                import.await.map_err(|_| {
                    DispatchError::new(StatusCode::REQUEST_TIMEOUT, "CSV ingestion timed out")
                })?
            }
        };
        context.revalidate(repo).await?;
        Ok(IpcPayload::Analysis(AnalysisResponse::Dataset(dataset)))
    }
}

fn plan_stages(run: &mut AnalysisRun, prior: Option<&AnalysisRun>) -> Result<(), DispatchError> {
    let prior = prior.filter(|prior| prior.decoding == run.decoding);
    let target = match run.mode {
        RunMode::Stage(stage) => stage,
        RunMode::Continue | RunMode::Full => Stage::Publish,
        _ => return Err(DispatchError::bad_request("Unsupported analysis mode")),
    };
    let shared_window = prior.is_none_or(|prior| {
        prior.receipts.iter().all(|receipt| {
            receipt
                .rows_total
                .is_none_or(|total| total <= receipt.rows_read)
                && receipt.detail.as_deref().is_none_or(|detail| {
                    detail != argos_osint_core::analysis::FULL_SOURCE_RECEIPT
                        && !detail.contains("window limit")
                })
        })
    });
    let mut contiguous = true;
    for stage in Stage::ALL {
        let reused = prior
            .filter(|prior| {
                (shared_window && matches!(stage, Stage::Ingest | Stage::Extract | Stage::Vet))
                    || (prior.mode == RunMode::Full) == (run.mode == RunMode::Full)
            })
            .and_then(|prior| {
                prior.receipts.iter().find(|receipt| {
                    receipt.stage == stage
                        && matches!(receipt.status, StageStatus::Complete | StageStatus::Skipped)
                })
            });
        if let Some(receipt) = reused.filter(|_| contiguous) {
            run.receipts.push(receipt.clone());
            if let Some(prior) = prior {
                run.findings.extend(
                    prior
                        .findings
                        .iter()
                        .filter(|value| value.stage == stage)
                        .cloned(),
                );
            }
        } else if stage == Stage::Ingest
            && matches!(run.mode, RunMode::Stage(other) if other != Stage::Ingest)
        {
            let mut receipt = StageReceipt::new(stage, StageStatus::Complete);
            receipt.detail = Some("Source revision selected and validated".to_owned());
            run.receipts.push(receipt);
        } else if matches!(run.mode, RunMode::Stage(_)) && stage != target {
            return Err(DispatchError::new(
                StatusCode::CONFLICT,
                format!("Run {} first, or continue the pipeline.", stage.label()),
            ));
        } else {
            run.receipts
                .push(StageReceipt::new(stage, StageStatus::Pending));
            contiguous = false;
        }
        if stage == target {
            break;
        }
    }
    Ok(())
}

fn request_conflict() -> DispatchError {
    DispatchError::new(
        StatusCode::CONFLICT,
        "Analysis request ID is already in use",
    )
}

fn analysis_error(error: anyhow::Error) -> DispatchError {
    match error.downcast_ref::<analysis::ScopeError>() {
        Some(analysis::ScopeError::SourceChanged) => {
            return DispatchError::new(
                StatusCode::CONFLICT,
                "Source revision changed. Reselect the dataset.",
            );
        }
        Some(analysis::ScopeError::Missing) => return crate::missing().into(),
        Some(analysis::ScopeError::UnknownField) => {
            return DispatchError::bad_request("Analysis field is unavailable in this dataset");
        }
        _ => {}
    }
    if let Some(error) = error.downcast_ref::<analysis::CsvImportError>() {
        let status = match error {
            analysis::CsvImportError::AccessChanged => StatusCode::UNAUTHORIZED,
            analysis::CsvImportError::Capacity => StatusCode::TOO_MANY_REQUESTS,
            analysis::CsvImportError::Cancelled => StatusCode::CONFLICT,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        return DispatchError::new(status, error.to_string());
    }
    crate::internal(error).into()
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::DatasetKey;

    use super::*;

    #[test]
    fn scopes_gate_stages_and_continue_preserves_only_the_completed_prefix() {
        let scope = AnalysisScope::new(DatasetKey::Actors, "rev-1".to_owned());
        let make = |mode| AnalysisRun::new("test".to_owned(), scope.clone(), Lens::Spectrum, mode);
        let mut vet = make(RunMode::Stage(Stage::Vet));
        assert_eq!(
            plan_stages(&mut vet, None).unwrap_err().status,
            StatusCode::CONFLICT
        );
        let mut extract = make(RunMode::Stage(Stage::Extract));
        plan_stages(&mut extract, None).unwrap();
        assert_eq!(extract.receipts.len(), 2);
        assert_eq!(extract.receipts[0].status, StageStatus::Complete);
        assert_eq!(extract.receipts[1].status, StageStatus::Pending);
        extract.receipts[1].status = StageStatus::Complete;
        extract
            .receipts
            .push(StageReceipt::new(Stage::Analyze, StageStatus::Complete));

        let mut continued = make(RunMode::Continue);
        plan_stages(&mut continued, Some(&extract)).unwrap();
        assert_eq!(continued.receipts.len(), Stage::ALL.len());
        assert_eq!(continued.receipts[1].status, StageStatus::Complete);
        assert!(continued.receipts[2..]
            .iter()
            .all(|receipt| receipt.status == StageStatus::Pending));
    }

    #[test]
    fn analysis_stages_require_the_same_decoding_mode_for_reuse() {
        let scope = AnalysisScope::new(DatasetKey::Actors, "rev-1".to_owned());
        let make = |id: &str| {
            AnalysisRun::new(
                id.to_owned(),
                scope.clone(),
                Lens::Spectrum,
                RunMode::Continue,
            )
        };
        let mut prior = make("prior");
        prior.decoding = StudioDecoding::Numeric;
        prior
            .receipts
            .push(StageReceipt::new(Stage::Ingest, StageStatus::Complete));
        let mut continued = make("matching");
        continued.decoding = StudioDecoding::Numeric;
        plan_stages(&mut continued, Some(&prior)).unwrap();
        assert_eq!(continued.receipts[0].status, StageStatus::Complete);

        let mut switched = make("different");
        switched.decoding = StudioDecoding::CalendarNumeric;
        plan_stages(&mut switched, Some(&prior)).unwrap();
        assert!(switched
            .receipts
            .iter()
            .all(|receipt| receipt.status == StageStatus::Pending));
        assert!(switched.findings.is_empty());
    }
}
