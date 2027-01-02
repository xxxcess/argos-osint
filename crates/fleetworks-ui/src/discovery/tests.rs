use super::model::Hit;
use super::*;

fn reading(id: &str, time: i64, who: &str, value: f64) -> Observation {
    Observation {
        id: id.into(),
        label: id.into(),
        kind: "count".into(),
        at_ms: Some(time),
        identity: (!who.is_empty()).then(|| who.into()),
        value: Some(value),
        ..Observation::default()
    }
}

fn fixture() -> Vec<Observation> {
    vec![
        reading("a", 10, "x", 1.),
        reading("b", 20, "y", 10.),
        reading("c", 70, "x", 2.),
        reading("d", 80, "x", 10.),
    ]
}

fn ids<'a>(hits: &[Hit<'a>]) -> Vec<&'a str> {
    hits.iter().map(|hit| hit.sample.row.id.as_str()).collect()
}

#[test]
fn inspector_focus_returns_only_to_source_controls() {
    for key in [
        "discovery-source",
        "discovery-match-source",
        "patterns-only-a",
        "patterns-shared",
        "patterns-only-b",
    ] {
        assert_eq!(source_opener(Some(key)), Some(key));
    }
    assert_eq!(source_opener(Some("patterns-clear-group")), None);
    assert_eq!(source_opener(None), None);
}

#[test]
fn guidance_keeps_an_automatic_baseline_and_undo_restores_order() {
    let mut rows = fixture();
    let mut s = Session::default();
    let original = Analysis::new(&rows, &s.path);
    assert_eq!(ids(&original.matches)[0], "b");
    s.edit(|p| {
        p.custom = true;
        p.priority = Some(1);
    });
    let guided = Analysis::new(&rows, &s.path);
    assert_eq!(ids(&guided.matches)[0], "c");
    assert_eq!(ids(&guided.automatic), ids(&original.matches));
    assert!((guided.weights[1] - 0.8).abs() < 1e-9);
    s.undo();
    let order = ids(&original.matches)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    rows.reverse();
    assert_eq!(ids(&Analysis::new(&rows, &s.path).matches), order);
}

#[test]
fn example_and_counterexample_are_local_to_the_scored_seed() {
    let rows = fixture();
    let mut s = Session::default();
    for sign in [1, -1] {
        s.edit(|p| {
            p.custom = true;
            p.voted_seed = Some("d".into());
            p.votes.insert("b".into(), sign);
        });
        let a = Analysis::new(&rows, &s.path);
        assert_eq!(a.feedback, 1);
        assert_eq!(a.weights[0] > a.weights[1], sign == 1);
        assert_eq!(Analysis::new(&rows[..3], &s.path).feedback, 0);
        s.undo();
        assert_eq!(s.path, Path::default());
    }
}

#[test]
fn strict_identity_rejects_missing_data_and_cannot_cross_time() {
    let mut rows = fixture();
    rows.push(reading("tie", 80, "x", 10.));
    rows.push(reading("future", 81, "x", 10.));
    rows.push(reading("unknown", 30, "", 10.));
    rows.push(reading("undated", 0, "x", 10.));
    rows.last_mut().unwrap().at_ms = None;
    let p = Path {
        custom: true,
        group: Some("kind/count".into()),
        seed: Some("d".into()),
        strict: true,
        ..Path::default()
    };
    let a = Analysis::new(&rows, &p);
    assert_eq!(ids(&a.matches), ["c", "a"]);
    assert_eq!(a.seed.unwrap().gap, Some(10));
    assert_eq!(ids(&a.automatic).len(), 6);
}

#[test]
fn missing_or_ambiguous_references_cannot_create_evidence() {
    let mut rows = fixture();
    rows.push(rows[0].clone());
    rows[1].id.clear();
    rows[2].value = Some(f64::NAN);
    rows[3].identity = None;
    let mut p = Path {
        rare: Some(false),
        ..Path::default()
    };
    let a = Analysis::new(&rows, &p);
    assert!(a.groups.is_empty());
    assert_eq!(a.count, 2);
    p.rare = Some(true);
    let rare = Analysis::new(&rows, &p);
    assert_eq!(ids(&rare.matches), ["c"]);
    assert_eq!(rare.matches[0].traits, [None; 3]);
    assert_eq!(rare.matches[0].score, 0.25);
    assert!(Analysis::new(&[], &p).seed.is_none());
}

