//! Dataset profile and product eligibility shared by the companion and Data.

use serde::Deserialize;
use serde::Serialize;

use super::AnalysisContractError;
use super::AnalysisRun;
use super::AnalysisScope;
use super::Lens;
use super::RunMode;
use super::RunStatus;
use super::SelectionReceipt;
use super::StageReceipt;

/// Eligibility is independent of whether a user has run a product.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProductStatus {
    Tentative,
    Checking,
    Recommended,
    Available,
    NeedsInput,
    Unsupported,
}

impl ProductStatus {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tentative => "Tentative",
            Self::Checking => "Checking",
            Self::Recommended => "Recommended",
            Self::Available => "Available",
            Self::NeedsInput => "Needs input",
            Self::Unsupported => "Unsupported",
        }
    }
}

/// One analysis option suggested for a dataset. Proposed roles are editable.
/// Outcome fields for prediction must always come from the user.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DatasetProduct {
    pub lens: Lens,
    pub status: ProductStatus,
    pub title: String,
    pub reason: String,
    pub fields: Vec<String>,
    pub group_field: Option<String>,
    pub order_field: Option<String>,
    pub measure_field: Option<String>,
}

impl DatasetProduct {
    #[must_use]
    pub fn new(lens: Lens, status: ProductStatus, reason: String) -> Self {
        let title = match lens {
            Lens::Spectrum => "Dataset profile",
            Lens::Sentinel => "Data quality report",
            Lens::Resolve => "Record match review",
            Lens::Nexus => "Relationship map",
            Lens::Ensemble => "Group comparison",
            Lens::Pulse => "Trend brief",
            Lens::Oracle => "Outcome assessment",
            Lens::ChangeInvestigation => "Change investigation",
            Lens::EntityLinkReview => "Entity link review",
            Lens::ModelReadiness => "Model readiness",
        };
        Self {
            lens,
            status,
            title: title.to_owned(),
            reason,
            fields: Vec::new(),
            group_field: None,
            order_field: None,
            measure_field: None,
        }
    }
}

/// Observations counted from persisted records in the current profile prefix.
/// Distinctness is reported as a lower bound because tracking is capped.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProfileColumn {
    pub name: String,
    pub missing: u64,
    pub numeric: u64,
    pub temporal: u64,
    pub distinct_at_least: u64,
}

impl ProfileColumn {
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            missing: 0,
            numeric: 0,
            temporal: 0,
            distinct_at_least: 0,
        }
    }
}

/// An authorized, verified publication available to reopen for this lens.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct PublishedProduct {
    pub lens: Lens,
    pub job_id: String,
}

impl PublishedProduct {
    #[must_use]
    pub fn new(lens: Lens, job_id: String) -> Self {
        Self { lens, job_id }
    }
}

/// A durable profile and current product options for one dataset revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DatasetProfile {
    pub job_id: String,
    pub status: RunStatus,
    pub rows_profiled: u64,
    pub total_rows: Option<u64>,
    pub columns: Vec<ProfileColumn>,
    pub products: Vec<DatasetProduct>,
    pub failure_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub published: Vec<PublishedProduct>,
}

impl DatasetProfile {
    #[must_use]
    pub fn new(job_id: String, total_rows: Option<u64>, fields: &[String]) -> Self {
        Self {
            job_id,
            status: RunStatus::Queued,
            rows_profiled: 0,
            total_rows,
            columns: fields.iter().cloned().map(ProfileColumn::new).collect(),
            products: tentative_products(fields),
            failure_reason: None,
            published: Vec::new(),
        }
    }
}

/// Editable source, recipe and field roles for a confirmed product.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProductBuildConfig {
    pub scope: AnalysisScope,
    pub lens: Lens,
    pub mode: RunMode,
    pub profile_job_id: String,
}

impl ProductBuildConfig {
    #[must_use]
    pub fn new(scope: AnalysisScope, lens: Lens, mode: RunMode, profile_job_id: String) -> Self {
        Self {
            scope,
            lens,
            mode,
            profile_job_id,
        }
    }

    /// Check shape before the companion resolves the profile and selected roles.
    pub fn validate(&self) -> Result<(), AnalysisContractError> {
        self.scope.validate()?;
        if self.mode != RunMode::Continue {
            return Err(AnalysisContractError);
        }
        super::validate_identifier(&self.profile_job_id)
    }

    /// Selected evidence fields form a set. Role fields keep their identities.
    #[must_use]
    pub fn canonical(&self) -> Self {
        let mut config = self.clone();
        config.scope.fields.sort();
        config
    }
}

