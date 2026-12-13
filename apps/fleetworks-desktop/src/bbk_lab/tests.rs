use serde_json::json;
use serde_json::Value;

use super::report::parse;
use super::*;

fn discovery() -> Value {
    let game = |seat, result, scores: [u16; 2]| {
        json!({
            "pair": 0, "start_sha256": "1".repeat(64), "mode": "discovery",
            "starting_hour": 4, "gnn_seat": seat, "result": result,
            "completed_turns": 10, "decisions": 18, "objective_scores": scores,
            "traversable_cells": 160
        })
    };
    json!({
        "variant": "cnn-gnn-gru-tcn", "ruleset": 4, "planner_version": 2,
        "seed": 79013, "held_out_pairs": 1,
        "inference": {"decisions": 17, "p50_round_trip_us": 120, "p95_round_trip_us": 200},
        "evaluation": {
            "max_unit_turns": 300, "max_actions_per_unit_turn": 12, "strict_choices": true,
            "modes": [{"mode": "discovery","decisions": [17,19], "p95_decision_us": [240,19]}]
        },
        "matches": [
            game("P1", "gnn_win", [130,110]), game("P2", "planner_win", [100,90])
        ]
    })
}

fn decode(value: &Value) -> Result<Report, &'static str> {
    parse(&serde_json::to_vec(value).unwrap())
}

#[test]
fn discovery_uses_policy_seats_and_excludes_incomplete_games_from_coverage() {
    let mut input = discovery();
    let slot = index(GameMode::Discovery);
    let report = decode(&input).unwrap();
    let totals = &report.totals[slot];
    assert_eq!(totals.scores, [220, 210]);
    assert_eq!(totals.opportunities, 320);
    assert_eq!(totals.wins, [1, 1]);
    assert_eq!(totals.decisions, 36);
    input["matches"][1]["result"] = json!("truncated");
    let report = decode(&input).unwrap();
    let totals = &report.totals[slot];
    assert_eq!(totals.truncated, 1);
    assert_eq!(totals.scores, [130, 110]);
    assert_eq!(totals.opportunities, 160);
    assert_eq!(totals.finished(), 1);
}

#[test]
fn control_counts_only_real_scoring_rounds() {
    let mut input = discovery();
    input["evaluation"]["modes"][0]["mode"] = json!("control");
    for game in input["matches"].as_array_mut().unwrap() {
        game["mode"] = json!("control");
        game["objective_scores"] = Value::Null;
        game["traversable_cells"] = Value::Null;
        game["control_scores"] = json!([3, 1]);
    }
    let report = decode(&input).unwrap();
    let totals = &report.totals[index(GameMode::Control)];
    assert_eq!(totals.scores, [4, 4]);
    assert_eq!(totals.opportunities, 10);
    input["matches"][0]["control_scores"] = json!([3, 3]);
    assert!(decode(&input).is_err());
}

#[test]
fn invalid_pairs_and_inconsistent_telemetry_cannot_replace_prior_evidence() {
    let mut lab = Lab::default();
    lab.accept(decode(&discovery()));
    for (pointer, invalid) in [
        ("/matches/1/start_sha256", json!("b".repeat(64))),
        ("/matches/1/gnn_seat", json!("P1")),
        ("/matches/1/starting_hour", json!(6)),
        ("/matches/1/mode", json!("control")),
        ("/matches/1/traversable_cells", json!(20)),
        ("/evaluation/modes/0/decisions", json!([19, 17])),
        ("/evaluation/strict_choices", json!(false)),
        ("/matches/1/completed_turns", json!(u32::MAX)),
        ("/held_out_pairs", json!(2)),
        ("/ruleset", json!(3)),
    ] {
        let mut input = discovery();
        *input.pointer_mut(pointer).unwrap() = invalid;
        lab.accept(decode(&input));
        assert!(lab.error.is_some(), "{pointer}");
        assert_eq!(lab.report.as_ref().unwrap().seed, 79013);
    }
}

#[test]
fn legacy_reports_retain_only_available_evidence() {
    let mut input = discovery();
    input["evaluation"] = Value::Null;
    input["matches"][0]["traversable_cells"] = Value::Null;
    input["matches"][1]["traversable_cells"] = Value::Null;
    let report = decode(&input).unwrap();
    assert!(report.evaluation.is_none());
    assert_eq!(report.totals[index(GameMode::Discovery)].opportunities, 0);
    assert_eq!(report.candidate, "cnn-gnn-gru-tcn");
    input["source"] = json!("a".repeat(40));
    assert!(decode(&input).is_err());
    input["checkpoint_sha256"] = json!("b".repeat(64));
    input["model_pack_manifest_sha256"] = json!("c".repeat(64));
    assert_eq!(decode(&input).unwrap().candidate, "Fleetworks MoE");
}

#[test]
fn laboratory_and_results_mount_on_both_sizes_without_touching_a_session() {
    for scene in ["studio-laboratory", "studio-results"] {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut state = crate::tests::registered_fixture();
            assert!(state.seed_bbk_fixture(scene));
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
            assert!(runtime.find("bbk-lab-back").is_some());
            assert!(runtime.find("bbk-lab-import").is_some());
            assert_eq!(
                runtime.find("bbk-lab-copy").is_some(),
                scene == "studio-laboratory"
            );
            if scene == "studio-results" {
                let elements = runtime.elements();
                for expected in [
                    "Traversable cells revealed",
                    "74.0%",
                    "67.2%",
                    "6 candidate wins · 5 planner wins · 1 draw",
                    "Discovery decision time p95 · 540 candidate and 560 planner decisions",
                    "12.000 ms",
                    "0.810 ms",
                ] {
                    assert!(
                        elements
                            .iter()
                            .any(|element| element.text.as_deref() == Some(expected)),
                        "missing {expected} at {size:?}",
                    );
                }
            }
            assert!(runtime.state.bbk.fixture_sent.is_empty());
        }
    }
}
