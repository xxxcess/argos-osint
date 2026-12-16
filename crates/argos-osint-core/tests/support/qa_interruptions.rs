//! Interrupt real leased turns at two phases, then race stale deliveries
//! against a retry. Each case owns a fresh history generation.
use super::*;
use chrono::Utc;
use fleetworks_contracts::chat::{ChatSourceKind, ChatSourceReference, QaTurnRequest};
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::qa_worker::{
    QaDialogueKind, QaPassage, QaWorkerDialogue, QaWorkerRequest,
};
use workstation::{ready_qa_replica, start_qa_delivery};

#[derive(Debug, Clone, Copy)]
enum LateArrival {
    BeforeRetry,
    DuringRetry,
    AfterAnswer,
}

#[tokio::test]
async fn qa_interrupted_turns_fence_late_workers_across_30_retries() {
    let Some(server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "qa_interruptions").await;
    let context = register(&repo, "node-a", "interrupted").await;
    let actor = qa::Actor::new(
        "scope-a".into(),
        "fixture-native".into(),
        "fixture-access".into(),
        context.clone(),
    );
    let mut enabled = qa::set(&repo, &actor, 0, true).await.unwrap();
    let mut count = 0;
    for (id, label) in [
        ("gateway", "Gateway"),
        ("datastore", "Datastore"),
        ("jobs", "Jobs"),
        ("actor_catalog", "Actor catalog"),
        ("actor_search", "Actor search"),
    ] {
        for writing in [false, true] {
            for arrival in [
                LateArrival::BeforeRetry,
                LateArrival::DuringRetry,
                LateArrival::AfterAnswer,
            ] {
                eprintln!("source={id} writing={writing} late={arrival:?}");
                enabled = exercise(
                    &repo,
                    &actor,
                    &context,
                    enabled,
                    (id, label),
                    writing,
                    arrival,
                )
                .await;
                count += 1;
            }
        }
    }
    assert_eq!(count, 30);
}

