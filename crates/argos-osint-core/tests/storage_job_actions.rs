//! Actual scoped action transactions and retirement fences; no operator bypass.
#![cfg(feature = "surreal")]

mod support;

use argos_osint_core::evidence::content_hash;
use argos_osint_core::storage::bootstrap;
use argos_osint_core::storage::connect_registry;
use argos_osint_core::storage::connect_registry::RegistryAuthority;
use argos_osint_core::storage::job_actions;
use argos_osint_core::storage::job_actions::Action;
use argos_osint_core::storage::job_actions::DeletePreparation;
use argos_osint_core::storage::job_context::InteractiveAdmission;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::jobs;
use argos_osint_core::storage::jobs::NewJob;
use argos_osint_core::storage::jobs::NewTask;
use argos_osint_core::storage::jobs_view;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::setup_jobs;
use argos_osint_core::storage::tx;
use chrono::Duration;
use chrono::Utc;
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::JobOrigin;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::OriginSource;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::DatasetRef;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::MaintenanceRequest;
use support::Server;

#[test]
fn readiness_requires_this_servers_fixture_credentials() {
    let Some(server) = Server::start() else {
        return;
    };
    if server.embedded {
        return;
    }

    assert!(support::accepts_fixture_credentials(
        server.port,
        &server.password
    ));
    assert!(!support::accepts_fixture_credentials(
        server.port,
        "other-fixture-password"
    ));
}

fn authority(credential: &str) -> RegistryAuthority {
    RegistryAuthority::new("fixture-scope", credential, "fixture-access")
        .expect("fixture authority")
}

async fn initialize(repo: &Repository) {
    repo.db()
        .query(
            "UPSERT storage_meta:identity SET instance_id='fixture-actions-deployment' RETURN NONE",
        )
        .await
        .expect("fixture deployment")
        .check()
        .expect("deployment statement");
    connect_registry::initialize_control(repo.db())
        .await
        .expect("explicit fixture control");
    job_dispatch::enable_pool(repo.db(), job_dispatch::ATLAS_POOL)
        .await
        .expect("explicit Atlas fixture consumer");
    repo.db()
        .query(job_actions::SCHEMA)
        .await
        .expect("action audit schema")
        .check()
        .expect("action schema statements");
}

async fn register(
    repo: &Repository,
    node: &str,
    registration_attempt: &str,
) -> RegistrationReceipt {
    let ip = if node == "node-a" {
        "192.0.2.42"
    } else {
        "198.51.100.42"
    };
    connect_registry::ensure(
        repo,
        &authority("native-fixture"),
        &RegistrationEnsureRequest::new(
            format!("ensure-{node}-{registration_attempt}"),
            Some(ip.parse().expect("synthetic node IP")),
            format!("fixture-installation-{node}"),
        ),
    )
    .await
    .expect("fixture registration")
    .receipt
}

async fn context(repo: &Repository, receipt: &RegistrationReceipt) -> RegisteredContext {
    connect_registry::registration_context(
        repo,
        &authority("native-fixture"),
        &receipt.registration_id,
        receipt.revision,
    )
    .await
    .expect("actual current registration context")
}

fn native(context: &RegisteredContext, request: &str) -> InteractiveAdmission {
    let origin = JobOrigin::new(
        context,
        OriginSource::Native,
        request.into(),
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    InteractiveAdmission::native(authority("native-fixture"), context.clone(), origin)
        .expect("trusted native adapter")
}

async fn enqueue(repo: &Repository, admission: &InteractiveAdmission, id: &str) {
    let task_id = format!("{id}:execute");
    job_dispatch::submit_interactive(
        repo.db(),
        &NewJob {
            id,
            kind: "task",
            operation: job_dispatch::ATLAS_POOL,
            parent: None,
            created_at: Utc::now(),
        },
        &NewTask {
            id: &task_id,
            job: id,
            pool: job_dispatch::ATLAS_POOL,
            operation: job_dispatch::ATLAS_POOL,
            priority: 100,
            deps: Vec::new(),
            input_hash: "fixture-input",
            created_at: Utc::now(),
        },
        admission,
    )
    .await
    .expect("actual attributed job/task/outbox admission");
}

async fn state(repo: &Repository, table: &str, id: &str) -> Option<String> {
    let mut response = repo
        .db()
        .query("RETURN type::record($table,$id).state;")
        .bind(("table", table.to_owned()))
        .bind(("id", id.to_owned()))
        .await
        .expect("fixture state read")
        .check()
        .expect("state statement");
    response.take(0).expect("bounded state")
}

#[tokio::test]
async fn running_stop_closes_the_owned_attempt_and_fences_its_completion() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "scoped_stop_action").await;
    initialize(&repo).await;
    let creator = context(&repo, &register(&repo, "node-a", "stop-registration").await).await;
    let other = context(
        &repo,
        &register(&repo, "node-b", "other-registration").await,
    )
    .await;
    let job_id = "running-owned";
    enqueue(&repo, &native(&creator, "submit-stop"), job_id).await;
    let request = native(&creator, "stop-accepted");
    assert!(job_actions::perform(&repo, &request, Action::Stop, job_id)
        .await
        .is_err());

    let now = Utc::now();
    let dispatch = job_dispatch::claim_ready(repo.db(), job_dispatch::ATLAS_POOL, "relay", now)
        .await
        .expect("read Atlas dispatch")
        .expect("queued Atlas dispatch");
    let claim = job_dispatch::claim_delivery(
        repo.db(),
        &dispatch.envelope,
        "worker",
        60,
        now,
        "claim-stop",
    )
    .await
    .expect("claim running task");
    let job_dispatch::DeliveryClaim::Claimed(lease) = claim else {
        panic!("expected an active lease");
    };
    let availability =
        job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.into()])
            .await
            .expect("running action availability");
    assert!(availability[0].can_stop);
    assert!(!availability[0].stop_pauses);
    assert!(!availability[0].can_cancel && !availability[0].can_delete);
    assert!(
        job_actions::perform(&repo, &native(&other, "forged-stop"), Action::Stop, job_id)
            .await
            .is_err()
    );

    let stopped = job_actions::perform(&repo, &request, Action::Stop, job_id)
        .await
        .expect("guarded Stop");
    assert_eq!(
        (stopped.state.as_str(), stopped.affected_tasks),
        ("cancelled", 1)
    );
    assert_eq!(
        state(&repo, "job", job_id).await.as_deref(),
        Some("cancelled")
    );
    assert_eq!(
        state(&repo, "task", "running-owned:execute")
            .await
            .as_deref(),
        Some("cancelled")
    );
    let late_finish = job_dispatch::finish_delivery(
        repo.db(),
        &lease,
        job_dispatch::DeliveryOutcome::Complete {
            result_ref: "late-result",
        },
        Utc::now(),
    )
    .await
    .expect("stale completion result");
    assert_eq!(late_finish, job_dispatch::DeliveryFinish::Stale);
    let attempts: Vec<String> = repo.db()
        .query("SELECT VALUE outcome FROM attempt WHERE root=type::record('job','running-owned') AND finished_at!=NONE")
        .await.expect("closed attempt").check().expect("attempt query")
        .take(0).expect("attempt outcome");
    assert_eq!(attempts, ["cancelled"]);
    assert_eq!(
        job_actions::perform(&repo, &request, Action::Stop, job_id)
            .await
            .expect("replayed Stop"),
        stopped,
    );
    let availability =
        job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.into()])
            .await
            .expect("cancelled job can be removed");
    assert!(availability[0].can_delete && !availability[0].can_resume);
    let delete = native(&creator, "delete-stopped");
    let DeletePreparation::Pending(plan) = job_actions::prepare_delete(&repo, &delete, job_id)
        .await
        .expect("reserve cancelled job deletion")
    else {
        panic!("new deletion has a log purge plan");
    };
    assert_eq!(
        job_actions::finalize_delete(&repo, &delete, &plan)
            .await
            .expect("delete cancelled job history")
            .state,
        "deleted",
    );
}

