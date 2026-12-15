//! Schema bootstrap (migration phase 3, step 5) against a real SurrealDB
//! 3.3.4 disk server or the embedded RocksDB engine (see `support`). Run
//! through `python3 scripts/test_surreal.py --mode both`.
#![cfg(feature = "surreal")]

mod support;

use argos_osint_core::storage::bootstrap::{self, ensure_schema, SCHEMA_VERSION};
use argos_osint_core::storage::tx::TxError;
use support::*;

#[tokio::test]
async fn ensure_schema_defines_everything_once_and_refuses_newer_databases() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.raw_root("argos", "bootstrap").await;
    let first = ensure_schema(&db).await.unwrap();
    assert_eq!((first.previous, first.version), (0, SCHEMA_VERSION));
    let mut r = db.query("INFO FOR DB").await.unwrap().check().unwrap();
    let info: Option<serde_json::Value> = r
        .take::<Option<surrealdb::types::Value>>(0usize)
        .unwrap()
        .map(|v| v.into_json_value());
    let info = info.expect("db info").to_string();
    for table in [
        "counter",
        "index_change",
        "memory",
        "brain_graph_edge",
        "memory_embeddings",
        "process",
        "job",
        "task",
        "insight_claim",
        "atlas_article",
        "atlas_article_metadata",
        "intel_investigation",
        "brain_actor",
        "brain_actor_alias",
        "brain_actor_external_ref",
        "insight_refresh_task",
        "recon_thread",
        "recon_message",
        "recon_message_memory",
        "brain_memory_endpoint",
        "brain_memory_actor_ref",
        "article_body",
        "nlp_artifact",
        "nlp_source_ref",
        "app_state",
        "recon_entity",
        "brain_backfill_receipt",
        "brain_actor_dedup_receipt",
        "provider_quota",
        "credit_reservation",
        "telemetry_meta",
        "investigation_task",
        "investigation_task_dep",
        "investigation_passage",
        "investigation_assessment",
        "atlas_work_unit",
        "atlas_article_index",
        "nlp_feature",
        "derived_summary",
        "summary_flush_request",
        "brain_scope_request",
        "atlas_reclassification_job",
        "classifier_calibration_job",
        "storage_meta",
        "model_provider_pacer",
        "model_account_gate",
        "model_account_ticket",
        "brief_publication_work",
        "native_pairing",
        "native_pairing_rate",
        "connect_registry_guard",
        "connect_control",
        "connect_workstation",
        "connect_ip_claim",
        "connect_workspace",
        "connect_name_claim",
        "connect_registration",
        "connect_binding",
        "connect_request",
        "connect_session",
        "connect_rate_window",
        "workstation_cycle_tombstone",
        "workstation_cycle_delete",
        "configuration_reset",
        "configuration_reset_scope",
        "configuration_reset_revoked",
        "job_origin",
        "job_request",
        "job_action",
        "setup_dataset",
        "setup_dataset_pin",
        "setup_upload",
        "setup_operation",
        "setup_request",
        "setup_resource",
        "setup_dispatch",
        "upload_ticket",
        "upload_ticket_issuer",
        "classifier_activation_operation",
        "classifier_activation_reconciliation",
        "actor_search_control",
        "actor_search_head",
        "actor_search_event",
        "actor_search_cause",
        "actor_search_rebuild",
        "inbox_qa_settings",
        "inbox_qa_replica",
        "inbox_qa_exchange",
        "inbox_qa_latest",
        "inbox_qa_health",
        "inbox_qa_event",
        "bbk_session",
        "bbk_turn",
        "bbk_action",
        "bbk_decision",
        "bbk_event",
        "bbk_entity",
        "bbk_relation",
        "analysis_dataset",
        "analysis_csv_row",
        "analysis_profile",
        "analysis_graph_node",
        "analysis_graph_edge",
        "analysis_bbk_head",
        "analysis_run",
        "watch_head",
        "watch_entry",
        "watch_hour",
        "studio_case",
        "studio_review",
        "studio_request",
    ] {
        assert!(info.contains(&format!("\"{table}\"")), "missing {table}");
    }
    // Idempotent re-run.
    let again = ensure_schema(&db).await.unwrap();
    assert_eq!(again.previous, SCHEMA_VERSION);
    // The 48 v6 modules plus pairing, registry, cycle history, reset, origin,
    // actions, setup, classifier activation, actor search, uploads, Inbox QA,
    // BBK, dataset analysis, Watch and Studio.
    assert_eq!(bootstrap::schemas().len(), 63);
    for (table, index) in [
        ("native_pairing", "native_pairing_token"),
        ("native_pairing", "native_pairing_credential"),
        ("native_pairing", "native_pairing_pending"),
        ("connect_workstation", "connect_installation_unique"),
        ("connect_ip_claim", "connect_ip_unique"),
        ("connect_workspace", "connect_workspace_marker_unique"),
        ("connect_name_claim", "connect_name_unique"),
        ("connect_registration", "connect_registration_workspace"),
        ("connect_registration", "connect_registration_workstation"),
        ("connect_binding", "connect_binding_unique"),
        ("connect_session", "connect_session_registration"),
        ("connect_session", "connect_session_expiry"),
        ("workstation_cycle_tombstone", "workstation_cycle_hidden"),
        ("configuration_reset", "configuration_reset_identity"),
        (
            "configuration_reset_scope",
            "configuration_reset_scope_identity",
        ),
        (
            "configuration_reset_revoked",
            "configuration_reset_revoked_fingerprint",
        ),
        ("job_origin", "job_origin_job"),
        ("job_origin", "job_origin_root"),
        ("job_request", "job_request_identity"),
        ("job_request", "job_request_node"),
        ("job_request", "job_request_child"),
        ("job_request", "job_request_job"),
        ("job_action", "job_action_identity"),
        ("setup_dataset", "setup_dataset_scope"),
        ("setup_dataset", "setup_dataset_expiry"),
        ("setup_dataset_pin", "setup_dataset_pin_unique"),
        ("setup_dataset_pin", "setup_dataset_pin_job"),
        ("setup_upload", "setup_upload_expiry"),
        ("upload_ticket", "upload_ticket_issuer_expiry"),
        ("upload_ticket", "upload_ticket_expiry"),
        ("actor_search_event", "actor_search_event_sequence"),
        ("actor_search_event", "actor_search_event_cause"),
        ("brain_actor_alias", "actor_search_alias_owner"),
        ("actor_search_cause", "actor_search_cause_finish"),
        ("inbox_qa_replica", "inbox_qa_replica_ready"),
        ("inbox_qa_replica", "inbox_qa_replica_owner"),
        ("inbox_qa_exchange", "inbox_qa_owner"),
        ("inbox_qa_exchange", "inbox_qa_workstation"),
        ("bbk_session", "bbk_session_owner"),
        ("bbk_turn", "bbk_turn_session_turn"),
        ("bbk_action", "bbk_action_request"),
        ("bbk_decision", "bbk_decision_session_turn"),
        ("bbk_event", "bbk_event_session_seq"),
        ("bbk_relation", "bbk_relation_session_turn"),
        ("analysis_dataset", "analysis_dataset_owner"),
        ("analysis_run", "analysis_run_scope"),
        ("watch_entry", "watch_entry_history"),
        ("watch_entry", "watch_entry_review"),
        ("watch_hour", "watch_hour_history"),
    ] {
        let mut result = db
            .query(format!("INFO FOR TABLE {table}"))
            .await
            .unwrap()
            .check()
            .unwrap();
        let table_info: Option<surrealdb::types::Value> = result.take(0usize).unwrap();
        let table_info = table_info.expect("table info").into_json_value();
        assert!(
            table_info["indexes"].get(index).is_some(),
            "missing {table} index {index}"
        );
    }

    // A newer database is refused and left untouched.
    db.query("UPDATE storage_meta:schema SET version = 99")
        .await
        .unwrap()
        .check()
        .unwrap();
    match ensure_schema(&db).await {
        Err(TxError::Abort(m)) => assert!(m.contains("newer than this Argos build"), "{m}"),
        other => panic!("expected refusal, got {other:?}"),
    }
    let mut r = db
        .query("SELECT VALUE version FROM storage_meta:schema")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(r.take::<Vec<i64>>(0usize).unwrap(), vec![99]);
}