async fn exercise(
    repo: &storage::repo::Repository,
    actor: &qa::Actor,
    context: &fleetworks_contracts::context::RegisteredContext,
    enabled: qa::Setting,
    (id, label): (&str, &str),
    writing: bool,
    arrival: LateArrival,
) -> qa::Setting {
    ready_qa_replica(repo, enabled.generation).await;
    let anchor = ChatSourceReference::new(ChatSourceKind::Readiness, id.into()).unwrap();
    let scope = qa::threads::open(repo, actor, &anchor).await.unwrap().scope;
    let submit = async |key: &str, fact: &str| {
        let request = QaTurnRequest::new(
            key.into(),
            MutationContext::new(context),
            format!("Is {label} ready?"),
            Some(anchor.clone()),
        )
        .unwrap()
        .with_thread(scope.clone())
        .unwrap();
        let turn = qa::accepted_turn_id(actor, &request, enabled.history_generation).unwrap();
        let mut worker = QaWorkerRequest::new(
            turn.clone(),
            turn,
            request.question.clone(),
            vec![QaPassage::new("check".into(), fact.into())],
        );
        worker.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Operational,
            history: vec![],
        });
        let at = Utc::now();
        let source = qa::Source {
            opaque_id: "check".into(),
            reference: anchor.clone(),
            label: label.into(),
            observed_at: at.to_rfc3339(),
            provenance: None,
            measurement: None,
            whole_passage: false,
        };
        let finding = source.finding(fact.into(), 0, fact.chars().count() as u32);
        let queued = qa::admit(
            repo,
            actor,
            &request,
            qa::FrozenEvidence {
                request: worker,
                sources: vec![source],
                sampled_at_ms: at.timestamp_millis(),
            },
            qa::AdmissionMetadata {
                subject: Some(anchor.clone()),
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
        .unwrap();
        assert_eq!(queued.state, QaTurnState::Queued);
        (
            request,
            queued.turn_id,
            start_qa_delivery(repo).await,
            finding,
        )
    };
    let old = format!("{label} is unavailable.");
    let fresh = format!("{label} is ready.");
    let (first, first_id, stale, prior) = submit("first", &old).await;
    if writing {
        assert!(qa::publish_draft(repo, &stale, old.clone()).await.unwrap());
        assert_eq!(
            qa::replay(repo, actor, &first)
                .await
                .unwrap()
                .unwrap()
                .provisional_reply
                .as_ref(),
            Some(&old)
        );
    }
    let canceled = qa::cancel(repo, actor, &first_id).await.unwrap();
    assert_eq!(canceled.state, QaTurnState::Canceled);
    assert!(canceled.reply.is_none() && canceled.provisional_reply.is_none());
    let model = |reply: &str| qa::ModelResult {
        context: Some(QaContextUsage::new(
            QaModelTarget::Gpt2Small.input_tokens(),
            80,
            1,
        )),
        reply: Some(reply.into()),
        model_target: Some(QaModelTarget::Gpt2Small),
        next_routes: None,
    };
    let late = async || {
        assert!(!qa::publish_draft(repo, &stale, old.clone()).await.unwrap());
        assert!(!qa::publish_findings_and_complete(
            repo,
            &stale,
            QaTurnState::Answered,
            std::slice::from_ref(&prior),
            model(&old)
        )
        .await
        .unwrap());
    };
    let other = ChatSourceReference::new(ChatSourceKind::Readiness, "registration".into()).unwrap();
    let empty = qa::threads::open(repo, actor, &other).await.unwrap().scope;
    if matches!(arrival, LateArrival::BeforeRetry) {
        late().await;
    }
    let (retry, retry_id, lease, finding) = submit("retry", &fresh).await;
    if matches!(arrival, LateArrival::DuringRetry) {
        late().await;
    }
    for expected in [true, false] {
        assert_eq!(
            qa::publish_findings_and_complete(
                repo,
                &lease,
                QaTurnState::Answered,
                std::slice::from_ref(&finding),
                model(&fresh)
            )
            .await
            .unwrap(),
            expected
        );
    }
    if matches!(arrival, LateArrival::AfterAnswer) {
        late().await;
    }
    assert_eq!(
        qa::replay(repo, actor, &first).await.unwrap().unwrap(),
        canceled
    );
    let answer = qa::replay(repo, actor, &retry).await.unwrap().unwrap();
    assert_eq!(answer.turn_id, retry_id);
    assert_eq!(answer.reply.as_ref(), Some(&fresh));
    assert_eq!(answer.findings, [finding]);
    assert_eq!(answer.thread.as_ref(), Some(&scope));
    let (revoked, _, active, last) = submit("revoked", &old).await;
    if writing {
        assert!(qa::publish_draft(repo, &active, old.clone()).await.unwrap());
    }
    let reopened = qa::threads::open(repo, actor, &anchor).await.unwrap();
    let history = qa::threads::history(repo, actor, &reopened.scope)
        .await
        .unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|row| row.turn.state == QaTurnState::Answered)
            .count(),
        1
    );
    assert!(history.iter().any(|row| row.turn == answer));
    assert!(qa::threads::history(repo, actor, &empty)
        .await
        .unwrap()
        .is_empty());
    // A change of the history revision must invalidate the former context.
    let off = qa::set(repo, actor, enabled.revision, false).await.unwrap();
    assert!(matches!(
        qa::threads::history(repo, actor, &scope).await,
        Err(TxError::Abort(reason)) if reason == "inbox_qa:off"
    ));
    assert!(!qa::publish_draft(repo, &active, old.clone()).await.unwrap());
    let reset = qa::set(repo, actor, off.revision, true).await.unwrap();
    assert_ne!(reset.history_generation, enabled.history_generation);
    assert!(!qa::publish_findings_and_complete(
        repo,
        &active,
        QaTurnState::Answered,
        &[last],
        model(&old)
    )
    .await
    .unwrap());
    assert!(qa::replay(repo, actor, &revoked).await.unwrap().is_none());
    assert!(qa::threads::list(repo, actor).await.unwrap().is_empty());
    qa::threads::open(repo, actor, &anchor).await.unwrap();
    assert!(qa::threads::history(repo, actor, &scope)
        .await
        .unwrap()
        .is_empty());
    assert!(qa::replay(repo, actor, &retry).await.unwrap().is_none());
    qa::forget_replica(repo, workstation::QA_PLACEMENT, workstation::QA_WORKER)
        .await
        .unwrap();
    reset
}