#[tokio::test]
async fn paused_seed_requeues_the_original_task_or_can_be_cancelled_and_deleted() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "scoped_resume_seed").await;
    seed_checkpoint_lifecycle(repo, CancelSeedAt::Paused).await;
}

#[tokio::test]
async fn cancelling_queued_resume_fences_delivery_and_waits_for_the_committed_index() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "scoped_cancel_queued_resume").await;
    seed_checkpoint_lifecycle(repo, CancelSeedAt::QueuedAfterResume).await;
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CancelSeedAt {
    Paused,
    QueuedAfterResume,
}

async fn seed_checkpoint_lifecycle(repo: Repository, cancel_at: CancelSeedAt) {
    initialize(&repo).await;
    job_dispatch::enable_pool(repo.db(), setup_jobs::SEED_POOL)
        .await
        .expect("explicit seed pool");
    setup_jobs::enable_operation(repo.db(), MaintenanceOperation::SeedActors, true)
        .await
        .expect("explicit seed operation");
    let creator = context(
        &repo,
        &register(&repo, "node-a", "resume-registration").await,
    )
    .await;
    let other = context(
        &repo,
        &register(&repo, "node-b", "resume-other-registration").await,
    )
    .await;
    let dataset = DatasetRef::new(
        "resume-fixture".into(),
        DatasetKind::ActorCatalog,
        "c".repeat(64),
        128,
    )
    .expect("previously validated fixture bytes");
    let fingerprint = dataset.sha256.clone();
    let admission = native(&creator, "seed-checkpoint");
    setup_jobs::register_dataset(
        &repo,
        admission.authority(),
        &dataset,
        setup_jobs::DATASET_TTL,
    )
    .await
    .expect("register fixture bytes");
    let request = MaintenanceRequest::for_seed(
        admission.origin().request_id.clone(),
        MutationContext::new(&creator).with_configuration_revision(1),
        dataset,
    )
    .expect("typed seed request");
    let admission = &admission;
    let request = &request;
    let receipt = tx::run_tx(
        repo.db(),
        tx::RetryPolicy::default(),
        |transaction| async move {
            setup_jobs::admit_in(
                &transaction,
                admission.authority(),
                admission.context(),
                admission.origin(),
                MaintenanceOperation::SeedActors,
                request,
            )
            .await
        },
    )
    .await
    .expect("accept seed through guarded setup admission")
    .value;
    let job_id = receipt.job_id.as_str();
    let now = Utc::now();
    let first = job_dispatch::claim_ready(repo.db(), setup_jobs::SEED_POOL, "relay", now)
        .await
        .expect("poll seed outbox")
        .expect("admitted seed message");
    let claim =
        job_dispatch::claim_delivery(repo.db(), &first.envelope, "worker", 60, now, "seed-first")
            .await
            .expect("claim seed");
    let job_dispatch::DeliveryClaim::Claimed(lease) = claim else {
        panic!("expected an active seed lease");
    };
    // Model a committed batch retained just before its source attempt ends.
    let checkpoint_owner = format!(
        "setup:{}:{}:fixture",
        content_hash(job_id),
        lease.task.lease_epoch,
    );
    repo.db()
        .query(
            "UPSERT brain_actor_seed:catalog SET status='failed',fingerprint=$fingerprint,
             owner=$owner,processed=4,total=10,aliases=2,lease_until='',updated_at=$now RETURN NONE;",
        )
        .bind(("fingerprint", fingerprint.clone()))
        .bind(("owner", checkpoint_owner))
        .bind(("now", now.to_rfc3339()))
        .await
        .expect("record fixture checkpoint")
        .check()
        .expect("checkpoint statement");
    let running = job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.to_owned()])
        .await
        .expect("running capabilities");
    assert!(running[0].can_stop && running[0].stop_pauses && !running[0].can_resume);

    let stop = native(&creator, "pause-seed");
    let stopped = job_actions::perform(&repo, &stop, Action::Stop, job_id)
        .await
        .expect("Stop commits a resumable pause");
    assert_eq!(stopped.state, "paused");
    assert_eq!(
        state(&repo, "task", &first.envelope.task_id)
            .await
            .as_deref(),
        Some("paused")
    );
    assert_eq!(
        job_dispatch::finish_delivery(
            repo.db(),
            &lease,
            job_dispatch::DeliveryOutcome::Complete {
                result_ref: "late-seed"
            },
            Utc::now(),
        )
        .await
        .expect("old lease is rejected after pause"),
        job_dispatch::DeliveryFinish::Stale,
    );
    let after_window = now + Duration::hours(jobs::EXECUTION_WINDOW_HOURS + 1);
    assert_eq!(
        jobs::cleanup_batch(repo.db(), after_window)
            .await
            .expect("retention sweep")
            .value
            .jobs,
        0,
    );
    assert_eq!(
        jobs::clear_jobs_by_status(repo.db(), &["paused", "cancelled"], after_window)
            .await
            .expect("history sweep")
            .jobs,
        0,
    );
    assert_eq!(
        jobs::interrupt_expired_leases(repo.db(), after_window)
            .await
            .expect("lease recovery")
            .value,
        0,
    );
    assert!(!jobs::settle_finished_job(repo.db(), job_id)
        .await
        .expect("settlement check"));

    let paused = job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.to_owned()])
        .await
        .expect("paused capabilities");
    let paused = &paused[0];
    assert!(paused.can_resume && paused.can_cancel && !paused.can_stop && !paused.can_delete);
    assert!(
        job_actions::prepare_delete(&repo, &native(&creator, "delete-paused"), job_id)
            .await
            .is_err(),
        "a paused job cannot be deleted",
    );
    assert!(
        job_actions::perform(
            &repo,
            &native(&other, "forged-resume"),
            Action::Resume,
            job_id
        )
        .await
        .is_err(),
        "another workstation does not own the checkpoint",
    );
    let resume = native(&creator, "resume-seed");
    let resumed = job_actions::perform(&repo, &resume, Action::Resume, job_id)
        .await
        .expect("resume the exact seed");
    assert_eq!(resumed.state, "queued");
    let checkpoint = setup_jobs::actor_seed_checkpoint(&repo, job_id, &fingerprint)
        .await
        .expect("read checkpoint for resumed seed")
        .expect("retained cursor");
    assert_eq!(
        (
            checkpoint.status.as_str(),
            checkpoint.processed,
            checkpoint.total
        ),
        ("paused", 4, 10),
    );
    assert_eq!(
        job_actions::perform(&repo, &resume, Action::Resume, job_id)
            .await
            .expect("resume receipt replay"),
        resumed,
    );
    let now = Utc::now();
    let second = job_dispatch::claim_ready(repo.db(), setup_jobs::SEED_POOL, "relay", now)
        .await
        .expect("poll resumed outbox")
        .expect("resumed task message");
    assert_eq!(second.envelope.job_id, first.envelope.job_id);
    assert_eq!(second.envelope.task_id, first.envelope.task_id);
    assert!(second.envelope.revision > first.envelope.revision);
    assert!(matches!(
        job_dispatch::claim_delivery(
            repo.db(),
            &second.envelope,
            "worker",
            60,
            now,
            "seed-second"
        )
        .await
        .expect("claim resumed seed"),
        job_dispatch::DeliveryClaim::Claimed(_)
    ));
    job_actions::perform(
        &repo,
        &native(&creator, "pause-again"),
        Action::Stop,
        job_id,
    )
    .await
    .expect("pause resumed seed again");

    let index_id = "seed-index-fixture";
    let queued = if cancel_at == CancelSeedAt::QueuedAfterResume {
        jobs::create_job(
            repo.db(),
            &NewJob {
                id: index_id,
                kind: "maintenance",
                operation: "index_actor_catalog",
                parent: Some(job_id),
                created_at: Utc::now(),
            },
            &[],
        )
        .await
        .expect("attribute the committed index child");
        repo.db()
            .query(
                "UPDATE $child SET state='queued' RETURN NONE;
                 CREATE $cause SET parent_job=$parent,operation_id='fixture-committed-index',
                    total_events=4,closed=true,partial_source=true RETURN NONE;",
            )
            .bind(("child", surrealdb::types::RecordId::new("job", index_id)))
            .bind((
                "cause",
                surrealdb::types::RecordId::new("actor_search_cause", index_id),
            ))
            .bind(("parent", job_id.to_owned()))
            .await
            .expect("readable committed index work")
            .check()
            .expect("index fixture statements");
        job_actions::perform(
            &repo,
            &native(&creator, "resume-to-cancel"),
            Action::Resume,
            job_id,
        )
        .await
        .expect("resume for queued cancellation");
        // Renaming display phase text must not disable Cancel or leak the actor_catalog slot.
        repo.db()
            .query("UPDATE $job SET phase='Waiting for worker slot' RETURN NONE")
            .bind((
                "job",
                surrealdb::types::RecordId::new("job", job_id.to_owned()),
            ))
            .await
            .expect("rename display phase")
            .check()
            .expect("rename display phase statement");
        let actions =
            job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.to_owned()])
                .await
                .expect("queued resume actions");
        assert!(actions[0].can_cancel && !actions[0].can_resume && !actions[0].can_stop);
        job_dispatch::claim_ready(repo.db(), setup_jobs::SEED_POOL, "relay", Utc::now())
            .await
            .expect("read the resumed relay envelope")
    } else {
        None
    };
    let cancel = native(&creator, "cancel-seed");
    let cancelled = job_actions::perform(&repo, &cancel, Action::Cancel, job_id)
        .await
        .expect("cancel the checkpoint-bound seed");
    assert_eq!(cancelled.state, "cancelled");
    assert_eq!(
        job_actions::perform(&repo, &cancel, Action::Cancel, job_id)
            .await
            .expect("replay cancellation"),
        cancelled,
    );
    if cancel_at == CancelSeedAt::QueuedAfterResume {
        let queued = queued.expect("queued resume had an outbox envelope");
        assert!(matches!(
            job_dispatch::claim_delivery(
                repo.db(),
                &queued.envelope,
                "worker",
                60,
                Utc::now(),
                "cancelled-resume-claim",
            )
            .await
            .expect("check the stale resumed envelope"),
            job_dispatch::DeliveryClaim::Stale
        ));
        let actions =
            job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.to_owned()])
                .await
                .expect("cancellation while the committed index settles");
        assert_eq!(actions[0].reason_code, "actor_index_settling");
        assert!(!actions[0].can_delete);
        assert!(job_actions::prepare_delete(
            &repo,
            &native(&creator, "delete-before-index"),
            job_id
        )
        .await
        .is_err());
        repo.db()
            .query(
                "UPDATE $child SET state='completed',finished_at=time::now() RETURN NONE;
                 UPDATE $cause SET done=true,acknowledged_events=total_events RETURN NONE;",
            )
            .bind(("child", surrealdb::types::RecordId::new("job", index_id)))
            .bind((
                "cause",
                surrealdb::types::RecordId::new("actor_search_cause", index_id),
            ))
            .await
            .expect("finish the committed index")
            .check()
            .expect("index settlement statements");
    }
    let DeletePreparation::Pending(plan) =
        job_actions::prepare_delete(&repo, &native(&creator, "delete-cancelled"), job_id)
            .await
            .expect("cancelled seed is eligible for deletion")
    else {
        panic!("new deletion has a log purge plan");
    };
    if cancel_at == CancelSeedAt::QueuedAfterResume {
        assert_eq!(plan.job_ids.len(), 2);
        assert!(plan.job_ids.iter().any(|id| id == index_id));
        assert!(plan.job_ids.iter().any(|id| id == job_id));
    } else {
        assert_eq!(plan.job_ids, [job_id]);
    }
}

