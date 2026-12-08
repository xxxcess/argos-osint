//! Actual Jobs owner/epoch fencing of attributed canonical seed transactions.
//! Dataset byte/parser fixtures are separate; this trusted Core fixture registers
//! a synthetic validated DatasetRef through the normal storage boundary.
#![cfg(feature = "surreal")]

mod support;

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use argos_osint_core::actor_catalog::Actor;
use argos_osint_core::storage::actor_catalog;
use argos_osint_core::storage::actor_search_outbox;
use argos_osint_core::storage::connect_registry;
use argos_osint_core::storage::connect_registry::RegistryAuthority;
use argos_osint_core::storage::job_actions;
use argos_osint_core::storage::job_actions::Action;
use argos_osint_core::storage::job_context::InteractiveAdmission;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::jobs;
use argos_osint_core::storage::jobs::ClaimedTask;
use argos_osint_core::storage::jobs::MAX_WORKER_RECOVERIES;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::setup_jobs;
use argos_osint_core::storage::tx;
use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use fleetworks_contracts::actor_index::ActorIndexBatch;
use fleetworks_contracts::actor_index::ActorIndexGeneration;
use fleetworks_contracts::actor_index::ActorIndexReceipt;
use fleetworks_contracts::actor_index::ActorIndexStatus;
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::context::JobOrigin;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::OriginSource;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::DatasetRef;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::MaintenanceReceipt;
use fleetworks_contracts::readiness::MaintenanceRequest;
use futures_util::StreamExt;
use surrealdb::types::RecordId;
use surrealdb::types::SurrealValue;
use tokio::sync::Notify;

async fn claim_seed(repo: &Repository) -> ClaimedTask {
    claim_seed_dataset(repo, "fixture", 'b').await.task
}

async fn seed_context(repo: &Repository) -> (RegistryAuthority, RegisteredContext) {
    let authority =
        RegistryAuthority::new("synthetic-scope", "synthetic-native", "synthetic-epoch")
            .expect("bounded authority");
    let registration = connect_registry::ensure(
        repo,
        &authority,
        &RegistrationEnsureRequest::new(
            "ensure-seed-execution".into(),
            Some("192.0.2.87".parse().expect("synthetic address")),
            "synthetic-install".into(),
        ),
    )
    .await
    .expect("actual registration")
    .receipt;
    let context = connect_registry::registration_context(
        repo,
        &authority,
        &registration.registration_id,
        registration.revision,
    )
    .await
    .expect("current proof");
    (authority, context)
}

