use fleetworks_contracts::capabilities::SearchCapabilities;
use rune::Env;
use rune::Key;
use rune::KeyEvent;
use rune::Mods;
use rune::Runtime;

use super::*;
use crate::app;
use crate::app::Intent;
use crate::search_catalog::ACTOR_SEARCH_INPUT;

fn runtime(viewport: (f32, f32)) -> Runtime<State> {
    let mut state = crate::tests::registered_fixture();
    assert!(state.seed_analysis_fixture("data-collections"));
    state.workspace_destination = Some(WorkspaceRoute::Studio);
    let mut search = SearchCapabilities::default();
    search.actors = Some(Default::default());
    state.connection.capabilities.as_mut().unwrap().search = Some(search);
    let mut runtime = Runtime::new(
        state,
        app::view,
        viewport,
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    let spec = app::spec();
    runtime.poll = spec.poll;
    runtime.on_key = spec.on_key;
    runtime.reduced_motion = true;
    runtime.frame(0.0);
    runtime
}

fn press(runtime: &mut Runtime<State>, key: &str, at: f64) {
    runtime.update(|_, tx| tx.scroll_into_view(key.to_owned()));
    runtime.frame(at);
    let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("Missing {key}"));
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(at);
}

fn key(runtime: &mut Runtime<State>, key: Key, at: f64) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    runtime.frame(at);
}

fn focused(runtime: &Runtime<State>, key: &str) -> bool {
    runtime.elements().iter().any(|element| {
        (element.key.as_deref() == Some(key) || element.path.ends_with(key)) && element.focused
    })
}

#[test]
fn studio_catalog_presents_shortcuts_datasets_and_collections_once() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut runtime = runtime(size);
        runtime.frame(0.1);
        runtime.frame(0.2);
        let elements = runtime.elements();
        for key in [
            "studio-sources",
            "studio-source-datasets",
            "data-catalog",
            SCROLL,
            FILTER,
            INGEST,
            "analysis-ingested-datasets",
            "analysis-dataset-fixture-csv",
            "data-collections",
            ACTOR_CATALOG_TRIGGER,
            crate::bbk_timeline::BBK_COLLECTION_TRIGGER,
            VIGIL_COLLECTION,
        ] {
            assert_eq!(
                elements
                    .iter()
                    .filter(|element| element.key.as_deref() == Some(key) && !element.exiting)
                    .count(),
                1,
                "expected exactly one {key} at {size:?}",
            );
        }
        let y = |key| {
            elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
                .unwrap()
                .rect[1]
        };
        assert!(y("studio-sources") < y("data-catalog-toolbar"));
        assert!(y("data-catalog-toolbar") < y("analysis-ingested-datasets"));
        assert!(y("analysis-ingested-datasets") < y("data-collections"));

        runtime.update(|state, tx| state.open_workspace_route(WorkspaceRoute::Actors, tx));
        runtime.frame(0.3);
        assert!(runtime.find(crate::search_catalog::ACTOR_SEARCH).is_some());
    }
}

#[test]
fn single_row_catalog_entry_uses_singular_counts() {
    let mut runtime = runtime((640.0, 480.0));
    runtime.update(|state, _| {
        let Load::Ready(datasets) = &mut state.analysis.datasets else {
            panic!("expected the catalog fixture");
        };
        let entry = datasets
            .iter_mut()
            .find(|item| matches!(item.key, DatasetKey::Csv { .. }))
            .unwrap();
        entry.row_count = Some(1);
        entry.fields.truncate(1);
    });
    runtime.frame(0.1);
    let elements = runtime.elements();
    for label in ["1 row", "1 field"] {
        assert!(
            elements
                .iter()
                .any(|element| element.text.as_deref() == Some(label)),
            "missing {label}"
        );
    }
}

#[test]
fn filter_matches_only_dataset_names_and_keeps_top_right_ingest_at_both_widths() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut runtime = runtime(size);
        assert!(runtime.find(ACTOR_CATALOG_TRIGGER).is_some());
        assert!(runtime
            .find(crate::bbk_timeline::BBK_COLLECTION_TRIGGER)
            .is_some());
        assert!(runtime.find("analysis-data-collection").is_none());
        assert!(runtime.find(ACTOR_SEARCH_INPUT).is_none());
        key(&mut runtime, Key::Command('f'), 0.02);
        assert!(focused(&runtime, FILTER_INPUT));
        let [filter_x, filter_y, filter_w, filter_h] = runtime.presented(FILTER).unwrap().0;
        let [ingest_x, ingest_y, ingest_w, ingest_h] = runtime.presented(INGEST).unwrap().0;
        let [left, _, width, _] = runtime.presented("data-catalog-toolbar").unwrap().0;
        assert!(
            (left + width - ingest_x - ingest_w).abs() < 1.0,
            "Ingest aligns to the right edge at {size:?}"
        );
        assert!(ingest_w > ingest_h, "Ingest CSV is a labelled button");
        assert!(ingest_x >= filter_x + filter_w - 0.5);
        assert!(((filter_y + filter_h / 2.0) - (ingest_y + ingest_h / 2.0)).abs() < 1.0);

        key(&mut runtime, Key::Text("  WAREHOUSE  ".into()), 0.03);
        key(&mut runtime, Key::Enter, 0.30);
        assert!(runtime.find("analysis-dataset-fixture-csv").is_some());
        assert!(runtime.find("analysis-dataset-fixture-notes").is_none());
        assert!(runtime.find("data-collections").is_none());
        let [filtered_x, _, filtered_w, filtered_h] = runtime.presented(INGEST).unwrap().0;
        assert_eq!(
            [filtered_x, filtered_w, filtered_h],
            [ingest_x, ingest_w, ingest_h]
        );

        press(&mut runtime, "data-name-filter/action", 0.34);
        assert!(focused(&runtime, FILTER_INPUT));
        assert!(runtime.find(ACTOR_CATALOG_TRIGGER).is_some());
        key(&mut runtime, Key::Text("Transit days".into()), 0.40);
        assert!(runtime.find("data-catalog-no-match").is_some());
        assert!(runtime.find("analysis-ingested-datasets").is_none());
        assert!(runtime.state.brain.query.text.is_empty());
        assert!(!runtime.state.intents.iter().any(|intent| matches!(
            intent,
            Intent::Search { .. } | Intent::BrowseActors | Intent::Dossier { .. }
        )));
    }
}

