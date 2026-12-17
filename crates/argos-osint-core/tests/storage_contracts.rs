//! Storage contracts for the SurrealDB migration (phase 1, foundation).
//!
//! These tests run against a real, pinned SurrealDB 3.3.4 server on loopback,
//! with RocksDB on disk, sync on every commit and versioning off. Each test
//! starts its own server in a fresh temporary directory and stops it at the end.
//!
//! Two modes, both through `Surreal<Any>`, selected by `ARGOS_SURREAL_MODE`:
//!
//! - `server` (default): the server binary comes from `ARGOS_SURREAL_BIN`;
//!   `scripts/test_surreal.py` downloads, verifies and passes it. Without it
//!   every test prints a skip message and passes, unless
//!   `ARGOS_SURREAL_REQUIRED=1`, which turns a missing server into a failure
//!   (CI sets it).
//! - `embedded` (needs the `embedded` feature): an in-process RocksDB datastore
//!   in a temp dir; "restart" drops every client and reopens the directory.
//!   The authentication contract does not apply (no network sign-in).
//!
//! Nothing here touches an Argos home, `argos.db` or `memory_lancedb/`.
#![cfg(feature = "surreal")]

#[path = "support/qa_interruptions.rs"]
mod qa_interruptions;
mod support;
#[path = "support/workstation.rs"]
mod workstation;

use argos_osint_core::storage;
use argos_osint_core::storage::inbox_qa as qa;
use argos_osint_core::storage::tx::TxError;
use fleetworks_contracts::chat::QaModelTarget;
use fleetworks_contracts::chat::QaTurnState;
use fleetworks_contracts::qa_worker::QaContextUsage;
use support::*;
use surrealdb::engine::any::{connect, Any};
use surrealdb::opt::auth::Root;
use surrealdb::types::{QueryError, SurrealValue};
use surrealdb::Surreal;
use workstation::{register, start_qa_fixture};

#[tokio::test]
async fn authentication_rejects_bad_and_missing_credentials() {
    let Some(server) = Server::start() else {
        return;
    };
    if server.embedded {
        eprintln!("storage_contracts: authentication is not applicable in embedded mode");
        return;
    }
    let address = format!("ws://127.0.0.1:{}", server.port);

    let wrong = connect(address.as_str()).await.expect("connect");
    let error = wrong
        .signin(Root {
            username: "root".into(),
            password: "not-the-password".into(),
        })
        .await
        .expect_err("a wrong password must not sign in");
    eprintln!(
        "wrong password -> kind={} message={}",
        error.kind_str(),
        error.message()
    );
    assert!(
        error.is_not_allowed(),
        "wrong password kind: {}",
        error.kind_str()
    );

    let db = server.root("argos", "contracts").await;
    db.query("DEFINE TABLE probe SCHEMALESS")
        .await
        .unwrap()
        .check()
        .unwrap();

    let anonymous = connect(address.as_str()).await.expect("connect");
    anonymous
        .use_ns("argos")
        .use_db("contracts")
        .await
        .expect("use ns/db");
    let result = anonymous
        .query("CREATE probe:1 SET ok = true")
        .await
        .and_then(|r| r.check());
    let denied = result.expect_err("an unauthenticated client must not write");
    eprintln!(
        "anonymous write -> kind={} message={}",
        denied.kind_str(),
        denied.message()
    );
    assert!(
        denied.is_not_allowed(),
        "anonymous write kind {}",
        denied.kind_str()
    );

    assert_eq!(
        count(&db, "probe").await,
        0,
        "the rejected write must not land"
    );
    db.query("CREATE probe:1 SET ok = true")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(count(&db, "probe").await, 1);
}

#[tokio::test]
async fn cancelled_and_failed_transactions_roll_back() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.root("argos", "contracts").await;

    // SurrealDB 3 rejects reads of undefined tables, so schema comes first.
    db.query("DEFINE TABLE item SCHEMALESS")
        .await
        .unwrap()
        .check()
        .unwrap();

    // SDK transaction handle, cancelled explicitly.
    let tx = db.clone().begin().await.expect("begin");
    tx.query("CREATE item:1 SET n = 1; CREATE item:2 SET n = 2")
        .await
        .expect("query in tx")
        .check()
        .expect("statements in tx");
    tx.cancel().await.expect("cancel");
    assert_eq!(
        count(&db, "item").await,
        0,
        "cancel must roll back every write"
    );

    // An in-query transaction that fails part-way writes nothing, and the
    // failure is reported per statement even though the transport succeeded.
    let response = db
        .query("BEGIN; CREATE item:3 SET n = 3; THROW 'abort'; CREATE item:4 SET n = 4; COMMIT;")
        .await
        .expect("transport succeeds");
    let mut response = response;
    let errors = response.take_errors();
    assert!(
        !errors.is_empty(),
        "the failed transaction must report statement errors"
    );
    assert_eq!(
        count(&db, "item").await,
        0,
        "a failed transaction must roll back"
    );

    // Committed work stays.
    let tx = db.clone().begin().await.expect("begin");
    tx.query("CREATE item:5 SET n = 5")
        .await
        .unwrap()
        .check()
        .unwrap();
    tx.commit().await.expect("commit");
    assert_eq!(count(&db, "item").await, 1);
}