async fn submit_embedded_seed(
    repo: &Repository,
    label: &str,
    hash: char,
) -> Result<MaintenanceReceipt, tx::TxError> {
    let (authority, context) = seed_context(repo).await;
    let dataset = DatasetRef::new(
        format!("dataset-seed-repeat-{label}"),
        DatasetKind::ActorCatalog,
        hash.to_string().repeat(64),
        128,
    )
    .expect("synthetic validated reference with a different upload ID");
    setup_jobs::register_dataset(repo, &authority, &dataset, setup_jobs::DATASET_TTL)
        .await
        .expect("register immutable repeat upload");
    let request_id = format!("seed-repeat-{label}");
    let request =
        MaintenanceRequest::for_seed(request_id.clone(), MutationContext::new(&context), dataset)
            .expect("repeat request");
    let origin = JobOrigin::new(
        &context,
        OriginSource::Native,
        request_id,
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    tx::run_tx(repo.db(), tx::RetryPolicy::default(), |transaction| {
        let (authority, context, origin, request) = (&authority, &context, &origin, &request);
        async move {
            setup_jobs::admit_embedded_in(
                &transaction,
                authority,
                context,
                origin,
                MaintenanceOperation::SeedActors,
                request,
                None,
            )
            .await
        }
    })
    .await
    .map(|committed| committed.value)
}

async fn claim_seed_dataset(
    repo: &Repository,
    label: &str,
    hash: char,
) -> job_dispatch::DeliveryLease {
    argos_osint_core::storage::bootstrap::ensure_network_identity(repo.db())
        .await
        .expect("actual deployment bootstrap");
    connect_registry::initialize_control(repo.db())
        .await
        .expect("registry bootstrap");
    job_dispatch::ensure_queue_transport(repo.db(), setup_jobs::SEED_POOL)
        .await
        .expect("real transport policy");
    job_dispatch::enable_pool(repo.db(), setup_jobs::SEED_POOL)
        .await
        .expect("configured fixture consumer");
    setup_jobs::enable_operation(repo.db(), MaintenanceOperation::SeedActors, true)
        .await
        .expect("explicit operation");
    let (authority, context) = seed_context(repo).await;
    let dataset = DatasetRef::new(
        format!("dataset-seed-execution-{label}"),
        DatasetKind::ActorCatalog,
        hash.to_string().repeat(64),
        128,
    )
    .expect("synthetic previously validated reference");
    setup_jobs::register_dataset(repo, &authority, &dataset, setup_jobs::DATASET_TTL)
        .await
        .expect("actual trusted dataset registration");
    let request = MaintenanceRequest::for_seed(
        format!("seed-execution-{label}"),
        MutationContext::new(&context),
        dataset,
    )
    .expect("pinned maintenance request");
    let origin = JobOrigin::new(
        &context,
        OriginSource::Native,
        format!("seed-execution-{label}"),
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    let admitted = tx::run_tx(repo.db(), tx::RetryPolicy::default(), |transaction| {
        let (authority, context, origin, request) = (&authority, &context, &origin, &request);
        async move {
            setup_jobs::admit_embedded_in(
                &transaction,
                authority,
                context,
                origin,
                MaintenanceOperation::SeedActors,
                request,
                None,
            )
            .await
        }
    })
    .await
    .expect("actual provenance-bearing admission")
    .value;
    let replay = tx::run_tx(repo.db(), tx::RetryPolicy::default(), |transaction| {
        let (authority, context, origin, request) = (&authority, &context, &origin, &request);
        async move {
            setup_jobs::admit_in(
                &transaction,
                authority,
                context,
                origin,
                MaintenanceOperation::SeedActors,
                request,
            )
            .await
        }
    })
    .await
    .expect("exact admitted request replay")
    .value;
    assert_eq!(
        replay.job_id, admitted.job_id,
        "same request never creates another job"
    );
    assert_eq!(
        replay, admitted,
        "exact replay retains the original receipt"
    );
    claim_ready_seed(repo, label).await
}

async fn claim_ready_seed(repo: &Repository, label: &str) -> job_dispatch::DeliveryLease {
    let relay = job_dispatch::claim_ready(
        repo.db(),
        setup_jobs::SEED_POOL,
        "fixture-relay",
        Utc::now(),
    )
    .await
    .expect("relay")
    .expect("durable outbox");
    job_dispatch::mark_published(repo.db(), &relay, Utc::now())
        .await
        .expect("broker handoff");
    let claimed = match job_dispatch::claim_delivery(
        repo.db(),
        &relay.envelope,
        "fixture-consumer",
        300,
        Utc::now(),
        &format!("fixture-claim-{label}"),
    )
    .await
    .expect("real task lease")
    {
        job_dispatch::DeliveryClaim::Claimed(lease) => *lease,
        other => panic!("expected actual claim, got {other:?}"),
    };
    claimed
}

fn actors(count: usize) -> Vec<Actor> {
    (0..count)
        .map(|index| Actor {
            id: format!("seed-fence-{index:04}"),
            source_id: format!("synthetic:{index}"),
            name: format!("港 Harbor Union {index}"),
            subtype: "organization".into(),
            aliases: Vec::new(),
            metadata: BTreeMap::new(),
        })
        .collect()
}

async fn seed_action(repo: &Repository, job_id: &str, action: Action, request_id: &str) -> String {
    let (authority, context) = seed_context(repo).await;
    let origin = JobOrigin::new(
        &context,
        OriginSource::Native,
        request_id.into(),
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    let admission =
        InteractiveAdmission::native(authority, context, origin).expect("registered seed action");
    job_actions::perform(repo, &admission, action, job_id)
        .await
        .expect("apply seed action")
        .state
}

async fn index_status(repo: &Repository) -> ActorIndexStatus {
    let source = actor_search_outbox::observe(repo)
        .await
        .expect("source status")
        .expect("seed source");
    ActorIndexStatus {
        protocol: 1,
        deployment_id: source.deployment_id,
        source_epoch: "fixture-source".into(),
        schema_version: 1,
        analyzer_version: 1,
        tantivy_version: "0.27.0".into(),
        index_format_version: 7,
        active: Some(ActorIndexGeneration {
            generation: "g1".into(),
            committed_checkpoint: 0,
            visible_checkpoint: 0,
            source_complete: false,
            writer_epoch: 0,
        }),
        visible_documents: None,
        rebuilding: None,
        retained_generations: 0,
        retained_generation_ids: Vec::new(),
        manifest_checksum: None,
        recovery_available: false,
        limits: Default::default(),
        pressure: None,
        state: "not_built".into(),
        reason_code: None,
    }
}

async fn prepare_partial_seed_projection(
    repo: &Repository,
    status: &ActorIndexStatus,
    at: DateTime<Utc>,
) -> (
    actor_search_outbox::Lease,
    Box<actor_search_outbox::PreparedBatch>,
) {
    let first_poll = at - Duration::milliseconds(i64::from(status.limits.partial_tail_ms));
    actor_search_outbox::claim(repo, "fixture-index", first_poll)
        .await
        .expect("index claim")
        .expect("index lease");
    assert!(matches!(
        actor_search_outbox::prepare(repo, "fixture-index", status, first_poll)
            .await
            .expect("observe the partial seed's index tail"),
        actor_search_outbox::Preparation::Waiting
    ));
    let actor_search_outbox::Preparation::Batch { lease, prepared } =
        actor_search_outbox::prepare(repo, "fixture-index", status, at)
            .await
            .expect("prepare committed seed projections")
    else {
        panic!("partial seed has a committed index batch");
    };
    (lease, prepared)
}

fn reader_receipt(batch: &ActorIndexBatch) -> ActorIndexReceipt {
    ActorIndexReceipt {
        batch_id: batch.batch_id.clone(),
        checksum: batch.content_checksum().expect("batch checksum"),
        index_generation: batch.index_generation.clone(),
        committed_checkpoint: batch.through_checkpoint,
        visible_checkpoint: batch.through_checkpoint,
        writer_epoch: batch.writer_epoch,
        replayed: false,
    }
}

async fn acknowledge_seed_projection(repo: &Repository) {
    let status = index_status(repo).await;
    let at = Utc::now() + Duration::milliseconds(i64::from(status.limits.partial_tail_ms));
    let (lease, prepared) = prepare_partial_seed_projection(repo, &status, at).await;
    actor_search_outbox::acknowledge(repo, &lease, &reader_receipt(&prepared.batch), at)
        .await
        .expect("record exact reader-visible receipt");
}

#[tokio::test]
async fn captured_seed_execution_rejects_changed_owner_epoch_before_any_source_intent() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "stale").await;
    let task = claim_seed(&repo).await;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &task, &cancel)
        .await
        .expect("actual current execution");
    repo.db()
        .query("UPDATE $task SET lease_epoch+=1,lease_owner='synthetic-next-owner' RETURN NONE")
        .bind(("task", RecordId::new("task", task.id.clone())))
        .await
        .expect("adversarial lease takeover")
        .check()
        .expect("takeover statement");
    assert!(actor_catalog::seed_actors_pinned_claimed(
        &repo,
        actors(1),
        &execution,
        &cancel,
        |_| {}
    )
    .await
    .is_err());
    assert_eq!(support::count(repo.db(), "brain_actor").await, 0);
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 0);
    assert_eq!(
        support::count(repo.db(), "brain_actor_seed").await,
        0,
        "stale execution cannot acquire source ownership"
    );
}

