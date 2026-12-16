//! Requester membership must filter every activity read before pagination.
#![cfg(feature = "surreal")]

mod support;
#[path = "support/workstation.rs"]
mod workstation;

use argos_osint_core::jobs_view::JobFilter;
use argos_osint_core::storage::inbox_qa as qa;
use argos_osint_core::storage::job_context::InteractiveAdmission;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::jobs;
use argos_osint_core::storage::jobs::NewJob;
use argos_osint_core::storage::jobs::NewTask;
use argos_osint_core::storage::jobs_view as view;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::tx::TxError;
use chrono::Utc;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaDecisionPreference;
use fleetworks_contracts::chat::QaGeneratorPreference;
use fleetworks_contracts::chat::QaModelTarget;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurnRequest;
use fleetworks_contracts::chat::QaTurnState;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::JobOrigin;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::OriginSource;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::qa_worker::QaContextUsage;
use fleetworks_contracts::qa_worker::QaDialogueKind;
use fleetworks_contracts::qa_worker::QaPassage;
use fleetworks_contracts::qa_worker::QaWorkerDialogue;
use fleetworks_contracts::qa_worker::QaWorkerRequest;
use support::Server;
use surrealdb::engine::any::Any;
use surrealdb::types::RecordId;
use surrealdb::Surreal;
use workstation::{
    authority, ready_qa_replica, register, start_qa_delivery, start_qa_fixture, QA_PLACEMENT,
    QA_WORKER,
};

fn scope(context: &RegisteredContext, child: bool) -> ActivityScope {
    let _ = child;
    ActivityScope::for_workstation(context)
}

async fn job(db: &Surreal<Any>, id: &str, parent: Option<&str>, kind: &str) {
    jobs::create_job(
        db,
        &NewJob {
            id,
            parent,
            kind,
            operation: "summaries",
            created_at: Utc::now(),
        },
        &[],
    )
    .await
    .expect("fixture job");
    db.query("UPDATE $job SET state='queued', app='intel', title=$title, error_summary=$error, provider='private-provider', result_ref='private-result' RETURN NONE")
        .bind(("job", surrealdb::types::RecordId::new("job", id.to_owned())))
        .bind(("title", format!("private-title-{id}"))).bind(("error", format!("private-error-{id}")))
        .await.expect("fixture metadata").check().expect("fixture metadata statement");
}

async fn associate(
    repo: &Repository,
    context: &RegisteredContext,
    id: &str,
    key: &str,
    kind: &str,
) {
    let origin = JobOrigin::new(
        context,
        OriginSource::Native,
        key.into(),
        Utc::now().to_rfc3339(),
        1,
        Vec::new(),
    );
    let admission = InteractiveAdmission::native(authority(), context.clone(), origin)
        .expect("trusted fixture adapter");
    job_dispatch::enable_pool(repo.db(), "activity_fixture")
        .await
        .expect("explicit fixture consumer");
    let task_id = format!("{id}:execute");
    job_dispatch::submit_interactive(
        repo.db(),
        &NewJob {
            id,
            parent: None,
            kind,
            operation: "summaries",
            created_at: Utc::now(),
        },
        &NewTask {
            id: &task_id,
            job: id,
            pool: "activity_fixture",
            operation: "summaries",
            input_hash: "fixture-input",
            priority: 0,
            deps: Vec::new(),
            created_at: Utc::now(),
        },
        &admission,
    )
    .await
    .expect("actual proof-fenced job/task/outbox admission");
    repo.db().query("UPDATE $job SET app='intel', title=$title, error_summary=$error, provider='private-provider', result_ref='private-result' RETURN NONE")
        .bind(("job", surrealdb::types::RecordId::new("job", id.to_owned())))
        .bind(("title", format!("private-title-{id}"))).bind(("error", format!("private-error-{id}")))
        .await.expect("fixture metadata").check().expect("fixture metadata statement");
}

