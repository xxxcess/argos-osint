//! Job-system repository tests (migration phase 1) against a real SurrealDB
//! 3.3.4 disk server or the embedded RocksDB engine (see `support`).
//! Run through `python3 scripts/test_surreal.py --mode both`.
#![cfg(feature = "surreal")]

mod support;

use std::collections::HashSet;

use argos_osint_core::storage::jobs::{self, ClaimedTask, NewJob, NewTask, Publish, StageSpec};
use argos_osint_core::storage::tx::{run_tx, RetryPolicy, TxError};
use argos_osint_core::storage::{outbox, processes};
use chrono::{DateTime, Duration, Utc};
use support::*;
use surrealdb::engine::any::Any;
use surrealdb::types::SurrealValue;
use surrealdb::Surreal;

const LEASE: i64 = 30;
/// Per pool, one claim in eight (jobs::HEAD_EVERY) starts at the head.
const HEAD_BOUND: usize = 8;

#[tokio::test]
async fn v15_job_attempts_survive_pressure_retry_schema_upgrade() {
    use argos_osint_core::storage::bootstrap;
    use argos_osint_core::storage::job_dispatch;
    use job_dispatch::{DeliveryClaim, DeliveryFinish, DeliveryOutcome, PressureStreak};

    let Some(server) = Server::start() else {
        return;
    };
    let db = server.root("argos", "legacy_pressure_attempts").await;
    bootstrap::ensure_network_identity(&db).await.unwrap();
    let pool = "actor_seed";
    job_dispatch::enable_pool(&db, pool).await.unwrap();
    let start = Utc::now();
    let job = NewJob {
        id: "seed-job-upgrade",
        kind: "task",
        operation: pool,
        parent: None,
        created_at: start,
    };
    let task = NewTask {
        id: "seed-task-upgrade",
        job: job.id,
        pool,
        operation: pool,
        priority: 100,
        deps: vec![],
        input_hash: "seed-fingerprint",
        created_at: start,
    };
    assert!(job_dispatch::submit(&db, &job, &task).await.unwrap());
    let claim = |round, now| {
        let db = &db;
        async move {
            let queued = job_dispatch::claim_ready(db, pool, "fixture-relay", now)
                .await
                .unwrap()
                .expect("queued delivery");
            let DeliveryClaim::Claimed(lease) = job_dispatch::claim_delivery(
                db,
                &queued.envelope,
                "fixture-worker",
                120,
                now,
                &format!("pressure-upgrade-{round}"),
            )
            .await
            .unwrap() else {
                panic!("expected the delivery to be leased");
            };
            lease
        }
    };
    let mut now = start;
    let pressure_reason = "setup_worker_memory_pressure";
    for (round, reason) in [(1, "ordinary_failure"), (2, pressure_reason)] {
        let lease = claim(round, now).await;
        now += Duration::seconds(30);
        assert_eq!(
            job_dispatch::finish_delivery(
                &db,
                &lease,
                DeliveryOutcome::Retry {
                    reason,
                    delay_secs: 0
                },
                now
            )
            .await
            .unwrap(),
            DeliveryFinish::Requeued,
        );
    }
    db.query(
        "REMOVE FIELD pressure_since_ms ON attempt;
         REMOVE FIELD pressure_retry_count ON attempt;
         UPSERT storage_meta:schema SET version=15 RETURN NONE;",
    )
    .await
    .unwrap()
    .check()
    .unwrap();
    assert!(bootstrap::verify_schema(&db).await.is_err());
    let upgraded = bootstrap::ensure_schema(&db).await.unwrap();
    assert_eq!(upgraded.previous, 15);
    assert_eq!(upgraded.version, bootstrap::SCHEMA_VERSION);

    let held = claim(3, now).await;
    let attempts = job_dispatch::recent_attempts(&db, &held, 10, now)
        .await
        .unwrap();
    assert_eq!(attempts.len(), 3);
    let ordinary = &attempts[2];
    let legacy = &attempts[1];
    assert_eq!(ordinary.error_message, "ordinary_failure");
    assert_eq!(ordinary.finished_age_ms, Some(30_000));
    assert_eq!(legacy.error_message, pressure_reason);
    assert_eq!(legacy.finished_age_ms, Some(0));
    for attempt in [ordinary, legacy] {
        assert_eq!(attempt.outcome, "retry_scheduled");
        assert_eq!(attempt.pressure_since_ms, None);
        assert_eq!(attempt.pressure_retry_count, None);
    }

    let streak = PressureStreak {
        since_ms: now.timestamp_millis(),
        retries: 2,
    };
    let retry = DeliveryOutcome::PressureRetry {
        reason: pressure_reason,
        delay_secs: 60,
        streak,
    };
    assert_eq!(
        job_dispatch::finish_delivery(&db, &held, retry, now)
            .await
            .unwrap(),
        DeliveryFinish::Requeued,
    );
    now += Duration::seconds(60);
    let next = claim(4, now).await;
    assert_eq!(
        job_dispatch::finish_delivery(&db, &held, retry, now)
            .await
            .unwrap(),
        DeliveryFinish::Stale,
    );
    let attempts = job_dispatch::recent_attempts(&db, &next, 10, now)
        .await
        .unwrap();
    assert!(attempts[0].outcome.is_empty());
    assert_eq!(attempts[1].pressure_since_ms, Some(streak.since_ms));
    assert_eq!(attempts[1].pressure_retry_count, Some(streak.retries));
    assert_eq!(attempts[2].error_message, pressure_reason);
    assert_eq!(attempts[2].pressure_since_ms, None);
}

#[tokio::test]
async fn dispatch_pool_configuration_upgrades_legacy_records() {
    use argos_osint_core::storage::job_dispatch;
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.raw_root("argos", "legacy_dispatch_pool").await;
    jobs::apply_schema(&db).await.unwrap();
    // Persist a pool before the required transport revision field existed.
    db.query(
        "DEFINE TABLE storage_meta SCHEMALESS;
        CREATE storage_meta:identity SET instance_id='fixture-store';
        DEFINE TABLE job_dispatch_pool SCHEMAFULL;
        DEFINE FIELD enabled ON job_dispatch_pool TYPE bool;
        CREATE job_dispatch_pool:atlas_cycle SET enabled=true;",
    )
    .await
    .unwrap()
    .check()
    .unwrap();
    db.query(job_dispatch::SCHEMA)
        .await
        .unwrap()
        .check()
        .unwrap();

    job_dispatch::configure_pool(&db, job_dispatch::ATLAS_POOL, false)
        .await
        .unwrap();
    assert!(
        !scalar::<bool>(
            &db,
            "RETURN (SELECT VALUE enabled FROM ONLY job_dispatch_pool:atlas_cycle)"
        )
        .await
    );
    assert_eq!(
        scalar::<i64>(
            &db,
            "RETURN (SELECT VALUE transport_revision FROM ONLY job_dispatch_pool:atlas_cycle)"
        )
        .await,
        0
    );

    job_dispatch::ensure_queue_transport(&db, job_dispatch::ATLAS_POOL)
        .await
        .unwrap();
    db.query("UPDATE job_dispatch_pool:atlas_cycle SET transport_revision=7")
        .await
        .unwrap()
        .check()
        .unwrap();
    for enabled in [true, false, true] {
        job_dispatch::configure_pool(&db, job_dispatch::ATLAS_POOL, enabled)
            .await
            .unwrap();
        assert_eq!(
            scalar::<bool>(
                &db,
                "RETURN (SELECT VALUE enabled FROM ONLY job_dispatch_pool:atlas_cycle)"
            )
            .await,
            enabled
        );
        assert_eq!(
            scalar::<i64>(
                &db,
                "RETURN (SELECT VALUE transport_revision FROM ONLY job_dispatch_pool:atlas_cycle)"
            )
            .await,
            7
        );
        assert_eq!(
            scalar::<String>(
                &db,
                "RETURN (SELECT VALUE transport FROM ONLY job_dispatch_pool:atlas_cycle)"
            )
            .await,
            "jobs_rocksdb_v1"
        );
    }
}