#[tokio::test]
async fn genuine_shutdown_after_one_chunk_keeps_only_committed_partial_source_and_outbox() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "cancel_partial").await;
    let task = claim_seed(&repo).await;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &task, &cancel)
        .await
        .expect("actual execution");
    assert!(actor_catalog::seed_actors_pinned_claimed(
        &repo,
        actors(129),
        &execution,
        &cancel,
        |progress| {
            if progress.processed == 128 {
                cancel.store(true, Ordering::Release);
            }
        }
    )
    .await
    .is_err());
    assert_eq!(support::count(repo.db(), "brain_actor").await, 128);
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 128);
    let mut response=repo.db().query("SELECT status,processed,total FROM ONLY brain_actor_seed:catalog;SELECT VALUE closed FROM actor_search_cause;SELECT VALUE partial_source FROM actor_search_cause;").await.expect("partial receipts").check().expect("receipt statements");
    let source: Option<setup_jobs::SeedObservation> = response.take(0).expect("source receipt");
    let source = source.expect("committed source receipt");
    assert_eq!(source.status, "failed");
    assert_eq!((source.processed, source.total), (128, 129));
    assert_eq!(
        response.take::<Vec<bool>>(1).expect("closed causal range"),
        [true]
    );
    assert_eq!(
        response
            .take::<Vec<bool>>(2)
            .expect("partial causal receipt"),
        [true]
    );
    assert!(actor_catalog::seed_actors_pinned_claimed(
        &repo,
        actors(1),
        &execution,
        &cancel,
        |_| {}
    )
    .await
    .is_err());
    assert_eq!(
        support::count(repo.db(), "actor_search_event").await,
        128,
        "shutdown cannot publish a following chunk"
    );
}

#[tokio::test]
async fn database_cancellation_and_expired_claim_cannot_publish_even_with_unset_local_flag() {
    let Some(server) = support::Server::start() else {
        return;
    };
    for (name, statement) in [
        (
            "cancelled",
            "UPDATE $job SET cancel_requested=true RETURN NONE",
        ),
        (
            "expired",
            "UPDATE $task SET lease_until=time::now()-1s RETURN NONE",
        ),
    ] {
        let repo = server.repo("seed_execution", name).await;
        let task = claim_seed(&repo).await;
        let cancel = AtomicBool::new(false);
        let execution = actor_catalog::SeedExecution::from_claimed(&repo, &task, &cancel)
            .await
            .expect("original actual lease");
        repo.db()
            .query(statement)
            .bind(("job", RecordId::new("job", task.job_id.clone())))
            .bind(("task", RecordId::new("task", task.id.clone())))
            .await
            .expect("revoked fixture authority")
            .check()
            .expect("revocation statement");
        assert!(actor_catalog::seed_actors_pinned_claimed(
            &repo,
            actors(1),
            &execution,
            &cancel,
            |_| {}
        )
        .await
        .is_err());
        assert_eq!(support::count(repo.db(), "brain_actor").await, 0);
        assert_eq!(support::count(repo.db(), "actor_search_event").await, 0);
    }
}

#[tokio::test]
async fn streamed_claimed_imports_merge_selected_identities_and_keep_other_actors() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "stream_merge").await;
    let cancel = AtomicBool::new(false);
    let first = claim_seed_dataset(&repo, "first", 'a').await;
    assert!(matches!(
        submit_embedded_seed(&repo, "active", 'a').await,
        Err(tx::TxError::Abort(code)) if code == "setup:resource_busy"
    ));

    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &first.task, &cancel)
        .await
        .expect("first actual execution");
    let mut initial = actors(2);
    initial[0].aliases = (0..258)
        .map(|index| format!("Historical Harbor Alias {index}"))
        .collect();
    initial[0].metadata = (0..40)
        .map(|index| (format!("field-{index}"), "retained source value".repeat(4)))
        .collect();
    let original = initial[0].clone();
    let first_progress = actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        futures_util::stream::iter([Ok(initial)]),
        &execution,
        &cancel,
        |_| {},
    )
    .await
    .expect("first streamed import");
    assert!(first_progress.complete);
    setup_jobs::record_result(
        &repo,
        &first.task,
        &serde_json::json!({
            "operation": "actor_seed",
            "dataset_sha256": "a".repeat(64),
            "processed": first_progress.processed,
            "total": first_progress.total,
            "database_seeded": first_progress.complete,
        }),
    )
    .await
    .expect("live-fenced result from actual imported actors");

    assert_eq!(
        support::count(repo.db(), "brain_actor_alias").await,
        260,
        "all 258 explicit aliases and both canonical names persist"
    );
    assert!(matches!(
        job_dispatch::finish_delivery(
            repo.db(),
            &first,
            job_dispatch::DeliveryOutcome::Complete {
                result_ref: "synthetic-first-seed"
            },
            Utc::now()
        )
        .await
        .expect("first task completes"),
        job_dispatch::DeliveryFinish::Completed
    ));
    let second = claim_seed_dataset(&repo, "second", 'c').await;
    let second_execution = actor_catalog::SeedExecution::from_claimed(&repo, &second.task, &cancel)
        .await
        .expect("new exact claimed dataset");
    let mut selected = actors(3);
    selected[0].name = "Updated Harbor Union".into();
    selected[0]
        .metadata
        .insert("updated".into(), "new selected source".into());
    let updated = selected[0].clone();
    let added = selected.pop().expect("third actor");
    actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        futures_util::stream::iter([Ok(vec![updated.clone(), added.clone()])]),
        &second_execution,
        &cancel,
        |_| {},
    )
    .await
    .expect("new CSV merges selected IDs");
    assert_eq!(
        support::count(repo.db(), "brain_actor").await,
        3,
        "absent identities are retained"
    );
    let mut rows = repo.db().query("SELECT VALUE catalog_json FROM brain_actor ORDER BY id; RETURN (SELECT VALUE fingerprint FROM ONLY brain_actor_seed:catalog);")
        .await.expect("merged catalog").check().expect("catalog statements");
    let catalog: Vec<String> = rows.take(0).expect("catalog JSON");
    let catalog: Vec<Actor> = catalog
        .iter()
        .map(|value| serde_json::from_str(value).expect("typed actor"))
        .collect();
    assert_eq!(
        catalog.iter().find(|actor| actor.id == updated.id),
        Some(&updated)
    );
    assert_eq!(
        catalog.iter().find(|actor| actor.id == added.id),
        Some(&added)
    );
    assert_eq!(
        catalog.iter().find(|actor| actor.id == "seed-fence-0001"),
        Some(&actors(2)[1])
    );
    assert_eq!(
        rows.take::<Option<String>>(1)
            .expect("latest import fingerprint"),
        Some("c".repeat(64))
    );
    assert_eq!(original.aliases.len(), 258);
    assert_eq!(
        support::count(repo.db(), "brain_actor_alias").await,
        262,
        "additive import preserves existing aliases and adds current names"
    );
    job_dispatch::finish_delivery(
        repo.db(),
        &second,
        job_dispatch::DeliveryOutcome::Complete {
            result_ref: "synthetic-second-seed",
        },
        Utc::now(),
    )
    .await
    .expect("second task completes");
    let events = support::count(repo.db(), "actor_search_event").await;
    let jobs = support::count(repo.db(), "job").await;
    assert_eq!(support::count(repo.db(), "setup_completed_input").await, 1);
    repo.db()
        .query("DELETE setup_completed_input")
        .await
        .expect("model a pre-upgrade database without content markers")
        .check()
        .expect("remove synthetic marker");
    let legacy = submit_embedded_seed(&repo, "legacy", 'a')
        .await
        .expect("verified legacy completion reuse");
    assert!(legacy.already_completed && legacy.job_id.is_empty());
    assert_eq!(support::count(repo.db(), "setup_completed_input").await, 1);

    repo.db()
        .query("DELETE $setup; DELETE setup_dataset_pin WHERE job_id=$job; DELETE $staged;")
        .bind((
            "setup",
            RecordId::new("setup_operation", first.task.job_id.clone()),
        ))
        .bind(("job", first.task.job_id.clone()))
        .bind((
            "staged",
            RecordId::new("setup_dataset", "dataset-seed-execution-first"),
        ))
        .await
        .expect("remove old job result and upload metadata to model retention")
        .check()
        .expect("retention statements");
    let old_source = submit_embedded_seed(&repo, "retained", 'a')
        .await
        .expect("verified retained completion reuse");
    assert!(old_source.already_completed && old_source.reused && old_source.job_id.is_empty());
    let current_source = submit_embedded_seed(&repo, "current", 'c')
        .await
        .expect("verified current completion reuse");
    assert!(current_source.already_completed && current_source.job_id.is_empty());
    assert_eq!(support::count(repo.db(), "job").await, jobs);
    assert_eq!(
        support::count(repo.db(), "actor_search_event").await,
        events
    );

    assert!(
        actor_catalog::seed_actors_stream_claimed(
            &repo,
            1,
            futures_util::stream::iter([Ok(vec![updated])]),
            &second_execution,
            &cancel,
            |_| {}
        )
        .await
        .is_err(),
        "completed task cannot replay source writes"
    );
    assert_eq!(
        support::count(repo.db(), "actor_search_event").await,
        events
    );
}

