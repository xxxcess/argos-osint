//! Narrow requester actions with current proof, ownership and mutation in one TX.
//!
//! API adapters independently require the specific action and activity access.
//! Membership alone never grants control. Audit receipts do not replace or
//! rewrite immutable creator/request provenance.

use std::time::Duration as Timeout;

use chrono::Duration;
use chrono::Utc;
use fleetworks_contracts::context::RegisteredContext;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use surrealdb::types::SurrealValue;

use super::connect_registry;
use super::event_log;
use super::job_context::InteractiveAdmission;
use super::job_dispatch;
use super::job_dispatch::SeedCancelSource;
use super::jobs;
use super::repo::Repository;
use super::setup_jobs;
use super::tx::run_tx;
use super::tx::RetryPolicy;
use super::tx::Tx;
use super::tx::TxError;

/// Additive receipt storage; no original job origin is changed by an action.
pub const SCHEMA: &str = "
DEFINE TABLE IF NOT EXISTS job_action SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS action_key ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS job_id ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS action ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS scope_id ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS deployment_id ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS registration_id ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS workstation_id ON job_action TYPE string;
DEFINE FIELD OVERWRITE workspace_id ON job_action TYPE option<string>;
DEFINE FIELD IF NOT EXISTS request_id ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS source ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS context_revision ON job_action TYPE int;
DEFINE FIELD IF NOT EXISTS configuration_epoch ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS access_epoch ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS performed_at ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS receipt_json ON job_action TYPE string;
DEFINE FIELD IF NOT EXISTS delete_plan_json ON job_action TYPE option<string>;
DEFINE FIELD IF NOT EXISTS delete_intent_key ON job_action TYPE option<string>;
DEFINE INDEX IF NOT EXISTS job_action_identity ON job_action FIELDS action_key UNIQUE;
DEFINE INDEX IF NOT EXISTS job_action_target ON job_action FIELDS job_id, action;
";

const MAX_TREE_JOBS: usize = 200;
const MAX_TREE_TASKS: usize = 1024;
const DELETABLE_TREE_STATES: &[&str] = &[
    "completed",
    "succeeded",
    "failed",
    "partial",
    "cancelled",
    "superseded",
];
const TERMINAL_TASK_STATES: &[&str] = &[
    "completed",
    "failed",
    "cancelled",
    "superseded",
    "stopped",
    "skipped",
];

/// Each action has a separate externally granted permission.
pub use fleetworks_contracts::job_actions::JobAction as Action;
/// Durable action acknowledgement, separate from an operation's final outcome.
pub use fleetworks_contracts::job_actions::JobActionReceipt as ActionReceipt;

/// Server-side domain availability; API permission checks further narrow it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct ActionAvailability {
    pub job_id: String,
    pub can_cancel: bool,
    pub can_stop: bool,
    pub stop_pauses: bool,
    pub can_resume: bool,
    pub can_retry: bool,
    pub can_delete: bool,
    pub reason_code: String,
}

/// The durable exact-ID list for the private log owner. Finalization compares
/// the supplied plan with the saved intent under the same root and caller guard.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct DeletePlan {
    pub job_id: String,
    pub action_id: String,
    pub job_ids: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeletePreparation {
    Pending(DeletePlan),
    Complete(ActionReceipt),
}

#[derive(SurrealValue)]
struct Head {
    job_id: String,
    kind: String,
    operation: String,
    state: String,
    is_root: bool,
    cancel_requested: bool,
    stopped: bool,
    owned: bool,
    children: bool,
    seed_children_safe: bool,
    checkpoint_seed: bool,
    queued_to_resume: bool,
    task_count: i64,
    task_id: String,
    task_state: String,
    task_pool: String,
    task_operation: String,
    attempts: i64,
    retry_enabled: bool,
    delete_pending: bool,
    pending_registration_id: Option<String>,
    tree_allowed: bool,
    tree_jobs_terminal: bool,
    tree_tasks_terminal: bool,
    active_index_children_only: bool,
}

impl Head {
    fn checkpoint_cancel_source(&self) -> Option<SeedCancelSource> {
        if !(self.checkpoint_seed && self.seed_children_safe && self.tree_allowed) {
            return None;
        }
        match (self.state.as_str(), self.task_state.as_str()) {
            ("paused", "paused") => Some(SeedCancelSource::Paused),
            ("queued", "queued") if self.queued_to_resume => Some(SeedCancelSource::ResumedQueued),
            _ => None,
        }
    }
}

#[derive(SurrealValue)]
struct SavedAction {
    action_key: String,
    job_id: String,
    action: String,
    scope_id: String,
    deployment_id: String,
    registration_id: String,
    workstation_id: String,
    receipt_json: String,
    delete_plan_json: Option<String>,
    delete_intent_key: Option<String>,
}

#[derive(SurrealValue)]
struct TreeJob {
    job_id: String,
    state: String,
    pending: bool,
    owned: bool,
}

#[derive(SurrealValue)]
struct TreeTask {
    job_id: String,
    state: String,
}

fn abort(code: &str) -> TxError {
    TxError::Abort(format!("job_action:{code}"))
}

fn valid(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
}

fn valid_tree_id(job_id: &str) -> bool {
    !job_id.is_empty() && job_id.len() <= 512 && !job_id.chars().any(char::is_control)
}

