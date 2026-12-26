use fleetworks_contracts::evidence::EvidenceCutoff;
use fleetworks_contracts::evidence::VerificationState;
use fleetworks_contracts::watch::intelligence::BehaviorState;
use fleetworks_contracts::watch::intelligence::CorrelationClass;
use fleetworks_contracts::watch::intelligence::CorrelationReason;
use fleetworks_contracts::watch::intelligence::Coverage;
use fleetworks_contracts::watch::intelligence::Domain;
use fleetworks_contracts::watch::intelligence::IntelligenceFrame;
use fleetworks_contracts::watch::sources::SourceKind;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;

use super::verify_shared_job;
use super::Detector;
use super::JobEvidence;
use super::LinkVerification;
use super::LinkWindow;
use super::Tick;

const INTERVAL: u64 = 5_000;

#[derive(Default)]
struct Fixture {
    detector: Detector,
    at: u64,
    last_id: u64,
}

impl Fixture {
    fn tick(
        &mut self,
        file_coverage: Coverage,
        network_coverage: Coverage,
        mut observations: Vec<Observation>,
    ) -> IntelligenceFrame {
        self.at += INTERVAL;
        for row in &mut observations {
            self.last_id += 1;
            row.id = self.last_id;
            if row.at_ms == 0 {
                row.at_ms = self.at;
            }
        }
        self.detector
            .assess(Tick {
                epoch: 7,
                cutoff_id: self.last_id,
                at_ms: self.at,
                file_coverage,
                network_coverage,
                observations: &observations,
            })
            .unwrap()
    }
}

fn interface(name: &str, sent: u64) -> Observation {
    Observation {
        kind: Kind::Interface,
        source: Some(SourceKind::Interfaces),
        subject: name.to_owned(),
        sent,
        duration_ms: INTERVAL,
        ..Observation::default()
    }
}

fn revision() -> Observation {
    Observation {
        kind: Kind::File,
        source: Some(SourceKind::FileMetadata),
        host: Some("relay.invalid".to_owned()),
        ..Observation::default()
    }
}

#[test]
fn partial_and_missing_file_ticks_are_not_zero_measurements() {
    let mut fixture = Fixture::default();
    for coverage in [
        Coverage::Disabled,
        Coverage::Denied,
        Coverage::Unsupported,
        Coverage::Partial,
    ] {
        let frame = fixture.tick(coverage, Coverage::NotSampled, vec![]);
        assert!(frame.behavior.is_empty());
        assert_eq!(frame.file_coverage, coverage);
        assert_eq!(frame.correlation.class, CorrelationClass::Uncertain);
    }
    let first = fixture.tick(Coverage::Present, Coverage::NotSampled, vec![]);
    assert_eq!(first.file_coverage, Coverage::NotSampled);
    let measured = fixture.tick(Coverage::Present, Coverage::NotSampled, vec![]);
    assert_eq!(measured.file_coverage, Coverage::MeasuredZero);
    assert_eq!(measured.behavior[0].measurements[0].rate, 0);
    assert_eq!(measured.behavior[0].baseline.prior_intervals, 0);
    fixture.tick(Coverage::Partial, Coverage::NotSampled, vec![revision()]);
    let after_partial = fixture.tick(Coverage::Present, Coverage::NotSampled, vec![]);
    assert!(after_partial.behavior.is_empty());
}

#[test]
fn causal_comparison_freezes_deviations_and_never_links_by_timing_or_host() {
    let mut fixture = Fixture::default();
    for _ in 0..9 {
        fixture.tick(
            Coverage::Present,
            Coverage::Present,
            vec![interface("eth0", 1_000)],
        );
    }
    for repetition in 0..3 {
        let mut rows = vec![revision(); 12];
        rows.push(interface("eth0", 125_000));
        rows.push(Observation {
            kind: Kind::Request,
            source: Some(SourceKind::RegisteredRequests),
            host: Some("relay.invalid".to_owned()),
            job_id: Some("job".to_owned()),
            ..Observation::default()
        });
        let frame = fixture.tick(Coverage::Present, Coverage::Present, rows);
        assert_eq!(frame.correlation.class, CorrelationClass::Uncertain);
        assert_eq!(
            frame.correlation.metadata.verification,
            VerificationState::Unresolved
        );
        assert_eq!(
            frame.correlation.reason,
            if repetition < 2 {
                CorrelationReason::NoSharedAttribution
            } else {
                CorrelationReason::InsufficientBaseline
            },
        );
        assert_eq!(frame.behavior.len(), 2);
        for receipt in &frame.behavior {
            assert_eq!(
                receipt.baseline.prior_intervals,
                if receipt.domain == Domain::Files {
                    8
                } else {
                    9
                }
            );
            assert_eq!(
                receipt.state,
                if repetition < 2 {
                    BehaviorState::Elevated
                } else {
                    BehaviorState::DriftReview
                }
            );
            let current_ids = &receipt.observation_ids;
            assert!(receipt
                .baseline
                .observation_ids
                .iter()
                .all(|id| *id < *current_ids.last().unwrap()));
        }
    }
    let stable = fixture.tick(
        Coverage::Present,
        Coverage::Present,
        vec![interface("eth0", 1_000)],
    );
    assert_eq!(stable.correlation.class, CorrelationClass::Routine);
}

