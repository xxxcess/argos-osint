//! Same-view native review scenes. No workstation, registration, collector,
//! user settings or provider is opened during capture or candidate checks.
use std::path::Path;

use anyhow::{ensure, Result};
use fleetworks_contracts::evidence::{
    EvidenceCoverage, EvidenceCutoff, EvidenceMetadata, EvidenceProducer, VerificationState,
};
use fleetworks_contracts::watch::intelligence::{
    Band, BaselineReceipt, BehaviorReceipt, BehaviorState, CorrelationClass, CorrelationReason,
    CorrelationReceipt, Coverage, Domain, IntelligenceFrame, Measurement, Metric,
};
use fleetworks_contracts::watch::sources::{
    SourceAvailability, SourceCatalog, SourceKind, SourceSelection,
};
use fleetworks_contracts::watch::{
    Action, Decision, Hour, Kind, Observation, Snapshot, WindowReply,
};
use rune::{App, Env, Runtime};

use super::{spec, view, Confirm, Screen, WatchState};

const TRAFFIC_HOUR: u64 = 1_729_998_000_000;
const REVIEW_SIZE: &str = "1440x844";

fn fixture(screen: Screen) -> WatchState {
    let rows = vec![
        Observation {
            id: 20,
            at_ms: 1_730_000_000_000,
            kind: Kind::File,
            subject: "Exports / weekly report".into(),
            host: Some("example.invalid".into()),
            detail: "File revision with a destination reference".into(),
            ..Default::default()
        },
        Observation {
            id: 21,
            at_ms: 1_730_000_005_000,
            kind: Kind::Request,
            subject: "Catalog sync".into(),
            detail: "A registered tool attempted an HTTP request.".into(),
            host: Some("example.invalid".into()),
            job_id: Some("synthetic-sync".into()),
            warning: Some("Review the destination shared with an earlier file revision.".into()),
            decision: Some(Decision {
                selected: Action::LinkHost,
                ranked: vec![Action::LinkHost, Action::ReviewJob, Action::Wait],
                model: "Synthetic local policy".into(),
                result: "One earlier file revision references this destination.".into(),
                related: vec![20],
                ..Default::default()
            }),
            ..Default::default()
        },
    ];
    WatchState {
        screen,
        selected: matches!(screen, Screen::Investigate | Screen::Graph | Screen::Replay)
            .then_some(21),
        retain_history: true,
        files: true,
        network: true,
        reply: Some(WindowReply {
            maintenance: true,
            owned: false,
            exact: None,
            snapshot: Snapshot {
                status: "Monitoring off".into(),
                observations: rows,
                ..Default::default()
            },
        }),
        ..Default::default()
    }
}

fn add_traffic_fixture(state: &mut WatchState) {
    let snapshot = &mut state.reply.as_mut().unwrap().snapshot;
    snapshot.hours = vec![
        Hour {
            start_ms: TRAFFIC_HOUR,
            subject: "test0".into(),
            sent: 0,
            received: 0,
            duration_ms: 5000,
            samples: 1,
        },
        Hour {
            start_ms: TRAFFIC_HOUR,
            subject: "test1".into(),
            sent: 8192,
            received: 2048,
            duration_ms: 5000,
            samples: 1,
        },
    ];
    snapshot.observations.push(Observation {
        id: 22,
        at_ms: TRAFFIC_HOUR + 5000,
        kind: Kind::Interface,
        subject: "test0".into(),
        duration_ms: 5000,
        ..Observation::default()
    });
}

fn populated_traffic(state: &mut WatchState) {
    let reply = state.reply.as_mut().unwrap();
    reply.owned = true;
    reply.snapshot.enabled = true;
    reply.snapshot.status = "Monitoring enabled".into();
    reply.snapshot.hours = [(1, 3), (2, 5), (3, 8), (2, 6)]
        .into_iter()
        .enumerate()
        .map(|(offset, (sent, received))| Hour {
            start_ms: TRAFFIC_HOUR + offset as u64 * 3_600_000,
            subject: "fixture0".into(),
            sent: sent * 1_048_576,
            received: received * 1_048_576,
            duration_ms: 3_600_000,
            samples: 720,
        })
        .collect();
}