#[tokio::test]
async fn pressure_retry_reopens_and_resumes_only_uncommitted_rows() {
    let Some(mut server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "stream_error").await;
    let first = claim_seed_dataset(&repo, "pressure", 'b').await;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &first.task, &cancel)
        .await
        .expect("actual execution");
    let batches = futures_util::stream::iter([
        Ok(actors(1)),
        Err(anyhow::anyhow!("worker_memory_pressure")),
    ]);
    let failure =
        actor_catalog::seed_actors_stream_claimed(&repo, 2, batches, &execution, &cancel, |_| {})
            .await
            .expect_err("injected memory pressure stops before any second write");
    assert_eq!(failure.to_string(), "worker_memory_pressure");
    assert_eq!(support::count(repo.db(), "brain_actor").await, 1);
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 1);
    repo.db()
        .query("UPDATE actor_search_control:catalog SET backfill_complete=true RETURN NONE")
        .await
        .expect("configure the initial empty-index fixture")
        .check()
        .expect("finish fixture backfill");
    assert!(actor_search_outbox::defer_initial_seed_index(&repo, 2)
        .await
        .expect("defer while the seed is active and the outbox has headroom"));
    assert!(!actor_search_outbox::defer_initial_seed_index(&repo, 1)
        .await
        .expect("the writer can drain under outbox pressure"));
    let checkpoint = setup_jobs::actor_seed_checkpoint(&repo, &first.task.job_id, &"b".repeat(64))
        .await
        .expect("committed checkpoint")
        .expect("exact lease's source");
    assert_eq!(
        (
            checkpoint.status.as_str(),
            checkpoint.processed,
            checkpoint.total
        ),
        ("failed", 1, 2)
    );
    assert_eq!(
        job_dispatch::finish_delivery(
            repo.db(),
            &first,
            job_dispatch::DeliveryOutcome::Retry {
                reason: "setup_worker_memory_pressure",
                delay_secs: 0,
            },
            Utc::now(),
        )
        .await
        .expect("bounded delivery retry"),
        job_dispatch::DeliveryFinish::Requeued,
    );

    drop(repo);
    server.restart();
    let repo = server.repo("seed_execution", "stream_error").await;
    let resumed = claim_ready_seed(&repo, "after-pressure").await;
    assert_eq!(resumed.task.job_id, first.task.job_id);
    assert!(resumed.task.lease_epoch > first.task.lease_epoch);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &resumed.task, &cancel)
        .await
        .expect("new delivery execution");
    // Revalidation can produce different batch boundaries for the same bytes.
    // The committed prefix ends inside the new first batch.
    let initial_progress = std::cell::Cell::new(None);
    let result = actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        futures_util::stream::iter([Ok(actors(2))]),
        &execution,
        &cancel,
        |progress| {
            if initial_progress.get().is_none() {
                initial_progress.set(Some(progress.processed));
            }
        },
    )
    .await
    .expect("resume from exact committed prefix");
    assert_eq!(initial_progress.get(), Some(1));
    assert!(result.complete);
    assert_eq!(result.processed, 2);
    assert_eq!(support::count(repo.db(), "brain_actor").await, 2);
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 2);
    let mut revisions = repo
        .db()
        .query("SELECT VALUE revision FROM brain_actor ORDER BY id")
        .await
        .expect("query canonical actor revisions")
        .check()
        .expect("revision query");
    assert_eq!(
        revisions.take::<Vec<i64>>(0).expect("actor revisions"),
        [1, 1],
        "the resumed seed never writes the committed actor a second time"
    );
}

