//! Serializable requests shared by the Jobs service and its private clients.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One idempotent operation. Timestamps are Unix milliseconds.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Request {
    pub operation_key: String,
    pub now_ms: i64,
    pub command: Command,
}

impl Request {
    /// Constructs an operation with a stable retry key.
    pub fn new(operation_key: impl Into<String>, now_ms: i64, command: Command) -> Self {
        Self {
            operation_key: operation_key.into(),
            now_ms,
            command,
        }
    }
}

/// New operational job; metadata holds dashboard-specific labels and references.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewJob {
    pub id: String,
    pub parent_id: Option<String>,
    pub operation: String,
    #[serde(default)]
    pub metadata: Value,
    /// Tenant owner isolating reads, claims, retries, and cancellations.
    #[serde(default)]
    pub owner: String,
    /// Logical request identifier unique per owner when present.
    #[serde(default)]
    pub request_id: Option<String>,
}

/// One task in a submitted job. Dependencies must belong to the same job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewTask {
    pub id: String,
    pub operation: String,
    pub pool: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub next_eligible_at: i64,
    #[serde(default = "default_attempt_cap")]
    pub attempt_cap: i64,
}

fn default_attempt_cap() -> i64 {
    3
}

impl Default for NewTask {
    fn default() -> Self {
        Self {
            id: String::new(),
            operation: String::new(),
            pool: String::new(),
            input: Value::Null,
            dependencies: Vec::new(),
            priority: 0,
            next_eligible_at: 0,
            attempt_cap: default_attempt_cap(),
        }
    }
}

/// Lease identity. Expiry is checked against persisted state, never this token.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub task_id: String,
    pub owner: String,
    pub epoch: i64,
}

fn default_generation() -> i64 {
    1
}

/// Stable keyset pagination cursor ordered by `(created_at DESC, id ASC)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobCursor {
    pub created_at: i64,
    pub id: String,
}

/// One keyset-paginated slice of jobs and its optional continuation cursor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct JobPage {
    pub jobs: Vec<Job>,
    pub next_cursor: Option<JobCursor>,
}

/// Persisted backend authority generation and single-writer fence state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AuthorityState {
    pub generation: i64,
    pub writer_id: String,
    pub submissions_enabled: bool,
    pub updated_at: i64,
}

/// One job's persisted operational state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Job {
    pub id: String,
    pub parent_id: Option<String>,
    pub operation: String,
    pub metadata: Value,
    pub state: String,
    pub cancel_requested: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
    pub progress_done: Option<i64>,
    pub progress_total: Option<i64>,
    pub error: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default = "default_generation")]
    pub generation: i64,
    #[serde(default)]
    pub request_id: Option<String>,
}

/// One persisted task and its current lease.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Task {
    pub id: String,
    pub job_id: String,
    pub operation: String,
    pub pool: String,
    pub input: Value,
    pub output: Option<Value>,
    pub state: String,
    pub priority: i64,
    pub next_eligible_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub owner: Option<String>,
    pub epoch: i64,
    pub lease_until: Option<i64>,
    pub attempts_used: i64,
    pub attempt_cap: i64,
    pub error: String,
}

impl Task {
    /// Returns a lease token only for a currently claimed task.
    pub fn lease(&self) -> Option<Lease> {
        (self.state == "running").then(|| Lease {
            task_id: self.id.clone(),
            owner: self.owner.clone().unwrap_or_default(),
            epoch: self.epoch,
        })
    }
}

/// Persisted history of one lease attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Attempt {
    pub task_id: String,
    pub epoch: i64,
    pub owner: String,
    pub state: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub error: String,
}

/// Ordered operational event or log record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Event {
    pub seq: i64,
    pub job_id: Option<String>,
    pub task_id: Option<String>,
    pub kind: String,
    pub body: Value,
    pub created_at: i64,
}

/// Pending delivery/publication intent committed together with job state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OutboxEntry {
    pub seq: i64,
    pub job_id: String,
    pub task_id: String,
    pub kind: String,
    pub body: Value,
    pub created_at: i64,
}