#[tokio::test]
async fn embedded_queue_transport_requires_legacy_tasks_to_drain() {
    use argos_osint_core::storage::job_dispatch;
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "queue_transport_cutover").await;
    let now = Utc::now();
    jobs::create_job(
        &db,
        &job("legacy", None, now),
        &[task(
            "legacy-task",
            "legacy",
            job_dispatch::ATLAS_POOL,
            0,
            now,
        )],
    )
    .await
    .unwrap();
    db.query(job_dispatch::SCHEMA)
        .await
        .unwrap()
        .check()
        .unwrap();
    assert!(matches!(
        job_dispatch::ensure_queue_transport(&db, job_dispatch::ATLAS_POOL).await,
        Err(TxError::Abort(reason)) if reason == "drain_existing_atlas_jobs_before_queue_cutover"
    ));
    db.query("UPDATE $task SET state='completed'")
        .bind((
            "task",
            surrealdb::types::RecordId::new("task", "legacy-task"),
        ))
        .await
        .unwrap()
        .check()
        .unwrap();
    assert!(
        job_dispatch::ensure_queue_transport(&db, job_dispatch::ATLAS_POOL)
            .await
            .is_err(),
        "a finished task does not prove its job has drained"
    );
    db.query("UPDATE job:legacy SET state='completed'")
        .await
        .unwrap()
        .check()
        .unwrap();
    job_dispatch::ensure_queue_transport(&db, job_dispatch::ATLAS_POOL)
        .await
        .unwrap();
    job_dispatch::ensure_queue_transport(&db, job_dispatch::ATLAS_POOL)
        .await
        .unwrap();
    db.query("UPDATE job_dispatch_pool:atlas_cycle SET transport='future_transport'")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert!(
        job_dispatch::ensure_queue_transport(&db, job_dispatch::ATLAS_POOL)
            .await
            .is_err()
    );
}

/// Held by every test that runs many concurrent clients. Their bounds
/// (retry p99, the oldest-task claim position) are defined for one test's
/// 8 clients; run in parallel, three such tests put 24 clients on the box,
/// stretch every transaction and push embedded p99 past its bound.
static CONCURRENT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn fresh(server: &Server, name: &str) -> Surreal<Any> {
    let db = server.root("argos", name).await;
    jobs::apply_schema(&db).await.expect("schema");
    db
}

fn job<'a>(id: &'a str, parent: Option<&'a str>, at: DateTime<Utc>) -> NewJob<'a> {
    NewJob {
        id,
        kind: "task",
        operation: "test",
        parent,
        created_at: at,
    }
}

fn task<'a>(
    id: &'a str,
    job: &'a str,
    pool: &'a str,
    priority: i64,
    at: DateTime<Utc>,
) -> NewTask<'a> {
    NewTask {
        id,
        job,
        pool,
        operation: "op",
        priority,
        deps: vec![],
        input_hash: "h",
        created_at: at,
    }
}

async fn scalar<T: SurrealValue>(db: &Surreal<Any>, sql: &str) -> T {
    let mut r = db.query(sql).await.unwrap().check().unwrap();
    r.take::<Option<T>>(0usize)
        .unwrap()
        .expect("scalar query returned NONE")
}

async fn claim(
    db: &Surreal<Any>,
    pool: &str,
    owner: &str,
    now: DateTime<Utc>,
) -> Option<ClaimedTask> {
    let key = format!("claim:{owner}:{}", nanos());
    jobs::claim_next(db, pool, owner, LEASE, now, &key)
        .await
        .expect("claim")
        .value
}

#[tokio::test]
async fn dispatch_admission_preserves_initial_state_event_and_delivery_on_replay() {
    use argos_osint_core::events::EventFilter;
    use argos_osint_core::storage::bootstrap;
    use argos_osint_core::storage::event_log;
    use argos_osint_core::storage::job_dispatch;
    use argos_osint_core::storage::job_dispatch::DeliveryClaim;
    use argos_osint_core::storage::jobs_view;

    let Some(server) = Server::start() else {
        return;
    };
    let db = server.root("argos", "dispatch_initial_state").await;
    bootstrap::ensure_network_identity(&db).await.unwrap();
    let pool = "admission_fixture";
    job_dispatch::enable_pool(&db, pool).await.unwrap();

    let now = Utc::now();
    let queued_job = job("dispatch-job", None, now);
    let queued_task = task("dispatch-task", queued_job.id, pool, 0, now);
    assert!(job_dispatch::submit(&db, &queued_job, &queued_task)
        .await
        .unwrap());
    let queued = jobs_view::get_job(&db, queued_job.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(queued.state, "queued");
    assert_eq!(queued.phase, "Queued");
    assert!(queued.cancellable);

    let replay_at = now + Duration::seconds(1);
    let replay_job = NewJob {
        created_at: replay_at,
        ..queued_job.clone()
    };
    let replay_task = NewTask {
        created_at: replay_at,
        ..queued_task.clone()
    };
    assert!(!job_dispatch::submit(&db, &replay_job, &replay_task)
        .await
        .unwrap());
    assert_eq!(
        jobs_view::get_job(&db, queued_job.id).await.unwrap(),
        Some(queued)
    );

    let running_job = job("direct-job", None, now);
    jobs::create_job(&db, &running_job, &[]).await.unwrap();
    let running = jobs_view::get_job(&db, running_job.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(running.state, "running");
    assert!(running.phase.is_empty());
    assert!(!running.cancellable);

    for (job, event_type, message) in [
        (&queued_job, "job.queued", "Queued: Test"),
        (&running_job, "job.started", "Started: Test"),
    ] {
        let events = event_log::list_events(
            &db,
            &EventFilter {
                job_id: job.id.into(),
                ..EventFilter::default()
            },
            10,
        )
        .await
        .unwrap();
        let [event] = events.as_slice() else {
            panic!(
                "expected one lifecycle event for {}, got {events:?}",
                job.id
            );
        };
        assert_eq!(event.id, format!("job-event:{}:started", job.id));
        assert_eq!(event.event_type, event_type);
        assert_eq!(event.message, message);
        assert_eq!(DateTime::parse_from_rfc3339(&event.ts).unwrap(), now);
    }

    let delivery = job_dispatch::claim_ready(&db, pool, "relay", replay_at)
        .await
        .unwrap()
        .expect("the task creation trigger wrote an outbox entry");
    assert_eq!(delivery.envelope.job_id, queued_job.id);
    assert_eq!(delivery.envelope.task_id, queued_task.id);
    assert_eq!(delivery.envelope.revision, 0);
    assert!(job_dispatch::mark_published(&db, &delivery, replay_at)
        .await
        .unwrap());
    assert!(job_dispatch::claim_ready(&db, pool, "relay", replay_at)
        .await
        .unwrap()
        .is_none());

    let claim = job_dispatch::claim_delivery(
        &db,
        &delivery.envelope,
        "worker",
        LEASE,
        replay_at,
        "initial-state-claim",
    )
    .await
    .unwrap();
    let DeliveryClaim::Claimed(lease) = claim else {
        panic!("expected the queued task to be claimable, got {claim:?}");
    };
    assert_eq!(lease.task.id, queued_task.id);
    assert_eq!(lease.task.state, "running");
}

// --- index check (replaces EXPLAIN QUERY PLAN in tasks.rs) -----------------

#[tokio::test]
async fn stop_batch_reads_descendants_through_the_ancestor_index() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "stop_index").await;
    let now = Utc::now();
    // Two trees: root a with a chain a > a1 > a2, root b with 20 children.
    jobs::create_job(&db, &job("a", None, now), &[])
        .await
        .unwrap();
    jobs::create_job(&db, &job("a1", Some("a"), now), &[])
        .await
        .unwrap();
    jobs::create_job(&db, &job("a2", Some("a1"), now), &[])
        .await
        .unwrap();
    jobs::create_job(&db, &job("b", None, now), &[])
        .await
        .unwrap();
    for i in 0..20 {
        jobs::create_job(&db, &job(&format!("b{i}"), Some("b"), now), &[])
            .await
            .unwrap();
    }
    let ids = |j: &'static str| {
        let db = db.clone();
        async move {
            let mut r = db
                .query(jobs::STOP_DESCENDANTS_SURQL)
                .bind(("j", surrealdb::types::RecordId::new("job", j)))
                .bind(("n", 100i64))
                .await
                .unwrap()
                .check()
                .unwrap();
            let mut v: Vec<String> = r.take(0).unwrap();
            v.sort();
            v
        }
    };
    assert_eq!(ids("a").await, vec!["a1", "a2"]);
    assert_eq!(ids("a1").await, vec!["a2"]);
    assert_eq!(ids("b").await.len(), 20);
    let mut r = db
        .query(format!("{} EXPLAIN FULL", jobs::STOP_DESCENDANTS_SURQL))
        .bind(("j", surrealdb::types::RecordId::new("job", "a")))
        .bind(("n", 100i64))
        .await
        .unwrap()
        .check()
        .unwrap();
    let plan: surrealdb::types::Value = r.take(0).unwrap();
    let plan = format!("{plan:?}");
    assert!(plan.contains("job_ancestor_ancestor"), "{plan}");
    assert!(!plan.contains("TableScan"), "{plan}");
}

async fn link_count(db: &Surreal<Any>) -> i64 {
    scalar(db, "RETURN count(SELECT * FROM job_ancestor)").await
}

