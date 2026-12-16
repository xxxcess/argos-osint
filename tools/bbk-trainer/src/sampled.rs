//! The exact Embedded profiler, recipe validation, and sample encoder. The
//! simulator has no database connection and never exports source cells.
#[path = "../../../crates/argos-osint-core/src/storage/analysis/profile/checkpoint.rs"]
mod checkpoint;
#[path = "../../../crates/argos-osint-core/src/storage/analysis/profile/continuation.rs"]
mod continuation;
#[path = "../../../crates/argos-osint-core/src/storage/analysis/digest.rs"]
mod digest;
#[path = "../../../crates/argos-osint-core/src/storage/analysis/profile/eligibility.rs"]
mod eligibility;
#[path = "../../../crates/argos-osint-core/src/storage/analysis/profile/recommendation.rs"]
mod recommendation;

#[path = "dataset_fixture.rs"]
pub(crate) mod dataset_fixture;
#[path = "sampled_stream.rs"]
pub(crate) mod stream;

#[cfg(test)]
#[path = "value_tests.rs"]
mod value_tests;

use std::io;
use std::io::Write;
use std::path::Path;

use anyhow::ensure;
use anyhow::Result;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildConfig;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use rayon::prelude::*;
use serde::Serialize;

use crate::analysis;
use crate::analysis::deep_sets::sampled_policy::Model;
use crate::analysis::deep_sets::sampled_policy::Observation;
use checkpoint::Checkpoint;
use checkpoint::POLICY_VERSION;
use digest::hash;

// The standalone diagnostics command records the same candidates in its sidecar.
fn trace_candidate_selection(_: &Checkpoint, _: &recommendation::SelectionDiagnostics) {}

#[derive(serde::Deserialize, Serialize)]
struct Example {
    input: Observation,
    useful: bool,
}

#[derive(Serialize)]
struct Scenario {
    seed: usize,
    split: &'static str,
    rows: usize,
    shift: &'static str,
    links: &'static str,
    examples: Vec<Example>,
}

const SHIFTS: [&str; 6] = ["within", "mix", "sparse-week", "missing", "gap", "balanced"];
const LINKS: [&str; 4] = ["paired", "disjoint", "unique", "partial"];