/// The atlas module schema as schema version 1 wrote it (`main@bfe994f4`):
/// no `categories`/`admitted_at` fields, no `categories.*` membership index,
/// no `atlas_article_text` analyzer, no article full-text indexes and no
/// admission/rejection tables. A real v1 home has exactly these atlas
/// definitions plus data rows.
const V1_ATLAS_SCHEMA: &str = "DEFINE TABLE IF NOT EXISTS atlas_run SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS state ON atlas_run TYPE string;
DEFINE FIELD IF NOT EXISTS phase ON atlas_run TYPE int DEFAULT 1;
DEFINE FIELD IF NOT EXISTS cursor_json ON atlas_run TYPE string DEFAULT '';
DEFINE FIELD IF NOT EXISTS stats_json ON atlas_run TYPE string DEFAULT '';
DEFINE FIELD IF NOT EXISTS note ON atlas_run TYPE string DEFAULT '';
DEFINE FIELD IF NOT EXISTS started_at ON atlas_run TYPE string;
DEFINE FIELD IF NOT EXISTS finished_at ON atlas_run TYPE string DEFAULT '';
DEFINE INDEX IF NOT EXISTS atlas_run_started ON atlas_run FIELDS started_at;
DEFINE INDEX IF NOT EXISTS atlas_run_state ON atlas_run FIELDS state;
DEFINE TABLE IF NOT EXISTS atlas_article SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS run_id ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS article_id ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS title ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS description ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS url ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS country ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS source_name ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS source_domain ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS published_at ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS provider ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS temperature ON atlas_article TYPE float;
DEFINE FIELD IF NOT EXISTS category ON atlas_article TYPE string DEFAULT 'unk';
DEFINE FIELD IF NOT EXISTS seen_at ON atlas_article TYPE string;
DEFINE FIELD IF NOT EXISTS author ON atlas_article TYPE string DEFAULT '';
DEFINE FIELD IF NOT EXISTS image_url ON atlas_article TYPE string DEFAULT '';
DEFINE INDEX IF NOT EXISTS atlas_article_run ON atlas_article FIELDS run_id;
DEFINE INDEX IF NOT EXISTS atlas_article_id ON atlas_article FIELDS article_id;
DEFINE INDEX IF NOT EXISTS atlas_article_bulletin ON atlas_article FIELDS category, published_at, seen_at, article_id, run_id;
DEFINE INDEX IF NOT EXISTS atlas_article_bulletin_all ON atlas_article FIELDS published_at, seen_at, article_id, run_id;
DEFINE TABLE IF NOT EXISTS atlas_quota SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS used ON atlas_quota TYPE int DEFAULT 0;
DEFINE TABLE IF NOT EXISTS atlas_checkpoint SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS run_id ON atlas_checkpoint TYPE string;
DEFINE FIELD IF NOT EXISTS revision ON atlas_checkpoint TYPE string;
DEFINE FIELD IF NOT EXISTS payload_json ON atlas_checkpoint TYPE string;
DEFINE FIELD IF NOT EXISTS accepted ON atlas_checkpoint TYPE int DEFAULT 0;
DEFINE FIELD IF NOT EXISTS rejected ON atlas_checkpoint TYPE int DEFAULT 0;
DEFINE FIELD IF NOT EXISTS created_at ON atlas_checkpoint TYPE string;
DEFINE INDEX IF NOT EXISTS atlas_checkpoint_run ON atlas_checkpoint FIELDS run_id;
DEFINE TABLE IF NOT EXISTS atlas_repair SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS status ON atlas_repair TYPE string;
DEFINE FIELD IF NOT EXISTS detail_json ON atlas_repair TYPE string DEFAULT '{}';
DEFINE FIELD IF NOT EXISTS job_id ON atlas_repair TYPE string DEFAULT '';
DEFINE FIELD IF NOT EXISTS updated_at ON atlas_repair TYPE string;";

