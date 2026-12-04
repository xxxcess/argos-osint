//! Canonical DB shadow scan/catch-up/restart fences; engine disk semantics have
//! separate real Tantivy tests. Receipts here model that authenticated boundary.
#![cfg(feature = "surreal")]

mod support;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use argos_osint_core::actor_catalog::Actor;
use argos_osint_core::storage::actor_catalog;
use argos_osint_core::storage::actor_search_outbox as index;
use argos_osint_core::storage::bootstrap;
use argos_osint_core::storage::connect_registry;
use argos_osint_core::storage::connect_registry::RegistryAuthority;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::memory;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::setup_jobs;
use argos_osint_core::storage::tx;
use chrono::Duration;
use chrono::Utc;
use fleetworks_contracts::actor_index::ActorIndexBatch;
use fleetworks_contracts::actor_index::ActorIndexGeneration;
use fleetworks_contracts::actor_index::ActorIndexPressure;
use fleetworks_contracts::actor_index::ActorIndexReceipt;
use fleetworks_contracts::actor_index::ActorIndexStatus;
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::context::JobOrigin;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::OriginSource;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::MaintenanceReceipt;
use fleetworks_contracts::readiness::MaintenanceRequest;

async fn rebuild_context(repo: &Repository) -> (RegistryAuthority, RegisteredContext) {
    let authority =
        RegistryAuthority::new("synthetic-scope", "synthetic-native", "synthetic-epoch")
            .expect("bounded authority");
    let registration = connect_registry::ensure(
        repo,
        &authority,
        &RegistrationEnsureRequest::new(
            "ensure-shadow".into(),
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

async fn embedded_rebuild(
    repo: &Repository,
    status: Option<&ActorIndexStatus>,
    key: &str,
) -> Result<MaintenanceReceipt, tx::TxError> {
    let (authority, context) = rebuild_context(repo).await;
    let request = MaintenanceRequest::for_reindex(key.into(), MutationContext::new(&context))
        .expect("bounded new request");
    let origin = JobOrigin::new(
        &context,
        OriginSource::Native,
        key.into(),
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
                MaintenanceOperation::ReindexActors,
                request,
                status,
            )
            .await
        }
    })
    .await
    .map(|committed| committed.value)
}

async fn configured_index(repo: &Repository) -> ActorIndexStatus {
    argos_osint_core::storage::bootstrap::ensure_network_identity(repo.db())
        .await
        .expect("actual deployment bootstrap");
    connect_registry::initialize_control(repo.db())
        .await
        .expect("registry bootstrap");
    job_dispatch::ensure_queue_transport(repo.db(), setup_jobs::REINDEX_POOL)
        .await
        .expect("real transport policy");
    job_dispatch::enable_pool(repo.db(), setup_jobs::REINDEX_POOL)
        .await
        .expect("configured fixture consumer");
    setup_jobs::enable_operation(repo.db(), MaintenanceOperation::ReindexActors, true)
        .await
        .expect("explicit operation");
    let mut response = repo
        .db()
        .query("SELECT VALUE instance_id FROM ONLY storage_meta:identity")
        .await
        .expect("identity")
        .check()
        .expect("identity statement");
    let deployment: Option<String> = response.take(0).expect("identity decode");
    ActorIndexStatus {
        protocol: 1,
        deployment_id: deployment.expect("production identity"),
        source_epoch: "synthetic-disk-source".into(),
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
        manifest_checksum: Some("a".repeat(64)),
        recovery_available: false,
        limits: Default::default(),
        pressure: Some(ActorIndexPressure {
            resident_bytes: Some(64 * 1024 * 1024),
            disk_free_bytes: Some(1024 * 1024 * 1024),
            query_ewma_ms: 1,
            commit_ewma_ms: 1,
            paused: false,
            reason_code: None,
            observed_at_unix_ms: Utc::now().timestamp_millis() as u64,
        }),
        state: "not_built".into(),
        reason_code: None,
    }
}

