use super::*;
use rune::{Env, Key, Runtime};

#[test]
fn bulk_work_preserves_observations_and_limits_visual_backlog() {
    let mut c = Cloud::default();
    c.record(Source::Studio, Signal::Critical, "Import failed", 3, 0.);
    for i in 1..60 {
        c.record(Source::Studio, Signal::Transfer, "Bulk", i, 0.);
    }
    c.record(Source::Bbk, Signal::Process, "Move", 1, 0.);
    assert_eq!(c.events.len(), 61);
    assert_eq!(c.summarized, 52);
    let (_, next) = c.advance(0., true);
    assert_eq!(next, Some(0.5));
    assert_eq!(
        c.lanes[0].pulse.as_ref().unwrap().event.signal,
        Signal::Critical
    );
    assert_eq!(c.lanes[2].pulse.as_ref().unwrap().until, 1.1);
    let mut seq = 0;
    let mut now = 0.;
    while let (_, Some(deadline)) = c.advance(now, true) {
        if let Some(p) = &c.lanes[0].pulse {
            assert!(p.event.id >= seq);
            seq = p.event.id;
        }
        assert!(deadline > now && deadline < 7.);
        now = deadline;
    }
    assert_eq!(seq, 60);
    for i in 0..200 {
        c.record(Source::Jobs, Signal::Process, "Job", i, 10.);
    }
    assert_eq!(c.events.len(), HISTORY);
    assert_eq!(c.events.front().unwrap().units, 72);
}

#[test]
fn job_revocation_removes_messages_motion_and_selection_only_for_jobs() {
    let mut c = Cloud::default();
    c.record(Source::Vigil, Signal::Warning, "Review", 1, 0.);
    c.record(Source::Jobs, Signal::Verified, "Job completed", 1, 0.);
    c.advance(0., true);
    c.selected = c.events.back().copied();
    c.expanded = Some(Source::Jobs);
    c.narrative.active = c.narrative.messages.back().copied();
    c.record(Source::Jobs, Signal::Process, "Job running", 1, 1.);
    c.advance(1.11, true);
    c.record(Source::Jobs, Signal::Waiting, "Job waiting", 1, 1.12);
    c.clear_jobs();
    assert_eq!(c.event_labels(), vec!["Review"]);
    assert!(c.selected.is_none() && c.expanded.is_none());
    assert!(c.narrative.active.is_none());
    assert_eq!(c.narrative.messages.len(), 1);
    assert_eq!(c.narrative.messages[0].last.source, Source::Vigil);
    let lane = &c.lanes[Source::Jobs as usize];
    assert!(lane.pulse.is_none() && lane.pending.is_empty());
    assert_eq!(c.arrivals.len(), 1);
    assert_eq!(c.arrivals[0].event.source, Source::Vigil);

    // A later grant cannot group new activity with a previously pending job.
    c.record(Source::Jobs, Signal::Verified, "Job completed", 1, 2.);
    assert_eq!(c.narrative.messages.back().unwrap().count, 1);
}