/// Opening (upgrading) a pre-v2 store in place: the customer regression. The
/// store is built as version 1 — every current module schema except the
/// atlas module, applied with its v1 text ([`V1_ATLAS_SCHEMA`]) — and holds
/// a legacy article row. `ensure_schema` must add the v2 definitions without
/// error and leave the full-text indexes usable over the existing rows;
/// re-running it must stay a no-op that keeps the data.
#[tokio::test]
async fn ensure_schema_upgrades_a_pre_v2_store_with_existing_atlas_rows() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.raw_root("argos", "bootstrap_v1_upgrade").await;

    // The pre-v2 store: v1 atlas definitions, current definitions elsewhere.
    let mut v1_sql = String::new();
    for (name, schema) in bootstrap::schemas() {
        let schema = if name == "atlas" {
            V1_ATLAS_SCHEMA
        } else {
            schema
        };
        v1_sql.push_str(schema.trim().trim_end_matches(';'));
        v1_sql.push_str(";\n");
    }
    db.query(v1_sql.as_str()).await.unwrap().check().unwrap();

    // A legacy occurrence, written before v2 existed (no `categories` array,
    // no `admitted_at`).
    db.query(
        "CREATE atlas_article:legacy1 SET \
         run_id = 'run-v1', article_id = 'a1', \
         title = 'Harbor helicopter drill', description = 'Coastguard exercise', \
         url = 'https://example.test/a1', country = 'us', \
         source_name = 'Example', source_domain = 'example.test', \
         published_at = '2026-10-01T00:00:00Z', provider = 'gdacs', \
         temperature = 0.5, category = 'unk', seen_at = '2026-10-01T01:00:00Z', \
         author = '', image_url = '' RETURN NONE",
    )
    .await
    .unwrap()
    .check()
    .unwrap();
    db.query("UPSERT storage_meta:schema SET version = 1, applied_at = '2026-10-01T00:00:00Z'")
        .await
        .unwrap()
        .check()
        .unwrap();

    // The customer's failing step: open the store, which applies v2.
    let out = ensure_schema(&db)
        .await
        .expect("opening a pre-v2 store must upgrade it in place");
    assert_eq!((out.previous, out.version), (1, SCHEMA_VERSION));

    // The added full-text indexes serve search over the legacy rows.
    let mut r = db
        .query("SELECT VALUE article_id FROM atlas_article WHERE title @1@ 'helicopter'")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(r.take::<Vec<String>>(0usize).unwrap(), vec!["a1"]);

    // Re-running the upgrade is a no-op that keeps the data usable.
    let again = ensure_schema(&db).await.expect("re-run must stay a no-op");
    assert_eq!(
        (again.previous, again.version),
        (SCHEMA_VERSION, SCHEMA_VERSION)
    );
    let mut r = db
        .query("SELECT VALUE article_id FROM atlas_article WHERE title @1@ 'helicopter'")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(r.take::<Vec<String>>(0usize).unwrap(), vec!["a1"]);
}

