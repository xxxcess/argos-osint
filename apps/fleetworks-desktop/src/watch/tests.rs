use super::*;
use fleetworks_contracts::watch::Action;

fn runtime(scene: &str, size: (f32, f32)) -> rune::Runtime<State> {
    let mut state = crate::tests::registered_fixture();
    state.seed_watch_fixture(scene);
    let mut runtime = rune::Runtime::new(
        state,
        crate::app::view,
        size,
        rune::Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.frame(0.0);
    runtime.frame(0.1);
    runtime
}

fn press(runtime: &mut rune::Runtime<State>, key: &str) {
    runtime.update(|_, tx| {
        tx.scroll_into_view(key.to_owned());
        tx.focus(key.to_owned(), true);
    });
    runtime.frame(0.5);
    assert!(
        runtime
            .elements()
            .iter()
            .any(|element| element.key.as_deref() == Some(key) && element.focused),
        "{key}"
    );
    runtime.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    runtime.frame(0.5);
}

fn has_status(runtime: &rune::Runtime<State>, status: &str) -> bool {
    runtime.accessibility_tree().nodes.iter().any(|(_, node)| {
        node.author_id() == Some("watch-session-status") && node.label() == Some(status)
    })
}

#[test]
fn watch_scenes_expose_navigation_in_both_window_sizes() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        for scene in [
            "app",
            "files",
            "network",
            "investigation",
            "graph",
            "studio",
            "replay",
            "tools",
            "settings",
        ] {
            let app = runtime(scene, size);
            if !matches!(scene, "tools" | "settings") {
                assert!(app.find("watch-guided-steps").is_some());
            }
            if scene == "studio" {
                assert!(app.find("watch-check-share-0").is_some());
            }
            assert!(app.find("watch-back").is_some(), "{scene} {size:?}");
            assert!(app.find("watch-stop").is_some(), "{scene} {size:?}");
        }
    }
}

#[test]
fn keyboard_investigation_keeps_the_record_across_graph_and_replay() {
    let mut app = runtime("app", (1280.0, 800.0));
    press(&mut app, "watch-inspect-21");
    press(&mut app, "watch-graph");
    assert_eq!(app.state.watch.screen, Some(Screen::Graph));
    assert_eq!(app.state.watch.selected, Some(21));
    press(&mut app, "watch-review");
    assert!(app.state.watch.record(21).unwrap().reviewed);
    press(&mut app, "watch-replay");
    assert_eq!(app.state.page, Page::Brain);
    assert_eq!(app.state.watch.selected, Some(21));
    assert_eq!(
        app.state
            .watch
            .record(21)
            .unwrap()
            .decision
            .as_ref()
            .unwrap()
            .selected,
        Action::LinkHost
    );
}

#[test]
fn selected_warning_returns_from_studio_without_reviewing_it() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut app = runtime("app", size);
        press(&mut app, "watch-inspect-21");
        assert!(app.find("watch-send-attempts").is_some());
        press(&mut app, "watch-open-studio");
        assert_eq!(app.state.page, Page::Brain);
        assert_eq!(app.state.watch.selected, Some(21));
        assert!(app.find("watch-history-decision").is_some());
        press(&mut app, "watch-history-decision");
        press(&mut app, "watch-back");
        assert_eq!(app.state.page, Page::Watch);
        assert_eq!(app.state.watch.screen, Some(Screen::Investigation));
        assert_eq!(app.state.watch.selected, Some(21));
        assert!(!app.state.watch.record(21).unwrap().reviewed);
        assert!(app
            .elements()
            .iter()
            .any(|node| { node.key.as_deref() == Some("watch-open-studio") && node.focused }));
        press(&mut app, "watch-review");
        assert!(app.state.watch.record(21).unwrap().reviewed);
    }
}