#[test]
fn dormant_reduced_and_unfocused_clouds_have_no_animation_deadline() {
    let mut c = Cloud::default();
    assert_eq!(c.advance(0., true), (false, None));
    c.record(Source::Vigil, Signal::Warning, "Review", 1, 0.);
    assert!(c.advance(0., true).1.is_some());
    assert_eq!(c.advance(0.1, false).1, None);
    assert_eq!(c.advance(0.2, true).1, None);
    c.reduced.set(true);
    c.record(Source::Bbk, Signal::Process, "Planning", 1, 1.);
    assert_eq!(c.advance(1., true).1, None);
    c.advance(14., true);
    for i in 0..600 {
        assert_eq!(c.advance(15. + i as f64 / 60., true), (false, None));
    }
    assert_eq!(c.events.len(), 2);
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}
#[test]
fn native_rail_inspects_activity_on_both_routes_and_clears_on_authority_change() {
    for (home, size) in [(true, (1366., 820.)), (false, (640., 480.))] {
        let mut state = crate::tests::registered_fixture();
        if home {
            state.fixture_venture("installed");
        }
        let mut rt = Runtime::new(state, crate::app::view, size, Env::new(true, 1.));
        rt.set_system_reduced_motion(true);
        rt.on_key = crate::app::spec().on_key;
        rt.frame(0.);
        rt.frame(0.02);
        let search = rt.find("workspace-command-trigger").unwrap();
        let icon = rt.find("venture-cloud").unwrap();
        assert!(rt.find("activity-key").is_some());
        assert!(search.1 < icon.1 && (search.0 - icon.0).abs() < 1.);
        click(&mut rt, "venture-cloud");
        assert!(rt.find("active-trace").is_some());
        assert!(rt.find("activity-roles").is_some());
        assert!(rt.find("activity-key").is_some());
        assert!(rt.find("activity-miniature").is_some());
        assert!(rt.find("cloud-projection").is_none());
        rt.update(|s, _| {
            s.cloud
                .record(Source::Studio, Signal::Finding, "Finding", 3, 0.);
            s.cloud
                .record(Source::Vigil, Signal::Warning, "Review", 1, 0.);
            s.cloud.advance(0., true);
        });
        rt.frame(0.02);
        click(&mut rt, "cloud-filter-Warning");
        assert!(rt.find("cloud-event-1").is_none());
        click(&mut rt, "cloud-event-2");
        assert_eq!(rt.state.cloud.selected.unwrap().source, Source::Vigil);
        click(&mut rt, "cloud-live");
        click(&mut rt, "cloud-processes");
        click(&mut rt, "cloud-source-Studio");
        click(&mut rt, "cloud-operation-1");
        assert_eq!(rt.state.cloud.selected.unwrap().source, Source::Studio);
        rt.key(rune::KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(0.02);
        assert!(!rt.state.cloud.open);
        rt.state.invalidate_origin();
        assert!(rt.state.cloud.selected.is_none() && rt.state.cloud.events.is_empty());
    }
}

#[test]
fn native_cloud_frame_sample() {
    // Report CPU-side frame preparation separately from GPU presentation.
    for (open, work) in [(false, false), (false, true), (true, true)] {
        let mut state = crate::tests::registered_fixture();
        state.fixture_venture("installed");
        state.cloud.open = open;
        let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
        rt.frame(0.);
        rt.frame(0.1);
        let mut us = Vec::with_capacity(360);
        let mut advances = 0;
        for frame in 0..360 {
            let start = std::time::Instant::now();
            let now = frame as f64 / 60.;
            if work && frame % 60 == 0 {
                for source in [Source::Studio, Source::Vigil, Source::Bbk] {
                    rt.state
                        .cloud
                        .record(source, Signal::Process, "Working", 128, now);
                }
            }
            if rt.state.cloud.advance(now, true).0 {
                rt.state.clock = now;
                rt.invalidate();
                advances += 1;
            }
            rt.frame(1. / 60.);
            us.push(start.elapsed().as_micros());
        }
        us.sort_unstable();
        println!("trace open={open} traffic={work} advances={advances} frames={} p50_us={} p95_us={} max_us={} total_us={}",us.len(),us[180],us[341],us[359],us.iter().sum::<u128>());
        assert!(advances <= 12);
        if !work {
            assert_eq!(advances, 0);
        }
    }
}

#[test]
fn distributed_disconnect_is_explicit_and_drops_the_old_trace() {
    let mut state = crate::tests::registered_fixture();
    state.backend_kind = fleetworks_workstation::native::BackendKind::Remote;
    state.fixture_venture("cloud");
    let mut rt = Runtime::new(state, crate::app::view, (1180., 780.), Env::new(true, 1.));
    rt.set_system_reduced_motion(true);
    rt.frame(0.);
    rt.frame(0.02);
    click(&mut rt, crate::views::WORKSTATION_FOLDER_TOGGLE);
    assert!(rt.find(crate::views::CONNECT_DISTRIBUTED).is_some());
    click(&mut rt, crate::views::DISCONNECT_DISTRIBUTED);
    assert!(rt.state.connected());
    click(&mut rt, "cloud-cancel-disconnect");
    assert!(rt.state.connected());
    click(&mut rt, crate::views::WORKSTATION_FOLDER_TOGGLE);
    assert!(rt.find(crate::views::CONNECT_DISTRIBUTED).is_some());
    click(&mut rt, crate::views::DISCONNECT_DISTRIBUTED);
    click(&mut rt, "cloud-confirm-disconnect");
    assert!(!rt.state.connected());
    assert!(rt.state.cloud.events.is_empty());
}

#[test]
fn production_clock_animates_then_rests_and_drops_motion_when_unfocused() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-pulse");
    let mut rt = Runtime::new(state, crate::app::view, (960., 640.), Env::new(true, 1.));
    rt.poll = crate::app::spec().poll;
    rt.frame(0.);
    assert!(rt.frame(0.12));
    assert_eq!(
        rt.state
            .cloud
            .lanes
            .iter()
            .filter(|l| l.pulse.is_some())
            .count(),
        3
    );
    rt.frame(1.15);
    assert!(rt.state.cloud.lanes.iter().all(|l| l.pulse.is_none()));
    rt.state.scoped_logs.window_focused = false;
    rt.state
        .cloud
        .record(Source::Studio, Signal::Process, "Analyze", 7, 1.3);
    rt.frame(0.02);
    assert!(rt.state.cloud.lanes[0].pulse.is_none());
    assert_eq!(rt.state.cloud.events.back().unwrap().label, "Analyze");
}