#[tokio::test]
async fn ensure_schema_upgrades_v17_without_rewriting_actor_or_bbk_records() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.raw_root("argos", "bootstrap_v17_upgrade").await;
    for (_, schema) in bootstrap::schemas()
        .into_iter()
        .filter(|(name, _)| !matches!(*name, "analysis" | "watch" | "studio"))
    {
        db.query(schema).await.unwrap().check().unwrap();
    }
    db.query(
        "CREATE brain_actor_seed:catalog SET status='complete',fingerprint='fixture-v17',
            processed=1,total=1,aliases=1,owner='fixture',lease_until='',updated_at='now' RETURN NONE;
         CREATE bbk_session:fixture SET owner='fixture',name='Fixture game',created_at='now',
            sort_key='fixture-1',status='active',revision=1,ruleset=1,engine=1,
            state_schema=1,state_json='fixture-private-state',updated_ms=1 RETURN NONE;
         UPSERT storage_meta:schema SET version=17,applied_at='before' RETURN NONE;",
    )
    .await
    .unwrap()
    .check()
    .unwrap();

    let upgrade = ensure_schema(&db).await.unwrap();
    assert_eq!(upgrade.previous, 17);
    assert_eq!(upgrade.version, SCHEMA_VERSION);
    let mut result = db
        .query(
            "SELECT VALUE fingerprint FROM ONLY brain_actor_seed:catalog;
             SELECT VALUE state_json FROM ONLY bbk_session:fixture;
             SELECT VALUE id FROM analysis_dataset;",
        )
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(
        result.take::<Option<String>>(0usize).unwrap().as_deref(),
        Some("fixture-v17")
    );
    assert_eq!(
        result.take::<Option<String>>(1usize).unwrap().as_deref(),
        Some("fixture-private-state")
    );
    assert!(result
        .take::<Vec<surrealdb::types::RecordId>>(2usize)
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn watch_upgrade_preserves_v21_analysis_and_starts_empty() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.raw_root("argos", "watch_upgrade").await;
    for (name, schema) in bootstrap::schemas() {
        if !matches!(name, "watch" | "studio") {
            db.query(schema).await.unwrap().check().unwrap();
        }
    }
    db.query(
        "CREATE analysis_run:before_watch SET owner='one',scope_hash='scope',lens='history',covered=1,
            saved_at=time::now(),payload='retained',exploration='earlier' RETURN NONE;
         UPSERT storage_meta:schema SET version=21,applied_at='before' RETURN NONE;",
    )
    .await
    .unwrap()
    .check()
    .unwrap();
    let upgrade = ensure_schema(&db).await.unwrap();
    assert_eq!((upgrade.previous, upgrade.version), (21, SCHEMA_VERSION));
    let mut result = db
        .query(
            "SELECT VALUE exploration FROM ONLY analysis_run:before_watch;
             SELECT VALUE id FROM watch_entry;",
        )
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(
        result.take::<Option<String>>(0usize).unwrap().as_deref(),
        Some("earlier")
    );
    assert!(result
        .take::<Vec<surrealdb::types::RecordId>>(1usize)
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn studio_v23_upgrade_preserves_existing_watch_history() {
    let Some(server) = Server::start() else {
        return;
    };
    let db = server.raw_root("argos", "studio_upgrade").await;
    for (name, schema) in bootstrap::schemas() {
        if name != "studio" {
            db.query(schema).await.unwrap().check().unwrap();
        }
    }
    db.query(
        "CREATE watch_entry:retained SET owner='one', warning_ring=false, observation_id=3,
            is_warning=false, reviewed=false, payload='retained' RETURN NONE;
         UPSERT storage_meta:schema SET version=22, applied_at='before' RETURN NONE;",
    )
    .await
    .unwrap()
    .check()
    .unwrap();
    let upgrade = ensure_schema(&db).await.unwrap();
    assert_eq!((upgrade.previous, upgrade.version), (22, SCHEMA_VERSION));
    let mut result = db
        .query(
            "SELECT VALUE observation_id FROM ONLY watch_entry:retained;
             SELECT VALUE case_id FROM studio_case;
             SELECT VALUE payload FROM studio_review;
             SELECT VALUE target_id FROM studio_request;",
        )
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(result.take::<Option<i64>>(0usize).unwrap(), Some(3));
    for index in 1usize..=3 {
        assert!(result.take::<Vec<String>>(index).unwrap().is_empty());
    }
}

#[tokio::test]
async fn watch_preserves_owner_decisions_and_review_state_across_reopen() {
    use argos_osint_core::storage::watch;
    use fleetworks_contracts::watch::{
        Action, Decision, InferenceReason, InferenceReceipt, Kind, Observation,
    };

    let Some(mut server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "watch_reopen").await;
    let file = Observation {
        id: 1,
        at_ms: 5000,
        kind: Kind::File,
        subject: "sources.csv".into(),
        host: Some("relay.invalid".into()),
        decision: Some(Decision::default()),
        ..Default::default()
    };
    let warning = Observation {
        id: 3,
        at_ms: 4999, // A clock adjustment must not reorder the decision cutoff.
        kind: Kind::Request,
        subject: "tool-1".into(),
        host: file.host.clone(),
        warning: Some("Host matched rule".into()),
        decision: Some(Decision {
            ranked: vec![Action::LinkHost, Action::Wait],
            selected: Action::LinkHost,
            result: "Same host as file".into(),
            model: "fixture".into(),
            related: vec![1],
            inference: Some(InferenceReceipt {
                version: 1,
                feature_schema: "watch-event-features-v1".into(),
                cutoff_id: 3,
                reason: InferenceReason::ModelSelected,
                ..InferenceReceipt::default()
            }),
        }),
        ..Default::default()
    };
    let batch = [file.clone(), warning.clone()];
    watch::append(&repo, "one", &batch).await.unwrap();
    assert!(watch::review(&repo, "two", 3, true).await.is_err());
    assert_eq!(watch::observation(&repo, "two", 3).await.unwrap(), None);
    assert_eq!(watch::observation(&repo, "one", 2).await.unwrap(), None);
    assert_eq!(
        watch::observation(&repo, "one", 1).await.unwrap(),
        Some(file.clone())
    );
    assert!(watch::review(&repo, "one", 1, true).await.is_err());
    assert!(watch::latest(&repo, "two", 10).await.unwrap().is_empty());
    watch::append(&repo, "two", &batch).await.unwrap();
    watch::review(&repo, "one", 3, true).await.unwrap();
    assert!(watch::append(&repo, "one", &batch).await.is_err());
    let duplicate = Observation {
        id: 4,
        ..file.clone()
    };
    assert!(watch::append(&repo, "one", &[duplicate.clone(), duplicate])
        .await
        .is_err());
    drop(repo);
    server.restart();
    let repo = server.repo("argos", "watch_reopen").await;
    let reviewed = Observation {
        reviewed: true,
        ..warning.clone()
    };
    assert_eq!(
        watch::latest(&repo, "one", 2).await.unwrap(),
        [file, reviewed.clone()]
    );
    assert_eq!(
        watch::observation(&repo, "one", 3).await.unwrap(),
        Some(reviewed.clone())
    );
    assert_eq!(
        watch::observation(&repo, "two", 3).await.unwrap(),
        Some(warning.clone())
    );
    assert_eq!(watch::warnings(&repo, "one", 1).await.unwrap(), [reviewed]);
    assert_eq!(watch::latest(&repo, "two", 2).await.unwrap(), batch);
    watch::review(&repo, "one", 3, false).await.unwrap();
    assert_eq!(watch::latest(&repo, "one", 1).await.unwrap(), [warning]);
}

#[tokio::test]
async fn watch_rotates_warning_slots_without_reusing_review_status() {
    use argos_osint_core::storage::watch;
    use fleetworks_contracts::watch::{Kind, Observation};

    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "watch_rotate").await;
    let batch: Vec<_> = (1..=257u64)
        .map(|id| Observation {
            id,
            kind: Kind::Interface,
            subject: "fixture".into(),
            sent: id * 1024,
            warning: Some("Above baseline".into()),
            ..Default::default()
        })
        .collect();
    assert!(watch::append(&repo, "one", &batch).await.is_err());
    assert!(watch::latest(&repo, "one", 1).await.unwrap().is_empty());
    watch::append(&repo, "one", &batch[..256]).await.unwrap();
    watch::review(&repo, "one", 1, true).await.unwrap();
    watch::append(&repo, "one", &batch[256..]).await.unwrap();
    assert_eq!(
        watch::warnings(&repo, "one", usize::MAX).await.unwrap(),
        batch[1..]
    );
    let history = watch::latest(&repo, "one", 257).await.unwrap();
    assert_eq!(history.len(), 257);
    assert!(history[0].reviewed);
    assert!(!history[256].reviewed);
}

#[tokio::test]
async fn watch_rolls_up_only_committed_interface_deltas_in_a_bounded_window() {
    use argos_osint_core::storage::watch;
    use fleetworks_contracts::watch::{Hour, Kind, Observation};

    const HOUR: u64 = 3_600_000;
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "watch_hours").await;
    let split = Observation {
        id: 1,
        kind: Kind::Interface,
        at_ms: HOUR + 3000,
        duration_ms: 5000,
        sent: 11,
        received: 5,
        subject: "en0".into(),
        ..Default::default()
    };
    let tunnel = Observation {
        id: 2,
        at_ms: HOUR + 5000,
        subject: "utun0".into(),
        ..split.clone()
    };
    let gap = Observation {
        id: 3,
        kind: Kind::Gap,
        at_ms: HOUR + 5000,
        ..split.clone()
    };
    let batch = [split.clone(), tunnel, gap];
    watch::append(&repo, "one", &batch).await.unwrap();
    assert!(watch::append(&repo, "one", &batch).await.is_err());
    assert!(watch::hours(&repo, "two", 4).await.unwrap().is_empty());
    let sample = Observation {
        id: 4,
        at_ms: HOUR + 8000,
        ..split.clone()
    };
    watch::append(&repo, "one", &[sample]).await.unwrap();
    let expected = [
        Hour {
            start_ms: 0,
            subject: "en0".into(),
            duration_ms: 2000,
            sent: 4,
            received: 2,
            samples: 1,
        },
        Hour {
            start_ms: HOUR,
            subject: "en0".into(),
            duration_ms: 8000,
            sent: 18,
            received: 8,
            samples: 2,
        },
        Hour {
            start_ms: HOUR,
            subject: "utun0".into(),
            duration_ms: 5000,
            sent: 11,
            received: 5,
            samples: 1,
        },
    ];
    assert_eq!(watch::hours(&repo, "one", 10).await.unwrap(), expected);
    assert_eq!(watch::hours(&repo, "one", 2).await.unwrap(), expected[1..]);

    // The interval ends exactly on an hour. A late event outside the
    // watermark must not resurrect retired buckets.
    let fresh = Observation {
        id: 5,
        at_ms: HOUR * 700,
        ..split.clone()
    };
    let late = Observation { id: 6, ..split };
    watch::append(&repo, "one", &[fresh, late]).await.unwrap();
    assert_eq!(
        watch::hours(&repo, "one", usize::MAX).await.unwrap(),
        [Hour {
            start_ms: 699 * HOUR,
            subject: "en0".into(),
            duration_ms: 5000,
            sent: 11,
            received: 5,
            samples: 1,
        }]
    );
}

