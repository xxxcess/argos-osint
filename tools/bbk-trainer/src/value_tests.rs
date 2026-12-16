//! Exercise the production profiler, candidate validation and installed scorer together.
use crate::analysis::deep_sets::DeepSetsPolicy;

use super::continuation;
use super::recommendation;
use super::verify;
use super::AnalysisRow;
use super::AnalysisScope;
use super::Checkpoint;
use super::DatasetKey;
use super::DatasetRef;
use super::Lens;

fn fixture(
    headers: &[&str],
    count: usize,
    values: impl Fn(usize) -> Vec<Option<String>>,
) -> (Checkpoint, DatasetRef, Vec<AnalysisRow>) {
    let mut data = DatasetRef::new(
        DatasetKey::Csv {
            id: "fields".into(),
        },
        "Field evidence".into(),
        "r1".into(),
        headers.iter().map(|&s| s.to_owned()).collect(),
    );
    data.row_count = Some(count as u64);
    let scope = AnalysisScope::new(data.key.clone(), data.revision.clone());
    let mut profile = Checkpoint::new(scope, &data, "profile".into());
    let mut rows = Vec::new();
    for i in 0..count {
        let row = AnalysisRow::new((i + 1).to_string(), values(i));
        assert_eq!(row.values.len(), headers.len());
        profile.joint_sample.observe(&mut profile.columns, &row);
        profile.stored_value_bytes +=
            (row.id.len() + row.values.iter().flatten().map(String::len).sum::<usize>()) as u64;
        profile.rows_profiled += 1;
        rows.push(row);
    }
    (profile, data, rows)
}

fn link_fields(profile: &Checkpoint) -> Option<Vec<String>> {
    let config = recommendation::combined_configs(profile)
        .find(|config| config.lens == Lens::EntityLinkReview)?;
    let plan = recommendation::plan(profile, config).unwrap().unwrap();
    let mut fields = plan.config.scope.fields;
    fields.sort();
    Some(fields)
}