#[tokio::test]
async fn reserved_delete_resumes_from_finished_activity_and_leaves_only_guarded_receipts() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "scoped_delete_action").await;
    initialize(&repo).await;
    let creator = context(
        &repo,
        &register(&repo, "node-a", "delete-registration").await,
    )
    .await;
    let other = context(
        &repo,
        &register(&repo, "node-b", "other-registration").await,
    )
    .await;
    let job_id = "delete-root";
    enqueue(&repo, &native(&creator, "submit-delete"), job_id).await;
    let request = native(&creator, "delete-first");
    assert!(job_actions::prepare_delete(&repo, &request, job_id)
        .await
        .is_err());

    jobs::create_job(
        repo.db(),
        &NewJob {
            id: "delete-child",
            kind: "maintenance",
            operation: "index_actor_catalog",
            parent: Some(job_id),
            created_at: Utc::now(),
        },
        &[],
    )
    .await
    .expect("owned causal child");
    repo.db()
        .query("UPDATE type::record('job','delete-root') SET state='failed',finished_at=time::now() RETURN NONE;
                UPDATE type::record('task','delete-root:execute') SET state='failed',finished_at=time::now() RETURN NONE;")
        .await.expect("finish root").check().expect("root terminal fixture");
    assert!(
        job_actions::prepare_delete(&repo, &request, job_id)
            .await
            .is_err(),
        "a running descendant prevents Delete"
    );
    repo.db()
        .query("UPDATE type::record('job','delete-child') SET state='completed',finished_at=time::now() RETURN NONE;
                CREATE type::record('argos_event','root-log') SET job_id='delete-root',seq=1,ts=<string>time::now(),severity='info' RETURN NONE;
                CREATE type::record('argos_event','child-log') SET job_id='delete-child',seq=2,ts=<string>time::now(),severity='info' RETURN NONE;
                CREATE type::record('argos_event','neighbor-log') SET job_id='keep-neighbor',seq=3,ts=<string>time::now(),severity='info' RETURN NONE;")
        .await.expect("finish child").check().expect("child and logs fixture");

    let DeletePreparation::Pending(plan) = job_actions::prepare_delete(&repo, &request, job_id)
        .await
        .expect("reserved Delete")
    else {
        panic!("a new deletion needs its private logs purged");
    };
    assert_eq!(plan.job_ids, ["delete-child", "delete-root"]);
    let scope = ActivityScope::for_workstation(&creator);
    assert!(
        jobs_view::get_activity_job(repo.db(), "fixture-scope", &scope, job_id)
            .await
            .expect("pending row remains addressable")
            .is_some()
    );
    let availability =
        job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.into()])
            .await
            .expect("pending Delete is visible");
    assert!(availability[0].can_delete && !availability[0].can_retry);
    assert!(
        job_actions::prepare_delete(&repo, &native(&other, "forged-delete"), job_id)
            .await
            .is_err()
    );
    assert!(job_actions::perform(
        &repo,
        &native(&creator, "conflicting-retry"),
        Action::Retry,
        job_id
    )
    .await
    .is_err());
    assert_eq!(
        jobs::clear_jobs_by_status(repo.db(), &["failed"], Utc::now())
            .await
            .expect("history purge while reserved")
            .jobs,
        0
    );
    assert_eq!(
        jobs::cleanup_batch(
            repo.db(),
            Utc::now() + Duration::hours(jobs::EXECUTION_WINDOW_HOURS + 1)
        )
        .await
        .expect("retention while reserved")
        .value
        .jobs,
        0,
        "retention must leave the pending tree",
    );
    assert_eq!(state(&repo, "job", job_id).await.as_deref(), Some("failed"));

    let resumed = native(&creator, "delete-after-restart");
    assert_eq!(
        job_actions::prepare_delete(&repo, &resumed, job_id)
            .await
            .expect("new request from the same registration resumes"),
        DeletePreparation::Pending(plan.clone()),
    );
    enqueue(&repo, &native(&creator, "keep-submission"), "keep-neighbor").await;
    assert!(
        job_actions::prepare_delete(&repo, &resumed, "keep-neighbor")
            .await
            .is_err()
    );
    let mut wrong_plan = plan.clone();
    wrong_plan.job_ids.pop();
    assert!(job_actions::finalize_delete(&repo, &resumed, &wrong_plan)
        .await
        .is_err());
    let done = job_actions::finalize_delete(&repo, &resumed, &plan)
        .await
        .expect("finalize exact tree after log-owner completion");
    assert_eq!((done.state.as_str(), done.affected_tasks), ("deleted", 1));
    assert_eq!(done.action_id, plan.action_id);
    for proof in [&request, &resumed] {
        assert_eq!(
            job_actions::prepare_delete(&repo, proof, job_id)
                .await
                .expect("lost response replay"),
            DeletePreparation::Complete(done.clone()),
        );
    }
    assert!(
        jobs_view::get_activity_job(repo.db(), "fixture-scope", &scope, job_id)
            .await
            .expect("final history read")
            .is_none()
    );
    assert!(state(&repo, "job", "delete-child").await.is_none());
    assert!(state(&repo, "task", "delete-root:execute").await.is_none());
    assert_eq!(
        state(&repo, "job", "keep-neighbor").await.as_deref(),
        Some("queued")
    );
    let mut remaining = repo
        .db()
        .query(
            "SELECT VALUE job_id FROM argos_event;
         SELECT VALUE job_id FROM job_event WHERE job_id IN ['delete-root','delete-child'];
         SELECT VALUE job_id FROM job_origin WHERE job_id='delete-root';",
        )
        .await
        .expect("exact purge read")
        .check()
        .expect("purge queries");
    assert_eq!(
        remaining.take::<Vec<String>>(0).expect("remaining logs"),
        ["keep-neighbor"]
    );
    assert!(remaining
        .take::<Vec<String>>(1)
        .expect("lifecycle logs")
        .is_empty());
    assert_eq!(
        remaining.take::<Vec<String>>(2).expect("audit provenance"),
        [job_id]
    );
}