#[tokio::test]
async fn ancestor_links_commit_with_the_job_or_not_at_all() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "ancestor_atomic").await;
    let now = Utc::now();
    jobs::create_job(&db, &job("a", None, now), &[])
        .await
        .unwrap();
    // A conflicting link row makes the link CREATE fail after the job CREATE.
    db.query("CREATE job_ancestor:['a','c'] SET ancestor = job:a, job = job:a, root = job:a")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert!(jobs::create_job(&db, &job("c", Some("a"), now), &[])
        .await
        .is_err());
    let c: i64 = scalar(&db, "RETURN count(SELECT * FROM job:c)").await;
    assert_eq!(c, 0, "job committed without its links");
    jobs::create_job(&db, &job("d", Some("a"), now), &[])
        .await
        .unwrap();
    let d: i64 = scalar(
        &db,
        "RETURN count(SELECT * FROM job_ancestor WHERE job = job:d)",
    )
    .await;
    assert_eq!(d, 1);
}

#[tokio::test]
async fn deleting_a_job_removes_its_ancestor_links() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "ancestor_delete").await;
    let now = Utc::now();
    jobs::create_job(&db, &job("a", None, now), &[])
        .await
        .unwrap();
    jobs::create_job(&db, &job("a1", Some("a"), now), &[])
        .await
        .unwrap();
    jobs::create_job(&db, &job("a2", Some("a1"), now), &[])
        .await
        .unwrap();
    assert_eq!(link_count(&db).await, 3); // a>a1, a>a2, a1>a2
    db.query("DELETE job:a1").await.unwrap().check().unwrap();
    // a1's own link and its link as a2's ancestor are gone; a>a2 stays.
    let left: Vec<String> = {
        let mut r = db
            .query("SELECT VALUE record::id(ancestor) + '>' + record::id(job) FROM job_ancestor")
            .await
            .unwrap()
            .check()
            .unwrap();
        r.take(0).unwrap()
    };
    assert_eq!(left, vec!["a>a2".to_string()]);
}

#[tokio::test]
async fn orphan_recovery_reads_running_tasks_through_an_index() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "orphan_index").await;
    let mut r = db
        .query(format!("{} EXPLAIN FULL", processes::ORPHANS_SURQL))
        .bind(("fresh", vec!["p1".to_string()]))
        .bind(("n", 100i64))
        .await
        .unwrap()
        .check()
        .unwrap();
    let plan: surrealdb::types::Value = r.take(0).unwrap();
    let plan = format!("{plan:?}");
    eprintln!("orphan plan: {plan}");
    assert!(
        plan.contains(r#""operator": String("IndexScan")"#),
        "{plan}"
    );
    assert!(!plan.contains("TableScan"), "{plan}");
}

#[tokio::test]
async fn claim_scan_uses_task_claim_order_index() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "index").await;
    let info: String = scalar(&db, "RETURN <string>(INFO FOR TABLE task).indexes").await;
    assert!(info.contains("task_claim_order"), "{info}");
    assert!(
        info.contains("FIELDS state, pool, priority, created_at"),
        "index fields drifted: {info}"
    );
    let now = Utc::now();
    let mut tasks = Vec::new();
    let ids: Vec<String> = (0..1000).map(|i| format!("t{i:04}")).collect();
    for (i, id) in ids.iter().enumerate() {
        let pool = if i % 4 == 0 { "intel_brief" } else { "other" };
        tasks.push(task(
            id,
            "j",
            pool,
            (i % 7) as i64,
            now - Duration::seconds(i as i64),
        ));
    }
    jobs::create_job(&db, &job("j", None, now), &tasks)
        .await
        .unwrap();
    let plan: String = {
        let mut r = db
            .query(format!("{} EXPLAIN FULL", jobs::CLAIM_CANDIDATES_SURQL))
            .bind(("pool", "intel_brief"))
            .bind(("now", now.to_rfc3339()))
            .bind(("fresh_after", (now - Duration::hours(72)).to_rfc3339()))
            .bind(("k", 8i64))
            .bind(("start", 0i64))
            .await
            .unwrap()
            .check()
            .unwrap();
        let v: surrealdb::types::Value = r.take(0).unwrap();
        format!("{v:?}")
    };
    eprintln!("claim plan: {plan}");
    // Relies on SurrealDB 3.3.4 EXPLAIN FULL output naming the iterator and
    // index; recheck when the pin moves.
    assert!(
        plan.contains("task_claim_order"),
        "no index iterator: {plan}"
    );
    assert!(
        plan.contains(r#""operator": String("IndexScan")"#),
        "no index iterator: {plan}"
    );
    assert!(!plan.contains("TableScan"), "table scan: {plan}");
    // Order is asserted on results, not on the plan (approved fallback).
    let mut r = db
        .query(jobs::CLAIM_CANDIDATES_SURQL.replace("LIMIT $k START $start", "LIMIT 300"))
        .bind(("pool", "intel_brief"))
        .bind(("now", now.to_rfc3339()))
        .bind(("fresh_after", (now - Duration::hours(72)).to_rfc3339()))
        .await
        .unwrap()
        .check()
        .unwrap();
    #[derive(SurrealValue)]
    struct Row {
        id: String,
        priority: i64,
        created_at: surrealdb::types::Datetime,
    }
    let rows: Vec<Row> = r.take(0).unwrap();
    assert_eq!(rows.len(), 250);
    for w in rows.windows(2) {
        let a = (w[0].priority, w[0].created_at);
        let b = (w[1].priority, w[1].created_at);
        assert!(a <= b, "{} before {} out of order", w[0].id, w[1].id);
    }
}

// --- run_tx contract --------------------------------------------------------

#[tokio::test]
async fn run_tx_retries_conflicts_then_reports_contention() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "txcontract").await;
    let other = server.root("argos", "txcontract").await;
    // Interfere on the first attempt only: one retry, then commit.
    let mut calls = 0;
    let out = run_tx(&db, RetryPolicy::default(), |tx| {
        calls += 1;
        let interfere = calls == 1;
        let other = other.clone();
        async move {
            tx.query("UPSERT g:one SET rev = (rev ?? 0) + 1 RETURN NONE")
                .await?
                .check()?;
            if interfere {
                other
                    .query("UPSERT g:one SET rev = (rev ?? 0) + 100 RETURN NONE")
                    .await?
                    .check()?;
            }
            Ok(())
        }
    })
    .await
    .expect("commits after a retry");
    assert_eq!(out.retries, 1);
    assert_eq!(
        scalar::<Option<i64>>(&db, "SELECT VALUE rev FROM ONLY g:one").await,
        Some(101)
    );
    // Interfere every time: bounded, typed contention.
    let policy = RetryPolicy {
        max_attempts: 3,
        ..RetryPolicy::default()
    };
    let err = run_tx(&db, policy, |tx| {
        let other = other.clone();
        async move {
            tx.query("UPSERT g:one SET rev = (rev ?? 0) + 1 RETURN NONE")
                .await?
                .check()?;
            other
                .query("UPSERT g:one SET rev = (rev ?? 0) + 100 RETURN NONE")
                .await?
                .check()?;
            Ok(())
        }
    })
    .await
    .expect_err("never commits");
    assert!(matches!(err, TxError::Contention { attempts: 3 }), "{err}");
    // Abort writes nothing.
    let err = run_tx(&db, RetryPolicy::default(), |tx| async move {
        tx.query("CREATE g:aborted").await?.check()?;
        Err::<(), _>(TxError::Abort("validation failed".into()))
    })
    .await
    .expect_err("aborts");
    assert!(matches!(err, TxError::Abort(_)));
    assert_eq!(count(&db, "g").await, 1);
}

// --- claims ----------------------------------------------------------------

fn pct(sorted: &[u32], p: f64) -> u32 {
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn eight_clients_never_double_claim_and_report_retry_stats() {
    let _serial = CONCURRENT.lock().await;
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "race").await;
    let now = Utc::now();
    let ids: Vec<String> = (0..200).map(|i| format!("r{i:03}")).collect();
    let tasks: Vec<NewTask> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| task(id, "race", "p", (i % 5) as i64, now))
        .collect();
    jobs::create_job(&db, &job("race", None, now), &tasks)
        .await
        .unwrap();
    let mut handles = Vec::new();
    for c in 0..8 {
        let client = server.root("argos", "race").await;
        handles.push(tokio::spawn(async move {
            let owner = format!("w{c}");
            let mut got = Vec::new();
            let mut exhausted = 0u32;
            for n in 0.. {
                let key = format!("claim:{owner}:{n}");
                match jobs::claim_next(&client, "p", &owner, LEASE, now, &key).await {
                    Ok(c) => match c.value {
                        Some(t) => got.push((t.id, t.lease_epoch, c.retries)),
                        None => break,
                    },
                    // Recorded, then retried with a fresh key like a worker
                    // would on its next poll.
                    Err(TxError::Contention { .. }) => exhausted += 1,
                    Err(e) => panic!("claim failed: {e}"),
                }
            }
            (got, exhausted)
        }));
    }
    let mut all = Vec::new();
    let mut exhausted = 0;
    for h in handles {
        let (got, e) = h.await.unwrap();
        all.extend(got);
        exhausted += e;
    }
    let unique: HashSet<_> = all.iter().map(|(id, _, _)| id.clone()).collect();
    assert_eq!(all.len(), 200, "every task claimed once");
    assert_eq!(unique.len(), 200, "no task claimed twice");
    assert!(all.iter().all(|(_, epoch, _)| *epoch == 1));
    let mut retries: Vec<u32> = all.iter().map(|(_, _, r)| *r).collect();
    retries.sort_unstable();
    eprintln!(
        "RETRY-STATS mode={} claims={} p50={} p99={} max={} exhausted={exhausted}",
        if server.embedded {
            "embedded"
        } else {
            "server"
        },
        retries.len(),
        pct(&retries, 0.5),
        pct(&retries, 0.99),
        retries.last().unwrap()
    );
    assert_eq!(count(&db, "attempt").await, 200);
    // Retry p99 is logged above, not asserted: it varies with machine load.
    // Correctness is no double claim and no claim exhausting its attempts.
    assert_eq!(exhausted, 0, "claims exhausted their attempts");
}

