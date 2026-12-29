//! Versioned product recipes over a completed profile and a bounded joint sample.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use anyhow::Result;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProduct;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildConfig;
use fleetworks_contracts::analysis::ProductBuildCoverage;
use fleetworks_contracts::analysis::ProductBuildFact;
use fleetworks_contracts::analysis::ProductBuildPlan;
use fleetworks_contracts::analysis::ProductStatus;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::SelectionStage;
use fleetworks_contracts::evidence::LensComparison;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use super::eligibility::covers;
use super::eligibility::ColumnFacts;
use super::Checkpoint;
use super::POLICY_VERSION;
use crate::analysis;
use crate::analysis::deep_sets;
use crate::analysis::deep_sets::sampled_policy::Model;
use crate::analysis::deep_sets::sampled_policy::Observation;
use crate::analysis::deep_sets::sampled_policy::SAMPLE_ROWS;
use crate::analysis::deep_sets::CandidateSet;
use crate::analysis::deep_sets::DeepSetsPolicy;

#[path = "role_evidence.rs"]
mod role_evidence;

#[path = "weekly_support.rs"]
mod weekly_support;

#[path = "value_pairs.rs"]
mod value_pairs;

pub(super) use value_pairs::repeated_field_link;
#[allow(unused_imports)]
pub(super) use value_pairs::ConflictPolicy;
#[allow(unused_imports)]
pub(super) use value_pairs::Diagnostics as LinkPairDiagnostics;
#[allow(unused_imports)]
pub(super) use value_pairs::PairConflictDisclosure;

const RECOMMENDATION_POLICY: &str = "dataset-recommendation-v2";
const RECIPE_VERSION: &str = "dataset-product-recipe-v1";
const ALTERNATIVE_LIMIT: usize = 2;
const ROLE_CANDIDATES: usize = 6;
const MIN_TREND_ROWS: u64 = 5;
const MIN_LABELED_ROWS: u64 = 40;

/// Bounded proposal enumeration controls shared by training, diagnostics, and runtime.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct EnumerationOptions {
    /// Maximum proposals per lens (`1` reproduces baseline; `3` is 1 primary + 2 alternatives).
    pub(super) max_per_lens: usize,
    /// Policy for handling multi-label identity conflicts in link pairs.
    pub(super) conflict_policy: value_pairs::ConflictPolicy,
}

#[allow(dead_code)]
impl EnumerationOptions {
    pub(super) const BASELINE_K1: Self = Self {
        max_per_lens: 1,
        conflict_policy: value_pairs::ConflictPolicy::Disclose,
    };

    pub(super) const BOUNDED_K3: Self = Self {
        max_per_lens: 1 + ALTERNATIVE_LIMIT,
        conflict_policy: value_pairs::ConflictPolicy::Disclose,
    };

    #[must_use]
    pub(super) fn capped_limit(self) -> usize {
        self.max_per_lens.clamp(1, 1 + ALTERNATIVE_LIMIT)
    }
}

impl Default for EnumerationOptions {
    fn default() -> Self {
        Self::BASELINE_K1
    }
}

/// One bounded proposal produced by the shared enumerator.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(super) struct EnumeratedCandidate {
    pub(super) candidate_id: String,
    pub(super) primary: bool,
    pub(super) lens_rank: usize,
    pub(super) config: ProductBuildConfig,
    pub(super) conflict_disclosure: Option<value_pairs::PairConflictDisclosure>,
}

/// Structured rejection stage logged per candidate ID.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RejectionStage {
    #[default]
    None,
    PlanRejected,
    ModelUnavailable,
    NoObservation,
    ScorerRejected,
    BelowCutoff,
}

#[derive(Default, Serialize)]
pub(crate) struct SelectionDiagnostics {
    // Keep model scores and abstention receipts intact. This validated plan
    // can be used by the exploration fallback only after neural abstention.
    #[serde(skip)]
    pub(super) change_fallback: Option<ProductBuildPlan>,
    pub(crate) stage: SelectionStage,
    pub(crate) sample_count: usize,
    pub(crate) configurations: usize,
    pub(crate) plans: usize,
    pub(crate) observations: usize,
    pub(crate) score_calls: usize,
    pub(crate) scores: usize,
    pub(crate) above_threshold: usize,
    pub(crate) used_model: Option<String>,
    pub(crate) selected_lens: Option<Lens>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) selected_candidate_id: Option<String>,
    pub(super) candidates: Vec<CandidateDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recognition: Option<Recognition>,
}

#[derive(Serialize)]
pub(super) struct CandidateDiagnostic {
    pub(super) candidate_id: String,
    pub(super) lens: Lens,
    primary: bool,
    pub(super) rejection_stage: RejectionStage,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_rejection: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation: Option<ObservationStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<ScoreDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) distilled_upper_bound: Option<f32>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum ObservationStatus {
    Ready,
    CompleteProfile,
    RowCountMismatch,
    SampleSizeMismatch,
    CoverageMismatch,
    MissingRecentPeriod,
    NonAdjacentRecentPeriods,
    MissingEvidence,
    RejectedByScorer,
}

#[derive(Serialize)]
struct ScoreDiagnostic {
    #[serde(skip)]
    eligible: bool,
    logit: f32,
    cutoff: f32,
    margin: f32,
    above_threshold: bool,
}

#[derive(Serialize)]
struct Recognition {
    recipe: &'static str,
    profile_policy: &'static str,
    sample_id_scheme: &'static str,
    sample_count: usize,
    source_rows: u64,
    null_policy: &'static str,
    required_populated_rows: u64,
    change_role_limit: usize,
    change_role_budget_exhausted: bool,
    fields: Vec<FieldDiagnostic>,
    link: value_pairs::Diagnostics,
    comparisons: Vec<ConfigurationComparison>,
}

#[derive(Serialize)]
struct ConfigurationComparison {
    candidate_id: String,
    lens: Lens,
    primary: bool,
    fields: Vec<usize>,
    eligible_rows: Option<u64>,
    plan_rejection: Option<&'static str>,
    observation: Option<ObservationStatus>,
}

#[derive(Serialize)]
struct FieldDiagnostic {
    index: usize,
    present: u64,
    numeric: u64,
    integer: u64,
    temporal: u64,
    distinct_at_least: u64,
    overflow: bool,
    recurring_values: usize,
    has_comparable_block: bool,
    recent_week_counts: Option<Vec<u64>>,
    change_order: bool,
    change_group: bool,
    change_measure: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ValueKind {
    Present,
    Numeric,
    Temporal,
    Integer,
}

#[derive(Default, Deserialize, Serialize, Debug)]
struct RowRoles {
    present: u64,
    numeric: u64,
    temporal: u64,
    integer: u64,
    // Older checkpoints did not classify these values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    non_attribute: Option<u64>,
    fingerprints: Vec<u32>,
    // One UTC bucket per set temporal bit, in field order. No cell text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    weeks: Vec<i32>,
}

impl RowRoles {
    fn supports(&self, index: usize, kind: ValueKind) -> bool {
        let mask = match kind {
            ValueKind::Present => self.present,
            ValueKind::Numeric => self.numeric,
            ValueKind::Temporal => self.temporal,
            ValueKind::Integer => self.integer,
        };
        mask & (1 << index) != 0
    }

    fn has_link_value(&self, index: usize) -> bool {
        self.supports(index, ValueKind::Present)
            && self
                .non_attribute
                .is_some_and(|mask| mask & (1 << index) == 0)
    }
}

/// The smallest stable row-ID hashes give a bounded, order-independent sample.
/// For small sources this includes every row. Checkpoints contain no raw cells.
#[derive(Default, Deserialize, Serialize, Debug)]
pub(super) struct JointSample(BTreeMap<u64, RowRoles>);

impl JointSample {
    fn classifies_attributes(&self) -> bool {
        self.0.values().all(|row| row.non_attribute.is_some())
    }

    pub(super) fn drop_week_detail(&mut self) {
        for sample in self.0.values_mut() {
            sample.weeks = Vec::new();
        }
    }

    pub(super) fn observe(&mut self, columns: &mut [ColumnFacts], row: &AnalysisRow) {
        let digest = Sha256::digest(row.id.as_bytes());
        let mut key = [0; 8];
        key.copy_from_slice(&digest[..8]);
        let key = u64::from_be_bytes(key);
        let keep = self.0.len() < SAMPLE_ROWS
            || self.0.last_key_value().is_some_and(|(&last, _)| key < last);
        let mut sample = RowRoles::default();
        let mut non_attribute = 0;
        if keep {
            sample.fingerprints.resize(columns.len(), 0);
        }
        for (index, (column, value)) in columns.iter_mut().zip(&row.values).enumerate() {
            let Some(cell) = column.observe(value.as_deref()).filter(|_| keep) else {
                continue;
            };
            let bit = 1 << index;
            sample.present |= bit;
            if value.as_deref().is_some_and(value_pairs::non_attribute) {
                non_attribute |= bit;
            }
            if cell.numeric {
                sample.numeric |= bit;
            }
            if let Some(week) = cell.week {
                sample.temporal |= bit;
                // An i64 microsecond timestamp spans fewer than 16M weeks either way.
                sample.weeks.push(week as i32);
            }
            if cell.integer {
                sample.integer |= bit;
            }
            sample.fingerprints[index] = cell.fingerprint;
        }
        if keep {
            sample.non_attribute = Some(non_attribute);
            if self.0.len() == SAMPLE_ROWS {
                self.0.pop_last();
            }
            self.0.insert(key, sample);
        }
    }

    fn coverage(&self, roles: Roles) -> JointCoverage {
        let mut eligible = 0;
        let mut groups = BTreeMap::new();
        for sample in self.0.values() {
            if [
                roles.order,
                roles.group.map(|index| (index, ValueKind::Present)),
                roles.target,
            ]
            .into_iter()
            .flatten()
            .all(|(index, kind)| sample.supports(index, kind))
            {
                eligible += 1;
                if let Some(group) = roles.group {
                    *groups.entry(sample.fingerprints[group]).or_insert(0_u64) += 1;
                }
            }
        }
        JointCoverage {
            evaluated: self.0.len() as u64,
            eligible,
            supported_groups: groups.values().filter(|&&count| count >= 2).count(),
        }
    }

    fn target_copy(&self, feature: usize, target: usize) -> bool {
        let mut rows = self
            .0
            .values()
            .filter(|sample| sample.supports(target, ValueKind::Present));
        let Some(first) = rows.next() else {
            return false;
        };
        if !first.supports(feature, ValueKind::Present)
            || first.fingerprints[feature] != first.fingerprints[target]
        {
            return false;
        }
        let first_label = first.fingerprints[target];
        let mut compared = 1;
        let mut varies = false;
        for row in rows {
            if !row.supports(feature, ValueKind::Present)
                || row.fingerprints[feature] != row.fingerprints[target]
            {
                return false;
            }
            compared += 1;
            varies |= first_label != row.fingerprints[target];
        }
        varies && compared >= 4
    }