// Vary period support, group cardinality, name hints, correlated omissions,
// group composition and the density of corroborated versus spurious links.
// Source seeds are separated before generating rows or selecting the sample.
fn scenario(seed: usize, split: &'static str, export: bool) -> Result<Scenario> {
    let shift = SHIFTS[seed % SHIFTS.len()];
    let links = LINKS[seed / SHIFTS.len() % LINKS.len()];
    let mut state = (seed as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15);
    let mut draw = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize % n
    };
    let count = match draw(32) {
        0 => 4096,
        1 => 4097,
        2 => 257,
        3 if seed.is_multiple_of(7) => 48_000,
        _ => 258 + draw(940),
    };
    let groups = 2 + draw(10);
    let days = 1 + draw(7);
    let level = 5 + draw(300);
    let jump = 2 + draw(45);
    let period = 2 + draw(5);
    let missing = draw(14);
    let later_count = if shift == "sparse-week" {
        1
    } else {
        count * (35 + draw(31)) / 100
    };
    let mut names = [
        "event_time",
        "region",
        "delivery_minutes",
        "supplier_name",
        "contact_domain",
    ];
    if draw(2) == 1 {
        names = ["date", "site", "cost", "vendor_code", "address"];
    }
    let mut dataset = DatasetRef::new(
        DatasetKey::Csv {
            id: format!("sample-{seed}"),
        },
        "Sampled fixture".into(),
        "sampled-v1".into(),
        names.map(str::to_owned).into(),
    );
    dataset.row_count = Some(count as u64);
    let scope = AnalysisScope::new(dataset.key.clone(), dataset.revision.clone());
    let mut profile = Checkpoint::new(scope, &dataset, "offline-profile".into());
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let later = i >= count - later_count;
        let day = if later {
            if shift == "gap" {
                17
            } else {
                10
            }
        } else {
            3
        };
        let group = if shift == "mix" {
            usize::from(draw(10) < if later { 8 } else { 2 })
        } else {
            draw(groups)
        };
        let amount =
            level + 4 * group + draw(12) + if later && shift == "within" { jump } else { 0 };
        let omit = if shift == "missing" {
            later && draw(10) < 3
        } else {
            draw(100) < missing
        };
        let key = if links == "unique" { i } else { i / period };
        let other = match links {
            "paired" => key,
            "partial" if i < count / 3 => key,
            "unique" => i,
            _ => i % count.div_ceil(period),
        };
        let row = AnalysisRow::new(
            format!("csv/{seed}/{i}"),
            vec![
                Some(format!("2026-08-{:02}", day + draw(days))),
                Some(format!("group-{group}")),
                (!omit).then(|| amount.to_string()),
                Some(format!("supplier-{key}")),
                Some(format!("domain-{other}")),
            ],
        );
        profile.joint_sample.observe(&mut profile.columns, &row);
        profile.stored_value_bytes +=
            (row.id.len() + row.values.iter().flatten().map(String::len).sum::<usize>()) as u64;
        rows.push(row);
    }
    profile.rows_profiled = count as u64;
    let mut examples = Vec::new();
    let mut candidates: Vec<_> = recommendation::combined_configs(&profile).collect();
    // Keep the fixed two-attribute proposal for offline supervision, including
    // disjoint negatives the runtime now rejects. Validation only replays actual
    // planner proposals. Both routes still run recipe and publication checks.
    if export {
        candidates.retain(|config| config.lens != Lens::EntityLinkReview);
        if profile.columns[3..].iter().all(|c| c.comparable_block()) {
            let mut scope = profile.scope.clone();
            scope.fields = dataset.fields[3..].to_vec();
            candidates.push(ProductBuildConfig::new(
                scope,
                Lens::EntityLinkReview,
                fleetworks_contracts::analysis::RunMode::Continue,
                profile.job_id.clone(),
            ));
        }
    }
    for config in candidates {
        let Ok(plan) = recommendation::plan(&profile, config)? else {
            continue;
        };
        let input = recommendation::sampled_observation(&profile, &plan).expect("complete sample");
        let useful = verify(&dataset, &rows, &plan.config)?;
        examples.push(Example { input, useful });
    }
    Ok(Scenario {
        seed,
        split,
        rows: count,
        shift,
        links,
        examples,
    })
}

// Train only on decisions with reproducible, published analytical support.
// A link merits review only when both fields corroborate the same pair.
fn verify(dataset: &DatasetRef, rows: &[AnalysisRow], config: &ProductBuildConfig) -> Result<bool> {
    verify_diagnosed(dataset, rows, config, None)
}

#[derive(Default, Serialize)]
struct VerificationDiagnostic {
    first_failing_stage: Option<Stage>,
    missing_support: bool,
    computation_scope: &'static str,
    computed_rows: usize,
    supporting_evidence_rows: usize,
}

