//! Offline JSONL bridge. Ground truth and partition metadata never enter
//! the profile. Each process retains only the current table and its sample.
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufRead, Write};
use std::path::Path;

use anyhow::{ensure, Result};
use fleetworks_contracts::analysis::{
    AnalysisRow, AnalysisScope, DatasetKey, DatasetRef, Lens, MAX_ANALYSIS_FIELDS,
};
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{recommendation, verify, verify_diagnosed, Checkpoint, Model, VerificationDiagnostic};
use crate::analysis::deep_sets::{DeepSetsPolicy, MAX_ARTIFACT_BYTES};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    id: usize,
    fields: Vec<String>,
    rows: Vec<Vec<String>>,
}

pub(crate) fn load(path: &Path) -> Result<DeepSetsPolicy> {
    let mut policy = DeepSetsPolicy::from_json(include_bytes!(
        "../../../services/api-host/models/analysis-deep-sets.json"
    ))?;
    ensure!(
        path.metadata()?.len() <= MAX_ARTIFACT_BYTES as u64,
        "oversize model"
    );
    policy.install_sampled(&std::fs::read(path)?)?;
    Ok(policy)
}

#[derive(Deserialize)]
struct ReplayCase {
    seed: usize,
    split: String,
    examples: Vec<super::Example>,
}

pub(crate) fn validate(path: &Path, replay: Option<&Path>) -> Result<()> {
    let policy = load(path)?;
    let Some(file) = replay else { return Ok(()) };
    let model = policy.sampled().expect("installed by load");
    let metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let mut digest = Sha256::new();
    let mut useful = [0; 2];
    let mut unsupported = 0;
    let mut counts = [0; 3];
    let mut available = 0;
    let mut available_by_lens = [0; 2];
    let mut reader = io::BufReader::new(std::fs::File::open(file)?);
    let mut line = String::new();
    while reader.read_line(&mut line)? != 0 {
        digest.update(line.as_bytes());
        let case: ReplayCase = serde_json::from_str(&line)?;
        line.clear();
        ensure!(
            case.seed == counts.iter().sum::<usize>(),
            "unexpected scenario order"
        );
        match case.split.as_str() {
            "train" => counts[0] += 1,
            "calibration" => counts[1] += 1,
            "test" => {
                counts[2] += 1;
                available += usize::from(case.examples.iter().any(|e| e.useful));
                for (index, lens) in [Lens::ChangeInvestigation, Lens::EntityLinkReview]
                    .into_iter()
                    .enumerate()
                {
                    available_by_lens[index] += usize::from(
                        case.examples
                            .iter()
                            .any(|e| e.useful && e.input.fields.lens == lens),
                    );
                }
                if let Some(best) = super::choice(model, &case.examples) {
                    if best.useful {
                        useful[usize::from(best.input.fields.lens == Lens::EntityLinkReview)] += 1;
                    } else {
                        unsupported += 1;
                    }
                }
            }
            _ => anyhow::bail!("unknown partition"),
        }
    }
    ensure!(
        counts == [80_000, 10_000, 10_000]
            && metadata["fixtures_sha256"] == format!("{:x}", digest.finalize())
            && metadata["training_cases"] == counts[0]
            && metadata["available"] == available
            && model.replay_matches(counts[2], useful, unsupported)
            && useful.iter().all(|n| *n >= 10)
            && useful
                .iter()
                .zip(available_by_lens)
                .all(|(&hits, offered)| offered > 0 && hits * 10 >= 7 * offered)
            && useful.iter().sum::<usize>() * 10 >= 7 * available,
        "synthetic corpus or sampled qualification mismatch"
    );
    Ok(())
}

#[derive(Serialize)]
struct VerificationAttempt {
    candidate_id: String,
    lens: Lens,
    status: &'static str,
    detail: VerificationDiagnostic,
}