#[tokio::test]
async fn claim_receipt_resolves_an_unknown_commit_and_eligibility_holds() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "claims").await;
    let now = Utc::now();
    let mut dep = task("b", "j", "p", 0, now);
    dep.deps = vec!["a"];
    jobs::create_job(
        &db,
        &job("j", None, now),
        &[dep, task("a", "j", "p", 1, now)],
    )
    .await
    .unwrap();
    let first = jobs::claim_next(&db, "p", "w", LEASE, now, "op1")
        .await
        .unwrap()
        .value
        .unwrap();
    // `b` is first in priority but waits for `a`: no head-of-queue starvation.
    assert_eq!(first.id, "a");
    // Same key again (lost response): same claim, no second lease.
    let replay = jobs::claim_next(&db, "p", "w", LEASE, now, "op1")
        .await
        .unwrap()
        .value
        .unwrap();
    assert_eq!(replay, first);
    assert!(claim(&db, "p", "w", now).await.is_none(), "b still blocked");
    // Old jobs (outside 72 h) and cancelled jobs are not claimable.
    let old = now - Duration::hours(80);
    jobs::create_job(
        &db,
        &job("old", None, old),
        &[task("o", "old", "q", 0, old)],
    )
    .await
    .unwrap();
    assert!(claim(&db, "q", "w", now).await.is_none());
}

#[tokio::test]
async fn intel_brief_dependent_stage_runs_alone_in_its_job() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "brief_excl").await;
    let now = Utc::now();
    let chain = jobs::ensure_chain(
        &db,
        "art",
        "rev1",
        &[
            StageSpec {
                operation: "r1",
                deps: vec![],
            },
            StageSpec {
                operation: "r2",
                deps: vec![],
            },
            StageSpec {
                operation: "d",
                deps: vec![0],
            },
        ],
        now,
    )
    .await
    .unwrap()
    .value;
    let a = claim(&db, "intel_brief", "w", now).await.unwrap();
    let b = claim(&db, "intel_brief", "w", now).await.unwrap();
    assert_ne!(a.id, b.id, "independent roots run together");
    let r1 = if a.operation == "r1" { &a } else { &b };
    let out = jobs::commit_stage(&db, r1, "{}", "h1", now, "stage:r1")
        .await
        .unwrap()
        .value;
    assert_eq!(out, Publish::Committed);
    // `d` depends on r1 (done) but r2 is still running in the same job.
    assert!(claim(&db, "intel_brief", "w", now).await.is_none());
    let r2 = if a.operation == "r2" { &a } else { &b };
    jobs::commit_stage(&db, r2, "{}", "h2", now, "stage:r2")
        .await
        .unwrap();
    let d = claim(&db, "intel_brief", "w", now).await.unwrap();
    assert_eq!(d.operation, "d");
    assert_eq!(d.job_id, chain.job_id);
}

#[tokio::test]
async fn finished_intel_brief_is_not_left_running() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "brief_settle").await;
    let now = Utc::now();
    let chain = jobs::ensure_chain(
        &db,
        "art",
        "rev1",
        &[StageSpec {
            operation: "only",
            deps: vec![],
        }],
        now,
    )
    .await
    .unwrap()
    .value;
    let task = claim(&db, "intel_brief", "w", now).await.unwrap();
    jobs::commit_stage(&db, &task, "{}", "hash", now, "stage:only")
        .await
        .unwrap();
    let job = argos_osint_core::storage::jobs_view::get_job(&db, &chain.job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.state, "completed");
}

// --- site 1: reaper (tasks.rs:1385) ------------------------------------------

#[tokio::test]
async fn renewal_racing_the_reaper_is_never_reaped_and_replay_is_harmless() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "reaper").await;
    let other = server.root("argos", "reaper").await;
    let now = Utc::now();
    jobs::create_job(&db, &job("j", None, now), &[task("t", "j", "p", 0, now)])
        .await
        .unwrap();
    let c = claim(&db, "p", "w", now).await.unwrap();
    let later = now + Duration::seconds(LEASE + 5);
    // Reaper selects the expired lease; the owner renews before it commits.
    let tx = std::sync::Arc::new(db.clone().begin().await.unwrap());
    let reaped = jobs::interrupt_expired_leases_in(&tx, later).await;
    let renewed = jobs::renew_lease(&other, &c, LEASE * 3, later)
        .await
        .unwrap()
        .value;
    let tx = std::sync::Arc::try_unwrap(tx).unwrap();
    let commit = match reaped {
        Ok(_) => tx.commit().await.map_err(TxError::from),
        Err(e) => Err(e),
    };
    if renewed {
        assert!(
            commit.as_ref().err().is_some_and(|e| e.is_conflict()),
            "stale reaper committed: {commit:?}"
        );
    }
    // Retried reaper sees the renewal; replay also recovers nothing.
    for _ in 0..2 {
        assert_eq!(
            jobs::interrupt_expired_leases(&db, later)
                .await
                .unwrap()
                .value,
            0
        );
    }
    assert!(
        jobs::renew_lease(&db, &c, LEASE, later)
            .await
            .unwrap()
            .value
    );
    // Genuinely expired: recovered once, epoch advanced, attempt closed.
    let much_later = later + Duration::seconds(LEASE * 4);
    assert_eq!(
        jobs::interrupt_expired_leases(&db, much_later)
            .await
            .unwrap()
            .value,
        1
    );
    assert_eq!(
        jobs::interrupt_expired_leases(&db, much_later)
            .await
            .unwrap()
            .value,
        0
    );
    assert!(
        !jobs::renew_lease(&db, &c, LEASE, much_later)
            .await
            .unwrap()
            .value,
        "old epoch fenced"
    );
    let outcome: Option<String> = scalar(
        &db,
        "SELECT VALUE outcome FROM ONLY attempt WHERE task = task:t LIMIT 1",
    )
    .await;
    assert_eq!(outcome.as_deref(), Some("lease_expired"));
    // Fails after MAX_WORKER_RECOVERIES infrastructure recoveries.
    let mut t = much_later;
    for _ in 1..jobs::MAX_WORKER_RECOVERIES {
        let c = claim(&db, "p", "w", t).await.expect("requeued");
        assert!(c.lease_epoch > 1);
        t += Duration::seconds(LEASE * 2);
        jobs::interrupt_expired_leases(&db, t).await.unwrap();
    }
    let state: String = scalar(&db, "SELECT VALUE state FROM ONLY task:t").await;
    assert_eq!(state, "failed");
}

// --- sites 2 and 4: cleanup (job_cleanup.rs:113, :429) -----------------------

#[tokio::test]
async fn cleanup_never_removes_running_work_and_replay_is_harmless() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "cleanup").await;
    let now = Utc::now();
    let old = now - Duration::hours(80);
    jobs::create_job(
        &db,
        &job("idle", None, old),
        &[task("i", "idle", "p", 0, old)],
    )
    .await
    .unwrap();
    jobs::create_job(
        &db,
        &job("busy", None, old),
        &[task("b", "busy", "q", 0, old)],
    )
    .await
    .unwrap();
    jobs::create_job(&db, &job("child", Some("busy"), old), &[])
        .await
        .unwrap();
    // Claim `b` with a clock inside its window so it is running.
    let c = claim(&db, "q", "w", old + Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(c.id, "b");
    let first = jobs::cleanup_batch(&db, now).await.unwrap().value;
    assert_eq!(first.jobs, 1);
    let replay = jobs::cleanup_batch(&db, now).await.unwrap().value;
    assert_eq!(replay.jobs, 0);
    assert_eq!(count(&db, "job").await, 2, "busy tree kept");
    assert_eq!(count(&db, "job_retirement").await, 1);
    assert!(
        claim(&db, "p", "w", now).await.is_none(),
        "retired job never claimable"
    );
    // Concurrent cleanup and claims: no running task ever loses its job.
    for round in 0..5 {
        let jid = format!("race{round}");
        let at = now - Duration::hours(71);
        jobs::create_job(
            &db,
            &job(&jid, None, at),
            &[task(&format!("{jid}t"), &jid, "z", 0, at)],
        )
        .await
        .unwrap();
        let later = now + Duration::hours(2);
        let key = format!("k{round}");
        let (a, b) = tokio::join!(
            jobs::cleanup_batch(&db, later),
            jobs::claim_next(&db, "z", "w", LEASE, at, &key)
        );
        a.unwrap();
        if let Some(t) = b.unwrap().value {
            let orphan: i64 = scalar(
                &db,
                &format!(
                    "RETURN count(SELECT id FROM task WHERE id = task:`{}` AND job.id = NONE)",
                    t.id
                ),
            )
            .await;
            assert_eq!(orphan, 0, "claimed task's job was deleted");
        }
    }
}