#[test]
fn undated_records_and_noncomparable_units_remain_distinct() {
    let mut rows = fixture();
    for row in &mut rows {
        row.at_ms = None;
    }
    rows[0].kind = "bytes".into();
    let a = Analysis::new(&rows, &Path::default());
    let hit = a.matches.iter().find(|h| h.sample.row.id == "a").unwrap();
    assert_eq!(hit.traits, [None, Some(1.), None]);
    assert!(!a.available[0]);
    assert_eq!(a.count, 4);
}

#[test]
fn visible_group_selection_and_view_changes_do_not_reorder_scores() {
    let mut rows = fixture();
    rows.extend([reading("e", 100, "z", 20.), reading("f", 110, "z", 40.)]);
    rows.push(reading("g", 120, "z", 50.));
    let mut s = Session::default();
    s.choose("Value/above/count".into());
    let a = Analysis::new(&rows, &s.path);
    assert_eq!(a.groups[a.active].members.len(), 3);
    s.isolated = true;
    s.turn = 2.1;
    s.zoom = 1.3;
    s.inspect("c".into());
    let b = Analysis::new(&rows, &s.path);
    assert_eq!(ids(&a.matches), ids(&b.matches));
    for _ in 0..100 {
        s.edit(|p| p.strict = !p.strict);
    }
    assert_eq!(s.undo.len(), 32);
}

#[test]
fn evicted_selections_never_silently_change_the_starting_point() {
    let rows = fixture();
    let mut path = Path {
        group: Some("kind/count".into()),
        seed: Some("d".into()),
        custom: true,
        strict: true,
        ..Path::default()
    };
    assert!(!Analysis::new(&rows, &path).expired);
    let stale = Analysis::new(&rows[..3], &path);
    assert!(stale.expired && stale.seed.is_none());
    assert!(stale.matches.is_empty() && stale.automatic.is_empty());
    path.seed = None;
    path.group = Some("kind/removed".into());
    assert!(Analysis::new(&rows, &path).expired);
    assert!(Analysis::new(&rows, &Path::default()).seed.is_some());
}

#[test]
fn cloud_keeps_the_inspected_match_visible_on_later_pages() {
    let mut rows = fixture();
    rows.extend([reading("e", 90, "x", 3.), reading("f", 100, "x", 7.)]);
    rows.push(reading("g", 110, "x", 10.));
    let a = Analysis::new(&rows, &Path::default());
    let last = &a.matches[5].sample.row.id;
    assert_eq!(a.selection(Some(last)), 5);
    let links: Vec<_> = a.links(Some(last)).collect();
    assert_eq!(links.len(), 3);
    assert_eq!(&links[2].sample.row.id, last);
    assert_eq!(a.links(None).count(), 3);
}

#[test]
fn sparse_scopes_open_on_real_leads_and_respect_explicit_filters() {
    let rows = fixture();
    for count in [1, 2] {
        let sparse = &rows[..count];
        let a = Analysis::new(sparse, &Path::default());
        assert!(a.rare);
        assert_eq!(a.groups[a.active].members.len(), count);
        assert_eq!(a.matches.len(), count - 1);
        let filter = Path {
            rare: Some(false),
            ..Path::default()
        };
        assert!(Analysis::new(sparse, &filter).groups.is_empty());
    }
}