#[tokio::test]
async fn concurrent_writes_surface_a_retryable_conflict() {
    let Some(server) = Server::start() else {
        return;
    };
    let first = server.root("argos", "contracts").await;
    let second = server.root("argos", "contracts").await;
    first
        .query("CREATE lease:scheduler SET owner = NONE, epoch = 0")
        .await
        .unwrap()
        .check()
        .unwrap();

    let tx1 = first.clone().begin().await.expect("begin 1");
    let tx2 = second.clone().begin().await.expect("begin 2");
    // Both read the same guard record, then both claim it.
    tx1.query("SELECT * FROM lease:scheduler")
        .await
        .unwrap()
        .check()
        .unwrap();
    tx2.query("SELECT * FROM lease:scheduler")
        .await
        .unwrap()
        .check()
        .unwrap();
    tx1.query("UPDATE lease:scheduler SET owner = 'one', epoch += 1")
        .await
        .unwrap()
        .check()
        .unwrap();
    let late = tx2
        .query("UPDATE lease:scheduler SET owner = 'two', epoch += 1")
        .await
        .and_then(|r| r.check());
    tx1.commit().await.expect("first claimant commits");
    let conflict = match late {
        Err(error) => {
            let _ = tx2.cancel().await;
            error
        }
        Ok(_) => tx2
            .commit()
            .await
            .expect_err("the second claimant must not commit"),
    };
    eprintln!(
        "conflict -> kind={} message={}",
        conflict.kind_str(),
        conflict.message()
    );
    // Raw form differs per engine (server: Query/TransactionConflict;
    // embedded 3.3.4: Internal with only a "can be retried" message).
    // storage::error::normalize gives both the one structured form.
    if server.embedded {
        assert!(
            conflict.is_internal(),
            "raw embedded kind: {}",
            conflict.kind_str()
        );
    }
    assert!(
        storage::error::is_conflict(&conflict),
        "{}",
        conflict.message()
    );
    let conflict = storage::error::normalize(conflict);
    assert!(
        conflict.is_query(),
        "conflict kind: {}",
        conflict.kind_str()
    );
    assert_eq!(
        conflict.query_details(),
        Some(&QueryError::TransactionConflict),
        "a write conflict must be the structured, retryable TransactionConflict"
    );

    let mut response = first
        .query("SELECT VALUE owner FROM ONLY lease:scheduler; SELECT VALUE epoch FROM ONLY lease:scheduler")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(
        response.take::<Option<String>>(0).unwrap().as_deref(),
        Some("one")
    );
    assert_eq!(
        response.take::<Option<i64>>(1).unwrap(),
        Some(1),
        "exactly one claim landed"
    );
}

fn unit(seed: usize) -> Vec<f32> {
    // Deterministic, distinct, normalised 384-dimensional vectors.
    let mut v: Vec<f32> = (0..DIM)
        .map(|i| (((i * 31 + seed * 17) % 97) as f32) - 48.0)
        .collect();
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter_mut().for_each(|x| *x /= norm);
    v
}

fn cosine_distance(a: &[f32], b: &[f32]) -> f32 {
    1.0 - a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>()
}

#[derive(Debug, SurrealValue)]
struct Hit {
    key: String,
    kind: String,
    d: f64,
}

async fn define_embeddings(db: &Surreal<Any>) {
    storage::embeddings::apply_schema(db)
        .await
        .expect("define DISKANN index");
}

fn row<'a>(
    key: &'a str,
    kind: &'a str,
    generation: i64,
    v: &'a [f32],
) -> storage::embeddings::Embedding<'a> {
    storage::embeddings::Embedding {
        key,
        kind,
        generation,
        revision: "",
        model: "",
        embedding: v,
    }
}

#[tokio::test]
async fn diskann_f32_384_cosine_filtered_search() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.root("argos", "contracts").await;
    define_embeddings(&db).await;

    let kinds = ["claim", "actor", "inference"];
    for i in 0..60 {
        let (key, v) = (format!("m{i:02}"), unit(i));
        let generation = if i % 5 == 0 { 1 } else { 2 };
        storage::embeddings::put(&db, &row(&key, kinds[i % 3], generation, &v))
            .await
            .expect("embedding write (compaction conflicts are retried)");
    }

    let info = db
        .query("INFO FOR TABLE memory_embeddings")
        .await
        .unwrap()
        .check()
        .unwrap();
    let info = format!("{info:?}");
    assert!(
        info.contains("DISKANN DIMENSION 384 DIST COSINE TYPE F32"),
        "index: {info}"
    );

    // m09 is a generation-2 claim, so it must be its own nearest neighbour.
    let query = unit(9);
    let sql = "SELECT key, kind, vector::distance::knn() AS d FROM memory_embeddings
               WHERE kind = 'claim' AND generation = 2 AND embedding <|5,100|> $q ORDER BY d";
    let mut plan = db
        .query(format!("{sql} EXPLAIN"))
        .bind(("q", query.clone()))
        .await
        .unwrap()
        .check()
        .unwrap();
    let plan: Option<surrealdb::types::Value> = plan.take(0).unwrap();
    let plan = format!("{plan:?}");
    assert!(
        plan.contains("KnnScan") && plan.contains("memory_embedding_diskann"),
        "plan: {plan}"
    );

    let mut response = db
        .query(sql)
        .bind(("q", query.clone()))
        .await
        .unwrap()
        .check()
        .unwrap();
    let hits: Vec<Hit> = response.take(0).unwrap();
    assert_eq!(
        hits.len(),
        5,
        "filtered KNN must still return k hits: {hits:?}"
    );

    // Exact reference: brute-force cosine over the same filtered set.
    let mut exact: Vec<(String, f32)> = (0..60)
        .filter(|i| i % 3 == 0 && i % 5 != 0)
        .map(|i| (format!("m{i:02}"), cosine_distance(&unit(i), &query)))
        .collect();
    exact.sort_by(|a, b| a.1.total_cmp(&b.1));
    for (hit, (key, distance)) in hits.iter().zip(&exact) {
        assert_eq!(hit.kind, "claim");
        assert_eq!(&hit.key, key, "ranked order matches exact cosine: {hits:?}");
        assert!(
            (hit.d as f32 - distance).abs() < 1e-4,
            "distance {} vs exact {distance}",
            hit.d
        );
    }
    assert_eq!(hits[0].key, "m09");
    assert!(
        hits.iter().all(|h| h.key != "m15" && h.key != "m30"),
        "generation-1 claims are filtered out"
    );
    assert!(hits[0].d.abs() < 1e-5, "self-distance is ~0");
}