fn intelligence_fixture(state: &mut WatchState, partial: bool) {
    let snapshot = &mut state.reply.as_mut().unwrap().snapshot;
    let at = 1_730_000_005_000;
    let sources = SourceSelection {
        file_metadata: true,
        interfaces: !partial,
        ..SourceSelection::default()
    };
    let mut catalog = SourceCatalog::new(
        &[
            SourceKind::FileMetadata,
            SourceKind::FileHashes,
            SourceKind::FileHosts,
            SourceKind::Interfaces,
            SourceKind::RegisteredRequests,
        ],
        sources,
    );
    catalog.record(SourceKind::FileMetadata, SourceAvailability::Present, at, 0);
    if !partial {
        catalog.record(SourceKind::Interfaces, SourceAvailability::Present, at, 0);
    }
    let anchor = if partial { 21 } else { 22 };
    let cutoff = EvidenceCutoff::new(at, anchor);
    let coverage = EvidenceCoverage::new(1, 0, 0, 0);
    let behavior = |domain, scope: &str, id, metric, rate, upper| BehaviorReceipt {
        domain,
        subject_id: format!("fixture-{id}"),
        label: scope.into(),
        from_ms: at - 5000,
        through_ms: at,
        state: BehaviorState::Elevated,
        measurements: vec![Measurement {
            metric,
            count: 1,
            rate,
            band: Some(Band {
                lower: 0,
                center: upper / 2,
                upper,
            }),
        }],
        baseline: BaselineReceipt {
            definition: "fixture-band-v1".into(),
            prior_intervals: 8,
            required_intervals: 6,
            since_ms: Some(at - 45_000),
            age_ms: Some(5000),
            observation_ids: vec![],
        },
        observation_ids: vec![id],
        metadata: EvidenceMetadata::new(
            "fixture-behavior-v1",
            EvidenceProducer::Statistical,
            cutoff,
            coverage,
        ),
    };
    let mut receipts = vec![behavior(
        Domain::Files,
        "Selected Workstation folder",
        20,
        Metric::RevisionsPerMinute,
        12,
        8,
    )];
    snapshot.observations[0].source = Some(SourceKind::FileMetadata);
    if !partial {
        receipts.push(behavior(
            Domain::Network,
            "lan0",
            22,
            Metric::BytesSentPerSecond,
            2560,
            900,
        ));
        snapshot.observations.push(Observation {
            id: 22,
            at_ms: at,
            kind: Kind::Interface,
            source: Some(SourceKind::Interfaces),
            subject: "lan0".into(),
            sent: 12_800,
            duration_ms: 5000,
            ..Observation::default()
        });
        snapshot.hours.push(Hour {
            start_ms: TRAFFIC_HOUR,
            subject: "lan0".into(),
            sent: 12_800,
            duration_ms: 5000,
            samples: 1,
            ..Hour::default()
        });
    }
    let reason = if partial {
        CorrelationReason::MissingNetworkCoverage
    } else {
        CorrelationReason::NoSharedAttribution
    };
    let frame = IntelligenceFrame {
        epoch: 1,
        file_coverage: Coverage::Present,
        network_coverage: if partial {
            Coverage::Disabled
        } else {
            Coverage::Present
        },
        behavior: receipts,
        correlation: CorrelationReceipt {
            class: CorrelationClass::Uncertain,
            reason,
            file_observation_ids: vec![20],
            network_observation_ids: if partial { vec![] } else { vec![22] },
            metadata: EvidenceMetadata::new(
                "fixture-correlation-v1",
                EvidenceProducer::Deterministic,
                cutoff,
                coverage,
            )
            .with_verification(VerificationState::Unresolved, reason.label()),
        },
    };
    snapshot.observations.last_mut().unwrap().intelligence = Some(frame.clone());
    snapshot.enabled = true;
    snapshot.status = "Monitoring · 5 s samples".into();
    snapshot.source_catalog = Some(catalog);
    snapshot.intelligence = Some(frame);
    state.reply.as_mut().unwrap().owned = true;
    if state.screen == Screen::Graph {
        state.selected = Some(anchor);
    }
}

