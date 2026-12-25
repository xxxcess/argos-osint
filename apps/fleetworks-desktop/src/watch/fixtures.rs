//! Synthetic records for native Rune review. This path never starts collectors
//! or calls internet services.

use fleetworks_contracts::context::Permission;
use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::Decision;
use fleetworks_contracts::watch::Hour;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::watch::Snapshot;
use fleetworks_contracts::watch::WATCH_FEATURE;

use super::WatchState;
use crate::app::State;

const HOUR: u64 = 3_600_000;
const BASE: u64 = 498_000 * HOUR;
const INTERFACE: &str = "en0 · local network 7b1d";
const MODEL: &str = "Vigil · local tool policy";
const JOB_ID: &str = "fixture-catalog-sync";

fn sample() -> Snapshot {
    let mut observations = Vec::new();
    let mut hours = Vec::new();
    let now = BASE + 8 * HOUR;
    for (i, kb) in [36, 51, 44, 88, 61, 73, 520, 69].into_iter().enumerate() {
        let id = i as u64 + 1;
        let start_ms = BASE + id * HOUR;
        let samples = if id == 8 { 16 } else { 360 };
        hours.push(Hour {
            start_ms,
            subject: INTERFACE.into(),
            samples,
            sent: kb * 1000 * samples + if id == 8 { 9_000_000 } else { 0 },
            received: 91_000 * samples,
            duration_ms: samples * 10_000,
        });
        observations.push(Observation {
            id,
            at_ms: now + id * 10_000,
            kind: Kind::Interface,
            subject: INTERFACE.into(),
            duration_ms: 10_000,
            sent: if id == 7 { 9_000_000 } else { kb * 1000 },
            received: 91_000,
            warning: (id == 7).then(|| "Upload rate exceeds recent sampled intervals".into()),
            reviewed: id == 7,
            decision: Some(Decision {
                selected: Action::Baseline,
                ranked: vec![Action::Baseline, Action::Applications, Action::Wait],
                model: MODEL.into(),
                related: (1..id).rev().take(3).collect(),
                result: format!("{} earlier intervals on this interface.", id - 1),
                inference: None,
            }),
            ..Default::default()
        });
    }
    let now = now + 80_000;
    let file = Observation {
        id: 9,
        at_ms: now + 20_000,
        kind: Kind::File,
        subject: "staged-datasets/sources.csv".into(),
        sha256: Some("b7d6432f".repeat(8)),
        host: Some("relay.invalid".into()),
        count: 17_462,
        detail: "CSV · URL host observed".into(),
        decision: Some(Decision {
            selected: Action::FileHistory,
            ranked: vec![
                Action::FileHistory,
                Action::LinkHost,
                Action::Destination,
                Action::Wait,
            ],
            model: MODEL.into(),
            result: "No earlier records with the same digest.".into(),
            related: vec![],
            inference: None,
        }),
        ..Default::default()
    };
    let mut copy = file.clone();
    copy.id = 10;
    copy.at_ms = now + 29_000;
    copy.subject = "exports/sources.csv".into();
    if let Some(decision) = &mut copy.decision {
        decision.result = "One earlier file with this digest.".into();
        decision.related = vec![9];
    }
    observations.extend([file, copy]);
    observations.push(Observation {
        id: 11,
        at_ms: now + 39_000,
        kind: Kind::Socket,
        ip: Some("203.0.113.42".into()),
        app: Some("Example Reader".into()),
        subject: "203.0.113.42".into(),
        detail: "TCP · connection sampled".into(),
        ..Default::default()
    });
    for id in 12..=21 {
        observations.push(Observation {
            id,
            at_ms: now + 39_000 + (id - 11) * 3600,
            kind: Kind::Request,
            host: Some("relay.invalid".into()),
            subject: "Catalog sync".into(),
            app: Some("Fleetworks".into()),
            detail: format!("HTTP attempt · {JOB_ID} · outcome unknown"),
            job_id: Some(JOB_ID.into()),
            warning: (id == 21)
                .then(|| "Ten requests to the same host in one minute · review retries".into()),
            decision: Some(Decision {
                selected: Action::LinkHost,
                ranked: vec![
                    Action::LinkHost,
                    Action::ReviewJob,
                    Action::Destination,
                    Action::Wait,
                ],
                model: MODEL.into(),
                result:
                    "Two earlier files reference relay.invalid. The initiating file is unknown."
                        .into(),
                related: vec![9, 10],
                inference: None,
            }),
            ..Default::default()
        });
    }
    observations.push(Observation {
        id: 22,
        at_ms: now + 80_000,
        kind: Kind::Gap,
        subject: "TCP snapshots".into(),
        detail: if cfg!(target_os = "macos") {
            "Socket coverage unavailable on this platform".into()
        } else {
            "Attribution unavailable for some visible sockets".into()
        },
        ..Default::default()
    });
    Snapshot {
        enabled: true,
        access: Access::Review,
        observations,
        hours,
        model: MODEL.into(),
        status: "Embedded · scoped files and sampled device metadata · synthetic observations"
            .into(),
        feed: "No downloaded ranges in this session.".into(),
        result: None,
        policy_inventory: None,
        session_after_id: Some(0),
        source_catalog: None,
        intelligence: None,
        correlation_recheck: None,
    }
}

impl State {
    pub(crate) fn advertise_watch_fixture(&mut self) {
        let capabilities = self
            .connection
            .capabilities
            .get_or_insert_with(Default::default);
        if self.fixture
            && !capabilities
                .features
                .iter()
                .any(|feature| feature == WATCH_FEATURE)
        {
            capabilities.features.push(WATCH_FEATURE.into());
        }
    }

    /// Install a synthetic Vigil reply in an already connected native fixture.
    pub fn seed_watch_fixture(&mut self, scene: &str) {
        if !self.fixture {
            return;
        }
        self.backend_kind = fleetworks_workstation::native::BackendKind::Local;
        self.advertise_watch_fixture();
        self.local_backend.state_dir = Some("/fixture/disposable-workstation".into());
        let mut snapshot = sample();
        if scene == "off" || scene == "denied" {
            snapshot.enabled = false;
            snapshot.access = Access::Offline;
            snapshot.session_after_id = None;
            snapshot.status = "Monitoring off".into();
        }
        if scene == "denied" {
            if let Some(capabilities) = &mut self.connection.capabilities {
                capabilities
                    .permissions
                    .retain(|permission| *permission != Permission::MaintainBackend);
            }
        }
        if scene == "missing-evidence" {
            snapshot
                .observations
                .retain(|record| ![9, 10].contains(&record.id));
        }
        self.watch = WatchState {
            scope: self.registration.context.clone(),
            snapshot: Some(snapshot),
            ..Default::default()
        };
    }
}
