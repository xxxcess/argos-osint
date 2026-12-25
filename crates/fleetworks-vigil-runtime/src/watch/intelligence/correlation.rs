//! Evidence resolution runs independently of either statistical detector.

use fleetworks_contracts::evidence::EvidenceCoverage;
use fleetworks_contracts::evidence::EvidenceCutoff;
use fleetworks_contracts::evidence::EvidenceMetadata;
use fleetworks_contracts::evidence::EvidenceProducer;
use fleetworks_contracts::evidence::VerificationState;
use fleetworks_contracts::watch::intelligence::BehaviorReceipt;
use fleetworks_contracts::watch::intelligence::BehaviorState;
use fleetworks_contracts::watch::intelligence::CorrelationClass;
use fleetworks_contracts::watch::intelligence::CorrelationReason;
use fleetworks_contracts::watch::intelligence::CorrelationReceipt;
use fleetworks_contracts::watch::intelligence::Coverage;
use fleetworks_contracts::watch::intelligence::Domain;
use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::sources::SourceKind;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;

use super::MAX_EVIDENCE;

const LINK_WINDOW_MS: u64 = 30_000;

/// The scope and cutoff bound to the originating assessment or manual recheck.
pub struct LinkWindow<'a> {
    pub owner: &'a str,
    pub epoch: u64,
    pub session_after_id: u64,
    pub cutoff: EvidenceCutoff,
}

/// Independently observed job attribution for one retained event. Construct
/// only at the trusted owner-scoped source boundary, never from host text,
/// a process display name or a candidate model output.
pub struct JobEvidence<'a> {
    pub owner: &'a str,
    pub epoch: u64,
    pub observed_job_id: &'a str,
    pub observation: &'a Observation,
}

/// Verifier outcome for a candidate association. Association establishes
/// observed shared context and timing only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkVerification {
    MissingEvidence,
    OutOfScope,
    MissingSharedAttribution,
    OutsideTimeWindow,
    ObservedAssociation { file_id: u64, request_id: u64 },
}

/// Check a candidate association against two independently obtained, retained
/// observations. The native metadata sampler has no file-job attribution;
/// it cannot supply file proof to this verifier.
#[must_use]
pub fn verify_shared_job(
    window: LinkWindow<'_>,
    file: Option<JobEvidence<'_>>,
    request: Option<JobEvidence<'_>>,
) -> LinkVerification {
    let (Some(file), Some(request)) = (file, request) else {
        return LinkVerification::MissingEvidence;
    };
    let in_scope = |evidence: &JobEvidence<'_>| {
        !window.owner.is_empty()
            && evidence.owner == window.owner
            && evidence.epoch == window.epoch
            && evidence.observation.id > window.session_after_id
            && evidence.observation.id <= window.cutoff.arrival_id
            && evidence.observation.at_ms <= window.cutoff.event_time_ms
    };
    if !in_scope(&file) || !in_scope(&request) || file.observation.id == request.observation.id {
        return LinkVerification::OutOfScope;
    }
    if !matches!(file.observation.kind, Kind::File | Kind::Removed)
        || file.observation.source != Some(SourceKind::FileMetadata)
        || request.observation.kind != Kind::Request
        || request.observation.source != Some(SourceKind::RegisteredRequests)
        || file.observed_job_id.trim().is_empty()
        || file.observed_job_id != request.observed_job_id
        || nonempty(&request.observation.job_id) != Some(request.observed_job_id)
    {
        return LinkVerification::MissingSharedAttribution;
    }
    let earliest = file.observation.at_ms.min(request.observation.at_ms);
    if window.cutoff.event_time_ms - earliest > LINK_WINDOW_MS {
        return LinkVerification::OutsideTimeWindow;
    }
    LinkVerification::ObservedAssociation {
        file_id: file.observation.id,
        request_id: request.observation.id,
    }
}

pub(super) fn resolve(
    cutoff: EvidenceCutoff,
    files: Coverage,
    network: Coverage,
    behavior: &[BehaviorReceipt],
) -> CorrelationReceipt {
    let files = Summary::new(behavior, Domain::Files, files);
    let network = Summary::new(behavior, Domain::Network, network);
    let (class, reason) = classify(&files, &network);
    let verification = if class == CorrelationClass::Uncertain {
        VerificationState::Unresolved
    } else {
        VerificationState::Verified
    };
    let considered = (files.ids.len() + network.ids.len()) as u32;
    let omitted = files.omitted + network.omitted;
    let gaps = u32::from(!files.comparable) + u32::from(!network.comparable);
    let metadata = EvidenceMetadata::new(
        "vigil-correlation-guard-v1",
        EvidenceProducer::Deterministic,
        cutoff,
        EvidenceCoverage::new(considered, omitted, 0, gaps),
    )
    .with_verification(verification, reason.label());
    CorrelationReceipt {
        class,
        reason,
        file_observation_ids: files.ids,
        network_observation_ids: network.ids,
        metadata,
    }
}

struct Summary {
    comparable: bool,
    ready: bool,
    elevated: bool,
    ids: Vec<u64>,
    omitted: u32,
}

impl Summary {
    fn new(behavior: &[BehaviorReceipt], domain: Domain, coverage: Coverage) -> Self {
        let scoped = || behavior.iter().filter(|receipt| receipt.domain == domain);
        let comparable = coverage.is_measured() && scoped().next().is_some();
        let ready = comparable
            && scoped().all(|receipt| {
                matches!(
                    receipt.state,
                    BehaviorState::WithinBand | BehaviorState::Elevated
                )
            });
        let elevated = scoped().any(|receipt| receipt.state == BehaviorState::Elevated);
        let mut ids = Vec::new();
        let mut omitted = 0;
        for receipt in scoped() {
            if elevated && receipt.state != BehaviorState::Elevated {
                continue;
            }
            for id in &receipt.observation_ids {
                if ids.len() == MAX_EVIDENCE {
                    omitted += 1;
                } else {
                    ids.push(*id);
                }
            }
        }
        Self {
            comparable,
            ready,
            elevated,
            ids,
            omitted,
        }
    }
}

fn classify(files: &Summary, network: &Summary) -> (CorrelationClass, CorrelationReason) {
    use CorrelationClass::{FileOnly, NetworkOnly, Routine, Uncertain};
    use CorrelationReason::{InsufficientBaseline, MeasuredDomains, MissingFileCoverage};
    use CorrelationReason::{MissingNetworkCoverage, MissingStreams, NoSharedAttribution};

    match (files.comparable, network.comparable) {
        (false, false) => (Uncertain, MissingStreams),
        (false, true) => (Uncertain, MissingFileCoverage),
        (true, false) => (Uncertain, MissingNetworkCoverage),
        (true, true) if !files.ready || !network.ready => (Uncertain, InsufficientBaseline),
        (true, true) => match (files.elevated, network.elevated) {
            (false, false) => (Routine, MeasuredDomains),
            (true, false) => (FileOnly, MeasuredDomains),
            (false, true) => (NetworkOnly, MeasuredDomains),
            (true, true) => (Uncertain, NoSharedAttribution),
        },
    }
}
