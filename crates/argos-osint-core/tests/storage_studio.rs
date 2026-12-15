//! Studio durable records exercise the registered core and an actual datastore.
#![cfg(feature = "surreal")]

mod support;

use argos_osint_core::storage::analysis;
use argos_osint_core::storage::bootstrap;
use argos_osint_core::storage::connect_registry;
use argos_osint_core::storage::connect_registry::RegistryAuthority;
use argos_osint_core::storage::jobs;
use argos_osint_core::storage::jobs::NewJob;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::studio;
use argos_osint_core::storage::studio::Owner;
use argos_osint_core::storage::tx::run_tx;
use argos_osint_core::storage::tx::RetryPolicy;
use argos_osint_core::storage::tx::TxError;
use argos_osint_core::storage::watch;
use chrono::Utc;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::studio::CaseChange;
use fleetworks_contracts::studio::FindingRef;
use fleetworks_contracts::studio::Source;
use fleetworks_contracts::studio::StudioRequest;
use fleetworks_contracts::watch::Observation;

use support::Server;

async fn register(repo: &Repository, suffix: &str) -> (Owner, RegisteredContext) {
    let authority =
        RegistryAuthority::new("studio-scope", "synthetic-native", "studio-access").unwrap();
    let request = RegistrationEnsureRequest::new(
        format!("ensure-{suffix}"),
        None,
        format!("synthetic-install-{suffix}"),
    );
    let registration = connect_registry::ensure(repo, &authority, &request)
        .await
        .unwrap()
        .receipt;
    let context = connect_registry::registration_context(
        repo,
        &authority,
        &registration.registration_id,
        registration.revision,
    )
    .await
    .unwrap();
    (Owner::new(&authority, &context).unwrap(), context)
}

async fn finding_run(repo: &Repository, owner: &str, job_id: &str, revision: &str) -> FindingRef {
    let scope = AnalysisScope::new(DatasetKey::Actors, revision.to_owned());
    let mut run = AnalysisRun::new(job_id.into(), scope, Lens::Resolve, RunMode::Full);
    let mut finding = Finding::new(
        "Fixture finding".into(),
        "Fixture detail".into(),
        "Fixture method".into(),
        Verification::Observed,
    );
    finding.id = Some("stable-finding".into());
    run.findings.push(finding);
    jobs::create_job(
        repo.db(),
        &NewJob {
            id: job_id,
            kind: "analysis",
            operation: analysis::POOL,
            parent: None,
            created_at: Utc::now(),
        },
        &[],
    )
    .await
    .unwrap();
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let run = &run;
        async move { analysis::insert_run_in(&tx, owner, run).await }
    })
    .await
    .unwrap();
    FindingRef::new(
        DatasetKey::Actors,
        revision.into(),
        job_id.into(),
        "stable-finding".into(),
    )
}