fn hash(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

// On descendants, immutable origin substitutes for a direct request by this
// workstation. A separate request from another actor still makes it shared.
const EXCLUSIVE_ORIGIN: &str = "(type::record('job_origin',record::id(id)).scope_id=$scope
       AND type::record('job_origin',record::id(id)).deployment_id=$deployment
       AND type::record('job_origin',record::id(id)).workstation_id=$node
       AND type::record('job_origin',record::id(id)).root_id=record::id(root)
       AND array::len((SELECT VALUE id FROM job_request WHERE job_id=record::id($parent.id)
         AND (scope_id!=$scope OR deployment_id!=$deployment OR workstation_id!=$node) LIMIT 1))=0) ?? false";

const SAVED_FIELDS: &str = "action_key, job_id, action, scope_id, deployment_id,
    registration_id, workstation_id, receipt_json, delete_plan_json, delete_intent_key";

const QUEUED_RESUME: &str =
    "state='queued' AND (resume_queued ?? false)=true AND checkpoint_activity_at!=NONE";

const ACTIVE_ACTOR_INDEX_CHILD: &str = "parent=root AND kind='maintenance'
    AND operation='index_actor_catalog'
    AND state IN ['queued','running','waiting','retry_scheduled','reconciling']
    AND (type::record('actor_search_cause',record::id(id)).parent_job ?? '')=record::id(root)
    AND (type::record('actor_search_cause',record::id(id)).closed ?? false)
    AND !(type::record('actor_search_cause',record::id(id)).done ?? true)";

fn head_query() -> String {
    let eligible = super::jobs_view::ELIGIBLE;
    let profile_operation = super::analysis::PROFILE_OPERATION;
    let analysis_pool = super::analysis::POOL;
    format!(
        "SELECT record::id(id) AS job_id,kind,operation,state,(parent=NONE) AS is_root,cancel_requested,stopped,
     (({EXCLUSIVE_ORIGIN})
       AND array::len((SELECT VALUE id FROM job_request WHERE job_id=record::id($parent.id)
         AND scope_id=$scope AND deployment_id=$deployment AND workstation_id=$node LIMIT 1))>0) AS owned,
     (array::len((SELECT VALUE id FROM job WHERE parent=$parent.id LIMIT 1))>0
       OR array::len((SELECT VALUE id FROM job_ancestor WHERE ancestor=$parent.id LIMIT 1))>0) AS children,
     IF operation='actor_seed' AND (state IN ['running','paused','failed'] OR ({QUEUED_RESUME})) {{
       array::len((SELECT VALUE id FROM job WHERE parent=$parent.id
         AND (kind!='maintenance' OR operation!='index_actor_catalog'
           OR (type::record('actor_search_cause',record::id(id)).parent_job ?? '')!=record::id(parent))
         LIMIT 1))=0
       AND array::len((SELECT VALUE id FROM job_ancestor WHERE ancestor=$parent.id
         AND (job.parent ?? job)!=ancestor LIMIT 1))=0
     }} ELSE {{ false }} AS seed_children_safe,
     IF operation='actor_seed' AND kind='maintenance'
         AND (state IN ['running','paused'] OR ({QUEUED_RESUME})) {{
         (type::record('setup_operation',record::id(id)).operation ?? '')=operation
         AND (type::record('setup_operation',record::id(id)).payload_hash ?? '')!=''
         AND type::record('setup_operation',record::id(id)).payload_hash=
           (SELECT VALUE input_hash FROM task WHERE job=$parent.id AND lease_epoch>0 LIMIT 1)[0]
         AND (setup_resource:actor_catalog.job_id ?? '')=record::id(id)
         AND setup_resource:actor_catalog.payload_hash=
           type::record('setup_operation',record::id(id)).payload_hash
         AND setup_resource:actor_catalog.scope_id=$scope
     }} ELSE {{ false }} AS checkpoint_seed,
     IF operation='actor_seed' AND ({QUEUED_RESUME}) {{
        array::len((SELECT VALUE id FROM task WHERE job=$parent.id AND state='queued'
           AND attempts>0 AND lease_until=NONE AND lease_owner='' AND process_owner='' LIMIT 1))>0
     }} ELSE {{false}} AS queued_to_resume,
     array::len((SELECT VALUE id FROM task WHERE job=$parent.id LIMIT 2)) AS task_count,
     (SELECT VALUE record::id(id) FROM task WHERE job=$parent.id LIMIT 1)[0] ?? '' AS task_id,
     (SELECT VALUE state FROM task WHERE job=$parent.id LIMIT 1)[0] ?? '' AS task_state,
     (SELECT VALUE pool FROM task WHERE job=$parent.id LIMIT 1)[0] ?? '' AS task_pool,
     (SELECT VALUE operation FROM task WHERE job=$parent.id LIMIT 1)[0] ?? '' AS task_operation,
     (SELECT VALUE attempts FROM task WHERE job=$parent.id LIMIT 1)[0] ?? -1 AS attempts,
     (SELECT VALUE enabled FROM job_dispatch_pool WHERE id=type::record('job_dispatch_pool',
       IF $parent.operation='manual_tool' {{'manual_tools'}}
       ELSE IF $parent.operation='{profile_operation}' {{'{analysis_pool}'}}
       ELSE {{$parent.operation}}) LIMIT 1)[0] ?? false AS retry_enabled,
     (type::record('job_retirement',record::id(id)).reason ?? '')=$pending AS delete_pending,
     (SELECT VALUE registration_id FROM job_action WHERE job_id=record::id($parent.id)
       AND action='delete' AND delete_plan_json!=NONE LIMIT 1)[0] AS pending_registration_id,
     IF parent=NONE AND (state IN ['running','paused','completed','failed','cancelled']
         OR (operation='actor_seed' AND ({QUEUED_RESUME}))) {{
       array::len((SELECT VALUE id FROM job WHERE root=$parent.id LIMIT $tree_jobs))<$tree_jobs
       AND array::len((SELECT VALUE id FROM task WHERE root=$parent.id LIMIT $tree_tasks))<$tree_tasks
       AND array::len((SELECT VALUE id FROM job WHERE root=$parent.id
         AND (kind='service' OR !({EXCLUSIVE_ORIGIN})) LIMIT 1))=0
     }} ELSE {{false}} AS tree_allowed,
     IF parent=NONE AND state IN ['completed','failed','cancelled'] {{
       array::len((SELECT VALUE id FROM job WHERE root=$parent.id
         AND state NOT IN $terminal_jobs LIMIT 1))=0
     }} ELSE {{false}} AS tree_jobs_terminal,
     IF parent=NONE AND state IN ['completed','failed','cancelled'] {{
       array::len((SELECT VALUE id FROM task WHERE root=$parent.id
         AND (state NOT IN $terminal_tasks OR !record::exists(job) OR job.root!=$parent.id)
         LIMIT 1))=0
     }} ELSE {{false}} AS tree_tasks_terminal,
     IF parent=NONE AND operation='actor_seed' AND kind='maintenance' AND state='cancelled' {{
       array::len((SELECT VALUE id FROM job WHERE root=$parent.id
         AND (record::exists(type::record('job_retirement',record::id(id)))
           OR (state NOT IN $terminal_jobs AND !({ACTIVE_ACTOR_INDEX_CHILD}))) LIMIT 1))=0
     }} ELSE {{false}} AS active_index_children_only
     FROM job WHERE id IN $jobs AND kind!='service' AND {eligible} LIMIT 200"
    )
}