#[tokio::test]
async fn clear_history_skips_running_trees_and_replays_to_zero() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "clear").await;
    let now = Utc::now();
    for i in 0..150 {
        let id = format!("done{i:03}");
        jobs::create_job(&db, &job(&id, None, now), &[])
            .await
            .unwrap();
        jobs::finalize_job(&db, &id, None, "completed", now)
            .await
            .unwrap();
    }
    jobs::create_job(
        &db,
        &job("live", None, now),
        &[task("l", "live", "p", 0, now)],
    )
    .await
    .unwrap();
    jobs::finalize_job(&db, "live", None, "completed", now)
        .await
        .unwrap();
    claim(&db, "p", "w", now).await; // terminal job: not claimable, stays queued
    db.query("UPDATE task:l SET state = 'running'")
        .await
        .unwrap()
        .check()
        .unwrap();
    let out = jobs::clear_jobs_by_status(&db, &["completed"], now)
        .await
        .unwrap();
    assert_eq!(out.jobs, 150);
    assert_eq!(
        jobs::clear_jobs_by_status(&db, &["completed"], now)
            .await
            .unwrap()
            .jobs,
        0
    );
    assert_eq!(count(&db, "job").await, 1);
    assert!(jobs::clear_jobs_by_status(&db, &["running"], now)
        .await
        .is_err());
}

// --- site 3: stop (job_cleanup.rs:290) ----------------------------------------

#[tokio::test]
async fn stopping_a_large_tree_resumes_after_a_crash_and_fences_workers() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "stop").await;
    let now = Utc::now();
    jobs::create_job(
        &db,
        &job("root", None, now),
        &[task("rt", "root", "p", 0, now)],
    )
    .await
    .unwrap();
    for i in 0..250 {
        let id = format!("c{i:03}");
        jobs::create_job(
            &db,
            &job(&id, Some("root"), now),
            &[task(&format!("{id}t"), &id, "p", 1, now)],
        )
        .await
        .unwrap();
    }
    let running = claim(&db, "p", "w", now).await.unwrap();
    assert!(jobs::should_continue(&db, &running).await.unwrap());
    // Crash after one batch of ~100.
    let partial = jobs::stop_job(&db, "root", now, jobs::STOP_BATCH, Some(1))
        .await
        .unwrap();
    assert!(!partial.done);
    assert_eq!(partial.jobs_stopped, 100);
    // The root flag alone already stops claims and fences workers.
    assert!(
        claim(&db, "p", "w2", now).await.is_none(),
        "no claims under a cancelled root"
    );
    assert!(!jobs::should_continue(&db, &running).await.unwrap());
    let out = jobs::commit_stage(&db, &running, "{}", "h", now, "stage:x")
        .await
        .unwrap()
        .value;
    assert_ne!(out, Publish::Committed);
    assert_eq!(count(&db, "stage_output").await, 0);
    // Resume, then replay.
    let rest = jobs::stop_job(&db, "root", now, jobs::STOP_BATCH, None)
        .await
        .unwrap();
    assert!(rest.done);
    assert_eq!(partial.jobs_stopped + rest.jobs_stopped, 251);
    let replay = jobs::stop_job(&db, "root", now, jobs::STOP_BATCH, None)
        .await
        .unwrap();
    assert!(replay.done);
    assert_eq!(replay.jobs_stopped, 1, "only the root is revisited");
    let open: i64 = scalar(
        &db,
        "RETURN count(SELECT id FROM task WHERE state IN ['queued','running'])",
    )
    .await;
    assert_eq!(open, 0);
    let unstopped: i64 = scalar(
        &db,
        "RETURN count(SELECT id FROM job WHERE state != 'cancelled')",
    )
    .await;
    assert_eq!(unstopped, 0);
    let unclosed: i64 = scalar(
        &db,
        "RETURN count(SELECT id FROM attempt WHERE finished_at = NONE)",
    )
    .await;
    assert_eq!(unclosed, 0);
}

// --- site 5: finalize (intel_recon/worker.rs:838) -----------------------------

#[tokio::test]
async fn finalize_refuses_a_lost_lease_and_replay_is_a_no_op() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "finalize").await;
    let now = Utc::now();
    jobs::create_job(&db, &job("j", None, now), &[task("t", "j", "p", 0, now)])
        .await
        .unwrap();
    let c = claim(&db, "p", "w", now).await.unwrap();
    let expired = now + Duration::seconds(LEASE * 2);
    jobs::interrupt_expired_leases(&db, expired).await.unwrap();
    let lost = jobs::finalize_job(&db, "j", Some(&c), "completed", expired)
        .await
        .unwrap()
        .value;
    assert_eq!(lost, jobs::Finalize::LeaseLost);
    let c2 = claim(&db, "p", "w", expired).await.unwrap();
    let ok = jobs::finalize_job(&db, "j", Some(&c2), "partial", expired)
        .await
        .unwrap()
        .value;
    assert_eq!(ok, jobs::Finalize::Finalized);
    let again = jobs::finalize_job(&db, "j", Some(&c2), "completed", expired)
        .await
        .unwrap()
        .value;
    assert_eq!(again, jobs::Finalize::AlreadyFinal);
    let state: String = scalar(&db, "SELECT VALUE state FROM ONLY job:j").await;
    assert_eq!(state, "partial");
}

// --- site 6: brief chain (intel_recon/brief_pipeline.rs:102) ------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_ensure_chain_allocates_one_generation() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "chain").await;
    let now = Utc::now();
    let stages = vec![
        StageSpec {
            operation: "a",
            deps: vec![],
        },
        StageSpec {
            operation: "b",
            deps: vec![0],
        },
    ];
    let mut handles = Vec::new();
    for _ in 0..4 {
        let client = server.root("argos", "chain").await;
        let stages = stages.clone();
        let stages: Vec<StageSpec<'static>> = stages
            .into_iter()
            .map(|s| StageSpec {
                operation: if s.operation == "a" { "a" } else { "b" },
                deps: s.deps,
            })
            .collect();
        handles.push(tokio::spawn(async move {
            jobs::ensure_chain(&client, "art", "rev1", &stages, now)
                .await
                .unwrap()
                .value
        }));
    }
    let mut chains = Vec::new();
    for h in handles {
        chains.push(h.await.unwrap());
    }
    assert_eq!(chains.iter().filter(|c| c.created).count(), 1);
    assert!(chains
        .iter()
        .all(|c| c.job_id == chains[0].job_id && c.generation == 1));
    assert_eq!(count(&db, "brief_run").await, 1);
    // Replay attaches; a new revision supersedes and cancels the old tasks.
    let replay = jobs::ensure_chain(&db, "art", "rev1", &stages, now)
        .await
        .unwrap()
        .value;
    assert!(!replay.created);
    let next = jobs::ensure_chain(&db, "art", "rev2", &stages, now)
        .await
        .unwrap()
        .value;
    assert!(next.created && next.generation == 2);
    let old_open: i64 = scalar(&db, &format!(
        "RETURN count(SELECT id FROM task WHERE job = type::record('job', '{}') AND state = 'queued')",
        chains[0].job_id
    )).await;
    assert_eq!(old_open, 0);
}

// --- site 7: stage commit (intel_recon/brief_pipeline.rs:451) -----------------

#[tokio::test]
async fn stage_commit_after_epoch_bump_publishes_nothing_and_receipt_replays() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "stage").await;
    let now = Utc::now();
    jobs::create_job(&db, &job("j", None, now), &[task("t", "j", "p", 0, now)])
        .await
        .unwrap();
    let stale = claim(&db, "p", "w", now).await.unwrap();
    let later = now + Duration::seconds(LEASE * 2);
    jobs::interrupt_expired_leases(&db, later).await.unwrap();
    let fresh_claim = claim(&db, "p", "w2", later).await.unwrap();
    assert_eq!(fresh_claim.lease_epoch, stale.lease_epoch + 2);
    let out = jobs::commit_stage(&db, &stale, "{\"x\":1}", "h", later, "stage:t:1")
        .await
        .unwrap()
        .value;
    assert_eq!(out, Publish::LeaseLost);
    assert_eq!(count(&db, "stage_output").await, 0);
    let key = format!("stage:t:{}", fresh_claim.lease_epoch);
    for _ in 0..2 {
        let out = jobs::commit_stage(&db, &fresh_claim, "{\"x\":2}", "h2", later, &key)
            .await
            .unwrap()
            .value;
        assert_eq!(out, Publish::Committed);
    }
    assert_eq!(count(&db, "stage_output").await, 1);
    let state: String = scalar(&db, "SELECT VALUE state FROM ONLY task:t").await;
    assert_eq!(state, "completed");
}