#[tokio::test]
async fn case_order_review_retry_and_workstation_isolation_survive_reopen() {
    let Some(mut server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "studio_contract").await;
    bootstrap::ensure_network_identity(repo.db()).await.unwrap();
    connect_registry::initialize_control(repo.db())
        .await
        .unwrap();
    let (owner, registration) = register(&repo, "first").await;
    let (other, other_registration) = register(&repo, "second").await;
    assert_ne!(
        registration.workstation_id,
        other_registration.workstation_id
    );

    let dataset = analysis::dataset(&repo, &registration.workstation_id, &DatasetKey::Actors)
        .await
        .unwrap()
        .unwrap();
    let finding = finding_run(
        &repo,
        &registration.workstation_id,
        "analysis-first",
        &dataset.revision,
    )
    .await;
    let next_finding = finding_run(
        &repo,
        &registration.workstation_id,
        "analysis-next",
        &dataset.revision,
    )
    .await;
    let create = StudioRequest::Create {
        request_id: "create-case".into(),
        title: "Investigate grouped findings".into(),
        source: Source::Finding(finding.clone()),
    };
    let case = studio::write_case(&repo, &owner, &create, true)
        .await
        .unwrap();
    let id = case.metadata.id;
    let original_member_id = case.members[0].id.clone();
    assert!(
        matches!(studio::get(&repo, &other, &id).await, Err(TxError::Abort(code)) if code == studio::MISSING)
    );

    watch::append(
        &repo,
        &registration.workstation_id,
        &[Observation {
            id: 1,
            ..Observation::default()
        }],
    )
    .await
    .unwrap();
    let add = StudioRequest::Update {
        request_id: "add-observation".into(),
        case_id: id.clone(),
        expected_revision: 1,
        change: CaseChange::Add {
            source: Source::Observation { observation_id: 1 },
        },
    };
    let case = studio::write_case(&repo, &owner, &add, true).await.unwrap();
    assert_eq!(case.metadata.revision, 2);
    let move_observation = StudioRequest::Update {
        request_id: "move-observation".into(),
        case_id: id.clone(),
        expected_revision: 2,
        change: CaseChange::Move {
            member_id: case.members[1].id.clone(),
            position: 0,
        },
    };
    let case = studio::write_case(&repo, &owner, &move_observation, true)
        .await
        .unwrap();
    assert_eq!(case.members[1].id, original_member_id);
    assert_eq!(case.metadata.revision, 3);

    let conflict = StudioRequest::Update {
        request_id: "archive-stale".into(),
        case_id: id.clone(),
        expected_revision: 1,
        change: CaseChange::Archive,
    };
    assert!(
        matches!(studio::write_case(&repo, &owner, &conflict, true).await, Err(TxError::Abort(code)) if code == studio::CONFLICT)
    );
    let changed_create = StudioRequest::Create {
        request_id: "create-case".into(),
        title: "Another title".into(),
        source: Source::Finding(finding.clone()),
    };
    assert!(
        matches!(studio::write_case(&repo, &owner, &changed_create, true).await, Err(TxError::Abort(code)) if code == studio::CONFLICT)
    );

    let review = StudioRequest::SetReview {
        request_id: "review-studio".into(),
        finding: finding.clone(),
        expected_revision: 0,
        reviewed: true,
    };
    let disposition = studio::write_review(&repo, &owner, &review).await.unwrap();
    assert_eq!(disposition.revision, 1);
    assert!(disposition.reviewed);
    assert_eq!(
        disposition.reviewer.as_deref(),
        Some(registration.workstation_id.as_str())
    );
    assert!(
        !studio::review(&repo, &owner, &next_finding)
            .await
            .unwrap()
            .reviewed
    );
    assert!(
        !studio::review(&repo, &other, &finding)
            .await
            .unwrap()
            .reviewed
    );
    let second_review = StudioRequest::SetReview {
        request_id: "review-next-studio".into(),
        finding: next_finding.clone(),
        expected_revision: 0,
        reviewed: true,
    };
    studio::write_review(&repo, &owner, &second_review)
        .await
        .unwrap();

    drop(repo);
    server.restart();
    let repo = server.repo("argos", "studio_contract").await;
    let page = studio::list(&repo, &owner, None, 1).await.unwrap();
    assert_eq!(page.cases[0].id, id);
    assert!(page.next_cursor.is_none());
    let replay = studio::write_case(&repo, &owner, &create, false)
        .await
        .unwrap();
    assert_eq!(replay.metadata.revision, 3);
    assert_eq!(
        replay.members[0].source,
        Source::Observation { observation_id: 1 }
    );
    assert_eq!(
        studio::write_review(&repo, &owner, &review).await.unwrap(),
        disposition
    );
    assert_eq!(
        studio::review(&repo, &owner, &finding).await.unwrap(),
        disposition
    );
    let first_page = studio::list_reviews(&repo, &owner, None, 1).await.unwrap();
    let next_page = studio::list_reviews(&repo, &owner, first_page.next_cursor.as_deref(), 1)
        .await
        .unwrap();
    assert!(first_page.next_cursor.is_some());
    assert!(next_page.next_cursor.is_none());
    assert_eq!(first_page.reviews.len(), 1);
    assert_eq!(next_page.reviews.len(), 1);
    assert_ne!(first_page.reviews[0].finding, next_page.reviews[0].finding);
    assert!(studio::list_reviews(&repo, &other, None, 1)
        .await
        .unwrap()
        .reviews
        .is_empty());

    let mark_unreviewed = StudioRequest::SetReview {
        request_id: "undo-next-review".into(),
        finding: next_finding,
        expected_revision: 1,
        reviewed: false,
    };
    studio::write_review(&repo, &owner, &mark_unreviewed)
        .await
        .unwrap();
    let remaining = studio::list_reviews(&repo, &owner, None, 2).await.unwrap();
    assert_eq!(remaining.reviews, [disposition]);
    assert!(remaining.next_cursor.is_none());
    let progress = studio::list_dispositions(&repo, &owner, None, 2, true)
        .await
        .unwrap();
    assert_eq!(progress.reviews.len(), 2);
    assert_eq!(
        progress
            .reviews
            .iter()
            .filter(|review| !review.reviewed)
            .count(),
        1
    );
}

#[tokio::test]
async fn restore_retains_the_original_observation_after_restart() {
    let Some(mut server) = Server::start() else {
        return;
    };
    let repo = server.repo("argos", "studio_restore").await;
    bootstrap::ensure_network_identity(repo.db()).await.unwrap();
    connect_registry::initialize_control(repo.db())
        .await
        .unwrap();
    let (owner, registration) = register(&repo, "restore").await;
    watch::append(
        &repo,
        &registration.workstation_id,
        &[Observation {
            id: 1,
            ..Observation::default()
        }],
    )
    .await
    .unwrap();
    let source = Source::Observation { observation_id: 1 };
    let create = StudioRequest::Create {
        request_id: "observe".into(),
        title: "Review warning".into(),
        source: source.clone(),
    };
    assert!(matches!(
        studio::write_case(&repo, &owner, &create, false).await,
        Err(TxError::Abort(code)) if code == studio::SOURCE_UNAVAILABLE
    ));
    let case = studio::write_case(&repo, &owner, &create, true)
        .await
        .unwrap();
    let update = |id: &str, expected_revision, change| StudioRequest::Update {
        request_id: id.into(),
        case_id: case.metadata.id.clone(),
        expected_revision,
        change,
    };
    let archive = update("archive", 1, CaseChange::Archive);
    let archived = studio::write_case(&repo, &owner, &archive, true)
        .await
        .unwrap();
    assert!(archived.metadata.archived);
    drop(repo);
    server.restart();
    let repo = server.repo("argos", "studio_restore").await;
    let rename = update(
        "edit",
        2,
        CaseChange::Rename {
            title: "Read only".into(),
        },
    );
    assert!(matches!(
        studio::write_case(&repo, &owner, &rename, true).await,
        Err(TxError::Abort(code)) if code == studio::CONFLICT
    ));
    let restore = update("restore", 2, CaseChange::Restore);
    for _ in 0..2 {
        let restored = studio::write_case(&repo, &owner, &restore, true)
            .await
            .unwrap();
        assert!(!restored.metadata.archived);
        assert_eq!(restored.metadata.revision, 3);
        assert_eq!(restored.members[0].id, case.members[0].id);
        assert_eq!(restored.members[0].source, source);
    }
}