fn pool_for_operation(operation: &str) -> Option<&'static str> {
    match operation {
        job_dispatch::ATLAS_POOL => Some(job_dispatch::ATLAS_POOL),
        "actor_seed" => Some("actor_seed"),
        "classifier_train" => Some("classifier_train"),
        "actor_reindex" => Some("actor_reindex"),
        "manual_tool" => Some("manual_tools"),
        super::analysis::POOL | super::analysis::PROFILE_OPERATION => Some(super::analysis::POOL),
        _ => None,
    }
}

fn available(head: &Head, registration_id: &str) -> ActionAvailability {
    let exact = head.owned && head.is_root && head.kind != "service";
    let safe = exact
        && head.task_count == 1
        && !head.cancel_requested
        && !head.stopped
        && !head.delete_pending;
    let exact_task = safe
        && pool_for_operation(&head.operation) == Some(head.task_pool.as_str())
        && head.task_operation == head.operation;
    let checkpoint_cancel = if exact_task {
        head.checkpoint_cancel_source()
    } else {
        None
    };
    let queued_cancel = exact_task
        && !head.children
        && head.state == "queued"
        && head.task_state == "queued"
        && (head.attempts == 0
            || matches!(
                head.operation.as_str(),
                super::analysis::POOL | super::analysis::PROFILE_OPERATION
            ));
    let can_cancel = queued_cancel || checkpoint_cancel.is_some();
    let can_resume =
        matches!(checkpoint_cancel, Some(SeedCancelSource::Paused)) && head.retry_enabled;
    // Each seed attempt can leave a tracked index projection for its committed
    // batches. Retrying the source task preserves those child jobs.
    let can_retry = exact_task
        && (!head.children || head.seed_children_safe)
        && head.retry_enabled
        && head.state == "failed"
        && head.task_state == "failed";
    let can_stop = exact_task
        && head.tree_allowed
        && head.state == "running"
        && head.task_state == "running"
        && (head.operation != setup_jobs::SEED_POOL
            || (head.checkpoint_seed && head.seed_children_safe));
    let stop_pauses = can_stop && head.checkpoint_seed;
    let can_delete = exact
        && head.tree_allowed
        && head.tree_jobs_terminal
        && head.tree_tasks_terminal
        && matches!(head.state.as_str(), "completed" | "failed" | "cancelled")
        && (!head.delete_pending
            || head.pending_registration_id.as_deref() == Some(registration_id));
    ActionAvailability {
        job_id: head.job_id.clone(),
        can_cancel,
        can_stop,
        stop_pauses,
        can_resume,
        can_retry,
        can_delete,
        reason_code: if !head.owned {
            "shared_or_unowned_work"
        } else if can_cancel || can_stop || can_resume || can_retry || can_delete {
            "supported"
        } else if exact
            && head.tree_allowed
            && head.tree_tasks_terminal
            && !head.tree_jobs_terminal
            && head.active_index_children_only
        {
            "actor_index_settling"
        } else {
            "operation_or_state_not_supported"
        }
        .into(),
    }
}