#[test]
fn selecting_history_leaves_the_rail_live_and_exposes_role_and_hop_filters() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-pulse");
    let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
    rt.poll = crate::app::spec().poll;
    rt.frame(0.);
    rt.frame(0.4);
    click(&mut rt, "cloud-size");
    assert!(rt.state.cloud.enlarged);
    click(&mut rt, "cloud-event-12");
    let cloud = &rt.state.cloud;
    assert_eq!(cloud.selected.unwrap().id, 12);
    assert_eq!(cloud.lanes.iter().filter(|l| l.pulse.is_some()).count(), 3);
    rt.frame(1.6);
    assert_eq!(rt.state.cloud.selected.unwrap().id, 12);
    assert!(rt.find("cloud-projection").is_none());
    assert!(rt.find("activity-miniature").is_some());
    click(&mut rt, "cloud-hop-1");
    assert!(matches!(rt.state.cloud.picked, Some(Pick::Edge(_, _))));
    assert!(rt.find("cloud-event-11").is_none());
    click(&mut rt, "cloud-live");
    click(&mut rt, "cloud-motion");
    click(&mut rt, "cloud-event-11");
    assert_eq!(rt.state.cloud.selected.unwrap().id, 11);
    click(&mut rt, "cloud-role-1");
    assert!(matches!(rt.state.cloud.picked, Some(Pick::Node(_))));
    assert!(rt.find("cloud-event-12").is_none());
    click(&mut rt, "cloud-close");
    assert!(rt.state.cloud.picked.is_none());
    assert!(rt.find("activity-miniature").is_some());
}

#[test]
fn production_clock_folds_arms_in_and_out_without_creating_events() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-spiral");
    let mut rt = Runtime::new(state, crate::app::view, (960., 640.), Env::new(true, 1.));
    rt.poll = crate::app::spec().poll;
    rt.frame(0.);
    assert!(rt.find("activity-miniature").is_some());
    assert!(rt.find("cloud-projection").is_none());
    assert!(rt.state.cloud.events.is_empty());
    rt.state
        .cloud
        .record(Source::Studio, Signal::Process, "Sampling", 1, 0.);
    rt.frame(0.02);
    rt.frame(0.36);
    let unfolding = rt.state.cloud.formation.amount;
    assert!(unfolding > 0. && unfolding < 1.);
    rt.frame(0.5);
    assert_eq!(rt.state.cloud.formation.amount, 1.);
    // Rune replays intervening deadlines even on a coarse frame. Land
    // exactly at the event expiry before sampling the return.
    rt.frame(RECENT - rt.state.clock);
    rt.frame(0.36);
    let returning = rt.state.cloud.formation.amount;
    assert!(returning > 0. && returning < 1.);
    rt.frame(0.5);
    assert_eq!(rt.state.cloud.formation.amount, 0.);
    assert_eq!(rt.state.cloud.events.len(), 1);
}

#[test]
fn arrival_flashes_once_without_delaying_the_next_packet() {
    let mut cloud = Cloud::default();
    cloud.record(Source::Studio, Signal::Transfer, "Import", 1, 0.);
    cloud.record(Source::Studio, Signal::Aggregate, "Profile", 1, 0.);
    cloud.advance(0., true);
    cloud.advance(0.99, true);
    assert!(cloud.arrivals.is_empty());
    cloud.advance(1., true);
    assert_eq!(cloud.arrivals.len(), 1);
    assert_eq!(cloud.arrivals[0].event.id, 1);
    assert_eq!(cloud.lanes[0].pulse.as_ref().unwrap().event.id, 2);
    cloud.advance(1.2, true);
    assert!(cloud.arrivals.is_empty());
    cloud.reduced.set(true);
    cloud.advance(2.1, true);
    assert!(cloud.arrivals.is_empty());
}

