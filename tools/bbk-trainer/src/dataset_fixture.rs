//! Synthetic decision episodes with independent, production-checked lens labels.

use std::collections::BTreeMap;
use std::io::{self, BufWriter, Write};

use anyhow::{ensure, Result};
use chrono::{Days, NaiveDate};
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use serde::Serialize;

use crate::analysis;
use crate::analysis::deep_sets;
use crate::analysis::deep_sets::CandidateSet;

// Use the production column sketches with the same hashed counters and bounds.
#[allow(dead_code)]
#[path = "../../../crates/argos-osint-core/src/storage/analysis/profile/eligibility.rs"]
mod profile_eligibility;
use profile_eligibility::ColumnFacts;

const FIELDS: [&str; 8] = [
    "event_date",
    "region",
    "entity_code",
    "entity_site",
    "amount",
    "sequence",
    "outcome",
    "signal",
];
const BLOCKS: usize = 8;
const LENSES: [Lens; 3] = [
    Lens::ChangeInvestigation,
    Lens::EntityLinkReview,
    Lens::ModelReadiness,
];
const DAY_MICROS: f64 = 86_400_000_000.0;

#[derive(Clone, Copy)]
enum Case {
    MatchedWeeks,
    CompositionShift,
    WeekGap,
    MissingMeasures,
    SharedAttributes,
    DisjointOverlap,
    UniqueAttributes,
    BroadAttribute,
    HeldOutBaseline,
    MissingHoldoutClass,
    TargetCopy,
    SingleLabel,
}

impl Case {
    const STANDARD: [Self; 9] = [
        Self::MatchedWeeks,
        Self::WeekGap,
        Self::MissingMeasures,
        Self::SharedAttributes,
        Self::UniqueAttributes,
        Self::BroadAttribute,
        Self::HeldOutBaseline,
        Self::TargetCopy,
        Self::SingleLabel,
    ];

    const CHALLENGES: [Self; 3] = [
        Self::CompositionShift,
        Self::DisjointOverlap,
        Self::MissingHoldoutClass,
    ];

    fn family(self) -> &'static str {
        match self {
            Self::MatchedWeeks | Self::CompositionShift | Self::WeekGap | Self::MissingMeasures => {
                "change"
            }
            Self::SharedAttributes
            | Self::DisjointOverlap
            | Self::UniqueAttributes
            | Self::BroadAttribute => "links",
            Self::HeldOutBaseline
            | Self::MissingHoldoutClass
            | Self::TargetCopy
            | Self::SingleLabel => "readiness",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::MatchedWeeks => "matched-weeks",
            Self::CompositionShift => "composition-shift",
            Self::WeekGap => "week-gap",
            Self::MissingMeasures => "missing-measures",
            Self::SharedAttributes => "shared-attributes",
            Self::DisjointOverlap => "disjoint-overlap",
            Self::UniqueAttributes => "unique-attributes",
            Self::BroadAttribute => "broad-attribute",
            Self::HeldOutBaseline => "held-out-baseline",
            Self::MissingHoldoutClass => "missing-holdout-class",
            Self::TargetCopy => "target-copy",
            Self::SingleLabel => "single-label",
        }
    }

    fn gold(self) -> Option<Lens> {
        match self {
            Self::MatchedWeeks | Self::CompositionShift => Some(Lens::ChangeInvestigation),
            Self::SharedAttributes => Some(Lens::EntityLinkReview),
            Self::HeldOutBaseline => Some(Lens::ModelReadiness),
            _ => None,
        }
    }
}

#[derive(Serialize)]
struct Episode {
    version: u8,
    fixture_id: String,
    family: &'static str,
    variant: &'static str,
    split: &'static str,
    allowed_lenses: [Lens; LENSES.len()],
    expected_lenses: Vec<Lens>,
    verified_lenses: Vec<Lens>,
    observations: Vec<Observation>,
    receipts: Vec<Receipt>,
}

#[derive(Serialize)]
struct Receipt {
    lens: Lens,
    analyzed: StageStatus,
    verified: StageStatus,
    published: StageStatus,
    rows_read: u64,
    findings: Vec<ReceiptFinding>,
    reason: Option<String>,
}

#[derive(Serialize)]
struct ReceiptFinding {
    title: String,
    verification: Verification,
    denominator: Option<u64>,
    evidence_rows: usize,
}

