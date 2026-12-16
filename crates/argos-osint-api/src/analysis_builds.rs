//! Negotiated profile-based builds and read-only exact-request recovery.

use argos_osint_core::analysis::decoding;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::job_context;
use axum::http::StatusCode;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ProductBuildAttempt;
use fleetworks_contracts::analysis::ProductBuildConfig;
use fleetworks_contracts::analysis::ProductBuildPlan;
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
use super::BUILD_PROFILE_CHANGED;
use super::BUILD_SOURCE_CHANGED;
use crate::request_context::ContextFailure;

impl LocalGateway {
    pub(super) async fn recommend_analysis(
        &self,
        context: &ResolvedRequest,
        scope: &AnalysisScope,
    ) -> Result<AnalysisResponse, DispatchError> {
        let owner = &context.registered()?.workstation_id;
        let key = self.analysis_profile_key(context, scope)?;
        let plan = analysis::recommend_product_with_policy(
            &self.state.repo,
            owner,
            &key,
            scope,
            self.analysis_policy.as_deref(),
            self.analysis_proposals,
        )
        .await
        .map_err(analysis_error)?;
        if let Some(plan) = &plan {
            self.authorize_dataset_job(
                context,
                &plan.config.profile_job_id,
                analysis::PROFILE_OPERATION,
            )
            .await?;
        }
        Ok(AnalysisResponse::Recommendation(plan.map(Box::new)))
    }

    pub(super) async fn validate_analysis_build(
        &self,
        context: &ResolvedRequest,
        config: ProductBuildConfig,
    ) -> Result<AnalysisResponse, DispatchError> {
        let key = self.analysis_profile_key(context, &config.scope)?;
        let validated = self.checked_analysis_plan(context, config, &key).await;
        match validated {
            Ok(Ok(plan)) => Ok(AnalysisResponse::BuildPlan(Box::new(plan))),
            Ok(Err(reason)) => Ok(AnalysisResponse::BuildInvalid(reason.to_owned())),
            Err(error)
                if matches!(error.status, StatusCode::CONFLICT | StatusCode::BAD_REQUEST) =>
            {
                Ok(AnalysisResponse::BuildInvalid(error.message))
            }
            Err(error) => Err(error),
        }
    }