// --- brain_neighborhood_brief_exec.rs:660 -----------------------------------

#[tokio::test]
async fn neighborhood_publication_is_fenced_and_replay_is_harmless() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "neighborhood").await;
    let now = Utc::now();
    jobs::create_job(&db, &job("j", None, now), &[task("t", "j", "p", 0, now)])
        .await
        .unwrap();
    let c = claim(&db, "p", "w", now).await.unwrap();
    let mut wrong = c.clone();
    wrong.lease_epoch += 1;
    assert_eq!(
        jobs::publish_neighborhood(&db, &wrong, "b", "r", "h", now)
            .await
            .unwrap()
            .value,
        Publish::LeaseLost
    );
    for _ in 0..2 {
        assert_eq!(
            jobs::publish_neighborhood(&db, &c, "b", "r", "h", now)
                .await
                .unwrap()
                .value,
            Publish::Committed
        );
    }
    assert_eq!(count(&db, "neighborhood_brief").await, 1);
}

// --- scheduler.rs:157 try_elect ----------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exactly_one_scheduler_wins_and_takes_over_after_expiry() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "sched").await;
    let now = Utc::now();
    let mut handles = Vec::new();
    for i in 0..4 {
        let client = server.root("argos", "sched").await;
        handles.push(tokio::spawn(async move {
            jobs::try_elect(&client, &format!("p{i}"), 30, now)
                .await
                .unwrap()
                .value
        }));
    }
    let mut winners = 0;
    for h in handles {
        winners += h.await.unwrap().elected as usize;
    }
    assert_eq!(winners, 1);
    let holder: String = scalar(
        &db,
        "SELECT VALUE owner FROM ONLY scheduler_lease:singleton",
    )
    .await;
    let renew = jobs::try_elect(&db, &holder, 30, now + Duration::seconds(10))
        .await
        .unwrap()
        .value;
    assert!(renew.elected && renew.epoch == 1);
    let other = if holder == "p0" { "p1" } else { "p0" };
    assert!(
        !jobs::try_elect(&db, other, 30, now + Duration::seconds(20))
            .await
            .unwrap()
            .value
            .elected
    );
    let take = jobs::try_elect(&db, other, 30, now + Duration::seconds(45))
        .await
        .unwrap()
        .value;
    assert!(take.elected && take.epoch == 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_repository_scheduler_election_avoids_self_contention() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "sched_shared_repo").await;
    let now = Utc::now();
    let mut handles = Vec::new();
    for _ in 0..16 {
        let repo = repo.clone();
        handles.push(tokio::spawn(async move {
            repo.scheduler_elected("shared-owner", LEASE, now).await
        }));
    }
    for handle in handles {
        assert!(handle.await.unwrap().unwrap());
    }
    assert_eq!(
        scalar::<String>(
            repo.db(),
            "SELECT VALUE owner FROM ONLY scheduler_lease:singleton",
        )
        .await,
        "shared-owner"
    );
}

// --- claim window: approximately FIFO, never across a priority level ---------

#[tokio::test]
async fn claim_window_never_crosses_a_priority_level() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "prio").await;
    let now = Utc::now();
    // Buckets smaller and larger than the 32-task window, interleaved by age.
    let mut specs = Vec::new();
    for i in 0..60 {
        let priority = match i % 6 {
            0 => 0,
            1 | 2 => 2,
            _ => 1,
        };
        specs.push((
            format!("p{i:03}"),
            priority,
            now - Duration::seconds(600 - i),
        ));
    }
    let tasks: Vec<NewTask> = specs
        .iter()
        .map(|(id, p, at)| task(id, "prio", "p", *p, *at))
        .collect();
    jobs::create_job(&db, &job("prio", None, now), &tasks)
        .await
        .unwrap();
    // Every shard takes turns, so every offset in the window is exercised.
    let mut seen = Vec::new();
    for n in 0.. {
        let owner = format!("w{}", n % 8);
        match claim(&db, "p", &owner, now).await {
            Some(t) => seen.push(specs.iter().find(|(id, _, _)| *id == t.id).unwrap().1),
            None => break,
        }
    }
    assert_eq!(seen.len(), 60);
    assert!(
        seen.windows(2).all(|w| w[0] <= w[1]),
        "a lower-priority task was claimed while a higher one was queued: {seen:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn oldest_queued_task_is_claimed_within_the_window() {
    let _serial = CONCURRENT.lock().await;
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "fifo").await;
    let now = Utc::now();
    let ids: Vec<String> = (0..200).map(|i| format!("f{i:03}")).collect();
    // f000 is the oldest; ids are inserted newest first so storage order
    // does not favour it.
    let tasks: Vec<NewTask> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(i, id)| task(id, "fifo", "p", 0, now - Duration::seconds(1000 - i as i64)))
        .collect();
    jobs::create_job(&db, &job("fifo", None, now), &tasks)
        .await
        .unwrap();
    let seq = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut handles = Vec::new();
    for c in 0..8 {
        let client = server.root("argos", "fifo").await;
        let seq = seq.clone();
        handles.push(tokio::spawn(async move {
            let owner = format!("w{c}");
            let mut got = Vec::new();
            for n in 0.. {
                let key = format!("claim:{owner}:{n}");
                match jobs::claim_next(&client, "p", &owner, LEASE, now, &key).await {
                    Ok(c) => match c.value {
                        Some(t) => {
                            let at = seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            got.push((at, t.id));
                        }
                        None => break,
                    },
                    Err(TxError::Contention { .. }) => {}
                    Err(e) => panic!("claim failed: {e}"),
                }
            }
            got
        }));
    }
    let mut all = Vec::new();
    for h in handles {
        all.extend(h.await.unwrap());
    }
    assert_eq!(all.len(), 200);
    let (at, _) = all.iter().find(|(_, id)| id == "f000").unwrap();
    assert!(*at < 32, "oldest task claimed only at claim {at}");
}

#[tokio::test]
async fn same_owner_reclaim_under_a_new_key_adds_no_attempt() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "reclaim").await;
    let now = Utc::now();
    jobs::create_job(&db, &job("j", None, now), &[task("t", "j", "p", 0, now)])
        .await
        .unwrap();
    let first = jobs::claim_next(&db, "p", "w", LEASE, now, "k1")
        .await
        .unwrap()
        .value
        .expect("claimed");
    let again = jobs::claim_task(&db, "p", "t", "w", LEASE, now, "k2")
        .await
        .unwrap()
        .value;
    assert!(again.is_none(), "a running task is not claimed again");
    assert!(jobs::claim_next(&db, "p", "w", LEASE, now, "k3")
        .await
        .unwrap()
        .value
        .is_none());
    assert_eq!(count(&db, "attempt").await, 1, "no duplicate attempt");
    let replay = jobs::claim_next(&db, "p", "w", LEASE, now, "k1")
        .await
        .unwrap()
        .value
        .expect("receipt replay");
    assert_eq!(
        (replay.id, replay.lease_epoch),
        (first.id, first.lease_epoch)
    );
    assert_eq!(count(&db, "attempt").await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn alternating_two_pools_keeps_each_pools_starvation_bound() {
    let _serial = CONCURRENT.lock().await;
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "alt").await;
    let now = Utc::now();
    let pools = ["alt_a", "alt_b"];
    let ids: Vec<(String, &str, i64)> = pools
        .iter()
        .flat_map(|p| (0..100).map(move |i| (format!("{p}{i:03}"), *p, i)))
        .collect();
    // Oldest first by created_at, inserted newest first.
    let tasks: Vec<NewTask> = ids
        .iter()
        .rev()
        .map(|(id, p, i)| task(id, "alt", p, 0, now - Duration::seconds(1000 - i)))
        .collect();
    jobs::create_job(&db, &job("alt", None, now), &tasks)
        .await
        .unwrap();
    let seqs = std::sync::Arc::new([
        std::sync::atomic::AtomicUsize::new(0),
        std::sync::atomic::AtomicUsize::new(0),
    ]);
    let mut handles = Vec::new();
    for c in 0..8 {
        let client = server.root("argos", "alt").await;
        let seqs = seqs.clone();
        handles.push(tokio::spawn(async move {
            let owner = format!("w{c}");
            let mut got = Vec::new();
            let mut empty = [false, false];
            for n in 0.. {
                let which = n % 2;
                if empty[0] && empty[1] {
                    break;
                }
                if empty[which] {
                    continue;
                }
                let key = format!("claim:{owner}:{n}");
                match jobs::claim_next(&client, pools[which], &owner, LEASE, now, &key).await {
                    Ok(r) => match r.value {
                        Some(t) => {
                            let at = seqs[which].fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            got.push((which, at, t.id));
                        }
                        None => empty[which] = true,
                    },
                    Err(TxError::Contention { .. }) => {}
                    Err(e) => panic!("claim failed: {e}"),
                }
            }
            got
        }));
    }
    let mut all = Vec::new();
    for h in handles {
        all.extend(h.await.unwrap());
    }
    assert_eq!(all.len(), 200);
    for (which, pool) in pools.iter().enumerate() {
        let oldest = format!("{pool}000");
        let (_, at, _) = all.iter().find(|(_, _, id)| *id == oldest).unwrap();
        eprintln!("ALT-POOL {pool} oldest_at={at}");
        assert!(*at < 32, "{pool}: oldest task claimed only at claim {at}");
        assert_eq!(all.iter().filter(|(w, _, _)| *w == which).count(), 100);
    }
}