/// Bounded batch availability after the caller has authorized list membership.
/// No per-row API/storage round trip or unbounded requester ID materialization.
pub async fn availability(
    repo: &Repository,
    authority_scope: &str,
    context: &RegisteredContext,
    ids: &[String],
) -> Result<Vec<ActionAvailability>, TxError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() > 200 || ids.iter().any(|id| !valid(id, 512)) {
        return Err(abort("invalid"));
    }
    let mut response = repo
        .db()
        .query(head_query())
        .bind((
            "jobs",
            ids.iter()
                .map(|id| jobs::rid("job", id))
                .collect::<Vec<_>>(),
        ))
        .bind(("scope", authority_scope.to_owned()))
        .bind(("deployment", context.deployment_id.clone()))
        .bind(("node", context.workstation_id.clone()))
        .bind(("pending", jobs::DELETE_PENDING))
        .bind(("tree_jobs", (MAX_TREE_JOBS + 1) as i64))
        .bind(("tree_tasks", (MAX_TREE_TASKS + 1) as i64))
        .bind(("terminal_jobs", DELETABLE_TREE_STATES.to_vec()))
        .bind(("terminal_tasks", TERMINAL_TASK_STATES.to_vec()))
        .bind((
            "cutoff",
            jobs::ts(Utc::now() - Duration::hours(jobs::EXECUTION_WINDOW_HOURS)),
        ))
        .await?
        .check()?;
    let rows: Vec<Head> = response.take(0)?;
    let mut items: Vec<ActionAvailability> = rows
        .iter()
        .map(|head| available(head, &context.registration_id))
        .collect();
    let retry_candidates: Vec<(&str, &str)> = rows
        .iter()
        .zip(items.iter())
        .filter(|(head, item)| item.can_retry && setup_jobs::is_setup_operation(&head.operation))
        .map(|(head, _)| (head.job_id.as_str(), head.operation.as_str()))
        .collect();
    let retry_ready = setup_jobs::batch_retry_ready_db(repo.db(), &retry_candidates).await?;

    let seed_candidates: Vec<job_dispatch::SeedAvailabilityCheck<'_>> = rows
        .iter()
        .zip(items.iter())
        .filter(|(_, item)| item.stop_pauses || item.can_resume)
        .map(|(head, item)| job_dispatch::SeedAvailabilityCheck {
            job_id: head.job_id.as_str(),
            task_id: head.task_id.as_str(),
            check_pause: item.stop_pauses,
            check_resume: item.can_resume,
        })
        .collect();
    let seed_ready = job_dispatch::refine_seed_availability_db(repo.db(), &seed_candidates).await?;

    for (head, item) in rows.iter().zip(items.iter_mut()) {
        if item.can_retry
            && setup_jobs::is_setup_operation(&head.operation)
            && !retry_ready.contains(&head.job_id)
        {
            item.can_retry = false;
        }
        if item.stop_pauses && !seed_ready.pause_ready.contains(&head.job_id) {
            item.can_stop = false;
            item.stop_pauses = false;
        }
        if item.can_resume && !seed_ready.resume_ready.contains(&head.job_id) {
            item.can_resume = false;
        }
        if item.reason_code == "supported"
            && !(item.can_cancel
                || item.can_stop
                || item.can_resume
                || item.can_retry
                || item.can_delete)
        {
            item.reason_code = "operation_or_state_not_supported".into();
        }
    }
    Ok(items)
}

async fn proof_in(tx: &Tx, admission: &InteractiveAdmission) -> Result<(), TxError> {
    let expected = admission.context();
    let current = match admission.web_proof() {
        Some((token, revision)) => {
            connect_registry::validate_session_for_admission_in(
                tx,
                admission.authority(),
                token,
                revision,
            )
            .await?
            .context
        }
        None => {
            connect_registry::validate_registration_in(
                tx,
                admission.authority(),
                &expected.registration_id,
                expected.registration_revision,
            )
            .await?
        }
    };
    if !current.same_request_context(expected) {
        return Err(abort("context_changed"));
    }
    Ok(())
}

fn action_key(
    admission: &InteractiveAdmission,
    action: Action,
    job_id: &str,
) -> Result<String, TxError> {
    let request_id = &admission.origin().request_id;
    if !valid(job_id, 512) || !valid(request_id, 128) {
        return Err(abort("invalid"));
    }
    let context = admission.context();
    Ok(hash(&[
        admission.authority().scope_id(),
        &context.deployment_id,
        &context.registration_id,
        action.as_str(),
        request_id,
    ]))
}

async fn head_in(tx: &Tx, admission: &InteractiveAdmission, job_id: &str) -> Result<Head, TxError> {
    let context = admission.context();
    let mut response = jobs::run(
        tx,
        tx.query(head_query())
            .bind(("jobs", vec![jobs::rid("job", job_id)]))
            .bind(("scope", admission.authority().scope_id().to_owned()))
            .bind(("deployment", context.deployment_id.clone()))
            .bind(("node", context.workstation_id.clone()))
            .bind(("pending", jobs::DELETE_PENDING))
            .bind(("tree_jobs", (MAX_TREE_JOBS + 1) as i64))
            .bind(("tree_tasks", (MAX_TREE_TASKS + 1) as i64))
            .bind(("terminal_jobs", DELETABLE_TREE_STATES.to_vec()))
            .bind(("terminal_tasks", TERMINAL_TASK_STATES.to_vec()))
            .bind((
                "cutoff",
                jobs::ts(Utc::now() - Duration::hours(jobs::EXECUTION_WINDOW_HOURS)),
            )),
    )
    .await?;
    let rows: Vec<Head> = jobs::take(&mut response, 0)?;
    let head = rows
        .into_iter()
        .next()
        .ok_or_else(|| abort("unavailable"))?;
    if !head.owned {
        return Err(abort("forbidden"));
    }
    Ok(head)
}

