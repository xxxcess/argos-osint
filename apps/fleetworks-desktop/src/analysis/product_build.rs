//! Confirmed product builds, scoped to the action and revision that submitted them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProduct;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildAttempt;
use fleetworks_contracts::analysis::ProductBuildConfig;
use fleetworks_contracts::analysis::ProductBuildPlan;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::ANALYSIS_RECOMMENDATIONS_FEATURE;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::resource_admission::ResourceWait;
use fleetworks_contracts::ClientError;
use fleetworks_workstation::native::canonical_target_origin;
use fleetworks_workstation::native::NativeContainer;
use fleetworks_workstation::native::ProductBuildAction;
use fleetworks_workstation::native::SavedProductBuild;
use fleetworks_workstation::native::SavedProductBuildState;
use rune::Tx;
use sha2::Digest;
use sha2::Sha256;

use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::cloud::Signal;
use crate::cloud::Source;
use crate::connection::RequestTask;
use crate::views::count_label;
use crate::views::count_with_total;

use super::DataPage;
use super::FieldRole;
use super::ProductModal;
use super::ProductView;

const STATUS_INTERVAL: Duration = Duration::from_secs(2);
const PARALLEL_STATUS_READS: usize = 4;

type BuildKey = (DatasetKey, String, ProductBuildAction);
type ProfileKey = (DatasetKey, String, String);

#[derive(Default)]
pub(crate) struct ProductBuilds {
    pub(crate) draft: Option<ProductBuildDraft>,
    pub(crate) recommendation: Load<Option<ProductBuildPlan>>,
    pub(crate) history_error: Option<String>,
    recommendation_key: Option<ProfileKey>,
    recommendation_request: Option<RequestTask>,
    validation_request: Option<RequestTask>,
    history_request: Option<RequestTask>,
    history_loaded: bool,
    binding: Option<BuildBinding>,
    draft_generation: u64,
    attempts: HashMap<BuildKey, TrackedBuild>,
}

pub(crate) struct ProductBuildDraft {
    pub(crate) config: ProductBuildConfig,
    pub(crate) action: ProductBuildAction,
    pub(crate) title: String,
    pub(crate) opener: String,
    pub(crate) validation: Load<ProductBuildPlan>,
    pub(crate) customized: bool,
    pub(crate) field_list: bool,
    pub(crate) choosing_role: Option<FieldRole>,
    context: Option<RegisteredContext>,
}

#[derive(Clone, PartialEq, Eq)]
struct BuildBinding {
    authority: String,
    container: PathBuf,
    connection_epoch: u64,
    origin_revision: u64,
    context: RegisteredContext,
}

pub(crate) struct TrackedBuild {
    pub(crate) saved: SavedProductBuild,
    pub(crate) status: BuildStatus,
    pub(crate) status_error: Option<String>,
    stored: bool,
    persist_update: bool,
    request: Option<RequestTask>,
    next_status_at: f64,
    output_checks: u8,
}

#[derive(Clone)]
pub(crate) enum BuildStatus {
    Submitting,
    Checking,
    Queued(String),
    Running(String),
    Finalizing,
    Ready { job_id: String, coverage: String },
    Failed(String),
    Cancelled,
}

impl BuildStatus {
    fn can_retry(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::Cancelled)
    }

    fn settled(&self) -> bool {
        matches!(self, Self::Ready { .. } | Self::Failed(_) | Self::Cancelled)
    }
}

impl TrackedBuild {
    fn restore(saved: SavedProductBuild) -> Self {
        let status = saved
            .failure_reason
            .clone()
            .map_or(BuildStatus::Checking, BuildStatus::Failed);
        Self {
            saved,
            status,
            status_error: None,
            stored: true,
            persist_update: false,
            request: None,
            next_status_at: 0.0,
            output_checks: 0,
        }
    }

    pub(crate) fn job_id(&self) -> Option<&str> {
        match &self.saved.state {
            SavedProductBuildState::Accepted { job_id } => Some(job_id),
            SavedProductBuildState::Finished { job_id } => job_id.as_deref(),
            _ => None,
        }
    }
}

impl ProductBuilds {
    pub(crate) fn history_ready(&self) -> bool {
        self.history_loaded && self.history_error.is_none()
    }

    pub(crate) fn attempt(
        &self,
        scope: Option<&AnalysisScope>,
        action: ProductBuildAction,
    ) -> Option<&TrackedBuild> {
        self.attempts.get(&build_key(scope?, action))
    }

    pub(crate) fn discard_draft(&mut self) -> Option<String> {
        self.validation_request = None;
        self.draft_generation = self.draft_generation.wrapping_add(1);
        self.draft.take().map(|draft| draft.opener)
    }
}

fn build_key(scope: &AnalysisScope, action: ProductBuildAction) -> BuildKey {
    (scope.dataset.clone(), scope.revision.clone(), action)
}