#[tokio::test]
async fn queued_cancel_is_atomic_idempotent_and_shared_or_attempted_work_is_not_controllable() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "scoped_cancel_actions").await;
    initialize(&repo).await;
    let receipt = register(&repo, "node-a", "first-registration").await;
    let creator = context(&repo, &receipt).await;
    let other_receipt = register(&repo, "node-b", "other-registration").await;
    let other = context(&repo, &other_receipt).await;
    assert_ne!(creator.workstation_id, other.workstation_id);
    enqueue(&repo, &native(&creator, "submit-cancel"), "queued-owned").await;
    let action = native(&creator, "cancel-once");
    let availability =
        job_actions::availability(&repo, "fixture-scope", &creator, &["queued-owned".into()])
            .await
            .expect("batch availability");
    assert!(availability[0].can_cancel && !availability[0].can_retry);
    let before: Vec<String> = repo
        .db()
        .query("SELECT VALUE origin_json FROM job_origin WHERE job_id='queued-owned'")
        .await
        .expect("origin audit")
        .check()
        .expect("origin statement")
        .take(0)
        .expect("creator origin");
    let first = job_actions::perform(&repo, &action, Action::Cancel, "queued-owned")
        .await
        .expect("guarded cancellation");
    assert_eq!(first.state, "cancelled");
    assert_eq!(
        state(&repo, "job", "queued-owned").await.as_deref(),
        Some("cancelled")
    );
    assert_eq!(
        state(&repo, "task", "queued-owned:execute")
            .await
            .as_deref(),
        Some("cancelled")
    );
    assert_eq!(
        job_actions::perform(&repo, &action, Action::Cancel, "queued-owned")
            .await
            .expect("uncertain-response replay"),
        first
    );
    let mut response=repo.db().query("SELECT VALUE request_id FROM job_action WHERE job_id='queued-owned' LIMIT 2; SELECT VALUE origin_json FROM job_origin WHERE job_id='queued-owned'; SELECT VALUE [scope_id,deployment_id,registration_id,workstation_id,origin_json] FROM job_request WHERE job_id='queued-owned' LIMIT 2;")
        .await.expect("separate action audit").check().expect("audit statements");
    assert_eq!(
        response.take::<Vec<String>>(0).expect("one action receipt"),
        vec!["cancel-once"]
    );
    assert_eq!(
        response.take::<Vec<String>>(1).expect("unchanged creator"),
        before
    );
    assert_eq!(
        response
            .take::<Vec<Vec<String>>>(2)
            .expect("exact original request membership"),
        vec![vec![
            "fixture-scope".into(),
            creator.deployment_id.clone(),
            creator.registration_id.clone(),
            creator.workstation_id.clone(),
            before[0].clone(),
        ]],
        "the separate action receipt cannot rewrite or add requester membership"
    );
    enqueue(&repo, &native(&creator, "submit-second"), "second-owned").await;
    assert!(
        job_actions::perform(&repo, &action, Action::Cancel, "second-owned")
            .await
            .is_err(),
        "one request ID cannot control a second job"
    );
    assert!(job_actions::perform(
        &repo,
        &native(&other, "guessed-cancel"),
        Action::Cancel,
        "second-owned"
    )
    .await
    .is_err());
    enqueue(
        &repo,
        &native(&other, "genuine-shared-request"),
        "second-owned",
    )
    .await;
    for actor in [&creator, &other] {
        assert!(
            job_actions::perform(
                &repo,
                &native(actor, "shared-cancel"),
                Action::Cancel,
                "second-owned"
            )
            .await
            .is_err(),
            "genuine shared membership is not cancel authority"
        );
    }
    assert_eq!(
        state(&repo, "job", "second-owned").await.as_deref(),
        Some("queued")
    );
    enqueue(
        &repo,
        &native(&creator, "submit-attempted"),
        "recovered-attempt",
    )
    .await;
    repo.db()
        .query("UPDATE type::record('task','recovered-attempt:execute') SET attempts=1 RETURN NONE")
        .await
        .expect("uncertain prior attempt fixture")
        .check()
        .expect("attempt statement");
    assert!(
        job_actions::perform(
            &repo,
            &native(&creator, "cancel-attempted"),
            Action::Cancel,
            "recovered-attempt"
        )
        .await
        .is_err(),
        "recovered queued state cannot prove a provider never started"
    );
}