/// Planned input bounds and directly evaluated role coverage.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProductBuildCoverage {
    pub source_rows: u64,
    pub full_source: bool,
    pub max_input_rows: Option<u64>,
    pub max_input_bytes: Option<u64>,
    pub evaluated_rows: u64,
    pub eligible_rows: u64,
    pub display_limit: Option<u64>,
}

impl ProductBuildCoverage {
    #[must_use]
    pub fn new(
        source_rows: u64,
        full_source: bool,
        evaluated_rows: u64,
        eligible_rows: u64,
    ) -> Self {
        Self {
            source_rows,
            full_source,
            max_input_rows: None,
            max_input_bytes: None,
            evaluated_rows,
            eligible_rows,
            display_limit: None,
        }
    }
}

/// Observed evidence used by a product's versioned planning policy.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "fact", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ProductBuildFact {
    ProfiledColumns { count: u64 },
    MissingCells { count: u64 },
    UsableOrder { count: u64, weeks_at_least: u64 },
    RecurringGroups { count: u64, sample_groups: u64 },
    NumericVariation { count: u64, distinct_at_least: u64 },
    ExplicitOutcome { labeled_rows: u64 },
}

/// Server-validated recipe. The plan ID pins the profile and policy revisions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProductBuildPlan {
    pub config: ProductBuildConfig,
    pub plan_id: String,
    pub config_hash: String,
    pub title: String,
    pub reason: String,
    pub facts: Vec<ProductBuildFact>,
    pub method: String,
    pub coverage: ProductBuildCoverage,
    pub limitations: Vec<String>,
    pub alternatives: Vec<String>,
    pub profile_policy_version: String,
    pub recipe_version: String,
    pub recommendation_policy_version: String,
    pub contributing_lenses: Vec<Lens>,
    /// Exact selector provenance for recommendations. An edited build is validated separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_receipt: Option<SelectionReceipt>,
}

impl ProductBuildPlan {
    #[must_use]
    pub fn new(config: ProductBuildConfig, coverage: ProductBuildCoverage) -> Self {
        let lens = config.lens;
        Self {
            config,
            plan_id: String::new(),
            config_hash: String::new(),
            title: DatasetProduct::new(lens, ProductStatus::Available, String::new()).title,
            reason: String::new(),
            facts: Vec::new(),
            method: String::new(),
            coverage,
            limitations: Vec::new(),
            alternatives: Vec::new(),
            profile_policy_version: String::new(),
            recipe_version: String::new(),
            recommendation_policy_version: String::new(),
            contributing_lenses: vec![lens],
            selection_receipt: None,
        }
    }
}

/// Durable status for one exact confirmed request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProductBuildAttempt {
    pub run: AnalysisRun,
    pub config: ProductBuildConfig,
    pub plan_id: String,
    pub config_hash: String,
    pub publication: Option<ProductBuildPublication>,
    pub phase: Option<String>,
    pub failure_reason: Option<String>,
}

impl ProductBuildAttempt {
    #[must_use]
    pub fn new(run: AnalysisRun, plan: &ProductBuildPlan) -> Self {
        Self {
            run,
            config: plan.config.clone(),
            plan_id: plan.plan_id.clone(),
            config_hash: plan.config_hash.clone(),
            publication: None,
            phase: None,
            failure_reason: None,
        }
    }
}

/// Verification and publication committed with this job's saved output.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ProductBuildPublication {
    pub job_id: String,
    pub plan_id: String,
    pub config_hash: String,
    pub rows_read: u64,
    pub total_rows: Option<u64>,
    pub output_ref: String,
    /// Source verification associated with this publication on evidence-aware reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_verification: Option<StageReceipt>,
}

impl ProductBuildPublication {
    #[must_use]
    pub fn new(attempt: &ProductBuildAttempt, rows_read: u64, total_rows: Option<u64>) -> Self {
        let job_id = attempt.run.job_id.clone();
        Self {
            output_ref: format!("analysis:{job_id}"),
            job_id,
            plan_id: attempt.plan_id.clone(),
            config_hash: attempt.config_hash.clone(),
            rows_read,
            total_rows,
            source_verification: None,
        }
    }
}

fn words(name: &str) -> impl Iterator<Item = &str> {
    name.split(|character: char| !character.is_ascii_alphanumeric())
}

