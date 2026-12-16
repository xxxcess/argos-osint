//! Admission and recovery for one bounded dataset journey.

use argos_osint_core::analysis::decoding;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::job_context;
use axum::http::StatusCode;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::OPERATOR_SELECTED_EXPLORATION_POLICY;
use fleetworks_contracts::context::Permission;
use sha2::Digest;
use sha2::Sha256;

use super::analysis_error;
use super::plan_stages;
use super::request_conflict;
use super::AnalysisAdmission;
use super::DispatchError;
use super::LocalGateway;
use super::ResolvedRequest;
use crate::activity;
use crate::request_context::ContextFailure;

#[derive(Clone, Copy)]
pub(super) enum ExplorationOrigin<'a> {
    Initial(&'a AnalysisScope),
    Next {
        previous_job_id: &'a str,
        lens: Option<Lens>,
    },
}

impl LocalGateway {
    pub(super) async fn start_exploration(
        &self,
        context: &ResolvedRequest,
        origin: ExplorationOrigin<'_>,
        request_id: &str,
        registration_id: &str,
    ) -> Result<AnalysisResponse, DispatchError> {
        if !context.permits(Permission::ReadWorkstationActivity) {
            return Err(ContextFailure::forbidden().into());
        }
        let job_id = exploration_id(context, origin, request_id, registration_id)?;
        if let Some(saved) = self
            .accepted_exploration(context, request_id, registration_id)
            .await?
        {
            return replay(saved, origin, &job_id);
        }
        if registration_id != context.registered()?.registration_id {
            return Err(DispatchError::new(
                StatusCode::CONFLICT,
                "The workstation registration changed. Check the original exploration request.",
            ));
        }
        let admission = self
            .admit_exploration(context, origin, &job_id, request_id)
            .await;
        // A matching request can commit during validation or while a retry
        // observes an admission error. Resolve the original committed attempt.
        if let Some(saved) = self
            .accepted_exploration(context, request_id, registration_id)
            .await?
        {
            return replay(saved, origin, &job_id);
        }
        admission?;
        Err(crate::missing().into())
    }

    async fn admit_exploration(
        &self,
        context: &ResolvedRequest,
        origin: ExplorationOrigin<'_>,
        job_id: &str,
        request_id: &str,
    ) -> Result<(), DispatchError> {
        let repo = &self.state.repo;
        let registered = context.registered()?;
        let owner = &registered.workstation_id;
        let (scope, previous, selected_lens) = match origin {
            ExplorationOrigin::Initial(scope) => (scope.clone(), None, None),
            ExplorationOrigin::Next {
                previous_job_id,
                lens,
            } => {
                let prior = self
                    .read_exploration_job(context, previous_job_id)
                    .await?
                    .ok_or_else(crate::missing)?;
                if prior.run.decoding != decoding() {
                    return Err(DispatchError::new(
                        StatusCode::CONFLICT,
                        "Dataset decoding changed. Start a new exploration.",
                    ));
                }
                let scope = AnalysisScope::new(
                    prior.run.scope.dataset.clone(),
                    prior.run.scope.revision.clone(),
                );
                (scope, Some(prior), lens)
            }
        };
        let key = self.analysis_profile_key(context, &scope)?;
        let policy = self.analysis_policy.as_deref();
        let (plan, selection) = if let Some(previous) = &previous {
            analysis::plan_next_exploration(
                repo,
                owner,
                &key,
                previous,
                selected_lens,
                policy,
                self.analysis_proposals,
            )
            .await
        } else {
            let dataset = analysis::dataset_for_scope(repo, owner, &scope)
                .await
                .map_err(analysis_error)?
                .ok_or_else(crate::missing)?;
            analysis::plan_exploration_with_policy(
                repo,
                owner,
                &key,
                &scope,
                dataset.title,
                policy,
                self.analysis_proposals,
            )
            .await
        }
        .map_err(analysis_error)?
        .ok_or_else(|| {
            let reason = match origin {
                ExplorationOrigin::Initial(_) => {
                    "The current dataset profile has no recommended lens for exploration."
                }
                ExplorationOrigin::Next { lens: Some(_), .. } => {
                    "The selected lens is unavailable on the current profile."
                }
                ExplorationOrigin::Next { lens: None, .. } => {
                    "The previous exploration has no eligible follow-up on the current profile."
                }
            };
            DispatchError::new(StatusCode::CONFLICT, reason)
        })?;
        self.authorize_dataset_job(
            context,
            &selection.profile_job_id,
            analysis::PROFILE_OPERATION,
        )
        .await?;
        let mut run = AnalysisRun::new(
            job_id.to_owned(),
            plan.config.scope.clone(),
            plan.config.lens,
            plan.config.mode,
        );
        run.decoding = decoding();
        plan_stages(&mut run, None)?;
        // A predecessor still owns one successor across registrations. Match an
        // explicit choice as part of the transaction's existing work fingerprint.
        let explicit_input = selected_lens.map(|lens| format!("{job_id}:{}", lens.id()));
        let input_hash = if let Some(input) = explicit_input.as_deref() {
            input
        } else if previous.is_some() {
            job_id
        } else {
            &plan.plan_id
        };
        self.enqueue_analysis(
            context,
            &run,
            request_id,
            input_hash,
            AnalysisAdmission::Exploration {
                key: &key,
                plan: &plan,
                context: &selection,
                previous: previous.as_ref(),
            },
        )
        .await
    }