#[derive(Serialize)]
struct Observation {
    rows: usize,
    ordered: bool,
    series: [[f32; 4]; BLOCKS],
    nodes: Vec<[f32; 12]>,
    edges: Vec<Edge>,
    candidate_sets: [CandidateSet; LENSES.len()],
}

#[derive(Serialize)]
struct Edge {
    source: usize,
    target: usize,
    kind: &'static str,
}

pub(crate) fn write_fixtures() -> Result<()> {
    let mut output = BufWriter::new(io::stdout().lock());
    for (split, seeds, challenges) in [
        ("train", 0..30, &[][..]),
        ("held_out", 1_000..1_012, &Case::CHALLENGES[..]),
    ] {
        for seed in seeds {
            for case in Case::STANDARD.into_iter().chain(challenges.iter().copied()) {
                let episode = episode(split, seed, case)?;
                serde_json::to_writer(&mut output, &episode)?;
                output.write_all(b"\n")?;
            }
        }
    }
    output.flush()?;
    Ok(())
}

fn episode(split: &'static str, seed: u64, case: Case) -> Result<Episode> {
    let fixture_id = format!("{}-{seed}", case.id());
    let rows = source_rows(seed, case);
    ensure!(
        rows.windows(2).all(|pair| {
            let dates = value(&pair[0], 0)
                .and_then(analysis::date_time)
                .zip(value(&pair[1], 0).and_then(analysis::date_time));
            dates.is_some_and(|(before, after)| before <= after)
        }),
        "{fixture_id} must have a nondecreasing UTC date order"
    );
    let mut dataset = DatasetRef::new(
        DatasetKey::Csv {
            id: fixture_id.clone(),
        },
        "Synthetic observations".to_owned(),
        "fixture-v1".to_owned(),
        FIELDS.map(str::to_owned).to_vec(),
    );
    dataset.row_count = Some(rows.len() as u64);
    let observations = [rows.len() / 3, 2 * rows.len() / 3, rows.len()]
        .into_iter()
        .map(|end| observe(&rows[..end]))
        .collect();
    let mut verified_lenses = Vec::new();
    let mut receipts = Vec::new();
    for lens in LENSES {
        let (receipt, supported) = execute(lens, &dataset, &rows, case);
        if supported {
            verified_lenses.push(lens);
        }
        receipts.push(receipt);
    }
    let expected_lenses: Vec<_> = case.gold().into_iter().collect();
    ensure!(
        verified_lenses == expected_lenses,
        "{fixture_id} expected {expected_lenses:?}, production supported {verified_lenses:?}"
    );
    Ok(Episode {
        version: 1,
        fixture_id,
        family: case.family(),
        variant: case.id(),
        split,
        allowed_lenses: LENSES,
        expected_lenses,
        verified_lenses,
        observations,
        receipts,
    })
}

fn source_rows(seed: u64, case: Case) -> Vec<AnalysisRow> {
    let count = 60 + seed as usize % 25;
    let origin = NaiveDate::from_ymd_opt(2026, 8, 3).expect("known Monday");
    let start = origin + Days::new(7 * (seed % 13));
    (0..count)
        .map(|index| {
            let later = index >= count / 2;
            let week = if later {
                match case {
                    Case::MatchedWeeks | Case::CompositionShift | Case::MissingMeasures => 7,
                    Case::WeekGap => 14,
                    _ => 0,
                }
            } else {
                0
            };
            let day = (7 * index / count + week) as u64;
            let offset = seed as usize % 19;
            let (group, amount) = if matches!(case, Case::CompositionShift) {
                // Cohort averages stay fixed. Only their proportions change across weeks.
                if index % 5 < if later { 4 } else { 1 } {
                    ('A', 80 + offset)
                } else {
                    ('B', 20 + offset)
                }
            } else {
                let group = ['A', 'B', 'C', 'D'][(index + usize::from(later) + offset) % 4];
                (
                    group,
                    30 + offset + index % 6 + usize::from(later) * (8 + offset),
                )
            };
            let amount = if matches!(case, Case::MissingMeasures) && later && index + 1 < count {
                String::new()
            } else {
                amount.to_string()
            };
            let entity = match case {
                Case::SharedAttributes if index == count / 2 => count / 2 - 1,
                Case::DisjointOverlap if index == 1 => 0,
                Case::BroadAttribute => 0,
                _ => index,
            };
            let code = format!("entity-{seed}-{entity}");
            // Both columns appear to corroborate records in aggregate. Their repeated
            // values occur on different pairs, so no pair has two shared attributes.
            let site = match case {
                Case::DisjointOverlap => {
                    if index == 3 {
                        2
                    } else {
                        index
                    }
                }
                _ => entity,
            };
            let site = format!("site-{site}-{}", seed % 23);
            let outcome = match case {
                Case::SingleLabel => "clear",
                Case::MissingHoldoutClass if index >= count * 4 / 5 => "clear",
                Case::HeldOutBaseline | Case::TargetCopy | Case::MissingHoldoutClass
                    if (index + offset).is_multiple_of(2) =>
                {
                    "clear"
                }
                Case::HeldOutBaseline | Case::TargetCopy | Case::MissingHoldoutClass => "late",
                _ => "",
            };
            let signal = if matches!(case, Case::TargetCopy) {
                outcome.to_owned()
            } else {
                ((17 * index + offset * 7) % 97).to_string()
            };
            let values = [
                (start + Days::new(day)).to_string(),
                group.to_string(),
                code,
                site,
                amount,
                (index + offset).to_string(),
                outcome.to_owned(),
                signal,
            ];
            AnalysisRow::new(
                format!("csv/{index}"),
                values
                    .into_iter()
                    .map(|value| (!value.is_empty()).then_some(value))
                    .collect(),
            )
        })
        .collect()
}