fn first_field(fields: &[String], keys: &[&str]) -> Option<String> {
    fields
        .iter()
        .find(|field| {
            words(field).any(|word| keys.iter().any(|key| word.eq_ignore_ascii_case(key)))
        })
        .cloned()
}

/// Suggest possibilities from headers alone. No rows have been analyzed and
/// these suggestions never enable running a product.
#[must_use]
pub fn tentative_products(fields: &[String]) -> Vec<DatasetProduct> {
    let time = first_field(
        fields,
        &["date", "time", "timestamp", "day", "week", "month"],
    );
    let group = first_field(
        fields,
        &[
            "carrier",
            "region",
            "group",
            "category",
            "team",
            "department",
        ],
    );
    let measure = first_field(
        fields,
        &["amount", "count", "duration", "minutes", "total", "value"],
    );
    let identity = first_field(
        fields,
        &["id", "identifier", "uuid", "email", "name", "key"],
    );
    let outcome = first_field(fields, &["outcome", "target", "label", "status"]);
    let mut products = Vec::new();
    if let Some(order_field) = &time {
        let mut trend = DatasetProduct::new(
            Lens::Pulse,
            ProductStatus::Tentative,
            "A header suggests an ordered field.".to_owned(),
        );
        trend.order_field = Some(order_field.clone());
        trend.measure_field.clone_from(&measure);
        products.push(trend);
    }
    if let (Some(group_field), Some(measure_field)) = (&group, &measure) {
        let mut comparison = DatasetProduct::new(
            Lens::Ensemble,
            ProductStatus::Tentative,
            "Headers suggest a group and a measure.".to_owned(),
        );
        if group_field.eq_ignore_ascii_case("carrier") {
            comparison.title = "Carrier comparison".to_owned();
        }
        comparison.group_field = Some(group_field.clone());
        comparison.measure_field = Some(measure_field.clone());
        products.push(comparison);
    }
    if let (Some(order), Some(group), Some(measure)) = (time, group, measure) {
        if order != group && group != measure && order != measure {
            let mut change = DatasetProduct::new(
                Lens::ChangeInvestigation,
                ProductStatus::Tentative,
                "Headers suggest dates, groups, and a numeric measure.".to_owned(),
            );
            change.order_field = Some(order);
            change.group_field = Some(group);
            change.measure_field = Some(measure);
            products.push(change);
        }
    }
    if let Some(field) = identity {
        let mut matching = DatasetProduct::new(
            Lens::Resolve,
            ProductStatus::Tentative,
            "A header suggests a comparable identity.".to_owned(),
        );
        matching.fields.push(field.clone());
        products.push(matching);
        let mut relationships = DatasetProduct::new(
            Lens::Nexus,
            ProductStatus::Tentative,
            "A header suggests a shared identifier.".to_owned(),
        );
        relationships.fields.push(field.clone());
        products.push(relationships);
        let mut links = DatasetProduct::new(
            Lens::EntityLinkReview,
            ProductStatus::Tentative,
            "A comparable identifier may support a link review.".to_owned(),
        );
        links.fields.push(field);
        products.push(links);
    }
    if outcome.is_some() {
        products.push(DatasetProduct::new(
            Lens::Oracle,
            ProductStatus::Tentative,
            "A header suggests a possible outcome.".to_owned(),
        ));
        products.push(DatasetProduct::new(
            Lens::ModelReadiness,
            ProductStatus::Tentative,
            "A possible outcome field can be checked after profiling.".to_owned(),
        ));
    }
    products
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_suggests_only_tentative_products_and_never_assigns_an_outcome() {
        let fields =
            ["event_time", "carrier", "delivery_minutes", "final_status"].map(str::to_owned);
        let products = tentative_products(&fields);
        assert_eq!(
            products
                .iter()
                .map(|product| product.lens)
                .collect::<Vec<_>>(),
            [
                Lens::Pulse,
                Lens::Ensemble,
                Lens::ChangeInvestigation,
                Lens::Oracle,
                Lens::ModelReadiness,
            ],
        );
        assert!(products
            .iter()
            .all(|product| product.status == ProductStatus::Tentative));
        assert_eq!(products[0].order_field.as_deref(), Some("event_time"));
        assert_eq!(products[1].group_field.as_deref(), Some("carrier"));
        assert_eq!(
            products[2].measure_field.as_deref(),
            Some("delivery_minutes")
        );
        assert!(products[3..]
            .iter()
            .all(|product| product.measure_field.is_none()));
        assert!(tentative_products(&["random".into()]).is_empty());
    }
}