    async fn accepted_exploration(
        &self,
        context: &ResolvedRequest,
        request_id: &str,
        registration_id: &str,
    ) -> Result<Option<AnalysisExploration>, DispatchError> {
        let repo = &self.state.repo;
        let registered = context.registered()?;
        let Some(accepted) = job_context::accepted_request(
            repo,
            context.authority(),
            registered,
            registration_id,
            analysis::POOL,
            request_id,
        )
        .await
        .map_err(crate::internal)?
        else {
            return Ok(None);
        };
        let saved = self
            .read_exploration_job(context, &accepted.job_id)
            .await?
            .ok_or_else(request_conflict)?;
        Ok(Some(saved))
    }

    async fn read_exploration_job(
        &self,
        context: &ResolvedRequest,
        job_id: &str,
    ) -> Result<Option<AnalysisExploration>, DispatchError> {
        self.authorize_dataset_job(context, job_id, analysis::POOL)
            .await?;
        let owner = &context.registered()?.workstation_id;
        analysis::read_exploration(&self.state.repo, owner, job_id)
            .await
            .map_err(analysis_error)
    }

    pub(super) async fn exploration_status(
        &self,
        context: &ResolvedRequest,
        request_id: &str,
        registration_id: &str,
    ) -> Result<AnalysisResponse, DispatchError> {
        Ok(AnalysisResponse::Exploration(
            self.accepted_exploration(context, request_id, registration_id)
                .await?
                .map(Box::new),
        ))
    }

    pub(super) async fn exploration_job(
        &self,
        context: &ResolvedRequest,
        job_id: &str,
    ) -> Result<AnalysisResponse, DispatchError> {
        Ok(AnalysisResponse::Exploration(
            self.read_exploration_job(context, job_id)
                .await?
                .map(Box::new),
        ))
    }

    pub(super) async fn latest_exploration(
        &self,
        context: &ResolvedRequest,
        scope: &AnalysisScope,
    ) -> Result<AnalysisResponse, DispatchError> {
        let repo = &self.state.repo;
        let activity = activity::scope_for_request(repo, context, None).await?;
        let saved = analysis::latest_exploration(repo, context.scope_id(), &activity, scope)
            .await
            .map_err(analysis_error)?;
        Ok(AnalysisResponse::Exploration(saved.map(Box::new)))
    }
}

fn exploration_id(
    context: &ResolvedRequest,
    origin: ExplorationOrigin<'_>,
    request_id: &str,
    registration_id: &str,
) -> Result<String, DispatchError> {
    let registered = context.registered()?;
    let (kind, registration, key) = match origin {
        ExplorationOrigin::Initial(_) => ("dataset-exploration-v1", registration_id, request_id),
        ExplorationOrigin::Next {
            previous_job_id, ..
        } => ("dataset-exploration-next-v1", "", previous_job_id),
    };
    let identity = serde_json::to_vec(&(
        kind,
        context.scope_id(),
        &registered.deployment_id,
        &registered.workstation_id,
        registration,
        key,
    ))
    .map_err(crate::internal)?;
    Ok(format!("analysis-{:x}", Sha256::digest(identity)))
}

fn replay(
    saved: AnalysisExploration,
    origin: ExplorationOrigin<'_>,
    expected_id: &str,
) -> Result<AnalysisResponse, DispatchError> {
    let matches_origin = match origin {
        ExplorationOrigin::Initial(scope) => {
            saved.run.scope.dataset == scope.dataset && saved.run.scope.revision == scope.revision
        }
        ExplorationOrigin::Next {
            previous_job_id,
            lens,
        } => {
            let saved_lens = (saved.context.policy_version == OPERATOR_SELECTED_EXPLORATION_POLICY)
                .then_some(saved.run.lens);
            saved.context.previous_job_id.as_deref() == Some(previous_job_id) && saved_lens == lens
        }
    };
    if saved.run.job_id != expected_id || !matches_origin {
        return Err(request_conflict());
    }
    Ok(AnalysisResponse::Exploration(Some(Box::new(saved))))
}
