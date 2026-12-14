//! Shared job lifecycle action vocabulary, routes, permissions, and wire receipts.

use serde::Deserialize;
use serde::Serialize;

use crate::context::Permission;
use crate::JOB_CANCEL_PATH;
use crate::JOB_DELETE_PATH;
use crate::JOB_RESUME_PATH;
use crate::JOB_RETRY_PATH;
use crate::JOB_STOP_PATH;

/// Guarded operator lifecycle action over a private workstation job.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum JobAction {
    Cancel,
    Stop,
    Resume,
    Retry,
    Delete,
}

impl JobAction {
    /// Stable lowercase identifier used in receipts, storage keys, and logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::Stop => "stop",
            Self::Resume => "resume",
            Self::Retry => "retry",
            Self::Delete => "delete",
        }
    }

    /// Versioned HTTP route path for this action.
    #[must_use]
    pub const fn route(self) -> &'static str {
        match self {
            Self::Cancel => JOB_CANCEL_PATH,
            Self::Stop => JOB_STOP_PATH,
            Self::Resume => JOB_RESUME_PATH,
            Self::Retry => JOB_RETRY_PATH,
            Self::Delete => JOB_DELETE_PATH,
        }
    }

    /// Separate permission required alongside `ReadWorkstationActivity`.
    #[must_use]
    pub const fn permission(self) -> Permission {
        match self {
            Self::Cancel => Permission::CancelJob,
            Self::Stop => Permission::StopJob,
            Self::Resume => Permission::ResumeJob,
            Self::Retry => Permission::RetryJob,
            Self::Delete => Permission::DeleteJob,
        }
    }

    /// Stable Embedded IPC operation name.
    #[must_use]
    pub const fn ipc_operation_name(self) -> &'static str {
        match self {
            Self::Cancel => "job_cancel",
            Self::Stop => "job_stop",
            Self::Resume => "job_resume",
            Self::Retry => "job_retry",
            Self::Delete => "job_delete",
        }
    }

    /// Whether a successful action re-queues work rather than settling immediately.
    #[must_use]
    pub const fn requeues_work(self) -> bool {
        matches!(self, Self::Retry | Self::Resume)
    }

    /// Whether a job in `state` is eligible to accept this action before backend
    /// ownership, permission, and resource-slot checks.
    #[must_use]
    pub fn allows_state(self, state: &str) -> bool {
        match self {
            Self::Cancel => matches!(state, "queued" | "paused"),
            Self::Stop => state == "running",
            Self::Resume => state == "paused",
            Self::Retry => state == "failed",
            Self::Delete => matches!(state, "completed" | "failed" | "cancelled"),
        }
    }

    /// Resolve a versioned HTTP route path into its canonical `JobAction`.
    #[must_use]
    pub fn from_route(path: &str) -> Option<Self> {
        match path {
            JOB_CANCEL_PATH => Some(Self::Cancel),
            JOB_STOP_PATH => Some(Self::Stop),
            JOB_RESUME_PATH => Some(Self::Resume),
            JOB_RETRY_PATH => Some(Self::Retry),
            JOB_DELETE_PATH => Some(Self::Delete),
            _ => None,
        }
    }
}

/// Request payload shared by Cancel, Stop, Resume, Retry, and Delete job actions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct JobActionRequest {
    pub id: String,
    pub request_id: String,
}

impl JobActionRequest {
    /// Construct a bounded job action request.
    #[must_use]
    pub fn new(id: String, request_id: String) -> Self {
        Self { id, request_id }
    }
}

/// Durable action acknowledgement, separate from an operation's final outcome.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct JobActionReceipt {
    pub action_id: String,
    pub job_id: String,
    pub action: JobAction,
    pub state: String,
    pub affected_tasks: u64,
}

impl JobActionReceipt {
    /// Construct a durable action receipt.
    #[must_use]
    pub fn new(
        action_id: String,
        job_id: String,
        action: JobAction,
        state: String,
        affected_tasks: u64,
    ) -> Self {
        Self {
            action_id,
            job_id,
            action,
            state,
            affected_tasks,
        }
    }
}

/// Wire response returned by both HTTP and Embedded IPC job action handlers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct JobActionResponse {
    pub done: bool,
    pub requeued: u64,
    pub receipt: JobActionReceipt,
}

impl JobActionResponse {
    /// Build the canonical wire response from a committed durable receipt.
    #[must_use]
    pub fn from_receipt(receipt: JobActionReceipt) -> Self {
        let requeues_work = receipt.action.requeues_work();
        let requeued = if requeues_work {
            receipt.affected_tasks
        } else {
            0
        };
        Self {
            done: !requeues_work,
            requeued,
            receipt,
        }
    }

    /// Validate that this response matches the requested job and action contract.
    #[must_use]
    pub fn matches_expected(&self, job_id: &str, action: JobAction) -> bool {
        if self.receipt.job_id != job_id
            || self.receipt.action != action
            || self.receipt.action_id.is_empty()
        {
            return false;
        }
        match action {
            JobAction::Cancel => {
                self.done
                    && self.requeued == 0
                    && self.receipt.state == "cancelled"
                    && self.receipt.affected_tasks == 1
            }
            JobAction::Retry => {
                !self.done
                    && self.requeued == 1
                    && self.receipt.state == "queued"
                    && self.receipt.affected_tasks == 1
            }
            JobAction::Resume => {
                !self.done
                    && self.receipt.state == "queued"
                    && self.requeued > 0
                    && self.requeued == self.receipt.affected_tasks
            }
            JobAction::Stop => {
                self.done
                    && self.requeued == 0
                    && matches!(self.receipt.state.as_str(), "cancelled" | "paused")
            }
            JobAction::Delete => self.done && self.requeued == 0 && self.receipt.state == "deleted",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_permissions_and_ipc_names_round_trip() {
        let actions = [
            JobAction::Cancel,
            JobAction::Stop,
            JobAction::Resume,
            JobAction::Retry,
            JobAction::Delete,
        ];
        for action in actions {
            assert_eq!(JobAction::from_route(action.route()), Some(action));
            assert_eq!(
                action.ipc_operation_name(),
                format!("job_{}", action.as_str())
            );
            assert!(matches!(
                action.permission(),
                Permission::CancelJob
                    | Permission::StopJob
                    | Permission::ResumeJob
                    | Permission::RetryJob
                    | Permission::DeleteJob
            ));
        }
        assert_eq!(JobAction::from_route("/api/v1/jobs"), None);
    }

    #[test]
    fn responses_match_expected_contract_for_each_action() {
        let cases = [
            (JobAction::Cancel, "cancelled", 1, true, 0),
            (JobAction::Stop, "paused", 1, true, 0),
            (JobAction::Stop, "cancelled", 2, true, 0),
            (JobAction::Resume, "queued", 1, false, 1),
            (JobAction::Retry, "queued", 1, false, 1),
            (JobAction::Delete, "deleted", 3, true, 0),
        ];
        for (action, state, affected, expected_done, expected_requeued) in cases {
            let receipt = JobActionReceipt::new(
                "job-action-1".into(),
                "job-1".into(),
                action,
                state.into(),
                affected,
            );
            let response = JobActionResponse::from_receipt(receipt);
            assert_eq!(response.done, expected_done);
            assert_eq!(response.requeued, expected_requeued);
            assert!(response.matches_expected("job-1", action));
            assert!(!response.matches_expected("job-2", action));
        }
    }
}