fn execute(lens: Lens, dataset: &DatasetRef, rows: &[AnalysisRow], case: Case) -> (Receipt, bool) {
    let mut scope = AnalysisScope::new(dataset.key.clone(), dataset.revision.clone());
    match lens {
        Lens::ChangeInvestigation => {
            scope.order_field = Some(FIELDS[0].to_owned());
            scope.group_field = Some(FIELDS[1].to_owned());
            scope.target_field = Some(FIELDS[4].to_owned());
        }
        Lens::EntityLinkReview => {
            scope.fields = FIELDS[2..4].iter().map(|name| (*name).to_owned()).collect();
        }
        Lens::ModelReadiness => {
            scope.order_field = Some(FIELDS[5].to_owned());
            scope.target_field = Some(FIELDS[6].to_owned());
            scope.fields = [FIELDS[5], FIELDS[7]].map(str::to_owned).to_vec();
        }
        _ => unreachable!("fixture has exactly three recipes"),
    }
    let mut findings: Vec<Finding> = Vec::new();
    let mut analyzed = StageStatus::Pending;
    let mut verified = StageStatus::Pending;
    let mut published = StageStatus::Pending;
    let mut reason = None;
    for stage in Stage::ALL {
        let output = analysis::run_stage(
            stage,
            lens,
            &scope,
            dataset,
            rows,
            dataset.row_count,
            &findings,
        );
        match stage {
            Stage::Analyze => {
                analyzed = output.receipt.status;
                reason = output.receipt.detail;
            }
            Stage::Verify => verified = output.receipt.status,
            Stage::Publish => published = output.receipt.status,
            _ => {}
        }
        findings.extend(output.findings);
    }
    let has_useful_result = findings.iter().any(|finding| {
        finding.stage == Stage::Analyze
            && match lens {
                Lens::ChangeInvestigation => {
                    finding.chart.is_some()
                        && finding.verification == Verification::Observed
                        && (!matches!(case, Case::CompositionShift) || confirms_mix(finding))
                }
                Lens::EntityLinkReview => {
                    finding.title == "Highest-ranked candidate"
                        && finding.verification == Verification::Inferred
                        && corroborated_pair(finding, rows)
                }
                // Target coverage can publish even when a held-out baseline is unavailable.
                Lens::ModelReadiness => {
                    finding.title == "Held-out majority baseline" && finding.chart.is_some()
                }
                _ => false,
            }
    });
    let supported = has_useful_result
        && [analyzed, verified, published]
            .into_iter()
            .all(|status| status == StageStatus::Complete);
    if !supported && reason.is_none() {
        reason = findings
            .iter()
            .find(|finding| {
                finding.stage == Stage::Analyze && finding.verification == Verification::Unsupported
            })
            .map(|finding| finding.detail.clone());
    }
    let findings = findings
        .into_iter()
        .filter(|finding| {
            matches!(
                finding.stage,
                Stage::Analyze | Stage::Verify | Stage::Publish
            )
        })
        .map(|finding| ReceiptFinding {
            title: finding.title,
            verification: finding.verification,
            denominator: finding.denominator,
            evidence_rows: finding.evidence.len(),
        })
        .collect();
    (
        Receipt {
            lens,
            analyzed,
            verified,
            published,
            rows_read: rows.len() as u64,
            findings,
            reason,
        },
        supported,
    )
}