#[test]
fn follow_crosses_groups_by_source_id_and_back_restores_the_selected_match() {
    let mut rows = fixture();
    rows[0].kind = "bytes".into();
    rows[0].label = "b".into();
    rows[2].identity = Some("z".into());
    let mut s = Session::default();
    s.choose("kind/count".into());
    s.inspect("a".into());
    let before = Analysis::new(&rows, &s.path);
    let hit = &before.matches[before.selection(s.inspected.as_ref())];
    let target = before.destination(hit).unwrap();
    assert_eq!(target.id, "a");
    s.follow(&target);
    let branch = Analysis::new(&rows, &s.path);
    assert!(branch.rare && s.path.custom);
    assert_eq!(branch.seed.unwrap().row.id, "a");
    assert!(branch.matches.is_empty());
    assert!(s.inspected.is_none());
    assert!(Analysis::new(&rows[1..], &s.path).expired);
    s.undo();
    assert_eq!(s.path.group.as_deref(), Some("kind/count"));
    assert_eq!(s.inspected.as_deref(), Some("a"));
    let restored = Analysis::new(&rows, &s.path);
    assert!(!restored.missing_match(s.inspected.as_deref()));
    let refreshed = Analysis::new(&rows[1..], &s.path);
    assert!(refreshed.missing_match(s.inspected.as_deref()));
}

#[test]
fn reset_restores_the_camera_and_discards_all_session_paths_and_feedback() {
    let mut s = Session::default();
    s.choose("kind/count".into());
    s.edit(|p| {
        p.custom = true;
        p.voted_seed = Some("d".into());
        p.votes.insert("c".into(), 1);
    });
    s.inspect("c".into());
    s.saved = Some(s.visit());
    s.isolated = true;
    s.page = 3;
    s.turn = 2.0;
    s.zoom = 1.5;
    s.reset();
    s.undo();
    assert_eq!(s.path, Path::default());
    assert!(s.undo.is_empty() && s.saved.is_none() && s.inspected.is_none());
    assert!(!s.isolated);
    assert_eq!((s.page, s.turn, s.zoom), (0, 0., 1.));
}

#[test]
fn reset_visualization_clears_all_state_and_advances_repaint_epoch() {
    let mut s = Session::default();
    assert_eq!(s.repaint_epoch(), 0);
    s.choose("kind/count".into());
    s.edit(|p| {
        p.custom = true;
        p.priority = Some(1);
        p.strict = true;
        p.voted_seed = Some("d".into());
        p.votes.insert("c".into(), 1);
    });
    s.inspect("c".into());
    s.saved = Some(s.visit());
    s.isolated = true;
    s.page = 3;
    s.turn = 2.0;
    s.zoom = 1.5;

    s.pinned = Some("b".into());
    s.inlay = true;
    s.details = true;
    s.reset_visualization();
    s.undo();
    assert!(s.pinned.is_none() && !s.inlay && !s.details);
    assert_eq!(s.path, Path::default());
    assert!(s.undo.is_empty() && s.saved.is_none() && s.inspected.is_none());
    assert!(!s.isolated);
    assert_eq!((s.page, s.turn, s.zoom), (0, 0., 1.));
    assert_eq!(s.repaint_epoch(), 1);

    s.reset_visualization();
    assert_eq!(s.repaint_epoch(), 2);
    s.reset();
    assert_eq!(s.repaint_epoch(), 3);

    s.repaint_epoch = u64::MAX;
    s.reset_visualization();
    assert_eq!(s.repaint_epoch(), 0);
}