fn saved_key(saved: &SavedProductBuild) -> BuildKey {
    build_key(&saved.config.scope, saved.originating_action)
}

pub(crate) fn coverage_text(plan: &ProductBuildPlan) -> String {
    let coverage = &plan.coverage;
    if coverage.full_source {
        format!(
            "{} · Full dataset",
            count_label(coverage.source_rows, "source row")
        )
    } else {
        let rows = coverage.max_input_rows.unwrap_or(coverage.source_rows);
        let count = count_with_total(
            rows.min(coverage.source_rows),
            Some(coverage.source_rows),
            "row",
        );
        match coverage.max_input_bytes {
            Some(bytes) => format!("Up to {count} · {} MiB input limit", bytes / (1024 * 1024)),
            None => format!("Up to {count}"),
        }
    }
}

fn suggestion_config(
    mut scope: AnalysisScope,
    profile_job_id: String,
    product: &DatasetProduct,
) -> ProductBuildConfig {
    scope.fields.clone_from(&product.fields);
    scope.group_field.clone_from(&product.group_field);
    scope.order_field.clone_from(&product.order_field);
    scope.target_field = matches!(
        product.lens,
        Lens::Pulse | Lens::Ensemble | Lens::ChangeInvestigation
    )
    .then(|| product.measure_field.clone())
    .flatten();
    ProductBuildConfig::new(scope, product.lens, RunMode::Continue, profile_job_id)
}

fn blocked_config(config: &ProductBuildConfig) -> Option<&'static str> {
    let scope = &config.scope;
    if let Some(error) = super::prerequisite(config.lens, scope) {
        return Some(error);
    }
    let mut roles = [&scope.order_field, &scope.group_field, &scope.target_field]
        .into_iter()
        .filter_map(Option::as_ref)
        .collect::<Vec<_>>();
    roles.sort_unstable();
    if roles.windows(2).any(|pair| pair[0] == pair[1]) {
        return Some("Choose a different field for each role.");
    }
    if !scope.fields.is_empty() && roles.iter().any(|field| !scope.fields.contains(field)) {
        return Some("Include each role field in Selected fields.");
    }
    None
}