fn profile_table(table: Table) -> Result<(DatasetRef, Checkpoint, Vec<AnalysisRow>)> {
    let Table { id, fields, rows } = table;
    ensure!(
        (257..=48_000).contains(&rows.len()),
        "expected a sampled profile"
    );
    ensure!(
        (1..=MAX_ANALYSIS_FIELDS).contains(&fields.len())
            && fields.iter().all(|name| !name.trim().is_empty())
            && fields.iter().collect::<BTreeSet<_>>().len() == fields.len(),
        "invalid fields"
    );
    let mut data = DatasetRef::new(
        DatasetKey::Csv { id: id.to_string() },
        "Offline".into(),
        "v1".into(),
        fields,
    );
    data.row_count = Some(rows.len() as u64);
    let scope = AnalysisScope::new(data.key.clone(), data.revision.clone());
    let mut profile = Checkpoint::new(scope, &data, "offline".into());
    let mut source = Vec::with_capacity(rows.len());
    for (index, cells) in rows.into_iter().enumerate() {
        ensure!(cells.len() == data.fields.len(), "ragged row in {id}");
        let row = AnalysisRow::new(
            (index + 1).to_string(),
            cells
                .into_iter()
                .map(|s| (!s.is_empty()).then_some(s))
                .collect(),
        );
        profile.joint_sample.observe(&mut profile.columns, &row);
        profile.rows_profiled += 1;
        profile.stored_value_bytes +=
            (row.id.len() + row.values.iter().flatten().map(String::len).sum::<usize>()) as u64;
        source.push(row);
    }
    Ok((data, profile, source))
}

// The Embedded selector consumes its checkpoint. Rebuild it from the identical
// anonymous table for each budget, keeping all labels out of this process.
fn embedded_choice(
    table: &Table,
    profile: &Checkpoint,
    policy: &DeepSetsPolicy,
    limit: crate::analysis::ProposalLimit,
    winner: &serde_json::Value,
) -> Result<serde_json::Value> {
    use fleetworks_contracts::analysis::SelectionProducer;

    let (data, replay, source) = profile_table(table.clone())?;
    let Some((plan, context)) = super::continuation::select_exploration(
        replay,
        &profile.scope,
        "Offline".into(),
        Some(policy),
        limit,
        None,
    )?
    else {
        ensure!(winner.is_null(), "Embedded dropped a sampled winner");
        return Ok(serde_json::Value::Null);
    };
    let producer = context
        .selection_receipt
        .ok_or_else(|| anyhow::anyhow!("missing Embedded receipt"))?
        .producer;
    let config = &plan.config;
    let candidate_id = recommendation::candidate_id(profile, config);
    if producer == SelectionProducer::NeuralPolicy {
        ensure!(
            winner["candidate_id"] == candidate_id,
            "Embedded selected a different candidate"
        );
        return Ok(
            json!({"producer": producer, "candidate_id": candidate_id, "lens": config.lens}),
        );
    }
    ensure!(
        winner.is_null() && producer == SelectionProducer::DeterministicRule,
        "unexpected Embedded selection"
    );
    // Only these two tasks have labels and a matching offline verifier.
    let verified = if matches!(
        config.lens,
        Lens::ChangeInvestigation | Lens::EntityLinkReview
    ) {
        Some(verify(&data, &source, config)?)
    } else {
        None
    };
    let fields = config
        .scope
        .fields
        .iter()
        .map(|name| {
            data.fields
                .iter()
                .position(|field| field == name)
                .ok_or_else(|| anyhow::anyhow!("unknown rule field"))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "producer": producer, "candidate_id": candidate_id, "lens": config.lens,
        "fields": fields, "verified": verified,
    }))
}