#[test]
fn typed_routes_preserve_the_original_observations() {
    let mut cloud = Cloud::default();
    cloud.record(Source::Studio, Signal::Transfer, "Ingest rows", 20, 1.);
    cloud.record(Source::Studio, Signal::Transfer, "Extract fields", 140, 2.);
    cloud.record(
        Source::Vigil,
        Signal::Transfer,
        "Network activity observed",
        1,
        3.,
    );
    cloud.record(Source::Bbk, Signal::Process, "Planning move", 1, 4.);
    cloud.record(Source::Jobs, Signal::Process, "Job running", 1, 5.);
    let events = &cloud.events;
    assert_eq!(events.len(), 5);
    assert_eq!(events[0].route, events[1].route);
    assert_eq!(
        (events[1].label, events[1].units, events[1].at),
        ("Extract fields", 140, 2.)
    );
    assert!(!events[0]
        .route
        .iter()
        .any(|id| events[2].route.contains(id)));
    assert_eq!(
        galaxy::route_label(events[2]),
        "Perception → Association → Memory"
    );
    assert_eq!(
        galaxy::route_label(events[3]),
        "Memory → Association → Prediction"
    );
    assert_eq!(
        galaxy::route_label(events[4]),
        "Attention → Association → Prediction"
    );
}

#[test]
fn messages_require_observations_and_expire_with_their_first_contributor() {
    let mut c = Cloud::default();
    c.record(
        Source::Studio,
        Signal::Transfer,
        "Import accepted",
        2400,
        0.,
    );
    assert!(c.narrative.messages.is_empty());
    c.record(Source::Vigil, Signal::Warning, "New warnings", 1, 1.);
    c.record(Source::Studio, Signal::Finding, "New findings", 3, 2.);
    let m = c.narrative.messages[1];
    assert_eq!(m.count, 2);
    assert_eq!(m.text(), "Dataset Studio reported 3 new findings.");
    assert!(m.includes(c.events[0]) && m.includes(c.events[2]));
    assert!(!m.includes(c.events[1]));
    c.narrative.active = Some(m);
    for _ in c.events.len()..=HISTORY {
        c.record(Source::Bbk, Signal::Process, "Planning move", 1, 3.);
    }
    assert!(c.narrative.active.is_none());
    assert_eq!(c.narrative.messages[0].last.id, 2);
    assert_eq!(c.narrative.messages[1].count, 6);
    assert!(c.narrative.messages.iter().all(|m| m.last.id != 3));
    c.clear();
    assert!(c.narrative.messages.is_empty());
    c.record(Source::Studio, Signal::Process, "Analyze", 1, 0.);
    c.record(
        Source::Studio,
        Signal::Process,
        "Analysis complete",
        0,
        RECENT,
    );
    assert_eq!(c.narrative.messages[0].count, 1);
}

#[test]
fn message_history_opens_the_whole_trace_and_preserves_keyboard_escape() {
    for size in [(1366., 820.), (640., 480.)] {
        let mut state = crate::tests::registered_fixture();
        state.fixture_venture("cloud-detail");
        let mut rt = Runtime::new(state, crate::app::view, size, Env::new(true, 1.));
        rt.set_system_reduced_motion(true);
        rt.on_key = crate::app::spec().on_key;
        rt.frame(0.);
        rt.frame(0.02);
        assert!(rt.find("cloud-message-5").is_none());
        for id in [11, 9, 7] {
            let (x, y) = rt.find(&format!("cloud-message-{id}")).unwrap();
            let ([l, t, w, h], _) = rt.presented("cloud-messages").unwrap();
            assert!((l..l + w).contains(&x) && (t..t + h).contains(&y) && y < size.1);
        }
        click(&mut rt, "cloud-message-9");
        assert_eq!(rt.state.cloud.narrative.active.unwrap().count, 4);
        for id in 1..=12 {
            assert_eq!(
                rt.find(&format!("cloud-event-{id}")).is_some(),
                [1, 3, 6, 9].contains(&id)
            );
        }
        click(&mut rt, "cloud-live");
        click(&mut rt, "cloud-history");
        let (_, y) = rt.find("cloud-message-5").unwrap();
        let ([_, t, _, h], _) = rt.presented("cloud-messages").unwrap();
        assert!((t..t + h).contains(&y));
        click(&mut rt, "cloud-message-5");
        assert_eq!(rt.state.cloud.narrative.active.unwrap().count, 2);
        assert!(rt.find("cloud-event-2").is_some() && rt.find("cloud-event-8").is_none());
        let escape = rune::KeyEvent {
            key: Key::Escape,
            mods: rune::Mods::default(),
        };
        rt.key(escape);
        rt.frame(0.02);
        assert!(rt.state.cloud.open && !rt.state.cloud.narrative.expanded);
        click(&mut rt, "cloud-event-2");
        assert!(rt.state.cloud.narrative.expanded);
        assert_eq!(rt.state.cloud.selected.unwrap().id, 2);
        assert!(rt.state.cloud.linked(rt.state.cloud.narrative.messages[0]));
        rt.state.invalidate_origin();
        assert!(rt.state.cloud.narrative.messages.is_empty());
    }
}