#[test]
fn off_denied_and_stale_snapshots_are_labeled_without_hiding_evidence() {
    let size = (640.0, 480.0);
    let off = runtime("off", size);
    assert!(has_status(&off, "Off"));
    assert!(off.find("watch-start").is_some());
    assert!(off.find("watch-inspect-21").is_some());

    let denied = runtime("denied", size);
    assert!(has_status(&denied, "Off"));
    assert!(denied.find("watch-start").is_none());
    assert!(denied.find("watch-inspect-21").is_some());

    let stale = runtime("stale", size);
    assert!(has_status(&stale, "Snapshot stale"));
    assert!(!has_status(&stale, "Observing"));
    let tree = stale.accessibility_tree();
    assert!(tree
        .nodes
        .iter()
        .any(|(_, node)| node.label() == Some("1 gap")));
    assert!(!tree
        .nodes
        .iter()
        .any(|(_, node)| node.label() == Some("Confirmed lookups allowed")));
    assert!(stale.find("watch-inspect-21").is_some());

    let missing = runtime("missing-evidence", size);
    assert!(missing.find("watch-missing-evidence").is_some());
}

#[test]
fn stopping_and_reopening_does_not_start_collection_without_confirmation() {
    let mut app = runtime("app", (640.0, 480.0));
    press(&mut app, "watch-stop");
    press(&mut app, "watch-files");
    press(&mut app, "watch-start");
    assert!(!app.state.watch.snapshot.as_ref().unwrap().enabled);
    press(&mut app, "watch-cancel");
    assert!(!app.state.watch.snapshot.as_ref().unwrap().enabled);
    press(&mut app, "watch-start");
    press(&mut app, "watch-confirm");
    let current = app.state.watch.snapshot.as_ref().unwrap();
    assert!(current.enabled);
    assert_eq!(current.session_after_id, Some(22));
    assert!(!app.state.watch.record(21).unwrap().reviewed);
}

#[test]
fn preview_is_bound_to_an_exact_digest_and_access_mode() {
    let mut app = runtime("files", (1280.0, 800.0));
    press(&mut app, "watch-inspect-9");
    press(&mut app, "watch-lookup");
    assert!(app.find("watch-digest-preview").is_some());
    let watch = &mut app.state.watch;
    let preview = watch.confirm.clone().unwrap();
    let mut response = watch.snapshot.clone().unwrap();
    response.access = Access::Offline;
    watch.receive(Ok(response.clone()), 1.0);
    assert!(!watch.valid_confirmation(&preview));
    assert!(watch.confirm.is_none());
    response.access = Access::Review;
    response
        .observations
        .iter_mut()
        .find(|r| r.id == 9)
        .unwrap()
        .sha256 = Some("0".repeat(64));
    watch.receive(Ok(response), 2.0);
    assert!(!watch.valid_confirmation(&preview));
}

#[test]
fn read_only_access_prevents_mutation_and_scope_loss_hides_the_snapshot() {
    let mut state = crate::tests::registered_fixture();
    assert!(!state.watch_supported());
    state.seed_watch_fixture("app");
    assert!(state.watch_supported());
    state
        .connection
        .capabilities
        .as_mut()
        .unwrap()
        .permissions
        .retain(|p| *p != Permission::MaintainBackend);
    state.watch_command(Command::Run {
        id: 12,
        action: Action::LinkHost,
    });
    assert!(state.watch.result.is_some());
    state.watch_command(Command::Stop);
    assert!(state.watch.snapshot.as_ref().unwrap().enabled);
    assert_eq!(
        state
            .unreviewed_watch_warnings()
            .next()
            .map(|warning| warning.id),
        Some(21)
    );
    state.registration.context = None;
    assert!(!state.watch_scope_matches());
    assert!(!state.watch_supported());
    assert!(state.unreviewed_watch_warnings().next().is_none());
}

