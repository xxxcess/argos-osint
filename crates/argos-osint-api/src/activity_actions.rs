//! Permission-separated action adapters over actual guarded durable mutations.

use argos_osint_core::storage::job_actions;
use argos_osint_core::storage::job_actions::Action;
use argos_osint_core::storage::job_actions::ActionReceipt;
use argos_osint_core::storage::job_actions::DeleteError;
use argos_osint_core::storage::jobs_client;
use argos_osint_core::storage::tx::TxError;
use axum::extract::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::job_actions::JobActionRequest;
use fleetworks_contracts::job_actions::JobActionResponse;

use crate::request_context::ContextFailure;
use crate::request_context::ResolvedRequest;
use crate::ApiError;
use crate::ApiResult;
use crate::ApiState;

pub(crate) async fn cancel(
    State(state): State<ApiState>,
    context: Option<Extension<ResolvedRequest>>,
    Json(input): Json<JobActionRequest>,
) -> ApiResult {
    perform(state, context, input, Action::Cancel).await
}

pub(crate) async fn retry(
    State(state): State<ApiState>,
    context: Option<Extension<ResolvedRequest>>,
    Json(input): Json<JobActionRequest>,
) -> ApiResult {
    perform(state, context, input, Action::Retry).await
}

pub(crate) async fn stop(
    State(state): State<ApiState>,
    context: Option<Extension<ResolvedRequest>>,
    Json(input): Json<JobActionRequest>,
) -> ApiResult {
    perform(state, context, input, Action::Stop).await
}

pub(crate) async fn resume(
    State(state): State<ApiState>,
    context: Option<Extension<ResolvedRequest>>,
    Json(input): Json<JobActionRequest>,
) -> ApiResult {
    perform(state, context, input, Action::Resume).await
}

pub(crate) async fn delete(
    State(state): State<ApiState>,
    context: Option<Extension<ResolvedRequest>>,
    Json(input): Json<JobActionRequest>,
) -> ApiResult {
    perform(state, context, input, Action::Delete).await
}

pub(crate) async fn perform_request(
    state: &ApiState,
    context: &ResolvedRequest,
    input: JobActionRequest,
    action: Action,
) -> Result<serde_json::Value, ApiError> {
    if !context.permits(action.permission())
        || !context.permits(Permission::ReadWorkstationActivity)
    {
        return Err(ContextFailure::forbidden().into());
    }
    if !argos_osint_core::intel_service::valid_id(&input.id)
        || input.request_id.is_empty()
        || input.request_id.len() > 128
        || !input
            .request_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(crate::bad());
    }
    let scope = crate::activity::scope_for_request(&state.repo, context, None).await?;
    let receipt = if action == Action::Delete {
        delete_request(state, context, &input).await?
    } else {
        let job = crate::activity::authorized_job(&state.repo, context, &scope, &input.id).await?;
        if !job.private_details_available {
            return Err(ContextFailure::forbidden().into());
        }
        let admission = crate::admission::capture(state, context, &input.request_id).await?;
        // The storage transaction validates current proof, ownership and
        // state together with the mutation and durable receipt.
        job_actions::perform(&state.repo, &admission, action, &input.id)
            .await
            .map_err(action_error)?
    };
    serde_json::to_value(JobActionResponse::from_receipt(receipt))
        .map_err(|_| ContextFailure::unavailable().into())
}

async fn delete_request(
    state: &ApiState,
    context: &ResolvedRequest,
    input: &JobActionRequest,
) -> Result<ActionReceipt, ApiError> {
    job_actions::delete_with_log_purge(
        &state.repo,
        &input.id,
        jobs_client::MAX_JOB_LOG_PURGE,
        || async { crate::admission::capture(state, context, &input.request_id).await },
        |ids| {
            let ids = ids.to_vec();
            async move {
                jobs_client::purge_job_logs(&ids).await.map_err(|_| {
                    ApiError(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Job logs could not be removed; retry the deletion",
                    )
                })
            }
        },
    )
    .await
    .map_err(|error| match error {
        DeleteError::Storage(error) => action_error(error),
        DeleteError::Admission(error) | DeleteError::LogPurge(error) => error,
    })
}

async fn perform(
    state: ApiState,
    context: Option<Extension<ResolvedRequest>>,
    input: JobActionRequest,
    action: Action,
) -> ApiResult {
    let Some(Extension(context)) = context else {
        return Err(ContextFailure::registration_required().into());
    };
    Ok(Json(
        perform_request(&state, &context, input, action).await?,
    ))
}

fn action_error(error: TxError) -> ApiError {
    match &error {
        TxError::Abort(code) if code == "job_action:invalid" => crate::bad(),
        TxError::Abort(code) if code == "job_action:forbidden" => {
            ContextFailure::forbidden().into()
        }
        TxError::Abort(code) if code == "job_action:unavailable" => {
            ContextFailure::missing().into()
        }
        TxError::Abort(code)
            if matches!(
                code.as_str(),
                "job_action:unsupported"
                    | "job_action:request_conflict"
                    | "job_action:context_changed"
                    | "connect:revision"
            ) =>
        {
            ApiError(
                StatusCode::CONFLICT,
                "Job action or current context changed; refresh before retrying",
            )
        }
        TxError::Abort(code) if matches!(code.as_str(), "connect:missing" | "connect:revoked") => {
            ContextFailure::registration_required().into()
        }
        _ => ContextFailure::unavailable().into(),
    }
}