async fn saved_in(tx: &Tx, key: &str) -> Result<Option<SavedAction>, TxError> {
    let mut response = jobs::run(
        tx,
        tx.query(format!("SELECT {SAVED_FIELDS} FROM ONLY $record"))
            .bind(("record", jobs::rid("job_action", key))),
    )
    .await?;
    jobs::take(&mut response, 0)
}

fn check_binding(
    saved: &SavedAction,
    admission: &InteractiveAdmission,
    action: Action,
    job_id: &str,
) -> Result<(), TxError> {
    let context = admission.context();
    if saved.job_id != job_id || saved.action != action.as_str() {
        return Err(abort("request_conflict"));
    }
    if saved.scope_id != admission.authority().scope_id()
        || saved.deployment_id != context.deployment_id
        || saved.registration_id != context.registration_id
        || saved.workstation_id != context.workstation_id
    {
        return Err(abort("forbidden"));
    }
    Ok(())
}

fn read_receipt(saved: &SavedAction) -> Result<ActionReceipt, TxError> {
    let receipt: ActionReceipt =
        serde_json::from_str(&saved.receipt_json).map_err(|_| abort("receipt_unavailable"))?;
    if receipt.job_id != saved.job_id || receipt.action.as_str() != saved.action {
        return Err(abort("receipt_unavailable"));
    }
    Ok(receipt)
}

fn create_receipt(
    key: &str,
    job_id: &str,
    action: Action,
    state: &str,
    affected_tasks: u64,
) -> ActionReceipt {
    ActionReceipt::new(
        format!("job-action-{key}"),
        job_id.to_owned(),
        action,
        state.to_owned(),
        affected_tasks,
    )
}

async fn record_in(
    tx: &Tx,
    admission: &InteractiveAdmission,
    key: &str,
    receipt: &ActionReceipt,
    plan: Option<&DeletePlan>,
    intent_key: Option<&str>,
    at: &str,
) -> Result<(), TxError> {
    use fleetworks_contracts::context::OriginSource;

    let context = admission.context();
    let origin = admission.origin();
    let source = match origin.source {
        OriginSource::Native => "native",
        OriginSource::IntelWeb => "intel_web",
        _ => return Err(abort("invalid")),
    };
    jobs::run(
        tx,
        tx.query(
            "CREATE $record SET action_key=$key,job_id=$job,action=$action,
             scope_id=$scope,deployment_id=$deployment,registration_id=$registration,
             workstation_id=$node,request_id=$request,source=$source,context_revision=$revision,
             configuration_epoch=$configuration,access_epoch=$principal_epoch,performed_at=$at,
             receipt_json=$receipt,delete_plan_json=$plan,delete_intent_key=$intent RETURN NONE",
        )
        .bind(("record", jobs::rid("job_action", key)))
        .bind(("key", key.to_owned()))
        .bind(("job", receipt.job_id.clone()))
        .bind(("action", receipt.action.as_str()))
        .bind(("scope", admission.authority().scope_id().to_owned()))
        .bind(("deployment", context.deployment_id.clone()))
        .bind(("registration", context.registration_id.clone()))
        .bind(("node", context.workstation_id.clone()))
        .bind(("request", origin.request_id.clone()))
        .bind(("source", source))
        .bind(("revision", context.context_revision as i64))
        .bind(("configuration", context.configuration_epoch.clone()))
        .bind(("principal_epoch", context.access_epoch.clone()))
        .bind(("at", at.to_owned()))
        .bind((
            "receipt",
            serde_json::to_string(receipt).map_err(|_| abort("invalid"))?,
        ))
        .bind((
            "plan",
            plan.map(serde_json::to_string)
                .transpose()
                .map_err(|_| abort("invalid"))?,
        ))
        .bind(("intent", intent_key.map(str::to_owned))),
    )
    .await?;
    Ok(())
}

struct ActionTree {
    job_ids: Vec<String>,
    active_job_ids: Vec<String>,
    affected_tasks: u64,
}