#[tokio::test]
async fn atlas_retry_retains_creator_and_browser_revocation_is_checked_at_actual_commit() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "scoped_retry_actions").await;
    initialize(&repo).await;
    let receipt = register(&repo, "node-a", "first-registration").await;
    let creator = context(&repo, &receipt).await;
    enqueue(&repo, &native(&creator, "submit-retry"), "retry-owned").await;
    repo.db().query("UPDATE type::record('job','retry-owned') SET state='failed',finished_at=time::now() RETURN NONE; UPDATE type::record('task','retry-owned:execute') SET state='failed',attempts=1,finished_at=time::now() RETURN NONE;")
        .await.expect("finite failed worker outcome fixture").check().expect("failed outcome statements");
    let action = native(&creator, "retry-once");
    let before: Vec<String> = repo
        .db()
        .query("SELECT VALUE origin_json FROM job_origin WHERE job_id='retry-owned'")
        .await
        .expect("saved creator")
        .check()
        .expect("creator statement")
        .take(0)
        .expect("creator JSON");
    let retried = job_actions::perform(&repo, &action, Action::Retry, "retry-owned")
        .await
        .expect("actual guarded Atlas retry");
    assert_eq!(retried.state, "queued");
    assert_eq!(
        job_actions::perform(&repo, &action, Action::Retry, "retry-owned")
            .await
            .expect("idempotent retry receipt"),
        retried
    );
    let after: Vec<String> = repo
        .db()
        .query("SELECT VALUE origin_json FROM job_origin WHERE job_id='retry-owned'")
        .await
        .expect("creator after retry")
        .check()
        .expect("creator statement")
        .take(0)
        .expect("creator JSON");
    assert_eq!(before, after);
    assert_eq!(
        state(&repo, "task", "retry-owned:execute").await.as_deref(),
        Some("queued")
    );
    enqueue(&repo, &native(&creator, "submit-web-cancel"), "web-owned").await;
    let relay = authority("web-fixture");
    let session = connect_registry::create_session(&repo, &relay, &receipt.connect_id)
        .await
        .expect("actual browser session");
    let origin = JobOrigin::new(
        &session.context,
        OriginSource::IntelWeb,
        "browser-action".into(),
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    let browser = InteractiveAdmission::web(
        relay.clone(),
        session.context.clone(),
        origin,
        session.token.expose_secret().into(),
        session.context.context_revision,
    )
    .expect("protected browser proof");
    connect_registry::revoke_session(&repo, &relay, session.token.expose_secret())
        .await
        .expect("logout after preflight");
    assert!(
        job_actions::perform(&repo, &browser, Action::Cancel, "web-owned")
            .await
            .is_err(),
        "preflight cannot survive logout before the action transaction"
    );
    assert_eq!(
        state(&repo, "job", "web-owned").await.as_deref(),
        Some("queued")
    );
    let mut result = repo
        .db()
        .query("RETURN array::len((SELECT VALUE id FROM job_action WHERE job_id='web-owned' LIMIT 1));")
        .await
        .expect("denied audit read")
        .check()
        .expect("audit statement");
    assert_eq!(
        result.take::<Option<i64>>(0).expect("denied action count"),
        Some(0)
    );
}