#[test]
fn corroborated_pairs_survive_renaming_and_reordering_through_publication() {
    let mut policy = DeepSetsPolicy::from_json(include_bytes!(
        "../../../services/api-host/models/analysis-deep-sets.json"
    ))
    .unwrap();
    policy
        .install_sampled(include_bytes!(
            "../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();

    for count in [257, 384] {
        for (left, right, swap) in [
            ("supplier_name", "contact_domain", false),
            ("f017", "f002", false),
            ("f002", "f017", true),
            ("機器", "référence", false),
        ] {
            let (profile, data, rows) = fixture(&["a", "b", "c", left, right], count, |i| {
                let mut values = vec![
                    Some(i.to_string()),
                    Some(format!("G{}", i % 3)),
                    Some(format!("{}.25", i % 13)),
                    Some(format!("E{}", i / 3)),
                    Some(format!("C{}", i / 3)),
                ];
                if swap {
                    values.swap(3, 4);
                }
                values
            });
            let scope = profile.scope.clone();
            let (plan, receipt) = continuation::select_exploration(
                profile,
                &scope,
                "Field evidence".into(),
                Some(&policy),
                crate::analysis::ProposalLimit::One,
                None,
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                plan.config.lens,
                Lens::EntityLinkReview,
                "{left}, {right}, {count}"
            );
            assert!(receipt.policy_version.starts_with("deep-sets-sample-v1:"));
            let fields = &plan.config.scope.fields;
            assert_eq!(fields.len(), 2);
            assert!(fields.iter().any(|s| s == left) && fields.iter().any(|s| s == right));
            assert!(verify(&data, &rows, &plan.config).unwrap());
        }
    }
}

#[test]
fn reversing_arrival_order_keeps_the_same_joint_sample_with_stable_ids() {
    let count = 384;
    let headers = ["entity", "credential"];
    let values = |i| vec![Some(format!("E{}", i / 4)), Some(format!("C{}", i / 4))];
    let (original, data, rows) = fixture(&headers, count, values);
    let mut reordered = Checkpoint::new(original.scope.clone(), &data, "profile".into());
    for row in rows.iter().rev() {
        reordered.joint_sample.observe(&mut reordered.columns, row);
        reordered.rows_profiled += 1;
        reordered.stored_value_bytes +=
            (row.id.len() + row.values.iter().flatten().map(String::len).sum::<usize>()) as u64;
    }
    let (reassigned, _, _) = fixture(&headers, count, |i| values(count - 1 - i));
    let sample = |profile: &Checkpoint| serde_json::to_value(&profile.joint_sample).unwrap();
    assert_eq!(sample(&original), sample(&reordered));
    assert_ne!(sample(&original), sample(&reassigned));
    let observation = |profile: &Checkpoint| {
        let config = recommendation::link_config(profile).unwrap();
        let plan = recommendation::plan(profile, config).unwrap().unwrap();
        serde_json::to_value(recommendation::enriched_observation(profile, &plan).unwrap()).unwrap()
    };
    assert_eq!(observation(&original), observation(&reordered));
}

#[test]
fn informative_pair_outranks_wide_named_decoys() {
    let mut names: Vec<_> = (0..62).map(|i| format!("vendor_code_{i}")).collect();
    names.extend(["x".to_owned(), "y".to_owned()]);
    let headers: Vec<_> = names.iter().map(String::as_str).collect();
    let (profile, _, _) = fixture(&headers, 384, |i| {
        // Each decoy recurs, but no pair of decoys repeats on the same two rows.
        let mut values: Vec<_> = (0..62)
            .map(|j| Some(format!("D{j}-{}", i % (128 + j))))
            .collect();
        values.push(Some(format!("E{}", i / 3)));
        values.push(Some(format!("C{}", i / 3)));
        values
    });
    assert_eq!(link_fields(&profile).unwrap(), ["x", "y"]);
}

#[test]
fn unsupported_pairs_do_not_become_automatic_link_candidates() {
    for (case, count) in [
        ("conflict", 384),
        ("independent cycles", 384),
        ("same column twice", 384),
        ("only one varying field", 384),
        ("two categories", 24),
        ("missing overlap", 384),
        ("decimal measures", 384),
    ] {
        let (profile, _, _) = fixture(&["x", "y"], count, |i| {
            let key = i / 3;
            let (a, b) = match case {
                "conflict" => (format!("E{key}"), format!("C{i}")),
                "independent cycles" => (format!("E{key}"), format!("C{}", i % 128)),
                "same column twice" => (format!("E{key}"), format!("E{key}")),
                "only one varying field" => (format!("E{key}"), "constant".into()),
                "two categories" => (format!("G{}", i % 2), format!("S{}", i % 2)),
                "missing overlap" => {
                    return vec![
                        (i < count / 2).then(|| format!("E{key}")),
                        (i >= count / 2).then(|| format!("C{key}")),
                    ]
                }
                "decimal measures" => (format!("{key}.25"), format!("{key}.75")),
                _ => unreachable!(),
            };
            vec![Some(a), Some(b)]
        });
        assert_eq!(link_fields(&profile), None, "{case}");
    }
}

#[test]
fn recurring_integer_key_can_be_corroborated_by_text() {
    let (profile, _, _) = fixture(&["f01", "f02"], 384, |i| {
        vec![
            Some((100_000 + i / 3).to_string()),
            Some(format!("C{}", i / 3)),
        ]
    });
    assert_eq!(link_fields(&profile).unwrap(), ["f01", "f02"]);
}

#[test]
fn temporal_and_numeric_roles_resist_opaque_identifiers_and_binary_outcomes() {
    let (profile, _, _) = fixture(&["a", "b", "c", "d", "e"], 384, |i| {
        vec![
            Some(i.to_string()),
            Some((i % 2).to_string()),
            Some(if i < 192 { "2026-08-03" } else { "2026-08-10" }.into()),
            Some(format!("area-{}", i % 3)),
            Some(format!("{}.25", i % 19)),
        ]
    });
    let config = recommendation::combined_configs(&profile)
        .find(|c| c.lens == Lens::ChangeInvestigation)
        .unwrap();
    assert_eq!(config.scope.order_field.as_deref(), Some("c"));
    assert_eq!(config.scope.group_field.as_deref(), Some("d"));
    assert_eq!(config.scope.target_field.as_deref(), Some("e"));
    let products = recommendation::profile_products(&profile, true);
    let change = products
        .iter()
        .find(|p| p.lens == Lens::ChangeInvestigation)
        .unwrap();
    assert_eq!(change.measure_field, config.scope.target_field);
    assert_eq!(change.group_field, config.scope.group_field);
}

#[test]
fn overlapping_batches_and_durations_are_not_independent_identifiers() {
    for size in [2, 3, 4, 5] {
        let (profile, _, _) = fixture(&["vendor", "supplier", "code", "domain"], 384, |i| {
            vec![
                Some(format!("A{}", i / size)),
                Some(format!("B{}", i / (2 * size))),
                Some(format!("PT{}M", i / size)),
                Some(format!("PT{}S", i / size)),
            ]
        });
        assert!(link_fields(&profile).is_none());
    }
}

#[test]
fn product_and_plan_share_a_pair_with_real_joint_coverage() {
    let (profile, _, _) = fixture(&["region", "masked", "ref"], 200, |i| {
        vec![
            Some(format!("district-{}", i % 3)),
            (i >= 10).then(|| format!("E{}", i / 3)),
            (i < 190).then(|| format!("C{}", i / 3)),
        ]
    });
    let products = recommendation::profile_products(&profile, true);
    let link = products
        .iter()
        .find(|p| p.lens == Lens::EntityLinkReview)
        .unwrap();
    let config = recommendation::link_config(&profile).unwrap();
    assert_eq!(link.fields, config.scope.fields);
    let plan = recommendation::plan(&profile, config).unwrap().unwrap();
    assert_eq!(plan.coverage.eligible_rows, 180);
    assert_eq!(plan.coverage.evaluated_rows, 200);
}

#[test]
fn operational_metadata_alone_cannot_corroborate_an_entity() {
    for header in ["batch_id", "Lot", "release", "version"] {
        let (profile, _, _) = fixture(&["name", header, "account"], 384, |i| {
            vec![
                Some(format!("E{}", i / 4)),
                Some(format!("A{}", i / 4)),
                Some(format!("C{i}")),
            ]
        });
        assert!(link_fields(&profile).is_none());
    }
    let (profile, _, _) = fixture(&["x", "y"], 384, |i| {
        vec![Some(format!("E{}", i / 4)), Some(format!("v1.{}", i / 4))]
    });
    assert!(link_fields(&profile).is_none());
}

#[test]
fn change_prefers_well_supported_recent_weeks_over_a_named_sparse_date() {
    let (profile, _, _) = fixture(&["date", "a", "b", "c"], 384, |i| {
        vec![
            Some(if i < 383 { "2026-08-03" } else { "2026-08-10" }.into()),
            Some(if i < 192 { "2026-08-03" } else { "2026-08-10" }.into()),
            Some(format!("area-{}", i % 3)),
            Some(format!("{}.25", i % 19)),
        ]
    });
    let config = recommendation::combined_configs(&profile)
        .find(|c| c.lens == Lens::ChangeInvestigation)
        .unwrap();
    assert_eq!(config.scope.order_field.as_deref(), Some("a"));
}

#[test]
fn role_evidence_is_symmetric_for_links_and_flags_scaled_measures() {
    let (profile, _, _) = fixture(&["a", "b"], 384, |i| {
        vec![Some(format!("E{}", i / 3)), Some(format!("C{}", i / 3))]
    });
    let mut config = recommendation::link_config(&profile).unwrap();
    let first = recommendation::plan(&profile, config.clone())
        .unwrap()
        .unwrap();
    config.scope.fields.reverse();
    let second = recommendation::plan(&profile, config).unwrap().unwrap();
    let extra = |plan| {
        recommendation::enriched_observation(&profile, plan)
            .unwrap()
            .evidence
            .unwrap()
    };
    assert_eq!(extra(&first), extra(&second));
    assert_eq!(extra(&first)[0], 1.);
    assert_eq!(extra(&first)[3], 1.);
    for copy in [false, true] {
        let (profile, _, _) = fixture(&["date", "group", "amount", "other"], 384, |i| {
            let n = i % 13;
            vec![
                Some(if i < 192 { "2026-08-03" } else { "2026-08-10" }.into()),
                Some(format!("G{}", i % 3)),
                Some(format!("{n}.25")),
                Some(format!("{}.5", if copy { 2 * n } else { i % 11 })),
            ]
        });
        let config = recommendation::combined_configs(&profile)
            .find(|c| c.lens == Lens::ChangeInvestigation)
            .unwrap();
        let plan = recommendation::plan(&profile, config).unwrap().unwrap();
        let obs = recommendation::enriched_observation(&profile, &plan).unwrap();
        assert_eq!(obs.evidence.unwrap()[7], f32::from(copy));
    }
}

#[test]
fn second_generation_requires_role_evidence_and_replays_probes() {
    use crate::analysis::deep_sets::sampled_policy::Model;
    // Give the compatible legacy fixture zero extra weights so the expected
    // logits are known independently of the new training process.
    let mut model: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../services/api-host/models/analysis-sampled.json"
    ))
    .unwrap();
    model["schema"] = "profile-bottom-k-v2".into();
    model["training_cases"] = 80_000.into();
    model["held_out_cases"] = 10_000.into();
    model["available"] = 400.into();
    model["link_threshold"] = 1.into();
    for row in model["hidden"]["weights"].as_array_mut().unwrap() {
        row.as_array_mut()
            .unwrap()
            .extend(vec![serde_json::json!(0.0); 8]);
    }
    let load = |value: &serde_json::Value| Model::load(&serde_json::to_vec(value).unwrap());
    assert!(load(&model).is_err());
    for probe in model["probes"].as_array_mut().unwrap() {
        probe["observation"]["evidence"] = serde_json::json!([0, 0, 0, 0, 0, 0, 0, 0]);
    }
    assert!(load(&model).unwrap().uses_evidence());
    model["probes"][0]["observation"]["evidence"][2] = 2.into();
    assert!(load(&model).is_err());
}