#[tokio::test]
async fn watch_session_replays_prior_evidence_and_defaults_to_offline() {
    use argos_osint_core::watch::Session;
    use fleetworks_contracts::watch::{Access, Action, Command, Kind, Observation};
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "watch_session").await;
    let mut session = Session::load(&repo, "one").await.unwrap();
    let file = Observation {
        at_ms: 5000,
        kind: Kind::File,
        subject: "notes.txt".into(),
        host: Some("relay.invalid".into()),
        sha256: Some("a".repeat(64)),
        ..Default::default()
    };
    let request = Observation {
        at_ms: 6000,
        kind: Kind::Request,
        subject: "research".into(),
        host: file.host.clone(),
        job_id: Some("research-job".into()),
        ..Default::default()
    };
    let changed = Observation {
        at_ms: 7000,
        ..file.clone()
    };
    session.record(vec![file, request, changed]).await.unwrap();
    assert!(session.command(Command::Refresh).await.is_err());
    assert!(session
        .command(Command::Lookup {
            id: 1,
            sha256: "a".repeat(64)
        })
        .await
        .is_err());
    assert!(session
        .command(Command::Run {
            id: 2,
            action: Action::Baseline
        })
        .await
        .is_err());
    session
        .command(Command::Configure {
            access: Access::Review,
        })
        .await
        .unwrap();
    assert!(session
        .command(Command::Lookup {
            id: 1,
            sha256: "b".repeat(64)
        })
        .await
        .is_err());
    let mut restored = Session::load(&repo, "one").await.unwrap();
    assert_eq!(restored.latest_observation_id(), 3);
    let snapshot = restored.snapshot(false, "off", None).await.unwrap();
    assert_eq!(snapshot.access, Access::Offline);
    assert_eq!(snapshot.observations.len(), 3);
    assert_eq!(
        snapshot.observations[1].job_id.as_deref(),
        Some("research-job")
    );
    for row in snapshot.observations {
        let decision = row.decision.as_ref().unwrap();
        assert!(row.eligible().contains(&decision.selected));
        assert!(decision.related.iter().all(|id| *id < row.id));
    }
    let result = restored
        .command(Command::Run {
            id: 2,
            action: Action::LinkHost,
        })
        .await
        .unwrap()
        .unwrap();
    assert!(result.starts_with("1 matching"));
    let mut other = Session::load(&repo, "two").await.unwrap();
    assert!(other
        .command(Command::Run {
            id: 2,
            action: Action::LinkHost
        })
        .await
        .is_err());
}