async fn tree_in(
    tx: &Tx,
    admission: &InteractiveAdmission,
    root_id: &str,
    action: Action,
    pending: bool,
) -> Result<ActionTree, TxError> {
    let root = jobs::rid("job", root_id);
    let mut response = jobs::run(
        tx,
        tx.query(format!(
            "SELECT record::id(id) AS job_id,state,
               (type::record('job_retirement',record::id(id)).reason ?? '')=$pending AS pending,
               (kind!='service' AND ({EXCLUSIVE_ORIGIN})
                 AND (record::exists(type::record('job_retirement',record::id(id)))=$expect_pending)
               ) AS owned
             FROM job WHERE root=$root LIMIT $job_limit;
             SELECT record::id(job) AS job_id,state FROM task WHERE root=$root LIMIT $task_limit;",
        ))
        .bind(("root", root))
        .bind(("scope", admission.authority().scope_id().to_owned()))
        .bind(("deployment", admission.context().deployment_id.clone()))
        .bind(("node", admission.context().workstation_id.clone()))
        .bind(("pending", jobs::DELETE_PENDING))
        .bind(("expect_pending", pending))
        .bind(("job_limit", (MAX_TREE_JOBS + 1) as i64))
        .bind(("task_limit", (MAX_TREE_TASKS + 1) as i64)),
    )
    .await?;
    let mut jobs: Vec<TreeJob> = jobs::take(&mut response, 0)?;
    let tasks: Vec<TreeTask> = jobs::take(&mut response, 1)?;
    if jobs.len() > MAX_TREE_JOBS || tasks.len() > MAX_TREE_TASKS {
        return Err(abort("unsupported"));
    }
    if !jobs.iter().any(|job| job.job_id == root_id) {
        return Err(abort("unavailable"));
    }
    if jobs.iter().any(|job| !job.owned || job.pending != pending) {
        return Err(abort("forbidden"));
    }
    if jobs.iter().any(|job| !valid_tree_id(&job.job_id)) {
        return Err(abort("unsupported"));
    }
    jobs.sort_unstable_by(|left, right| left.job_id.cmp(&right.job_id));
    let job_ids = jobs
        .iter()
        .map(|job| job.job_id.clone())
        .collect::<Vec<_>>();
    let terminal_jobs = if action == Action::Delete {
        DELETABLE_TREE_STATES
    } else {
        jobs::TERMINAL
    };
    let active_job_ids = jobs
        .iter()
        .filter(|job| !terminal_jobs.contains(&job.state.as_str()))
        .map(|job| job.job_id.clone())
        .collect::<Vec<_>>();
    let mut affected_tasks = 0;
    for task in tasks {
        if job_ids.binary_search(&task.job_id).is_err() {
            return Err(abort("unsupported"));
        }
        let terminal = TERMINAL_TASK_STATES.contains(&task.state.as_str());
        match action {
            Action::Delete if !terminal => return Err(abort("unsupported")),
            Action::Stop
                if !terminal
                    && (!matches!(task.state.as_str(), "queued" | "running")
                        || active_job_ids.binary_search(&task.job_id).is_err()) =>
            {
                return Err(abort("unsupported"));
            }
            _ => {}
        }
        if action == Action::Delete || !terminal {
            affected_tasks += 1;
        }
    }
    if action == Action::Delete && !active_job_ids.is_empty() {
        return Err(abort("unsupported"));
    }
    Ok(ActionTree {
        job_ids,
        active_job_ids,
        affected_tasks,
    })
}

/// Perform one supported action under the current native/web proof and job guard.
/// The trusted adapter must require the action's explicit permission separately
/// from ReadWorkstationActivity before calling this function.
pub async fn perform(
    repo: &Repository,
    admission: &InteractiveAdmission,
    action: Action,
    job_id: &str,
) -> Result<ActionReceipt, TxError> {
    if action == Action::Delete {
        return Err(abort("unsupported"));
    }
    let key = action_key(admission, action, job_id)?;
    let committed = run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let key = &key;
        async move {
            proof_in(&tx, admission).await?;
            jobs::bump(&tx, "job_guard", job_id).await?;
            let head = head_in(&tx, admission, job_id).await?;
            if let Some(saved) = saved_in(&tx, key).await? {
                check_binding(&saved, admission, action, job_id)?;
                return read_receipt(&saved);
            }
            let availability = available(&head, &admission.context().registration_id);
            let now = Utc::now();
            let at = jobs::ts(now);
            let (state, message, affected_tasks) = match action {
                Action::Cancel if availability.can_cancel => {
                    let message = if let Some(source) = head.checkpoint_cancel_source() {
                        let message = match source {
                            SeedCancelSource::Paused => "Cancelled while paused",
                            SeedCancelSource::ResumedQueued => "Cancelled before resuming",
                        };
                        if !job_dispatch::cancel_checkpointed_actor_seed_in(
                            &tx, job_id, &head.task_id, source, now,
                        )
                        .await?
                        {
                            return Err(abort("unsupported"));
                        }
                        message
                    } else {
                        jobs::run(
                            &tx,
                            tx.query(
                                "UPDATE $task SET state='cancelled',lease_epoch+=1,
                                 finished_at=<datetime>$now,updated_at=<datetime>$now RETURN NONE;
                                 UPDATE $job SET state='cancelled',cancel_requested=true,stopped=true,
                                 phase='Cancelled before execution',finished_at=<datetime>$now,
                                 updated_at=<datetime>$now RETURN NONE;",
                            )
                            .bind(("task", jobs::rid("task", &head.task_id)))
                            .bind(("job", jobs::rid("job", job_id)))
                            .bind(("now", at.clone())),
                        )
                        .await?;
                        if head.attempts == 0 {
                            "Cancelled before first execution"
                        } else {
                            "Cancelled before next attempt"
                        }
                    };
                    ("cancelled", message.to_owned(), 1)
                }
                Action::Stop if availability.can_stop => {
                    let tree = tree_in(&tx, admission, job_id, Action::Stop, false).await?;
                    if availability.stop_pauses {
                        let Some(message) =
                            job_dispatch::pause_actor_seed_in(&tx, job_id, &head.task_id, now)
                            .await?
                        else {
                            return Err(abort("unsupported"));
                        };
                        ("paused", message, 1)
                    } else {
                        jobs::cancel_jobs_in(&tx, &tree.active_job_ids, &at).await?;
                        ("cancelled", "Stopped by user".to_owned(), tree.affected_tasks)
                    }
                }
                Action::Resume if availability.can_resume => {
                    if !job_dispatch::resume_paused_actor_seed_in(&tx, job_id, &head.task_id, now)
                        .await?
                    {
                        return Err(abort("unsupported"));
                    }
                    ("queued", "Queued to resume".to_owned(), 1)
                }
                Action::Retry if availability.can_retry => {
                    let pool =
                        pool_for_operation(&head.operation).ok_or_else(|| abort("unsupported"))?;
                    if setup_jobs::is_setup_operation(&head.operation)
                        && !setup_jobs::claim_retry_resource_in(&tx, job_id, &head.operation)
                            .await?
                    {
                        return Err(abort("unsupported"));
                    }
                    if !job_dispatch::retry_failed_task_in(
                        &tx,
                        job_id,
                        &head.task_id,
                        pool,
                        &head.operation,
                        now,
                    )
                    .await?
                    {
                        return Err(abort("unsupported"));
                    }
                    ("queued", "Queued for retry".to_owned(), 1)
                }
                _ => return Err(abort("unsupported")),
            };
            let receipt = create_receipt(key, job_id, action, state, affected_tasks);
            record_in(&tx, admission, key, &receipt, None, None, &at).await?;
            jobs::log_transition_in(
                &tx,
                job_id,
                &receipt.action_id,
                &format!("job.{}", action.as_str()),
                &message,
                &at,
            )
            .await?;
            Ok(receipt)
        }
    })
    .await?;
    let receipt = committed.value;
    if action == Action::Stop && receipt.state == "paused" {
        // Replaying the action also retries delivery of its original log.
        let publish = event_log::publish_job_transition(repo.db(), job_id, &receipt.action_id);
        if !matches!(
            tokio::time::timeout(Timeout::from_secs(1), publish).await,
            Ok(Ok(()))
        ) {
            tracing::warn!(job_id, "Paused job progress log could not be published");
        }
    }
    Ok(receipt)
}