#[test]
fn profile_and_ingest_return_to_the_same_filtered_catalog_opener() {
    let mut runtime = runtime((640.0, 480.0));
    key(&mut runtime, Key::Command('f'), 0.02);
    key(&mut runtime, Key::Text("warehouse".into()), 0.04);

    let warehouse = "analysis-dataset-fixture-csv";
    press(&mut runtime, warehouse, 0.06);
    assert!(runtime.find("analysis-profile-title").is_some());
    press(&mut runtime, "analysis-data-back", 0.08);
    assert!(focused(&runtime, warehouse));
    assert!(runtime.find(ACTOR_CATALOG_TRIGGER).is_none());
    assert_eq!(runtime.state.data_catalog.filter.text, "warehouse");

    press(&mut runtime, INGEST, 0.10);
    assert!(runtime.find("analysis-import").is_some());
    assert!(focused(&runtime, "analysis-choose-csv"));
    press(&mut runtime, "analysis-data-back", 0.12);
    assert!(focused(&runtime, INGEST));
    assert_eq!(runtime.state.data_catalog.filter.text, "warehouse");

    press(&mut runtime, warehouse, 0.14);
    runtime.update(|state, _| {
        state.analysis.datasets = Load::Ready(Vec::new());
    });
    runtime.frame(0.16);
    press(&mut runtime, "analysis-data-back", 0.18);
    assert!(focused(&runtime, FILTER_INPUT));
    assert!(runtime.find("data-catalog-no-match").is_some());
}

#[test]
fn catalog_scroll_and_inventory_bound_survive_returning_from_a_profile() {
    let mut runtime = runtime((640.0, 480.0));
    runtime.update(|state, _| {
        state.analysis.datasets = Load::Ready(
            (1..=MAX_CSV_DATASETS)
                .map(|id| {
                    DatasetRef::new(
                        DatasetKey::Csv { id: id.to_string() },
                        format!("Delivery events lot {id}"),
                        "test-revision".into(),
                        vec!["Record".into()],
                    )
                })
                .collect(),
        );
    });
    runtime.frame(0.04);
    let opener = "analysis-dataset-25";
    runtime.update(|_, tx| tx.scroll_into_view(opener));
    runtime.frame(0.06);
    runtime.frame(0.07);
    let before = runtime.state.data_catalog.scroll.get();
    assert!(before > 0.0);
    press(&mut runtime, opener, 0.08);
    assert!(runtime.find("analysis-profile-title").is_some());
    press(&mut runtime, "analysis-data-back", 0.10);
    runtime.frame(0.11);
    assert!(focused(&runtime, opener));
    assert!((runtime.state.data_catalog.scroll.get() - before).abs() < 0.5);
    assert!(runtime.find("data-catalog-bound").is_some());

    key(&mut runtime, Key::Command('f'), 0.13);
    assert!(focused(&runtime, FILTER_INPUT));
    let (_, y) = runtime.find(FILTER).unwrap();
    let [_, top, _, height] = runtime.presented(SCROLL).unwrap().0;
    assert!(y >= top && y <= top + height);
}

#[test]
fn leaving_actors_cancels_debounce_and_fences_late_search_replies() {
    let mut runtime = runtime((640.0, 480.0));
    press(&mut runtime, ACTOR_CATALOG_TRIGGER, 0.02);
    assert!(runtime.state.actor_search_open());
    key(&mut runtime, Key::Command('f'), 0.04);
    assert!(focused(&runtime, ACTOR_SEARCH_INPUT));
    key(&mut runtime, Key::Text("harbor".into()), 0.06);
    assert!(runtime.state.brain.pending_at.is_some());
    let revision = runtime.state.brain.query_revision();
    press(&mut runtime, "search-back", 0.08);
    assert!(focused(&runtime, ACTOR_CATALOG_TRIGGER));
    assert!(runtime.state.brain.pending_at.is_none());
    runtime.update(move |state, _| {
        state.brain.complete_search(revision, Err("stale".into()));
    });
    runtime.frame(0.40);
    assert!(matches!(runtime.state.brain.results, Load::Idle));
    assert!(!runtime
        .state
        .intents
        .iter()
        .any(|intent| matches!(intent, Intent::Search { .. })));
}