#[tokio::test]
async fn node_child_deployment_and_causal_membership_filter_before_limits_and_facets() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "workstation_activity_scope").await;
    let db = repo.db();
    let first = register(&repo, "node-a", "research").await;
    let second = register(&repo, "node-a", "analysis").await;
    assert_eq!(first.workstation_id, second.workstation_id);
    assert_eq!(first.registration_id, second.registration_id);
    let foreign = register(&repo, "node-b", "research").await;
    let ordering_epoch = Utc::now();
    for (id, context) in [
        ("owned-a", &first),
        ("owned-b", &second),
        ("other-node", &foreign),
    ] {
        associate(&repo, context, id, id, "task").await;
    }
    job(db, "other-deployment", None, "task").await;
    // Adversarial foreign-deployment metadata must not grant membership.
    db.query("CREATE job_origin:other_deployment SET job_id='other-deployment', root_id='other-deployment', scope_id='scope-a', deployment_id='foreign-deployment', workstation_id=$node, workspace_id=$child, origin_json='{}'; CREATE job_request:other_deployment SET request_key='foreign-deployment', operation='summaries', job_id='other-deployment', scope_id='scope-a', deployment_id='foreign-deployment', registration_id=$registration, workstation_id=$node, workspace_id=$child, requested_at=$now, origin_json='{}';")
        .bind(("node",first.workstation_id.clone())).bind(("child",String::from("legacy-child")))
        .bind(("registration",first.registration_id.clone())).bind(("now",Utc::now().to_rfc3339()))
        .await.expect("adversarial foreign fixture").check().expect("foreign fixture statement");
    job(db, "legacy", None, "task").await;
    associate(&repo, &first, "system", "service-request", "service").await;
    // The production child path copies origin under the real registry fence.
    job(db, "causal-child", Some("owned-a"), "task").await;
    job(db, "parent-link-only", None, "task").await;
    db.query("UPDATE $child SET parent=$parent,root=$parent RETURN NONE")
        .bind((
            "child",
            surrealdb::types::RecordId::new("job", "parent-link-only"),
        ))
        .bind(("parent", surrealdb::types::RecordId::new("job", "owned-a")))
        .await
        .expect("adversarial parent-only fixture")
        .check()
        .expect("parent fixture statement");
    db.query("FOR $i IN 0..205 { LET $job = type::record('job', string::concat('foreign-', <string>$i)); CREATE $job SET root=$job, kind='task', operation='summaries', state='running', app='foreign-only', created_at=time::now(), updated_at=<datetime>$foreign_updated; };")
        .bind(("foreign_updated", (ordering_epoch + chrono::Duration::seconds(1)).to_rfc3339()))
        .await.expect("crowded foreign jobs").check().expect("crowded foreign statements");
    // Preserve genuine admission/origins; pin only mutable ordering metadata.
    // Tied owned rows use ascending key, while the newer foreign crowd must be
    // excluded before either the large or one-row LIMIT is applied.
    db.query("UPDATE job SET updated_at=<datetime>$owned_updated WHERE id IN [$first,$second] RETURN NONE")
        .bind(("owned_updated", ordering_epoch.to_rfc3339()))
        .bind(("first", surrealdb::types::RecordId::new("job", "owned-a")))
        .bind(("second", surrealdb::types::RecordId::new("job", "owned-b")))
        .await.expect("controlled tied ordering after real admission").check().expect("ordering statement");
    let node = scope(&first, false);
    let rows = view::list_activity_jobs(db, "scope-a", &node, &JobFilter::default(), 200)
        .await
        .expect("node activity");
    let ids: std::collections::BTreeSet<_> = rows.iter().map(|row| row.job.id.as_str()).collect();
    assert_eq!(ids, ["owned-a", "owned-b"].into_iter().collect());
    let small_page = view::list_activity_jobs(db, "scope-a", &node, &JobFilter::default(), 1)
        .await
        .expect("small page");
    assert_eq!(small_page.len(), 1);
    assert_eq!(
        small_page[0].job.id, "owned-a",
        "ascending key breaks equal rank/update ties after membership filtering"
    );
    let child = scope(&first, true);
    assert_eq!(
        view::list_activity_jobs(db, "scope-a", &child, &JobFilter::default(), 100)
            .await
            .expect("child page")[0]
            .job
            .id,
        "owned-a"
    );
    assert_eq!(
        view::activity_job_counts(db, "scope-a", &node)
            .await
            .expect("scoped counts")
            .queued,
        2
    );
    assert_eq!(
        view::activity_job_apps(db, "scope-a", &node)
            .await
            .expect("scoped app facets"),
        vec!["intel"]
    );
    assert!(
        view::get_activity_job(db, "scope-a", &child, "causal-child")
            .await
            .expect("causal child")
            .is_some()
    );
    for id in [
        "other-node",
        "other-deployment",
        "legacy",
        "system",
        "parent-link-only",
    ] {
        assert!(
            view::get_activity_job(db, "scope-a", &child, id)
                .await
                .expect("guessed ID check")
                .is_none(),
            "unauthorized guessed ID {id}"
        );
    }
    assert!(
        view::list_activity_jobs(db, "different-scope", &node, &JobFilter::default(), 100)
            .await
            .expect("other authority")
            .is_empty()
    );
    db.query("UPDATE job SET state='running', updated_at=<datetime>$updated WHERE id IN $selected RETURN NONE")
        .bind(("updated", ordering_epoch.to_rfc3339()))
        .bind(("selected", ["owned-a", "owned-b", "other-node"].map(|id| RecordId::new("job", id)).to_vec()))
        .await
        .unwrap()
        .check()
        .unwrap();
    let (running, names) = view::running_activity_jobs(db, "scope-a", &node, 1)
        .await
        .unwrap();
    assert_eq!(running, 2);
    assert_eq!(names.len(), 1);
    assert_eq!(names[0].job_id, "owned-a");
    assert_eq!(names[0].title, "private-title-owned-a");

    db.query("UPDATE $running SET state='running', progress_done=3, progress_total=9, updated_at=<datetime>$at RETURN NONE;
              UPDATE $queued SET state='queued', updated_at=<datetime>$at RETURN NONE;")
        .bind(("running", RecordId::new("job", "owned-a")))
        .bind(("queued", RecordId::new("job", "owned-b")))
        .bind(("at", ordering_epoch.to_rfc3339()))
        .await
        .unwrap()
        .check()
        .unwrap();
    let (page, complete) = view::active_activity_jobs(db, "scope-a", &node, 1)
        .await
        .unwrap();
    assert!(!complete);
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].job_id, "owned-a");
    assert_eq!(page[0].title, "private-title-owned-a");
    assert_eq!(page[0].state, "running");
    assert_eq!(
        (page[0].progress_done, page[0].progress_total),
        (Some(3), Some(9))
    );
    let (page, complete) = view::active_activity_jobs(db, "scope-a", &node, 2)
        .await
        .unwrap();
    assert!(complete);
    assert_eq!(page.len(), 2);
    assert_eq!(page[1].job_id, "owned-b");
    assert_eq!(page[1].state, "queued");
    let (page, complete) = view::active_activity_jobs(db, "different-scope", &node, 2)
        .await
        .unwrap();
    assert!(complete);
    assert!(page.is_empty());
}