#[tokio::test]
async fn watch_rechecks_restore_the_original_window_and_report_expiry() {
    use argos_osint_core::storage::watch;
    use argos_osint_core::watch::Session;
    use fleetworks_contracts::watch::{Action, Command, Kind, Observation};

    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "watch_recheck").await;
    let mut session = Session::load(&repo, "one").await.unwrap();
    let file = Observation {
        kind: Kind::File,
        host: Some("relay.invalid".into()),
        at_ms: 1_000,
        ..Default::default()
    };
    let warning = Observation {
        kind: Kind::Request,
        host: file.host.clone(),
        warning: Some("Review".into()),
        at_ms: 2_000,
        ..Default::default()
    };
    // A later arrival with an earlier timestamp must never inflate the match count.
    session
        .record(vec![file.clone(), file.clone(), warning, file])
        .await
        .unwrap();
    let original = watch::observation(&repo, "one", 3).await.unwrap().unwrap();
    let recheck = || Command::Run {
        id: 3,
        action: Action::LinkHost,
    };
    let first = session.command(recheck()).await.unwrap();
    assert!(first.as_deref().unwrap().starts_with("2 matching"));

    async fn advance(session: &mut Session, mut count: usize) {
        while count > 0 {
            let batch = count.min(watch::MAX_BATCH);
            session
                .record(vec![Observation::default(); batch])
                .await
                .unwrap();
            count -= batch;
        }
    }

    advance(&mut session, 2048).await;
    assert_eq!(session.command(recheck()).await.unwrap(), first);
    drop(session);
    let mut restored = Session::load(&repo, "one").await.unwrap();
    assert_eq!(restored.command(recheck()).await.unwrap(), first);

    // Overwrite the first event, then the remaining context and warning slot.
    advance(&mut restored, 8193 - 2052).await;
    let partial = restored.command(recheck()).await.unwrap().unwrap();
    assert!(partial.starts_with("Partial history"));
    assert!(partial.contains("1 matching"));
    advance(&mut restored, 2).await;
    let expired = restored.command(recheck()).await.unwrap().unwrap();
    assert!(expired.starts_with("History unavailable"));
    assert_eq!(
        watch::observation(&repo, "one", 3).await.unwrap(),
        Some(original)
    );
}

#[tokio::test]
async fn watch_restart_requires_a_fresh_interface_baseline() {
    use argos_osint_core::storage::watch;
    use argos_osint_core::watch::Session;
    use fleetworks_contracts::watch::{Action, Command, Kind, Observation};

    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "watch_baseline").await;
    let mut session = Session::load(&repo, "one").await.unwrap();
    let sample = Observation {
        kind: Kind::Interface,
        subject: "test".into(),
        at_ms: 60_000,
        duration_ms: 60_000,
        sent: 100,
        ..Default::default()
    };
    let spike = Observation {
        at_ms: 65_000,
        duration_ms: 5000,
        sent: 10 << 20,
        ..sample.clone()
    };
    session.record(vec![sample]).await.unwrap();
    assert_eq!(session.begin_sampling(), 1);
    session.record(vec![spike]).await.unwrap();
    let row = watch::observation(&repo, "one", 2).await.unwrap().unwrap();
    assert!(row.warning.is_none());
    let mut restored = Session::load(&repo, "one").await.unwrap();
    let result = restored
        .command(Command::Run {
            id: 2,
            action: Action::Baseline,
        })
        .await
        .unwrap()
        .unwrap();
    assert!(result.contains("0 seconds of prior interface coverage"));
}
