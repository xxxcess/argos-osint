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
    let mut p = Path::default();
    let a = Analysis::new(&rows, &p);
    assert!(a.groups.is_empty());
    assert_eq!(a.count, 2);
    p.rare = true;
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
    s.activity = true;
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