#[tokio::test]
async fn accepted_causal_work_survives_registration_replacement_but_node_revocation_fences_children(
) {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "workstation_causal_fence").await;
    initialize(&repo).await;
    let receipt = register(&repo, "node-a", "first-registration").await;
    let context = context(&repo, &receipt).await;
    enqueue(
        &repo,
        &native(&context, "parent-request"),
        "accepted-parent",
    )
    .await;
    // A migration retires the former registration, not the workstation lifecycle.
    repo.db()
        .query("UPDATE $record SET state='legacy_read_only',revision+=1 RETURN NONE")
        .bind((
            "record",
            surrealdb::types::RecordId::new(
                "connect_registration",
                receipt.registration_id.clone(),
            ),
        ))
        .await
        .expect("legacy fence")
        .check()
        .expect("legacy state");
    jobs::create_job(
        repo.db(),
        &NewJob {
            id: "accepted-child",
            kind: "task",
            operation: "fixture_child",
            parent: Some("accepted-parent"),
            created_at: Utc::now(),
        },
        &[],
    )
    .await
    .expect("accepted chain continues under workstation fence");
    let origin = argos_osint_core::storage::job_context::origin_for_job(&repo, "accepted-child")
        .await
        .expect("origin lookup")
        .expect("causal origin");
    assert_eq!(origin.registration_id, receipt.registration_id);
    assert_eq!(origin.workstation_id, receipt.workstation_id);
    repo.db()
        .query("UPDATE $node SET state='revoked',revision+=1 RETURN NONE")
        .bind((
            "node",
            surrealdb::types::RecordId::new("connect_workstation", receipt.workstation_id),
        ))
        .await
        .expect("node fence")
        .check()
        .expect("node state");
    assert!(jobs::create_job(
        repo.db(),
        &NewJob {
            id: "denied-child",
            kind: "task",
            operation: "fixture_child",
            parent: Some("accepted-parent"),
            created_at: Utc::now()
        },
        &[]
    )
    .await
    .is_err());
}