#[test]
fn available_interface_stays_independently_measurable_when_other_sources_gap() {
    let mut fixture = Fixture::default();
    for _ in 0..8 {
        fixture.tick(
            Coverage::Disabled,
            Coverage::Present,
            vec![interface("a", 500), interface("b", 1_000)],
        );
    }
    let counter_reset = Observation {
        kind: Kind::Gap,
        source: Some(SourceKind::Interfaces),
        subject: "a".to_owned(),
        ..Observation::default()
    };
    let frame = fixture.tick(
        Coverage::Disabled,
        Coverage::Partial,
        vec![counter_reset, interface("b", 90_000)],
    );
    assert_eq!(frame.behavior.len(), 1);
    assert_eq!(frame.behavior[0].label, "b");
    assert_eq!(frame.behavior[0].state, BehaviorState::Elevated);
    assert_eq!(frame.network_coverage, Coverage::Partial);
    assert_eq!(frame.correlation.reason, CorrelationReason::MissingStreams);
    let resumed = fixture.tick(
        Coverage::Disabled,
        Coverage::Present,
        vec![interface("a", 150_000), interface("b", 1_000)],
    );
    assert_eq!(resumed.behavior[0].state, BehaviorState::Learning);
    assert_eq!(resumed.behavior[1].state, BehaviorState::WithinBand);
    assert_eq!(
        resumed.correlation.reason,
        CorrelationReason::MissingFileCoverage
    );
}

#[test]
fn invalid_and_delayed_measurements_cannot_retrain_or_synthesize_zero() {
    let mut fixture = Fixture::default();
    fixture.tick(
        Coverage::Present,
        Coverage::Present,
        vec![interface("eth0", 750)],
    );
    let future = Observation {
        at_ms: 100 * INTERVAL,
        ..revision()
    };
    let delay = Observation {
        at_ms: INTERVAL,
        ..interface("eth0", 100_000)
    };
    let frame = fixture.tick(Coverage::Present, Coverage::Present, vec![future, delay]);
    assert_eq!(frame.file_coverage, Coverage::Interrupted);
    assert_eq!(frame.network_coverage, Coverage::Interrupted);
    assert!(frame.behavior.is_empty());
    let replay = Tick {
        epoch: 7,
        cutoff_id: fixture.last_id,
        at_ms: fixture.at,
        file_coverage: Coverage::Present,
        network_coverage: Coverage::Present,
        observations: &[],
    };
    assert!(fixture.detector.assess(replay).is_none());
    let stale_epoch = Tick {
        epoch: 6,
        cutoff_id: fixture.last_id,
        at_ms: fixture.at + INTERVAL,
        file_coverage: Coverage::Present,
        network_coverage: Coverage::Present,
        observations: &[],
    };
    assert!(fixture.detector.assess(stale_epoch).is_none());
}

#[test]
fn link_verification_requires_retained_observed_attribution_and_both_cutoffs() {
    let file = Observation {
        id: 5,
        at_ms: 10_000,
        ..revision()
    };
    let request = Observation {
        id: 8,
        at_ms: 16_000,
        kind: Kind::Request,
        source: Some(SourceKind::RegisteredRequests),
        host: file.host.clone(),
        job_id: Some("job-9".to_owned()),
        ..Observation::default()
    };
    let window = |at_ms, id| LinkWindow {
        owner: "registered-device",
        epoch: 7,
        session_after_id: 1,
        cutoff: EvidenceCutoff::new(at_ms, id),
    };
    let file_proof = |job| JobEvidence {
        owner: "registered-device",
        epoch: 7,
        observed_job_id: job,
        observation: &file,
    };
    let request_proof = |epoch| JobEvidence {
        owner: "registered-device",
        epoch,
        observed_job_id: "job-9",
        observation: &request,
    };
    assert_eq!(
        verify_shared_job(window(16_000, 8), None, Some(request_proof(7))),
        LinkVerification::MissingEvidence
    );
    assert_eq!(
        verify_shared_job(
            window(16_000, 8),
            Some(file_proof("job-42")),
            Some(request_proof(7))
        ),
        LinkVerification::MissingSharedAttribution
    );
    for (time, id, epoch) in [(16_000, 8, 6), (16_000, 7, 7), (15_999, 8, 7)] {
        assert_eq!(
            verify_shared_job(
                window(time, id),
                Some(file_proof("job-9")),
                Some(request_proof(epoch))
            ),
            LinkVerification::OutOfScope
        );
    }
    assert_eq!(
        verify_shared_job(
            window(40_001, 8),
            Some(file_proof("job-9")),
            Some(request_proof(7))
        ),
        LinkVerification::OutsideTimeWindow
    );
    assert_eq!(
        verify_shared_job(
            window(16_000, 8),
            Some(file_proof("job-9")),
            Some(request_proof(7))
        ),
        LinkVerification::ObservedAssociation {
            file_id: 5,
            request_id: 8
        }
    );
}

#[test]
fn maximum_frame_fits_bounded_retained_observation_payload() {
    let mut fixture = Fixture::default();
    let mut frame = None;
    for _ in 0..10 {
        let mut observations = vec![revision(); 24];
        for index in 0..8 {
            observations.push(interface(&format!("{index}{}", "z".repeat(127)), 10_000));
        }
        frame = Some(fixture.tick(Coverage::Present, Coverage::Present, observations));
    }
    let frame = frame.unwrap();
    assert_eq!(frame.behavior.len(), 9);
    assert!(serde_json::to_vec(&frame).unwrap().len() < 12 * 1024);
}
