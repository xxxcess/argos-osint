//! Versioned product recipes over a completed profile and a bounded joint sample.

use std::cmp::Reverse;
use std::collections::BTreeMap;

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

#[path = "value_pairs.rs"]
mod value_pairs;

const RECOMMENDATION_POLICY: &str = "dataset-recommendation-v2";
const RECIPE_VERSION: &str = "dataset-product-recipe-v1";
const ALTERNATIVE_LIMIT: usize = 2;
const ROLE_CANDIDATES: usize = 6;
const MIN_TREND_ROWS: u64 = 5;
const MIN_LABELED_ROWS: u64 = 40;

#[derive(Default, Serialize)]
pub(crate) struct SelectionDiagnostics {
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
    candidates: Vec<CandidateDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recognition: Option<Recognition>,
}

#[derive(Serialize)]
struct CandidateDiagnostic {
    lens: Lens,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_rejection: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation: Option<ObservationStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<ScoreDiagnostic>,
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
            if cell.temporal {
                sample.temporal |= bit;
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
                change_group: column.eligible_group(rows) && !column.identifier_or_label(),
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

    fn candidate(&mut self, lens: Lens) -> Option<&mut CandidateDiagnostic> {
        self.candidates
            .iter_mut()
            .find(|candidate| candidate.lens == lens)
    }

    fn record_observation(&mut self, lens: Lens, status: ObservationStatus) {
        self.observations += usize::from(matches!(status, ObservationStatus::Ready));
        if let Some(candidate) = self.candidate(lens) {
            candidate.observation = Some(status);
        }
    }

    fn record_score(
        &mut self,
        lens: Lens,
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
            if let Some(candidate) = self.candidate(lens) {
                candidate.score = Some(ScoreDiagnostic {
                    logit,
                    cutoff,
                    margin: logit - cutoff,
                    above_threshold,
                });
            }
        } else if let Some(candidate) = self.candidate(lens) {
            candidate.observation = Some(ObservationStatus::RejectedByScorer);
        }
    }