impl State {
    pub(crate) fn product_build_supported(&self) -> bool {
        self.analysis_supported()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == ANALYSIS_RECOMMENDATIONS_FEATURE)
                })
    }

    fn product_build_binding(&self) -> Option<BuildBinding> {
        if !self.product_build_supported() || !self.analysis_can_run() {
            return None;
        }
        let context = self.registration.context.as_ref()?;
        let origin = canonical_target_origin(&self.connection.origin.text).ok()?;
        // This journal is local to the Embedded installation and survives registration
        // replacement. Every reconciliation is also authorized by the companion.
        let authority = serde_json::to_vec(&(
            self.backend_kind,
            origin,
            &context.deployment_id,
            &context.workstation_id,
        ))
        .ok()?;
        Some(BuildBinding {
            authority: format!("{:x}", Sha256::digest(authority)),
            container: self.workspaces.container.as_ref()?.root().to_path_buf(),
            connection_epoch: self.connection.epoch,
            origin_revision: self.origin_revision(),
            context: context.clone(),
        })
    }

    fn current_build_profile(&self) -> Option<ProfileKey> {
        if self.page != Page::Brain || self.analysis.data != Some(DataPage::Profile) {
            return None;
        }
        let Load::Ready(workspace) = &self.analysis.workspace else {
            return None;
        };
        let Load::Ready(profile) = &self.analysis.profile else {
            return None;
        };
        (workspace.status == RunStatus::Completed).then(|| {
            (
                profile.key.clone(),
                profile.revision.clone(),
                workspace.job_id.clone(),
            )
        })
    }

    pub(crate) fn retry_product_recommendation(&mut self) {
        self.analysis.builds.recommendation = Load::Idle;
        self.analysis.builds.recommendation_request = None;
    }

    pub(crate) fn retry_product_history(&mut self) {
        self.analysis.builds.history_error = None;
        self.analysis.builds.history_loaded = false;
    }

    fn refresh_product_recommendation(&mut self, key: ProfileKey) {
        let (dataset, revision, _) = &key;
        let scope = AnalysisScope::new(dataset.clone(), revision.clone());
        self.analysis.builds.recommendation = Load::Loading;
        self.analysis.builds.recommendation_request = self.analysis_request(
            AnalysisRequest::Recommend { scope },
            move |state, result| {
                if state.analysis.builds.recommendation_key.as_ref() != Some(&key) {
                    return;
                }
                state.analysis.builds.recommendation_request = None;
                state.analysis.builds.recommendation = match result {
                    Ok(AnalysisResponse::Recommendation(plan)) => {
                        let current = plan.as_deref().filter(|plan| {
                            plan.config.scope.dataset == key.0
                                && plan.config.scope.revision == key.1
                                && plan.config.profile_job_id == key.2
                        });
                        if let Some(decision) =
                            current.and_then(|p| state.analysis.progress.recommendation(p))
                        {
                            state.cloud.record_decision(decision, state.clock);
                        }
                        Load::Ready(plan.map(|plan| *plan))
                    }
                    Err(error) => Load::Failed(error),
                    _ => Load::Failed("Recommendation unavailable.".to_owned()),
                };
            },
        );
        if self.analysis.builds.recommendation_request.is_none() && !self.fixture {
            self.analysis.builds.recommendation =
                Load::Failed("Recommendation unavailable.".to_owned());
        }
    }

    fn load_product_builds(&mut self, binding: BuildBinding) {
        let Some((container, services, ui)) = self.product_journal_effects() else {
            return;
        };
        let key = binding.authority.clone();
        let task = services.runtime.spawn(async move {
            let result = journal_work(move || container.product_builds(&key)).await;
            ui.update(move |state, _| {
                let builds = &mut state.analysis.builds;
                if builds.binding.as_ref() != Some(&binding) {
                    return;
                }
                builds.history_request = None;
                match result {
                    Ok(records) => {
                        for record in records {
                            builds
                                .attempts
                                .entry(saved_key(&record))
                                .or_insert_with(|| TrackedBuild::restore(record));
                        }
                        builds.history_loaded = true;
                    }
                    Err(error) => builds.history_error = Some(error),
                }
            });
        });
        self.analysis.builds.history_request = Some(RequestTask(task.abort_handle()));
    }

    fn product_journal_effects(
        &self,
    ) -> Option<(
        Arc<NativeContainer>,
        &crate::connection::GatewayEffects,
        rune::AppHandle<State>,
    )> {
        let container = self.workspaces.container.clone()?;
        let services = self.services.as_deref()?;
        let ui = services.ui.get()?.clone();
        Some((container, services, ui))
    }

    pub(crate) fn activate_product_build(&mut self, action: ProductBuildAction, tx: &mut Tx) {
        let Some(scope) = self.analysis.scope.as_ref() else {
            return;
        };
        if self.current_build_profile().is_none() || !self.product_build_supported() {
            return;
        }
        let existing = self.analysis.builds.attempt(Some(scope), action);
        let opener = action_key(action);
        if let Some(attempt) = existing {
            match &attempt.status {
                BuildStatus::Ready { job_id, .. } => {
                    let config = attempt.saved.config.clone();
                    let job_id = job_id.clone();
                    self.show_analysis_output(
                        ProductModal {
                            title: self.product_build_title(config.lens),
                            run: Load::Loading,
                            view: ProductView::Overview,
                            finding: None,
                            mark: None,
                            table: false,
                            compare_finding: None,
                            from_inbox: false,
                            require_publication: true,
                            job_id,
                            scope: Some(config.scope),
                            exact_scope: true,
                            lens: Some(config.lens),
                            opener,
                        },
                        tx,
                    );
                    return;
                }
                status if !status.can_retry() => {
                    if let Some(job_id) = attempt.job_id().map(str::to_owned) {
                        self.open_job(&job_id);
                        tx.focus("jobs-detail", tx.focus_visible());
                    } else if attempt.status_error.is_some() {
                        if let Some(attempt) = self
                            .analysis
                            .builds
                            .attempts
                            .get_mut(&build_key(scope, action))
                        {
                            attempt.next_status_at = 0.0;
                        }
                    }
                    return;
                }
                _ => {}
            }
        }
        self.open_product_build(action, opener, tx);
    }

    fn product_build_title(&self, lens: Lens) -> String {
        self.analysis
            .product(lens)
            .map_or_else(|| lens.label().to_owned(), |product| product.title.clone())
    }

    fn open_product_build(&mut self, action: ProductBuildAction, opener: String, tx: &mut Tx) {
        if !self.analysis_can_run()
            || self.analysis.builds.draft.is_some()
            || !self.analysis.builds.history_ready()
        {
            return;
        }
        let Some((_, _, profile_job_id)) = self.current_build_profile() else {
            return;
        };
        let Some(scope) = self.analysis.scope.clone() else {
            return;
        };
        let previous = self.analysis.builds.attempt(Some(&scope), action);
        let (config, title, validation) = if let Some(previous) = previous {
            let mut config = previous.saved.config.clone();
            config.profile_job_id = profile_job_id;
            let title = self.product_build_title(config.lens);
            (config, title, Load::Idle)
        } else {
            match action {
                ProductBuildAction::Recommended => {
                    let Load::Ready(Some(plan)) = &self.analysis.builds.recommendation else {
                        return;
                    };
                    if plan.config.profile_job_id != profile_job_id {
                        return;
                    }
                    (
                        plan.config.clone(),
                        plan.title.clone(),
                        Load::Ready(plan.clone()),
                    )
                }
                ProductBuildAction::Lens(lens) => {
                    let Some(product) = self.analysis.product(lens) else {
                        return;
                    };
                    if lens.requires_target() {
                        return;
                    }
                    (
                        suggestion_config(scope, profile_job_id, product),
                        product.title.clone(),
                        Load::Idle,
                    )
                }
                _ => return,
            }
        };
        self.analysis.builds.draft = Some(ProductBuildDraft {
            action,
            title,
            config,
            validation,
            opener,
            customized: previous.is_some(),
            field_list: false,
            choosing_role: None,
            context: self.registration.context.clone(),
        });
        if self
            .analysis
            .builds
            .draft
            .as_ref()
            .is_some_and(|draft| !matches!(draft.validation, Load::Ready(_)))
        {
            self.validate_product_build();
        }
        tx.focus("product-build-cancel", tx.focus_visible());
    }

    pub(crate) fn dismiss_product_build(&mut self, tx: &mut Tx) {
        if let Some(opener) = self.analysis.builds.discard_draft() {
            tx.focus(opener.clone(), tx.focus_visible());
            tx.scroll_into_view(opener);
        }
    }

    pub(crate) fn edit_build_role(&mut self, role: FieldRole, field: Option<String>) {
        let Some(draft) = &mut self.analysis.builds.draft else {
            return;
        };
        let scope = &mut draft.config.scope;
        match role {
            FieldRole::Group => scope.group_field = field,
            FieldRole::Order => scope.order_field = field,
            FieldRole::Target => scope.target_field = field,
        }
        draft.choosing_role = None;
        draft.customized = true;
        self.validate_product_build();
    }

    pub(crate) fn edit_build_fields(&mut self, field: Option<&str>) {
        let (Some(draft), Load::Ready(dataset)) =
            (&mut self.analysis.builds.draft, &self.analysis.profile)
        else {
            return;
        };
        let scope = &mut draft.config.scope;
        if let Some(field) = field {
            if scope.fields.is_empty() {
                scope.fields = dataset
                    .fields
                    .iter()
                    .filter(|name| name.as_str() != field)
                    .cloned()
                    .collect();
            } else if scope.fields.iter().any(|name| name == field) {
                if scope.fields.len() == 1 {
                    return;
                }
                scope.fields.retain(|name| name != field);
            } else {
                scope.fields.push(field.to_owned());
            }
        } else {
            scope.fields.clear();
        }
        draft.customized = true;
        self.validate_product_build();
    }

    fn validate_product_build(&mut self) {
        self.analysis.builds.validation_request = None;
        self.analysis.builds.draft_generation =
            self.analysis.builds.draft_generation.wrapping_add(1);
        let generation = self.analysis.builds.draft_generation;
        let Some(draft) = &mut self.analysis.builds.draft else {
            return;
        };
        if let Some(reason) = blocked_config(&draft.config) {
            draft.validation = Load::Failed(reason.to_owned());
            return;
        }
        draft.validation = Load::Loading;
        let config = draft.config.clone();
        self.analysis.builds.validation_request = self.analysis_request(
            AnalysisRequest::ValidateBuild { config },
            move |state, result| {
                if state.analysis.builds.draft_generation != generation {
                    return;
                }
                state.analysis.builds.validation_request = None;
                if let Some(draft) = &mut state.analysis.builds.draft {
                    draft.validation = match result {
                        Ok(AnalysisResponse::BuildPlan(plan))
                            if plan.config == draft.config.canonical() =>
                        {
                            Load::Ready(*plan)
                        }
                        Ok(AnalysisResponse::BuildInvalid(reason)) | Err(reason) => {
                            Load::Failed(reason)
                        }
                        _ => Load::Failed("The selected fields could not be validated.".to_owned()),
                    };
                }
            },
        );
    }

    pub(crate) fn confirm_product_build(&mut self, tx: &mut Tx) {
        let Some(draft) = &self.analysis.builds.draft else {
            return;
        };
        let Load::Ready(plan) = &draft.validation else {
            return;
        };
        let Some((dataset, revision, profile_job_id)) = self.current_build_profile() else {
            self.dismiss_product_build(tx);
            return;
        };
        let Some(context) = self.registration.context.as_ref() else {
            return;
        };
        if !self.analysis_can_run()
            || !draft
                .context
                .as_ref()
                .is_some_and(|source| source.same_request_context(context))
            || plan.config.scope.dataset != dataset
            || plan.config.scope.revision != revision
            || plan.config.profile_job_id != profile_job_id
        {
            self.dismiss_product_build(tx);
            return;
        }
        let request_id = match crate::platform::request_id() {
            Ok(id) => id,
            Err(error) => {
                if let Some(draft) = &mut self.analysis.builds.draft {
                    draft.validation = Load::Failed(error.to_string());
                }
                return;
            }
        };
        let saved = SavedProductBuild::new(
            draft.action,
            plan.config.clone(),
            plan.plan_id.clone(),
            request_id,
            context.registration_id.clone(),
        );
        let key = saved_key(&saved);
        let builds = &self.analysis.builds;
        let previous = builds.attempts.get(&key);
        if previous.is_some_and(|attempt| {
            !attempt.status.can_retry() || attempt.request.is_some() || attempt.persist_update
        }) {
            return;
        }
        let expected_previous = previous
            .filter(|attempt| attempt.stored)
            .map(|attempt| attempt.saved.request_id.clone());
        if !self.fixture && (builds.binding.is_none() || self.product_journal_effects().is_none()) {
            return;
        }
        let mut attempt = TrackedBuild::restore(saved);
        attempt.stored = false;
        attempt.status = BuildStatus::Submitting;
        self.dismiss_product_build(tx);
        self.analysis.builds.attempts.insert(key.clone(), attempt);
        if self.fixture {
            self.send_product_build(&key, true);
        } else {
            self.write_product_build(key, expected_previous, true);
        }
    }

    fn write_product_build(
        &mut self,
        key: BuildKey,
        expected_previous: Option<String>,
        submit: bool,
    ) {
        let Some(binding) = self.analysis.builds.binding.clone() else {
            return;
        };
        let Some(saved) = self
            .analysis
            .builds
            .attempts
            .get(&key)
            .map(|attempt| attempt.saved.clone())
        else {
            return;
        };
        let Some((container, services, ui)) = self.product_journal_effects() else {
            return;
        };
        let returned_key = key.clone();
        let authority = binding.authority.clone();
        let request_id = saved.request_id.clone();
        let task = services.runtime.spawn(async move {
            let result = journal_work(move || {
                container.save_product_build(&authority, &saved, expected_previous.as_deref())
            })
            .await;
            ui.update(move |state, _| {
                if state.analysis.builds.binding.as_ref() != Some(&binding) {
                    return;
                }
                let Some(attempt) = state
                    .analysis
                    .builds
                    .attempts
                    .get_mut(&returned_key)
                    .filter(|attempt| attempt.saved.request_id == request_id)
                else {
                    return;
                };
                attempt.request = None;
                match result {
                    Ok(()) => {
                        attempt.stored = true;
                        attempt.persist_update = false;
                        attempt.status_error = None;
                        if submit {
                            state.send_product_build(&returned_key, true);
                        }
                    }
                    Err(error) => {
                        if submit {
                            // A second window may have saved an attempt first. Read that
                            // committed journal before permitting a new confirmation.
                            state.analysis.builds.attempts.remove(&returned_key);
                            state.retry_product_history();
                            state.analysis.builds.history_error = Some(error);
                        } else {
                            attempt.status_error = Some(error);
                            attempt.next_status_at = state.clock + STATUS_INTERVAL.as_secs_f64();
                        }
                    }
                }
            });
        });
        if let Some(attempt) = self.analysis.builds.attempts.get_mut(&key) {
            attempt.request = Some(RequestTask(task.abort_handle()));
        }
    }

    fn send_product_build(&mut self, key: &BuildKey, submit: bool) {
        let Some(attempt) = self.analysis.builds.attempts.get(key) else {
            return;
        };
        let saved = &attempt.saved;
        let request = if submit {
            AnalysisRequest::Build {
                config: saved.config.clone(),
                plan_id: saved.plan_id.clone(),
                request_id: saved.request_id.clone(),
                registration_id: saved.registration_id.clone(),
            }
        } else if self.analysis_exploration_roadmap_supported() {
            AnalysisRequest::BuildStatusWithEvidence {
                request_id: saved.request_id.clone(),
                registration_id: saved.registration_id.clone(),
            }
        } else {
            AnalysisRequest::BuildStatus {
                request_id: saved.request_id.clone(),
                registration_id: saved.registration_id.clone(),
            }
        };
        #[cfg(test)]
        if self.fixture {
            self.analysis.last_request = Some(request.clone());
        }
        let expected_key = key.clone();
        let request_id = saved.request_id.clone();
        let request = self.registered_analysis_launch(
            move |client| async move { Ok(client.analysis(request).await) },
            move |state, result| {
                state.receive_product_build(
                    expected_key,
                    request_id,
                    submit,
                    result.unwrap_or(Err(ClientError::Transport)),
                );
            },
        );
        if let Some(attempt) = self.analysis.builds.attempts.get_mut(key) {
            if submit && request.is_some() {
                self.cloud.record(
                    Source::Studio,
                    Signal::Process,
                    "Request product build",
                    0,
                    self.clock,
                );
            }
            attempt.request = request;
            attempt.next_status_at = self.clock + STATUS_INTERVAL.as_secs_f64();
            if attempt.request.is_none() && !self.fixture {
                attempt.status_error = Some("Could not reach the companion.".to_owned());
            }
        }
    }

    fn receive_product_build(
        &mut self,
        key: BuildKey,
        request_id: String,
        submit: bool,
        result: Result<AnalysisResponse, ClientError>,
    ) {
        let Some(attempt) = self
            .analysis
            .builds
            .attempts
            .get_mut(&key)
            .filter(|attempt| attempt.saved.request_id == request_id)
        else {
            return;
        };
        attempt.request = None;
        let current_registration = self
            .registration
            .context
            .as_ref()
            .is_some_and(|context| context.registration_id == attempt.saved.registration_id);
        let previous = attempt.saved.state.clone();
        // Journal restoration can return old terminal runs without a live transition.
        let live =
            current_registration && !matches!(&previous, SavedProductBuildState::Finished { .. });
        let mut reported_failure = false;
        let lost_contact = attempt.status_error.is_some();
        match result {
            Ok(AnalysisResponse::BuildAttempt(Some(received)))
                if confirms_attempt(&attempt.saved, &received) =>
            {
                attempt.status_error = None;
                if live {
                    self.analysis.progress.observe(
                        &received.run,
                        submit,
                        &mut self.cloud,
                        self.clock,
                    );
                    reported_failure = received.run.status == RunStatus::Failed;
                }
                observe_build(attempt, *received);
            }
            Ok(AnalysisResponse::BuildAttempt(None))
                if !submit
                    && current_registration
                    && matches!(previous, SavedProductBuildState::Pending) =>
            {
                // The server found no work under the original namespace. A replay uses
                // the exact durable configuration and acceptance token.
                attempt.status = BuildStatus::Submitting;
                self.send_product_build(&key, true);
                return;
            }
            Ok(AnalysisResponse::BuildInvalid(reason)) if submit => reject_build(attempt, reason),
            Err(error)
                if submit
                    && matches!(
                        error,
                        ClientError::InvalidRequest
                            | ClientError::RequestTooLarge
                            | ClientError::Status(400 | 422)
                    ) =>
            {
                reject_build(
                    attempt,
                    format!("The companion rejected this configuration. {error}"),
                );
            }
            result => {
                if matches!(
                    attempt.status,
                    BuildStatus::Submitting | BuildStatus::Checking
                ) {
                    attempt.status = BuildStatus::Checking;
                }
                let reason = match result {
                    Err(error) => error.to_string(),
                    Ok(AnalysisResponse::BuildAttempt(None)) if !current_registration => "The original registration changed. The earlier request is still unresolved.".to_owned(),
                    _ => "The companion did not return the exact build attempt.".to_owned(),
                };
                attempt.status_error = Some(reason);
            }
        }
        if live {
            let event = match &attempt.status {
                BuildStatus::Ready { .. } => Some((Signal::Finding, "Product ready")),
                BuildStatus::Failed(_) if !reported_failure => {
                    Some((Signal::Warning, "Product unavailable"))
                }
                _ if !lost_contact && attempt.status_error.is_some() => {
                    Some((Signal::Warning, "Build status unavailable"))
                }
                _ if lost_contact && attempt.status_error.is_none() => {
                    Some((Signal::Process, "Build status restored"))
                }
                _ => None,
            };
            if let Some((signal, label)) = event {
                self.cloud
                    .record(Source::Studio, signal, label, 0, self.clock);
            }
        }
        if previous != attempt.saved.state {
            attempt.persist_update = true;
            self.write_product_build(key, None, false);
        }
    }

    pub(crate) fn poll_product_builds(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        let binding = self.product_build_binding();
        if self.analysis.builds.binding != binding {
            self.dismiss_product_build(tx);
            self.analysis.builds = ProductBuilds {
                binding,
                ..ProductBuilds::default()
            };
            changed = true;
        }
        if let Some(draft) = &self.analysis.builds.draft {
            let profile = self.current_build_profile();
            if profile.as_ref().is_none_or(|(dataset, revision, job)| {
                &draft.config.scope.dataset != dataset
                    || &draft.config.scope.revision != revision
                    || &draft.config.profile_job_id != job
            }) || !self.analysis_can_run()
                || !self.product_build_supported()
            {
                self.dismiss_product_build(tx);
                changed = true;
            }
        }
        if !self.product_build_supported() {
            return changed;
        }
        let profile = self.current_build_profile();
        let builds = &mut self.analysis.builds;
        if builds.recommendation_key != profile {
            builds.recommendation_key.clone_from(&profile);
            builds.recommendation = Load::Idle;
            builds.recommendation_request = None;
            changed = true;
        }
        if let Some(key) = profile
            .as_ref()
            .filter(|_| matches!(builds.recommendation, Load::Idle))
        {
            self.refresh_product_recommendation(key.clone());
            changed = true;
        }
        let builds = &self.analysis.builds;
        let Some(binding) = builds.binding.clone() else {
            return changed;
        };
        if !builds.history_loaded
            && builds.history_request.is_none()
            && builds.history_error.is_none()
        {
            self.load_product_builds(binding);
            return true;
        }
        let available = PARALLEL_STATUS_READS.saturating_sub(
            builds
                .attempts
                .values()
                .filter(|attempt| attempt.request.is_some())
                .count(),
        );
        let pending = builds.attempts.iter().filter(|(_, attempt)| {
            attempt.stored && (attempt.persist_update || !attempt.status.settled())
        });
        let keys = pending
            .clone()
            .filter(|(_, attempt)| attempt.request.is_none() && attempt.next_status_at <= now)
            .take(available)
            .map(|(key, attempt)| (key.clone(), attempt.persist_update))
            .collect::<Vec<_>>();
        if pending.count() > 0 {
            tx.wake_after(STATUS_INTERVAL);
        }
        for (key, persist) in keys {
            if persist {
                self.write_product_build(key, None, false);
            } else {
                self.send_product_build(&key, false);
            }
            changed = true;
        }
        changed
    }
}