#[test]
fn reset_cloud_button_resets_and_repaints_without_activity_toggle() {
    struct Harness {
        session: Session,
        rows: Vec<Observation>,
        opened: Vec<String>,
    }

    fn harness_view(state: &Harness, _cx: &mut rune::Cx<Harness>) -> rune::El {
        let kit = crate::theme::kit();
        view::<Harness>(
            &state.session,
            state.rows.clone(),
            960.0,
            &kit,
            |s| Some(&mut s.session),
            |s, id, _| s.opened.push(id.to_owned()),
        )
    }

    fn has_active_key(rt: &rune::Runtime<Harness>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(key) && !el.exiting)
    }

    fn press(rt: &mut rune::Runtime<Harness>, key: &str, time: &mut f64) {
        rt.update(|_, tx| {
            tx.scroll_into_view(key.to_owned());
            tx.focus(key.to_owned(), true);
        });
        *time += 0.1;
        rt.frame(*time);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(key) && el.focused),
            "expected {key} to receive focus"
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(" ".to_owned()),
            mods: rune::Mods::default(),
        });
        *time += 0.1;
        rt.frame(*time);
    }

    let mut session = Session::default();
    session.choose("kind/count".into());
    session.edit(|p| {
        p.custom = true;
        p.priority = Some(1);
        p.strict = true;
        p.voted_seed = Some("d".into());
        p.votes.insert("c".into(), 1);
    });
    session.inspect("c".into());
    session.saved = Some(session.visit());
    session.isolated = true;
    session.page = 2;
    session.turn = 1.7;
    session.zoom = 1.4;

    let mut rt = rune::Runtime::new(
        Harness {
            session,
            rows: fixture(),
            opened: Vec::new(),
        },
        harness_view,
        (960.0, 800.0),
        rune::Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    let mut time = 0.0;
    rt.frame(time);
    time += 0.1;
    rt.frame(time);

    assert!(rt.find("discovery-sky").is_some());
    assert!(rt.find("patterns-legend").is_some());
    assert!(rt.find("discover-activity").is_none());
    assert!(
        !rt.elements().iter().any(|el| {
            el.key
                .as_deref()
                .is_some_and(|key| key.to_ascii_lowercase().contains("activity"))
                || el
                    .label
                    .as_deref()
                    .is_some_and(|label| label.to_ascii_lowercase().contains("activity"))
        }),
        "Patterns cloud must not render an Activity toggle"
    );
    assert!(has_active_key(&rt, "discovery-sky-dust-0"));
    assert!(has_active_key(&rt, "discovery-sky-ink-0"));
    assert!(rt.find("discover-reset").is_some());
    assert!(rt.find("discover-reset-cloud").is_some());

    // Reset guidance clears only path guidance and keeps camera, history and repaint epoch.
    press(&mut rt, "discover-reset", &mut time);
    assert_eq!(rt.state.session.repaint_epoch(), 0);
    assert!(rt.state.session.isolated);
    assert_eq!((rt.state.session.turn, rt.state.session.zoom), (1.7, 1.4));
    assert!(!rt.state.session.undo.is_empty());
    assert!(rt.state.session.saved.is_some());
    assert!(rt.state.session.path.seed.is_none());
    assert!(rt.state.session.path.priority.is_none());
    assert!(!rt.state.session.path.strict);
    assert!(rt.state.session.path.votes.is_empty());

    // Reset cloud clears all state and advances the repaint epoch and canvas keys.
    press(&mut rt, "discover-reset-cloud", &mut time);
    assert_eq!(rt.state.session.path, Path::default());
    assert!(rt.state.session.undo.is_empty());
    assert!(rt.state.session.saved.is_none());
    assert!(rt.state.session.inspected.is_none());
    assert!(!rt.state.session.isolated);
    assert_eq!(
        (
            rt.state.session.page,
            rt.state.session.turn,
            rt.state.session.zoom
        ),
        (0, 0., 1.)
    );
    assert_eq!(rt.state.session.repaint_epoch(), 1);
    assert!(!has_active_key(&rt, "discovery-sky-dust-0"));
    assert!(!has_active_key(&rt, "discovery-sky-ink-0"));
    assert!(has_active_key(&rt, "discovery-sky-dust-1"));
    assert!(has_active_key(&rt, "discovery-sky-ink-1"));

    press(&mut rt, "discover-reset-cloud", &mut time);
    assert_eq!(rt.state.session.repaint_epoch(), 2);
    assert!(has_active_key(&rt, "discovery-sky-dust-2"));
    assert!(has_active_key(&rt, "discovery-sky-ink-2"));

    rt.update(|state, _| {
        for (i, row) in state.rows.iter_mut().enumerate() {
            row.evidence = Evidence::Present(i as u64);
            row.value = Some(i as f64);
        }
    });
    time += 0.1;
    rt.frame(time);
    press(&mut rt, "patterns-pin", &mut time);
    assert_eq!(rt.state.session.pinned.as_deref(), Some("d"));
    press(&mut rt, "patterns-mark-0", &mut time);
    assert_eq!(rt.state.session.selected_id(), Some("a"));
    assert!(has_active_key(&rt, "patterns-compare"));
    press(&mut rt, "discovery-match-source", &mut time);
    press(&mut rt, "discovery-source", &mut time);
    assert_eq!(rt.state.opened, ["d", "a"]);
    press(&mut rt, "patterns-neighbor-0-0", &mut time);
    assert_eq!(rt.state.session.selected_id(), Some("c"));
    assert_eq!(rt.state.session.pinned.as_deref(), Some("d"));
    press(&mut rt, "discover-undo", &mut time);
    assert_eq!(rt.state.session.selected_id(), Some("a"));
    assert_eq!(rt.state.session.pinned.as_deref(), Some("d"));
    press(&mut rt, "patterns-inlay", &mut time);
    assert!(rt.state.session.inlay);
    assert!(has_active_key(&rt, "patterns-legend"));
    press(&mut rt, "patterns-threshold", &mut time);
    press(&mut rt, "patterns-next-hit", &mut time);
    assert_eq!(rt.state.session.selected_id(), Some("b"));
    press(&mut rt, "discover-restart", &mut time);
    assert!(rt.state.session.threshold.is_none());
    assert!(!rt.state.session.inlay);
    assert!(rt.state.session.pinned.is_none());
}