    fn observed_pair(&self, left: usize, right: usize) -> [f32; 4] {
        deep_sets::pair_features(self.0.values().map(|row| {
            (row.supports(left, ValueKind::Present) && row.supports(right, ValueKind::Present))
                .then(|| (row.fingerprints[left], row.fingerprints[right]))
        }))
    }
}

#[derive(Clone, Copy, Default)]
struct Roles {
    order: Option<(usize, ValueKind)>,
    group: Option<usize>,
    target: Option<(usize, ValueKind)>,
}

struct JointCoverage {
    evaluated: u64,
    eligible: u64,
    supported_groups: usize,
}

impl JointCoverage {
    fn covers(&self, roles: Roles) -> bool {
        covers(self.eligible, self.evaluated)
            && (roles.group.is_none() || self.supported_groups >= 2)
    }
}

fn supports_full_source(lens: Lens) -> bool {
    matches!(
        lens,
        Lens::Spectrum | Lens::Sentinel | Lens::Ensemble | Lens::Pulse | Lens::ChangeInvestigation
    )
}

fn measure(column: &ColumnFacts, rows: u64) -> bool {
    covers(column.column.numeric, rows)
        && column.column.distinct_at_least >= 2
        && !column.identifier_or_label()
        && !column.named_order()
}

fn order_kind(column: &ColumnFacts, rows: u64) -> Option<ValueKind> {
    if column.column.distinct_at_least < 2 {
        return None;
    }
    if column.integer_values == 0 && covers(column.column.temporal, rows) {
        Some(ValueKind::Temporal)
    } else if column.column.temporal == 0
        && !column.identifier_or_label()
        && covers(column.integer_values, rows)
    {
        Some(ValueKind::Integer)
    } else {
        None
    }
}

fn choices<S: Ord>(
    profile: &Checkpoint,
    qualifies: impl Fn(&ColumnFacts) -> bool,
    support: impl Fn(&ColumnFacts) -> S,
    hint: impl Fn(&ColumnFacts) -> bool,
) -> Vec<usize> {
    let mut choices: Vec<_> = profile
        .columns
        .iter()
        .enumerate()
        .filter(|(_, column)| qualifies(column))
        .collect();
    choices.sort_by(|(_, left), (_, right)| {
        (
            Reverse(support(left)),
            Reverse(hint(left)),
            &left.column.name,
        )
            .cmp(&(
                Reverse(support(right)),
                Reverse(hint(right)),
                &right.column.name,
            ))
    });
    choices
        .into_iter()
        .take(ROLE_CANDIDATES)
        .map(|(index, _)| index)
        .collect()
}

fn role_name(profile: &Checkpoint, index: usize) -> String {
    profile.columns[index].column.name.clone()
}

fn choose_roles(
    profile: &Checkpoint,
    orders: &[Option<(usize, ValueKind)>],
    groups: &[Option<usize>],
    targets: &[Option<(usize, ValueKind)>],
) -> Option<Roles> {
    let mut best = None;
    for &order in orders {
        for &target in targets {
            for &group in groups {
                let roles = Roles {
                    order,
                    group,
                    target,
                };
                if !distinct(roles) {
                    continue;
                }
                let joint = profile.joint_sample.coverage(roles);
                if !joint.covers(roles) {
                    continue;
                }
                // Prefer a usable measure. Small cohorts are useful when they
                // still leave room for multiple periods in the bounded display.
                let displayable_group =
                    group.is_some_and(|index| profile.columns[index].column.distinct_at_least <= 6);
                let score = (
                    target.is_some(),
                    target.map(|(index, _)| {
                        let (varied, recurring, _) = measure_support(&profile.columns[index]);
                        (varied, recurring)
                    }),
                    joint.eligible * 20 / joint.evaluated,
                    displayable_group,
                    group.is_none(),
                );
                if best.as_ref().is_none_or(|(old, _)| score > *old) {
                    best = Some((score, roles));
                }
            }
        }
    }
    best.map(|(_, roles)| roles)
}

pub(super) fn suggest(profile: &Checkpoint) -> Result<Option<ProductBuildPlan>> {
    let rows = profile.rows_profiled;
    if rows == 0 || profile.joint_sample.0.is_empty() {
        return Ok(None);
    }
    let mut orders: Vec<_> = choices(
        profile,
        |column| match order_kind(column, rows) {
            Some(ValueKind::Temporal) => column.weeks.len() >= 2,
            Some(ValueKind::Integer) => column.named_order(),
            _ => false,
        },
        |column| column.column.temporal.max(column.integer_values),
        |column| column.named(&["date", "time", "timestamp", "turn", "sequence"]),
    )
    .into_iter()
    .filter_map(|index| order_kind(&profile.columns[index], rows).map(|kind| Some((index, kind))))
    .collect();
    if matches!(&profile.scope.dataset, DatasetKey::Bbk { session_id: None }) {
        orders.clear();
    }

    let mut groups: Vec<_> = choices(
        profile,
        |column| column.eligible_group(rows) && !column.identifier_or_label(),
        |column| rows - column.column.missing,
        |column| {
            column.named(&[
                "site",
                "region",
                "carrier",
                "team",
                "category",
                "group",
                "department",
            ])
        },
    )
    .into_iter()
    .map(Some)
    .collect();
    let mut targets: Vec<_> = choices(
        profile,
        |column| measure(column, rows),
        measure_support,
        measure_hint,
    )
    .into_iter()
    .map(|index| Some((index, ValueKind::Numeric)))
    .collect();
    let comparison = choose_roles(profile, &[None], &groups, &targets);

    groups.push(None);
    targets.push(None);
    let trend = (rows >= MIN_TREND_ROWS)
        .then(|| choose_roles(profile, &orders, &groups, &targets))
        .flatten();

    let (lens, roles) = if let Some(roles) = trend {
        (Lens::Pulse, roles)
    } else if let Some(roles) = comparison {
        (Lens::Ensemble, roles)
    } else if profile
        .columns
        .iter()
        .any(|column| column.column.missing != 0)
    {
        (Lens::Sentinel, Roles::default())
    } else {
        (Lens::Spectrum, Roles::default())
    };
    let mut scope = profile.scope.clone();
    scope.order_field = roles.order.map(|(index, _)| role_name(profile, index));
    scope.group_field = roles.group.map(|index| role_name(profile, index));
    scope.target_field = roles.target.map(|(index, _)| role_name(profile, index));
    scope.fields = [&scope.order_field, &scope.group_field, &scope.target_field]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let config = ProductBuildConfig::new(scope, lens, RunMode::Continue, profile.job_id.clone());
    let mut recommended = plan(profile, config)?.ok();
    if let Some(recommended) = recommended.as_mut() {
        if let Some((index, _)) = roles.target {
            let selected = &profile.columns[index];
            let mut alternatives: Vec<_> = targets
                .iter()
                .flatten()
                .filter(|&&(other, _)| {
                    if index == other {
                        return false;
                    }
                    let candidate = &profile.columns[other];
                    measure_support(candidate) == measure_support(selected)
                        && measure_hint(candidate) == measure_hint(selected)
                        && distinct(Roles {
                            target: Some((other, ValueKind::Numeric)),
                            ..roles
                        })
                        && profile
                            .joint_sample
                            .coverage(Roles {
                                target: Some((other, ValueKind::Numeric)),
                                ..roles
                            })
                            .covers(roles)
                })
                .map(|&(index, _)| role_name(profile, index))
                .collect();
            alternatives.sort();
            if !alternatives.is_empty() {
                recommended.limitations.push("The profile supports other measures. Choose the measure that fits your question.".to_owned());
                recommended.alternatives = alternatives;
            }
        }
    }
    Ok(recommended)
}

// Prefer varying measures over binary flags and unique integer counters.
// This orders proposals only. An operator may still explicitly select a field.
fn measure_support(column: &ColumnFacts) -> (bool, bool, u64) {
    let observed = &column.column;
    let integral = column.integer_values == observed.numeric;
    (
        observed.distinct_at_least > 2,
        !integral || column.groups() > 0,
        observed.numeric,
    )
}

fn measure_hint(column: &ColumnFacts) -> bool {
    column.named(&[
        "amount", "count", "duration", "seconds", "minutes", "hours", "total", "value", "cost",
        "price", "weight", "volume",
    ])
}

/// Training and inference use the same profiled fields and bottom-k sample.
#[allow(dead_code)] // Also used by the standalone trainer's synthetic replay.
pub(super) fn sampled_observation(
    profile: &Checkpoint,
    plan: &ProductBuildPlan,
) -> Option<Observation> {
    sampled_observation_result(profile, plan, false).ok()
}

fn sampled_observation_result(
    profile: &Checkpoint,
    plan: &ProductBuildPlan,
    enriched: bool,
) -> Result<Observation, ObservationStatus> {
    let rows = profile.rows_profiled;
    if rows <= SAMPLE_ROWS as u64 {
        return Err(ObservationStatus::CompleteProfile);
    }
    if profile.total_rows != Some(rows) {
        return Err(ObservationStatus::RowCountMismatch);
    }
    if profile.joint_sample.0.len() != SAMPLE_ROWS {
        return Err(ObservationStatus::SampleSizeMismatch);
    }
    if plan.coverage.evaluated_rows != SAMPLE_ROWS as u64 {
        return Err(ObservationStatus::CoverageMismatch);
    }
    let fields = candidate_features(profile, &plan.config);
    let overflow = profile
        .columns
        .iter()
        .filter(|column| {
            column.distinct_overflow && plan.config.scope.fields.contains(&column.column.name)
        })
        .count();
    let strongest = fields
        .pairs
        .iter()
        .map(|pair| pair[2])
        .fold(0.0_f32, f32::max);
    let period_support = if let Some(order) = &plan.config.scope.order_field {
        let dates = profile
            .columns
            .iter()
            .find(|column| &column.column.name == order)
            .ok_or(ObservationStatus::MissingRecentPeriod)?;
        let mut weeks = dates
            .recent_weeks
            .as_ref()
            .ok_or(ObservationStatus::MissingRecentPeriod)?
            .iter()
            .rev();
        let ((last, n), (previous, m)) = weeks
            .next()
            .zip(weeks.next())
            .ok_or(ObservationStatus::MissingRecentPeriod)?;
        if last.checked_sub(*previous) != Some(1) {
            return Err(ObservationStatus::NonAdjacentRecentPeriods);
        }
        // Scale within the compared period so long histories do not drown out recent weeks.
        (*n.min(m)) as f32 / (*n + *m) as f32
    } else {
        0.0
    };
    let evidence = if enriched {
        Some(
            role_evidence::features(profile, &plan.config)
                .ok_or(ObservationStatus::MissingEvidence)?,
        )
    } else {
        None
    };
    Ok(Observation {
        evidence,
        context: [
            SAMPLE_ROWS as f32 / rows as f32,
            plan.coverage.eligible_rows as f32 / SAMPLE_ROWS as f32,
            overflow as f32 / fields.columns.len().max(1) as f32,
            strongest,
            period_support,
        ],
        fields,
    })
}

#[cfg(test)]
pub(super) fn enriched_observation(
    profile: &Checkpoint,
    plan: &ProductBuildPlan,
) -> Option<Observation> {
    sampled_observation_result(profile, plan, true).ok()
}

impl SelectionDiagnostics {
    pub(crate) const SAMPLE_ID_SCHEME: &'static str = "bottom_k_sha256_prefix64_row_id_v1";

    #[allow(dead_code)] // Only the standalone trainer exports per-field diagnostics.
    pub(super) fn offline(profile: &Checkpoint) -> Self {
        let rows = profile.rows_profiled;
        let fields: Vec<_> = profile
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| FieldDiagnostic {
                index,
                present: rows.saturating_sub(column.column.missing),
                numeric: column.column.numeric,
                integer: column.integer_values,
                temporal: column.column.temporal,
                distinct_at_least: column.column.distinct_at_least,
                overflow: column.distinct_overflow,
                recurring_values: column.groups(),
                has_comparable_block: column.comparable_block(),
                recent_week_counts: column
                    .recent_weeks
                    .as_ref()
                    .map(|weeks| weeks.values().copied().collect()),
                change_order: column.dated_comparison(rows),
                change_group: column.eligible_group_on_revision(&profile.scope.revision, rows)
                    && !column.identifier_or_label(),
                change_measure: measure(column, rows),
            })
            .collect();
        let change_role_budget_exhausted = [
            fields.iter().filter(|field| field.change_order).count(),
            fields.iter().filter(|field| field.change_group).count(),
            fields.iter().filter(|field| field.change_measure).count(),
        ]
        .into_iter()
        .any(|count| count > ROLE_CANDIDATES);
        Self {
            recognition: Some(Recognition {
                recipe: RECIPE_VERSION,
                profile_policy: POLICY_VERSION,
                sample_id_scheme: Self::SAMPLE_ID_SCHEME,
                sample_count: profile.joint_sample.0.len(),
                source_rows: rows,
                null_policy: "absent_or_trimmed_empty_v1",
                required_populated_rows: rows - rows / 5,
                change_role_limit: ROLE_CANDIDATES,
                change_role_budget_exhausted,
                fields,
                link: value_pairs::Diagnostics::default(),
                comparisons: Vec::new(),
            }),
            ..Self::default()
        }
    }

    fn candidate(&mut self, candidate_id: &str) -> Option<&mut CandidateDiagnostic> {
        self.candidates
            .iter_mut()
            .find(|candidate| candidate.candidate_id == candidate_id)
    }