async fn journal_work<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn confirms_attempt(saved: &SavedProductBuild, received: &ProductBuildAttempt) -> bool {
    let job_id = match &saved.state {
        SavedProductBuildState::Accepted { job_id } => Some(job_id),
        SavedProductBuildState::Finished { job_id } => job_id.as_ref(),
        _ => None,
    };
    job_id.is_none_or(|job_id| job_id == &received.run.job_id)
        && received.plan_id == saved.plan_id
        && received.config == saved.config
        && received.run.scope == saved.config.scope
        && received.run.lens == saved.config.lens
        && received.run.mode == saved.config.mode
}

fn reject_build(attempt: &mut TrackedBuild, reason: String) {
    attempt.saved.state = SavedProductBuildState::Finished { job_id: None };
    let reason = reason.trim();
    let reason = if reason.is_empty() {
        "The companion rejected this configuration."
    } else {
        reason
    };
    let stored = reason
        .chars()
        .filter(|ch| !ch.is_control())
        .scan(0, |bytes, ch| {
            *bytes += ch.len_utf8();
            (*bytes <= 512).then_some(ch)
        })
        .collect::<String>();
    attempt.saved.failure_reason = Some(stored.clone());
    attempt.status = BuildStatus::Failed(stored);
    attempt.status_error = None;
}