#[test]
fn direct_vigil_timeline_opens_evidence_without_starting_a_conversation() {
    let mut app = runtime("app", (640.0, 480.0));
    app.update(|state, tx| {
        state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Vigil, tx);
    });
    app.frame(0.2);
    assert!(app.find("evidence-inspector").is_none());
    let key = "watch-timeline-21";
    press(&mut app, key);
    assert_eq!(app.state.watch.selected, Some(21));
    assert!(app.find("evidence-inspector").is_some());
    let (timeline, _) = app.presented("watch-overview").unwrap();
    let (evidence, _) = app.presented("evidence-inspector").unwrap();
    assert!(evidence[1] >= timeline[1] + timeline[3]);
    assert!((timeline[2] - evidence[2]).abs() < 2.0);
    app.update(|_, tx| tx.scroll_into_view("watch-inspector-review"));
    app.frame(0.3);
    let (x, y) = app
        .find("watch-inspector-review")
        .expect("source review action");
    assert!(app.contains(SCROLL, x, y));
    assert!(app.contains("watch-inspector-review", x, y));
    assert!(app.find("inbox-assistant-tab").is_none());
    assert!(app.state.watch.pending.is_none());
    press(&mut app, crate::evidence_inspector::RETURN_KEY);
    assert!(app.find("evidence-inspector").is_none());
    assert_eq!(app.state.watch.selected, Some(21));
}

#[test]
fn vigil_feed_spans_the_workspace_below_the_timeline() {
    let mut app = runtime("app", (1280.0, 800.0));
    app.update(|state, tx| {
        state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Vigil, tx);
    });
    app.frame(0.2);
    app.frame(0.5);
    let (overview, _) = app.presented("watch-overview").unwrap();
    let (feed, _) = app.presented("watch-observations").unwrap();
    assert!(feed[1] >= overview[1] + overview[3]);
    assert!((feed[2] - overview[2]).abs() < 2.0);
    assert!(feed[2] > 700.0);
    let (search, _) = app.presented("watch-search").unwrap();
    assert!(search[0] >= feed[0]);
    assert!(search[0] + search[2] <= feed[0] + feed[2]);
}

#[test]
fn warning_filter_updates_the_timeline_and_preserves_inspection() {
    let mut app = runtime("investigation", (1280.0, 800.0));
    app.set_system_reduced_motion(true);
    app.update(|state, tx| {
        state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Vigil, tx)
    });
    app.frame(0.2);
    assert!(app.find("watch-timeline-22").is_some());
    press(&mut app, "watch-warning-filter");
    assert!(app.find("watch-timeline-22").is_none());
    assert!(app.find("watch-timeline-21").is_some());
    press(&mut app, "watch-priority-21");
    assert_eq!(app.state.watch.selected, Some(21));
    assert!(app.find("evidence-inspector").is_some());
}

#[test]
fn stale_workspace_can_check_status_without_changing_the_session() {
    let mut app = runtime("app", (1280.0, 800.0));
    app.set_system_reduced_motion(true);
    app.update(|state, tx| {
        state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Vigil, tx);
        state.watch.received_at = Some(state.clock - STALE_SECONDS);
    });
    app.frame(0.2);
    assert!(has_status(&app, "Snapshot stale"));
    assert!(app
        .accessibility_tree()
        .nodes
        .iter()
        .any(|(_, node)| node.label() == Some("Saved observations")));
    press(&mut app, "watch-check-status");
    assert!(has_status(&app, "Observing"));
    assert_eq!(
        app.state.watch.snapshot.as_ref().unwrap().session_after_id,
        Some(0)
    );
    press(&mut app, "watch-stop");
    assert!(has_status(&app, "Off"));
    assert!(app
        .accessibility_tree()
        .nodes
        .iter()
        .any(|(_, node)| node.label() == Some("Last recorded activity")));
}

#[test]
fn vigil_cursor_and_evidence_keep_the_selected_time_across_refresh() {
    let mut app = runtime("app", (1364.0, 1024.0));
    app.update(|state, tx| {
        state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Vigil, tx);
        state.toggle_vigil_inspector(tx);
        assert!(state.watch.inspector.is_none());
        state.select_vigil_observation(9, "watch-timeline-9", tx);
    });
    app.frame(0.2);
    let expected = format!(
        "Selected #9 · {}",
        panels::time(app.state.watch.record(9).unwrap().at_ms)
    );
    assert!(app.accessibility_tree().nodes.iter().any(|(_, node)| {
        node.author_id() == Some("watch-timeline-cursor") && node.label() == Some(expected.as_str())
    }));
    assert!(app.find("watch-record-9").is_some());
    assert!(app.find("watch-timeline-9").is_some());
    assert!(app.find(ASK_VIGIL).is_none());
    app.update(|state, tx| {
        state
            .watch
            .snapshot
            .as_mut()
            .unwrap()
            .observations
            .retain(|row| row.id != 9);
        state.read_exact_vigil_observation(9, tx);
    });
    app.frame(0.3);
    assert_eq!(app.state.watch.selected, Some(9));
    assert!(app.state.watch.exact_unavailable);
    assert!(app.state.watch.record(9).is_none());
    assert!(app.find("watch-inspector-review").is_none());
    assert!(app.find(ASK_VIGIL).is_none());
}