#[tokio::test]
async fn stop_fences_live_seed_and_resume_after_restart_skips_its_committed_prefix() {
    let Some(mut server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "paused_cursor").await;
    let first = claim_seed_dataset(&repo, "pause", 'b').await;
    let job_id = &first.task.job_id;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &first.task, &cancel)
        .await
        .expect("original seed claim");
    let committed = Notify::new();
    let continue_worker = Notify::new();
    let batches =
        futures_util::stream::iter([Ok(actors(1))]).chain(futures_util::stream::once(async {
            continue_worker.notified().await;
            Ok(actors(2).split_off(1))
        }));
    let mut work = Box::pin(actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        batches,
        &execution,
        &cancel,
        |progress| {
            if progress.processed == 1 {
                committed.notify_one();
            }
        },
    ));
    tokio::select! {
        _ = committed.notified() => {}
        result = &mut work => panic!("seed finished without reaching the pause boundary: {result:?}"),
    }
    let (authority, context) = seed_context(&repo).await;
    let available = job_actions::availability(
        &repo,
        authority.scope_id(),
        &context,
        std::slice::from_ref(job_id),
    )
    .await
    .expect("live seed capabilities");
    assert!(available[0].can_stop && available[0].stop_pauses);
    assert_eq!(
        seed_action(&repo, job_id, Action::Stop, "stop-seed").await,
        "paused"
    );
    continue_worker.notify_one();
    assert!(
        work.as_mut().await.is_err(),
        "the fenced worker cannot publish its next batch"
    );
    drop(work);
    assert!(
        !cancel.load(Ordering::Acquire),
        "database fencing works before local cancellation"
    );
    assert_eq!(support::count(repo.db(), "brain_actor").await, 1);
    let checkpoint = setup_jobs::actor_seed_checkpoint(&repo, job_id, &"b".repeat(64))
        .await
        .expect("read paused cursor")
        .expect("the pause preserves its source");
    assert_eq!(
        (
            checkpoint.status.as_str(),
            checkpoint.processed,
            checkpoint.total
        ),
        ("paused", 1, 2)
    );
    assert!(
        !job_dispatch::renew_delivery(repo.db(), &first, 300, Utc::now())
            .await
            .expect("stale renewal rejected")
    );
    assert!(job_dispatch::claim_ready(
        repo.db(),
        setup_jobs::SEED_POOL,
        "fixture-relay",
        Utc::now()
    )
    .await
    .expect("paused relay state")
    .is_none());

    acknowledge_seed_projection(&repo).await;
    let mut jobs = repo
        .db()
        .query("SELECT VALUE state FROM job WHERE operation='index_actor_catalog';")
        .await
        .expect("read completed index child")
        .check()
        .expect("index state query");
    assert_eq!(
        jobs.take::<Vec<String>>(0).expect("index child state"),
        ["completed"]
    );
    assert_eq!(
        setup_jobs::active_actor_seed_state(&repo)
            .await
            .unwrap()
            .as_deref(),
        Some("paused")
    );

    drop(repo);
    server.restart();
    let repo = server.repo("seed_execution", "paused_cursor").await;
    assert_eq!(
        setup_jobs::active_actor_seed_state(&repo)
            .await
            .unwrap()
            .as_deref(),
        Some("paused")
    );
    assert!(matches!(
        submit_embedded_seed(&repo, "while-paused", 'b').await,
        Err(tx::TxError::Abort(code)) if code == "setup:resource_busy"
    ));
    assert_eq!(
        seed_action(&repo, job_id, Action::Resume, "resume-seed").await,
        "queued"
    );
    let resumed = claim_ready_seed(&repo, "resumed-pause").await;
    assert_eq!(resumed.task.id, first.task.id);
    assert!(resumed.task.lease_epoch > first.task.lease_epoch);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &resumed.task, &cancel)
        .await
        .expect("replacement seed claim");
    let first_report = std::cell::Cell::new(None);
    let result = actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        futures_util::stream::iter([Ok(actors(2))]),
        &execution,
        &cancel,
        |progress| {
            if first_report.get().is_none() {
                first_report.set(Some(progress.processed));
            }
        },
    )
    .await
    .expect("resumed seed completes");
    assert_eq!(first_report.get(), Some(1));
    assert!(result.complete);
    let mut revisions = repo
        .db()
        .query("SELECT VALUE revision FROM brain_actor ORDER BY id")
        .await
        .expect("read seed revisions")
        .check()
        .expect("revision query");
    assert_eq!(
        revisions
            .take::<Vec<i64>>(0)
            .expect("output actor revisions"),
        [1, 1]
    );
}

#[tokio::test]
async fn resumed_seed_failing_before_its_source_lease_reports_failed_and_retries_from_cursor() {
    failed_resume_retries_from_cursor("failed_resume", false).await;
}

#[tokio::test]
async fn startup_repair_fails_the_paused_cursor_of_a_job_an_older_build_left_failed() {
    failed_resume_retries_from_cursor("failed_resume_upgrade", true).await;
}

#[tokio::test]
async fn recovery_skips_failed_seed_history_without_a_paused_receipt() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let db = server
        .raw_root("seed_execution", "recovery_without_paused_receipt")
        .await;
    // This history row matches the old failed-task query but cannot be
    // projected as a job ID. Recovery must not read it for an idle catalog.
    db.query(
        "DEFINE TABLE brain_actor_seed SCHEMALESS;
         DEFINE TABLE setup_resource SCHEMALESS;
         DEFINE TABLE task SCHEMALESS;
         CREATE task:history SET pool=$pool,state='failed',job={state:'failed'} RETURN NONE;",
    )
    .bind(("pool", setup_jobs::SEED_POOL))
    .await
    .expect("write isolated failed history")
    .check()
    .expect("create failed history sentinel");
    assert_eq!(
        job_dispatch::recover_expired(&db, setup_jobs::SEED_POOL, Utc::now())
            .await
            .expect("recovery ignores failed history without a paused receipt"),
        0
    );
}