#[test]
fn recorded_decisions_are_reversible_and_live_updates_stay_separate() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-detail");
    let mut rt = Runtime::new(state, crate::app::view, (640., 480.), Env::new(true, 1.));
    rt.set_system_reduced_motion(true);
    rt.poll = crate::app::spec().poll;
    rt.on_key = crate::app::spec().on_key;
    rt.frame(0.);
    rt.frame(0.02);
    click(&mut rt, "cloud-message-9");
    click(&mut rt, "cloud-decisions");
    assert!(rt.find("cloud-list").is_none());
    let first = rt.state.cloud.decision.as_ref().unwrap();
    assert!(!first.playing());
    assert_eq!(first.scores(), first.example().after);
    assert_eq!(first.winner(), 1);
    click(&mut rt, "decision-restore");
    let alternate = rt.state.cloud.decision.as_ref().unwrap();
    assert_eq!(alternate.scores(), alternate.example().alternative);
    assert_eq!(alternate.winner(), 0);
    click(&mut rt, "decision-option-1");
    assert_eq!(rt.state.cloud.decision.as_ref().unwrap().focus, Some(1));
    click(&mut rt, "decision-option-1");
    assert!(rt.state.cloud.decision.as_ref().unwrap().focus.is_none());
    assert!(rt.state.cloud.decision.as_ref().unwrap().restored);
    click(&mut rt, "decision-stage-0");
    assert!(rt.find("decision-option-1").is_none() && rt.find("decision-restore").is_none());
    click(&mut rt, "decision-replay");
    assert_eq!(rt.state.cloud.decision.as_ref().unwrap().stage, 1);
    assert!(rt.find("decision-option-1").is_some());
    click(&mut rt, "decision-next");
    assert_eq!(rt.state.cloud.decision.as_ref().unwrap().index, 1);
    click(&mut rt, "decision-prev");
    assert_eq!(rt.state.cloud.decision.as_ref().unwrap().index, 0);
    assert_eq!(rt.state.cloud.events.len(), 12);
    rt.update(|state, _| {
        state.cloud.record(
            Source::Jobs,
            Signal::Verified,
            "Job completed",
            1,
            state.clock,
        )
    });
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.cloud.decision.is_none() && rt.state.cloud.open);
    assert_eq!(rt.state.cloud.narrative.active.unwrap().last.id, 9);
    assert!(rt.find("cloud-message-13").is_some());
    click(&mut rt, "cloud-live");
    assert!(rt.find("cloud-event-13").is_some());
    click(&mut rt, "cloud-decisions");
    click(&mut rt, "decision-return");
    assert!(rt.state.cloud.decision.is_none() && rt.state.cloud.open);
    assert_eq!(rt.state.cloud.events.len(), 13);
}