#[test]
fn expired_vigil_context_disables_submission_and_retires_the_attachment() {
    use fleetworks_contracts::chat::{
        QaPhase, QaSettings, QaThreadScope, QA_TRIAGE_FEATURE, QA_VIGIL_OBSERVATIONS_FEATURE,
    };

    let mut app = runtime("app", (1280.0, 800.0));
    app.update(|state, tx| {
        state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Vigil, tx);
        let caps = state.connection.capabilities.as_mut().unwrap();
        caps.permissions.push(Permission::SubmitInteractive);
        caps.features.push(QA_TRIAGE_FEATURE.into());
        caps.features.push(QA_VIGIL_OBSERVATIONS_FEATURE.into());
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
        state.seed_inbox_threads_fixture(vec![], vec![], QaThreadScope::General);
        state.select_vigil_observation(21, "watch-timeline-21", tx);
        state.activate_vigil_assistant(21, tx);
        assert!(state.vigil_assistant_matches(21));
        assert_eq!(state.workspace_route(), WorkspaceRoute::Assistant);
        assert!(!state.vigil_inspector_open());
        assert!(state.can_send_inbox_qa());
    });
    app.frame(0.3);
    assert!(app.find("assistant-start").is_some());
    assert!(app.find("evidence-inspector").is_none());
    app.update(|state, tx| {
        state.watch.received_at = Some(state.clock - STALE_SECONDS);
        assert!(!state.can_send_inbox_qa());
        state.watch.received_at = Some(state.clock);
        state
            .watch
            .snapshot
            .as_mut()
            .unwrap()
            .observations
            .retain(|row| row.id != 21);
        assert!(!state.can_send_inbox_qa());
        state.read_exact_vigil_observation(21, tx);
        assert!(!state.vigil_assistant_matches(21));
        state.open_workspace_route(WorkspaceRoute::Vigil, tx);
        state.select_vigil_observation(22, "watch-timeline-22", tx);
        assert_eq!(state.watch.selected, Some(22));
        assert!(!state.general_assistant_inline());
    });
}

#[test]
fn replay_timeline_and_feed_select_one_read_only_summary() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut app = runtime("replay", size);
        app.set_system_reduced_motion(true);
        assert!(app.find("watch-timeline-22").is_none());
        let original = app.state.watch.selected;
        assert!(app.find("watch-replay-position").is_some());
        assert!(app
            .elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Which earlier files mention the requested host?")));
        for detail in [
            "relay.invalid",
            "#9 · staged-datasets/sources.csv",
            "#10 · exports/sources.csv",
        ] {
            assert!(app
                .elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(detail)));
        }
        press(&mut app, "watch-replay-older");
        assert_ne!(app.state.watch.selected, original);
        press(&mut app, "watch-replay-newer");
        assert_eq!(app.state.watch.selected, original);
        assert!(!app.state.vigil_inspector_open());
        assert!(app.find("watch-replay-receipt").is_none());
        press(&mut app, "watch-replay-details");
        assert!(app.find("watch-replay-receipt").is_some());
        press(&mut app, "watch-timeline-20");
        assert_eq!(app.state.watch.selected, Some(20));
        assert!(app.find("watch-replay-receipt").is_none());
        assert!(!app.state.vigil_inspector_open());
        press(&mut app, "watch-replay-warnings");
        assert!(app.find("watch-replay-outside").is_some());
        assert!(app.find("watch-replay-position").is_none());
        assert!(app.find("watch-record-20").is_none());
        assert!(!app.state.watch.warnings_only);
        press(&mut app, "watch-inspect-21");
        assert_eq!(app.state.watch.selected, Some(21));
        assert_eq!(app.state.watch.screen, Some(Screen::Replay));
        assert!(app.find("watch-replay-outside").is_none());
        assert!(!app.state.vigil_inspector_open());
        assert!(!app.state.watch.record(21).unwrap().reviewed);
        assert!(!app.state.watch.writing());
        press(&mut app, "watch-replay-clear");
        press(&mut app, "watch-page-Older");
        assert_eq!(app.state.watch.replay.offset, 6);
        assert_eq!(app.state.watch.offset, 0);
        assert!(app.find("watch-record-21").is_some());
    }
}