#[tokio::test]
async fn committed_data_and_indexes_survive_a_server_restart() {
    let Some(mut server) = Server::start() else {
        return;
    };
    {
        let db = server.root("argos", "contracts").await;
        define_embeddings(&db).await;
        // One transaction for the note and the DISKANN write, through the
        // retry runner: a concurrent index compaction can conflict with it.
        let e = unit(1);
        storage::tx::run_tx(&db, storage::tx::RetryPolicy::default(), |tx| {
            let e = e.clone();
            async move {
                tx.query("UPSERT note:keep SET body = 'survives'")
                    .await?
                    .check()?;
                tx.query("UPSERT memory_embeddings:m1 SET key = 'm1', kind = 'claim', generation = 1, embedding = $e")
                    .bind(("e", e))
                    .await?
                    .check()?;
                Ok(())
            }
        })
        .await
        .unwrap();
        let tx = db.clone().begin().await.unwrap();
        tx.query("CREATE note:drop SET body = 'cancelled'")
            .await
            .unwrap()
            .check()
            .unwrap();
        tx.cancel().await.unwrap();
    }
    server.restart();
    assert_on_disk(&server.data_path());
    let log = server.log();
    assert!(
        server.embedded || log.contains("Sync mode: every transaction commit"),
        "sync mode not applied:\n{log}"
    );

    let db = server.root("argos", "contracts").await;
    let mut response = db
        .query("SELECT VALUE body FROM ONLY note:keep; RETURN count(SELECT * FROM note);")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(
        response.take::<Option<String>>(0).unwrap().as_deref(),
        Some("survives")
    );
    assert_eq!(
        response.take::<Option<i64>>(1).unwrap(),
        Some(1),
        "the cancelled write stays gone"
    );
    let mut response = db
        .query("SELECT key, kind, vector::distance::knn() AS d FROM memory_embeddings WHERE embedding <|1,40|> $q")
        .bind(("q", unit(1)))
        .await
        .unwrap()
        .check()
        .unwrap();
    let hits: Vec<Hit> = response.take(0).unwrap();
    assert_eq!(hits.len(), 1, "the DISKANN index answers after restart");
    assert_eq!(hits[0].key, "m1");
}

#[tokio::test]
async fn statement_errors_are_structured() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.root("argos", "contracts").await;
    db.query(
        "DEFINE TABLE actor SCHEMAFULL;
         DEFINE FIELD name ON actor TYPE string;
         DEFINE FIELD alias_key ON actor TYPE string;
         DEFINE INDEX actor_alias_key ON actor FIELDS alias_key UNIQUE;",
    )
    .await
    .unwrap()
    .check()
    .unwrap();

    // Outer transport success is not statement success.
    let mut response = db
        .query("CREATE actor:a SET name = 'A', alias_key = 'k'; CREATE actor:b SET name = 'B', alias_key = 'k'; CREATE actor:c SET name = 3, alias_key = 'c';")
        .await
        .expect("transport succeeds");
    let errors = response.take_errors();
    let duplicate = errors
        .get(&1)
        .expect("duplicate unique key fails statement 1");
    let wrong_type = errors.get(&2).expect("wrong field type fails statement 2");
    eprintln!(
        "duplicate -> kind={} message={}",
        duplicate.kind_str(),
        duplicate.message()
    );
    eprintln!(
        "wrong type -> kind={} message={}",
        wrong_type.kind_str(),
        wrong_type.message()
    );
    assert!(!errors.contains_key(&0), "the first statement succeeded");
    // Server 3.3.4 reports unique-index and field-coercion failures as kind
    // `Internal` with no details, so repositories cannot match a typed variant
    // for them. Pin that here: if a later server adds structured details, this
    // test fails and the repository error mapping should switch to them.
    assert!(
        duplicate.is_internal(),
        "duplicate kind {}",
        duplicate.kind_str()
    );
    assert!(
        duplicate
            .message()
            .contains("`actor_alias_key` already contains"),
        "{}",
        duplicate.message()
    );
    assert!(
        wrong_type.is_internal(),
        "wrong type kind {}",
        wrong_type.kind_str()
    );
    assert!(
        wrong_type
            .message()
            .contains("Couldn't coerce value for field `name`"),
        "{}",
        wrong_type.message()
    );
    assert!(!duplicate.is_connection() && !wrong_type.is_connection());

    // Undefined tables carry typed details.
    let missing = db
        .query("SELECT * FROM never_defined")
        .await
        .unwrap()
        .check()
        .expect_err("undefined table");
    eprintln!(
        "undefined table -> kind={} details={:?}",
        missing.kind_str(),
        missing.not_found_details()
    );
    assert!(
        missing.is_not_found(),
        "undefined table kind {}",
        missing.kind_str()
    );
    assert!(missing.not_found_details().is_some());

    // check() turns any statement error into an Err.
    let checked = db
        .query("CREATE actor:d SET name = 'D', alias_key = 'k'")
        .await
        .unwrap()
        .check();
    assert!(checked.is_err(), "check() must surface the statement error");
    assert_eq!(count(&db, "actor").await, 1);
}

/// DISKANN inserts from several writers run alongside filtered searches. The
/// engine's background compaction conflicts with some inserts; every write
/// must still land through the retry runner, and searches must keep working.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn concurrent_diskann_inserts_with_filtered_search() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.root("argos", "contracts").await;
    define_embeddings(&db).await;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let searches = std::sync::Arc::new(AtomicUsize::new(0));
    // Searches start before any insert.
    let reader = {
        let client = server.root("argos", "contracts").await;
        let (stop, searches) = (stop.clone(), searches.clone());
        tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let hits: Vec<Hit> = client
                    .query("SELECT key, kind, vector::distance::knn() AS d FROM memory_embeddings WHERE kind = 'claim' AND embedding <|3,40|> $q ORDER BY d")
                    .bind(("q", unit(0)))
                    .await
                    .unwrap()
                    .check()
                    .unwrap()
                    .take(0)
                    .unwrap();
                assert!(hits.iter().all(|h| h.kind == "claim"), "{hits:?}");
                searches.fetch_add(1, Ordering::Relaxed);
            }
        })
    };
    let mut writers = Vec::new();
    for w in 0..4usize {
        let client = server.root("argos", "contracts").await;
        let done_searches = searches.clone();
        writers.push(tokio::spawn(async move {
            let mut retries = 0;
            for i in 0..40usize {
                // Insert i waits for search i: every insert overlaps the
                // searches, however fast the writers run.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while done_searches.load(Ordering::Relaxed) < i {
                    // A failed reader stops counting; fail rather than hang.
                    assert!(std::time::Instant::now() < deadline, "searches stalled");
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
                let n = w * 40 + i;
                let (key, v) = (format!("c{n:03}"), unit(n));
                let kind = ["claim", "actor"][n % 2];
                let done = storage::embeddings::put(&client, &row(&key, kind, 2, &v))
                    .await
                    .unwrap_or_else(|e| panic!("write {key}: {e}"));
                retries += done.retries;
            }
            retries
        }));
    }
    let mut retries = 0;
    for w in writers {
        retries += w.await.unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    reader.await.unwrap();
    let searches = searches.load(Ordering::Relaxed);
    eprintln!("DISKANN-CONCURRENT retries={retries} searches={searches}");
    assert!(
        searches >= 40,
        "only {searches} searches overlapped the inserts"
    );
    assert_eq!(count(&db, "memory_embeddings").await, 160);
    for n in [0usize, 77, 158] {
        let hits: Vec<Hit> = db
            .query("SELECT key, kind, vector::distance::knn() AS d FROM memory_embeddings WHERE kind = $k AND embedding <|1,40|> $q")
            .bind(("k", ["claim", "actor"][n % 2]))
            .bind(("q", unit(n)))
            .await
            .unwrap()
            .check()
            .unwrap()
            .take(0)
            .unwrap();
        assert_eq!(
            hits.first().map(|h| h.key.clone()),
            Some(format!("c{n:03}"))
        );
    }
}