async fn canonical_delete_in(
    tx: &Tx,
    admission: &InteractiveAdmission,
    job_id: &str,
    saved: SavedAction,
) -> Result<SavedAction, TxError> {
    check_binding(&saved, admission, Action::Delete, job_id)?;
    if let Some(key) = saved.delete_intent_key {
        let canonical = saved_in(tx, &key)
            .await?
            .ok_or_else(|| abort("receipt_unavailable"))?;
        check_binding(&canonical, admission, Action::Delete, job_id)?;
        if canonical.delete_intent_key.is_some() {
            return Err(abort("receipt_unavailable"));
        }
        Ok(canonical)
    } else {
        Ok(saved)
    }
}

fn read_delete(saved: &SavedAction) -> Result<(DeletePlan, ActionReceipt), TxError> {
    let plan: DeletePlan = saved
        .delete_plan_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok())
        .ok_or_else(|| abort("receipt_unavailable"))?;
    let receipt = read_receipt(saved)?;
    if plan.job_id != receipt.job_id
        || plan.action_id != receipt.action_id
        || plan.action_id != format!("job-action-{}", saved.action_key)
        || !matches!(receipt.state.as_str(), "deleting" | "deleted")
        || plan.job_ids.len() > MAX_TREE_JOBS
        || plan.job_ids.iter().any(|id| !valid_tree_id(id))
        || plan.job_ids.binary_search(&plan.job_id).is_err()
        || plan.job_ids.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(abort("receipt_unavailable"));
    }
    Ok((plan, receipt))
}

async fn recheck_delete_in(
    tx: &Tx,
    admission: &InteractiveAdmission,
    plan: &DeletePlan,
    affected_tasks: u64,
) -> Result<(), TxError> {
    let head = head_in(tx, admission, &plan.job_id).await?;
    if !head.delete_pending || !available(&head, &admission.context().registration_id).can_delete {
        return Err(abort("unavailable"));
    }
    let tree = tree_in(tx, admission, &plan.job_id, Action::Delete, true).await?;
    if tree.job_ids != plan.job_ids || tree.affected_tasks != affected_tasks {
        return Err(abort("request_conflict"));
    }
    Ok(())
}