async fn fixture(repo: &Repository) -> (job_dispatch::DeliveryLease, ActorIndexStatus) {
    let status = configured_index(repo).await;
    let (authority, context) = rebuild_context(repo).await;
    let request =
        MaintenanceRequest::for_reindex("rebuild-fixture".into(), MutationContext::new(&context))
            .expect("canonical DB rebuild request");
    let origin = JobOrigin::new(
        &context,
        OriginSource::Native,
        "rebuild-fixture".into(),
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    tx::run_tx(repo.db(), tx::RetryPolicy::default(), |transaction| {
        let (authority, context, origin, request) = (&authority, &context, &origin, &request);
        async move {
            setup_jobs::admit_in(
                &transaction,
                authority,
                context,
                origin,
                MaintenanceOperation::ReindexActors,
                request,
            )
            .await
        }
    })
    .await
    .expect("actual provenance-bearing admission");
    let relay = job_dispatch::claim_ready(
        repo.db(),
        setup_jobs::REINDEX_POOL,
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
        "fixture-claim",
    )
    .await
    .expect("real task lease")
    {
        job_dispatch::DeliveryClaim::Claimed(lease) => *lease,
        other => panic!("expected actual claim, got {other:?}"),
    };
    (claimed, status)
}

fn actors(count: usize) -> Vec<Actor> {
    (0..count)
        .map(|number| Actor {
            id: format!("shadow-actor-{number:04}"),
            source_id: format!("fixture:{number}"),
            name: format!("港 Harbor {number}"),
            subtype: "organization".into(),
            aliases: vec![format!("研究 {number}")],
            metadata: BTreeMap::new(),
        })
        .collect()
}

fn receipt(batch: &ActorIndexBatch) -> ActorIndexReceipt {
    ActorIndexReceipt {
        batch_id: batch.batch_id.clone(),
        checksum: batch.content_checksum().expect("canonical checksum"),
        index_generation: batch.index_generation.clone(),
        committed_checkpoint: batch.through_checkpoint,
        visible_checkpoint: batch.through_checkpoint,
        writer_epoch: batch.writer_epoch,
        replayed: false,
    }
}

#[tokio::test]
async fn canonical_shadow_restarts_exact_pending_then_promotes_only_verified_visible_barrier() {
    let Some(mut server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_shadow", "restart").await;
    actor_catalog::seed_actors_pinned(
        &repo,
        actors(129),
        "synthetic-catalog",
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .expect("canonical seed");
    actor_catalog::seed_actors(
        &repo,
        actors(1),
        "smaller-synthetic-catalog",
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .expect("a later seed retains the earlier actors");
    assert_eq!(
        setup_jobs::actor_seed_observation(&repo)
            .await
            .expect("latest seed observation")
            .expect("seed receipt")
            .total,
        1
    );
    let (delivery, mut status) = fixture(&repo).await;
    let claimed = &delivery.task;
    index::request_rebuild(&repo, claimed)
        .await
        .expect("real consumer submits durable rebuild");
    let mut at = Utc::now();
    let start = index::next_rebuild(&repo, "pump-before-restart", &status, at)
        .await
        .expect("start intent")
        .expect("rebuild owns pump");
    let index::RebuildAction::Start { lease, request } = start else {
        panic!("expected start")
    };
    assert_eq!(request.source_checkpoint, 0);
    let generation = ActorIndexGeneration {
        generation: "g2".into(),
        committed_checkpoint: 0,
        visible_checkpoint: 0,
        writer_epoch: lease.epoch,
        source_complete: false,
    };
    index::rebuild_started(&repo, &lease, &generation, at)
        .await
        .expect("verified start");
    status.rebuilding = Some(generation);
    at += Duration::seconds(1);
    let index::RebuildAction::Deliver {
        lease: old_lease,
        batch: pending,
    } = index::next_rebuild(&repo, "pump-before-restart", &status, at)
        .await
        .expect("first scan")
        .expect("scan")
    else {
        panic!("expected scan")
    };
    assert_eq!(pending.mutations.len(), 128);
    assert_eq!(pending.from_checkpoint, pending.through_checkpoint);
    drop(repo);
    server.restart();
    let repo = server.repo("search_shadow", "restart").await;
    at += Duration::seconds(46);
    let index::RebuildAction::Deliver {
        lease,
        batch: replay,
    } = index::next_rebuild(&repo, "pump-after-restart", &status, at)
        .await
        .expect("replay")
        .expect("pending scan")
    else {
        panic!("expected exact scan replay")
    };
    assert_eq!(
        pending.content_checksum().expect("pending checksum"),
        replay.content_checksum().expect("replay checksum")
    );
    assert!(lease.epoch > old_lease.epoch);
    assert!(
        index::rebuild_acknowledge(&repo, &old_lease, &receipt(&pending), at)
            .await
            .is_err()
    );
    let mut invalid = receipt(&replay);
    invalid.visible_checkpoint += 1;
    assert!(index::rebuild_acknowledge(&repo, &lease, &invalid, at)
        .await
        .is_err());
    index::rebuild_acknowledge(&repo, &lease, &receipt(&replay), at)
        .await
        .expect("visible scan receipt");
    let progress = index::observe_rebuild(&repo, &claimed.job_id)
        .await
        .expect("job progress after restart")
        .expect("durable rebuild");
    assert_eq!(progress.scanned, 128);
    assert_eq!(progress.scan_total(), Some(129));
    status.rebuilding.as_mut().expect("shadow").writer_epoch = lease.epoch;
    // A concurrent lifecycle producer must become a revisioned catch-up
    // tombstone rather than resurrecting the earlier scan's active actor.
    tx::run_tx(
        repo.db(),
        tx::RetryPolicy::default(),
        |transaction| async move {
            memory::set_lifecycle_in(&transaction, &["shadow-actor-0000".into()], "retired")
                .await?;
            Ok(())
        },
    )
    .await
    .expect("canonical concurrent producer");
    let mut saw_tombstone = false;
    let mut promoted = false;
    for _ in 0..12 {
        at += Duration::seconds(1);
        match index::next_rebuild(&repo, "pump-after-restart", &status, at)
            .await
            .expect("bounded turn")
            .expect("active rebuild")
        {
            index::RebuildAction::Deliver { lease, batch } => {
                saw_tombstone |= batch
                    .mutations
                    .iter()
                    .any(|row| row.actor_id == "shadow-actor-0000" && row.projection.is_none());
                let receipt = receipt(&batch);
                index::rebuild_acknowledge(&repo, &lease, &receipt, at)
                    .await
                    .expect("visible catch-up");
                let shadow = status.rebuilding.as_mut().expect("shadow");
                shadow.committed_checkpoint = receipt.committed_checkpoint;
                shadow.visible_checkpoint = receipt.visible_checkpoint;
                shadow.writer_epoch = receipt.writer_epoch;
                shadow.source_complete = batch.source_complete;
                assert_eq!(
                    index::observe(&repo)
                        .await
                        .expect("serving observation")
                        .expect("source")
                        .acknowledged_sequence,
                    0,
                    "shadow acknowledgement cannot advance serving cursor"
                );
            }
            index::RebuildAction::Promote { lease, request } => {
                let mut accepted = status.rebuilding.clone().expect("shadow");
                accepted.writer_epoch = lease.epoch;
                let mut wrong = accepted.clone();
                wrong.source_complete = false;
                assert!(index::rebuild_promoted(&repo, &lease, &wrong, at)
                    .await
                    .is_err());
                assert_eq!(request.catchup_checkpoint, 131);
                index::rebuild_promoted(&repo, &lease, &accepted, at)
                    .await
                    .expect("reader switch receipt");
                status.active = Some(accepted);
                status.rebuilding = None;
                status.state = "ready".into();
                promoted = true;
                break;
            }
            _ => panic!("unexpected shadow transition"),
        }
    }
    assert!(saw_tombstone);
    assert!(promoted);
    let source = index::observe(&repo)
        .await
        .expect("source receipt")
        .expect("source");
    assert_eq!(source.index_generation, "g2");
    assert_eq!(source.acknowledged_sequence, 131);
    assert_eq!(
        index::observe_rebuild(&repo, &claimed.job_id)
            .await
            .expect("job progress")
            .expect("request")
            .phase,
        "completed"
    );
    job_dispatch::finish_delivery(
        repo.db(),
        &delivery,
        job_dispatch::DeliveryOutcome::Complete {
            result_ref: "actor-index:g2",
        },
        Utc::now(),
    )
    .await
    .expect("terminal durable rebuild after verified promotion");
    let no_work = embedded_rebuild(&repo, Some(&status), "repeat-with-current-index")
        .await
        .expect("current index is an accepted no-op");
    assert!(no_work.already_completed && no_work.reused && no_work.job_id.is_empty());
    assert_eq!(
        embedded_rebuild(&repo, Some(&status), "repeat-with-current-index")
            .await
            .expect("same no-op receipt replays"),
        no_work
    );
    let mut origin=repo.db().query("SELECT VALUE workstation_id FROM job_origin;SELECT VALUE workstation_id FROM job_request").await.expect("provenance").check().expect("provenance statements");
    assert_eq!(origin.take::<Vec<String>>(0).expect("origin").len(), 1);
    assert_eq!(
        origin
            .take::<Vec<String>>(1)
            .expect("request association")
            .len(),
        1
    );
    tx::run_tx(
        repo.db(),
        tx::RetryPolicy::default(),
        |transaction| async move {
            memory::set_lifecycle_in(&transaction, &["shadow-actor-0001".into()], "retired")
                .await?;
            Ok(())
        },
    )
    .await
    .expect("change the canonical source after verified visibility");
    for observed in [None, Some(&status)] {
        let error = embedded_rebuild(&repo, observed, "rebuild-during-catch-up")
            .await
            .expect_err("temporary index ambiguity must not queue a full rebuild");
        assert!(matches!(
            error, tx::TxError::Abort(ref code) if code == "setup:actor_index_observation_pending"
        ));
    }
    status.state = "degraded".into();
    status.reason_code = Some("fixture_recoverable_index_failure".into());
    let recovery = embedded_rebuild(&repo, Some(&status), "recover-degraded-index")
        .await
        .expect("genuine failure still admits recovery");
    assert!(!recovery.already_completed && !recovery.reused && !recovery.job_id.is_empty());
}

#[tokio::test]
async fn embedded_live_batch_replays_after_pressure_and_reopen_before_source_is_ready() {
    let Some(mut server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_live", "pressure_reopen").await;
    let mut status = configured_index(&repo).await;
    status.limits.batch_documents = 2;
    let mut at = Utc::now();
    let original_owner = "live-index-before-pressure";
    let replacement_owner = "live-index-after-reopen";
    assert!(index::claim(&repo, original_owner, at)
        .await
        .expect("initialize the Live outbox source")
        .is_some());
    assert!(matches!(
        index::prepare_with_embedded_policy(&repo, original_owner, &status, at, true)
            .await
            .expect("scan the initially empty authoritative source"),
        index::Preparation::Waiting
    ));
    actor_catalog::seed_actors_pinned(
        &repo,
        actors(3),
        "synthetic-live-catalog",
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .expect("three canonical actor events");
    let jobs_before_recovery = support::count(repo.db(), "job").await;
    at += Duration::seconds(1);
    let index::Preparation::Batch {
        lease: old_lease,
        prepared: pending,
    } = index::prepare_with_embedded_policy(&repo, original_owner, &status, at, true)
        .await
        .expect("persist bounded live batch")
    else {
        panic!("expected the first live batch");
    };
    assert_eq!(
        (
            pending.batch.from_checkpoint,
            pending.batch.through_checkpoint
        ),
        (0, 2)
    );
    assert_eq!(pending.batch.mutations.len(), 2);
    assert!(!pending.batch.source_complete);
    let original_receipt = receipt(&pending.batch);

    // The reader made the batch visible before pressure interrupted source acknowledgement.
    let active = status.active.as_mut().expect("initial reader");
    active.committed_checkpoint = original_receipt.committed_checkpoint;
    active.visible_checkpoint = original_receipt.visible_checkpoint;
    active.writer_epoch = original_receipt.writer_epoch;
    status.state = "indexing".into();
    let pressure = status.pressure.as_mut().expect("measured high water");
    pressure.resident_bytes = Some(status.limits.memory_pause_bytes);
    pressure.paused = true;
    pressure.reason_code = Some("memory_high_water".into());
    at += Duration::seconds(1);
    index::observe_resources(&repo, &old_lease, &status, at)
        .await
        .expect("persist the pressure observation");
    index::defer(
        &repo,
        &old_lease,
        Some(std::time::Duration::from_secs(5)),
        false,
        at,
    )
    .await
    .expect("wait without dropping the pending batch");
    let retry_window = at + Duration::seconds(1);
    assert!(index::claim(&repo, original_owner, retry_window)
        .await
        .expect("observe the durable backoff")
        .is_none());
    assert!(matches!(
        index::prepare_with_embedded_policy(&repo, original_owner, &status, retry_window, true)
            .await
            .expect("read the transient backoff"),
        index::Preparation::Waiting
    ));

    drop(repo);
    server.restart();
    let repo = server.repo("search_live", "pressure_reopen").await;
    let source = index::observe(&repo)
        .await
        .expect("observe reopened source")
        .expect("durable source control");
    assert_eq!((source.acknowledged_sequence, source.next_sequence), (0, 3));
    assert!(source.pressure_paused);
    assert_eq!(source.pressure_reason, "memory_high_water");
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 3);
    assert!(matches!(
        embedded_rebuild(&repo, Some(&status), "live-reindex-while-paused").await,
        Err(tx::TxError::Abort(code)) if code == "setup:actor_index_observation_pending"
    ));

    at += Duration::seconds(46);
    let replacement = index::claim(&repo, replacement_owner, at)
        .await
        .expect("elect after the prior lease expires")
        .expect("replacement coordinator");
    assert!(replacement.epoch > old_lease.epoch);
    let pressure = status.pressure.as_mut().expect("measured low water");
    pressure.resident_bytes = Some(status.limits.memory_resume_bytes);
    pressure.paused = false;
    pressure.reason_code = None;
    index::observe_resources(&repo, &replacement, &status, at)
        .await
        .expect("publish the recovery observation under the replacement lease");
    let index::Preparation::Batch {
        lease,
        prepared: replay,
    } = index::prepare_with_embedded_policy(&repo, replacement_owner, &status, at, true)
        .await
        .expect("recover the persisted live batch")
    else {
        panic!("expected the exact pending batch to replay");
    };
    assert_eq!(lease.epoch, replacement.epoch);
    let mut expected = pending.batch.clone();
    expected.writer_epoch = lease.epoch;
    assert_eq!(replay.batch, expected);
    let mut replay_receipt = receipt(&replay.batch);
    assert_eq!(replay_receipt.checksum, original_receipt.checksum);
    replay_receipt.replayed = true;
    assert!(matches!(
        index::acknowledge_with_retirement(&repo, &old_lease, &original_receipt, at, true).await,
        Err(tx::TxError::Abort(code)) if code == "actor_index_lease_lost"
    ));
    index::acknowledge_with_retirement(&repo, &lease, &replay_receipt, at, true)
        .await
        .expect("acknowledge the original reader visibility once under the new lease");
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 1);
    status
        .active
        .as_mut()
        .expect("reopened reader")
        .writer_epoch = lease.epoch;

    at += Duration::seconds(1);
    let index::Preparation::Batch {
        lease,
        prepared: tail,
    } = index::prepare_with_embedded_policy(&repo, replacement_owner, &status, at, true)
        .await
        .expect("drain the independent tail")
    else {
        panic!("expected the final source event");
    };
    assert_eq!(
        (tail.batch.from_checkpoint, tail.batch.through_checkpoint),
        (2, 3)
    );
    assert!(tail.batch.source_complete);
    assert_eq!(tail.batch.mutations.len(), 1);
    let indexed: BTreeSet<_> = replay
        .batch
        .mutations
        .iter()
        .chain(&tail.batch.mutations)
        .map(|mutation| mutation.actor_id.as_str())
        .collect();
    assert_eq!(
        indexed,
        BTreeSet::from([
            "shadow-actor-0000",
            "shadow-actor-0001",
            "shadow-actor-0002"
        ])
    );

    let tail_receipt = receipt(&tail.batch);
    let active = status
        .active
        .as_mut()
        .expect("reader reports the complete tail");
    active.committed_checkpoint = tail_receipt.committed_checkpoint;
    active.visible_checkpoint = tail_receipt.visible_checkpoint;
    active.writer_epoch = tail_receipt.writer_epoch;
    active.source_complete = true;
    status.state = "ready".into();
    assert!(matches!(
        embedded_rebuild(&repo, Some(&status), "live-reindex-before-tail-ack").await,
        Err(tx::TxError::Abort(code)) if code == "setup:actor_index_observation_pending"
    ));
    index::acknowledge_with_retirement(&repo, &lease, &tail_receipt, at, true)
        .await
        .expect("commit the final source barrier");
    let source = index::observe(&repo)
        .await
        .expect("observe the final source")
        .expect("durable source control");
    assert_eq!(source.index_generation, tail_receipt.index_generation);
    assert_eq!((source.acknowledged_sequence, source.next_sequence), (3, 3));
    assert!(!source.pressure_paused);
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 0);
    let no_op = embedded_rebuild(&repo, Some(&status), "live-reindex-after-tail-ack")
        .await
        .expect("source and reader now agree");
    assert!(no_op.already_completed && no_op.reused && no_op.job_id.is_empty());
    assert_eq!(support::count(repo.db(), "job").await, jobs_before_recovery);
}

#[tokio::test]
async fn pressure_observation_is_fenced_and_source_pause_cancels_without_losing_intent() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_shadow", "pressure").await;
    let (_, mut status) = fixture(&repo).await;
    let now = Utc::now();
    let lease = index::claim(&repo, "elected", now)
        .await
        .expect("lease")
        .expect("coordinator");
    status.pressure.as_mut().expect("measurement").paused = true;
    status.pressure.as_mut().expect("measurement").reason_code = Some("disk_low".into());
    index::observe_resources(&repo, &lease, &status, now)
        .await
        .expect("real measured resource receipt");
    let mut stale = lease.clone();
    stale.epoch += 1;
    assert!(index::observe_resources(&repo, &stale, &status, now)
        .await
        .is_err());
    let heartbeat = now + Duration::seconds(1);
    status
        .pressure
        .as_mut()
        .expect("measurement")
        .observed_at_unix_ms = heartbeat.timestamp_millis() as u64;
    index::observe_resources(&repo, &lease, &status, heartbeat)
        .await
        .expect("coalesce a sample with the same admission decision");
    let mut observation = repo
        .db()
        .query("SELECT VALUE pressure_observed_at FROM ONLY actor_search_control:catalog")
        .await
        .expect("read verified pressure")
        .check()
        .expect("checked receipt");
    let observed_at: Option<String> = observation.take(0).expect("decode observation time");
    assert_eq!(observed_at.as_deref(), Some(now.to_rfc3339().as_str()));
    let cancel = AtomicBool::new(true);
    assert!(
        index::await_bulk_capacity(&repo, "no-source-owner", &cancel)
            .await
            .is_err()
    );
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 0);
    let cancel = Arc::new(AtomicBool::new(false));
    let pending = tokio::spawn({
        let repo = repo.clone();
        let cancel = Arc::clone(&cancel);
        async move {
            Box::pin(actor_catalog::seed_actors_pinned(
                &repo,
                actors(1),
                "synthetic-catalog",
                &cancel,
                |_| {},
            ))
            .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let mut response = repo
                .db()
                .query("SELECT VALUE index_pause_reason FROM ONLY brain_actor_seed:catalog")
                .await
                .expect("observable pause")
                .check()
                .expect("pause statement");
            if response
                .take::<Option<String>>(0)
                .expect("pause reason")
                .as_deref()
                == Some("disk_low")
            {
                break;
            }
            assert!(
                !pending.is_finished(),
                "seed must not commit while measured pressure pauses bulk work"
            );
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("source entered actual pressure pause");
    for table in [
        "brain_actor",
        "brain_actor_alias",
        "memory",
        "actor_search_event",
    ] {
        assert_eq!(
            support::count(repo.db(), table).await,
            0,
            "paused seed wrote {table}"
        );
    }
    cancel.store(true, Ordering::Release);
    assert!(pending.await.expect("joined source operation").is_err());
    status.pressure.as_mut().expect("measurement").paused = false;
    status.pressure.as_mut().expect("measurement").reason_code = None;
    index::observe_resources(&repo, &lease, &status, now)
        .await
        .expect("low watermark receipt");
    actor_catalog::seed_actors_pinned(
        &repo,
        actors(1),
        "synthetic-catalog",
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .expect("bulk resumes under measured capacity");
    assert_eq!(
        support::count(repo.db(), "actor_search_event").await,
        1,
        "source commit retains derived intent"
    );
}

#[tokio::test]
async fn direct_typed_actor_visibility_write_advances_tombstone_fence_in_same_transaction() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_shadow", "typed_visibility").await;
    actor_catalog::seed_actors_pinned(
        &repo,
        actors(1),
        "synthetic-catalog",
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .expect("seed");
    let ids = vec!["shadow-actor-0000".to_owned()];
    let before = index::canonical_many(&repo, &ids)
        .await
        .expect("active projection");
    assert!(before[0].projection.is_some());
    tx::run_tx(
        repo.db(),
        tx::RetryPolicy::default(),
        |transaction| async move {
            memory::put_typed_in(
                &transaction,
                &memory::TypedMemory {
                    id: "shadow-actor-0000".into(),
                    text: "Synthetic retired actor".into(),
                    kind: argos_osint_core::memory_metadata::MemoryKind::Actor,
                    payload: None,
                    lifecycle: "retired".into(),
                },
            )
            .await?;
            Ok(())
        },
    )
    .await
    .expect("real generic actor writer");
    let after = index::canonical_many(&repo, &ids)
        .await
        .expect("current tombstone");
    assert!(after[0].projection.is_none());
    assert!(after[0].revision > before[0].revision);
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 2);
}

#[tokio::test]
async fn oversized_aliases_and_expansion_keep_canonical_actor_in_rebuild() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_shadow", "identity_bound").await;
    let mut data = actors(2);
    data[0].aliases = (0..40)
        .map(|number| {
            let terms = (0..10)
                .map(|part| format!("term{number}x{part}"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("Alias {number} {terms}")
        })
        .chain(["A".repeat(257), "港".repeat(86)])
        .collect();
    data[0]
        .metadata
        .insert("description".into(), "x".repeat(65));
    data[1].aliases = (0..32)
        .map(|number| format!("Alias {number}"))
        .chain(["A".repeat(257)])
        .collect();
    actor_catalog::seed_actors_pinned(
        &repo,
        data,
        "synthetic-catalog",
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .expect("canonical source commit");
    let projection = index::canonical_many(&repo, &["shadow-actor-0000".into()])
        .await
        .expect("bounded optional terms keep the actor readable")
        .pop()
        .expect("source actor")
        .projection
        .expect("canonical actor remains searchable");
    assert_eq!(projection.display_name, "港 Harbor 0");
    assert!(projection.aliases.len() < 32, "term budget limits aliases");
    assert!(projection
        .aliases
        .iter()
        .all(|alias| alias.value.len() <= 256));
    assert!(
        projection.summary.is_none(),
        "oversized summary token is omitted"
    );
    let after_oversized_alias = index::canonical_many(&repo, &["shadow-actor-0001".into()])
        .await
        .expect("index query skips oversized alias before its row limit")
        .pop()
        .expect("second source actor")
        .projection
        .expect("second actor remains searchable");
    assert_eq!(
        after_oversized_alias.aliases.len(),
        32,
        "later valid aliases fill the bounded search projection"
    );
    assert_eq!(
        support::count(repo.db(), "actor_search_event").await,
        2,
        "canonical source intent remains durable"
    );
    let (delivery, mut status) = fixture(&repo).await;
    let claimed = &delivery.task;
    index::request_rebuild(&repo, claimed)
        .await
        .expect("rebuild request");
    let now = Utc::now();
    let index::RebuildAction::Start { lease, .. } =
        index::next_rebuild(&repo, "bounded-pump", &status, now)
            .await
            .expect("start intent")
            .expect("rebuild action")
    else {
        panic!("expected rebuild start")
    };
    let generation = ActorIndexGeneration {
        generation: "g2".into(),
        committed_checkpoint: 0,
        visible_checkpoint: 0,
        writer_epoch: lease.epoch,
        source_complete: false,
    };
    index::rebuild_started(&repo, &lease, &generation, now)
        .await
        .expect("verified start");
    status.rebuilding = Some(generation);
    let index::RebuildAction::Deliver { batch, .. } =
        index::next_rebuild(&repo, "bounded-pump", &status, now + Duration::seconds(1))
            .await
            .expect("bounded scan")
            .expect("scan action")
    else {
        panic!("expected rebuild delivery")
    };
    batch.validate().expect("bounded transport contract");
    assert_eq!(batch.mutations.len(), 2);
    assert_eq!(batch.mutations[0].actor_id, "shadow-actor-0000");
    assert_eq!(
        batch.mutations[0]
            .projection
            .as_ref()
            .expect("active actor")
            .display_name,
        "港 Harbor 0"
    );
}

/// One coordinator turn in the order the worker runs it: elect, publish the
/// measured sample, then prepare a source page.
async fn coordinator_turn(
    repo: &Repository,
    owner: &str,
    status: &ActorIndexStatus,
    at: chrono::DateTime<Utc>,
) -> index::Preparation {
    let lease = index::claim(repo, owner, at)
        .await
        .expect("elect the coordinator")
        .expect("coordinator lease");
    index::observe_resources(repo, &lease, status, at)
        .await
        .expect("publish the measured sample");
    index::prepare_with_embedded_policy(repo, owner, status, at, true)
        .await
        .expect("prepare under the sample")
}

fn measure(status: &mut ActorIndexStatus, resident_bytes: u64, disk_free_bytes: u64) {
    let pressure = status.pressure.as_mut().expect("measured pressure");
    pressure.resident_bytes = Some(resident_bytes);
    pressure.disk_free_bytes = Some(disk_free_bytes);
    pressure.paused = false;
    pressure.reason_code = None;
}

/// A seed that has committed work and has more to commit holds an open cause.
async fn open_seed_cause(repo: &Repository) {
    repo.db()
        .query("CREATE type::record('actor_search_cause','fixture-open-seed') SET parent_job='fixture-seed-job',operation_id='fixture-seed-operation' RETURN NONE")
        .await
        .expect("open seed cause")
        .check()
        .expect("open seed cause statement");
}

#[tokio::test]
async fn upstream_seed_throttles_index_pages_and_never_pauses_the_seed() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_live", "upstream_priority").await;
    let mut status = configured_index(&repo).await;
    status.limits.batch_documents = 2;
    let healthy = (64 * 1024 * 1024, 1024 * 1024 * 1024);
    let tight = (
        status.limits.memory_resume_bytes + 1,
        status.limits.disk_resume_free_bytes + 1,
    );
    let owner = "upstream-priority-index";
    let mut at = Utc::now();
    measure(&mut status, healthy.0, healthy.1);
    assert!(matches!(
        coordinator_turn(&repo, owner, &status, at).await,
        index::Preparation::Waiting
    ));

    // The seed is incomplete (an open cause, the index has not seen its end)
    // and RSS sits above the resume line: the index yields.
    open_seed_cause(&repo).await;
    measure(&mut status, tight.0, tight.1);
    at += Duration::seconds(1);
    assert!(matches!(
        coordinator_turn(&repo, owner, &status, at).await,
        index::Preparation::Waiting
    ));
    let source = index::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert!(source.pressure_paused);
    assert_eq!(source.pressure_reason, index::UPSTREAM_PRIORITY);

    // The seed's admission is not held by the index floor.
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        actor_catalog::seed_actors_pinned(
            &repo,
            actors(3),
            "synthetic-upstream-first",
            &AtomicBool::new(false),
            |_| {},
        ),
    )
    .await
    .expect("the seed proceeds under the index floor")
    .expect("seed commits");
    assert_eq!(support::count(repo.db(), "actor_search_event").await, 3);
    let mut pause = repo
        .db()
        .query("SELECT VALUE index_pause_reason FROM ONLY brain_actor_seed:catalog")
        .await
        .expect("seed pause reason")
        .check()
        .expect("seed pause statement");
    assert_eq!(
        pause
            .take::<Option<String>>(0)
            .expect("pause reason")
            .as_deref(),
        Some("")
    );

    // Delivery takes no new page while the index is throttled.
    at += Duration::seconds(1);
    assert!(matches!(
        coordinator_turn(&repo, owner, &status, at).await,
        index::Preparation::Waiting
    ));
    let source = index::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert_eq!((source.acknowledged_sequence, source.next_sequence), (0, 3));

    // Below the resume line the same events are delivered.
    measure(&mut status, healthy.0, healthy.1);
    at += Duration::seconds(1);
    let index::Preparation::Batch { prepared, .. } =
        coordinator_turn(&repo, owner, &status, at).await
    else {
        panic!("the index resumes once the process is below its resume line");
    };
    assert_eq!(prepared.batch.mutations.len(), 2);

    // A prepared batch is an in-flight commit: it finishes even at the floor.
    measure(&mut status, tight.0, tight.1);
    at += Duration::seconds(1);
    let index::Preparation::Batch {
        prepared: again, ..
    } = coordinator_turn(&repo, owner, &status, at).await
    else {
        panic!("a prepared batch finishes at the floor");
    };
    assert_eq!(again.batch.batch_id, prepared.batch.batch_id);
}

#[tokio::test]
async fn high_rss_with_a_missing_disk_reading_keeps_the_measurement_unavailable_pause() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_live", "upstream_unmeasured").await;
    let mut status = configured_index(&repo).await;
    open_seed_cause(&repo).await;
    // RSS is above its resume line but the disk was not measured: the index
    // keeps the explicit unavailable pause that admission honors, and does
    // not yield to the seed under a reason admission ignores.
    measure(
        &mut status,
        status.limits.memory_resume_bytes + 1,
        1024 * 1024 * 1024,
    );
    status.pressure.as_mut().expect("pressure").disk_free_bytes = None;
    let at = Utc::now();
    assert!(matches!(
        coordinator_turn(&repo, "upstream-unmeasured-index", &status, at).await,
        index::Preparation::Waiting
    ));
    let source = index::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert!(source.pressure_paused);
    assert_eq!(source.pressure_reason, "resource_measurement_unavailable");
}

#[tokio::test]
async fn schema_v14_store_without_upstream_priority_since_upgrades_to_a_readable_control_row() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_live", "upgrade_v14").await;
    let _ = configured_index(&repo).await;
    let owner = "upgrade-v14-index";
    index::claim(&repo, owner, Utc::now())
        .await
        .expect("elect the coordinator")
        .expect("coordinator lease");

    // Shape a store that #90 bootstrapped at v14: the control row has no
    // `upstream_priority_since` and the field is not defined yet.
    repo.db()
        .query(
            "REMOVE FIELD upstream_priority_since ON actor_search_control;
             UPDATE actor_search_control:catalog UNSET upstream_priority_since RETURN NONE;
             UPSERT storage_meta:schema SET version = 14 RETURN NONE;",
        )
        .await
        .expect("shape the v14 store")
        .check()
        .expect("v14 store statements");

    // A runtime session refuses it until the explicit bootstrap runs.
    assert!(bootstrap::verify_schema(repo.db()).await.is_err());
    let upgraded = bootstrap::ensure_schema(repo.db())
        .await
        .expect("upgrade the v14 store in place");
    assert_eq!(upgraded.previous, 14);
    assert_eq!(upgraded.version, bootstrap::SCHEMA_VERSION);
    bootstrap::verify_schema(repo.db())
        .await
        .expect("the runtime accepts the upgraded store");

    // The control row reads back with the field's default.
    let mut response = repo
        .db()
        .query("SELECT VALUE upstream_priority_since FROM ONLY actor_search_control:catalog")
        .await
        .expect("read the backfilled field")
        .check()
        .expect("backfill statement");
    assert_eq!(
        response
            .take::<Option<String>>(0)
            .expect("field value")
            .as_deref(),
        Some("")
    );
    index::claim(&repo, owner, Utc::now())
        .await
        .expect("the upgraded control row is readable");
    assert!(index::observe(&repo).await.expect("observe").is_some());
}

#[tokio::test]
async fn index_floor_cannot_deadlock_the_seed_and_fails_it_after_one_cooldown() {
    let Some(server) = support::Server::start() else {
        return;
    };
    let repo = server.repo("search_live", "upstream_cooldown").await;
    let mut status = configured_index(&repo).await;
    let cooldown = Duration::milliseconds(i64::from(status.limits.cooldown_ms));
    let healthy = (64 * 1024 * 1024, 1024 * 1024 * 1024);
    let owner = "upstream-cooldown-index";
    let mut at = Utc::now();
    measure(&mut status, healthy.0, healthy.1);
    let _ = coordinator_turn(&repo, owner, &status, at).await;
    open_seed_cause(&repo).await;

    // The index yields at once and waits on nothing. The seed keeps going
    // through the cooldown, so neither side holds the other.
    let throttled_at = at + Duration::seconds(1);
    let over_memory = status.limits.memory_resume_bytes + 1;
    let under_disk = status.limits.disk_resume_free_bytes - 1;
    measure(&mut status, over_memory, healthy.1);
    assert!(matches!(
        coordinator_turn(&repo, owner, &status, throttled_at).await,
        index::Preparation::Waiting
    ));
    assert_eq!(
        index::persisted_upstream_pressure(&repo, throttled_at)
            .await
            .expect("verdict at the start"),
        None
    );
    at = throttled_at + cooldown - Duration::seconds(1);
    assert!(matches!(
        coordinator_turn(&repo, owner, &status, at).await,
        index::Preparation::Waiting
    ));
    assert_eq!(
        index::persisted_upstream_pressure(&repo, at)
            .await
            .expect("verdict inside the cooldown"),
        None
    );

    // Pressure outlives the cooldown with the index already at its floor.
    at = throttled_at + cooldown + Duration::seconds(1);
    assert!(matches!(
        coordinator_turn(&repo, owner, &status, at).await,
        index::Preparation::Waiting
    ));
    assert_eq!(
        index::persisted_upstream_pressure(&repo, at)
            .await
            .expect("verdict after the cooldown"),
        Some(index::TightResource::Memory)
    );

    // Free disk below its resume line is tight too, and the cooldown clock continues.
    measure(&mut status, healthy.0, under_disk);
    at += Duration::seconds(11);
    let _ = coordinator_turn(&repo, owner, &status, at).await;
    assert_eq!(
        index::persisted_upstream_pressure(&repo, at)
            .await
            .expect("disk verdict"),
        Some(index::TightResource::Disk)
    );

    // A stale sample is not evidence: the seed is never failed by it.
    assert_eq!(
        index::persisted_upstream_pressure(&repo, at + Duration::seconds(31))
            .await
            .expect("stale verdict"),
        None
    );

    // Below the resume lines the throttle and its clock end.
    measure(&mut status, healthy.0, healthy.1);
    at += Duration::seconds(11);
    let _ = coordinator_turn(&repo, owner, &status, at).await;
    let source = index::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert!(!source.pressure_paused);
    assert_eq!(
        index::persisted_upstream_pressure(&repo, at)
            .await
            .expect("verdict after recovery"),
        None
    );

    // A seed blocked on a full backlog needs the index to drain, so the
    // index never yields to it then and the bound stays in force.
    repo.db()
        .query("UPDATE actor_search_control:catalog SET backlog_paused=true RETURN NONE")
        .await
        .expect("full backlog")
        .check()
        .expect("full backlog statement");
    measure(&mut status, over_memory, healthy.1);
    at += Duration::seconds(11);
    let _ = coordinator_turn(&repo, owner, &status, at).await;
    let source = index::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert_ne!(source.pressure_reason, index::UPSTREAM_PRIORITY);
    assert!(source.backlog_paused);
}