#[test]
fn live_decisions_follow_only_when_requested_and_survive_bursts_during_inspection() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-detail");
    let mut rt = Runtime::new(state, crate::app::view, (640., 480.), Env::new(true, 1.));
    rt.set_system_reduced_motion(true);
    rt.poll = crate::app::spec().poll;
    rt.on_key = crate::app::spec().on_key;
    rt.frame(0.);
    rt.frame(0.02);
    click(&mut rt, "cloud-message-9");
    click(&mut rt, "cloud-live-decisions");
    let play = rt.state.cloud.decision.as_ref().unwrap();
    assert!(play.follow && !play.playing());
    assert_eq!(play.leader(), Some(0));
    click(&mut rt, "decision-stage-0");
    let play = rt.state.cloud.decision.as_ref().unwrap();
    assert_eq!(play.leader(), Some(1));
    assert!(rt.find("decision-option-1").is_some() && rt.find("decision-option-0").is_none());
    click(&mut rt, "live-older");
    click(&mut rt, "decision-stage-1");
    assert_eq!(rt.state.cloud.decision.as_ref().unwrap().leader(), None);
    click(&mut rt, "decision-stage-2");
    let play = rt.state.cloud.decision.as_ref().unwrap();
    assert_eq!(play.leader(), Some(0));
    assert!(rt.find("decision-restore").is_none());
    let receipt = play.receipt.as_ref().unwrap();
    let sample = receipt.data.clone();
    assert_eq!(sample.after, Some([0.44, 0.48]));
    click(&mut rt, "live-older");
    let play = rt.state.cloud.decision.as_ref().unwrap();
    assert!(play.receipt.as_ref().unwrap().data.after.is_none());
    click(&mut rt, "live-newer");
    click(&mut rt, "decision-option-0");
    rt.update(|s, _| {
        for _ in 0..48 {
            s.cloud.record_decision(sample.clone(), s.clock);
        }
    });
    rt.frame(0.1);
    let play = rt.state.cloud.decision.as_ref().unwrap();
    assert_eq!(play.receipt.as_ref().unwrap().id, 2);
    assert_eq!(play.focus, Some(0));
    assert_eq!(rt.state.cloud.live.records.len(), 32);
    click(&mut rt, "live-follow");
    assert_eq!(
        rt.state
            .cloud
            .decision
            .as_ref()
            .unwrap()
            .receipt
            .as_ref()
            .unwrap()
            .id,
        51
    );
    rt.update(|s, _| s.cloud.record_decision(sample.clone(), s.clock));
    rt.frame(0.1);
    assert_eq!(
        rt.state
            .cloud
            .decision
            .as_ref()
            .unwrap()
            .receipt
            .as_ref()
            .unwrap()
            .id,
        52
    );
    click(&mut rt, "decision-return");
    assert_eq!(rt.state.cloud.narrative.active.unwrap().last.id, 9);
    assert_eq!(rt.state.cloud.events.len(), 12);
    click(&mut rt, "cloud-decisions");
    rt.update(|s, _| s.cloud.record_decision(sample.clone(), s.clock));
    rt.frame(0.1);
    assert!(rt.state.cloud.decision.as_ref().unwrap().receipt.is_none());
    rt.state.invalidate_origin();
    assert!(rt.state.cloud.decision.is_none() && rt.state.cloud.live.records.is_empty());
}

#[test]
fn empty_live_view_rejects_malformed_decisions_then_waits_for_a_real_one() {
    let mut sample = Cloud::default();
    live::fixture(&mut sample);
    let mut d = sample.live.records[1].data.clone();
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-spiral");
    let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
    rt.poll = crate::app::spec().poll;
    rt.frame(0.);
    rt.frame(0.02);
    click(&mut rt, "cloud-live-decisions");
    d.after = Some([f64::NAN, 0.5]);
    rt.update(|s, _| s.cloud.record_decision(d.clone(), s.clock));
    rt.frame(0.05);
    assert!(rt.state.cloud.live.waiting && rt.state.cloud.live.records.is_empty());
    assert!(rt.find("decision-option-0").is_none());
    d.after = Some([0.44, 0.48]);
    rt.update(|s, _| s.cloud.record_decision(d.clone(), s.clock));
    rt.frame(0.1);
    let play = rt.state.cloud.decision.as_ref().unwrap();
    assert!(play.playing() && play.follow && play.leader().is_none());
    rt.update(|s, _| s.cloud.record_decision(d.clone(), s.clock));
    rt.frame(0.1);
    assert_eq!(
        rt.state
            .cloud
            .decision
            .as_ref()
            .unwrap()
            .receipt
            .as_ref()
            .unwrap()
            .id,
        1
    );
    click(&mut rt, "decision-close");
    assert!(rt.state.cloud.decision.is_none() && !rt.state.cloud.open);
}