    async fn checked_analysis_plan(
        &self,
        context: &ResolvedRequest,
        config: ProductBuildConfig,
        key: &str,
    ) -> Result<Result<ProductBuildPlan, &'static str>, DispatchError> {
        let owner = &context.registered()?.workstation_id;
        let plan = analysis::validate_product(&self.state.repo, owner, key, config)
            .await
            .map_err(analysis_error)?;
        if let Ok(plan) = &plan {
            self.authorize_dataset_job(
                context,
                &plan.config.profile_job_id,
                analysis::PROFILE_OPERATION,
            )
            .await?;
        }
        Ok(plan)
    }

    async fn confirmed_attempt(
        &self,
        context: &ResolvedRequest,
        request_id: &str,
        original_registration: &str,
    ) -> Result<Option<ProductBuildAttempt>, DispatchError> {
        let repo = &self.state.repo;
        let registered = context.registered()?;
        let accepted = job_context::accepted_request(
            repo,
            context.authority(),
            registered,
            original_registration,
            analysis::POOL,
            request_id,
        )
        .await
        .map_err(crate::internal)?;
        let Some(accepted) = accepted else {
            return Ok(None);
        };
        self.authorize_dataset_job(context, &accepted.job_id, analysis::POOL)
            .await?;
        let attempt =
            analysis::read_build_attempt(repo, &registered.workstation_id, &accepted.job_id)
                .await
                .map_err(analysis_error)?
                .ok_or_else(request_conflict)?;
        Ok(Some(attempt))
    }

    pub(super) async fn analysis_build_status(
        &self,
        context: &ResolvedRequest,
        request_id: &str,
        original_registration: &str,
    ) -> Result<AnalysisResponse, DispatchError> {
        Ok(AnalysisResponse::BuildAttempt(
            self.confirmed_attempt(context, request_id, original_registration)
                .await?
                .map(Box::new),
        ))
    }

    pub(super) async fn submit_analysis_build(
        &self,
        context: &ResolvedRequest,
        config: ProductBuildConfig,
        plan_id: &str,
        request_id: &str,
        original_registration: &str,
    ) -> Result<AnalysisResponse, DispatchError> {
        if !context.permits(Permission::ReadWorkstationActivity) {
            return Err(ContextFailure::forbidden().into());
        }
        let current = context.registered()?;
        let config = config.canonical();
        // Resolve an accepted request before checking the current profile. The
        // user may be recovering its response after source or registration changes.
        if let Some(attempt) = self
            .confirmed_attempt(context, request_id, original_registration)
            .await?
        {
            return replay(attempt, &config, plan_id);
        }
        if current.registration_id != original_registration {
            return Err(DispatchError::new(
                StatusCode::CONFLICT,
                "The build's original registration changed. Check the original request status.",
            ));
        }
        let key = self.analysis_profile_key(context, &config.scope)?;
        let validated = self
            .checked_analysis_plan(context, config.clone(), &key)
            .await;
        let plan = match validated {
            Ok(Ok(plan)) if plan.plan_id == plan_id => plan,
            other => {
                // A concurrent identical request may have committed while
                // validation was in flight. Prefer its original receipt.
                if let Some(attempt) = self
                    .confirmed_attempt(context, request_id, original_registration)
                    .await?
                {
                    return replay(attempt, &config, plan_id);
                }
                return match other {
                    Ok(Err(reason)) => Ok(AnalysisResponse::BuildInvalid(reason.to_owned())),
                    Ok(Ok(_)) => Ok(AnalysisResponse::BuildInvalid(
                        "Build configuration changed. Review and confirm it again.".to_owned(),
                    )),
                    Err(error)
                        if error.status == StatusCode::CONFLICT
                            || error.status == StatusCode::BAD_REQUEST =>
                    {
                        Ok(AnalysisResponse::BuildInvalid(error.message))
                    }
                    Err(error) => Err(error),
                };
            }
        };
        let origin = serde_json::to_vec(&(
            "confirmed-product-v1",
            context.scope_id(),
            &current.deployment_id,
            &current.workstation_id,
            original_registration,
            request_id,
        ))
        .map_err(crate::internal)?;
        let job_id = format!("analysis-{:x}", Sha256::digest(origin));
        let mut run = AnalysisRun::new(job_id, config.scope.clone(), config.lens, config.mode);
        run.decoding = decoding();
        plan_stages(&mut run, None)?;
        if let Err(error) = self
            .enqueue_analysis(
                context,
                &run,
                request_id,
                &plan.plan_id,
                AnalysisAdmission::Confirmed(&key, &plan),
            )
            .await
        {
            if error.status != StatusCode::CONFLICT
                || !matches!(
                    error.message.as_str(),
                    BUILD_SOURCE_CHANGED | BUILD_PROFILE_CHANGED
                )
            {
                return Err(error);
            }
            if let Some(attempt) = self
                .confirmed_attempt(context, request_id, original_registration)
                .await?
            {
                return replay(attempt, &config, plan_id);
            }
            return Ok(AnalysisResponse::BuildInvalid(error.message));
        }
        let attempt = self
            .confirmed_attempt(context, request_id, original_registration)
            .await?
            .ok_or_else(crate::missing)?;
        replay(attempt, &config, plan_id)
    }
}

impl LocalGateway {
    pub(super) fn analysis_profile_key(
        &self,
        context: &ResolvedRequest,
        scope: &AnalysisScope,
    ) -> Result<String, DispatchError> {
        let registered = context.registered()?;
        let profile_scope = AnalysisScope::new(scope.dataset.clone(), scope.revision.clone());
        analysis::profile_key_with_proposals(
            context.scope_id(),
            &registered.deployment_id,
            &registered.workstation_id,
            &profile_scope,
            self.analysis_proposals,
        )
        .map_err(|error| crate::internal(error).into())
    }
}

fn replay(
    attempt: ProductBuildAttempt,
    config: &ProductBuildConfig,
    plan_id: &str,
) -> Result<AnalysisResponse, DispatchError> {
    if &attempt.config != config || attempt.plan_id != plan_id {
        return Err(request_conflict());
    }
    Ok(AnalysisResponse::BuildAttempt(Some(Box::new(attempt))))
}