fn compare_table(
    table: Table,
    model: &Model,
    audit: Option<&DeepSetsPolicy>,
) -> Result<serde_json::Value> {
    let id = table.id;
    let replay = audit.map(|policy| (table.clone(), policy));
    let (data, profile, source) = profile_table(table)?;
    let mut candidates = Vec::new();
    let mut primary_winner = None;
    let mut expanded_winner = None;
    let mut best = f32::NEG_INFINITY;
    for candidate in recommendation::enumerate_candidates(
        &profile,
        recommendation::EnumerationOptions::BOUNDED_K3,
        None,
    ) {
        let primary = candidate.primary;
        let candidate_id = candidate.candidate_id;
        let conflict_disclosure = candidate.conflict_disclosure;
        let config = candidate.config;
        let lens = config.lens;
        // Planning normalizes the field order. Match the production receipt,
        // retaining proposal order only when admission rejected the plan.
        let plan = recommendation::plan(&profile, config.clone())?;
        let canonical = plan.as_ref().map_or(&config, |p| &p.config);
        let fields: Vec<_> = canonical
            .scope
            .fields
            .iter()
            .map(|name| {
                data.fields
                    .iter()
                    .position(|field| field == name)
                    .ok_or_else(|| anyhow::anyhow!("unknown candidate field"))
            })
            .collect::<Result<_>>()?;
        let mut trace = recommendation::SelectionDiagnostics::default();
        let score = plan
            .as_ref()
            .ok()
            .and_then(|plan| recommendation::rank_sampled(&profile, plan, model, Some(&mut trace)));
        let (stage, rejection_stage) = if plan.is_err() {
            (
                "plan_rejected",
                recommendation::RejectionStage::PlanRejected,
            )
        } else if trace.score_calls == 0 {
            (
                "no_observation",
                recommendation::RejectionStage::NoObservation,
            )
        } else if trace.scores == 0 {
            (
                "scorer_rejected",
                recommendation::RejectionStage::ScorerRejected,
            )
        } else if score.is_none() {
            ("below_cutoff", recommendation::RejectionStage::BelowCutoff)
        } else {
            ("above_cutoff", recommendation::RejectionStage::None)
        };
        if let Some(value) = score.filter(|value| *value > best) {
            best = value;
            expanded_winner = Some(candidates.len());
            if primary {
                primary_winner = expanded_winner;
            }
        }
        candidates.push((
            json!({
                "candidate_id": candidate_id,
                "lens": lens,
                "primary": primary,
                "fields": fields,
                "admitted": plan.is_ok(),
                "stage": stage,
                "rejection_stage": rejection_stage,
                "conflict_disclosure": conflict_disclosure,
                "score": score,
            }),
            plan.ok(),
        ));
    }

    // Freeze decisions before grading. Only the opt-in audit verifies losers.
    // Never retry a failed result with a lower-ranked plan.
    for (index, (record, plan)) in candidates.iter_mut().enumerate() {
        if Some(index) == primary_winner
            || Some(index) == expanded_winner
            || (audit.is_some() && plan.is_some())
        {
            let plan = plan
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("invalid selection"))?;
            record["verified"] = json!(verify(&data, &source, &plan.config)?);
        }
    }
    let records: Vec<_> = candidates.into_iter().map(|(record, _)| record).collect();
    let mut result = json!({
        "schema": "sampled-field-comparison-v1",
        "id": id,
        "model": model.artifact_identity(),
        "primary": primary_winner.map(|i| &records[i]),
        "expanded": expanded_winner.map(|i| &records[i]),
        "candidates": records,
    });
    if let Some((table, policy)) = replay {
        use crate::analysis::ProposalLimit;
        result["embedded"] = json!({
            "k1": embedded_choice(&table, &profile, policy, ProposalLimit::One, &result["primary"])?,
            "k3": embedded_choice(&table, &profile, policy, ProposalLimit::Three, &result["expanded"])?,
        });
    }
    Ok(result)
}

pub(crate) fn compare_fields(path: &Path, audit_selection: bool) -> Result<()> {
    let policy = load(path)?;
    let model = policy.sampled().expect("installed by load");
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let record = compare_table(
            serde_json::from_str(&line?)?,
            model,
            audit_selection.then_some(&policy),
        )?;
        serde_json::to_writer(&mut out, &record)?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}

fn process(
    table: Table,
    model: Option<&Model>,
    diagnose: bool,
) -> Result<(serde_json::Value, Option<serde_json::Value>)> {
    process_with_options(
        table,
        model,
        diagnose,
        recommendation::EnumerationOptions::BASELINE_K1,
    )
}