fn verify_diagnosed(
    dataset: &DatasetRef,
    rows: &[AnalysisRow],
    config: &ProductBuildConfig,
    mut diagnostics: Option<&mut VerificationDiagnostic>,
) -> Result<bool> {
    let lens = config.lens;
    let scope = &config.scope;
    let window = &rows[..rows.len().min(analysis::MAX_ANALYSIS_ROWS)];
    let full = if lens == Lens::ChangeInvestigation {
        let mut full = analysis::FullSource::new_for_lens(scope, dataset.clone(), lens)
            .map_err(anyhow::Error::msg)?;
        for page in rows.chunks(256) {
            full.observe_page(page).map_err(anyhow::Error::msg)?;
        }
        Some(full)
    } else {
        None
    };
    if let Some(diagnostics) = diagnostics.as_deref_mut() {
        (diagnostics.computation_scope, diagnostics.computed_rows) = if full.is_some() {
            ("full_source", rows.len())
        } else {
            ("bounded_window", window.len())
        };
    }
    let mut findings = Vec::new();
    for stage in Stage::ALL {
        let result = match &full {
            Some(full) => full.run_stage(stage, lens, &findings),
            None => analysis::run_stage(
                stage,
                lens,
                scope,
                dataset,
                window,
                dataset.row_count,
                &findings,
            ),
        };
        if matches!(stage, Stage::Analyze | Stage::Verify | Stage::Publish)
            && result.receipt.status != StageStatus::Complete
        {
            if let Some(diagnostics) = diagnostics {
                diagnostics.first_failing_stage = Some(stage);
            }
            return Ok(false);
        }
        findings.extend(result.findings);
    }
    let support = findings.iter().find(|f| {
        if f.stage != Stage::Analyze {
            return false;
        }
        if lens == Lens::ChangeInvestigation {
            return f.chart.is_some() && f.verification == Verification::Observed;
        }
        let [a, b] = f.evidence.as_slice() else {
            return false;
        };
        f.title == "Highest-ranked candidate"
            && f.verification == Verification::Inferred
            && window
                .iter()
                .find(|r| r.id == *a)
                .zip(window.iter().find(|r| r.id == *b))
                .is_some_and(|(left, right)| {
                    scope.fields.len() >= 2
                        && scope.fields.iter().all(|field| {
                            dataset
                                .fields
                                .iter()
                                .position(|f| f == field)
                                .is_some_and(|i| {
                                    left.values[i]
                                        .as_deref()
                                        .zip(right.values[i].as_deref())
                                        .is_some_and(|(a, b)| {
                                            !a.trim().is_empty()
                                                && a.trim().to_lowercase()
                                                    == b.trim().to_lowercase()
                                        })
                                })
                        })
                })
    });
    if let Some(diagnostics) = diagnostics {
        diagnostics.missing_support = support.is_none();
        diagnostics.supporting_evidence_rows = support.map_or(0, |finding| finding.evidence.len());
    }
    Ok(support.is_some())
}

fn choice<'a>(model: &Model, examples: &'a [Example]) -> Option<&'a Example> {
    examples
        .iter()
        .filter_map(|ex| model.rank(&ex.input).map(|score| (score, ex)))
        .reduce(|a, b| if b.0 > a.0 { b } else { a })
        .map(|(_, example)| example)
}