#[tokio::test]
async fn failed_actor_seed_retries_and_respects_active_resource_owner() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "retry_actor_seed").await;
    initialize(&repo).await;
    repo.db()
        .query(setup_jobs::SCHEMA)
        .await
        .expect("setup schema")
        .check()
        .expect("setup schema statements");
    job_dispatch::enable_pool(repo.db(), "actor_seed")
        .await
        .expect("enable actor_seed pool");
    setup_jobs::enable_operation(repo.db(), MaintenanceOperation::SeedActors, true)
        .await
        .expect("enable actor_seed operation");

    let receipt = register(&repo, "node-a", "seed-retry-reg").await;
    let ctx = context(&repo, &receipt).await;
    let now = Utc::now();
    for (job_id, req_id) in [("seed-failed", "seed-req-1"), ("seed-other", "seed-req-2")] {
        let admission = native(&ctx, req_id);
        job_dispatch::submit_interactive(
            repo.db(),
            &NewJob {
                id: job_id,
                kind: "maintenance",
                operation: "actor_seed",
                parent: None,
                created_at: now,
            },
            &NewTask {
                id: &format!("{job_id}-execute"),
                job: job_id,
                pool: "actor_seed",
                operation: "actor_seed",
                priority: 0,
                deps: Vec::new(),
                input_hash: "seed-payload-hash",
                created_at: now,
            },
            &admission,
        )
        .await
        .expect("submit actor_seed fixture");
        repo.db()
            .query("CREATE $op SET operation='actor_seed', payload_json='{}', payload_hash='seed-payload-hash', scope_id=$scope, updated_at=time::now() RETURN NONE")
            .bind(("op", surrealdb::types::RecordId::new("setup_operation", job_id)))
            .bind(("scope", authority("native-fixture").scope_id().to_owned()))
            .await
            .expect("setup operation record")
            .check()
            .expect("setup operation statement");
    }

    // Fail `seed-failed`, and assign `setup_resource:actor_catalog` to active `seed-other`.
    repo.db()
        .query(
            "UPDATE job:`seed-failed` SET state='failed', error_category='transient', error_summary='seed failed' RETURN NONE;
             UPDATE task:`seed-failed-execute` SET state='failed', attempts=1 RETURN NONE;
             UPSERT setup_resource:actor_catalog SET revision=1, job_id='seed-other', payload_hash='other-hash', scope_id='fixture-scope' RETURN NONE;",
        )
        .await
        .expect("mark seed failed with active resource holder")
        .check()
        .expect("state update");

    let blocked =
        job_actions::availability(&repo, "fixture-scope", &ctx, &["seed-failed".to_owned()])
            .await
            .expect("availability while active");
    assert_eq!(blocked.len(), 1);
    assert!(!blocked[0].can_retry);
    assert!(job_actions::perform(
        &repo,
        &native(&ctx, "retry-while-busy"),
        Action::Retry,
        "seed-failed"
    )
    .await
    .is_err());

    // Once `seed-other` also fails, `seed-failed` becomes retryable and rebinds the resource.
    repo.db()
        .query(
            "UPDATE job:`seed-other` SET state='failed' RETURN NONE;
             UPDATE task:`seed-other-execute` SET state='failed', attempts=1 RETURN NONE;",
        )
        .await
        .expect("fail other seed job")
        .check()
        .expect("fail other seed statement");

    jobs::create_job(
        repo.db(),
        &NewJob {
            id: "untracked-index-child",
            kind: "maintenance",
            operation: "index_actor_catalog",
            parent: Some("seed-other"),
            created_at: now,
        },
        &[],
    )
    .await
    .expect("child with no tracked index cause");
    let untracked =
        job_actions::availability(&repo, "fixture-scope", &ctx, &["seed-other".to_owned()])
            .await
            .expect("read untracked child availability");
    assert!(
        !untracked[0].can_retry,
        "an index label alone is insufficient"
    );
    assert!(job_actions::perform(
        &repo,
        &native(&ctx, "retry-with-untracked-child"),
        Action::Retry,
        "seed-other"
    )
    .await
    .is_err());

    let ready =
        job_actions::availability(&repo, "fixture-scope", &ctx, &["seed-failed".to_owned()])
            .await
            .expect("availability after conflict clears");
    assert_eq!(ready.len(), 1);
    assert!(ready[0].can_retry);

    let retried = job_actions::perform(
        &repo,
        &native(&ctx, "retry-seed-once"),
        Action::Retry,
        "seed-failed",
    )
    .await
    .expect("retry failed actor_seed");
    assert_eq!(retried.action, Action::Retry);
    assert_eq!(retried.state, "queued");
    assert_eq!(retried.affected_tasks, 1);

    let mut obs = repo
        .db()
        .query(
            "RETURN type::record('job','seed-failed').state;
             RETURN type::record('task','seed-failed-execute').state;
             RETURN setup_resource:actor_catalog.job_id;",
        )
        .await
        .expect("observe retried seed")
        .check()
        .expect("observe retried seed statements");
    assert_eq!(
        obs.take::<Option<String>>(0).unwrap().as_deref(),
        Some("queued")
    );
    assert_eq!(
        obs.take::<Option<String>>(1).unwrap().as_deref(),
        Some("queued")
    );
    assert_eq!(
        obs.take::<Option<String>>(2).unwrap().as_deref(),
        Some("seed-failed")
    );
}