#[test]
fn replay_does_not_substitute_a_different_record_after_expiry() {
    let mut app = runtime("studio", (1280.0, 800.0));
    press(&mut app, "watch-history-decision");
    assert_eq!(app.state.watch.selected, Some(21));
    app.update(|state, _| {
        let mut snapshot = state.watch.snapshot.take().unwrap();
        snapshot.observations.retain(|record| record.id != 21);
        state.watch.receive(Ok(snapshot), state.clock);
    });
    app.frame(0.6);
    assert_eq!(app.state.watch.selected, Some(21));
    assert!(app.find("watch-browse-findings").is_some());
    app.update(|state, _| state.watch.selected = Some(22));
    app.frame(0.7);
    assert!(app.find("watch-replay-browse").is_some());
    assert!(app.find("watch-replay-details").is_none());
}

#[test]
fn traffic_views_explain_platform_coverage_and_attribution() {
    for scene in ["network", "studio", "files"] {
        let app = runtime(scene, (1280.0, 800.0));
        let shows = |text: &str| {
            app.elements()
                .iter()
                .any(|e| e.text.as_deref().is_some_and(|t| t.contains(text)))
        };
        if scene != "files" {
            assert!(shows("cannot be assigned to an app"), "{scene}");
        }
        if scene != "studio" {
            let scope = if cfg!(target_os = "macos") {
                "Socket coverage unavailable on macOS"
            } else if cfg!(target_os = "linux") {
                "visible established TCP connections for this user"
            } else {
                "Socket coverage unavailable on this platform"
            };
            assert!(shows(scope), "{scene}");
        }
    }
}

#[test]
fn hourly_traffic_pairs_follow_the_sent_then_received_legend() {
    let app = runtime("studio", (1280.0, 800.0));
    for label in [
        "○ Sent",
        "● Received",
        "MB",
        "187.2 → 32.76",
        "10.104 → 1.456",
    ] {
        assert!(
            app.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(label)),
            "{label}"
        );
    }
}

#[test]
fn vigil_formats_local_time_and_decimal_transfer_sizes() {
    assert_eq!(panels::time(1_000), crate::guided::local_time(1_000));
    assert_eq!(panels::time(u64::MAX), "Unknown time");
    for (bytes, suffix) in [(1_000, "KB"), (1_000_000, "MB"), (1_000_000_000, "GB")] {
        assert!(panels::size(bytes).ends_with(suffix));
    }
}

#[test]
fn guided_vigil_selection_tracks_evidence_without_writing() {
    for scene in ["files", "graph", "studio", "replay"] {
        for size in [(390.0, 1150.0), (640.0, 480.0), (1360.0, 960.0)] {
            let mut app = runtime(scene, size);
            press(&mut app, "review-open");
            let [x, _, width, _] = app.presented("guided-review").unwrap().0;
            assert!(x >= 0.0 && x + width <= size.0, "{scene} {size:?}");
            press(&mut app, "review-item-1");
            let selected = app.state.watch.guide.selected.clone().unwrap();
            press(&mut app, "review-tab-1");
            press(&mut app, "review-tab-2");
            assert_eq!(app.state.watch.guide.selected, Some(selected));
            press(&mut app, "review-close");
            assert!(app.find("watch-back").is_some());
            assert!(!app.state.watch.writing());
        }
    }
}