fn observe_build(attempt: &mut TrackedBuild, received: ProductBuildAttempt) {
    let run = received.run;
    let job_id = run.job_id.clone();
    if !matches!(attempt.saved.state, SavedProductBuildState::Finished { .. }) {
        attempt.saved.state = SavedProductBuildState::Accepted {
            job_id: job_id.clone(),
        };
    }
    attempt.status = match run.status {
        RunStatus::Queued => BuildStatus::Queued(
            received
                .phase
                .as_deref()
                .and_then(ResourceWait::from_phase)
                .map_or_else(|| "Queued".to_owned(), |reason| reason.label().to_owned()),
        ),
        RunStatus::Running => {
            let progress = run
                .receipts
                .iter()
                .rev()
                .find(|receipt| receipt.status == StageStatus::Running);
            let label = match progress {
                Some(receipt) if receipt.stage == Stage::Verify => "Verifying…".to_owned(),
                Some(receipt) if receipt.stage == Stage::Publish => "Publishing…".to_owned(),
                Some(receipt) => match receipt.rows_total {
                    Some(total) => format!(
                        "Building · {} {}/{total}",
                        receipt.stage.label(),
                        receipt.rows_read
                    ),
                    None => format!("Building · {}", receipt.stage.label()),
                },
                None => "Building…".to_owned(),
            };
            BuildStatus::Running(label)
        }
        RunStatus::Completed => {
            let exact = received.publication.filter(|publication| {
                publication.job_id == job_id
                    && publication.plan_id == attempt.saved.plan_id
                    && publication.config_hash == received.config_hash
                    && super::published(&run)
            });
            if let Some(output) = exact {
                let coverage = format!(
                    "{} processed",
                    count_with_total(output.rows_read, output.total_rows, "row")
                );
                BuildStatus::Ready {
                    job_id: job_id.clone(),
                    coverage,
                }
            } else if attempt.output_checks < 2 {
                attempt.output_checks += 1;
                BuildStatus::Finalizing
            } else {
                BuildStatus::Failed(
                    "The completed run has no verified publication for this configuration."
                        .to_owned(),
                )
            }
        }
        RunStatus::Failed => BuildStatus::Failed(
            received
                .failure_reason
                .unwrap_or_else(|| "The analysis failed. Open Jobs for details.".to_owned()),
        ),
        RunStatus::Cancelled => BuildStatus::Cancelled,
        _ => BuildStatus::Checking,
    };
    if attempt.status.settled() {
        attempt.saved.state = SavedProductBuildState::Finished {
            job_id: Some(job_id),
        };
    }
}

