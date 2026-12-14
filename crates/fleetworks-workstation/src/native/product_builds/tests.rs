use std::os::unix::fs;

use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::RunMode;

use super::*;

fn pending(action: ProductBuildAction, id: &str) -> SavedProductBuild {
    let mut scope = AnalysisScope::new(DatasetKey::Actors, "current-revision".to_owned());
    scope.fields.push("name".to_owned());
    SavedProductBuild::new(
        action,
        ProductBuildConfig::new(
            scope,
            Lens::Spectrum,
            RunMode::Continue,
            "profile-job".to_owned(),
        ),
        "c".repeat(64),
        id.to_owned(),
        "original-registration".to_owned(),
    )
}

#[test]
fn product_attempt_survives_reopen_and_is_authority_scoped() {
    let directory = tempfile::tempdir().expect("fixture home");
    let home = directory.path().canonicalize().expect("real fixture home");
    let container = NativeContainer::open_settings(&home).expect("installation");
    let authority = "a".repeat(64);
    let first = pending(ProductBuildAction::Recommended, "original-request");
    assert!(container.product_builds(&authority).unwrap().is_empty());
    assert!(!container.root().join(filename(&authority)).exists());
    container
        .save_product_build(&authority, &first, None)
        .unwrap();
    container
        .save_product_build(&authority, &first, None)
        .unwrap();
    drop(container);

    let reopened = NativeContainer::open_settings(&home).expect("reopen installation");
    assert_eq!(
        reopened.product_builds(&authority).unwrap().as_slice(),
        std::slice::from_ref(&first)
    );
    assert!(reopened.product_builds(&"b".repeat(64)).unwrap().is_empty());

    let mut rejected = first;
    rejected.state = SavedProductBuildState::Finished { job_id: None };
    rejected.failure_reason = Some("The profile changed.".to_owned());
    reopened
        .save_product_build(&authority, &rejected, None)
        .unwrap();
    assert_eq!(reopened.product_builds(&authority).unwrap(), [rejected]);
}

#[test]
fn only_the_exact_finished_attempt_can_be_replaced() {
    let directory = tempfile::tempdir().expect("fixture home");
    let home = directory.path().canonicalize().expect("real fixture home");
    let first_window = NativeContainer::open_settings(&home).expect("installation");
    let second_window = NativeContainer::open_settings(&home).expect("same installation");
    let authority = "a".repeat(64);
    let first = pending(ProductBuildAction::Recommended, "first-request");
    let second = pending(ProductBuildAction::Recommended, "second-request");
    let other = pending(ProductBuildAction::Lens(Lens::Spectrum), "other-request");
    first_window
        .save_product_build(&authority, &first, None)
        .unwrap();
    assert!(second_window
        .save_product_build(&authority, &second, Some(&first.request_id))
        .is_err());
    second_window
        .save_product_build(&authority, &other, None)
        .unwrap();

    let mut changed = first.clone();
    changed.config.scope.fields.push("site".to_owned());
    assert!(second_window
        .save_product_build(&authority, &changed, None)
        .is_err());

    let mut accepted = first.clone();
    accepted.state = SavedProductBuildState::Accepted {
        job_id: "exact-job".to_owned(),
    };
    first_window
        .save_product_build(&authority, &accepted, None)
        .unwrap();
    assert!(second_window
        .save_product_build(&authority, &first, None)
        .is_err());
    let mut finished = accepted.clone();
    finished.state = SavedProductBuildState::Finished {
        job_id: Some("wrong-job".to_owned()),
    };
    assert!(first_window
        .save_product_build(&authority, &finished, None)
        .is_err());
    finished.state = SavedProductBuildState::Finished {
        job_id: Some("exact-job".to_owned()),
    };
    first_window
        .save_product_build(&authority, &finished, None)
        .unwrap();

    assert!(second_window
        .save_product_build(&authority, &second, None)
        .is_err());
    second_window
        .save_product_build(&authority, &second, Some(&first.request_id))
        .unwrap();
    assert!(first_window
        .save_product_build(&authority, &finished, None)
        .is_err());
    assert_eq!(
        first_window.product_builds(&authority).unwrap(),
        [other, second]
    );
}

#[test]
fn product_journal_refuses_metadata_symlinks() {
    let directory = tempfile::tempdir().expect("fixture home");
    let home = directory.path().canonicalize().expect("real fixture home");
    let container = NativeContainer::open_settings(&home).expect("installation");
    let authority = "a".repeat(64);
    let target = home.join("separate-file");
    std::fs::write(&target, b"separate").unwrap();
    fs::symlink(&target, container.root().join(filename(&authority))).unwrap();

    let attempt = pending(ProductBuildAction::Recommended, "request");
    assert!(container.product_builds(&authority).is_err());
    assert!(container
        .save_product_build(&authority, &attempt, None)
        .is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"separate");
}