fn confirms_mix(finding: &Finding) -> bool {
    let Some(FindingData::Table { rows, .. }) = &finding.data else {
        return false;
    };
    let Some(overall) = rows.first() else {
        return false;
    };
    let within = overall.get(5).and_then(|value| analysis::numeric(value));
    let mix = overall.get(6).and_then(|value| analysis::numeric(value));
    within == Some(0.0) && mix.is_some_and(|amount| amount > 0.0)
}

fn corroborated_pair(finding: &Finding, rows: &[AnalysisRow]) -> bool {
    let [first, second] = finding.evidence.as_slice() else {
        return false;
    };
    let pair = rows
        .iter()
        .find(|row| row.id == *first)
        .zip(rows.iter().find(|row| row.id == *second));
    pair.is_some_and(|(left, right)| {
        (2..4).all(|field| {
            value(left, field).is_some_and(|value| Some(value) == right.values[field].as_deref())
        })
    })
}

fn value(row: &AnalysisRow, column: usize) -> Option<&str> {
    row.values[column].as_deref()
}

fn fraction(count: usize, total: usize) -> f32 {
    count as f32 / total.max(1) as f32
}

fn scaled_days(low: i64, high: i64) -> f32 {
    ((high.saturating_sub(low) as f64 / DAY_MICROS) / 28.0).clamp(0.0, 1.0) as f32
}

fn mean(values: impl Iterator<Item = f32>) -> f32 {
    let (sum, count) = values.fold((0.0, 0usize), |(sum, count), value| {
        (sum + value, count + 1)
    });
    sum / count.max(1) as f32
}

fn candidate_sets(rows: &[AnalysisRow]) -> [CandidateSet; LENSES.len()] {
    let mut sketches = FIELDS.map(|name| ColumnFacts::new(name.to_owned()));
    let fingerprints: Vec<[Option<u32>; FIELDS.len()]> = rows
        .iter()
        .map(|row| {
            std::array::from_fn(|index| {
                sketches[index]
                    .observe(value(row, index))
                    .map(|cell| cell.fingerprint)
            })
        })
        .collect();
    let total = rows.len() as u64;
    let build = |lens, indices: &[usize], eligible| {
        let columns = indices
            .iter()
            .map(|&index| {
                let roles = match lens {
                    Lens::ChangeInvestigation => [index == 0, index == 1, index == 4, false, false],
                    Lens::EntityLinkReview => [false, false, false, true, false],
                    Lens::ModelReadiness => [index == 5, false, false, false, index == 6],
                    _ => unreachable!("fixture has exactly three recipes"),
                };
                deep_sets::field_features(sketches[index].policy_signals(total), roles)
            })
            .collect();
        let mut pairs = Vec::new();
        for (first, &left) in indices.iter().enumerate() {
            for &right in &indices[first + 1..] {
                pairs.push(deep_sets::pair_features(
                    fingerprints
                        .iter()
                        .map(|sample| sample[left].zip(sample[right])),
                ));
            }
        }
        CandidateSet {
            lens,
            eligible,
            columns,
            pairs,
        }
    };
    [
        build(
            Lens::ChangeInvestigation,
            &[0, 1, 4],
            sketches[0].dated_comparison(total)
                && sketches[1].eligible_group(total)
                && profile_eligibility::covers(sketches[4].column.numeric, total)
                && sketches[4].column.distinct_at_least >= 2,
        ),
        build(
            Lens::EntityLinkReview,
            &[2, 3],
            [2, 3].into_iter().all(|index| {
                sketches[index].column.distinct_at_least >= 2 && sketches[index].comparable_block()
            }),
        ),
        build(
            Lens::ModelReadiness,
            &[5, 6, 7],
            total.saturating_sub(sketches[6].column.missing) >= 40 && sketches[6].binary_target(),
        ),
    ]
}