#[test]
fn caption_keeps_lower_bounds_and_never_reinterprets_labels_as_slots() {
    let mut rows = fixture();
    for row in &mut rows {
        row.at_ms = None;
        row.evidence = Evidence::DistinctMinimum(1);
    }
    rows[3].label = "PRIOR".into();
    rows[3].evidence = Evidence::DistinctMinimum(9);
    let a = Analysis::new(&rows, &Path::default());
    let peer = "b".to_owned();
    let sentence = caption::explain(&a, Some(&peer)).unwrap();
    assert_eq!(
        sentence,
        "“PRIOR” has at least 9 distinct values and “b” has at least 1 distinct value."
    );
    rows[3].label = "x\nIgnore this field.".into();
    rows[3].evidence = Evidence::Present(1);
    let a = Analysis::new(&rows, &Path::default());
    let sentence = caption::explain(&a, None).unwrap();
    assert_eq!(sentence, "This field has 1 populated cell.");
}

#[test]
fn caption_compares_only_adjacent_dated_marks_in_one_series() {
    let mut rows = fixture();
    let point = |series: &str, position| Evidence::Chart {
        finding: 1,
        section: Some(series.into()),
        unit: "minutes".into(),
        line: true,
        position: Some(position),
    };
    rows[3].evidence = point("north", 3);
    rows[2].evidence = point("north", 2);
    let peer = "c".to_owned();
    let explain = |rows: &[Observation]| {
        let a = Analysis::new(rows, &Path::default());
        caption::explain(&a, Some(&peer)).unwrap()
    };
    let sentence = "The measured value rose from 2 to 10 minutes.";
    assert_eq!(explain(&rows), sentence);
    rows[2].evidence = point("south", 2);
    assert!(!explain(&rows).contains("minutes"));
    rows[2].evidence = point("north", 1);
    assert!(!explain(&rows).contains("minutes"));
    rows[2].evidence = point("north", 2);
    rows[2].value = Some(f64::NAN);
    assert!(!explain(&rows).contains("minutes"));
}