pub(crate) fn run(validate: Option<&Path>) -> Result<()> {
    let model = validate
        .map(|path| Model::load(&std::fs::read(path)?))
        .transpose()?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut evaluated = 0;
    let mut useful = [0; 2];
    let mut unsupported = 0;
    for (split, start, count) in [
        ("train", 0, 2160),
        ("calibration", 10_000, 240),
        ("held_out", 20_000, 480),
    ] {
        if model.is_some() && split != "held_out" {
            continue;
        }
        for first in (start..start + count).step_by(24) {
            let cases = (first..first + 24)
                .into_par_iter()
                .map(|seed| scenario(seed, split, model.is_none()))
                .collect::<Result<Vec<_>>>()?;
            for case in cases {
                if let Some(model) = &model {
                    evaluated += 1;
                    if let Some(best) = choice(model, &case.examples) {
                        if best.useful {
                            useful
                                [usize::from(best.input.fields.lens == Lens::EntityLinkReview)] +=
                                1;
                        } else {
                            unsupported += 1;
                        }
                    }
                } else {
                    serde_json::to_writer(&mut out, &case)?;
                    writeln!(out)?;
                }
            }
        }
    }
    if let Some(model) = model {
        writeln!(
            out,
            "{evaluated} held-out scenarios, useful choices {useful:?}, unsupported {unsupported}"
        )?;
        ensure!(
            model.replay_matches(evaluated, useful, unsupported),
            "sampled replay disagrees with the qualified checkpoint"
        );
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::deep_sets::DeepSetsPolicy;
    const SAMPLED: &[u8] =
        include_bytes!("../../../services/api-host/models/analysis-sampled.json");

    fn base() -> DeepSetsPolicy {
        DeepSetsPolicy::from_json(include_bytes!(
            "../../../services/api-host/models/analysis-deep-sets.json"
        ))
        .unwrap()
    }

    fn delivery(count: u64) -> Checkpoint {
        let data = DatasetRef::new(
            DatasetKey::Csv {
                id: "delivery".to_owned(),
            },
            "Deliveries".to_owned(),
            "r1".to_owned(),
            ["event_time", "region", "delivery_minutes", "carrier"]
                .map(str::to_owned)
                .into(),
        );
        let scope = AnalysisScope::new(data.key.clone(), data.revision.clone());
        let mut profile = Checkpoint::new(scope, &data, "profile".to_owned());
        for i in 0..count {
            let row = AnalysisRow::new(
                i.to_string(),
                vec![
                    Some(
                        if i < count / 2 {
                            "2026-08-17"
                        } else {
                            "2026-08-24"
                        }
                        .to_owned(),
                    ),
                    Some(format!("district-{}", i % 4)),
                    Some((20 + i % 53).to_string()),
                    Some(format!("service-{}", i % 2)),
                ],
            );
            profile.joint_sample.observe(&mut profile.columns, &row);
        }
        profile.rows_profiled = count;
        profile.total_rows = Some(count);
        profile
    }

    #[test]
    fn learned_admission_survives_sample_and_window_boundaries() {
        let mut policy = base();
        policy.install_sampled(SAMPLED).unwrap();
        for count in [255, 256, 257, 4096, 4097, 48_000] {
            let profile = delivery(count);
            let scope = profile.scope.clone();
            let (plan, receipt) = continuation::select_exploration(
                profile,
                &scope,
                "Delivery".to_owned(),
                Some(&policy),
                crate::analysis::ProposalLimit::One,
                None,
            )
            .unwrap()
            .unwrap();
            assert_eq!(plan.coverage.source_rows, count);
            assert_eq!(plan.coverage.evaluated_rows, count.min(256));
            assert_eq!(receipt.rows_profiled, count);
            if count > 256 {
                assert_eq!(plan.config.lens, Lens::ChangeInvestigation);
                assert!(
                    receipt.policy_version.starts_with("deep-sets-sample-v1:"),
                    "{count} {receipt:?}"
                );
                assert!(receipt.selection_reason.contains("256-row sample"));
            } else {
                assert!(!receipt.policy_version.starts_with("deep-sets-sample-v1:"));
            }
        }
    }

    #[test]
    fn sampled_admission_fails_closed_on_mismatched_provenance_or_scope() {
        let mut policy = base();
        let mut artifact: serde_json::Value = serde_json::from_slice(SAMPLED).unwrap();
        for (key, invalid) in [
            ("schema", serde_json::json!("old")),
            ("unsupported", serde_json::json!(1)),
            ("sample_rows", serde_json::json!(255)),
        ] {
            let old = artifact[key].take();
            artifact[key] = invalid;
            assert!(policy
                .install_sampled(&serde_json::to_vec(&artifact).unwrap())
                .is_err());
            artifact[key] = old;
        }
        let mut profile = delivery(257);
        let rank = |p: &Checkpoint, model: &DeepSetsPolicy| {
            recommendation::model_ranked(p, model, |_| true).unwrap()
        };
        assert!(rank(&profile, &policy).is_none());
        policy.install_sampled(SAMPLED).unwrap();
        assert!(rank(&profile, &policy).is_some());
        assert!(recommendation::model_ranked(&profile, &policy, |_| false)
            .unwrap()
            .is_none());
        profile.total_rows = Some(299);
        assert!(rank(&profile, &policy).is_none());
        profile.total_rows = Some(257);
        profile.columns[0].recent_weeks = None;
        assert!(rank(&profile, &policy).is_none());
        profile.joint_sample = Default::default();
        assert!(rank(&profile, &policy).is_none());
    }
}