fn process_with_options(
    table: Table,
    model: Option<&Model>,
    diagnose: bool,
    options: recommendation::EnumerationOptions,
) -> Result<(serde_json::Value, Option<serde_json::Value>)> {
    let id = table.id;
    let (data, profile, source) = profile_table(table)?;
    let mut diagnostics = diagnose.then(|| recommendation::SelectionDiagnostics::offline(&profile));
    let plans = recommendation::validated_candidates_with_options(
        &profile,
        options,
        |_| true,
        diagnostics.as_mut(),
    )?;
    let mut examples = Vec::new();
    let mut attempts = Vec::new();
    let mut choice = json!({"id":id, "lens":"abstain", "fields":[], "verified":false});
    let mut selected = None;
    let mut best = f32::NEG_INFINITY;
    for plan in plans {
        let lens = plan.config.lens;
        let scope = &plan.config.scope;
        let candidate_id = recommendation::candidate_id(&profile, &plan.config);
        let mut verify_plan = || {
            if !diagnose {
                return verify(&data, &source, &plan.config);
            }
            let mut detail = VerificationDiagnostic::default();
            let verified = verify_diagnosed(&data, &source, &plan.config, Some(&mut detail))?;
            attempts.push(VerificationAttempt {
                candidate_id: candidate_id.clone(),
                lens,
                status: if verified { "passed" } else { "failed" },
                detail,
            });
            Ok(verified)
        };
        if let Some(policy) = model {
            let score = recommendation::rank_sampled(&profile, &plan, policy, diagnostics.as_mut());
            if let Some(score) = score.filter(|score| *score > best) {
                best = score;
                let verified = verify_plan()?;
                selected = Some((candidate_id, lens));
                choice = json!({"id":id, "lens":lens,"fields":scope.fields,
                    "verified":verified});
            }
        } else if let Some(input) =
            recommendation::encode_candidate(&profile, &plan, true, diagnostics.as_mut())
        {
            let roles = if lens == Lens::ChangeInvestigation {
                json!([scope.order_field, scope.group_field, scope.target_field])
            } else {
                json!(scope.fields)
            };
            examples.push(json!({"input":input, "roles":roles, "verified":verify_plan()?}));
        }
    }
    let sidecar = diagnostics.map(|mut diagnostics| {
        let verification = selected
            .as_ref()
            .and_then(|(id, _)| attempts.iter().find(|attempt| &attempt.candidate_id == id))
            .map_or("not_run", |attempt| attempt.status);
        diagnostics.finish(selected, model.is_none());
        json!({
            "schema": "sampled-diagnostics-v1",
            "id": id,
            "source_revision": data.revision,
            "mode": if model.is_some() { "evaluate" } else { "encode" },
            "loaded_model": model.map(Model::artifact_identity),
            "selection": diagnostics,
            "selected_verification": verification,
            "verification_calls": attempts.len(),
            "verification_attempts": attempts,
        })
    });
    let result = if model.is_some() {
        choice
    } else {
        json!({"id":id,"examples":examples})
    };
    Ok((result, sidecar))
}