pub fn health_check() -> Result<()> {
    let mut runtime = Runtime::new(
        fixture(Screen::Current),
        view::view,
        (640.0, 480.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    ensure!(
        runtime.find("watch-start").is_some() && runtime.find("watch-stop").is_none(),
        "Vigil did not enter its inactive state"
    );
    let mut offline = Runtime::new(
        WatchState::for_workspace("default")?,
        view::view,
        (640.0, 480.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    offline.frame(0.0);
    ensure!(
        offline.find("watch-venture").is_some()
            && offline.find("watch-start").is_none()
            && offline.state.connection.is_none(),
        "Vigil did not open offline"
    );
    Ok(())
}

pub fn write(directory: &Path) -> Result<()> {
    write_scenes(directory, &["640x480", "1280x800", REVIEW_SIZE], false)
}

pub fn write_review(directory: &Path) -> Result<()> {
    write_scenes(directory, &[REVIEW_SIZE], true)
}

fn write_scenes(directory: &Path, sizes: &[&str], review_only: bool) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    for (name, screen) in [
        ("offline", Screen::Current),
        ("current", Screen::Current),
        ("monitoring", Screen::Current),
        ("scope", Screen::Current),
        ("files", Screen::Files),
        ("network-empty", Screen::Network),
        ("network-sampled", Screen::Network),
        ("network-populated", Screen::Network),
        ("tools", Screen::Tools),
        ("investigate", Screen::Investigate),
        ("graph", Screen::Graph),
        ("replay", Screen::Replay),
        ("file-behavior", Screen::Files),
        ("network-behavior", Screen::Network),
        ("evidence-correlation", Screen::Graph),
        ("partial-coverage", Screen::Current),
    ] {
        if review_only && name == "network-sampled" {
            continue;
        }
        let intelligence = matches!(
            name,
            "file-behavior" | "network-behavior" | "evidence-correlation" | "partial-coverage"
        );
        let extra = intelligence.then_some("1024x768");
        for size in sizes.iter().copied().chain(extra) {
            let stem = directory.join(format!("vigil-{name}-{size}"));
            let mut state = if name == "offline" {
                WatchState::for_workspace("default")?
            } else {
                fixture(screen)
            };
            match name {
                "monitoring" => {
                    let reply = state.reply.as_mut().unwrap();
                    reply.owned = true;
                    reply.snapshot.enabled = true;
                    reply.snapshot.status = "Monitoring enabled".into();
                }
                "scope" => state.confirmation = Some(Confirm::Scope),
                "network-sampled" => add_traffic_fixture(&mut state),
                "network-populated" => populated_traffic(&mut state),
                _ if intelligence => intelligence_fixture(&mut state, name == "partial-coverage"),
                _ => {}
            }
            App::new(spec())
                .init(move || state)
                .args([
                    "--size".to_owned(),
                    size.to_owned(),
                    "--scale".to_owned(),
                    "1".to_owned(),
                    "--snap".to_owned(),
                    stem.with_extension("png").display().to_string(),
                    "--tree".to_owned(),
                    stem.with_extension("json").display().to_string(),
                ])
                .try_run()
                .map_err(anyhow::Error::msg)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn compact_tools_reports_unavailable_policy_and_provider_coverage() {
        let mut runtime = Runtime::new(
            fixture(Screen::Tools),
            view::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Policy status unavailable"));
        assert!(tree.contains("Provider coverage unavailable"));
        let elements = runtime.elements();
        for key in ["watch-tools-policy-status", "watch-tools-provider-status"] {
            let element = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
                .expect("Missing Tools status");
            assert_eq!(element.visible, element.rect, "Clipped {key}");
            assert!(element.rect[2] > 0.0 && element.rect[3] > 0.0);
        }
    }

    #[test]
    fn unregistered_window_has_no_session_or_collection_actions() {
        let mut runtime = Runtime::new(
            WatchState::for_workspace("default").unwrap(),
            view::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        for label in [
            "Monitoring is off",
            "Connect through Venture",
            "Return to Venture",
        ] {
            assert!(tree.contains(label));
        }
        for key in [
            "watch-start",
            "watch-retry",
            "watch-confirm",
            "watch-refresh",
            "watch-lookup",
        ] {
            assert!(runtime.find(key).is_none());
        }
        assert!(runtime.state.connection.is_none());
        assert!(runtime.state.reply.is_none());
    }

    #[test]
    fn opening_and_reviewing_recorded_decisions_does_not_start_monitoring() {
        health_check().unwrap();
        let (width, height) = (1280.0, 800.0);
        let mut rt = Runtime::new(
            fixture(Screen::Current),
            view::view,
            (width, height),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.set_system_reduced_motion(true);
        rt.frame(0.0);
        let mut time = 0.0;
        let mut tap = |rt: &mut Runtime<WatchState>, key: &str| {
            rt.update(|_, tx| tx.scroll_into_view(key));
            time += 0.1;
            rt.frame(time);
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("Missing {key}"));
            let [left, top, visible_width, visible_height] = rt
                .elements()
                .into_iter()
                .find(|element| !element.exiting && element.key.as_deref() == Some(key))
                .expect("Missing control bounds")
                .visible;
            assert!(
                (0.0..width).contains(&x)
                    && (0.0..height).contains(&y)
                    && (left..left + visible_width).contains(&x)
                    && (top..top + visible_height).contains(&y),
                "{key} is outside its visible hit area at {x},{y}"
            );
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            time += 0.1;
            rt.frame(time);
        };
        let stays_stopped = |rt: &Runtime<WatchState>| {
            assert!(!rt.state.reply.as_ref().unwrap().snapshot.enabled);
            assert!(!rt.state.pending);
            assert!(rt.find("watch-stop").is_none());
        };
        tap(&mut rt, "watch-observation-21");
        assert!(rt.state.screen == Screen::Investigate);
        for (key, screen) in [
            ("watch-graph", Screen::Graph),
            ("watch-replay", Screen::Replay),
        ] {
            tap(&mut rt, key);
            assert!(rt.state.screen == screen);
            assert_eq!(rt.state.selected, Some(21));
            assert!(rt.state.confirmation.is_none());
            stays_stopped(&rt);
            tap(&mut rt, "watch-back");
            assert!(rt.state.screen == Screen::Investigate);
            assert_eq!(rt.state.selected, Some(21));
        }
        assert!(rt.find("watch-start").is_none());
        assert!(rt.state.confirmation.is_none());
        stays_stopped(&rt);
        tap(&mut rt, "watch-current-view");
        assert!(rt.state.screen == Screen::Current);
        tap(&mut rt, "watch-start");
        assert!(matches!(rt.state.confirmation, Some(Confirm::Scope)));
        assert!(rt.find("watch-confirm").is_some());
        stays_stopped(&rt);
    }

    #[test]
    fn shell_controls_and_recent_records_fit_and_restore_keyboard_focus() {
        for (width, height) in [(640.0, 480.0), (1024.0, 640.0)] {
            let mut rt = Runtime::new(
                fixture(Screen::Current),
                view::view,
                (width, height),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            rt.set_system_reduced_motion(true);
            for i in 0..4 {
                rt.frame(i as f64 / 60.0);
            }
            for key in [
                "suite-product-rail",
                "watch-context-rail",
                "watch-dock-inbox",
                "watch-dock-assistant",
            ] {
                assert!(rt.find(key).is_none(), "Unexpected {key}");
            }
            let (x, y) = rt.find("watch-settings").unwrap();
            assert!((width - 80.0..width).contains(&x) && (0.0..60.0).contains(&y));
            for key in [
                "watch-current-view",
                "watch-files",
                if width < 800.0 {
                    "watch-activity-strip"
                } else {
                    "watch-monitoring-status"
                },
                "watch-network",
                "watch-tools",
                "watch-studio",
                "watch-settings",
                "watch-start",
                "watch-observation-21",
                "watch-home-studio",
            ] {
                if width >= 800.0 && matches!(key, "watch-observation-21" | "watch-home-studio") {
                    rt.update(|_, tx| tx.scroll_into_view(key));
                    rt.frame(0.06);
                }
                let (x, y) = rt.find(key).unwrap_or_else(|| panic!("Missing {key}"));
                assert!(
                    (0.0..width).contains(&x) && (0.0..height).contains(&y),
                    "{key} outside {width}×{height} at {x},{y}"
                );
            }
            let tree = rt.accessibility_json().to_string();
            assert!(!tree.contains("Profile settings"));
            for label in [
                "Recent observations",
                "Catalog sync",
                "Start Vigil",
                "Settings",
                "Network",
                "Vigil Studio",
            ] {
                assert!(tree.contains(label), "{label} missing");
            }
            rt.update(|_, tx| {
                tx.scroll_into_view("watch-observation-21");
                tx.focus("watch-observation-21", true);
            });
            rt.frame(0.1);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(0.2);
            assert_eq!(rt.state.selected, Some(21));
            assert!(rt.state.screen == Screen::Investigate);
            rt.update(WatchState::back);
            rt.frame(0.3);
            assert!(rt.state.screen == Screen::Current);
            assert!(rt
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("watch-observation-21") && el.focused));
            assert!(rt.state.confirmation.is_none());
        }
    }

    #[test]
    fn scope_review_displays_only_selected_sources_without_starting() {
        for size in [(640.0, 480.0), (1440.0, 844.0)] {
            let mut state = fixture(Screen::Current);
            state.network = false;
            state.confirmation = Some(Confirm::Scope);
            let mut runtime = Runtime::new(state, view::view, size, Env::new(true, 1.0));
            runtime.set_system_reduced_motion(true);
            runtime.frame(0.0);
            runtime.frame(0.1);
            assert!(runtime.find("watch-scope-files").is_some());
            assert!(runtime.find("watch-scope-network").is_none());
            assert!(runtime.find("watch-cancel").is_some());
            if size.0 > 810.0 {
                let (x, y) = runtime
                    .find("watch-files")
                    .expect("visible background tabs");
                runtime.pointer_down(x, y);
                runtime.pointer_up(x, y);
                runtime.frame(0.2);
                assert!(runtime.state.screen == Screen::Current);
                assert!(matches!(runtime.state.confirmation, Some(Confirm::Scope)));
            }
            assert!(!runtime.state.reply.as_ref().unwrap().snapshot.enabled);
        }
    }

    #[test]
    fn network_view_distinguishes_sampled_zero_and_missing_and_keeps_interfaces_separate() {
        let mut rt = Runtime::new(
            fixture(Screen::Network),
            view::view,
            (1280.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("No hourly traffic samples available"));
        assert!(!tree.contains("0 B sent"));
        rt.update(|state, _| add_traffic_fixture(state));
        rt.frame(0.1);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("0 B sent · 0 B received · 1 sample"));
        assert!(tree.contains("Inspect sample #22"));
        assert!(!tree.contains("8192 B sent"));
    }

    #[test]
    fn active_session_exposes_only_stop_and_requires_ownership() {
        let mut state = fixture(Screen::Current);
        let reply = state.reply.as_mut().unwrap();
        reply.owned = true;
        reply.snapshot.enabled = true;
        reply.snapshot.status = "Monitoring enabled".into();
        let mut rt = Runtime::new(
            state,
            view::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.set_system_reduced_motion(true);
        rt.frame(0.0);
        assert!(rt.find("watch-stop").is_some());
        assert!(rt.find("watch-start").is_none());
        assert!(rt.accessibility_json().to_string().contains("Observing"));
        rt.update(|s, _| s.reply.as_mut().unwrap().owned = false);
        rt.frame(0.1);
        assert!(rt.find("watch-stop").is_none());
        assert!(rt.find("watch-start").is_none());
    }

    #[test]
    fn changing_scoped_sources_requires_confirmation_and_preserves_other_choices() {
        let mut state = fixture(Screen::Current);
        intelligence_fixture(&mut state, false);
        state.review_sources("watch-review-sources", &mut rune::Tx::default());
        assert!(matches!(state.confirmation, Some(Confirm::Sources { .. })));
        assert!(state.source_draft.file_metadata && state.source_draft.interfaces);
        assert!(!state.source_draft.file_hashes && !state.source_draft.file_hosts);
        state.toggle_source(SourceKind::FileMetadata);
        assert!(state.can_confirm());
        let snapshot = &state.reply.as_ref().unwrap().snapshot;
        assert!(
            snapshot
                .source_catalog
                .as_ref()
                .unwrap()
                .selection()
                .file_metadata
        );
        assert!(snapshot.enabled);
        let mut runtime = Runtime::new(state, view::view, (1024.0, 768.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.update(WatchState::back);
        runtime.frame(0.1);
        assert_eq!(
            runtime
                .elements()
                .iter()
                .filter(|element| {
                    element.key.as_deref() == Some("watch-review-sources") && element.focused
                })
                .count(),
            1,
        );
    }

    #[test]
    fn partial_coverage_retains_the_available_detector() {
        let mut state = fixture(Screen::Files);
        intelligence_fixture(&mut state, true);
        let snapshot = &state.reply.as_ref().unwrap().snapshot;
        let frame = snapshot.intelligence.as_ref().unwrap();
        assert_eq!(frame.network_coverage, Coverage::Disabled);
        assert_eq!(frame.correlation.class, CorrelationClass::Uncertain);
        let mut runtime = Runtime::new(state, view::view, (1024.0, 768.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.frame(0.1);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("File behavior"));
        assert!(tree.contains("File revisions per minute"));
        assert!(tree.contains("Review observations"));
        runtime.update(|state, tx| state.open(Screen::Current, None, tx));
        runtime.frame(0.2);
        let overview = runtime.accessibility_json().to_string();
        assert!(overview.contains("File behavior · Above the observed band"));
        assert!(overview.contains("Review observation #20"));
        assert!(overview.contains("Comparable network measurements are unavailable"));
    }

    #[test]
    fn revoked_permission_and_disconnect_clear_authority_and_evidence() {
        let mut state = fixture(Screen::Current);
        state.confirmation = Some(Confirm::Scope);
        assert!(state.can_confirm());
        state.retain_history = false;
        assert!(!state.can_confirm());
        state.retain_history = true;
        let mut reply = state.reply.take().unwrap();
        reply.maintenance = false;
        state.accept(Instant::now(), reply);
        assert!(state.confirmation.is_none());
        assert!(!state.can_confirm());
        state.disconnect();
        assert!(state.record(21).is_none());
        assert!(state.failed);
    }

    #[test]
    fn delayed_reply_cannot_restore_expired_evidence_or_consent() {
        let mut state = fixture(Screen::Current);
        state.confirmation = Some(Confirm::Scope);
        let reply = state.reply.take().unwrap();
        state.accept(Instant::now() - crate::MAX_AGE, reply);
        assert!(state.failed);
        assert!(state.record(21).is_none());
        assert!(state.confirmation.is_none());
    }

    #[test]
    fn source_change_revokes_digest_confirmation() {
        let mut state = fixture(Screen::Investigate);
        state.providers = true;
        state.selected = Some(20);
        state.confirmation = Some(Confirm::Lookup {
            id: 20,
            sha256: "a".repeat(64),
        });
        let mut reply = state.reply.take().unwrap();
        reply.snapshot.observations[0].sha256 = Some("b".repeat(64));
        state.accept(Instant::now(), reply);
        assert!(state.confirmation.is_none());
    }
}