#[test]
fn reset_visualization_clears_transient_state_and_keeps_history_and_motion_prefs() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-detail");
    let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
    rt.poll = crate::app::spec().poll;
    rt.frame(0.);
    rt.frame(0.02);
    click(&mut rt, "cloud-filter-Warning");
    click(&mut rt, "cloud-source-Studio");
    rt.update(|s, _| {
        s.cloud.selected = s.cloud.events.back().copied();
        s.cloud.picked = Some(Pick::Node(0));
        s.cloud.narrative.expanded = true;
        s.cloud.live.waiting = true;
        s.cloud.still = true;
        s.cloud.reduced.set(true);
        s.cloud.expired = 3;
    });
    let events_before = rt.state.cloud.events.len();
    rt.state.cloud.reset_visualization(rt.state.clock);
    let c = &rt.state.cloud;
    assert_eq!(c.events.len(), events_before);
    assert!(c.still);
    assert!(c.reduced.get());
    assert!(c.selected.is_none());
    assert!(c.picked.is_none());
    assert!(c.filter.is_none());
    assert!(c.narrative.active.is_none());
    assert!(!c.narrative.expanded);
    assert!(c.expanded.is_none());
    assert!(!c.processes);
    assert!(c.decision.is_none());
    assert!(!c.live.waiting);
    assert!(c.arrivals.is_empty());
    assert_eq!(c.expired, 0);
    assert_eq!(c.formation.amount, 1.);

    // Exercise the Reset view chip in the Active trace controls bar.
    rt.update(|s, _| {
        s.cloud.still = false;
        s.cloud.reduced.set(false);
        s.cloud.filter = Some(Signal::Warning);
        s.cloud.processes = true;
    });
    rt.frame(0.02);
    click(&mut rt, "cloud-reset-view");
    assert!(rt.state.cloud.filter.is_none());
    assert!(!rt.state.cloud.processes);
    assert_eq!(rt.state.cloud.events.len(), events_before);
}

#[test]
fn motion_toggle_symmetrically_advances_pending_events_and_formation() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_venture("cloud-spiral");
    let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
    rt.poll = crate::app::spec().poll;
    rt.frame(0.);
    rt.frame(0.02);

    // Disable motion via Still.
    click(&mut rt, "cloud-motion");
    assert!(rt.state.cloud.still);

    // Record an event while Still is active (before another poll clears pending).
    rt.update(|s, tx| {
        s.cloud.record(
            Source::Studio,
            Signal::Process,
            "Queued while still",
            1,
            s.clock,
        );
        s.toggle_cloud_motion(tx);
    });
    assert!(!rt.state.cloud.still);
    assert!(rt.state.cloud.lanes[Source::Studio as usize]
        .pulse
        .is_some());
    assert_eq!(
        rt.state.cloud.formation.kickoff_remaining(rt.state.clock),
        galaxy::formation::KICKOFF
    );

    // Toggling back to Still clears in-flight motion immediately and snaps formation.
    click(&mut rt, "cloud-motion");
    assert!(rt.state.cloud.still);
    assert!(rt.state.cloud.lanes[Source::Studio as usize]
        .pulse
        .is_none());
    assert_eq!(rt.state.cloud.formation.amount, 1.);
}

#[test]
fn opening_cloud_closes_inbox_drawer_and_overlay_respects_dock_width() {
    let mut state = crate::tests::registered_fixture();
    state.inbox.open = true;
    let mut rt = Runtime::new(state, crate::app::view, (1366., 820.), Env::new(true, 1.));
    rt.set_system_reduced_motion(true);
    rt.frame(0.);
    rt.frame(0.02);
    assert_eq!(
        rt.state.inbox_dock_width(),
        Some(crate::inbox::CONTEXT_DOCK_WIDTH)
    );

    // If cloud opens while the dock is still present (e.g. programmatically), it never overlaps.
    rt.update(|s, _| s.cloud.open = true);
    rt.frame(0.02);
    let ([_, _, overlay_w, _], _) = rt.presented("active-trace").unwrap();
    let expected_w =
        1366. - crate::app::CONTEXT_RAIL_WIDTH - crate::inbox::CONTEXT_DOCK_WIDTH - 12.;
    assert!(
        (overlay_w - expected_w).abs() < 1.0,
        "overlay_w={overlay_w} expected={expected_w}"
    );

    // Clicking the Activity rail control closes the open Inbox drawer when opening the cloud.
    rt.update(|s, _| s.cloud.open = false);
    rt.frame(0.02);
    assert!(rt.state.inbox.open);
    click(&mut rt, "venture-cloud");
    assert!(rt.state.cloud.open);
    assert!(!rt.state.inbox.open);
}