pub(crate) fn stream(path: Option<&Path>, diagnostics: Option<&Path>) -> Result<()> {
    let policy = path.map(load).transpose()?;
    let model = policy
        .as_ref()
        .map(|policy| policy.sampled().expect("installed by load"));
    let mut sidecar = diagnostics
        .map(File::create_new)
        .transpose()?
        .map(io::BufWriter::new);
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let (result, record) = process(serde_json::from_str(&line?)?, model, sidecar.is_some())?;
        if let (Some(sidecar), Some(record)) = (&mut sidecar, record) {
            serde_json::to_writer(&mut *sidecar, &record)?;
            writeln!(sidecar)?;
            sidecar.flush()?;
        }
        serde_json::to_writer(&mut out, &result)?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_comparison_caps_measures_and_preserves_primary_decision() {
        let table = || Table {
            id: 11,
            fields: ["date", "site", "amount", "cost", "price", "volume"]
                .map(str::to_owned)
                .into(),
            rows: (0..400)
                .map(|i| {
                    vec![
                        if i < 200 { "2026-10-19" } else { "2026-10-26" }.into(),
                        format!("site-{}", i % 3),
                        (i % 31).to_string(),
                        (i % 23).to_string(),
                        (i % 17).to_string(),
                        (i % 19).to_string(),
                    ]
                })
                .collect(),
        };
        let model = Model::load(include_bytes!(
            "../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();
        let comparison = compare_table(table(), &model, None).unwrap();
        let (baseline, _) = process(table(), Some(&model), false).unwrap();
        let measures: Vec<_> = comparison["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["lens"] == "change_investigation")
            .collect();
        assert_eq!(measures.len(), 3);
        assert_eq!(measures[0]["primary"], true);
        assert_eq!(measures[1]["primary"], false);
        assert_eq!(measures[2]["primary"], false);
        assert_ne!(measures[1]["fields"], measures[2]["fields"]);
        assert!(measures.iter().all(|entry| entry["admitted"] == true));
        let winner = &comparison["primary"];
        if baseline["lens"] == "abstain" {
            assert!(winner.is_null());
        } else {
            assert_eq!(winner["lens"], baseline["lens"]);
            assert_eq!(winner["stage"], "above_cutoff");
            assert_eq!(winner["verified"], baseline["verified"]);
            let names = table().fields;
            let chosen: Vec<_> = winner["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|index| &names[index.as_u64().unwrap() as usize])
                .collect();
            assert_eq!(json!(chosen), baseline["fields"]);
        }
        assert!(!comparison.to_string().contains("site-"));
        assert!(!comparison.to_string().contains("volume"));
        assert_eq!(comparison, compare_table(table(), &model, None).unwrap());
    }

    #[test]
    fn training_and_inference_share_validated_pairs() {
        let data = || Table {
            id: 10,
            fields: vec!["a".into(), "b".into()],
            rows: (0..384)
                .map(|i| vec![format!("E{}", i / 3), format!("C{}", i / 3)])
                .collect(),
        };
        let model = Model::load(include_bytes!(
            "../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();
        let paired = compare_table(data(), &model, None).unwrap();
        assert_eq!(paired["primary"]["fields"], json!([0, 1]));
        assert_eq!(paired["primary"]["verified"], true);
        assert_eq!(paired["primary"], paired["expanded"]);
        let (exported, _) = process(data(), None, false).unwrap();
        assert_eq!(exported["examples"][0]["roles"], json!(["a", "b"]));
        assert_eq!(exported["examples"][0]["verified"], true);
        let (actual, _) = process(data(), Some(&model), false).unwrap();
        let (diagnosed, sidecar) = process(data(), Some(&model), true).unwrap();
        assert_eq!(diagnosed, actual);
        let sidecar = sidecar.unwrap();
        assert_eq!(sidecar["selection"]["stage"], "selected");
        assert_eq!(sidecar["selection"]["score_calls"], 1);
        assert_eq!(sidecar["verification_calls"], 1);
        assert_eq!(sidecar["selected_verification"], "passed");
        assert_eq!(sidecar["selection"]["selected_candidate_id"], "link:f0-f1");
        assert_eq!(
            sidecar["verification_attempts"][0]["candidate_id"],
            "link:f0-f1"
        );
        assert!(!sidecar.to_string().contains("E123"));
        assert_eq!(actual["lens"], "entity_link_review");
        assert_eq!(actual["verified"], true);
        let mut malformed = data();
        malformed.rows[0].pop();
        assert!(process(malformed, None, true).is_err());
    }
    #[test]
    fn audit_replays_both_budgets_without_changing_or_exposing_inputs() {
        let mut policy = DeepSetsPolicy::from_json(include_bytes!(
            "../../../services/api-host/models/analysis-deep-sets.json"
        ))
        .unwrap();
        policy
            .install_sampled(include_bytes!(
                "../../../services/api-host/models/analysis-sampled.json"
            ))
            .unwrap();
        let model = policy.sampled().unwrap();
        let mut table = Table {
            id: 7,
            fields: vec!["private_id".into(), "private_token".into()],
            rows: (0..300)
                .map(|i| vec![format!("private-A{}", i / 3), format!("private-B{}", i / 3)])
                .collect(),
        };
        for expected in ["neural_policy", "deterministic_rule"] {
            let base = compare_table(table.clone(), model, None).unwrap();
            assert!(base.get("embedded").is_none());
            let audit = compare_table(table.clone(), model, Some(&policy)).unwrap();
            for key in ["primary", "expanded"] {
                assert_eq!(audit[key], base[key]);
            }
            for key in ["k1", "k3"] {
                assert_eq!(audit["embedded"][key]["producer"], expected);
            }
            assert!(!audit.to_string().contains("private"));
            table.fields.push("private_note".into());
            table.rows = (0..300)
                .map(|i| {
                    vec![
                        format!("private-U{i:04}"),
                        format!("private-T{i:04}"),
                        format!("private-note-{}", i % 5),
                    ]
                })
                .collect();
        }
    }

    #[test]
    fn no_configuration_skips_inference_and_verification() {
        let table = || Table {
            id: 0,
            fields: vec!["a".into()],
            rows: (0..257).map(|i| vec![i.to_string()]).collect(),
        };
        let model = Model::load(include_bytes!(
            "../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();
        let empty = compare_table(table(), &model, None).unwrap();
        assert!(empty["primary"].is_null() && empty["expanded"].is_null());
        assert_eq!(empty["candidates"], json!([]));
        let (encoded, _) = process(table(), None, false).unwrap();
        assert_eq!(encoded, json!({"id":0, "examples":[]}));
        let (decision, diagnostics) = process(table(), Some(&model), true).unwrap();
        assert_eq!(
            decision,
            json!({"id":0,"lens":"abstain","fields":[],"verified":false})
        );
        let diagnostics = diagnostics.unwrap();
        assert_eq!(diagnostics["selection"]["stage"], "no_configuration");
        assert_eq!(diagnostics["selection"]["score_calls"], 0);
        assert_eq!(diagnostics["verification_calls"], 0);
        assert_eq!(diagnostics["selected_verification"], "not_run");
        assert!(diagnostics["selection"]["used_model"].is_null());
    }

    #[test]
    fn a_logit_equal_to_the_cutoff_does_not_execute_verification() {
        let mut weights: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();
        let cutoff = weights["threshold"].clone();
        weights["scorer"]["bias"] = json!([cutoff]);
        for value in weights["scorer"]["weights"][0].as_array_mut().unwrap() {
            *value = json!(0.0);
        }
        for probe in weights["probes"].as_array_mut().unwrap() {
            probe["logit"] = cutoff.clone();
        }
        let model = Model::load(&serde_json::to_vec(&weights).unwrap()).unwrap();
        let data = Table {
            id: 10,
            fields: vec!["a".into(), "b".into()],
            rows: (0..384)
                .map(|i| vec![format!("E{}", i / 3), format!("C{}", i / 3)])
                .collect(),
        };
        let (choice, diagnostics) = process(data, Some(&model), true).unwrap();
        let diagnostics = diagnostics.unwrap();
        let selection = &diagnostics["selection"];
        assert_eq!(choice["lens"], "abstain");
        assert_eq!(selection["stage"], "all_scores_below_threshold");
        assert_eq!(selection["score_calls"], 1);
        assert_eq!(selection["candidates"][0]["candidate_id"], "link:f0-f1");
        assert_eq!(
            selection["candidates"][0]["rejection_stage"],
            "below_cutoff"
        );
        assert!(selection.get("selected_candidate_id").is_none());
        let score = &selection["candidates"][0]["score"];
        assert_eq!(score["logit"], cutoff);
        assert_eq!(score["margin"], 0.0);
        assert_eq!(score["above_threshold"], false);
        assert_eq!(diagnostics["verification_calls"], 0);
        assert_eq!(diagnostics["selected_verification"], "not_run");
    }

    #[test]
    fn k1_flag_matches_baseline_and_k3_shares_enumerator_candidate_ids() {
        let table = || Table {
            id: 21,
            fields: ["date", "site", "amount", "cost", "price", "volume"]
                .map(str::to_owned)
                .into(),
            rows: (0..400)
                .map(|i| {
                    vec![
                        if i < 200 { "2026-10-19" } else { "2026-10-26" }.into(),
                        format!("site-{}", i % 3),
                        (i % 31).to_string(),
                        (i % 23).to_string(),
                        (i % 17).to_string(),
                        (i % 19).to_string(),
                    ]
                })
                .collect(),
        };
        let model = Model::load(include_bytes!(
            "../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();
        let (baseline, baseline_sidecar) = process(table(), Some(&model), true).unwrap();
        let (k1, k1_sidecar) = process_with_options(
            table(),
            Some(&model),
            true,
            recommendation::EnumerationOptions::BASELINE_K1,
        )
        .unwrap();
        assert_eq!(k1, baseline);
        assert_eq!(k1_sidecar, baseline_sidecar);

        let (_, k3_sidecar) = process_with_options(
            table(),
            Some(&model),
            true,
            recommendation::EnumerationOptions::BOUNDED_K3,
        )
        .unwrap();
        let k3_sidecar = k3_sidecar.unwrap();
        let k3_candidates = k3_sidecar["selection"]["candidates"].as_array().unwrap();
        let comparison = compare_table(table(), &model, None).unwrap();
        let compared = comparison["candidates"].as_array().unwrap();
        assert_eq!(k3_candidates.len(), 3);
        assert_eq!(compared.len(), 3);
        let k3_ids: Vec<_> = k3_candidates
            .iter()
            .map(|c| c["candidate_id"].as_str().unwrap())
            .collect();
        let compared_ids: Vec<_> = compared
            .iter()
            .map(|c| c["candidate_id"].as_str().unwrap())
            .collect();
        assert_eq!(k3_ids, compared_ids);

        let (_, encoded_sidecar) = process_with_options(
            table(),
            None,
            true,
            recommendation::EnumerationOptions::BOUNDED_K3,
        )
        .unwrap();
        let encoded_sidecar = encoded_sidecar.unwrap();
        let encoded_ids: Vec<_> = encoded_sidecar["selection"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| candidate["candidate_id"].as_str().unwrap())
            .collect();
        assert_eq!(encoded_ids, k3_ids);

        let mut policy = DeepSetsPolicy::from_json(include_bytes!(
            "../../../services/api-host/models/analysis-deep-sets.json"
        ))
        .unwrap();
        policy
            .install_sampled(include_bytes!(
                "../../../services/api-host/models/analysis-sampled.json"
            ))
            .unwrap();
        let (_, profile, _) = profile_table(table()).unwrap();
        let mut runtime = recommendation::SelectionDiagnostics::default();
        let ranked = recommendation::model_ranked_with_options(
            &profile,
            &policy,
            recommendation::EnumerationOptions::BOUNDED_K3,
            |_| true,
            Some(&mut runtime),
        )
        .unwrap();
        let runtime = serde_json::to_value(runtime).unwrap();
        assert_eq!(runtime["candidates"], k3_sidecar["selection"]["candidates"]);
        for (candidate, comparison) in k3_candidates.iter().zip(compared) {
            assert_eq!(candidate["rejection_stage"], comparison["rejection_stage"]);
        }
        let selected = &k3_sidecar["selection"]["selected_candidate_id"];
        assert_eq!(selected, &runtime["selected_candidate_id"]);
        assert_eq!(
            selected,
            &json!(ranked.map(|(plan, _)| recommendation::candidate_id(&profile, &plan.config)))
        );
        assert_eq!(selected, &comparison["expanded"]["candidate_id"]);
        if let Some(selected) = selected.as_str() {
            let attempt = k3_sidecar["verification_attempts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|attempt| attempt["candidate_id"] == selected)
                .unwrap();
            assert_eq!(k3_sidecar["selected_verification"], attempt["status"]);
        }
    }
}