#[tokio::test]
async fn qa_selected_generator_seals_all_findings_atomically_under_the_live_lease() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server
        .repo("argos", "workstation_assistant_generator")
        .await;
    let context = register(&repo, "node-a", "research").await;
    let other_context = register(&repo, "node-b", "research").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let enabled = qa::set(
        &repo,
        &actor,
        qa::setting(&repo).await.unwrap().revision,
        true,
    )
    .await
    .unwrap();
    let (request, lease) =
        start_qa_fixture(&repo, &actor, &context, enabled, "generated-batch").await;
    let evidence = qa::start(&repo, &lease).await.unwrap().unwrap().evidence;
    use fleetworks_contracts::chat::QaGeneratorAssetSource;
    use fleetworks_contracts::chat::QaInferenceIdentity;
    use fleetworks_contracts::chat::QaNextRoute;
    use fleetworks_contracts::chat::QaReplyProducer;
    use fleetworks_contracts::chat::QaThinkingTrace;
    use fleetworks_contracts::chat::QaTurnModelReceipt;
    use fleetworks_contracts::chat::QaTurnRequest;
    use fleetworks_contracts::chat::QaTurnStage;
    use fleetworks_contracts::chat::QaWorkerPackSource;
    use fleetworks_contracts::context::MutationContext;
    use fleetworks_contracts::qa_worker::QaInferenceProfile;
    use fleetworks_contracts::qa_worker::QaWorkerPlan;
    use fleetworks_contracts::qa_worker::QaWorkerThinking;

    assert_eq!(
        qa::latest(&repo, &actor).await.unwrap().unwrap().0.stage,
        Some(QaTurnStage::Working),
    );
    let planning = qa::begin_planning(&repo, &lease).await.unwrap().unwrap();
    assert_eq!(
        qa::latest(&repo, &actor).await.unwrap().unwrap().0.stage,
        Some(QaTurnStage::Thinking),
    );
    let ids = evidence
        .request
        .passages
        .iter()
        .map(|p| p.source_id.clone())
        .collect::<Vec<_>>();
    let note = "Answer using the verified observations.".to_owned();
    let mut plan = qa::ResponsePlan {
        task: qa::ResponseTask::ResponsePlan,
        version: 1,
        snapshot: "another-snapshot".into(),
        decision_generation: planning.decision_generation,
        mode: qa::ResponseMode::Current,
        focus: None,
        clarification: None,
        ordered_passages: ids.clone(),
        worker: Some(QaWorkerPlan::new(String::new(), note.clone(), ids, None)),
        thinking: None,
        requires_worker_support: false,
        negotiated: true,
        note,
    };
    assert!(matches!(
        qa::accept_plan(&repo, &lease, &plan).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:invalid_part"
    ));
    plan.snapshot = evidence.binding().unwrap();
    let profile = QaInferenceProfile::default();
    let planned = plan.request(&evidence).unwrap();
    let [text, _] = QaWorkerThinking::records_for(&planned, true).unwrap();
    let expected_trace = QaThinkingTrace::new(text, 1400, 210, 60)
        .with_input_window_tokens(profile.thinking_input_target);
    let mut thinking: QaWorkerThinking = serde_json::from_value(serde_json::json!({
        "turn_id": planned.turn_id,
        "snapshot_id": planned.snapshot_id,
        "text": expected_trace.text,
        "source_ids": QaWorkerThinking::sources_for(&planned),
        "thinking_duration_ms": expected_trace.thinking_duration_ms,
        "input_tokens": expected_trace.input_tokens,
        "output_tokens": expected_trace.output_tokens,
        "profile": profile,
    }))
    .unwrap();
    let text = std::mem::replace(&mut thinking.text, "unsupported model claim".into());
    plan.thinking = Some(thinking.clone());
    assert!(matches!(
        qa::accept_plan(&repo, &lease, &plan).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:invalid_part"
    ));
    thinking.text = text;
    plan.thinking = Some(thinking);
    assert!(qa::accept_plan(&repo, &lease, &plan).await.unwrap());
    assert_eq!(
        plan.request(&evidence).unwrap().thinking.unwrap().text,
        expected_trace.text,
    );
    plan.thinking.as_mut().unwrap().thinking_duration_ms = 9_999;
    assert!(!qa::accept_plan(&repo, &lease, &plan).await.unwrap());
    let (writing, events) = qa::latest(&repo, &actor).await.unwrap().unwrap();
    assert_eq!(writing.stage, Some(QaTurnStage::Writing));
    assert_eq!(writing.thinking_trace.as_ref(), Some(&expected_trace));
    let writing_event = events.last().unwrap();
    assert_eq!(writing_event.stage, Some(QaTurnStage::Writing));
    assert_eq!(writing_event.thinking_trace, writing.thinking_trace);
    assert!(events[..events.len() - 1]
        .iter()
        .all(|event| event.thinking_trace.is_none()));
    let findings: Vec<_> = evidence
        .request
        .passages
        .iter()
        .zip(&evidence.sources)
        .map(|(passage, source)| {
            source.finding(
                passage.text.clone(),
                0,
                u32::try_from(passage.text.chars().count()).unwrap(),
            )
        })
        .collect();
    let before = qa::latest(&repo, &actor).await.unwrap().unwrap().0;
    let routes = [
        QaNextRoute::new(
            "gateway-refresh".into(),
            "Is the gateway ready now?".into(),
            Some(findings[0].source.clone()),
        )
        .unwrap(),
        QaNextRoute::new(
            "catalog-refresh".into(),
            "Is the actor catalog ready now?".into(),
            Some(findings[1].source.clone()),
        )
        .unwrap(),
    ];
    let model_result = || {
        let usage = QaContextUsage::new(profile.writing_input_target, 48, 1)
            .with_writing_metrics(11, 2_600);
        qa::ModelResult {
            context: Some(usage),
            reply: Some("Gateway is ready. Actor catalog is ready.".into()),
            model_target: Some(QaModelTarget::Gpt2Small),
            next_routes: Some(routes.clone()),
        }
    };
    assert!(matches!(
        qa::publish_findings_and_complete(
            &repo, &lease, QaTurnState::Answered, &findings, qa::ModelResult::default(),
        )
        .await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:invalid_part"
    ));
    let duplicate = [findings[0].clone(), findings[0].clone()];
    assert!(matches!(
        qa::publish_findings_and_complete(
            &repo, &lease, QaTurnState::Answered, &duplicate, model_result(),
        )
        .await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:invalid_part"
    ));
    let worker = QaInferenceIdentity::new(
        QaModelTarget::Gpt2Small,
        QaWorkerPackSource::Bundled,
        QaGeneratorAssetSource::WorkerPack,
        "a".repeat(64),
        "b".repeat(64),
        "c".repeat(64),
    );
    let receipt = QaTurnModelReceipt::new(worker, Some(QaReplyProducer::Worker));
    let mut wrong_target = receipt.clone();
    wrong_target.worker.target = QaModelTarget::Gpt2Medium;
    let mut malformed = receipt.clone();
    malformed.worker.worker_sha256 = "unknown".into();
    let mut false_calculation = receipt.clone();
    false_calculation.reply_producer = Some(QaReplyProducer::DeterministicCalculation);
    for rejected in [wrong_target, malformed, false_calculation] {
        assert!(matches!(
            qa::publish_findings_and_complete_with_receipt(
                &repo, &lease, QaTurnState::Answered, &findings, model_result(), Some(rejected),
            )
            .await,
            Err(TxError::Abort(reason)) if reason == "inbox_qa:invalid_part"
        ));
    }
    let (running, _) = qa::latest(&repo, &actor).await.unwrap().unwrap();
    assert_eq!(running.state, QaTurnState::Running);
    assert_eq!(running.cursor, before.cursor);
    assert!(running.accepted_at.is_some());
    assert_eq!(running.accepted_at, before.accepted_at);
    assert!(running.completed_at.is_none());
    assert!(running.response_time_ms.is_none());
    assert!(running.findings.is_empty());
    assert!(running.next_routes.is_none());
    assert!(running.model_receipt.is_none());
    assert_eq!(running.thinking_trace.as_ref(), Some(&expected_trace));
    assert!(
        qa::history(&repo, &actor).await.unwrap().is_empty(),
        "History omits the active exchange",
    );

    assert!(qa::publish_findings_and_complete_with_receipt(
        &repo,
        &lease,
        QaTurnState::Answered,
        &findings,
        model_result(),
        Some(receipt.clone()),
    )
    .await
    .unwrap());
    let (answered, events) = qa::latest(&repo, &actor).await.unwrap().unwrap();
    assert_eq!(answered.state, QaTurnState::Answered);
    assert_eq!(answered.model_receipt.as_ref(), Some(&receipt));
    assert_eq!(answered.findings, findings);
    assert_eq!(answered.thinking_trace, Some(expected_trace));
    assert_eq!(answered.writing_output_tokens, Some(11));
    assert_eq!(answered.writing_duration_ms, Some(2_600));
    assert_eq!(answered.context.unwrap().output_tokens, None);
    assert_eq!(answered.context.unwrap().writing_duration_ms, None);
    assert_eq!(answered.next_routes.as_ref(), Some(&routes));
    assert_eq!(answered.cursor, before.cursor + 3);
    assert_eq!(events.last().unwrap().state, QaTurnState::Answered);
    let other = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        other_context,
    );
    assert!(
        qa::history(&repo, &other).await.unwrap().is_empty(),
        "Another registration cannot read the terminal exchange",
    );
    let follow_up = QaTurnRequest::new(
        "route-1".into(),
        MutationContext::new(&context),
        routes[0].prompt.clone(),
        routes[0].source.clone(),
    )
    .unwrap()
    .with_next_route(answered.turn_id.clone(), routes[0].id.clone())
    .unwrap();
    qa::verify_next_route(&repo, &actor, &follow_up)
        .await
        .unwrap();
    assert!(matches!(
        qa::verify_next_route(&repo, &other, &follow_up).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    let mut forged = follow_up.clone();
    forged.source = routes[1].source.clone();
    assert!(matches!(
        qa::verify_next_route(&repo, &actor, &forged).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    let turn = surrealdb::types::RecordId::new("inbox_qa_exchange", answered.turn_id.clone());
    let mut stored = repo
        .db()
        .query(
            "SELECT VALUE accepted_at FROM ONLY $turn;
             SELECT VALUE completed_at FROM ONLY $turn;
             SELECT VALUE payload FROM ONLY $turn;",
        )
        .bind(("turn", turn.clone()))
        .await
        .unwrap()
        .check()
        .unwrap();
    let accepted_at = stored.take::<Option<i64>>(0).unwrap().unwrap();
    let completed_at = stored.take::<Option<i64>>(1).unwrap().unwrap();
    assert_eq!(answered.accepted_at, Some(accepted_at.div_euclid(1_000)));
    assert_eq!(answered.accepted_at, running.accepted_at);
    assert_eq!(answered.completed_at, Some(completed_at.div_euclid(1_000)));
    assert_eq!(
        answered.response_time_ms,
        Some(u64::try_from(completed_at - accepted_at).unwrap()),
    );
    let payload = stored.take::<Option<String>>(2).unwrap().unwrap();
    let mut legacy: serde_json::Value = serde_json::from_str(&payload).unwrap();
    let legacy_turn = legacy["turn"].as_object_mut().unwrap();
    legacy_turn.remove("accepted_at");
    legacy_turn.remove("completed_at");
    legacy_turn.remove("response_time_ms");
    repo.db()
        .query("UPDATE $turn SET payload=$legacy RETURN NONE")
        .bind(("turn", turn.clone()))
        .bind(("legacy", legacy.to_string()))
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(
        qa::replay(&repo, &actor, &request).await.unwrap(),
        Some(answered.clone()),
    );
    assert_eq!(
        qa::latest(&repo, &actor).await.unwrap().unwrap().0,
        answered
    );
    assert_eq!(
        qa::history(&repo, &actor).await.unwrap(),
        vec![answered],
        "History exposes the sealed exchange and its timestamps even with a legacy payload",
    );
    assert!(!qa::publish_findings_and_complete(
        &repo,
        &lease,
        QaTurnState::Answered,
        &findings,
        model_result(),
    )
    .await
    .unwrap());
    // Exercise the retention filter before the asynchronous reaper removes this row.
    repo.db()
        .query("UPDATE $turn SET completed_at=$expired RETURN NONE")
        .bind(("turn", turn))
        .bind((
            "expired",
            chrono::Utc::now().timestamp_millis() - 16 * 60_000,
        ))
        .await
        .unwrap()
        .check()
        .unwrap();
    assert!(qa::history(&repo, &actor).await.unwrap().is_empty());
    assert!(qa::latest(&repo, &actor).await.unwrap().is_none());
    assert!(matches!(
        qa::verify_next_route(&repo, &actor, &follow_up).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
}

#[tokio::test]
async fn qa_rolls_completed_history_with_replay_and_active_admission_fences() {
    use chrono::Utc;
    use fleetworks_contracts::chat::{QaTurnRequest, QA_MAX_RETAINED_TURNS};
    use fleetworks_contracts::context::MutationContext;
    use fleetworks_contracts::qa_worker::{QaDialogueKind, QaWorkerDialogue, QaWorkerRequest};
    use workstation::{ready_qa_replica, QA_PLACEMENT, QA_WORKER};

    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "assistant_rolling_history").await;
    let context = register(&repo, "node-a", "rolling-history").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let enabled = qa::set(
        &repo,
        &actor,
        qa::setting(&repo).await.unwrap().revision,
        true,
    )
    .await
    .unwrap();
    ready_qa_replica(&repo, enabled.generation).await;
    let request = |index| {
        QaTurnRequest::new(
            format!("rolling-{index}"),
            MutationContext::new(&context),
            "Thanks.".into(),
            None,
        )
        .unwrap()
    };
    let first = request(0);
    let first_id = qa::accepted_turn_id(&actor, &first, enabled.history_generation).unwrap();
    let evidence = |request: &QaTurnRequest, sampled_at_ms| {
        let id = qa::accepted_turn_id(&actor, request, enabled.history_generation).unwrap();
        let mut worker = QaWorkerRequest::new(id.clone(), id, request.question.clone(), Vec::new());
        worker.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Acknowledgement,
            history: Vec::new(),
        });
        qa::FrozenEvidence {
            request: worker,
            sources: Vec::new(),
            sampled_at_ms,
        }
    };
    let metadata = || qa::AdmissionMetadata {
        subject: None,
        observation: None,
        related_activity: None,
        status_check_tally: None,
        used_previous_exchange: false,
        response_started_at_ms: None,
        conversation: Default::default(),
    };
    for index in 0..=QA_MAX_RETAINED_TURNS {
        assert!(
            qa::beat(&repo, QA_PLACEMENT, QA_WORKER, enabled.generation, true)
                .await
                .unwrap()
        );
        let boundary = qa::freshness_boundary(&repo, &actor).await.unwrap();
        let sampled_at_ms = loop {
            let now = Utc::now().timestamp_millis();
            if now > boundary {
                break now;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        };
        if index == QA_MAX_RETAINED_TURNS {
            // Retrying an admitted request leaves its original turn in place at capacity.
            let original = qa::admit(
                &repo,
                &actor,
                &first,
                evidence(&first, sampled_at_ms),
                metadata(),
                enabled.generation,
            )
            .await
            .unwrap();
            assert_eq!(original.turn_id, first_id);
            assert_eq!(original.state, QaTurnState::Canceled);
            assert!(qa::replay(&repo, &actor, &first).await.unwrap() == Some(original));
            assert_eq!(
                qa::history(&repo, &actor).await.unwrap().len(),
                QA_MAX_RETAINED_TURNS
            );
        }
        let current = request(index);
        let queued = qa::admit(
            &repo,
            &actor,
            &current,
            evidence(&current, sampled_at_ms),
            metadata(),
            enabled.generation,
        )
        .await
        .unwrap();
        assert_eq!(queued.state, QaTurnState::Queued);
        if index == QA_MAX_RETAINED_TURNS {
            let other = request(index + 1);
            assert!(matches!(
                qa::admit(
                    &repo,
                    &actor,
                    &other,
                    evidence(&other, sampled_at_ms),
                    metadata(),
                    enabled.generation,
                ).await,
                Err(TxError::Abort(reason)) if reason == "inbox_qa:active"
            ));
        }
        assert_eq!(
            qa::cancel(&repo, &actor, &queued.turn_id)
                .await
                .unwrap()
                .state,
            QaTurnState::Canceled
        );
    }
    let history = qa::history(&repo, &actor).await.unwrap();
    assert_eq!(history.len(), QA_MAX_RETAINED_TURNS);
    assert_eq!(
        history.first().unwrap().request_id,
        request(QA_MAX_RETAINED_TURNS).request_id
    );
    assert_eq!(history.last().unwrap().request_id, request(1).request_id);
    assert!(matches!(
        qa::replay(&repo, &actor, &first).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(matches!(
        qa::admit(
            &repo,
            &actor,
            &first,
            evidence(&first, Utc::now().timestamp_millis()),
            metadata(),
            enabled.generation,
        ).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
}

#[tokio::test]
async fn qa_saved_thread_outlives_live_inference_and_keeps_next_scoped() {
    use chrono::Utc;
    use fleetworks_contracts::chat::ChatSourceKind;
    use fleetworks_contracts::chat::ChatSourceReference;
    use fleetworks_contracts::chat::QaNextRoute;
    use fleetworks_contracts::chat::QaThreadScope;
    use fleetworks_contracts::chat::QaTurnRequest;
    use fleetworks_contracts::context::MutationContext;
    use fleetworks_contracts::qa_worker::QaDialogueKind;
    use fleetworks_contracts::qa_worker::QaPassage;
    use fleetworks_contracts::qa_worker::QaWorkerDialogue;
    use fleetworks_contracts::qa_worker::QaWorkerRequest;
    use workstation::{ready_qa_replica, start_qa_delivery};

    let Some(mut server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "assistant_saved_threads").await;
    let context = register(&repo, "node-a", "saved-threads").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let enabled = qa::set(&repo, &actor, 0, true).await.unwrap();
    let gateway = ChatSourceReference::new(ChatSourceKind::Readiness, "gateway".into()).unwrap();
    let catalog =
        ChatSourceReference::new(ChatSourceKind::Readiness, "actor_catalog".into()).unwrap();
    let selected = qa::threads::open(&repo, &actor, &gateway).await.unwrap();
    let empty = qa::threads::open(&repo, &actor, &catalog).await.unwrap();
    assert_eq!(qa::threads::list(&repo, &actor).await.unwrap().len(), 2);

    ready_qa_replica(&repo, enabled.generation).await;
    let request = QaTurnRequest::new(
        "gateway-thread".into(),
        MutationContext::new(&context),
        "Is the gateway ready?".into(),
        Some(gateway.clone()),
    )
    .unwrap()
    .with_thread(selected.scope.clone())
    .unwrap();
    let id = qa::accepted_turn_id(&actor, &request, enabled.history_generation).unwrap();
    let text = "Gateway is ready.";
    let at = Utc::now();
    let mut worker = QaWorkerRequest::new(
        id.clone(),
        id.clone(),
        request.question.clone(),
        vec![QaPassage::new("gateway".into(), text.into())],
    );
    worker.dialogue = Some(QaWorkerDialogue {
        kind: QaDialogueKind::Operational,
        history: Vec::new(),
    });
    let source = qa::Source {
        opaque_id: "gateway".into(),
        reference: gateway.clone(),
        label: "Gateway".into(),
        observed_at: at.to_rfc3339(),
        provenance: None,
        measurement: None,
        whole_passage: false,
    };
    let finding = source.finding(text.into(), 0, text.chars().count() as u32);
    assert_eq!(
        qa::admit(
            &repo,
            &actor,
            &request,
            qa::FrozenEvidence {
                request: worker,
                sources: vec![source],
                sampled_at_ms: at.timestamp_millis(),
            },
            qa::AdmissionMetadata {
                subject: Some(gateway.clone()),
                observation: None,
                related_activity: None,
                status_check_tally: None,
                used_previous_exchange: false,
                response_started_at_ms: None,
                conversation: Default::default(),
            },
            enabled.generation,
        )
        .await
        .unwrap()
        .state,
        QaTurnState::Queued
    );
    let lease = start_qa_delivery(&repo).await;
    let routes = [
        QaNextRoute::new(
            "gateway-refresh".into(),
            "Is the gateway ready now?".into(),
            Some(gateway.clone()),
        )
        .unwrap(),
        QaNextRoute::new(
            "gateway-explain".into(),
            "What happened with this readiness check?".into(),
            Some(gateway.clone()),
        )
        .unwrap(),
    ];
    let target = QaModelTarget::Gpt2Small;
    assert!(qa::publish_findings_and_complete(
        &repo,
        &lease,
        QaTurnState::Answered,
        &[finding],
        qa::ModelResult {
            context: Some(QaContextUsage::new(target.input_tokens(), 80, 1)),
            reply: Some(text.into()),
            model_target: Some(target),
            next_routes: Some(routes.clone()),
        }
    )
    .await
    .unwrap());
    let next = QaTurnRequest::new(
        "gateway-next".into(),
        MutationContext::new(&context),
        routes[0].prompt.clone(),
        routes[0].source.clone(),
    )
    .unwrap()
    .with_next_route(id.clone(), routes[0].id.clone())
    .unwrap();
    let exact = next.clone().with_thread(selected.scope.clone()).unwrap();
    qa::verify_next_route(&repo, &actor, &exact).await.unwrap();
    let mut wrong = next;
    wrong.source = None;
    let wrong = wrong.with_thread(QaThreadScope::General).unwrap();
    assert!(matches!(
        qa::verify_next_route(&repo, &actor, &wrong).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(
        qa::last_answered_prompt_in_thread(&repo, &actor, Some(&selected.scope))
            .await
            .unwrap()
            .is_some()
    );
    for scope in [QaThreadScope::General, empty.scope.clone()] {
        assert!(
            qa::last_answered_prompt_in_thread(&repo, &actor, Some(&scope))
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(qa::last_answered_prompt(&repo, &actor)
        .await
        .unwrap()
        .is_none());
    repo.db()
        .query("UPDATE $turn SET completed_at=$expired RETURN NONE")
        .bind((
            "turn",
            surrealdb::types::RecordId::new("inbox_qa_exchange", id.clone()),
        ))
        .bind(("expired", Utc::now().timestamp_millis() - 16 * 60_000))
        .await
        .unwrap()
        .check()
        .unwrap();
    qa::cleanup(&repo).await.unwrap();
    drop(repo);
    server.restart();
    let repo = server.repo("argos", "assistant_saved_threads").await;

    let turns = qa::threads::history(&repo, &actor, &selected.scope)
        .await
        .unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].turn.turn_id, id);
    assert_eq!(turns[0].turn.reply.as_deref(), Some(text));
    assert!(turns[0].turn.next_routes.is_none());
    assert!(qa::threads::history(&repo, &actor, &empty.scope)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(qa::threads::list(&repo, &actor).await.unwrap().len(), 2);
    assert!(qa::replay(&repo, &actor, &request).await.unwrap().is_none());
    assert!(
        qa::last_answered_prompt_in_thread(&repo, &actor, Some(&selected.scope))
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        qa::verify_next_route(&repo, &actor, &exact).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    qa::set(&repo, &actor, enabled.revision, false)
        .await
        .unwrap();
    let reenabled = qa::set(&repo, &actor, enabled.revision + 1, true)
        .await
        .unwrap();
    assert_ne!(reenabled.history_generation, enabled.history_generation);
    assert!(qa::threads::list(&repo, &actor).await.unwrap().is_empty());
    assert!(matches!(
        qa::threads::history(&repo, &actor, &selected.scope).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    qa::threads::open(&repo, &actor, &gateway).await.unwrap();
    assert!(qa::threads::history(&repo, &actor, &selected.scope)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn qa_verified_clarification_survives_unanswered_attempts_until_superseded() {
    use argos_osint_core::nlp::conversation::{
        ClarificationReason, Focus, Goal, Intent, Metric, PendingClarification,
    };
    use argos_osint_core::storage::job_dispatch;
    use chrono::Utc;
    use fleetworks_contracts::chat::QaTurnRequest;
    use fleetworks_contracts::context::MutationContext;
    use fleetworks_contracts::qa_worker::{
        QaClarification, QaDialogueKind, QaWorkerDialogue, QaWorkerPlan, QaWorkerRequest,
    };
    use workstation::{ready_qa_replica, start_qa_delivery, QA_PLACEMENT, QA_WORKER};

    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "assistant_open_clarification").await;
    let context = register(&repo, "node-a", "research").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let enabled = qa::set(
        &repo,
        &actor,
        qa::setting(&repo).await.unwrap().revision,
        true,
    )
    .await
    .unwrap();
    ready_qa_replica(&repo, enabled.generation).await;
    let pending = PendingClarification {
        reason: ClarificationReason::Subject,
        choices: [Metric::Cpu, Metric::Memory]
            .into_iter()
            .map(|metric| Focus {
                intent: Intent::Metric(metric),
                source: None,
                goal: Goal::Measurement,
                temporal: None,
                constraints: Vec::new(),
            })
            .collect(),
        temporal: None,
    };
    for (id, question, outcome, expected_open) in [
        ("clarify", "CPU or memory?", QaTurnState::Answered, true),
        ("stop", "Check again.", QaTurnState::Canceled, true),
        ("failed", "Check again.", QaTurnState::Failed, true),
        ("replace", "Thanks.", QaTurnState::Answered, false),
        (
            "failed-after-replace",
            "Check again.",
            QaTurnState::Failed,
            false,
        ),
    ] {
        assert!(
            qa::beat(&repo, QA_PLACEMENT, QA_WORKER, enabled.generation, true)
                .await
                .unwrap()
        );
        let request = QaTurnRequest::new(
            id.into(),
            MutationContext::new(&context),
            question.into(),
            None,
        )
        .unwrap();
        let turn_id = qa::accepted_turn_id(&actor, &request, enabled.history_generation).unwrap();
        let clarification = (id == "clarify").then(|| pending.clone());
        let mut worker_request =
            QaWorkerRequest::new(turn_id.clone(), turn_id, question.into(), Vec::new());
        worker_request.dialogue = Some(QaWorkerDialogue {
            kind: if clarification.is_some() {
                QaDialogueKind::Clarification
            } else {
                QaDialogueKind::Acknowledgement
            },
            history: Vec::new(),
        });
        let boundary = qa::freshness_boundary(&repo, &actor).await.unwrap();
        let sampled_at_ms = Utc::now().timestamp_millis();
        let sampled_at_ms = if sampled_at_ms > boundary {
            sampled_at_ms
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            Utc::now().timestamp_millis()
        };
        let evidence = qa::FrozenEvidence {
            request: worker_request,
            sources: Vec::new(),
            sampled_at_ms,
        };
        let turn = qa::admit(
            &repo,
            &actor,
            &request,
            evidence.clone(),
            qa::AdmissionMetadata {
                subject: None,
                observation: None,
                related_activity: None,
                status_check_tally: None,
                used_previous_exchange: false,
                response_started_at_ms: None,
                conversation: qa::ConversationState {
                    pending: clarification.clone(),
                    ..qa::ConversationState::default()
                },
            },
            enabled.generation,
        )
        .await
        .unwrap();
        if outcome == QaTurnState::Canceled {
            assert_eq!(
                qa::cancel(&repo, &actor, &turn.turn_id)
                    .await
                    .unwrap()
                    .state,
                outcome
            );
        } else {
            let lease = start_qa_delivery(&repo).await;
            if let Some(clarification) = clarification {
                let planning = qa::begin_planning(&repo, &lease).await.unwrap().unwrap();
                let note = "Ask which monitored resource to check.".to_owned();
                let mut worker = QaWorkerPlan::new(String::new(), note.clone(), Vec::new(), None);
                worker.clarification = Some(QaClarification::Subject);
                assert!(qa::accept_plan(
                    &repo,
                    &lease,
                    &qa::ResponsePlan {
                        task: qa::ResponseTask::ResponsePlan,
                        version: 1,
                        snapshot: evidence.binding().unwrap(),
                        decision_generation: planning.decision_generation,
                        mode: qa::ResponseMode::Clarification,
                        focus: None,
                        clarification: Some(clarification),
                        ordered_passages: Vec::new(),
                        worker: Some(worker),
                        thinking: None,
                        requires_worker_support: true,
                        negotiated: true,
                        note,
                    }
                )
                .await
                .unwrap());
            }
            let target = QaModelTarget::default();
            let result = if outcome == QaTurnState::Answered {
                qa::ModelResult {
                    context: Some(QaContextUsage::new(target.input_tokens(), 48, 1)),
                    reply: Some(
                        if id == "clarify" {
                            QaClarification::Subject.text()
                        } else {
                            "You are welcome."
                        }
                        .into(),
                    ),
                    model_target: Some(target),
                    next_routes: None,
                }
            } else {
                qa::ModelResult::default()
            };
            assert!(
                qa::publish_with_model_result(&repo, &lease, outcome, None, result)
                    .await
                    .unwrap()
            );
            let delivery = if outcome == QaTurnState::Answered {
                job_dispatch::DeliveryOutcome::Complete {
                    result_ref: "assistant-reply",
                }
            } else {
                job_dispatch::DeliveryOutcome::Failed {
                    reason: "assistant_failed",
                }
            };
            job_dispatch::finish_delivery(repo.db(), &lease, delivery, Utc::now())
                .await
                .unwrap();
        }
        let retained = qa::pending_clarification(&repo, &actor).await.unwrap();
        assert_eq!(retained.as_ref(), expected_open.then_some(&pending), "{id}");
        if id == "clarify" {
            let other = qa::Actor::new(
                "scope-a".into(),
                "fixture-native".into(),
                "fixture-access".into(),
                register(&repo, "node-b", "research").await,
            );
            assert!(qa::pending_clarification(&repo, &other)
                .await
                .unwrap()
                .is_none());
            assert!(qa::last_answered_prompt(&repo, &actor)
                .await
                .unwrap()
                .is_none());
        }
    }
}