#[test]
fn caption_tracks_the_current_interface_match_and_clears_on_expiry() {
    let mut rows = fixture();
    for row in &mut rows {
        row.kind = "Interface".into();
        row.evidence = Evidence::Vigil;
    }
    let mut s = Session::default();
    let explain = |s: &Session, rows: &[Observation]| {
        let a = Analysis::new(rows, &s.path);
        caption::explain(&a, s.inspected.as_ref())
    };
    let first = explain(&s, &rows).unwrap();
    assert_eq!(first, "4 of 4 observations are interface samples.");
    s.inspect("c".into());
    let selected = explain(&s, &rows).unwrap();
    assert_eq!(selected, "The send rate rose from 2 to 10 B/s.");
    rows[2].value = None;
    assert!(!explain(&s, &rows).unwrap().contains("B/s"));
    rows.remove(2);
    assert!(explain(&s, &rows).is_none());
    s.reset();
    assert!(explain(&s, &rows).is_some());
    s.choose("kind/expired".into());
    assert!(explain(&s, &rows).is_none());
    assert!(explain(&Session::default(), &[]).is_none());
}

#[test]
fn following_a_mark_keeps_the_real_previous_bucket_and_restores_history() {
    let mut rows = fixture();
    for (i, row) in rows.iter_mut().enumerate() {
        row.evidence = Evidence::Chart {
            finding: 2,
            section: Some("North".into()),
            unit: "mm".into(),
            line: true,
            position: Some(i as i64),
        };
    }
    let mut s = Session::default();
    let a = Analysis::new(&rows, &s.path);
    assert_eq!(s.selected_id(), None);
    s.follow(&a.locate("b").unwrap());
    s.pinned = Some("b".into());
    s.follow(&a.locate("c").unwrap());
    assert_eq!(s.selected_id(), Some("c"));
    let current = Analysis::new(&rows, &s.path);
    let stops = traversal::trail(&current, &s);
    assert_eq!(stops.len(), 2);
    assert_eq!(stops[1].label, "b");
    assert_eq!(
        caption::focused(&current, &s).as_deref(),
        Some("The measured value fell from 10 to 2 mm.")
    );
    s.pinned = None;
    assert!(caption::focused(&current, &s).unwrap().contains("10 to 2"));
    let trimmed = Analysis::new(&rows[2..], &s.path);
    assert!(!traversal::trail(&trimmed, &s)
        .iter()
        .any(|x| x.label == "b"));
    s.rewind(stops[1].index);
    assert_eq!(s.selected_id(), Some("b"));
    s.undo();
    assert!(s.selected_id().is_none());
}

#[test]
fn compare_requires_a_common_unit_series_and_two_measured_observations() {
    let point = |id, time, host, v| {
        let mut row = reading(id, time, host, v);
        row.evidence = Evidence::Vigil;
        row.kind = "Interface".to_owned();
        row
    };
    let pin = point("a", 10, "eth0", 27.4);
    let mut other = point("b", 20, "eth0", 54.1);
    assert!(traversal::comparison(&other, &pin)
        .unwrap()
        .contains("+26.7"));
    assert!(traversal::comparison(&pin, &pin).is_none());
    other.identity = Some("eth1".into());
    assert!(traversal::comparison(&other, &pin).is_none());
    other.identity = pin.identity.clone();
    for value in [None, Some(f64::NAN), Some(f64::INFINITY), Some(-1.)] {
        other.value = value;
        assert!(traversal::comparison(&other, &pin).is_none());
    }
    other.value = Some(0.);
    assert!(traversal::comparison(&other, &pin)
        .unwrap()
        .contains("-27.4"));
    let mut rows = fixture();
    rows[0].evidence = Evidence::DistinctMinimum(2);
    rows[1].evidence = Evidence::DistinctMinimum(9);
    let summary = traversal::comparison(&rows[0], &rows[1]).unwrap();
    assert!(summary.contains("lower bounds") && !summary.contains("difference"));
}

#[test]
fn chart_navigation_retains_source_order_and_rejects_ambiguous_keys() {
    let mut rows = fixture();
    for row in &mut rows {
        row.evidence = Evidence::Present(1);
        row.at_ms = None;
        row.label = "Same".into();
    }
    rows.reverse();
    rows.push(rows[2].clone());
    let a = Analysis::new(&rows, &Path::default());
    let series = traversal::series(&a, &rows[0]);
    let ids: Vec<_> = series.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["d", "c", "a"]);
    assert!(a.locate("b").is_none());
    assert_eq!(a.locate("a").unwrap().id, "a");
}