#[tokio::test]
async fn v12_to_v13_upgrade_backfills_resume_queued_for_resumed_actor_seed_cancel() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "v12_v13_resume_queued_backfill").await;
    initialize(&repo).await;
    job_dispatch::enable_pool(repo.db(), setup_jobs::SEED_POOL)
        .await
        .expect("explicit seed pool");
    setup_jobs::enable_operation(repo.db(), MaintenanceOperation::SeedActors, true)
        .await
        .expect("explicit seed operation");
    let creator = context(
        &repo,
        &register(&repo, "node-a", "v13-backfill-registration").await,
    )
    .await;
    let dataset = DatasetRef::new(
        "v13-backfill-fixture".into(),
        DatasetKind::ActorCatalog,
        "d".repeat(64),
        128,
    )
    .expect("validated fixture dataset");
    let fingerprint = dataset.sha256.clone();
    let admission = native(&creator, "seed-v12-backfill");
    setup_jobs::register_dataset(
        &repo,
        admission.authority(),
        &dataset,
        setup_jobs::DATASET_TTL,
    )
    .await
    .expect("register fixture dataset");
    let request = MaintenanceRequest::for_seed(
        admission.origin().request_id.clone(),
        MutationContext::new(&creator).with_configuration_revision(1),
        dataset,
    )
    .expect("seed maintenance request");
    let admission = &admission;
    let request = &request;
    let receipt = tx::run_tx(
        repo.db(),
        tx::RetryPolicy::default(),
        |transaction| async move {
            setup_jobs::admit_in(
                &transaction,
                admission.authority(),
                admission.context(),
                admission.origin(),
                MaintenanceOperation::SeedActors,
                request,
            )
            .await
        },
    )
    .await
    .expect("admit fixture seed")
    .value;
    let job_id = receipt.job_id.as_str();
    let now = Utc::now();
    let first = job_dispatch::claim_ready(repo.db(), setup_jobs::SEED_POOL, "relay", now)
        .await
        .expect("poll seed outbox")
        .expect("admitted seed envelope");
    let claim =
        job_dispatch::claim_delivery(repo.db(), &first.envelope, "worker", 60, now, "v13-claim")
            .await
            .expect("claim seed delivery");
    let job_dispatch::DeliveryClaim::Claimed(lease) = claim else {
        panic!("expected active seed lease");
    };
    let checkpoint_owner = format!(
        "setup:{}:{}:fixture",
        content_hash(job_id),
        lease.task.lease_epoch,
    );
    repo.db()
        .query(
            "UPSERT brain_actor_seed:catalog SET status='failed',fingerprint=$fingerprint,
             owner=$owner,processed=4,total=10,aliases=2,lease_until='',updated_at=$now RETURN NONE;",
        )
        .bind(("fingerprint", fingerprint))
        .bind(("owner", checkpoint_owner))
        .bind(("now", now.to_rfc3339()))
        .await
        .expect("record fixture checkpoint")
        .check()
        .expect("checkpoint statement");

    let stopped = job_actions::perform(&repo, &native(&creator, "v12-pause"), Action::Stop, job_id)
        .await
        .expect("pause seed");
    assert_eq!(stopped.state, "paused");
    let resumed = job_actions::perform(
        &repo,
        &native(&creator, "v12-resume"),
        Action::Resume,
        job_id,
    )
    .await
    .expect("resume seed");
    assert_eq!(resumed.state, "queued");

    // Simulate a pre-v13 database whose resumed-queued Actor Seed lacks resume_queued = true.
    repo.db()
        .query(
            "UPSERT storage_meta:schema SET version = 12 RETURN NONE;
             UPDATE $job SET resume_queued = false, phase = 'Queued to resume' RETURN NONE;",
        )
        .bind((
            "job",
            surrealdb::types::RecordId::new("job", job_id.to_owned()),
        ))
        .await
        .expect("simulate v12 resumed-queued job")
        .check()
        .expect("v12 simulation statements");

    let upgraded = bootstrap::ensure_schema(repo.db())
        .await
        .expect("upgrade schema from v12 to v13");
    assert_eq!(upgraded.previous, 12);
    assert_eq!(upgraded.version, bootstrap::SCHEMA_VERSION);

    // Renaming display phase text after upgrade must preserve Cancel via backfilled resume_queued.
    repo.db()
        .query("UPDATE $job SET phase = 'Waiting for worker slot' RETURN NONE")
        .bind((
            "job",
            surrealdb::types::RecordId::new("job", job_id.to_owned()),
        ))
        .await
        .expect("rename display phase")
        .check()
        .expect("rename phase statement");

    let actions = job_actions::availability(&repo, "fixture-scope", &creator, &[job_id.to_owned()])
        .await
        .expect("availability after v13 upgrade");
    assert_eq!(actions.len(), 1);
    assert!(
        actions[0].can_cancel,
        "v12->v13 backfill must keep resumed-queued Actor Seed cancellable after phase rename"
    );

    let cancelled = job_actions::perform(
        &repo,
        &native(&creator, "v13-cancel-upgraded"),
        Action::Cancel,
        job_id,
    )
    .await
    .expect("cancel upgraded resumed-queued Actor Seed");
    assert_eq!(cancelled.state, "cancelled");

    let mut resource = repo
        .db()
        .query(
            "RETURN setup_resource:actor_catalog.job_id;
             RETURN setup_resource:actor_catalog.payload_hash;
             RETURN setup_resource:actor_catalog.scope_id;",
        )
        .await
        .expect("read setup_resource:actor_catalog after cancel")
        .check()
        .expect("resource read statements");
    assert_eq!(
        resource.take::<Option<String>>(0).unwrap().as_deref(),
        Some("")
    );
    assert_eq!(
        resource.take::<Option<String>>(1).unwrap().as_deref(),
        Some("")
    );
    assert_eq!(
        resource.take::<Option<String>>(2).unwrap().as_deref(),
        Some("")
    );
}
