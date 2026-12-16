use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::PublishedProduct;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use rune::Env;
use rune::Key;
use rune::KeyEvent;
use rune::Mods;
use rune::Runtime;

use super::exploration::Exploration;
use super::exploration::Phase;
use crate::app::Load;
use crate::app::State;
use crate::workspace_navigation::WorkspaceRoute;

const PULSE: &str = "guided-fixture-pulse";
const SPECTRUM: &str = "guided-fixture-spectrum";
const SENTINEL: &str = "guided-fixture-sentinel";
const PULSE_TITLE: &str = "Saved weekly movement";
const SPECTRUM_TITLE: &str = "Saved distribution";
const SENTINEL_TITLE: &str = "Saved outlier review";
const CURRENT_FINDING: &str = "Saved source quality";
const HISTORY: &str = "analysis-guided-previous-results";
const CURRENT: &str = "analysis-guided-current-lens";
const NEXT: &str = "analysis-guided-next-lens";
const PROGRESS: &str = "analysis-guided-lens-progress";

fn report(snapshot: &mut AnalysisExploration, job: &str, lens: Lens, title: &str) {
    snapshot.run.job_id = job.to_owned();
    snapshot.run.lens = lens;
    let mut finding = Finding::new(
        title.to_owned(),
        "Verified result from the pinned fixture.".to_owned(),
        "Synthetic guided analysis".to_owned(),
        Verification::Observed,
    )
    .with_stage(Stage::Analyze);
    finding.id = Some(format!("{job}-finding"));
    finding.lens = Some(lens);
    snapshot.run.findings = vec![finding];
    snapshot.publication = Some(PublishedProduct::new(lens, job.to_owned()));
}

fn fixture() -> (State, Box<AnalysisExploration>, Box<AnalysisExploration>) {
    let mut state = crate::tests::registered_fixture();
    assert!(state.seed_analysis_fixture("exploration-publish"));
    let session = state.analysis.exploration.as_mut().unwrap();
    let mut pulse = session.snapshot.take().unwrap();
    report(&mut pulse, PULSE, Lens::Pulse, PULSE_TITLE);
    pulse.context.eligible_lenses = vec![Lens::Pulse, Lens::Spectrum, Lens::Sentinel];
    assert!(pulse.can_advance());

    let mut spectrum = pulse.clone();
    report(&mut spectrum, SPECTRUM, Lens::Spectrum, SPECTRUM_TITLE);
    spectrum.context.previous_job_id = Some(PULSE.to_owned());
    spectrum.context.eligible_lenses = vec![Lens::Spectrum, Lens::Sentinel];
    (state, pulse, spectrum)
}

fn runtime(state: State, size: (f32, f32)) -> Runtime<State> {
    let mut runtime = Runtime::new(state, crate::app::view, size, Env::new(true, 1.0));
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);
    runtime.frame(0.1);
    runtime
}

fn press(runtime: &mut Runtime<State>, key: &str) {
    runtime.update(|_, tx| {
        tx.scroll_into_view(key);
        tx.focus(key, true);
    });
    runtime.frame(0.5);
    assert!(
        runtime.elements().iter().any(|element| {
            !element.exiting
                && element.key.as_deref() == Some(key)
                && element.focused
                && element.visible[2] > 0.0
                && element.visible[3] > 0.0
        }),
        "expected a visible keyboard target at {key}"
    );
    runtime.key(KeyEvent {
        key: Key::Text(" ".to_owned()),
        mods: Mods::default(),
    });
    runtime.frame(0.5);
}

fn assert_result(runtime: &Runtime<State>, live: &str, displayed: &str, title: &str) {
    let session = runtime.state.analysis.exploration.as_ref().unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().run.job_id, live);
    let result = session.displayed_snapshot().unwrap();
    assert_eq!(result.run.job_id, displayed);
    assert!(result
        .run
        .findings
        .iter()
        .any(|finding| finding.title == title));
    assert_eq!(runtime.state.workspace_route(), WorkspaceRoute::Studio);
    assert!(runtime
        .elements()
        .iter()
        .any(|element| !element.exiting && element.text.as_deref() == Some(title)));
}

