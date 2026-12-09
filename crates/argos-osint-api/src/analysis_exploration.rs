//! Admission and recovery for one bounded dataset journey.

use argos_osint_core::storage::analysis;
use argos_osint_core::storage::job_context;
use axum::http::StatusCode;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::context::Permission;
use sha2::Digest;
use sha2::Sha256;

use super::analysis_error;
use super::builds::profile_key;
use super::plan_stages;
use super::request_conflict;
use super::AnalysisAdmission;
use super::DispatchError;
use super::LocalGateway;
use super::ResolvedRequest;
use crate::activity;
use crate::request_context::ContextFailure;

impl LocalGateway {
    pub(super) async fn start_exploration(
        &self,
        context: &ResolvedRequest,
        scope: AnalysisScope,
        request_id: &str,
        registration_id: &str,
    ) -> Result<AnalysisResponse, DispatchError> {
        if !context.permits(Permission::ReadWorkstationActivity) {
            return Err(ContextFailure::forbidden().into());
        }
        if let Some(saved) = self
            .accepted_exploration(context, request_id, registration_id)
            .await?
        {
            return replay(saved, &scope);
        }
        if registration_id != context.registered()?.registration_id {
            return Err(DispatchError::new(
                StatusCode::CONFLICT,
                "The workstation registration changed. Check the original exploration request.",
            ));
        }
        let admission = self
            .admit_exploration(context, &scope, request_id, registration_id)
            .await;
        // A matching request can commit during validation or while a retry
        // observes an admission error. Resolve the original committed attempt.
        if let Some(saved) = self
            .accepted_exploration(context, request_id, registration_id)
            .await?
        {
            return replay(saved, &scope);
        }
        admission?;
        Err(crate::missing().into())
    }

    async fn admit_exploration(
        &self,
        context: &ResolvedRequest,
        scope: &AnalysisScope,
        request_id: &str,
        registration_id: &str,
    ) -> Result<(), DispatchError> {
        let repo = &self.state.repo;
        let registered = context.registered()?;
        let owner = &registered.workstation_id;
        let dataset = analysis::dataset_for_scope(repo, owner, scope)
            .await
            .map_err(analysis_error)?
            .ok_or_else(crate::missing)?;
        let key = profile_key(context, scope)?;
        let (plan, selection) = analysis::plan_exploration_with_policy(
            repo,
            owner,
            &key,
            scope,
            dataset.title,
            self.analysis_policy.as_deref(),
        )
        .await
        .map_err(analysis_error)?
        .ok_or_else(|| {
            DispatchError::new(
                StatusCode::CONFLICT,
                "The current dataset profile has no recommended lens for exploration.",
            )
        })?;
        self.authorize_dataset_job(
            context,
            &selection.profile_job_id,
            analysis::PROFILE_OPERATION,
        )
        .await?;
        let identity = serde_json::to_vec(&(
            "dataset-exploration-v1",
            context.scope_id(),
            &registered.deployment_id,
            owner,
            registration_id,
            request_id,
        ))
        .map_err(crate::internal)?;
        let mut run = AnalysisRun::new(
            format!("analysis-{:x}", Sha256::digest(identity)),
            plan.config.scope.clone(),
            plan.config.lens,
            plan.config.mode,
        );
        plan_stages(&mut run, None)?;
        self.enqueue_analysis(
            context,
            &run,
            request_id,
            &plan.plan_id,
            AnalysisAdmission::Exploration(&key, &plan, &selection),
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

fn replay(
    saved: AnalysisExploration,
    scope: &AnalysisScope,
) -> Result<AnalysisResponse, DispatchError> {
    if saved.run.scope.dataset != scope.dataset || saved.run.scope.revision != scope.revision {
        return Err(request_conflict());
    }
    Ok(AnalysisResponse::Exploration(Some(Box::new(saved))))
}
