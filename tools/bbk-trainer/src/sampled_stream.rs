//! Offline JSONL bridge. Ground truth and partition metadata never enter
//! the profile. Each process retains only the current table and its sample.
use std::collections::BTreeSet;
use std::io::{self, BufRead, Write};
use std::path::Path;

use anyhow::{ensure, Result};
use fleetworks_contracts::analysis::{
    AnalysisRow, AnalysisScope, DatasetKey, DatasetRef, Lens, MAX_ANALYSIS_FIELDS,
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{recommendation, verify, Checkpoint, Model};
use crate::analysis::deep_sets::{DeepSetsPolicy, MAX_ARTIFACT_BYTES};

#[derive(Deserialize)]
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
            && useful.iter().sum::<usize>() * 10 >= 7 * available,
        "synthetic corpus or sampled qualification mismatch"
    );
    Ok(())
}

fn process(table: Table, model: Option<&Model>) -> Result<serde_json::Value> {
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
    let mut examples = Vec::new();
    let mut choice = json!({"id":id, "lens":"abstain", "fields":[], "verified":false});
    let mut best = f32::NEG_INFINITY;
    for config in recommendation::combined_configs(&profile) {
        let Ok(plan) = recommendation::plan(&profile, config)? else {
            continue;
        };
        let observation = if model.is_none_or(Model::uses_evidence) {
            recommendation::enriched_observation(&profile, &plan)
        } else {
            recommendation::sampled_observation(&profile, &plan)
        };
        let Some(input) = observation else {
            continue;
        };
        let scope = &plan.config.scope;
        if let Some(policy) = model {
            if let Some(score) = policy.rank(&input).filter(|score| *score > best) {
                best = score;
                choice = json!({"id":id, "lens":plan.config.lens,"fields":scope.fields,
                    "verified":verify(&data,&source,&plan.config)?});
            }
        } else {
            let roles = if plan.config.lens == Lens::ChangeInvestigation {
                json!([scope.order_field, scope.group_field, scope.target_field])
            } else {
                json!(scope.fields)
            };
            examples.push(json!({"input":input, "roles":roles, "verified":verify(&data,&source,&plan.config)?}));
        }
    }
    Ok(if model.is_some() {
        choice
    } else {
        json!({"id":id,"examples":examples})
    })
}

pub(crate) fn stream(path: Option<&Path>) -> Result<()> {
    let policy = path.map(load).transpose()?;
    let model = policy.as_ref().and_then(DeepSetsPolicy::sampled);
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let result = process(serde_json::from_str(&line?)?, model)?;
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
        let exported = process(data(), None).unwrap();
        assert_eq!(exported["examples"][0]["roles"], json!(["a", "b"]));
        assert_eq!(exported["examples"][0]["verified"], true);
        let actual = process(data(), Some(&model)).unwrap();
        assert_eq!(actual["lens"], "entity_link_review");
        assert_eq!(actual["verified"], true);
        let mut malformed = data();
        malformed.rows[0].pop();
        assert!(process(malformed, None).is_err());
    }
}