pub(crate) fn action_key(action: ProductBuildAction) -> String {
    match action {
        ProductBuildAction::Recommended => "analysis-build-recommended".to_owned(),
        ProductBuildAction::Lens(lens) => format!("analysis-product-{}-build", lens.id()),
        _ => "analysis-build-product".to_owned(),
    }
}

impl State {
    pub(super) fn seed_product_build_fixture(&mut self, scene: &str) {
        use fleetworks_contracts::analysis::AnalysisRun;
        use fleetworks_contracts::analysis::ProductBuildCoverage;
        use fleetworks_contracts::analysis::ProductBuildPublication;
        use fleetworks_contracts::analysis::StageReceipt;

        if let Some(capabilities) = &mut self.connection.capabilities {
            capabilities
                .features
                .push(ANALYSIS_RECOMMENDATIONS_FEATURE.to_owned());
        }
        let Some((_, _, profile_job_id)) = self.current_build_profile() else {
            return;
        };
        let (Some(scope), Some(product)) = (
            self.analysis.scope.clone(),
            self.analysis.product(Lens::Pulse),
        ) else {
            return;
        };
        let mut coverage = ProductBuildCoverage::new(48_000, true, 256, 249);
        coverage.display_limit = Some(12);
        let mut plan =
            ProductBuildPlan::new(suggestion_config(scope, profile_job_id, product), coverage);
        plan.plan_id = "a".repeat(64);
        plan.config_hash = "b".repeat(64);
        plan.reason =
            "Dated delivery records, numeric durations, and regional comparisons.".to_owned();
        plan.method =
            "Weekly UTC means by region. Forecasts appear when the series qualifies.".to_owned();
        plan.limitations = vec!["The chart displays up to 12 weekly series values.".to_owned()];
        plan.config.scope.fields = ["delivery_minutes", "event_time", "region"]
            .map(str::to_owned)
            .to_vec();
        let builds = &mut self.analysis.builds;
        builds.history_loaded = true;
        builds.recommendation = Load::Ready(Some(plan.clone()));
        let action = ProductBuildAction::Recommended;
        if matches!(
            scene,
            "build-confirmation" | "build-edited" | "build-invalid"
        ) {
            let mut config = plan.config.clone();
            if scene == "build-edited" {
                config.scope.group_field = None;
                plan.config = config.clone();
                plan.method = "Weekly UTC means for all selected records.".to_owned();
            }
            let validation = if scene == "build-invalid" {
                config.scope.order_field = None;
                Load::Failed("Choose an ordered field".to_owned())
            } else {
                Load::Ready(plan.clone())
            };
            builds.draft = Some(ProductBuildDraft {
                config,
                action,
                title: plan.title.clone(),
                opener: action_key(action),
                validation,
                customized: scene != "build-confirmation",
                field_list: false,
                choosing_role: None,
                context: self.registration.context.clone(),
            });
            return;
        }
        if !scene.starts_with("build-") {
            return;
        }
        let saved = SavedProductBuild::new(
            action,
            plan.config.clone(),
            plan.plan_id.clone(),
            "request-build-fixture".to_owned(),
            "synthetic-registration".to_owned(),
        );
        let mut tracked = TrackedBuild::restore(saved);
        let mut run = AnalysisRun::new(
            "analysis-build-fixture".to_owned(),
            plan.config.scope.clone(),
            Lens::Pulse,
            RunMode::Continue,
        );
        let key = saved_key(&tracked.saved);
        let mut received = ProductBuildAttempt::new(run.clone(), &plan);
        match scene {
            "build-submitting" => tracked.status = BuildStatus::Submitting,
            "build-waiting" => {
                received.phase = Some(ResourceWait::Memory.phase().to_owned());
                observe_build(&mut tracked, received);
            }
            "build-running" => {
                run.status = RunStatus::Running;
                let mut stage = StageReceipt::new(Stage::Analyze, StageStatus::Running);
                stage.rows_read = 320;
                stage.rows_total = Some(48_000);
                run.receipts.push(stage);
                received.run = run;
                observe_build(&mut tracked, received);
            }
            "build-failed" => {
                received.run.status = RunStatus::Failed;
                received.failure_reason = Some("The source revision could not be read.".to_owned());
                observe_build(&mut tracked, received);
            }
            "build-ready" => {
                run.status = RunStatus::Completed;
                run.receipts.extend(
                    [Stage::Verify, Stage::Publish]
                        .map(|stage| StageReceipt::new(stage, StageStatus::Complete)),
                );
                received.run = run.clone();
                received.publication = Some(ProductBuildPublication::new(
                    &received,
                    48_000,
                    Some(48_000),
                ));
                observe_build(&mut tracked, received);
                self.analysis.run = Some(run);
            }
            _ => return,
        }
        builds.attempts.insert(key, tracked);
    }
}