    fn record_observation(&mut self, candidate_id: &str, status: ObservationStatus) {
        self.observations += usize::from(matches!(status, ObservationStatus::Ready));
        if let Some(candidate) = self.candidate(candidate_id) {
            candidate.observation = Some(status);
            if !matches!(status, ObservationStatus::Ready) {
                candidate.rejection_stage = RejectionStage::NoObservation;
            }
        }
    }

    fn record_rank(
        &mut self,
        id: &str,
        result: Option<(f32, bool)>,
        cutoff: f32,
        eligible: bool,
        model: &str,
    ) {
        if let Some((upper, true)) = result {
            self.score_calls += 1;
            self.scores += 1;
            self.used_model.get_or_insert_with(|| model.to_owned());
            if let Some(candidate) = self.candidate(id) {
                candidate.distilled_upper_bound = Some(upper);
                candidate.rejection_stage = RejectionStage::BelowCutoff;
            }
        } else {
            self.record_score(id, result.map(|r| r.0), cutoff, eligible, model);
        }
    }

    fn record_score(
        &mut self,
        candidate_id: &str,
        logit: Option<f32>,
        cutoff: f32,
        eligible: bool,
        model: &str,
    ) {
        self.score_calls += 1;
        if let Some(logit) = logit {
            self.scores += 1;
            self.used_model.get_or_insert_with(|| model.to_owned());
            let above_threshold = eligible && logit > cutoff;
            self.above_threshold += usize::from(above_threshold);
            if let Some(candidate) = self.candidate(candidate_id) {
                candidate.score = Some(ScoreDiagnostic {
                    eligible,
                    logit,
                    cutoff,
                    margin: logit - cutoff,
                    above_threshold,
                });
                candidate.rejection_stage = if above_threshold {
                    RejectionStage::None
                } else {
                    RejectionStage::BelowCutoff
                };
            }
        } else if let Some(candidate) = self.candidate(candidate_id) {
            candidate.observation = Some(ObservationStatus::RejectedByScorer);
            candidate.rejection_stage = RejectionStage::ScorerRejected;
        }
    }