/// Deterministic form: one worker strictly alternating two pools. With a
/// process-wide head counter every head claim lands on one pool, and the
/// other pool's oldest task waits until the queue drains to it.
#[tokio::test]
async fn one_worker_alternating_two_pools_reaches_both_heads() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "alt1").await;
    let now = Utc::now();
    let pools = ["alt1_a", "alt1_b"];
    let ids: Vec<(String, &str, i64)> = pools
        .iter()
        .flat_map(|p| (0..64).map(move |i| (format!("{p}{i:03}"), *p, i)))
        .collect();
    let tasks: Vec<NewTask> = ids
        .iter()
        .rev()
        .map(|(id, p, i)| task(id, "alt1", p, 0, now - Duration::seconds(1000 - i)))
        .collect();
    jobs::create_job(&db, &job("alt1", None, now), &tasks)
        .await
        .unwrap();
    let mut first_at = [None, None];
    for n in 0..64usize {
        for (which, pool) in pools.iter().enumerate() {
            let key = format!("claim:w:{which}:{n}");
            let t = jobs::claim_next(&db, pool, "w", LEASE, now, &key)
                .await
                .unwrap()
                .value
                .expect("claimed");
            if t.id == format!("{pool}000") {
                first_at[which] = Some(n);
            }
        }
    }
    eprintln!("ALT1 oldest_at={first_at:?}");
    for (which, pool) in pools.iter().enumerate() {
        let at = first_at[which].expect("oldest claimed");
        assert!(at < HEAD_BOUND, "{pool}: oldest claimed only at claim {at}");
    }
}

// ---------------------------------------------------------------------------
// Counters
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn counter_allocations_are_unique_gapless_and_replayable() {
    let _serial = CONCURRENT.lock().await;
    use argos_osint_core::storage::counters;
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "counters").await;
    counters::apply_schema(&db).await.unwrap();
    assert_eq!(counters::current(&db, "c").await.unwrap(), 0);
    let first = counters::allocate(&db, "c", "alloc:k1")
        .await
        .unwrap()
        .value;
    // Replay of the same key (an unknown commit result) returns the same value.
    assert_eq!(
        counters::allocate(&db, "c", "alloc:k1")
            .await
            .unwrap()
            .value,
        first
    );
    assert_eq!(first, 1);
    // A rolled-back allocation gives its value back.
    let aborted = run_tx(&db, RetryPolicy::default(), |tx| async move {
        counters::next_in(&tx, "c").await?;
        Err::<(), _>(TxError::Abort("rollback".into()))
    })
    .await;
    assert!(matches!(aborted, Err(TxError::Abort(_))));
    assert_eq!(counters::current(&db, "c").await.unwrap(), 1);

    let mut handles = Vec::new();
    for w in 0..8 {
        let client = server.root("argos", "counters").await;
        handles.push(tokio::spawn(async move {
            let mut got = Vec::new();
            for i in 0..10 {
                let r = counters::allocate(&client, "c", &format!("alloc:{w}:{i}"))
                    .await
                    .unwrap_or_else(|e| panic!("allocate: {e}"));
                got.push((r.value, r.retries));
            }
            got
        }));
    }
    let mut all = vec![first];
    let mut max_retries = 0;
    for h in handles {
        for (v, retries) in h.await.unwrap() {
            all.push(v);
            max_retries = max_retries.max(retries);
        }
    }
    eprintln!("COUNTER-RACE max_retries={max_retries}");
    all.sort();
    assert_eq!(all, (1..=81).collect::<Vec<i64>>(), "unique and gapless");
    assert_eq!(counters::current(&db, "c").await.unwrap(), 81);
    // Receipts are per counter: the same op_key on another counter
    // allocates there (and replays there) instead of colliding.
    for _ in 0..2 {
        assert_eq!(
            counters::allocate(&db, "d", "alloc:k1")
                .await
                .unwrap()
                .value,
            1
        );
    }
    assert_eq!(counters::current(&db, "c").await.unwrap(), 81);
}

// ---------------------------------------------------------------------------
// Index change outbox
// ---------------------------------------------------------------------------

fn change<'a>(id: &'a str, rev: &'a str, generation: &'a str) -> outbox::NewChange<'a> {
    outbox::NewChange {
        record_kind: "memory",
        record_id: id,
        revision: rev,
        operation: "index_upsert",
        generation,
        content_hash: "",
        task_id: "",
        job_id: "",
    }
}