/// Reserve the exact finished tree and leave a durable retryable log purge plan.
/// The adapter must require Delete's permission and call the private log owner
/// with the pending IDs before attempting finalization.
pub async fn prepare_delete(
    repo: &Repository,
    admission: &InteractiveAdmission,
    job_id: &str,
) -> Result<DeletePreparation, TxError> {
    let key = action_key(admission, Action::Delete, job_id)?;
    let committed = run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let key = &key;
        async move {
            proof_in(&tx, admission).await?;
            jobs::bump(&tx, "job_guard", job_id).await?;
            if let Some(saved) = saved_in(&tx, key).await? {
                let saved = canonical_delete_in(&tx, admission, job_id, saved).await?;
                let (plan, receipt) = read_delete(&saved)?;
                if receipt.state == "deleted" {
                    return Ok(DeletePreparation::Complete(receipt));
                }
                recheck_delete_in(&tx, admission, &plan, receipt.affected_tasks).await?;
                return Ok(DeletePreparation::Pending(plan));
            }

            let head = head_in(&tx, admission, job_id).await?;
            let at = jobs::ts(Utc::now());
            if head.delete_pending {
                let mut response = jobs::run(
                    &tx,
                    tx.query(format!(
                        "SELECT {SAVED_FIELDS} FROM job_action WHERE job_id=$job
                         AND action='delete' AND delete_plan_json!=NONE LIMIT 1",
                    ))
                    .bind(("job", job_id.to_owned())),
                )
                .await?;
                let records: Vec<SavedAction> = jobs::take(&mut response, 0)?;
                let saved = records
                    .into_iter()
                    .next()
                    .ok_or_else(|| abort("receipt_unavailable"))?;
                let saved = canonical_delete_in(&tx, admission, job_id, saved).await?;
                let (plan, receipt) = read_delete(&saved)?;
                recheck_delete_in(&tx, admission, &plan, receipt.affected_tasks).await?;
                record_in(
                    &tx,
                    admission,
                    key,
                    &receipt,
                    None,
                    Some(&saved.action_key),
                    &at,
                )
                .await?;
                return Ok(DeletePreparation::Pending(plan));
            }
            if !available(&head, &admission.context().registration_id).can_delete {
                return Err(abort("unsupported"));
            }
            let tree = tree_in(&tx, admission, job_id, Action::Delete, false).await?;
            let receipt =
                create_receipt(key, job_id, Action::Delete, "deleting", tree.affected_tasks);
            let plan = DeletePlan {
                job_id: job_id.to_owned(),
                action_id: receipt.action_id.clone(),
                job_ids: tree.job_ids,
            };
            jobs::reserve_delete_in(&tx, &plan.job_ids, &at).await?;
            record_in(&tx, admission, key, &receipt, Some(&plan), None, &at).await?;
            Ok(DeletePreparation::Pending(plan))
        }
    })
    .await?;
    Ok(committed.value)
}

/// Commit the domain purge after the adapter has durably purged private logs.
/// A dropped response is replayable with the same request and exact plan.
pub async fn finalize_delete(
    repo: &Repository,
    admission: &InteractiveAdmission,
    plan: &DeletePlan,
) -> Result<ActionReceipt, TxError> {
    let key = action_key(admission, Action::Delete, &plan.job_id)?;
    let committed = run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let key = &key;
        async move {
            proof_in(&tx, admission).await?;
            jobs::bump(&tx, "job_guard", &plan.job_id).await?;
            let saved = saved_in(&tx, key)
                .await?
                .ok_or_else(|| abort("unavailable"))?;
            let saved = canonical_delete_in(&tx, admission, &plan.job_id, saved).await?;
            let (expected, mut receipt) = read_delete(&saved)?;
            if expected != *plan {
                return Err(abort("request_conflict"));
            }
            if receipt.state == "deleted" {
                return Ok(receipt);
            }
            recheck_delete_in(&tx, admission, plan, receipt.affected_tasks).await?;
            setup_jobs::retain_completed_inputs_in(&tx, &plan.job_ids).await?;
            jobs::finish_delete_in(&tx, &plan.job_id, &plan.job_ids).await?;
            receipt.state = "deleted".into();
            jobs::run(
                &tx,
                tx.query("UPDATE $record SET receipt_json=$receipt RETURN NONE")
                    .bind(("record", jobs::rid("job_action", &saved.action_key)))
                    .bind((
                        "receipt",
                        serde_json::to_string(&receipt)
                            .map_err(|_| abort("receipt_unavailable"))?,
                    )),
            )
            .await?;
            Ok(receipt)
        }
    })
    .await?;
    Ok(committed.value)
}

/// Error returned by [`delete_with_log_purge`], distinguishing admission capture,
/// storage transaction, and private log-owner purge failures.
#[derive(Debug)]
pub enum DeleteError<E> {
    Admission(E),
    Storage(TxError),
    LogPurge(E),
}

/// Execute the two-phase delete saga: prepare the durable plan, purge private logs
/// in bounded chunks through the supplied adapter, and finalize domain deletion.
///
/// The caller's admission guard (`A`) is dropped before private log I/O so any
/// configuration lock held by `A` is released while purging logs.
pub async fn delete_with_log_purge<A, Capture, CaptureFut, Purge, PurgeFut, E>(
    repo: &Repository,
    job_id: &str,
    max_log_purge_chunk: usize,
    mut capture_admission: Capture,
    mut purge_logs: Purge,
) -> Result<ActionReceipt, DeleteError<E>>
where
    A: std::ops::Deref<Target = InteractiveAdmission>,
    Capture: FnMut() -> CaptureFut,
    CaptureFut: std::future::Future<Output = Result<A, E>>,
    Purge: FnMut(&[String]) -> PurgeFut,
    PurgeFut: std::future::Future<Output = Result<(), E>>,
{
    let prepared = {
        let admission = capture_admission().await.map_err(DeleteError::Admission)?;
        prepare_delete(repo, &admission, job_id)
            .await
            .map_err(DeleteError::Storage)?
    };
    let plan = match prepared {
        DeletePreparation::Complete(receipt) => return Ok(receipt),
        DeletePreparation::Pending(plan) => plan,
    };
    let chunk_size = max_log_purge_chunk.max(1);
    for ids in plan.job_ids.chunks(chunk_size) {
        purge_logs(ids).await.map_err(DeleteError::LogPurge)?;
    }
    let admission = capture_admission().await.map_err(DeleteError::Admission)?;
    finalize_delete(repo, &admission, &plan)
        .await
        .map_err(DeleteError::Storage)
}