#[tokio::test]
async fn shared_reuse_preserves_creator_but_private_fields_and_search_stay_unavailable() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "workstation_activity_shared").await;
    let db = repo.db();
    let first = register(&repo, "node-a", "research").await;
    let other = register(&repo, "node-b", "analysis").await;
    associate(&repo, &first, "shared", "original", "task").await;
    let first_scope = scope(&first, true);
    db.query("UPDATE job:shared SET state='running' RETURN NONE")
        .await
        .unwrap()
        .check()
        .unwrap();
    let (running, names) = view::running_activity_jobs(db, "scope-a", &first_scope, 1)
        .await
        .unwrap();
    assert_eq!(running, 1);
    assert_eq!(names[0].title, "private-title-shared");
    let before = view::get_activity_job(db, "scope-a", &first_scope, "shared")
        .await
        .expect("original job")
        .expect("member");
    assert!(before.private_details_available);
    assert_eq!(before.job.title, "private-title-shared");

    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        first.clone(),
    );
    let setting = qa::set(&repo, &actor, 0, true).await.expect("enable QA");
    let source = ChatSourceReference::new(ChatSourceKind::Job, "shared".into()).unwrap();
    let request = QaTurnRequest::new(
        "private-job-answer".into(),
        MutationContext::new(&first),
        "What jobs are running?".into(),
        None,
    )
    .unwrap();
    let id = qa::accepted_turn_id(&actor, &request, setting.history_generation).unwrap();
    let at = Utc::now();
    let text = "Private-title-shared is running.";
    let mut worker_request = QaWorkerRequest::new(
        id.clone(),
        id,
        request.question.clone(),
        vec![QaPassage::new("passage-0".into(), text.into())],
    );
    worker_request.dialogue = Some(QaWorkerDialogue {
        kind: QaDialogueKind::Operational,
        history: Vec::new(),
    });
    let evidence = qa::FrozenEvidence {
        request: worker_request,
        sources: vec![qa::Source {
            opaque_id: "passage-0".into(),
            reference: source.clone(),
            label: "Selected job".into(),
            observed_at: at.to_rfc3339(),
            provenance: None,
            measurement: None,
            whole_passage: false,
        }],
        sampled_at_ms: at.timestamp_millis(),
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
    assert!(matches!(
        qa::admit(&repo, &actor, &request, evidence.clone(), metadata(), setting.generation).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:generator_unavailable"
    ));
    assert!(qa::latest(&repo, &actor).await.unwrap().is_none());
    ready_qa_replica(&repo, setting.generation).await;
    let queued = qa::admit(
        &repo,
        &actor,
        &request,
        evidence.clone(),
        metadata(),
        setting.generation,
    )
    .await
    .expect("admit private job question with a ready worker");
    assert_eq!(queued.state, QaTurnState::Queued);
    let lease = start_qa_delivery(&repo).await;
    let target = QaModelTarget::default();
    assert!(qa::publish_findings_and_complete(
        &repo,
        &lease,
        QaTurnState::Answered,
        &[evidence.sources[0].finding(text.into(), 0, text.chars().count() as u32)],
        qa::ModelResult {
            context: Some(QaContextUsage::new(target.input_tokens(), 48, 1)),
            reply: Some(text.into()),
            model_target: Some(target),
            next_routes: None,
        },
    )
    .await
    .unwrap());
    let answer = qa::latest(&repo, &actor).await.unwrap().unwrap().0;
    assert!(
        qa::beat(&repo, QA_PLACEMENT, QA_WORKER, setting.generation, false)
            .await
            .unwrap()
    );
    assert_eq!(answer.state, QaTurnState::Answered);
    assert_eq!(
        qa::replay(&repo, &actor, &request).await.unwrap(),
        Some(answer.clone())
    );
    assert_eq!(qa::history(&repo, &actor).await.unwrap(), vec![answer]);

    associate(&repo, &other, "shared", "reuse-other-node", "task").await;
    assert!(matches!(
        qa::replay(&repo, &actor, &request).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    let mut pending = request;
    pending.request_id = "private-job-race".into();
    assert!(matches!(
        qa::admit(&repo, &actor, &pending, evidence, metadata(), setting.generation).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(qa::latest(&repo, &actor).await.unwrap().is_none());
    assert!(
        qa::history(&repo, &actor).await.unwrap().is_empty(),
        "A retained exchange cannot reveal private details after the job is shared",
    );
    assert!(qa::last_answered_prompt(&repo, &actor)
        .await
        .unwrap()
        .is_none());

    for selected in [first_scope, scope(&other, true)] {
        let row = view::get_activity_job(db, "scope-a", &selected, "shared")
            .await
            .expect("shared job")
            .expect("genuine requester");
        assert!(
            row.status_only && !row.private_details_available && !row.activity_actions_available
        );
        assert_eq!(row.job.id, "shared");
        assert_eq!(row.job.state, "running");
        assert!(!row.job.cancellable);
        let (running, names) = view::running_activity_jobs(db, "scope-a", &selected, 1)
            .await
            .unwrap();
        assert_eq!(running, 1);
        assert!(names.is_empty());
        let (active, complete) = view::active_activity_jobs(db, "scope-a", &selected, 2)
            .await
            .unwrap();
        assert!(
            !complete,
            "shared activity makes the private projection incomplete"
        );
        assert!(active.is_empty());
        let json = serde_json::to_string(&row).expect("row wire serialization");
        for private in [
            "private-title",
            "private-error",
            "private-provider",
            "private-result",
        ] {
            assert!(
                !json.contains(private),
                "private value escaped status projection"
            );
        }
        let filter = JobFilter {
            text: "private-title-shared".into(),
            ..Default::default()
        };
        assert!(
            view::list_activity_jobs(db, "scope-a", &selected, &filter, 100)
                .await
                .expect("private search oracle check")
                .is_empty()
        );
    }
    let mut result=db.query("RETURN job_origin:shared.workstation_id; SELECT VALUE workstation_id FROM job_request WHERE job_id='shared';")
        .await.expect("creator audit").check().expect("creator audit statements");
    assert_eq!(
        result
            .take::<Option<String>>(0)
            .expect("saved creator")
            .as_deref(),
        Some(first.workstation_id.as_str())
    );
    let mut requesters = result.take::<Vec<String>>(1).expect("request associations");
    let mut expected = vec![first.workstation_id.clone(), other.workstation_id.clone()];
    requesters.sort();
    expected.sort();
    assert_eq!(requesters, expected);
}

#[tokio::test]
async fn qa_job_thread_anchor_stays_private_when_the_question_ignores_its_attachment() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "assistant_private_thread").await;
    let first = register(&repo, "node-a", "research").await;
    let other = register(&repo, "node-b", "analysis").await;
    associate(&repo, &first, "thread-job", "original", "task").await;
    let actor_for = |context: &RegisteredContext| {
        qa::Actor::new(
            "scope-a".into(),
            "fixture-native".into(),
            "fixture-access".into(),
            context.clone(),
        )
    };
    let actor = actor_for(&first);
    let stranger = actor_for(&other);
    let setting = qa::set(&repo, &actor, 0, true).await.unwrap();
    let source = ChatSourceReference::new(ChatSourceKind::Job, "thread-job".into()).unwrap();
    let thread = qa::threads::open(&repo, &actor, &source).await.unwrap();
    assert_eq!(thread.scope.source(), Some(&source));
    assert!(qa::threads::history(&repo, &actor, &thread.scope)
        .await
        .unwrap()
        .is_empty());
    assert!(qa::threads::list(&repo, &stranger)
        .await
        .unwrap()
        .is_empty());
    assert!(matches!(
        qa::threads::open(&repo, &stranger, &source).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(matches!(
        qa::threads::delete_thread(&repo, &stranger, &thread.scope, thread.updated_at).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    let request = QaTurnRequest::new(
        "anchored-standalone".into(),
        MutationContext::new(&first),
        "What is the capital of Japan?".into(),
        Some(source.clone()),
    )
    .unwrap()
    .with_thread(thread.scope.clone())
    .unwrap();
    ready_qa_replica(&repo, setting.generation).await;
    let id = qa::accepted_turn_id(&actor, &request, setting.history_generation).unwrap();
    let mut worker = QaWorkerRequest::new(id.clone(), id, request.question.clone(), Vec::new());
    worker.dialogue = Some(QaWorkerDialogue {
        kind: QaDialogueKind::General,
        history: Vec::new(),
    });
    let evidence = qa::FrozenEvidence {
        request: worker,
        sources: Vec::new(),
        sampled_at_ms: Utc::now().timestamp_millis(),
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
    let queued = qa::admit(
        &repo,
        &actor,
        &request,
        evidence.clone(),
        metadata(),
        setting.generation,
    )
    .await
    .unwrap();
    let canceled = qa::cancel(&repo, &actor, &queued.turn_id).await.unwrap();
    assert_eq!(canceled.state, QaTurnState::Canceled);
    assert_eq!(
        qa::threads::history(&repo, &actor, &thread.scope)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(qa::history(&repo, &actor).await.unwrap().is_empty());
    assert!(qa::threads::history(&repo, &actor, &QaThreadScope::General)
        .await
        .unwrap()
        .is_empty());
    let mut changed = request.clone();
    changed.thread = None;
    assert!(matches!(
        qa::replay(&repo, &actor, &changed).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:id_conflict"
    ));

    let instance = |id: &str| QaThreadScope::SourceInstance {
        source: source.clone(),
        instance_id: id.into(),
    };
    let first_launch = instance("source-launch-1");
    let second_launch = instance("source-launch-2");
    assert!(
        qa::threads::prepare_admission(&repo, &actor, Some(&first_launch))
            .await
            .is_err()
    );
    let opened = qa::threads::open_scope(&repo, &actor, &first_launch)
        .await
        .unwrap();
    let retry = qa::threads::open_scope(&repo, &actor, &first_launch)
        .await
        .unwrap();
    let fresh = qa::threads::open_scope(&repo, &actor, &second_launch)
        .await
        .unwrap();
    assert_eq!(opened.scope, retry.scope);
    assert_eq!(opened.updated_at, retry.updated_at);
    assert_ne!(opened.scope, fresh.scope);
    assert!(qa::threads::history(&repo, &actor, &fresh.scope)
        .await
        .unwrap()
        .is_empty());
    assert!(qa::threads::open_scope(&repo, &stranger, &second_launch)
        .await
        .is_err());
    assert_eq!(qa::threads::list(&repo, &actor).await.unwrap().len(), 3);

    associate(&repo, &other, "thread-job", "reuse-other-node", "task").await;
    assert!(qa::threads::list(&repo, &actor).await.unwrap().is_empty());
    assert!(qa::latest(&repo, &actor).await.unwrap().is_none());
    assert!(matches!(
        qa::threads::history(&repo, &actor, &thread.scope).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(matches!(
        qa::cancel(&repo, &actor, &queued.turn_id).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(matches!(
        qa::replay(&repo, &actor, &request).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    let mut pending = request;
    pending.request_id = "private-anchor-race".into();
    assert!(matches!(
        qa::admit(&repo, &actor, &pending, evidence, metadata(), setting.generation).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
}

#[tokio::test]
async fn qa_source_thread_erasure_fences_reopen_and_preserves_general() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "assistant_thread_erasure").await;
    let context = register(&repo, "node-a", "research").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let setting = qa::set(&repo, &actor, 0, true).await.unwrap();
    ready_qa_replica(&repo, setting.generation).await;
    let source = ChatSourceReference::new(ChatSourceKind::Readiness, "gateway".into()).unwrap();
    let initial = qa::threads::open(&repo, &actor, &source).await.unwrap();
    let make_request = |id: &str, scope: &QaThreadScope| {
        QaTurnRequest::new(
            id.into(),
            MutationContext::new(&context),
            "Thank you".into(),
            scope.source().cloned(),
        )
        .unwrap()
        .with_thread(scope.clone())
        .unwrap()
    };
    let inputs = |request: &QaTurnRequest| {
        let id = qa::accepted_turn_id(&actor, request, setting.history_generation).unwrap();
        let mut worker = QaWorkerRequest::new(id.clone(), id, request.question.clone(), Vec::new());
        worker.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Acknowledgement,
            history: Vec::new(),
        });
        (
            qa::FrozenEvidence {
                request: worker,
                sources: Vec::new(),
                sampled_at_ms: Utc::now().timestamp_millis(),
            },
            qa::AdmissionMetadata {
                subject: None,
                observation: None,
                related_activity: None,
                status_check_tally: None,
                used_previous_exchange: false,
                response_started_at_ms: None,
                conversation: Default::default(),
            },
        )
    };
    let general = make_request("surviving-general", &QaThreadScope::General);
    let (evidence, metadata) = inputs(&general);
    let general_turn = qa::admit(
        &repo,
        &actor,
        &general,
        evidence,
        metadata,
        setting.generation,
    )
    .await
    .unwrap();
    qa::cancel(&repo, &actor, &general_turn.turn_id)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;

    let original = make_request("erased-source", &initial.scope);
    let (evidence, metadata) = inputs(&original);
    let turn = qa::admit(
        &repo,
        &actor,
        &original,
        evidence,
        metadata,
        setting.generation,
    )
    .await
    .unwrap();
    assert!(matches!(
        qa::threads::delete_thread(&repo, &actor, &initial.scope, initial.updated_at).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:active"
    ));
    qa::cancel(&repo, &actor, &turn.turn_id).await.unwrap();
    let confirmed = qa::threads::list(&repo, &actor)
        .await
        .unwrap()
        .into_iter()
        .find(|thread| thread.scope == initial.scope)
        .unwrap();
    assert!(confirmed.updated_at > initial.updated_at);
    assert!(matches!(
        qa::threads::delete_thread(&repo, &actor, &initial.scope, initial.updated_at).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:revision"
    ));
    let pending = make_request("pending-before-erasure", &initial.scope);
    let fence = qa::threads::prepare_admission(&repo, &actor, pending.thread.as_ref())
        .await
        .unwrap()
        .unwrap();

    for _ in 0..2 {
        qa::threads::delete_thread(&repo, &actor, &confirmed.scope, confirmed.updated_at)
            .await
            .unwrap();
    }
    assert!(qa::latest(&repo, &actor).await.unwrap().is_none());
    assert!(matches!(
        qa::replay(&repo, &actor, &original).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(matches!(
        qa::threads::prepare_admission(&repo, &actor, pending.thread.as_ref()).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    assert!(matches!(
        qa::threads::history(&repo, &actor, &initial.scope).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    let threads = qa::threads::list(&repo, &actor).await.unwrap();
    let [general_thread] = threads.as_slice() else {
        panic!("expected only the General thread");
    };
    assert_eq!(general_thread.scope, QaThreadScope::General);
    let history = qa::threads::history(&repo, &actor, &general_thread.scope)
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].turn.turn_id, general_turn.turn_id);
    assert!(matches!(
        qa::threads::delete_thread(&repo, &actor, &general_thread.scope, general_thread.updated_at).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
    ));
    let reopened = qa::threads::open(&repo, &actor, &source).await.unwrap();
    assert!(reopened.updated_at > confirmed.updated_at);
    assert!(matches!(
        qa::threads::delete_thread(&repo, &actor, &confirmed.scope, confirmed.updated_at).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:revision"
    ));
    let (evidence, metadata) = inputs(&pending);
    assert!(matches!(
        qa::admit_fenced(&repo, &actor, &pending, evidence, metadata, setting.generation, Some(&fence)).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:revision"
    ));
    assert!(qa::threads::history(&repo, &actor, &reopened.scope)
        .await
        .unwrap()
        .is_empty());
    let next = make_request("after-explicit-reopen", &reopened.scope);
    let fence = qa::threads::prepare_admission(&repo, &actor, next.thread.as_ref())
        .await
        .unwrap()
        .unwrap();
    assert!(
        qa::beat(&repo, QA_PLACEMENT, QA_WORKER, setting.generation, true)
            .await
            .unwrap()
    );
    let (evidence, metadata) = inputs(&next);
    let queued = qa::admit_fenced(
        &repo,
        &actor,
        &next,
        evidence,
        metadata,
        setting.generation,
        Some(&fence),
    )
    .await
    .unwrap();
    assert_eq!(queued.state, QaTurnState::Queued);
}

#[tokio::test]
async fn qa_generator_replacement_fences_output_and_ignores_retired_decision_preferences() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server
        .repo("argos", "workstation_assistant_preferences")
        .await;
    let context = register(&repo, "node-a", "research").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let db = repo.db();
    assert_eq!(
        qa::setting(&repo).await.unwrap().generator_preference,
        QaGeneratorPreference::Gpt2Small
    );
    db.query("CREATE inbox_qa_settings:current SET enabled=false, revision=4, generation=3, epoch='', model_target='flan_t5_base' RETURN NONE")
        .await.unwrap().check().unwrap();
    let migrated = qa::setting(&repo).await.unwrap();
    assert_eq!(
        migrated.generator_preference,
        QaGeneratorPreference::Gpt2Small
    );
    assert_eq!(
        migrated.decision_preference,
        QaDecisionPreference::RulesOnly
    );
    for obsolete in ["julia1_q8", "vllm_d3_edge_q8", "rules_only"] {
        db.query("UPDATE inbox_qa_settings:current SET decision_preference=$obsolete RETURN NONE")
            .bind(("obsolete", obsolete))
            .await
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(qa::setting(&repo).await.unwrap(), migrated);
    }
    let automatic = qa::update(
        &repo,
        &actor,
        migrated.revision,
        qa::SettingUpdate {
            generator_preference: Some(QaGeneratorPreference::Automatic),
            ..qa::SettingUpdate::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        qa::setting(&repo).await.unwrap().generator_preference,
        QaGeneratorPreference::Automatic
    );
    let enabled = qa::set(&repo, &actor, automatic.revision, true)
        .await
        .unwrap();

    let (request, lease) = start_qa_fixture(
        &repo,
        &actor,
        &context,
        enabled,
        "lease-before-model-switch",
    )
    .await;

    let decision = qa::update(
        &repo,
        &actor,
        enabled.revision,
        qa::SettingUpdate {
            decision_preference: Some(QaDecisionPreference::Julia1Q8),
            ..qa::SettingUpdate::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(decision, enabled);
    assert!(
        qa::beat(&repo, QA_PLACEMENT, QA_WORKER, enabled.generation, true)
            .await
            .unwrap()
    );
    let running = qa::replay(&repo, &actor, &request).await.unwrap().unwrap();
    assert_eq!(running.state, QaTurnState::Running);

    let generator = qa::update(
        &repo,
        &actor,
        decision.revision,
        qa::SettingUpdate {
            generator_preference: Some(QaGeneratorPreference::FlanT5Small),
            ..qa::SettingUpdate::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        generator.generator_preference,
        QaGeneratorPreference::FlanT5Small
    );
    assert_eq!(generator.decision_generation, decision.decision_generation);
    assert!(
        !qa::beat(&repo, QA_PLACEMENT, QA_WORKER, enabled.generation, true)
            .await
            .unwrap()
    );
    assert!(!qa::publish(&repo, &lease, QaTurnState::Failed, None)
        .await
        .unwrap());
    let canceled = qa::replay(&repo, &actor, &request).await.unwrap().unwrap();
    assert_eq!(canceled.turn_id, running.turn_id);
    assert_eq!(canceled.state, QaTurnState::Canceled);
    assert!(canceled.findings.is_empty());
}

#[tokio::test]
async fn qa_off_serializes_with_worker_and_health_writes_and_retires_their_generation() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "workstation_assistant_off").await;
    let context = register(&repo, "node-a", "research").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let enabled = qa::update(
        &repo,
        &actor,
        qa::setting(&repo).await.unwrap().revision,
        qa::SettingUpdate {
            enabled: Some(true),
            generator_preference: Some(QaGeneratorPreference::FlanT5Small),
            decision_preference: Some(QaDecisionPreference::Julia1Q8),
        },
    )
    .await
    .unwrap();
    let (request, lease) =
        start_qa_fixture(&repo, &actor, &context, enabled, "lease-before-off").await;
    assert_eq!(
        qa::latest(&repo, &actor).await.unwrap().unwrap().0.state,
        QaTurnState::Running,
    );

    const PROBE: &str = "qa-health-fixture";
    assert!(matches!(
        qa::claim_health(&repo, PROBE, enabled.generation, 0, true)
            .await
            .unwrap(),
        qa::HealthClaim::Probe(_),
    ));
    let sample = qa::HealthSample {
        sampled_at_ms: Utc::now().timestamp_millis(),
        facts: Vec::new(),
    };
    let worker_repo = repo.clone();
    let probe_repo = repo.clone();
    let reader_repo = repo.clone();
    // The transcript lookup also writes the registration guard.
    let (renewed, sampled, transcript, off) = tokio::join!(
        biased;
        qa::beat(&worker_repo, QA_PLACEMENT, QA_WORKER, enabled.generation, true),
        qa::put_health(&probe_repo, PROBE, enabled.generation, &sample),
        qa::latest(&reader_repo, &actor),
        qa::set(&repo, &actor, enabled.revision, false),
    );
    assert!(renewed.expect("worker heartbeat before Off"));
    assert!(sampled.expect("health publication before Off"));
    assert_eq!(
        transcript
            .expect("transcript lookup before Off")
            .unwrap()
            .0
            .state,
        QaTurnState::Running,
    );
    let off = off.expect("one Off request commits despite overlapping QA writes");
    assert_eq!(qa::setting(&repo).await.unwrap(), off);
    assert!(!off.enabled);
    assert_eq!(off.revision, enabled.revision + 1);
    assert_eq!(off.generator_preference, enabled.generator_preference);
    assert_eq!(off.decision_preference, enabled.decision_preference);

    assert!(!qa::beat(
        &worker_repo,
        QA_PLACEMENT,
        QA_WORKER,
        enabled.generation,
        true
    )
    .await
    .unwrap());
    assert!(
        !qa::put_health(&probe_repo, PROBE, enabled.generation, &sample)
            .await
            .unwrap()
    );
    assert!(
        !qa::publish(&worker_repo, &lease, QaTurnState::Failed, None)
            .await
            .unwrap()
    );
    assert!(matches!(
        qa::replay(&repo, &actor, &request).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:off"
    ));
    assert!(qa::latest(&repo, &actor).await.unwrap().is_none());
    let mut stored = repo
        .db()
        .query(
            "RETURN record::exists($job) OR record::exists($task) OR record::exists($turn)
                OR record::exists(inbox_qa_health:current);
         SELECT VALUE true FROM attempt WHERE root=$job LIMIT 1;
         SELECT VALUE true FROM inbox_qa_latest LIMIT 1;",
        )
        .bind(("job", RecordId::new("job", lease.task.job_id.clone())))
        .bind(("task", RecordId::new("task", lease.task.id.clone())))
        .bind((
            "turn",
            RecordId::new("inbox_qa_exchange", lease.task.job_id.clone()),
        ))
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(stored.take::<Option<bool>>(0).unwrap(), Some(false));
    assert!(stored.take::<Vec<bool>>(1).unwrap().is_empty());
    assert!(stored.take::<Vec<bool>>(2).unwrap().is_empty());

    assert!(qa::replica_stopping(&repo).await.unwrap());
    qa::forget_replica(&worker_repo, QA_PLACEMENT, QA_WORKER)
        .await
        .unwrap();
    assert!(!qa::replica_stopping(&repo).await.unwrap());
}