/// Private service operations. No raw SQL is accepted over the service boundary.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Command {
    Submit {
        job: NewJob,
        tasks: Vec<NewTask>,
    },
    Claim {
        pool: String,
        owner: String,
        lease_ms: i64,
        task_id: Option<String>,
    },
    Renew {
        lease: Lease,
        lease_ms: i64,
    },
    Complete {
        lease: Lease,
        output: Value,
    },
    Fail {
        lease: Lease,
        error: String,
        retry_at: Option<i64>,
    },
    Cancel {
        job_id: String,
    },
    Retry {
        job_id: String,
    },
    Reap,
    Progress {
        job_id: String,
        state: String,
        done: Option<i64>,
        total: Option<i64>,
        error: String,
    },
    AppendEvent {
        job_id: Option<String>,
        task_id: Option<String>,
        kind: String,
        body: Value,
    },
    Get {
        job_id: String,
    },
    List {
        state: Option<String>,
        limit: usize,
    },
    Tasks {
        job_id: String,
    },
    Attempts {
        job_id: String,
    },
    Events {
        job_id: Option<String>,
        after: i64,
        limit: usize,
    },
    Outbox {
        kind: Option<String>,
        limit: usize,
    },
    Acknowledge {
        seq: i64,
    },
    Prune {
        before: i64,
    },
    /// Claims one queued task owned by `tenant_owner` in `pool`.
    ClaimForOwner {
        tenant_owner: String,
        pool: String,
        worker: String,
        lease_ms: i64,
        task_id: Option<String>,
    },
    /// Cancels a job and its descendants only when owned by `owner`.
    CancelForOwner {
        owner: String,
        job_id: String,
    },
    /// Retries failed tasks on a job only when owned by `owner`.
    RetryForOwner {
        owner: String,
        job_id: String,
    },
    /// Reads one job only when owned by `owner`.
    GetForOwner {
        owner: String,
        job_id: String,
    },
    /// Looks up one job by its idempotent `(owner, request_id)` identity.
    GetByRequest {
        owner: String,
        request_id: String,
    },
    /// Stable keyset-paginated job listing, optionally filtered by tenant `owner` and `state`.
    ListPage {
        #[serde(default)]
        owner: Option<String>,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        cursor: Option<JobCursor>,
        limit: usize,
    },
    /// Lists tasks of a job only when owned by `owner`.
    TasksForOwner {
        owner: String,
        job_id: String,
    },
    /// Lists attempts of a job only when owned by `owner`.
    AttemptsForOwner {
        owner: String,
        job_id: String,
    },
    /// Lists events belonging to `owner`'s jobs.
    EventsForOwner {
        owner: String,
        job_id: Option<String>,
        after: i64,
        limit: usize,
    },
    /// Lists pending outbox entries belonging to `owner`'s jobs.
    OutboxForOwner {
        owner: String,
        kind: Option<String>,
        limit: usize,
    },
    /// Reads the persisted backend authority generation and writer fence state.
    Authority,
    /// Enables or disables new job submissions for cutover/rollback under the active writer.
    SetSubmissionsEnabled {
        expected_generation: i64,
        writer_id: String,
        enabled: bool,
    },
    /// Advances the persisted authority generation and fences all active worker leases.
    FenceGeneration {
        expected_generation: i64,
        next_generation: i64,
        writer_id: String,
        submissions_enabled: bool,
    },
    /// Rolls back the persisted authority generation under a single writer after disabling
    /// submissions and reconciling pending publications.
    RollbackGeneration {
        expected_generation: i64,
        target_generation: i64,
        writer_id: String,
    },
}

impl Command {
    pub(crate) fn is_read(&self) -> bool {
        matches!(
            self,
            Self::Get { .. }
                | Self::List { .. }
                | Self::Tasks { .. }
                | Self::Attempts { .. }
                | Self::Events { .. }
                | Self::Outbox { .. }
                | Self::GetForOwner { .. }
                | Self::GetByRequest { .. }
                | Self::ListPage { .. }
                | Self::TasksForOwner { .. }
                | Self::AttemptsForOwner { .. }
                | Self::EventsForOwner { .. }
                | Self::OutboxForOwner { .. }
                | Self::Authority
        )
    }
}

/// Result of a private Jobs operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Response {
    Job(Option<Job>),
    Jobs(Vec<Job>),
    JobPage(JobPage),
    Task(Option<Task>),
    Tasks(Vec<Task>),
    Attempts(Vec<Attempt>),
    Events(Vec<Event>),
    Outbox(Vec<OutboxEntry>),
    Authority(AuthorityState),
    Changed(bool),
    Count(usize),
    Event(i64),
}