#[tokio::test]
async fn outbox_rows_commit_with_their_change_and_replay_by_op_key() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "outbox").await;
    outbox::apply_schema(&db).await.unwrap();
    db.query("DEFINE TABLE note SCHEMALESS")
        .await
        .unwrap()
        .check()
        .unwrap();
    let now = Utc::now();

    // The change and its row commit together, or neither does.
    let aborted = run_tx(&db, RetryPolicy::default(), |tx| async move {
        tx.query("UPSERT note:m0 SET body = 'x'").await?.check()?;
        outbox::enqueue_in(&tx, &change("m0", "r1", "g1"), "ix:m0:r1", now).await?;
        Err::<(), _>(TxError::Abort("rollback".into()))
    })
    .await;
    assert!(matches!(aborted, Err(TxError::Abort(_))));
    assert_eq!(count(&db, "index_change").await, 0);
    assert_eq!(count(&db, "note").await, 0);

    let a = outbox::enqueue(&db, &change("m1", "r1", "g1"), "ix:m1:r1", now)
        .await
        .unwrap()
        .value
        .seq;
    let b = outbox::enqueue(&db, &change("m2", "r1", "g1"), "ix:m2:r1", now)
        .await
        .unwrap()
        .value
        .seq;
    assert_eq!((a, b), (1, 2), "the rolled-back change left no seq gap");
    // Replay after an unknown commit result: same row, same seq, no new row.
    let replay = outbox::enqueue(&db, &change("m1", "r1", "g1"), "ix:m1:r1", now)
        .await
        .unwrap()
        .value
        .seq;
    assert_eq!(replay, a);
    assert_eq!(count(&db, "index_change").await, 2);
    // Reusing an op_key for other work is an error, not a silent no-op.
    for other in [change("m9", "r1", "g1"), change("m1", "r2", "g1")] {
        let err = outbox::enqueue(&db, &other, "ix:m1:r1", now).await;
        assert!(matches!(err, Err(TxError::Abort(_))), "{err:?}");
    }
    assert_eq!(count(&db, "index_change").await, 2);

    let pending = outbox::pending(&db, 0, 10).await.unwrap();
    assert_eq!(
        pending.iter().map(|c| c.seq).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        outbox::pending(&db, 1, 10).await.unwrap().len(),
        1,
        "cursor"
    );

    // A stale worker's ack is rejected; a repeated ack is harmless.
    let ack = |rev: &'static str, generation: &'static str| {
        let db = db.clone();
        async move {
            outbox::ack(&db, "ix:m1:r1", rev, generation, "completed", "", now)
                .await
                .unwrap()
                .value
        }
    };
    assert_eq!(ack("r0", "g1").await, outbox::Ack::Stale);
    assert_eq!(ack("r1", "g0").await, outbox::Ack::Stale);
    assert_eq!(ack("r1", "g1").await, outbox::Ack::Done);
    assert_eq!(ack("r1", "g1").await, outbox::Ack::AlreadyDone);
    assert_eq!(
        outbox::get(&db, "ix:m1:r1").await.unwrap().unwrap().state,
        "completed"
    );
    assert_eq!(
        outbox::pending(&db, 0, 10)
            .await
            .unwrap()
            .iter()
            .map(|c| c.seq)
            .collect::<Vec<_>>(),
        vec![2]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_outbox_enqueues_get_distinct_ordered_seqs() {
    let _serial = CONCURRENT.lock().await;
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "outbox_race").await;
    outbox::apply_schema(&db).await.unwrap();
    let now = Utc::now();
    let mut handles = Vec::new();
    for w in 0..8 {
        let client = server.root("argos", "outbox_race").await;
        handles.push(tokio::spawn(async move {
            for i in 0..10 {
                let id = format!("w{w}i{i}");
                outbox::enqueue(&client, &change(&id, "r", "g"), &format!("ix:{id}"), now)
                    .await
                    .unwrap_or_else(|e| panic!("enqueue: {e}"));
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    let seqs: Vec<i64> = outbox::pending(&db, 0, 200)
        .await
        .unwrap()
        .iter()
        .map(|c| c.seq)
        .collect();
    assert_eq!(seqs, (1..=80).collect::<Vec<i64>>());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn equivalent_index_work_from_different_callers_coalesces_into_one_row() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "outbox_coalesce").await;
    outbox::apply_schema(&db).await.unwrap();
    let now = Utc::now();
    // Two callers with their own op_keys queue the same work at once;
    // "upsert" and "index_upsert" normalize to one operation.
    let mut handles = Vec::new();
    for (caller, op) in [("a", "upsert"), ("b", "index_upsert")] {
        let client = server.root("argos", "outbox_coalesce").await;
        handles.push(tokio::spawn(async move {
            let c = outbox::NewChange {
                operation: op,
                ..change("m1", "r1", "g1")
            };
            outbox::enqueue(&client, &c, &format!("ix:{caller}"), now)
                .await
                .unwrap()
                .value
        }));
    }
    let mut got = Vec::new();
    for h in handles {
        got.push(h.await.unwrap());
    }
    assert_eq!(count(&db, "index_change").await, 1, "one row: {got:?}");
    assert_eq!(got[0].key, got[1].key);
    assert_eq!(got.iter().filter(|e| e.created).count(), 1);
    let key = got[0].key.clone();

    // Still coalesces while running or blocked.
    for state in ["running", "blocked"] {
        assert!(
            outbox::set_active_state(&db, &key, state, now)
                .await
                .unwrap()
                .value
        );
        let again = outbox::enqueue(&db, &change("m1", "r1", "g1"), &format!("ix:{state}"), now)
            .await
            .unwrap()
            .value;
        assert_eq!((again.key.as_str(), again.created), (key.as_str(), false));
    }
    // Another revision is different work.
    let other = outbox::enqueue(&db, &change("m1", "r2", "g1"), "ix:r2", now)
        .await
        .unwrap()
        .value;
    assert!(other.created);

    // Once terminal, the same work queues a new row.
    assert_eq!(
        outbox::ack(&db, &key, "r1", "g1", "completed", "", now)
            .await
            .unwrap()
            .value,
        outbox::Ack::Done
    );
    let fresh_row = outbox::enqueue(&db, &change("m1", "r1", "g1"), "ix:later", now)
        .await
        .unwrap()
        .value;
    assert!(fresh_row.created);
    assert_eq!(fresh_row.key, "ix:later");
    assert_eq!(count(&db, "index_change").await, 3);
}

// ---------------------------------------------------------------------------
// Process registry
// ---------------------------------------------------------------------------

/// Pretend `task` was claimed by a worker of process `proc` (one test binary
/// is one process, so other processes are simulated by restamping).
async fn stamp_process(db: &Surreal<Any>, task: &str, proc: &str) {
    db.query("UPDATE type::record('task', $t) SET process_owner = $p")
        .bind(("t", task.to_string()))
        .bind(("p", proc.to_string()))
        .await
        .unwrap()
        .check()
        .unwrap();
}

#[tokio::test]
async fn gone_processes_tasks_are_recovered_once_and_fenced() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "processes").await;
    processes::apply_schema(&db).await.unwrap();
    let me = argos_osint_core::scheduler::process_owner();
    let t0 = Utc::now();
    let ids = ["pa", "pb", "pc", "w0", "w1", "w2"];
    let tasks: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| task(id, "pj", "p", 0, t0 + Duration::seconds(i as i64)))
        .collect();
    jobs::create_job(&db, &job("pj", None, t0), &tasks)
        .await
        .unwrap();
    for p in [me.as_str(), "dead", "alive"] {
        processes::beat(&db, p, 1, t0).await.unwrap();
    }
    // Long leases, so only the registry (not lease expiry) can recover them.
    // Leases are held by per-worker owners, never by process ids.
    let mut claimed = std::collections::HashMap::new();
    for (i, id) in ids.iter().enumerate() {
        let worker = format!("w{i}");
        let c = jobs::claim_task(&db, "p", id, &worker, 3600, t0, &format!("c:{id}"))
            .await
            .unwrap()
            .value
            .unwrap();
        claimed.insert(*id, c);
    }
    let stamped: String = scalar(&db, "SELECT VALUE process_owner FROM ONLY task:w0").await;
    assert_eq!(stamped, me, "a claim stamps this process");
    stamp_process(&db, "pa", "dead").await;
    stamp_process(&db, "pb", "alive").await;
    // A process that never registered is gone too.
    stamp_process(&db, "pc", "ghost").await;

    let t1 = t0 + Duration::seconds(processes::PROCESS_STALE_SECS + 5);
    // My own beat is stale too: a database outage, not dead owners.
    let r = processes::recover_orphans(&db, &me, t1)
        .await
        .unwrap()
        .value;
    assert!(r.skipped_self_stale);
    assert_eq!(r.tasks, 0);

    processes::beat(&db, &me, 1, t1).await.unwrap();
    processes::beat(&db, "alive", 1, t1).await.unwrap();
    // A replayed old beat never moves the heartbeat back.
    processes::beat(&db, "alive", 1, t0).await.unwrap();
    let r = processes::recover_orphans(&db, &me, t1)
        .await
        .unwrap()
        .value;
    assert_eq!((r.tasks, r.processes, r.skipped_self_stale), (2, 1, false));
    // Replay: a second pass finds nothing more.
    let r = processes::recover_orphans(&db, &me, t1)
        .await
        .unwrap()
        .value;
    assert_eq!((r.tasks, r.processes), (0, 0));

    let state = |id: &'static str| {
        let db = db.clone();
        async move { scalar::<String>(&db, &format!("SELECT VALUE state FROM ONLY task:{id}")).await }
    };
    assert_eq!(state("pa").await, "queued");
    assert_eq!(state("pc").await, "queued");
    assert_eq!(
        state("pb").await,
        "running",
        "a live process keeps its task"
    );
    let epoch: i64 = scalar(&db, "SELECT VALUE lease_epoch FROM ONLY task:pa").await;
    assert_eq!(
        epoch,
        claimed["pa"].lease_epoch + 1,
        "recovered exactly once"
    );
    let cleared: String = scalar(&db, "SELECT VALUE process_owner FROM ONLY task:pa").await;
    assert_eq!(cleared, "");
    // The gone processes' workers are fenced; live leases still renew.
    for (id, live) in [("pa", false), ("pc", false), ("pb", true)] {
        assert_eq!(
            jobs::renew_lease(&db, &claimed[id], 3600, t1)
                .await
                .unwrap()
                .value,
            live,
            "{id}"
        );
    }
    // My own per-worker leases (w0..w2, lease_owner != my process id)
    // survive while I beat.
    for id in ["w0", "w1", "w2"] {
        assert_eq!(state(id).await, "running", "{id}");
        assert!(
            jobs::renew_lease(&db, &claimed[id], 3600, t1)
                .await
                .unwrap()
                .value
        );
    }
    let open: i64 = scalar(
        &db,
        "RETURN count(SELECT * FROM attempt WHERE outcome = 'owner_gone')",
    )
    .await;
    assert_eq!(open, 2);
    assert_eq!(count(&db, "process").await, 2, "the dead row is removed");
}

#[tokio::test]
async fn blocked_claim_page_keeps_paging_to_eligible_work() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = fresh(&server, "blocked_head_pages").await;
    let pool = jobs::POOL_INTEL_BRIEF;
    let at = Utc::now() - Duration::minutes(10);
    // Job `busy` holds a running dependent stage, so none of its queued brief
    // stages can be claimed; they fill the whole first claim page.
    let ids: Vec<String> = (0..jobs::CLAIM_PAGE).map(|i| format!("b{i:02}")).collect();
    let mut tasks = vec![task("d", "busy", "x", 0, at), {
        let mut r = task("r", "busy", "x", 0, at);
        r.deps = vec!["d"];
        r
    }];
    for id in &ids {
        tasks.push(task(id, "busy", pool, 0, at));
    }
    jobs::create_job(&db, &job("busy", None, at), &tasks)
        .await
        .unwrap();
    db.query("UPDATE task:d SET state = 'completed'; UPDATE task:r SET state = 'running';")
        .await
        .unwrap()
        .check()
        .unwrap();
    // An eligible brief stage in another job sorts past CLAIM_PAGE.
    let later = at + Duration::minutes(1);
    jobs::create_job(
        &db,
        &job("free", None, later),
        &[task("late", "free", pool, 0, later)],
    )
    .await
    .unwrap();
    let got = claim(&db, pool, "w", Utc::now()).await;
    assert_eq!(got.map(|t| t.id), Some("late".to_string()));
}