/// `older_build` restores the pair an older build persisted: a Failed job that
/// still owns a `paused` cursor, which only the recovery sweep can repair.
async fn failed_resume_retries_from_cursor(name: &str, older_build: bool) {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", name).await;
    let first = claim_seed_dataset(&repo, "failed-resume", 'b').await;
    let job_id = &first.task.job_id;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &first.task, &cancel)
        .await
        .expect("original seed claim");
    let committed = Notify::new();
    let continue_worker = Notify::new();
    let batches =
        futures_util::stream::iter([Ok(actors(1))]).chain(futures_util::stream::once(async {
            continue_worker.notified().await;
            Ok(actors(2).split_off(1))
        }));
    let mut work = Box::pin(actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        batches,
        &execution,
        &cancel,
        |progress| {
            if progress.processed == 1 {
                committed.notify_one();
            }
        },
    ));
    tokio::select! {
        _ = committed.notified() => {}
        result = &mut work => panic!("seed finished without reaching the pause boundary: {result:?}"),
    }
    assert_eq!(
        seed_action(&repo, job_id, Action::Stop, "stop-before-failed-resume").await,
        "paused"
    );
    continue_worker.notify_one();
    assert!(work.as_mut().await.is_err(), "the paused worker is fenced");
    drop(work);
    acknowledge_seed_projection(&repo).await;
    assert_eq!(
        seed_action(&repo, job_id, Action::Resume, "resume-then-fail").await,
        "queued"
    );

    // The resumed attempt fails while validating the dataset, before it takes
    // the source lease, exactly as a parser or admission budget does.
    let resumed = claim_ready_seed(&repo, "resume-then-fail").await;
    assert_eq!(
        job_dispatch::finish_delivery(
            repo.db(),
            &resumed,
            job_dispatch::DeliveryOutcome::Failed {
                reason: "setup_dataset_resource_budget",
            },
            Utc::now(),
        )
        .await
        .expect("record the terminal attempt failure"),
        job_dispatch::DeliveryFinish::Failed
    );
    if older_build {
        let mut response = repo
            .db()
            .query(
                "SELECT VALUE job_id FROM ONLY setup_resource:actor_catalog;
                 UPDATE brain_actor_seed:catalog SET status='paused' RETURN NONE;",
            )
            .await
            .expect("restore the older build's paused cursor")
            .check()
            .expect("paused cursor written");
        assert_eq!(
            response
                .take::<Option<String>>(0)
                .expect("read the seed slot")
                .as_ref(),
            Some(job_id),
            "the terminal failure retained the paused job's durable seed slot"
        );
        assert_eq!(
            setup_jobs::active_actor_seed_state(&repo).await.unwrap(),
            Some("paused".to_owned()),
            "before the repair health reads the stale pause"
        );
        for _ in 0..2 {
            // The sweep is idempotent: a second pass finds nothing to repair.
            job_dispatch::recover_expired(repo.db(), setup_jobs::SEED_POOL, Utc::now())
                .await
                .expect("startup recovery sweep");
        }
    }
    let checkpoint = setup_jobs::actor_seed_checkpoint(&repo, job_id, &"b".repeat(64))
        .await
        .expect("read failed cursor")
        .expect("the failure keeps the committed cursor");
    assert_eq!(
        (
            checkpoint.status.as_str(),
            checkpoint.processed,
            checkpoint.total
        ),
        ("failed", 1, 2)
    );
    assert_eq!(
        setup_jobs::active_actor_seed_state(&repo).await.unwrap(),
        None,
        "health no longer reports a pause for a failed job"
    );

    let (authority, context) = seed_context(&repo).await;
    let available = job_actions::availability(
        &repo,
        authority.scope_id(),
        &context,
        std::slice::from_ref(job_id),
    )
    .await
    .expect("failed seed action availability");
    assert!(available[0].can_retry, "the failed resume can be retried");
    assert_eq!(
        seed_action(&repo, job_id, Action::Retry, "retry-failed-resume").await,
        "queued"
    );
    let retried = claim_ready_seed(&repo, "retry-failed-resume").await;
    assert_eq!(retried.task.id, first.task.id);
    assert!(retried.task.lease_epoch > resumed.task.lease_epoch);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &retried.task, &cancel)
        .await
        .expect("retried seed claim");
    let first_report = std::cell::Cell::new(None);
    let result = actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        futures_util::stream::iter([Ok(actors(2))]),
        &execution,
        &cancel,
        |progress| {
            if first_report.get().is_none() {
                first_report.set(Some(progress.processed));
            }
        },
    )
    .await
    .expect("retried seed completes");
    assert_eq!(first_report.get(), Some(1), "Retry resumes from the cursor");
    assert!(result.complete);
    assert_eq!(support::count(repo.db(), "brain_actor").await, 2);
}