    /// Reuse the scores from this invocation. Enumeration order alone is
    /// neither a ranking nor evidence of a preference before scoring.
    pub(super) fn comparison(&self) -> Option<LensComparison> {
        fn micros(value: f32) -> Option<i64> {
            let scaled = (f64::from(value) * 1_000_000.).round();
            (scaled.is_finite() && scaled.abs() <= 1e15).then_some(scaled as i64)
        }

        let mut scored: Vec<_> = self
            .candidates
            .iter()
            .filter_map(|candidate| {
                let score = candidate.score.as_ref()?;
                (score.eligible && score.logit.is_finite() && score.cutoff.is_finite())
                    .then_some((candidate, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.logit.total_cmp(&a.1.logit));
        let (candidate, score) = if let Some(selected) = &self.selected_candidate_id {
            let (winner, top) = scored
                .iter()
                .copied()
                .find(|(c, s)| &c.candidate_id == selected && s.above_threshold)?;
            if let Some((rival, second)) = scored
                .iter()
                .copied()
                .find(|(c, s)| &c.candidate_id != selected && s.above_threshold)
            {
                return Some(LensComparison::Scored {
                    selected: winner.lens,
                    rival: rival.lens,
                    logits_micros: [micros(top.logit)?, micros(second.logit)?],
                });
            }
            (winner, top)
        } else {
            let (candidate, score) = *scored.first()?;
            if score.above_threshold || self.stage != SelectionStage::AllScoresBelowThreshold {
                return None;
            }
            (candidate, score)
        };
        Some(LensComparison::Threshold {
            candidate: candidate.lens,
            logit_micros: micros(score.logit)?,
            cutoff_micros: micros(score.cutoff)?,
        })
    }

    pub(super) fn finish(&mut self, selected: Option<(String, Lens)>, encoding: bool) {
        (self.selected_candidate_id, self.selected_lens) = selected.unzip();
        self.stage = if self.selected_lens.is_some() {
            SelectionStage::Selected
        } else if self.configurations == 0 {
            SelectionStage::NoConfiguration
        } else if self.plans == 0 {
            SelectionStage::AllPlansRejected
        } else if encoding && self.observations != 0 {
            SelectionStage::Encoded
        } else if self.scores == 0 {
            SelectionStage::NoValidObservation
        } else {
            SelectionStage::AllScoresBelowThreshold
        };
    }

    fn model_unavailable(&mut self) {
        self.finish(None, false);
        if self.plans != 0 {
            self.stage = SelectionStage::ModelUnavailable;
        }
        for candidate in &mut self.candidates {
            if candidate.rejection_stage == RejectionStage::None {
                candidate.rejection_stage = RejectionStage::ModelUnavailable;
            }
        }
    }
}

/// Compute a deterministic, structured candidate ID containing no raw cell text
/// or column names.
#[must_use]
pub(super) fn candidate_id(profile: &Checkpoint, config: &ProductBuildConfig) -> String {
    let find = |name: &str| {
        profile
            .columns
            .iter()
            .position(|column| column.column.name == name)
    };
    match config.lens {
        Lens::ChangeInvestigation => {
            let order = config
                .scope
                .order_field
                .as_deref()
                .and_then(find)
                .map_or_else(|| "none".to_owned(), |index| index.to_string());
            let group = config
                .scope
                .group_field
                .as_deref()
                .and_then(find)
                .map_or_else(|| "none".to_owned(), |index| index.to_string());
            let target = config
                .scope
                .target_field
                .as_deref()
                .and_then(find)
                .map_or_else(|| "none".to_owned(), |index| index.to_string());
            format!("change:o{order}:g{group}:t{target}")
        }
        Lens::EntityLinkReview => {
            let mut indices: Vec<_> = config
                .scope
                .fields
                .iter()
                .filter_map(|name| find(name))
                .collect();
            indices.sort_unstable();
            let joined = indices
                .into_iter()
                .map(|index| format!("f{index}"))
                .collect::<Vec<_>>()
                .join("-");
            format!("link:{joined}")
        }
        other => {
            let mut indices: Vec<_> = config
                .scope
                .fields
                .iter()
                .filter_map(|name| find(name))
                .collect();
            indices.sort_unstable();
            let joined = indices
                .into_iter()
                .map(|index| index.to_string())
                .collect::<Vec<_>>()
                .join(",");
            format!("{other:?}:{joined}")
        }
    }
}

fn change_configs(profile: &Checkpoint, limit: usize) -> Vec<ProductBuildConfig> {
    if limit == 0 {
        return Vec::new();
    }
    let rows = profile.rows_profiled;
    let dates: Vec<_> = choices(
        profile,
        |column| column.dated_comparison(rows),
        // Favor the date field with more observations on the weaker side
        // of the comparison when multiple timestamps are available.
        |column| {
            (
                column
                    .recent_weeks
                    .as_ref()
                    .and_then(|weeks| weeks.values().min().copied())
                    .unwrap_or(0),
                column.column.temporal,
            )
        },
        |column| column.named(&["date", "time", "timestamp"]),
    )
    .into_iter()
    .map(|index| Some((index, ValueKind::Temporal)))
    .collect();
    let groups: Vec<_> = choices(
        profile,
        |column| {
            column.eligible_group_on_revision(&profile.scope.revision, rows)
                && !column.identifier_or_label()
        },
        |column| {
            (
                column.column.distinct_at_least <= 6,
                column.column.distinct_at_least,
            )
        },
        |column| column.named(&["region", "carrier", "site", "group", "category"]),
    )
    .into_iter()
    .map(Some)
    .collect();
    let measures: Vec<_> = choices(
        profile,
        |column| measure(column, rows),
        measure_support,
        measure_hint,
    )
    .into_iter()
    .map(|index| Some((index, ValueKind::Numeric)))
    .collect();

    let mut scored = Vec::new();
    for (order_pos, &order) in dates.iter().enumerate() {
        for (target_pos, &target) in measures.iter().enumerate() {
            for (group_pos, &group) in groups.iter().enumerate() {
                let roles = Roles {
                    order,
                    group,
                    target,
                };
                if !distinct(roles) {
                    continue;
                }
                let joint = profile.joint_sample.coverage(roles);
                if !joint.covers(roles) {
                    continue;
                }
                let support = weekly_support::assess(profile, roles);
                if support == Some(weekly_support::Support::Insufficient) {
                    continue;
                }
                let displayable_group =
                    group.is_some_and(|index| profile.columns[index].column.distinct_at_least <= 6);
                let score = (
                    support == Some(weekly_support::Support::Recurring),
                    target.is_some(),
                    target.map(|(index, _)| {
                        let (varied, recurring, _) = measure_support(&profile.columns[index]);
                        (varied, recurring)
                    }),
                    joint.eligible * 20 / joint.evaluated,
                    displayable_group,
                    group.is_none(),
                );
                scored.push(((Reverse(score), order_pos, target_pos, group_pos), roles));
            }
        }
    }
    scored.sort_by_key(|entry| entry.0);

    let mut seen = BTreeSet::new();
    let mut configs = Vec::new();
    for (_, roles) in scored {
        let (Some((order_idx, _)), Some(group_idx), Some((target_idx, _))) =
            (roles.order, roles.group, roles.target)
        else {
            continue;
        };
        if !seen.insert((order_idx, group_idx, target_idx)) {
            continue;
        }
        let mut scope = profile.scope.clone();
        scope.order_field = Some(role_name(profile, order_idx));
        scope.group_field = Some(role_name(profile, group_idx));
        scope.target_field = Some(role_name(profile, target_idx));
        scope.fields = [&scope.order_field, &scope.group_field, &scope.target_field]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        if let Some(field) = groups
            .iter()
            .flatten()
            .copied()
            .find(|index| !scope.fields.contains(&profile.columns[*index].column.name))
        {
            scope.fields.push(role_name(profile, field));
        }
        configs.push(ProductBuildConfig::new(
            scope,
            Lens::ChangeInvestigation,
            RunMode::Continue,
            profile.job_id.clone(),
        ));
        if configs.len() == limit {
            break;
        }
    }
    configs
}

/// Shared bounded proposal enumerator used by training, diagnostics, and runtime.
///
/// Generates valid proposals independently per lens without assuming a primary
/// plan exists, deduplicates by canonical candidate ID, caps at `options.capped_limit()`
/// (1 for K=1 baseline; up to 3 for K<=3), and orders primary proposals first
/// for stable score-tie behavior.
pub(super) fn enumerate_candidates(
    profile: &Checkpoint,
    options: EnumerationOptions,
    link_diagnostics: Option<&mut LinkPairDiagnostics>,
) -> Vec<EnumeratedCandidate> {
    let limit = options.capped_limit();
    let mut seen_ids = BTreeSet::new();
    let mut candidates = Vec::new();

    for (lens_rank, config) in change_configs(profile, limit).into_iter().enumerate() {
        let id = candidate_id(profile, &config);
        if seen_ids.insert(id.clone()) {
            candidates.push(EnumeratedCandidate {
                candidate_id: id,
                primary: lens_rank == 0,
                lens_rank,
                config,
                conflict_disclosure: None,
            });
        }
    }

    let link_pairs = value_pairs::ranked_pairs_diagnosed(
        profile,
        link_diagnostics,
        limit,
        options.conflict_policy,
    );
    for (lens_rank, pair) in link_pairs.into_iter().enumerate() {
        let mut scope = profile.scope.clone();
        scope.fields = pair.fields.map(|index| role_name(profile, index)).into();
        let config = ProductBuildConfig::new(
            scope,
            Lens::EntityLinkReview,
            RunMode::Continue,
            profile.job_id.clone(),
        );
        let id = candidate_id(profile, &config);
        if seen_ids.insert(id.clone()) {
            candidates.push(EnumeratedCandidate {
                candidate_id: id,
                primary: lens_rank == 0,
                lens_rank,
                config,
                conflict_disclosure: pair.disclosure.has_conflicts().then_some(pair.disclosure),
            });
        }
    }

    candidates.sort_by_key(|candidate| (!candidate.primary, candidate.lens_rank));
    candidates
}

/// Give the offline comparison the same bounded proposals as the diagnostic
/// sidecar. Keep both primary configurations first for stable score ties.
#[allow(dead_code)] // Only the standalone trainer runs this experiment.
pub(super) fn offline_field_configs(profile: &Checkpoint) -> Vec<(bool, ProductBuildConfig)> {
    enumerate_candidates(profile, EnumerationOptions::BOUNDED_K3, None)
        .into_iter()
        .map(|candidate| (candidate.primary, candidate.config))
        .collect()
}

fn compare_configurations(
    profile: &Checkpoint,
    candidates: &[EnumeratedCandidate],
    recognition: &mut Recognition,
) -> Result<()> {
    for candidate in candidates {
        let fields = candidate
            .config
            .scope
            .fields
            .iter()
            .filter_map(|name| profile.columns.iter().position(|c| &c.column.name == name))
            .collect();
        let result = plan(profile, candidate.config.clone())?;
        recognition.comparisons.push(ConfigurationComparison {
            candidate_id: candidate.candidate_id.clone(),
            lens: candidate.config.lens,
            primary: candidate.primary,
            fields,
            eligible_rows: result.as_ref().ok().map(|plan| plan.coverage.eligible_rows),
            plan_rejection: result.as_ref().err().copied(),
            observation: result.as_ref().ok().map(|plan| {
                sampled_observation_result(profile, plan, false)
                    .err()
                    .unwrap_or(ObservationStatus::Ready)
            }),
        });
    }
    Ok(())
}

pub(super) fn validated_candidates_with_options(
    profile: &Checkpoint,
    options: EnumerationOptions,
    eligible: impl Fn(Lens) -> bool,
    mut diagnostics: Option<&mut SelectionDiagnostics>,
) -> Result<Vec<ProductBuildPlan>> {
    if let Some(diagnostics) = diagnostics.as_deref_mut() {
        diagnostics.sample_count = profile.joint_sample.0.len();
    }
    let has_recognition = diagnostics
        .as_deref()
        .is_some_and(|diagnostics| diagnostics.recognition.is_some());
    let link = diagnostics
        .as_deref_mut()
        .and_then(|diagnostics| diagnostics.recognition.as_mut())
        .map(|recognition| &mut recognition.link);
    let enum_options = if has_recognition {
        EnumerationOptions {
            max_per_lens: options.capped_limit().max(1 + ALTERNATIVE_LIMIT),
            conflict_policy: options.conflict_policy,
        }
    } else {
        options
    };
    let all_enumerated: Vec<_> = enumerate_candidates(profile, enum_options, link)
        .into_iter()
        .filter(|candidate| eligible(candidate.config.lens))
        .collect();
    if let Some(recognition) = diagnostics
        .as_deref_mut()
        .and_then(|diagnostics| diagnostics.recognition.as_mut())
    {
        compare_configurations(profile, &all_enumerated, recognition)?;
    }

    let limit = options.capped_limit();
    let mut plans = Vec::new();
    for candidate in all_enumerated
        .into_iter()
        .filter(|candidate| candidate.lens_rank < limit)
    {
        let lens = candidate.config.lens;
        let result = plan(profile, candidate.config)?;
        if let Some(diagnostics) = diagnostics.as_deref_mut() {
            diagnostics.configurations += 1;
            diagnostics.plans += usize::from(result.is_ok());
            diagnostics.candidates.push(CandidateDiagnostic {
                candidate_id: candidate.candidate_id,
                lens,
                primary: candidate.primary,
                rejection_stage: if result.is_ok() {
                    RejectionStage::None
                } else {
                    RejectionStage::PlanRejected
                },
                plan_rejection: result.as_ref().err().copied(),
                observation: None,
                score: None,
                distilled_upper_bound: None,
            });
        }
        if let Ok(plan) = result {
            plans.push(plan);
        }
    }
    Ok(plans)
}

pub(super) fn validated_candidates(
    profile: &Checkpoint,
    eligible: impl Fn(Lens) -> bool,
    diagnostics: Option<&mut SelectionDiagnostics>,
) -> Result<Vec<ProductBuildPlan>> {
    validated_candidates_with_options(
        profile,
        EnumerationOptions::BASELINE_K1,
        eligible,
        diagnostics,
    )
}

pub(super) fn encode_candidate(
    profile: &Checkpoint,
    plan: &ProductBuildPlan,
    enriched: bool,
    diagnostics: Option<&mut SelectionDiagnostics>,
) -> Option<Observation> {
    let result = sampled_observation_result(profile, plan, enriched);
    if let Some(diagnostics) = diagnostics {
        let status = result
            .as_ref()
            .err()
            .copied()
            .unwrap_or(ObservationStatus::Ready);
        let id = candidate_id(profile, &plan.config);
        diagnostics.record_observation(&id, status);
    }
    result.ok()
}

pub(super) fn rank_sampled(
    profile: &Checkpoint,
    plan: &ProductBuildPlan,
    model: &Model,
    mut diagnostics: Option<&mut SelectionDiagnostics>,
) -> Option<f32> {
    let input = encode_candidate(
        profile,
        plan,
        model.uses_evidence(),
        diagnostics.as_deref_mut(),
    )?;
    let lens = plan.config.lens;
    let cutoff = model.cutoff(lens);
    let logit = model.rank_score(&input, crate::analysis::deep_sets::distilled_enabled());
    if let Some(diagnostics) = diagnostics {
        let id = candidate_id(profile, &plan.config);
        diagnostics.record_rank(&id, logit, cutoff, true, model.artifact_identity());
    }
    logit.map(|r| r.0).filter(|value| *value > cutoff)
}

/// Rank only validated plans with explicit enumeration options.
pub(super) fn model_ranked_with_options(
    profile: &Checkpoint,
    policy: &DeepSetsPolicy,
    options: EnumerationOptions,
    eligible: impl Fn(Lens) -> bool,
    mut diagnostics: Option<&mut SelectionDiagnostics>,
) -> Result<Option<(ProductBuildPlan, Vec<Lens>)>> {
    if let Some(diagnostics) = diagnostics.as_deref_mut() {
        diagnostics.sample_count = profile.joint_sample.0.len();
    }
    if !matches!(profile.scope.dataset, DatasetKey::Csv { .. })
        || profile.rows_profiled == 0
        || profile.joint_sample.0.len() as u64 != profile.rows_profiled.min(SAMPLE_ROWS as u64)
    {
        return Ok(None);
    }
    let plans =
        validated_candidates_with_options(profile, options, eligible, diagnostics.as_deref_mut())?;
    let result = if profile.rows_profiled > SAMPLE_ROWS as u64 {
        let Some(model) = policy.sampled() else {
            if let Some(diagnostics) = diagnostics {
                diagnostics.model_unavailable();
            }
            return Ok(None);
        };
        let mut scored: Vec<_> = plans
            .into_iter()
            .filter_map(|plan| {
                let score = rank_sampled(profile, &plan, model, diagnostics.as_deref_mut())?;
                Some((score, plan))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let lenses = scored.iter().map(|(_, plan)| plan.config.lens).collect();
        scored.into_iter().next().map(|(_, mut plan)| {
            plan.reason = format!(
                "Ranked from a stable {SAMPLE_ROWS}-row sample of {} profiled records. {}",
                profile.rows_profiled, plan.reason
            );
            (plan, lenses)
        })
    } else {
        let Some(model) = policy.complete() else {
            if let Some(diagnostics) = diagnostics {
                diagnostics.model_unavailable();
            }
            return Ok(None);
        };
        let mut best = None;
        let cutoff = model.abstain_logit();
        let mut highest = cutoff;
        let mut declined = Vec::new();
        let mut lenses = Vec::new();
        for plan in plans {
            let candidate = candidate_features(profile, &plan.config);
            let lens = candidate.lens;
            let logit =
                model.rank_score(&candidate, crate::analysis::deep_sets::distilled_enabled());
            if let Some(diagnostics) = diagnostics.as_deref_mut() {
                let id = candidate_id(profile, &plan.config);
                diagnostics.record_observation(&id, ObservationStatus::Ready);
                diagnostics.record_rank(&id, logit, cutoff, candidate.eligible, model.identity());
            }
            if let Some(logit) = logit
                .map(|r| r.0)
                .filter(|&value| candidate.eligible && value > cutoff)
            {
                lenses.push(lens);
                if logit > highest {
                    highest = logit;
                    best = Some(plan);
                }
            } else if let Some((score, false)) = logit {
                if best.is_none() && lens == Lens::ChangeInvestigation {
                    declined.push((plan, candidate, score));
                }
            }
        }
        if let Some(trace) = diagnostics.as_deref_mut().filter(|_| best.is_none()) {
            trace.change_fallback = declined
                .into_iter()
                .filter_map(|(plan, candidate, score)| {
                    let roles = resolve_roles(profile, &plan.config).ok()?;
                    if weekly_support::assess(profile, roles) != Some(weekly_support::Support::Recurring) {
                        return None;
                    }
                    model
                        .change_fallback(&candidate, score)
                        .map(|value| (value, plan))
                })
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, mut plan)| {
                    plan.reason = format!(
                        "Model abstained. Two or more groups have repeated numeric observations in both weeks. {}",
                        plan.reason
                    );
                    plan
                });
        }
        best.map(|plan| (plan, lenses))
    };
    if let Some(diagnostics) = diagnostics {
        let selected = result
            .as_ref()
            .map(|(plan, _)| (candidate_id(profile, &plan.config), plan.config.lens));
        diagnostics.finish(selected, false);
    }
    Ok(result)
}

#[cfg(test)]
pub(super) fn model_ranked(
    profile: &Checkpoint,
    policy: &DeepSetsPolicy,
    eligible: impl Fn(Lens) -> bool,
) -> Result<Option<(ProductBuildPlan, Vec<Lens>)>> {
    model_ranked_with_options(
        profile,
        policy,
        EnumerationOptions::BASELINE_K1,
        eligible,
        None,
    )
}

pub(super) fn combined_configs(profile: &Checkpoint) -> impl Iterator<Item = ProductBuildConfig> {
    [change_config(profile), link_config(profile)]
        .into_iter()
        .flatten()
}

fn change_config(profile: &Checkpoint) -> Option<ProductBuildConfig> {
    change_configs(profile, 1).into_iter().next()
}

/// Keep manually selectable products when automatic evidence is insufficient.
/// Completed CSVs expose the same correlated field pair as the planner.
pub(super) fn profile_products(profile: &Checkpoint, complete: bool) -> Vec<DatasetProduct> {
    let mut result = super::eligibility::products(
        &profile.scope.dataset,
        &profile.columns,
        profile.rows_profiled,
        profile.stored_value_bytes,
        complete,
    );
    if !complete || !matches!(profile.scope.dataset, DatasetKey::Csv { .. }) {
        return result;
    }
    if let Some(config) = change_config(profile) {
        if let Some(product) = result
            .iter_mut()
            .find(|p| p.lens == Lens::ChangeInvestigation)
        {
            let support = resolve_roles(profile, &config)
                .ok()
                .and_then(|roles| weekly_support::assess(profile, roles));
            let scope = config.scope;
            product.order_field = scope.order_field;
            product.group_field = scope.group_field;
            product.measure_field = scope.target_field;
            product.fields = scope.fields;
            product.status = ProductStatus::Available;
            product.reason = match support {
                Some(weekly_support::Support::Mix) => weekly_support::MIX_NOTE,
                Some(weekly_support::Support::Recurring) =>
                    "At least two groups have repeated measurements in both weeks. Verify the comparison on build.",
                _ => "Dates, groups and a varying measure overlap in the profile. Verify the weekly groups on build.",
            }.to_owned();
        }
    }
    if let Some(config) = link_config(profile) {
        if let Some(product) = result.iter_mut().find(|p| p.lens == Lens::EntityLinkReview) {
            product.fields = config.scope.fields;
            product.status = ProductStatus::Available;
            product.reason =
                "Repeated value pairs in the profile support a match review.".to_owned();
            if profile.rows_profiled > analysis::MAX_ANALYSIS_ROWS as u64
                || profile.stored_value_bytes > analysis::MAX_ANALYSIS_BYTES as u64
            {
                product.reason.push_str(" Bounded source preview.");
            }
        }
    }
    result
}

pub(super) fn link_config(profile: &Checkpoint) -> Option<ProductBuildConfig> {
    link_config_diagnosed(profile, None)
}

fn link_config_diagnosed(
    profile: &Checkpoint,
    diagnostics: Option<&mut value_pairs::Diagnostics>,
) -> Option<ProductBuildConfig> {
    let mut scope = profile.scope.clone();
    scope.fields = value_pairs::strongest_diagnosed(profile, diagnostics)?
        .map(|index| role_name(profile, index))
        .into();
    Some(ProductBuildConfig::new(
        scope,
        Lens::EntityLinkReview,
        RunMode::Continue,
        profile.job_id.clone(),
    ))
}

fn candidate_features(profile: &Checkpoint, config: &ProductBuildConfig) -> CandidateSet {
    let scope = &config.scope;
    let fields: Vec<_> = profile
        .columns
        .iter()
        .enumerate()
        .filter(|(_, column)| scope.fields.contains(&column.column.name))
        .collect();
    let columns = fields
        .iter()
        .map(|&(_, column)| {
            let name = Some(column.column.name.as_str());
            let target = scope.target_field.as_deref() == name;
            deep_sets::field_features(
                column.policy_signals(profile.rows_profiled),
                [
                    scope.order_field.as_deref() == name,
                    scope.group_field.as_deref() == name,
                    target && !config.lens.requires_target(),
                    config.lens == Lens::EntityLinkReview,
                    target && config.lens.requires_target(),
                ],
            )
        })
        .collect();
    let mut pairs = Vec::new();
    for (first, &(left, _)) in fields.iter().enumerate() {
        for &(right, _) in &fields[first + 1..] {
            pairs.push(profile.joint_sample.observed_pair(left, right));
        }
    }
    CandidateSet {
        lens: config.lens,
        eligible: true,
        columns,
        pairs,
    }
}

fn distinct(roles: Roles) -> bool {
    let order = roles.order.map(|(index, _)| index);
    let target = roles.target.map(|(index, _)| index);
    (order.is_none() || order != roles.group && order != target)
        && (roles.group.is_none() || roles.group != target)
}

fn resolve_roles(profile: &Checkpoint, config: &ProductBuildConfig) -> Result<Roles, &'static str> {
    let scope = &config.scope;
    let lens = config.lens;
    let rows = profile.rows_profiled;
    let find = |field: &str| {
        let index = profile
            .columns
            .iter()
            .position(|column| column.column.name == field)
            .ok_or("A selected field is missing from this revision.")?;
        if !scope.fields.is_empty() && !scope.fields.iter().any(|value| value == field) {
            return Err("Include each role field in the selected fields.");
        }
        Ok(index)
    };
    if scope.fields.iter().any(|field| {
        !profile
            .columns
            .iter()
            .any(|column| column.column.name == *field)
    }) {
        return Err("A selected field is missing from this revision.");
    }
    let order = scope.order_field.as_deref().map(find).transpose()?;
    let group = scope.group_field.as_deref().map(find).transpose()?;
    let target = scope.target_field.as_deref().map(find).transpose()?;
    let uses_order =
        lens.requires_target() || matches!(lens, Lens::Pulse | Lens::ChangeInvestigation);
    let uses_group = uses_order || lens == Lens::Ensemble;
    if order.is_some() && !uses_order
        || group.is_some() && !uses_group
        || target.is_some() && !uses_group
    {
        return Err("This product uses a different set of field roles.");
    }
    if matches!(lens, Lens::Pulse | Lens::ChangeInvestigation) && order.is_none() {
        return Err("Choose a date or ordered field.");
    }
    if matches!(lens, Lens::Ensemble | Lens::ChangeInvestigation) && group.is_none() {
        return Err("Choose a group field.");
    }
    if (lens.requires_target() || lens == Lens::ChangeInvestigation) && target.is_none() {
        return Err(if lens.requires_target() {
            "Choose an outcome field."
        } else {
            "Choose a numeric measure."
        });
    }
    if lens == Lens::Pulse && matches!(scope.dataset, DatasetKey::Bbk { session_id: None }) {
        return Err("Open a single BBK session to build its trend.");
    }
    let group = group
        .map(|index| {
            let column = &profile.columns[index];
            (column.recurring_groups_for_revision(&profile.scope.revision, rows) >= 2
                && covers(rows - column.column.missing, rows))
            .then_some(index)
            .ok_or("Choose a populated group field with at least two recurring groups.")
        })
        .transpose()?;
    let order = order
        .map(|index| {
            order_kind(&profile.columns[index], rows)
                .map(|kind| (index, kind))
                .ok_or("Choose a consistently usable date or integer order field.")
        })
        .transpose()?;
    if lens == Lens::ChangeInvestigation
        && order.is_none_or(|(index, kind)| {
            kind != ValueKind::Temporal || !profile.columns[index].dated_comparison(rows)
        })
    {
        return Err("Choose a date field with adjacent weeks.");
    }
    let target = target
        .map(|index| {
            let column = &profile.columns[index];
            if lens.requires_target() {
                let present = rows - column.column.missing;
                if present < MIN_LABELED_ROWS || column.column.distinct_at_least < 2 {
                    return Err(
                        "The selected outcome needs at least 40 populated, varying labels.",
                    );
                }
                if column.column.numeric == present {
                    Ok((index, ValueKind::Numeric))
                } else if column.binary_target() {
                    Ok((index, ValueKind::Present))
                } else {
                    Err("Choose a numeric outcome or a supported two-label outcome.")
                }
            } else if measure(column, rows) {
                Ok((index, ValueKind::Numeric))
            } else {
                Err("Choose a populated, varying numeric measure.")
            }
        })
        .transpose()?;
    let roles = Roles {
        order,
        group,
        target,
    };
    if !distinct(roles) {
        return Err("Choose different fields for the group, order and measure or outcome.");
    }
    Ok(roles)
}

fn validate_features(
    profile: &Checkpoint,
    config: &ProductBuildConfig,
    roles: Roles,
    bounded: bool,
) -> Result<(), &'static str> {
    let lens = config.lens;
    let include = |index: usize| {
        config.scope.fields.is_empty()
            || config
                .scope
                .fields
                .contains(&profile.columns[index].column.name)
    };
    if lens == Lens::Ensemble
        && roles.target.is_none()
        && !bounded
        && profile.columns.iter().enumerate().any(|(index, column)| {
            roles.group != Some(index) && include(index) && column.column.numeric >= 2
        })
    {
        return Err("Choose a measure or deselect numeric fields to compare record counts.");
    }
    let recorded_bbk = lens == Lens::Nexus
        && matches!(
            config.scope.dataset,
            DatasetKey::Bbk {
                session_id: Some(_)
            }
        )
        && ["unit", "turn"].into_iter().all(|name| {
            profile
                .columns
                .iter()
                .position(|column| column.column.name == name)
                .is_some_and(include)
        });
    if matches!(lens, Lens::Resolve | Lens::Nexus | Lens::EntityLinkReview)
        && !recorded_bbk
        && !profile.columns.iter().enumerate().any(|(index, column)| {
            include(index)
                && column.column.temporal == 0
                && column.column.distinct_at_least >= 2
                && if lens == Lens::Nexus {
                    column.groups() >= 1
                } else {
                    column.comparable_block()
                }
        })
    {
        return Err("Select a comparable field with shared values.");
    }
    let Some((target, target_kind)) = roles.target.filter(|_| lens.requires_target()) else {
        return Ok(());
    };
    if bounded {
        return Err("Outcome evaluation needs a complete source within 4,096 rows and 16 MiB.");
    }
    match &config.scope.dataset {
        DatasetKey::Bbk {
            session_id: Some(_),
        } => {
            return Err("Use independent BBK sessions for outcome evaluation.");
        }
        DatasetKey::Bbk { session_id: None }
            if profile.columns[target].column.name != "outcome" =>
        {
            return Err("Select the outcome field to evaluate completed BBK sessions.");
        }
        _ => {}
    }
    if lens == Lens::ModelReadiness {
        return Ok(());
    }
    if roles.group.is_some() && roles.order.is_some()
        || target_kind == ValueKind::Numeric && (roles.group.is_some() || roles.order.is_some())
    {
        return Err("This outcome evaluation does not support the selected holdout configuration.");
    }
    for (index, column) in profile.columns.iter().enumerate() {
        if index == target
            || !include(index)
            || roles.group == Some(index)
            || roles.order.is_some_and(|(field, _)| field == index)
        {
            continue;
        }
        if column.named(&["outcome", "target", "label", "status"])
            || profile.joint_sample.target_copy(index, target)
        {
            return Err("Remove fields that reveal or may duplicate the outcome.");
        }
    }
    Ok(())
}

fn display_method(lens: Lens, roles: Roles, bounded: bool) -> (&'static str, &'static [Lens]) {
    match lens {
        Lens::Pulse
            if roles
                .order
                .is_some_and(|(_, kind)| kind == ValueKind::Temporal) =>
        {
            let method = if roles.target.is_some() {
                if bounded {
                    "Monday UTC weeks with arithmetic means and record counts."
                } else {
                    "Monday UTC weeks with arithmetic means and record counts. A regular series may qualify for a one-step neural forecast."
                }
            } else {
                "Monday UTC weeks with record counts."
            };
            (method, &[Lens::Pulse])
        }
        Lens::Pulse => {
            let method = if bounded || roles.target.is_none() {
                "Explicit integer sequence bounds."
            } else {
                "Explicit integer sequence bounds. A regular series may qualify for a one-step neural forecast."
            };
            (method, &[Lens::Pulse])
        }
        Lens::Ensemble => (
            if roles.target.is_some() {
                "Group counts and arithmetic means."
            } else {
                "Group counts."
            },
            &[Lens::Ensemble],
        ),
        Lens::ChangeInvestigation => (
            "Compare arithmetic means across the two latest adjacent UTC weeks and their shared groups.",
            &[Lens::Pulse, Lens::Ensemble],
        ),
        Lens::Sentinel => (
            "Check gaps and repeated values. Eligible numeric fields also support learned anomaly detection.",
            &[Lens::Sentinel],
        ),
        Lens::Spectrum => (
            "Field coverage, type and distinct-value summaries.",
            &[Lens::Spectrum],
        ),
        Lens::Resolve => (
            "Review shared values and possible links learned from recurring field combinations.",
            &[Lens::Resolve],
        ),
        Lens::Nexus => (
            "Relationship graph from comparable values or recorded BBK links.",
            &[Lens::Nexus],
        ),
        Lens::EntityLinkReview => (
            "Review shared-value match candidates and their relationships.",
            &[Lens::Resolve, Lens::Nexus],
        ),
        Lens::Oracle => (
            "Compare a held-out outcome assessment against independent baselines.",
            &[Lens::Oracle],
        ),
        Lens::ModelReadiness => (
            "Check target coverage and leakage, then assess eligible outcomes against baselines.",
            &[Lens::Sentinel, Lens::Oracle],
        ),
        _ => ("Deterministic dataset analysis.", &[]),
    }
}

/// Only a complete, ordered, categorical CSV can receive an early partition
/// check. Keep grouped, numeric and sampled plans on their existing paths.
pub(super) fn preview_fields(
    profile: &Checkpoint,
    config: &ProductBuildConfig,
) -> Option<(usize, usize)> {
    if config.lens != Lens::ModelReadiness
        || !matches!(profile.scope.dataset, DatasetKey::Csv { .. })
        || profile.rows_profiled > SAMPLE_ROWS as u64
        || config.scope.group_field.is_some()
    {
        return None;
    }
    let roles = resolve_roles(profile, config).ok()?;
    let (target, ValueKind::Present) = roles.target? else {
        return None;
    };
    Some((target, roles.order?.0))
}

pub(super) fn plan(
    profile: &Checkpoint,
    config: ProductBuildConfig,
) -> Result<Result<ProductBuildPlan, &'static str>> {
    if config.validate().is_err()
        || config.profile_job_id != profile.job_id
        || config.scope.dataset != profile.scope.dataset
        || config.scope.revision != profile.scope.revision
    {
        return Ok(Err(
            "The source or configured profile changed. Review the current dataset.",
        ));
    }
    if profile.rows_profiled == 0 || profile.joint_sample.0.is_empty() {
        return Ok(Err("Stored rows are required to validate a product build."));
    }
    let roles = match resolve_roles(profile, &config) {
        Ok(roles) => roles,
        Err(reason) => return Ok(Err(reason)),
    };
    let mut joint = profile.joint_sample.coverage(roles);
    let adequate_joint_coverage = if config.lens.requires_target() {
        let minimum = if joint.evaluated == profile.rows_profiled {
            MIN_LABELED_ROWS
        } else {
            8
        };
        joint.eligible >= minimum && (roles.group.is_none() || joint.supported_groups >= 2)
    } else {
        joint.covers(roles)
    };
    if !adequate_joint_coverage {
        return Ok(Err(
            "Too few profiled rows have usable values for these roles together. Edit the selected fields.",
        ));
    }
    let bounded = profile.rows_profiled > analysis::MAX_ANALYSIS_ROWS as u64
        || profile.stored_value_bytes > analysis::MAX_ANALYSIS_BYTES as u64;
    if let Err(reason) = validate_features(profile, &config, roles, bounded) {
        return Ok(Err(reason));
    }
    // Manual review can use one shared attribute. An older profile only
    // establishes co-presence when its retained sample lacks classification.
    let link_pair = config.lens == Lens::EntityLinkReview && config.scope.fields.len() == 2;
    let classified_link_pair = link_pair && profile.joint_sample.classifies_attributes();
    let mut link_conflict = None;
    let mut uncorroborated = false;
    if link_pair {
        let indices: Vec<_> = profile
            .columns
            .iter()
            .enumerate()
            .filter_map(|(i, c)| config.scope.fields.contains(&c.column.name).then_some(i))
            .collect();
        joint.eligible = profile
            .joint_sample
            .0
            .values()
            .filter(|row| {
                indices.iter().all(|&i| {
                    if classified_link_pair {
                        row.has_link_value(i)
                    } else {
                        row.supports(i, ValueKind::Present)
                    }
                })
            })
            .count() as u64;
        if classified_link_pair && indices.len() == 2 {
            if joint.evaluated == profile.rows_profiled {
                let [left, right] = [indices[0], indices[1]];
                let pair = deep_sets::pair_features(profile.joint_sample.0.values().map(|row| {
                    (row.has_link_value(left) && row.has_link_value(right))
                        .then(|| (row.fingerprints[left], row.fingerprints[right]))
                }));
                uncorroborated = pair[2] == 0.0;
            }
            link_conflict = value_pairs::pair_conflicts(profile, indices[0], indices[1])
                .filter(|disclosure| disclosure.has_conflicts());
        }
    }
    let covers_source = supports_full_source(config.lens) || !bounded;
    let mut coverage = ProductBuildCoverage::new(
        profile.rows_profiled,
        covers_source,
        joint.evaluated,
        joint.eligible,
    );
    if !supports_full_source(config.lens) {
        coverage.max_input_rows = Some(analysis::MAX_ANALYSIS_ROWS as u64);
        coverage.max_input_bytes = Some(analysis::MAX_ANALYSIS_BYTES as u64);
    }
    let mut result = ProductBuildPlan::new(config.canonical(), coverage);
    let (method, contributing) = display_method(result.config.lens, roles, bounded);
    result.method = method.to_owned();
    result.contributing_lenses = contributing.to_vec();
    result.facts.push(ProductBuildFact::ProfiledColumns {
        count: profile.columns.len() as u64,
    });
    if let Some((index, _)) = roles.target {
        let column = &profile.columns[index].column;
        let fact = if result.config.lens.requires_target() {
            ProductBuildFact::ExplicitOutcome {
                labeled_rows: profile.rows_profiled - column.missing,
            }
        } else {
            ProductBuildFact::NumericVariation {
                count: column.numeric,
                distinct_at_least: column.distinct_at_least,
            }
        };
        result.facts.push(fact);
    }
    result.reason = match (roles.order, roles.group, roles.target) {
        (None, None, None) if classified_link_pair => format!(
            "{} of {} evaluated records have usable values in both selected fields. Review repeated pairs before inferring identity.",
            joint.eligible, joint.evaluated
        ),
        (None, None, None) if link_pair => format!(
            "{} of {} evaluated records are populated in both selected fields. The profile sample lacks complete link-value classification. The build checks comparable values.",
            joint.eligible, joint.evaluated
        ),
        (None, None, None) if result.config.lens == Lens::Sentinel => {
            let count = profile
                .columns
                .iter()
                .map(|column| column.column.missing)
                .sum::<u64>();
            result.facts.push(ProductBuildFact::MissingCells { count });
            format!(
                "{count} blank cells in {} profiled records.",
                profile.rows_profiled
            )
        }
        (None, None, None) => format!(
            "{} columns profiled across {} records.",
            profile.columns.len(),
            profile.rows_profiled
        ),
        (_, _, _) => {
            let mut facts = format!(
                "{} of {} evaluated records have usable values for the selected roles",
                joint.eligible, joint.evaluated
            );
            if let Some((index, kind)) = roles.order {
                let column = &profile.columns[index];
                let usable = if kind == ValueKind::Temporal {
                    column.column.temporal
                } else {
                    column.integer_values
                };
                result.facts.push(ProductBuildFact::UsableOrder {
                    count: usable,
                    weeks_at_least: column.weeks.len() as u64,
                });
                facts.push_str(&format!(" · {usable} usable order values"));
            }
            if let Some(index) = roles.group {
                let count = profile.columns[index]
                    .recurring_groups_for_revision(&profile.scope.revision, profile.rows_profiled);
                result.facts.push(ProductBuildFact::RecurringGroups {
                    count: count as u64,
                    sample_groups: joint.supported_groups as u64,
                });
                facts.push_str(&format!(" · {count} recurring groups"));
            }
            facts
        }
    };
    if result.config.lens == Lens::ChangeInvestigation {
        match weekly_support::assess(profile, roles) {
            Some(weekly_support::Support::Mix) =>
                result.limitations.push(weekly_support::MIX_NOTE.to_owned()),
            Some(weekly_support::Support::Insufficient) =>
                result.limitations.push("One week has fewer than two measurements with a group. Choose a different grouping or measure.".to_owned()),
            _ => {}
        }
    }
    if uncorroborated {
        result.limitations.push("No reviewable pair repeats both selected values together. A shared value in one field alone does not establish a match.".to_owned());
    }
    if let Some(disclosure) = link_conflict {
        result.limitations.push(format!(
            "Identity conflict disclosure: {} left and {} right value(s) span multiple labels across {} sampled rows. Resolve conflicting labels before linking.",
            disclosure.left_multi_label_values,
            disclosure.right_multi_label_values,
            disclosure.conflicting_rows
        ));
    }
    if joint.evaluated < profile.rows_profiled
        && (link_pair || roles.group.is_some() || roles.order.is_some() || roles.target.is_some())
    {
        result.limitations.push(
            "Joint role coverage comes from a bounded, deterministic profile sample.".to_owned(),
        );
    }
    if !covers_source {
        result
            .limitations
            .push("This recipe reads a bounded window of up to 4,096 rows and 16 MiB.".to_owned());
    }
    if result.config.lens == Lens::Pulse
        && roles
            .order
            .is_some_and(|(_, kind)| kind == ValueKind::Temporal)
    {
        result.coverage.display_limit = Some(analysis::TABLE_LIMIT as u64);
        result.limitations.push(format!(
            "The result displays up to {} series-week combinations.",
            analysis::TABLE_LIMIT
        ));
        if result.config.scope.fields.iter().any(|field| {
            ![
                &result.config.scope.order_field,
                &result.config.scope.group_field,
                &result.config.scope.target_field,
            ]
            .into_iter()
            .flatten()
            .any(|role| role == field)
        }) {
            result
                .limitations
                .push("Extra selected fields supply profile and evidence context.".to_owned());
        }
    }
    if result.config.lens.requires_target() {
        result.limitations.push(
            "Holdout and leakage checks still determine model qualification during the build."
                .to_owned(),
        );
    }
    let canonical = serde_json::to_string(&(
        &result.config.scope,
        result.config.lens,
        result.config.mode,
        RECIPE_VERSION,
    ))?;
    result.config_hash = super::hash(&[&canonical]);
    result.plan_id = super::hash(&[
        &result.config_hash,
        &profile.job_id,
        POLICY_VERSION,
        RECOMMENDATION_POLICY,
    ]);
    result.profile_policy_version = POLICY_VERSION.to_owned();
    result.recipe_version = RECIPE_VERSION.to_owned();
    result.recommendation_policy_version = RECOMMENDATION_POLICY.to_owned();
    Ok(Ok(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetRef;

    fn checkpoint(
        fields: &[&str],
        rows: u64,
        value: impl Fn(u64, &str) -> Option<String>,
    ) -> Checkpoint {
        let key = DatasetKey::Csv {
            id: "fixture".to_owned(),
        };
        let scope = AnalysisScope::new(key.clone(), "rev".to_owned());
        let dataset = DatasetRef::new(
            key,
            "Synthetic observations".to_owned(),
            scope.revision.clone(),
            fields.iter().map(|field| (*field).to_owned()).collect(),
        );
        let mut checkpoint = Checkpoint::new(scope, &dataset, "profile-fixture".to_owned());
        for index in 0..rows {
            let values = fields.iter().map(|field| value(index, field)).collect();
            let row = AnalysisRow::new(index.to_string(), values);
            checkpoint
                .joint_sample
                .observe(&mut checkpoint.columns, &row);
        }
        checkpoint.rows_profiled = rows;
        checkpoint.total_rows = Some(rows);
        checkpoint
    }

    #[test]
    fn change_admission_uses_joint_latest_week_support_before_scoring() {
        let student = DeepSetsPolicy::from_json(include_bytes!(
            "../../../../../../services/api-host/models/students/analysis-deep-sets.json"
        ))
        .unwrap();
        for rows in [60, 120, 256] {
            // Whole-table coverage remains high. Only one group + numeric row
            // survives in the latest week, despite four dated observations.
            let profile = checkpoint(&["date", "region", "amount"], rows, |i, field| {
                let i = rows - i - 1;
                match field {
                    "date" => Some(
                        if i < rows - 4 {
                            "2026-08-03"
                        } else {
                            "2026-08-10"
                        }
                        .into(),
                    ),
                    "region" => (i != rows - 3).then(|| format!("area-{}", i % 2)),
                    _ => (i < rows - 2).then(|| (i % 12).to_string()),
                }
            });
            let mut diagnostics = SelectionDiagnostics::default();
            let result = model_ranked_with_options(
                &profile,
                &student,
                EnumerationOptions::BASELINE_K1,
                |lens| lens == Lens::ChangeInvestigation,
                Some(&mut diagnostics),
            )
            .unwrap();
            assert!(result.is_none());
            assert_eq!(diagnostics.score_calls, 0);
            assert!(diagnostics.change_fallback.is_none());
            assert!(profile_products(&profile, true).iter().any(|product| {
                product.lens == Lens::ChangeInvestigation
                    && product.status == ProductStatus::Available
            }));
        }
    }

    #[test]
    fn automatic_change_prefers_recurring_cohorts_but_manual_mix_stays_valid() {
        let mut profile = checkpoint(
            &["other", "date", "region", "cohort", "price"],
            60,
            |i, field| {
                Some(match field {
                    "other" => "2025-12-01".into(),
                    "date" => if i < 30 { "2026-08-03" } else { "2026-08-10" }.into(),
                    "region" => format!("area-{}", i / 30),
                    "cohort" => format!("team-{}", i % 2),
                    _ => (i % 13).to_string(),
                })
            },
        );
        let configs = change_configs(&profile, 2);
        assert_eq!(configs.len(), 2);
        assert_eq!(configs[0].scope.group_field.as_deref(), Some("cohort"));
        assert_eq!(configs[1].scope.group_field.as_deref(), Some("region"));
        let manual = plan(&profile, configs[1].clone()).unwrap().unwrap();
        assert!(manual
            .limitations
            .iter()
            .any(|s| s == weekly_support::MIX_NOTE));
        // A partial prefix cannot rule out a cohort in an unread page.
        profile.total_rows = Some(100);
        let roles = resolve_roles(&profile, &configs[0]).unwrap();
        assert_eq!(weekly_support::assess(&profile, roles), None);
    }

    #[test]
    fn complete_student_and_statistical_fallback_require_distinct_evidence() {
        let student = DeepSetsPolicy::from_json(include_bytes!(
            "../../../../../../services/api-host/models/students/analysis-deep-sets.json"
        ))
        .unwrap();
        let rank = |profile: &Checkpoint| {
            let mut trace = SelectionDiagnostics::default();
            let result = model_ranked_with_options(
                profile,
                &student,
                EnumerationOptions::BASELINE_K1,
                |lens| lens == Lens::ChangeInvestigation,
                Some(&mut trace),
            )
            .unwrap();
            assert_eq!(trace.score_calls, 1);
            (result.is_some(), trace.change_fallback.is_some())
        };
        for rows in [60, 120, 256] {
            for (variant, expected) in [
                ("matched", (true, false)),
                ("mix", (false, true)),
                ("disjoint", (false, false)),
            ] {
                let mut profile = checkpoint(&["date", "region", "amount"], rows, |i, field| {
                    let later = i >= rows / 2;
                    let day = 3 + 7 * i / rows + 7 * u64::from(later);
                    let group = match variant {
                        "matched" => i % 4,
                        "mix" => u64::from(i % 5 >= if later { 4 } else { 1 }),
                        _ => u64::from(later),
                    };
                    Some(match field {
                        "date" => format!("2026-08-{day:02}"),
                        "region" => format!("area-{group}"),
                        _ if variant == "matched" => {
                            (30 + i % 6 + 8 * u64::from(later)).to_string()
                        }
                        _ => if group == 0 { "80" } else { "20" }.into(),
                    })
                });
                assert_eq!(rank(&profile), expected, "{variant} {rows}");
                profile.joint_sample.drop_week_detail();
                let encoded = serde_json::to_value(profile).unwrap();
                let reopened: Checkpoint = serde_json::from_value(encoded).unwrap();
                assert_eq!(rank(&reopened), (expected.0, false));
            }
        }
    }

    #[test]
    fn incident_recipe_pins_grouped_weekly_method_and_discloses_display_limit() {
        let fields = [
            "event_id",
            "event_time",
            "device_id",
            "site",
            "downtime_minutes",
            "status_code",
        ];
        let value = |index: u64, field: &str| {
            Some(match field {
                "event_id" => index.to_string(),
                "event_time" => [
                    "2026-10-19",
                    "2026-10-26",
                    "2026-11-02",
                    "2026-11-09",
                    "2026-11-16",
                    "2026-11-23",
                ][(index / 40) as usize]
                    .to_owned(),
                "device_id" => format!("device-{}", index % 18),
                "site" => ["North", "Central", "South"][(index % 3) as usize].to_owned(),
                "downtime_minutes" => (index % 28 + 3).to_string(),
                "status_code" => (index % 3).to_string(),
                _ => unreachable!(),
            })
        };
        let first = checkpoint(&fields, 240, value);
        let mut reversed = fields;
        reversed.reverse();
        let second = checkpoint(&reversed, 240, value);
        let plan = suggest(&first).unwrap().unwrap();
        assert_eq!(plan, suggest(&second).unwrap().unwrap());
        assert_eq!(plan.config.lens, Lens::Pulse);
        assert_eq!(plan.config.mode, RunMode::Continue);
        assert_eq!(plan.config.scope.order_field.as_deref(), Some("event_time"));
        assert_eq!(plan.config.scope.group_field.as_deref(), Some("site"));
        assert_eq!(
            plan.config.scope.target_field.as_deref(),
            Some("downtime_minutes")
        );
        assert_eq!(plan.coverage.eligible_rows, 240);
        assert!(plan.coverage.full_source);
        assert_eq!(plan.coverage.display_limit, Some(12));
        assert!(plan.method.contains("Monday UTC"));
        assert!(plan.method.contains("forecast"));
        let mut custom = plan.config;
        custom.scope.fields.reverse();
        let reordered = super::plan(&first, custom).unwrap().unwrap();
        assert_eq!(
            reordered.plan_id, plan.plan_id,
            "unordered field choices retain identity"
        );
    }

    #[test]
    fn marginal_coverage_does_not_substitute_for_joint_eligibility() {
        let profile = checkpoint(
            &["event_time", "elapsed_minutes"],
            100,
            |index, name| match name {
                "event_time" if index >= 20 => Some(
                    if index < 60 {
                        "2026-10-19"
                    } else {
                        "2026-10-26"
                    }
                    .to_owned(),
                ),
                "elapsed_minutes" if index < 80 => Some(index.to_string()),
                _ => None,
            },
        );
        let suggested = suggest(&profile).unwrap().unwrap();
        assert!(suggested.config.scope.target_field.is_none());
        let mut config = suggested.config;
        config.scope.fields.push("elapsed_minutes".to_owned());
        config.scope.target_field = Some("elapsed_minutes".to_owned());
        assert!(plan(&profile, config)
            .unwrap()
            .unwrap_err()
            .contains("together"));
    }

    #[test]
    fn offline_measure_comparison_preserves_the_production_plan() {
        let profile = checkpoint(
            &["date", "site", "amount", "cost", "price", "volume"],
            400,
            |index, field| {
                Some(match field {
                    "date" if index < 200 => "2026-10-19".to_owned(),
                    "date" => "2026-10-26".to_owned(),
                    "site" => format!("site-{}", index % 3),
                    "amount" => (index % 31).to_string(),
                    "cost" => (index % 23).to_string(),
                    "price" => (index % 17).to_string(),
                    _ => (index % 19).to_string(),
                })
            },
        );
        let eligible = |lens| lens == Lens::ChangeInvestigation;
        let baseline = validated_candidates(&profile, eligible, None).unwrap();
        let mut diagnostics = SelectionDiagnostics::offline(&profile);
        let actual = validated_candidates(&profile, eligible, Some(&mut diagnostics)).unwrap();
        assert_eq!(actual, baseline);
        assert_eq!(diagnostics.configurations, 1);
        assert_eq!(diagnostics.score_calls, 0);
        let comparisons = diagnostics.recognition.unwrap().comparisons;
        assert_eq!(comparisons.len(), 1 + ALTERNATIVE_LIMIT);
        assert!(comparisons[0].primary);
        assert_ne!(comparisons[0].fields, comparisons[1].fields);
        assert!(comparisons.iter().all(|item| {
            item.eligible_rows == Some(SAMPLE_ROWS as u64)
                && matches!(item.observation, Some(ObservationStatus::Ready))
        }));
    }

    #[test]
    fn equally_supported_measures_are_reported_and_exact_outcome_copies_are_rejected() {
        let profile = checkpoint(
            &["week", "cost_amount", "elapsed_minutes"],
            50,
            |index, field| {
                Some(if field == "week" {
                    if index < 25 {
                        "2026-10-19"
                    } else {
                        "2026-10-26"
                    }
                    .to_owned()
                } else {
                    index.to_string()
                })
            },
        );
        let plan = suggest(&profile).unwrap().unwrap();
        assert_eq!(
            plan.config.scope.target_field.as_deref(),
            Some("cost_amount")
        );
        assert_eq!(plan.alternatives, ["elapsed_minutes"]);

        let mut scope = profile.scope.clone();
        scope.fields = vec!["elapsed_minutes".to_owned(), "cost_amount".to_owned()];
        scope.target_field = Some("cost_amount".to_owned());
        let config = ProductBuildConfig::new(
            scope,
            Lens::Oracle,
            RunMode::Continue,
            profile.job_id.clone(),
        );
        assert!(super::plan(&profile, config)
            .unwrap()
            .unwrap_err()
            .contains("duplicate the outcome"));
    }

    #[test]
    fn larger_profile_joint_evidence_is_bounded_and_identifies_its_sample_scope() {
        let profile = checkpoint(&["event_time", "elapsed_minutes"], 1_000, |index, field| {
            Some(if field == "event_time" {
                if index % 2 == 0 {
                    "2026-10-19"
                } else {
                    "2026-10-26"
                }
                .to_owned()
            } else {
                index.to_string()
            })
        });
        let plan = suggest(&profile).unwrap().unwrap();
        assert_eq!(plan.coverage.source_rows, 1_000);
        assert_eq!(plan.coverage.evaluated_rows, SAMPLE_ROWS as u64);
        assert_eq!(plan.coverage.eligible_rows, SAMPLE_ROWS as u64);
        assert!(plan
            .limitations
            .iter()
            .any(|detail| detail.contains("profile sample")));
    }

    #[test]
    fn disjoint_repeats_warn_on_explicit_review_and_never_auto_select() {
        for joined in [false, true] {
            let fields = ["entity", "site"];
            let profile = checkpoint(&fields, 60, |i, f| {
                let id = match (f, i) {
                    ("entity", 1) => 0,
                    ("site", 1) if joined => 0,
                    ("site", 3) if !joined => 2,
                    _ => i,
                };
                Some(format!("{f}-{id}"))
            });
            if !joined {
                assert!(link_config(&profile).is_none());
            }
            let mut scope = profile.scope.clone();
            scope.fields = fields.map(str::to_owned).into();
            let config = ProductBuildConfig::new(
                scope,
                Lens::EntityLinkReview,
                RunMode::Continue,
                profile.job_id.clone(),
            );
            let plan = plan(&profile, config).unwrap().unwrap();
            assert_eq!(
                plan.limitations
                    .iter()
                    .any(|line| line.contains("repeats both")),
                !joined
            );
        }
    }

    #[test]
    fn partition_preview_only_reads_complete_manual_readiness_sources() {
        let fields = ["sequence", "outcome", "feature"];
        for count in [60, SAMPLE_ROWS as u64 + 1] {
            let profile = checkpoint(&fields, count, |i, f| {
                Some(if f == "outcome" {
                    if i % 2 == 0 { "clear" } else { "late" }.to_owned()
                } else {
                    i.to_string()
                })
            });
            let mut scope = profile.scope.clone();
            scope.fields = fields.map(str::to_owned).into();
            scope.target_field = Some("outcome".to_owned());
            scope.order_field = Some("sequence".to_owned());
            let config = ProductBuildConfig::new(
                scope,
                Lens::ModelReadiness,
                RunMode::Continue,
                profile.job_id.clone(),
            );
            assert_eq!(
                preview_fields(&profile, &config),
                (count == 60).then_some((1, 0))
            );
        }
    }

    #[test]
    fn resuming_unclassified_profile_rows_preserves_manual_link_review() {
        let fields = ["a", "b"];
        let version = |index: u64, field: &str| {
            Some(format!("v{}.{}", index / 3 + 1, u8::from(field == "b")))
        };
        let current = checkpoint(&fields, 24, version);
        assert!(link_config(&current).is_none());

        let mut encoded = serde_json::to_value(&current).unwrap();
        for row in encoded["joint_sample"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            assert_eq!(
                row.as_object_mut().unwrap().remove("non_attribute"),
                Some(serde_json::Value::from(3))
            );
        }
        let mut legacy: Checkpoint = serde_json::from_value(encoded).unwrap();
        let mut scope = legacy.scope.clone();
        scope.fields = fields.map(str::to_owned).into();
        let manual = ProductBuildConfig::new(
            scope,
            Lens::EntityLinkReview,
            RunMode::Continue,
            legacy.job_id.clone(),
        );

        for (profile, populated) in [(&current, 0), (&legacy, 24)] {
            assert!(link_config(profile).is_none());
            let plan = plan(profile, manual.clone()).unwrap().unwrap();
            assert_eq!(plan.coverage.eligible_rows, populated);
            assert_eq!(plan.reason.contains("populated in both"), populated != 0);
            assert_eq!(plan.reason.contains("have usable values"), populated == 0);
        }

        // Continue the same source, retaining the old sample rows and adding
        // classifications only for the newly read page.
        for index in 24..27 {
            let row = AnalysisRow::new(
                index.to_string(),
                fields.iter().map(|field| version(index, field)).collect(),
            );
            legacy.joint_sample.observe(&mut legacy.columns, &row);
        }
        legacy.rows_profiled = 27;
        legacy.total_rows = Some(27);
        let reopened: Checkpoint =
            serde_json::from_value(serde_json::to_value(legacy).unwrap()).unwrap();
        assert!(!reopened.joint_sample.classifies_attributes());
        assert!(reopened
            .joint_sample
            .0
            .values()
            .any(|row| row.non_attribute == Some(3)));
        assert!(link_config(&reopened).is_none());
        let plan = plan(&reopened, manual).unwrap().unwrap();
        assert_eq!(plan.coverage.eligible_rows, 27);
        assert!(plan
            .reason
            .contains("27 of 27 evaluated records are populated"));
    }

    #[test]
    fn link_classification_round_trips_the_current_numeric_mask() {
        let current = checkpoint(&["a", "b"], 24, |index, field| {
            Some(format!("entity-{field}-{}", index / 3))
        });
        let encoded = serde_json::to_value(current).unwrap();
        assert!(encoded["joint_sample"]
            .as_object()
            .unwrap()
            .values()
            .all(|row| row["non_attribute"] == 0));
        let reopened: Checkpoint = serde_json::from_value(encoded).unwrap();
        assert!(reopened.joint_sample.classifies_attributes());
        assert_eq!(link_config(&reopened).unwrap().scope.fields, ["a", "b"]);
    }

    #[test]
    fn row_and_byte_boundaries_255_256_257_4096_4097_48000_and_16_mib() {
        for count in [255_u64, 256, 257, 4_096, 4_097, 48_000] {
            let mut profile = checkpoint(
                &["date", "site", "amount", "entity_a", "entity_b"],
                count,
                |index, field| {
                    Some(match field {
                        "date" if index < count / 2 => "2026-10-19".to_owned(),
                        "date" => "2026-10-26".to_owned(),
                        "site" => format!("site-{}", index % 4),
                        "amount" => (10 + index % 31).to_string(),
                        "entity_a" => format!("A-{}", index / 3),
                        _ => format!("B-{}", index / 3),
                    })
                },
            );
            profile.stored_value_bytes = count * 48;
            let plans = validated_candidates_with_options(
                &profile,
                EnumerationOptions::BASELINE_K1,
                |_| true,
                None,
            )
            .unwrap();
            let change = plans
                .iter()
                .find(|p| p.config.lens == Lens::ChangeInvestigation)
                .unwrap();
            assert_eq!(change.coverage.source_rows, count);
            assert_eq!(
                change.coverage.evaluated_rows,
                count.min(SAMPLE_ROWS as u64)
            );
            assert!(change.coverage.full_source);

            let obs = sampled_observation_result(&profile, change, false);
            if count <= SAMPLE_ROWS as u64 {
                assert!(matches!(obs, Err(ObservationStatus::CompleteProfile)));
            } else {
                assert!(obs.is_ok());
            }

            let mut link_scope = profile.scope.clone();
            link_scope.fields = vec!["entity_a".to_owned(), "entity_b".to_owned()];
            let link_plan = plan(
                &profile,
                ProductBuildConfig::new(
                    link_scope,
                    Lens::EntityLinkReview,
                    RunMode::Continue,
                    profile.job_id.clone(),
                ),
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                link_plan.coverage.full_source,
                count <= analysis::MAX_ANALYSIS_ROWS as u64
            );
        }

        // Exact 16 MiB boundary on a small row count.
        let mut at_limit = checkpoint(&["entity_a", "entity_b"], 64, |index, field| {
            Some(format!("{field}-{}", index / 4))
        });
        at_limit.stored_value_bytes = analysis::MAX_ANALYSIS_BYTES as u64;
        let mut scope = at_limit.scope.clone();
        scope.fields = vec!["entity_a".to_owned(), "entity_b".to_owned()];
        let cfg = ProductBuildConfig::new(
            scope,
            Lens::EntityLinkReview,
            RunMode::Continue,
            at_limit.job_id.clone(),
        );
        let plan_at = plan(&at_limit, cfg.clone()).unwrap().unwrap();
        assert!(plan_at.coverage.full_source);

        at_limit.stored_value_bytes = analysis::MAX_ANALYSIS_BYTES as u64 + 1;
        let plan_over = plan(&at_limit, cfg).unwrap().unwrap();
        assert!(!plan_over.coverage.full_source);
        assert!(plan_over
            .limitations
            .iter()
            .any(|detail| detail.contains("16 MiB")));
    }

    #[test]
    fn comparison_uses_actual_winner_and_strongest_other_admitted_score() {
        let mut diagnostics = SelectionDiagnostics::default();
        for (id, lens, score, eligible) in [
            ("first", Lens::ChangeInvestigation, 1.0, true),
            ("masked", Lens::EntityLinkReview, 4.0, false),
            ("other", Lens::EntityLinkReview, 2.0, true),
            ("winner", Lens::ChangeInvestigation, 3.0, true),
        ] {
            diagnostics.candidates.push(CandidateDiagnostic {
                candidate_id: id.into(),
                lens,
                primary: true,
                rejection_stage: RejectionStage::None,
                plan_rejection: None,
                observation: None,
                score: None,
                distilled_upper_bound: None,
            });
            diagnostics.record_score(id, Some(score), 0., eligible, "fixture");
        }
        diagnostics.finish(Some(("winner".into(), Lens::ChangeInvestigation)), false);
        assert_eq!(
            diagnostics.comparison(),
            Some(LensComparison::Scored {
                selected: Lens::ChangeInvestigation,
                rival: Lens::EntityLinkReview,
                logits_micros: [3_000_000, 2_000_000],
            })
        );
    }

    #[test]
    fn k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids() {
        let profile = checkpoint(
            &["date", "site", "amount", "cost", "price", "volume"],
            400,
            |index, field| {
                Some(match field {
                    "date" if index < 200 => "2026-10-19".to_owned(),
                    "date" => "2026-10-26".to_owned(),
                    "site" => format!("site-{}", index % 3),
                    "amount" => (index % 31).to_string(),
                    "cost" => (index % 23).to_string(),
                    "price" => (index % 17).to_string(),
                    _ => (index % 19).to_string(),
                })
            },
        );
        let baseline = validated_candidates(&profile, |_| true, None).unwrap();
        let k1 = validated_candidates_with_options(
            &profile,
            EnumerationOptions::BASELINE_K1,
            |_| true,
            None,
        )
        .unwrap();
        assert_eq!(k1, baseline);
        assert_eq!(k1.len(), 1);

        let mut diag_k3 = SelectionDiagnostics::offline(&profile);
        let k3 = validated_candidates_with_options(
            &profile,
            EnumerationOptions::BOUNDED_K3,
            |_| true,
            Some(&mut diag_k3),
        )
        .unwrap();
        assert_eq!(k3.len(), 3);
        assert_eq!(k3[0], baseline[0]);
        assert_eq!(diag_k3.candidates.len(), 3);
        let ids: BTreeSet<_> = diag_k3
            .candidates
            .iter()
            .map(|c| c.candidate_id.as_str())
            .collect();
        assert_eq!(ids.len(), 3);
        assert!(diag_k3.candidates[0].primary);
        assert!(!diag_k3.candidates[1].primary);
        assert!(!diag_k3.candidates[2].primary);
        assert!(diag_k3
            .candidates
            .iter()
            .all(|c| c.rejection_stage == RejectionStage::None));

        let ids: Vec<_> = k3
            .iter()
            .map(|plan| candidate_id(&profile, &plan.config))
            .collect();
        let mut profile = profile;
        profile.total_rows = Some(profile.rows_profiled + 1);
        assert!(encode_candidate(&profile, &k3[1], false, Some(&mut diag_k3)).is_none());
        diag_k3.record_score(&ids[2], Some(0.5), 0.5, true, "fixture");
        diag_k3.record_score("change:o0:g1:t99", None, 0.5, true, "fixture");
        let stages: Vec<_> = diag_k3
            .candidates
            .iter()
            .map(|c| c.rejection_stage)
            .collect();
        assert_eq!(
            stages,
            [
                RejectionStage::None,
                RejectionStage::NoObservation,
                RejectionStage::BelowCutoff
            ]
        );

        let mut rejected = SelectionDiagnostics::default();
        profile.job_id.clear();
        let plans = validated_candidates_with_options(
            &profile,
            EnumerationOptions::BOUNDED_K3,
            |_| true,
            Some(&mut rejected),
        )
        .unwrap();
        assert!(plans.is_empty());
        rejected.model_unavailable();
        assert_eq!(rejected.stage, SelectionStage::AllPlansRejected);
        for (candidate, id) in rejected.candidates.iter().zip(&ids) {
            assert_eq!(&candidate.candidate_id, id);
            assert_eq!(candidate.rejection_stage, RejectionStage::PlanRejected);
        }
        assert_eq!(rejected.candidates.len(), ids.len());

        diag_k3.model_unavailable();
        assert_eq!(diag_k3.stage, SelectionStage::ModelUnavailable);
        assert_eq!(
            diag_k3.candidates[0].rejection_stage,
            RejectionStage::ModelUnavailable
        );
    }

    #[test]
    fn gapminder_conflicting_identity_pair_discloses_and_refuses_undisclosed_link() {
        // Model Gapminder-style country_code / country_name where KOR / 410 spans two labels.
        let profile = checkpoint(&["country_code", "country_name"], 60, |index, field| {
            let group = index / 3;
            Some(match (field, group) {
                ("country_code", 0 | 1) => "KOR-410".to_owned(),
                ("country_name", 0) => "Korea, Rep.".to_owned(),
                ("country_name", 1) => "South Korea".to_owned(),
                ("country_code", g) => format!("ISO-{g:03}"),
                (_, g) => format!("Country-{g:03}"),
            })
        });

        let mut diag_disclose = value_pairs::Diagnostics::default();
        let disclosed = enumerate_candidates(
            &profile,
            EnumerationOptions::BOUNDED_K3,
            Some(&mut diag_disclose),
        );
        assert_eq!(disclosed.len(), 1);
        let disclosure = disclosed[0].conflict_disclosure.unwrap();
        assert_eq!(disclosure.left_multi_label_values, 1);
        assert_eq!(disclosure.right_multi_label_values, 0);
        assert_eq!(disclosure.conflicting_rows, 6);
        assert_eq!(diag_disclose.conflict_disclosures.len(), 1);

        let admitted = plan(&profile, disclosed[0].config.clone())
            .unwrap()
            .unwrap();
        assert!(admitted
            .limitations
            .iter()
            .any(|lim| lim.contains("Identity conflict disclosure")));

        let mut diag_refuse = value_pairs::Diagnostics::default();
        let refused = enumerate_candidates(
            &profile,
            EnumerationOptions {
                max_per_lens: 3,
                conflict_policy: value_pairs::ConflictPolicy::RefuseUndisclosed,
            },
            Some(&mut diag_refuse),
        );
        assert!(refused.is_empty());
        assert_eq!(diag_refuse.conflict_disclosures.len(), 1);
    }

    #[test]
    fn high_cardinality_recount_unlocks_change_investigation_on_pinned_revision() {
        let fields = ["date", "site", "amount"];
        let rows: Vec<_> = (0..400_u64)
            .map(|index| {
                AnalysisRow::new(
                    index.to_string(),
                    vec![
                        Some(
                            if index < 200 {
                                "2026-10-19"
                            } else {
                                "2026-10-26"
                            }
                            .to_owned(),
                        ),
                        Some(format!("site-{:03}", index % 160)),
                        Some((10 + index % 29).to_string()),
                    ],
                )
            })
            .collect();
        let key = DatasetKey::Csv {
            id: "hi-card".to_owned(),
        };
        let scope = AnalysisScope::new(key.clone(), "rev-pinned".to_owned());
        let dataset = DatasetRef::new(
            key,
            "High cardinality".to_owned(),
            scope.revision.clone(),
            fields.map(str::to_owned).into(),
        );
        let mut profile = Checkpoint::new(scope, &dataset, "profile-hc".to_owned());
        for row in &rows {
            profile.joint_sample.observe(&mut profile.columns, row);
        }
        profile.rows_profiled = rows.len() as u64;
        profile.total_rows = Some(rows.len() as u64);

        assert!(profile.columns[1].distinct_overflow);
        assert!(change_config(&profile).is_none());

        profile.columns[1].recount_high_cardinality_groups("rev-pinned", 1, &rows);
        let config = change_config(&profile).unwrap();
        assert_eq!(config.scope.group_field.as_deref(), Some("site"));
        let planned = plan(&profile, config).unwrap().unwrap();
        assert_eq!(planned.config.lens, Lens::ChangeInvestigation);

        // Changing revision without a fresh recount invalidates high-cardinality eligibility.
        profile.scope.revision = "rev-stale".to_owned();
        assert!(change_config(&profile).is_none());
    }
}