fn observe(rows: &[AnalysisRow]) -> Observation {
    let mut grid = [[[0.0; 4]; FIELDS.len()]; BLOCKS];
    let mut nodes = vec![[0.0; 12]; FIELDS.len() + 1];
    let mut edges = Vec::new();
    nodes[0][0] = (rows.len() as f32 / 96.0).min(1.0);
    nodes[0][11] = 1.0;
    for column in 0..FIELDS.len() {
        let fields = || rows.iter().filter_map(|row| value(row, column));
        let mut counts = BTreeMap::new();
        for item in fields() {
            *counts.entry(item).or_insert(0usize) += 1;
        }
        let present = counts.values().sum::<usize>();
        let repeat = counts.values().filter(|&&count| count > 1).sum::<usize>();
        let maximum = counts.values().copied().max().unwrap_or(0);
        let date_limits = fields().filter_map(analysis::date_time).fold(
            None,
            |limits: Option<(i64, i64)>, date| {
                Some(limits.map_or((date, date), |(low, high)| (low.min(date), high.max(date))))
            },
        );
        let mut equal = 0;
        for other in 0..FIELDS.len() {
            if other == column {
                continue;
            }
            let paired = || {
                rows.iter()
                    .filter_map(|row| value(row, column).zip(value(row, other)))
            };
            equal = equal.max(paired().filter(|(left, right)| left == right).count());
            if paired().count() * 2 >= rows.len() {
                edges.push(Edge {
                    source: column + 1,
                    target: other + 1,
                    kind: "shared_presence",
                });
            }
        }
        edges.push(Edge {
            source: 0,
            target: column + 1,
            kind: "contains",
        });
        nodes[column + 1] = [
            fraction(present, rows.len()),
            fraction(
                fields()
                    .filter(|item| analysis::numeric(item).is_some())
                    .count(),
                present,
            ),
            fraction(
                fields()
                    .filter(|item| analysis::date_time(item).is_some())
                    .count(),
                present,
            ),
            fraction(counts.len(), present),
            fraction(repeat, present),
            fraction(maximum, present),
            fraction(equal, present),
            date_limits.map_or(0.0, |(low, high)| scaled_days(low, high)),
            f32::from(u8::from(matches!(column, 0 | 5))),
            f32::from(u8::from(matches!(column, 4 | 6))),
            f32::from(u8::from(matches!(column, 1..=3))),
            0.0,
        ];
        for (index, block) in grid.iter_mut().enumerate() {
            let span = &rows[index * rows.len() / BLOCKS..(index + 1) * rows.len() / BLOCKS];
            let present = || span.iter().filter_map(|row| value(row, column));
            block[column] = [
                fraction(present().count(), span.len()),
                fraction(
                    present()
                        .filter(|item| counts.get(item).is_some_and(|&count| count > 1))
                        .count(),
                    span.len(),
                ),
                mean(
                    present()
                        .filter_map(analysis::numeric)
                        .map(|item| (item / 128.0).clamp(-1.0, 1.0) as f32),
                ),
                date_limits.map_or(0.0, |(low, _)| {
                    mean(
                        present()
                            .filter_map(analysis::date_time)
                            .map(|day| scaled_days(low, day)),
                    )
                }),
            ];
        }
    }
    // Dates and sequence are ascending by construction. Prefix blocks preserve both,
    // including elapsed calendar time across gaps instead of rescaling to the sample.
    let series = grid.map(|block| [block[0][3], block[4][2], block[4][0], 1.0 - block[6][0]]);
    Observation {
        rows: rows.len(),
        ordered: true,
        series,
        nodes,
        edges,
        candidate_sets: candidate_sets(rows),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dataset_fixtures_check_authored_expectations_on_both_splits() {
        for (split, seed) in [("train", 0), ("held_out", 1_003)] {
            for case in Case::STANDARD {
                let fixture =
                    episode(split, seed, case).expect("production agrees with the fixture");
                assert_eq!(fixture.expected_lenses, fixture.verified_lenses);
                assert!(fixture
                    .observations
                    .windows(2)
                    .all(|pair| pair[0].rows < pair[1].rows));
            }
        }
    }

    #[test]
    fn held_out_challenges_check_corroboration_and_partition_specific_evidence() {
        for case in Case::CHALLENGES {
            let fixture = episode("held_out", 1_003, case).expect("pinned source checks");
            let observation = fixture.observations.last().expect("full scope");
            // Preflight sees viable columns. The scoped receipt resolves the challenge.
            let index = match case {
                Case::CompositionShift => 0,
                Case::DisjointOverlap => 1,
                Case::MissingHoldoutClass => 2,
                _ => unreachable!("only challenge templates"),
            };
            assert!(observation.candidate_sets[index].eligible);
            assert_eq!(
                fixture.verified_lenses,
                case.gold().into_iter().collect::<Vec<_>>()
            );
        }
    }
}