#[tokio::test]
async fn cancelled_seed_retention_does_not_strand_prepared_index_receipts() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "index_job_retention").await;
    let delivery = claim_seed_dataset(&repo, "retention", 'b').await;
    let job_id = &delivery.task.job_id;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &delivery.task, &cancel)
        .await
        .expect("seed claim");
    let committed = Notify::new();
    let release_second = Notify::new();
    let batches = futures_util::stream::iter([Ok(actors(1))])
        .chain(futures_util::stream::once(async {
            release_second.notified().await;
            Ok(actors(2).split_off(1))
        }))
        .chain(futures_util::stream::pending());
    let mut work = Box::pin(actor_catalog::seed_actors_stream_claimed(
        &repo,
        3,
        batches,
        &execution,
        &cancel,
        |progress| {
            if progress.processed > 0 {
                committed.notify_one();
            }
        },
    ));
    tokio::select! {
        _ = committed.notified() => {}
        result = &mut work => panic!("seed ended before committing the first batch: {result:?}"),
    }

    let mut persisted_causes = repo
        .db()
        .query("SELECT VALUE cause_job FROM actor_search_event ORDER BY sequence;")
        .await
        .expect("read persisted outbox causes")
        .check()
        .expect("outbox cause query");
    let event_causes: Vec<Option<String>> = persisted_causes.take(0).expect("event causes");
    assert_eq!(event_causes.len(), 1);
    let persisted_index_job = event_causes[0]
        .as_deref()
        .expect("committed batch must persist an actor_search_event.cause_job")
        .to_owned();
    #[derive(SurrealValue)]
    struct IndexChildRow {
        operation: String,
        root_id: String,
    }
    let mut child_check = repo
        .db()
        .query(
            "SELECT operation, record::id(root) AS root_id FROM ONLY $job;
             RETURN record::exists($cause);",
        )
        .bind(("job", RecordId::new("job", persisted_index_job.clone())))
        .bind((
            "cause",
            RecordId::new("actor_search_cause", persisted_index_job.clone()),
        ))
        .await
        .expect("read index child job and cause")
        .check()
        .expect("index child check statements");
    let child_row: IndexChildRow = child_check
        .take::<Option<IndexChildRow>>(0)
        .expect("index child row")
        .expect("persisted cause_job must resolve to a job row");
    assert_eq!(child_row.operation, "index_actor_catalog");
    assert_eq!(child_row.root_id, *job_id);
    assert_eq!(
        child_check.take::<Option<bool>>(1).expect("cause exists"),
        Some(true),
        "persisted cause_job must have an existing actor_search_cause row"
    );

    // Position the index poll just before the synthetic sweep so the reader
    // can acknowledge after retention with the same valid index lease.
    let sweep_at = Utc::now() + Duration::hours(jobs::EXECUTION_WINDOW_HOURS + 1);
    let mut status = index_status(&repo).await;
    let (lease, prepared) = prepare_partial_seed_projection(&repo, &status, sweep_at).await;
    let first_receipt = reader_receipt(&prepared.batch);
    assert_eq!(prepared.cause_counts.len(), 1);
    let index_job = prepared.cause_counts.keys().next().expect("index child");
    assert_eq!(index_job, &persisted_index_job);
    let drain = actor_search_outbox::seed_drain_causes(&repo, &prepared)
        .await
        .expect("locate the committed page's resource family");
    assert_eq!(drain.len(), 1);
    assert_eq!(
        (
            &drain[0].root_id,
            &drain[0].seed_job_id,
            &drain[0].index_job_id
        ),
        (job_id, job_id, index_job)
    );

    release_second.notify_one();
    tokio::select! {
        _ = committed.notified() => {}
        result = &mut work => panic!("seed ended before committing the later batch: {result:?}"),
    }
    assert_eq!(
        seed_action(&repo, job_id, Action::Stop, "retention-stop").await,
        "paused"
    );
    assert_eq!(
        seed_action(&repo, job_id, Action::Cancel, "retention-cancel").await,
        "cancelled"
    );
    drop(work);
    assert_eq!(
        jobs::cleanup_batch(repo.db(), sweep_at)
            .await
            .expect("sweep the expired job tree")
            .value
            .jobs,
        1
    );

    let assert_history_absent = || async {
        let mut response = repo
            .db()
            .query(
                "RETURN record::exists($seed) OR record::exists($index);
                 RETURN count(SELECT VALUE id FROM job_event WHERE job_id IN $jobs);",
            )
            .bind(("seed", RecordId::new("job", job_id.to_owned())))
            .bind(("index", RecordId::new("job", index_job.to_owned())))
            .bind(("jobs", vec![job_id.to_owned(), index_job.to_owned()]))
            .await
            .expect("read retired seed history")
            .check()
            .expect("history query");
        assert_eq!(response.take::<Option<bool>>(0).unwrap(), Some(false));
        assert_eq!(response.take::<Option<i64>>(1).unwrap(), Some(0));
    };
    assert_history_absent().await;
    actor_search_outbox::acknowledge(&repo, &lease, &first_receipt, sweep_at)
        .await
        .expect("the prepared receipt survives source history retention");
    let source = actor_search_outbox::observe(&repo).await.unwrap().unwrap();
    assert_eq!(
        source.acknowledged_sequence as u64,
        first_receipt.visible_checkpoint
    );
    assert!(source.next_sequence > source.acknowledged_sequence);

    let active = status.active.as_mut().expect("serving index generation");
    active.committed_checkpoint = first_receipt.committed_checkpoint;
    active.visible_checkpoint = first_receipt.visible_checkpoint;
    active.writer_epoch = first_receipt.writer_epoch;
    let later = sweep_at
        + Duration::milliseconds(i64::from(status.limits.min_start_ms))
        + Duration::milliseconds(i64::from(status.limits.partial_tail_ms));
    let (lease, next) = prepare_partial_seed_projection(&repo, &status, later).await;
    assert_eq!(next.batch.from_checkpoint, first_receipt.visible_checkpoint);
    assert_eq!(next.batch.mutations.len(), 1);
    assert_eq!(next.batch.mutations[0].actor_id, "seed-fence-0001");
    actor_search_outbox::acknowledge(&repo, &lease, &reader_receipt(&next.batch), later)
        .await
        .expect("acknowledge the later actor from the same cancelled seed");
    let source = actor_search_outbox::observe(&repo).await.unwrap().unwrap();
    assert_eq!(
        source.acknowledged_sequence as u64,
        next.batch.through_checkpoint
    );
    assert_eq!(source.acknowledged_sequence, source.next_sequence);
    assert_history_absent().await;
}