#[test]
fn completed_lenses_reopen_in_studio_without_submitting_another_run() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let (mut state, pulse, spectrum) = fixture();
        let mut sentinel = spectrum.clone();
        report(&mut sentinel, SENTINEL, Lens::Sentinel, SENTINEL_TITLE);
        sentinel.context.previous_job_id = Some(SPECTRUM.to_owned());
        sentinel.context.eligible_lenses = vec![Lens::Sentinel];
        let mut next_finding = sentinel.run.findings[0].clone();
        next_finding.id = Some("guided-fixture-sentinel-quality".to_owned());
        next_finding.title = CURRENT_FINDING.to_owned();
        sentinel.run.findings.push(next_finding);

        assert!(state.fixture_accept_guided_snapshot(pulse));
        assert!(state.fixture_accept_guided_snapshot(spectrum));
        assert!(state.fixture_accept_guided_snapshot(sentinel));
        let mut runtime = runtime(state, size);
        assert!(runtime.find(PROGRESS).is_some());
        runtime.update(|state, tx| state.select_studio_finding(Phase::Publish, 1, tx));
        runtime.frame(0.5);
        assert_result(&runtime, SENTINEL, SENTINEL, CURRENT_FINDING);
        let before = runtime.state.analysis.last_request.clone();

        for (job, title) in [(SPECTRUM, SPECTRUM_TITLE), (PULSE, PULSE_TITLE)] {
            let previous = format!("analysis-guided-history-{job}");
            assert!(runtime.find(&previous).is_none());
            press(&mut runtime, HISTORY);
            press(&mut runtime, &previous);
            assert_result(&runtime, SENTINEL, job, title);
            let session = runtime.state.analysis.exploration.as_ref().unwrap();
            assert!(session.viewing_guided_history());
            assert!(runtime.find(&previous).is_none());
            for key in [
                NEXT,
                "analysis-exploration-start",
                "analysis-exploration-cancel",
            ] {
                assert!(
                    runtime.find(key).is_none(),
                    "historical results must hide {key}"
                );
            }
            assert_eq!(runtime.state.analysis.last_request, before);

            press(&mut runtime, CURRENT);
            assert_result(&runtime, SENTINEL, SENTINEL, CURRENT_FINDING);
            let session = runtime.state.analysis.exploration.as_ref().unwrap();
            assert!(!session.viewing_guided_history());
            assert!(runtime
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(HISTORY) && element.focused }));
            assert_eq!(runtime.state.analysis.last_request, before);
        }
    }
}

#[test]
fn cold_history_accepts_only_the_exact_published_predecessor_on_the_current_revision() {
    let (mut state, pulse, spectrum) = fixture();
    assert!(state.fixture_accept_guided_snapshot(spectrum));
    assert_eq!(
        state
            .analysis
            .exploration
            .as_ref()
            .unwrap()
            .guided_history()
            .count(),
        0
    );

    state.refresh_guided_history();
    let expected_read = Some(AnalysisRequest::ExplorationJob {
        job_id: PULSE.to_owned(),
    });
    assert_eq!(state.analysis.last_request, expected_read);

    let mut other_revision = pulse.clone();
    other_revision.run.scope.revision.push_str("-old");
    assert!(!state.fixture_supply_guided_predecessor(other_revision));
    let mut other_source = pulse.clone();
    other_source.run.scope.dataset = DatasetKey::Actors;
    assert!(!state.fixture_supply_guided_predecessor(other_source));
    let mut other_profile = pulse.clone();
    other_profile.context.profile_job_id.push_str("-stale");
    assert!(!state.fixture_supply_guided_predecessor(other_profile));
    let mut other_job = pulse.clone();
    report(&mut other_job, "unrelated-pulse", Lens::Pulse, "Unrelated");
    assert!(!state.fixture_supply_guided_predecessor(other_job));
    let mut unpublished = pulse.clone();
    unpublished.publication = None;
    assert!(!state.fixture_supply_guided_predecessor(unpublished));
    assert!(state.fixture_supply_guided_predecessor(pulse.clone()));

    let mut runtime = runtime(state, (640.0, 480.0));
    assert!(runtime.find(NEXT).is_some());
    runtime.update(|state, tx| state.open_guided_history_job(PULSE, tx));
    runtime.frame(0.5);
    assert_result(&runtime, SPECTRUM, PULSE, PULSE_TITLE);
    assert!(runtime.find(NEXT).is_none());
    assert_eq!(runtime.state.analysis.last_request, expected_read);

    runtime.update(|state, tx| {
        let Load::Ready(mut dataset) = state.analysis.profile.clone() else {
            panic!("expected the fixture's dataset metadata");
        };
        let Load::Ready(mut workspace) = state.analysis.workspace.clone() else {
            panic!("expected the fixture's completed profile");
        };
        workspace.job_id.push_str("-updated");
        dataset.revision.push_str("-updated");
        state.analysis.use_profile(dataset);
        state.analysis.workspace = Load::Ready(workspace);
        state.open_analysis_exploration(tx);
        state.open_guided_history_job(PULSE, tx);
    });
    runtime.frame(0.5);
    let session: &Exploration = runtime.state.analysis.exploration.as_ref().unwrap();
    assert!(session.scope.revision.ends_with("-updated"));
    assert!(session.displayed_snapshot().is_none());
    assert_eq!(session.guided_history().count(), 0);
    assert!(runtime
        .find(&format!("analysis-guided-history-{PULSE}"))
        .is_none());
    assert!(matches!(
        runtime.state.analysis.last_request.as_ref(),
        Some(AnalysisRequest::LatestExploration { scope }) if scope == &session.scope
    ));
    assert!(!runtime.state.fixture_supply_guided_predecessor(pulse));
}