    pub(super) fn finish(&mut self, selected_lens: Option<Lens>, encoding: bool) {
        self.selected_lens = selected_lens;
        self.stage = if selected_lens.is_some() {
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
}

// Offline only. Hold date and group fixed to isolate measure ambiguity.
// Link alternatives have already passed the same pair evidence as the winner.
fn field_configs(
    profile: &Checkpoint,
    config: &ProductBuildConfig,
    link: &value_pairs::Diagnostics,
) -> Vec<ProductBuildConfig> {
    let mut configs = vec![config.clone()];
    if config.lens == Lens::ChangeInvestigation {
        let scope = &config.scope;
        let Some(position) = scope
            .fields
            .iter()
            .position(|field| Some(field) == scope.target_field.as_ref())
        else {
            return Vec::new();
        };
        let measures = choices(
            profile,
            |column| measure(column, profile.rows_profiled),
            measure_support,
            measure_hint,
        );
        for field in measures
            .into_iter()
            .map(|index| role_name(profile, index))
            .filter(|name| !scope.fields.contains(name))
            .take(ALTERNATIVE_LIMIT)
        {
            let mut alternative = config.clone();
            alternative.scope.fields[position] = field.clone();
            alternative.scope.target_field = Some(field);
            configs.push(alternative);
        }
    } else if config.lens == Lens::EntityLinkReview {
        for pair in &link.alternatives {
            let mut alternative = config.clone();
            alternative.scope.fields = pair.map(|index| role_name(profile, index)).into();
            configs.push(alternative);
        }
    }
    configs
}

/// Give the offline comparison the same bounded proposals as the diagnostic
/// sidecar. Keep both primary configurations first for stable score ties.
#[allow(dead_code)] // Only the standalone trainer runs this experiment.
pub(super) fn offline_field_configs(profile: &Checkpoint) -> Vec<(bool, ProductBuildConfig)> {
    let mut link = value_pairs::Diagnostics::default();
    let primary = [
        change_config(profile),
        link_config_diagnosed(profile, Some(&mut link)),
    ];
    let mut configs = Vec::new();
    for config in primary.into_iter().flatten() {
        for (index, candidate) in field_configs(profile, &config, &link)
            .into_iter()
            .enumerate()
        {
            configs.push((index == 0, candidate));
        }
    }
    configs.sort_by_key(|(primary, _)| !primary);
    configs
}

fn compare_configurations(
    profile: &Checkpoint,
    config: &ProductBuildConfig,
    recognition: &mut Recognition,
) -> Result<()> {
    let configs = field_configs(profile, config, &recognition.link);
    for (index, candidate) in configs.into_iter().enumerate() {
        let fields = candidate
            .scope
            .fields
            .iter()
            .filter_map(|name| profile.columns.iter().position(|c| &c.column.name == name))
            .collect();
        let result = plan(profile, candidate)?;
        recognition.comparisons.push(ConfigurationComparison {
            lens: config.lens,
            primary: index == 0,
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

pub(super) fn validated_candidates(
    profile: &Checkpoint,
    eligible: impl Fn(Lens) -> bool,
    mut diagnostics: Option<&mut SelectionDiagnostics>,
) -> Result<Vec<ProductBuildPlan>> {
    if let Some(diagnostics) = diagnostics.as_deref_mut() {
        diagnostics.sample_count = profile.joint_sample.0.len();
    }
    let link = diagnostics
        .as_deref_mut()
        .and_then(|diagnostics| diagnostics.recognition.as_mut())
        .map(|recognition| &mut recognition.link);
    let configs = [change_config(profile), link_config_diagnosed(profile, link)];
    let mut plans = Vec::new();
    for config in configs
        .into_iter()
        .flatten()
        .filter(|config| eligible(config.lens))
    {
        let lens = config.lens;
        if let Some(recognition) = diagnostics
            .as_deref_mut()
            .and_then(|diagnostics| diagnostics.recognition.as_mut())
        {
            compare_configurations(profile, &config, recognition)?;
        }
        let result = plan(profile, config)?;
        if let Some(diagnostics) = diagnostics.as_deref_mut() {
            diagnostics.configurations += 1;
            diagnostics.plans += usize::from(result.is_ok());
            diagnostics.candidates.push(CandidateDiagnostic {
                lens,
                plan_rejection: result.as_ref().err().copied(),
                observation: None,
                score: None,
            });
        }
        if let Ok(plan) = result {
            plans.push(plan);
        }
    }
    Ok(plans)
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
        diagnostics.record_observation(plan.config.lens, status);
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
    let logit = model.score(&input);
    if let Some(diagnostics) = diagnostics {
        diagnostics.record_score(lens, logit, cutoff, true, model.artifact_identity());
    }
    logit.filter(|value| *value > cutoff)
}

/// Rank only validated plans. The full and sampled paths have separate weights.
pub(super) fn model_ranked_diagnosed(
    profile: &Checkpoint,
    policy: &DeepSetsPolicy,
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
    let plans = validated_candidates(profile, eligible, diagnostics.as_deref_mut())?;
    let result = if profile.rows_profiled > SAMPLE_ROWS as u64 {
        let Some(model) = policy.sampled() else {
            if let Some(diagnostics) = diagnostics {
                diagnostics.finish(None, false);
                if diagnostics.plans != 0 {
                    diagnostics.stage = SelectionStage::ModelUnavailable;
                }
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
        let mut best = None;
        let cutoff = policy.abstain_logit();
        let mut highest = cutoff;
        let mut lenses = Vec::new();
        for plan in plans {
            let candidate = candidate_features(profile, &plan.config);
            let lens = candidate.lens;
            let logit = policy.score(&candidate);
            if let Some(diagnostics) = diagnostics.as_deref_mut() {
                diagnostics.record_observation(lens, ObservationStatus::Ready);
                diagnostics.record_score(
                    lens,
                    logit,
                    cutoff,
                    candidate.eligible,
                    policy.identity(),
                );
            }
            if let Some(logit) = logit.filter(|&value| candidate.eligible && value > cutoff) {
                lenses.push(lens);
                if logit > highest {
                    highest = logit;
                    best = Some(plan);
                }
            }
        }
        best.map(|plan| (plan, lenses))
    };
    if let Some(diagnostics) = diagnostics {
        diagnostics.finish(result.as_ref().map(|(plan, _)| plan.config.lens), false);
    }
    Ok(result)
}

#[cfg(test)]
pub(super) fn model_ranked(
    profile: &Checkpoint,
    policy: &DeepSetsPolicy,
    eligible: impl Fn(Lens) -> bool,
) -> Result<Option<(ProductBuildPlan, Vec<Lens>)>> {
    model_ranked_diagnosed(profile, policy, eligible, None)
}

pub(super) fn combined_configs(profile: &Checkpoint) -> impl Iterator<Item = ProductBuildConfig> {
    [change_config(profile), link_config(profile)]
        .into_iter()
        .flatten()
}

fn change_config(profile: &Checkpoint) -> Option<ProductBuildConfig> {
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
        |column| column.eligible_group(rows) && !column.identifier_or_label(),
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
    let roles = choose_roles(profile, &dates, &groups, &measures)?;
    let mut scope = profile.scope.clone();
    scope.order_field = roles.order.map(|(index, _)| role_name(profile, index));
    scope.group_field = roles.group.map(|index| role_name(profile, index));
    scope.target_field = roles.target.map(|(index, _)| role_name(profile, index));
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
    Some(ProductBuildConfig::new(
        scope,
        Lens::ChangeInvestigation,
        RunMode::Continue,
        profile.job_id.clone(),
    ))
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
            let scope = config.scope;
            product.order_field = scope.order_field;
            product.group_field = scope.group_field;
            product.measure_field = scope.target_field;
            product.fields = scope.fields;
            product.status = ProductStatus::Available;
            product.reason = "Dated weeks, recurring groups and a varying measure overlap in the profile. Verify the comparison on build.".to_owned();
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
            (!column.distinct_overflow
                && column.groups() >= 2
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
        Lens::Pulse if roles.order.is_some_and(|(_, kind)| kind == ValueKind::Temporal) => {
            let method = if roles.target.is_some() {
                if bounded {
                    "Monday UTC weeks with arithmetic means and record counts."
                } else {
                    "Monday UTC weeks with arithmetic means and record counts. A complete, qualified series may also be forecast."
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
                "Explicit integer sequence bounds. Complete, qualified measured series may also be forecast."
            };
            (method, &[Lens::Pulse])
        }
        Lens::Ensemble => (
            if roles.target.is_some() { "Group counts and arithmetic means." } else { "Group counts." },
            &[Lens::Ensemble],
        ),
        Lens::ChangeInvestigation => (
            "Compare arithmetic means across the two latest adjacent UTC weeks and their shared groups.",
            &[Lens::Pulse, Lens::Ensemble],
        ),
        Lens::Sentinel => ("Missingness and matched-value checks on the selected fields.", &[Lens::Sentinel]),
        Lens::Spectrum => ("Field coverage, type and distinct-value summaries.", &[Lens::Spectrum]),
        Lens::Resolve => ("Candidate review using shared comparable values.", &[Lens::Resolve]),
        Lens::Nexus => ("Relationship graph from comparable values or recorded BBK links.", &[Lens::Nexus]),
        Lens::EntityLinkReview => ("Review shared-value match candidates and their relationships.", &[Lens::Resolve, Lens::Nexus]),
        Lens::Oracle => ("Compare a held-out outcome assessment against independent baselines.", &[Lens::Oracle]),
        Lens::ModelReadiness => (
            "Check target coverage and leakage, then assess eligible outcomes against baselines.",
            &[Lens::Sentinel, Lens::Oracle],
        ),
        _ => ("Deterministic dataset analysis.", &[]),
    }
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
        return Ok(Err("Too few profiled rows have usable values for these roles together. Edit the selected fields."));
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
                let count = profile.columns[index].groups();
                result.facts.push(ProductBuildFact::RecurringGroups {
                    count: count as u64,
                    sample_groups: joint.supported_groups as u64,
                });
                facts.push_str(&format!(" · {count} recurring groups"));
            }
            facts
        }
    };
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
}