#[tokio::test]
async fn manual_retry_after_lease_expiry_preserves_seed_and_index_progress() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "expired_manual_retry").await;
    let first = claim_seed_dataset(&repo, "expire", 'b').await;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &first.task, &cancel)
        .await
        .expect("actual execution");
    let batches = futures_util::stream::iter([
        Ok(actors(1)),
        Err(anyhow::anyhow!("fixture_stops_after_commit")),
    ]);
    actor_catalog::seed_actors_stream_claimed(&repo, 2, batches, &execution, &cancel, |_| {})
        .await
        .expect_err("leave one committed batch and its index child");
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 1);

    // Simulate the last allowed recovery with the real reaper transition.
    repo.db()
        .query("UPDATE $task SET lease_until=time::now()-1s,recoveries=$recoveries RETURN NONE")
        .bind(("task", RecordId::new("task", first.task.id.clone())))
        .bind(("recoveries", MAX_WORKER_RECOVERIES - 1))
        .await
        .expect("expire worker lease")
        .check()
        .expect("expiry statement");
    assert_eq!(
        job_dispatch::recover_expired(repo.db(), setup_jobs::SEED_POOL, Utc::now())
            .await
            .expect("reap expired task"),
        1
    );

    let job_id = &first.task.job_id;
    let (authority, context) = seed_context(&repo).await;
    let available = job_actions::availability(
        &repo,
        authority.scope_id(),
        &context,
        std::slice::from_ref(job_id),
    )
    .await
    .expect("failed job action availability");
    assert!(
        available[0].can_retry,
        "the original seed has a tracked index child"
    );
    let origin = JobOrigin::new(
        &context,
        OriginSource::Native,
        "retry-expired-seed".into(),
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    let admission =
        InteractiveAdmission::native(authority, context, origin).expect("registered retry action");
    let receipt = job_actions::perform(&repo, &admission, Action::Retry, job_id)
        .await
        .expect("retry the original seed");
    assert_eq!(receipt.job_id, *job_id);
    assert_eq!(receipt.state, "queued");
    assert_eq!(
        job_actions::perform(&repo, &admission, Action::Retry, job_id)
            .await
            .expect("retry replay"),
        receipt
    );

    let resumed = claim_ready_seed(&repo, "after-expiry").await;
    assert_eq!(resumed.task.id, first.task.id);
    assert!(resumed.task.lease_epoch > first.task.lease_epoch);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &resumed.task, &cancel)
        .await
        .expect("execution under the new lease");
    // Resume through the worker's bounded streaming path. The committed
    // prefix ends inside the first batch returned by the revalidated source.
    let initial_progress = std::cell::Cell::new(None);
    let result = actor_catalog::seed_actors_stream_claimed(
        &repo,
        2,
        futures_util::stream::iter([Ok(actors(2))]),
        &execution,
        &cancel,
        |progress| {
            if initial_progress.get().is_none() {
                initial_progress.set(Some(progress.processed));
            }
        },
    )
    .await
    .expect("resume from the original checkpoint");
    assert_eq!(initial_progress.get(), Some(1));
    assert!(result.complete);
    assert_eq!(result.processed, 2);
    assert_eq!(support::count(repo.db(), "brain_actor").await, 2);
    assert_eq!(
        support::count(repo.db(), "actor_search_event").await,
        2,
        "the index still has one source event per committed actor"
    );
}

#[tokio::test]
async fn missing_parent_job_and_missing_search_cause_fail_strictly() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("seed_execution", "missing_cause_strict").await;
    let delivery = claim_seed_dataset(&repo, "missing-cause", 'c').await;
    let cancel = AtomicBool::new(false);
    let execution = actor_catalog::SeedExecution::from_claimed(&repo, &delivery.task, &cancel)
        .await
        .expect("actual seed claim");
    actor_catalog::seed_actors_pinned_claimed(&repo, actors(1), &execution, &cancel, |_| {})
        .await
        .expect("commit one actor and its index cause");

    let missing_parent = actor_search_outbox::SourceCause {
        parent_job: "nonexistent-parent-job".into(),
        operation_id: "missing-parent-op".into(),
    };
    let enqueue_err = tx::run_tx(repo.db(), tx::RetryPolicy::default(), |transaction| {
        let cause = &missing_parent;
        let actor_ids = vec!["seed-fence-0000".to_owned()];
        async move {
            actor_search_outbox::enqueue_actors_in(
                &transaction,
                &actor_ids,
                Some(cause),
                Utc::now(),
            )
            .await
        }
    })
    .await
    .expect_err("enqueueing with a nonexistent parent job must fail");
    assert!(
        matches!(&enqueue_err, tx::TxError::Abort(code) if code == "actor_index_job_missing"),
        "expected actor_index_job_missing, got {enqueue_err:?}"
    );

    let mut causes_response = repo
        .db()
        .query("SELECT VALUE cause_job FROM actor_search_event ORDER BY sequence;")
        .await
        .expect("read seeded outbox cause")
        .check()
        .expect("outbox cause query");
    let causes: Vec<Option<String>> = causes_response.take(0).expect("cause list");
    assert_eq!(causes.len(), 1);
    let cause_id = causes[0]
        .as_deref()
        .expect("seeded event must persist a cause_job")
        .to_owned();

    // Remove the actor_search_cause row while job history still exists.
    repo.db()
        .query("DELETE $cause RETURN NONE;")
        .bind((
            "cause",
            RecordId::new("actor_search_cause", cause_id.clone()),
        ))
        .await
        .expect("delete actor_search_cause row")
        .check()
        .expect("delete cause statement");

    let status = index_status(&repo).await;
    let at = Utc::now();
    actor_search_outbox::claim(&repo, "fixture-index", at)
        .await
        .expect("claim index lease")
        .expect("index lease");
    let missing_with_job = actor_search_outbox::prepare(&repo, "fixture-index", &status, at)
        .await
        .expect_err("prepare must reject outbox event with missing actor_search_cause");
    assert!(
        matches!(&missing_with_job, tx::TxError::Abort(code) if code == "actor_index_cause_missing"),
        "expected actor_index_cause_missing with job present, got {missing_with_job:?}"
    );

    // Also remove the child job row so !guard_job_history_in takes the retired-history branch.
    repo.db()
        .query("DELETE $job RETURN NONE;")
        .bind(("job", RecordId::new("job", cause_id)))
        .await
        .expect("delete child job row")
        .check()
        .expect("delete child job statement");

    let missing_without_job = actor_search_outbox::prepare(&repo, "fixture-index", &status, at)
        .await
        .expect_err("prepare must reject missing actor_search_cause when job history is absent");
    assert!(
        matches!(&missing_without_job, tx::TxError::Abort(code) if code == "actor_index_cause_missing"),
        "expected actor_index_cause_missing with job absent, got {missing_without_job:?}"
    );
}
