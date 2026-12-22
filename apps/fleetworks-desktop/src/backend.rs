//! Typed global read models and registered workstation activity.

use std::collections::BTreeMap;
use std::time::Duration;

use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::resource_admission::JobResources;
use fleetworks_contracts::resource_admission::ResourceWait;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use fleetworks_contracts::JOB_DETAIL_PATH;
use rune::TextEdit;
use serde::Deserialize;
use serde::Serialize;

use crate::app::Intent;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;

#[derive(Clone, Debug, Deserialize)]
pub struct ToolDefinition {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub inputs: Vec<String>,
    pub restrictions: String,
    pub timeout_seconds: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ToolCatalog {
    pub tools: Vec<ToolDefinition>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ModelRoute {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub account: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl ModelRoute {
    pub fn label(&self) -> String {
        if self.provider.is_empty() || self.model.is_empty() {
            "Unconfigured".into()
        } else if self.account.is_empty() {
            format!("{} · {}", self.provider, self.model)
        } else {
            format!("{} / {} · {}", self.provider, self.account, self.model)
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModelAssignment {
    #[serde(flatten)]
    pub primary: ModelRoute,
    #[serde(default)]
    pub fallbacks: Vec<ModelRoute>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModelDefaults {
    pub roles: Vec<String>,
    pub defaults: BTreeMap<String, serde_json::Value>,
    pub configuration_revision: u64,
    #[serde(default)]
    pub catalog: Vec<ModelCatalogEntry>,
    #[serde(default)]
    pub model_variants: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModelCatalogEntry {
    pub provider: String,
    pub account: String,
    pub model: String,
    pub efforts: Vec<String>,
}

impl ModelCatalogEntry {
    pub fn label(&self) -> String {
        format!("{} · {}", self.model, self.account)
    }
}

impl ModelDefaults {
    /// Only server-advertised canonical roles are active. Never infer role
    /// inheritance from archived or legacy objects in the configuration file.
    pub fn assignment(&self, role: &str) -> Option<ModelAssignment> {
        if !self.roles.iter().any(|candidate| candidate == role) {
            return None;
        }
        self.defaults
            .get(role)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct AccountMetadata {
    pub id: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub has_api_key: bool,
    pub credential_reference: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ToolCredentialMetadata {
    pub provider: String,
    pub primary_present: bool,
    pub fallback_present: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProfileSnapshot {
    pub configuration_revision: u64,
    pub configuration_format: u16,
    pub accounts: Vec<AccountMetadata>,
    pub tool_credentials: Vec<ToolCredentialMetadata>,
    pub setup_required: bool,
    pub portable_schema_version: u16,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ActivityJob {
    pub id: String,
    pub app: String,
    pub title: String,
    pub operation: String,
    pub state: String,
    pub phase: String,
    #[serde(default)]
    pub active_since: String,
    #[serde(default)]
    pub finished_at: String,
    pub progress_done: Option<i64>,
    pub progress_total: Option<i64>,
    pub error_summary: String,
    pub private_details_available: bool,
    pub activity_actions_available: bool,
    pub status_only: bool,
    #[serde(default)]
    pub can_cancel: bool,
    #[serde(default)]
    pub can_retry: bool,
    #[serde(default)]
    pub can_stop: bool,
    #[serde(default)]
    pub stop_pauses: bool,
    #[serde(default)]
    pub can_resume: bool,
    #[serde(default)]
    pub can_delete: bool,
    #[serde(default)]
    pub action_reason_code: String,
}

impl ActivityJob {
    #[must_use]
    pub(crate) fn display_name(&self) -> String {
        fleetworks_contracts::job_display_name(&self.operation, &self.title)
    }

    pub(crate) fn resource_wait(&self) -> Option<ResourceWait> {
        (!self.status_only && job_is_active(&self.state))
            .then(|| ResourceWait::from_phase(self.phase.trim()))
            .flatten()
    }

    pub(crate) fn resource_draining(&self) -> bool {
        !self.status_only && job_is_active(&self.state) && self.phase == "draining_resources"
    }

    pub(crate) fn visible_phase(&self) -> &str {
        if let Some(wait) = self.resource_wait() {
            wait.detail()
        } else if self.resource_draining() {
            "Releasing resources at a checkpoint"
        } else {
            &self.phase
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ActivityJobs {
    pub rows: Vec<ActivityJob>,
    pub activity_scope: ActivityScope,
    pub relation_counts_available: bool,
    pub activity_actions_available: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobStage {
    #[serde(default)]
    pub operation: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobDetail {
    pub job: ActivityJob,
    pub stages: Vec<JobStage>,
    pub private_details_available: bool,
    pub activity_actions_available: bool,
    #[serde(default)]
    pub maintenance_result: Option<crate::maintenance_result::MaintenanceResult>,
    #[serde(skip)]
    pub resources: Load<Option<JobResources>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LogEntry {
    pub ts: String,
    pub severity: String,
    pub message: String,
    pub job_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobLogs {
    pub rows: Vec<LogEntry>,
    pub available: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ReadKind {
    Tools,
    Models,
    Profile,
    Jobs,
    JobDetail,
    Logs,
}

impl ReadKind {
    pub fn is_activity(self) -> bool {
        matches!(self, Self::Jobs | Self::JobDetail | Self::Logs)
    }
}

#[derive(Clone, Debug)]
pub enum ReadRequest {
    Tools,
    Models,
    Profile,
    Jobs {},
    JobDetail { id: String },
    Logs { id: String },
}

impl ReadRequest {
    pub fn kind(&self) -> ReadKind {
        match self {
            Self::Tools => ReadKind::Tools,
            Self::Models => ReadKind::Models,
            Self::Profile => ReadKind::Profile,
            Self::Jobs { .. } => ReadKind::Jobs,
            Self::JobDetail { .. } => ReadKind::JobDetail,
            Self::Logs { .. } => ReadKind::Logs,
        }
    }
}

pub(crate) enum ReadResult {
    Tools(ToolCatalog),
    Models(ModelDefaults),
    Profile(ProfileSnapshot),
    JobDetail(Box<JobDetail>),
    Logs(JobLogs),
}

/// Local filtering of the already authorized rows. Never sent with a Jobs request.
pub(crate) struct JobsListFilter {
    pub(crate) search: TextEdit,
    pub(crate) group: Option<&'static str>,
}

impl Default for JobsListFilter {
    fn default() -> Self {
        Self {
            search: TextEdit::new(""),
            group: None,
        }
    }
}

impl JobsListFilter {
    pub(crate) fn active(&self) -> bool {
        self.group.is_some() || !self.search.text.trim().is_empty()
    }
}

pub struct Backend {
    pub(crate) jobs_filter: JobsListFilter,
    pub tools: Load<ToolCatalog>,
    pub(crate) tool_disclosure: Option<String>,
    pub(crate) role_disclosure: Option<String>,
    pub selected_tool: Option<String>,
    pub tool_inputs: TextEdit,
    pub models: Load<ModelDefaults>,
    pub profile: Load<ProfileSnapshot>,
    pub jobs: Load<ActivityJobs>,
    pub selected_job: Option<String>,
    pub(crate) focused_job_row: Option<String>,
    pub(crate) hovered_job_row: Option<String>,
    pub(crate) animate_jobs_pane: bool,
    pub detail: Load<JobDetail>,
    pub logs: Load<JobLogs>,
    pub selected_workspace_only: bool,
    pub message: Option<String>,
    pub(crate) refresh_errors: BTreeMap<ReadKind, String>,
    pub(crate) revisions: BTreeMap<ReadKind, u64>,
    requests: BTreeMap<ReadKind, RequestTask>,
}

impl Default for Backend {
    fn default() -> Self {
        Self {
            tools: Load::Idle,
            tool_disclosure: None,
            role_disclosure: None,
            selected_tool: None,
            tool_inputs: TextEdit::new("{}"),
            models: Load::Idle,
            profile: Load::Idle,
            jobs: Load::Idle,
            selected_job: None,
            jobs_filter: JobsListFilter::default(),
            focused_job_row: None,
            hovered_job_row: None,
            animate_jobs_pane: false,
            detail: Load::Idle,
            logs: Load::Idle,
            selected_workspace_only: false,
            message: None,
            refresh_errors: BTreeMap::new(),
            revisions: BTreeMap::new(),
            requests: BTreeMap::new(),
        }
    }
}

pub(crate) fn job_is_active(state: &str) -> bool {
    matches!(
        state.to_ascii_lowercase().as_str(),
        "queued" | "pending" | "running" | "active" | "waiting" | "reconciling" | "retry_scheduled"
    )
}

impl Backend {
    pub(crate) fn busy(&self) -> bool {
        !self.requests.is_empty()
    }

    pub(crate) fn in_flight(&self, kind: ReadKind) -> bool {
        self.requests.contains_key(&kind)
    }

    pub fn refresh_error(&self, kind: ReadKind) -> Option<&str> {
        self.refresh_errors.get(&kind).map(String::as_str)
    }

    pub fn is_unsynced(&self, kind: ReadKind) -> bool {
        self.refresh_errors.contains_key(&kind)
    }

    pub(crate) fn cancel_reads(&mut self) {
        self.requests.clear();
    }

    pub(crate) fn invalidate_activity(&mut self) {
        self.requests.retain(|kind, _| !kind.is_activity());
        self.refresh_errors.retain(|kind, _| !kind.is_activity());
        self.jobs = Load::Idle;
        self.jobs_filter = JobsListFilter::default();
        self.detail = Load::Idle;
        self.logs = Load::Idle;
        self.selected_job = None;
        self.animate_jobs_pane = false;
        for kind in [ReadKind::Jobs, ReadKind::JobDetail, ReadKind::Logs] {
            let revision = self.revisions.entry(kind).or_default();
            *revision = revision.wrapping_add(1);
        }
    }

    fn loading(&mut self, kind: ReadKind) {
        match kind {
            ReadKind::Tools if matches!(self.tools, Load::Ready(_)) => {}
            ReadKind::Tools => self.tools = Load::Loading,
            ReadKind::Models if matches!(self.models, Load::Ready(_)) => {}
            ReadKind::Models => self.models = Load::Loading,
            ReadKind::Profile if matches!(self.profile, Load::Ready(_)) => {}
            ReadKind::Profile => self.profile = Load::Loading,
            ReadKind::Jobs if matches!(self.jobs, Load::Ready(_)) => {}
            ReadKind::Jobs => self.jobs = Load::Loading,
            ReadKind::JobDetail
                if matches!(
                    (&self.detail, &self.selected_job),
                    (Load::Ready(detail), Some(id)) if &detail.job.id == id
                ) => {}
            ReadKind::JobDetail => self.detail = Load::Loading,
            ReadKind::Logs => self.logs = Load::Loading,
        }
    }

    pub(crate) fn failed(&mut self, kind: ReadKind, error: String) {
        self.refresh_errors.remove(&kind);
        match kind {
            ReadKind::Tools => self.tools = Load::Failed(error),
            ReadKind::Models => self.models = Load::Failed(error),
            ReadKind::Profile => self.profile = Load::Failed(error),
            ReadKind::Jobs => self.jobs = Load::Failed(error),
            ReadKind::JobDetail
                if matches!(
                    (&self.detail, &self.selected_job),
                    (Load::Ready(detail), Some(id)) if &detail.job.id == id
                ) =>
            {
                self.message = Some(error);
            }
            ReadKind::JobDetail => self.detail = Load::Failed(error),
            ReadKind::Logs => self.logs = Load::Failed(error),
        }
    }

    fn failed_refresh(&mut self, kind: ReadKind, error: String, authority_rejected: bool) {
        if !authority_rejected {
            let preserve_ready = match kind {
                ReadKind::Tools => matches!(self.tools, Load::Ready(_)),
                ReadKind::Models => matches!(self.models, Load::Ready(_)),
                ReadKind::Profile => matches!(self.profile, Load::Ready(_)),
                _ => false,
            };
            if preserve_ready {
                self.refresh_errors.insert(kind, error.clone());
                self.message = Some(error);
                return;
            }
        }
        self.failed(kind, error);
    }

    fn clear_refresh_error(&mut self, kind: ReadKind) {
        if self.refresh_errors.remove(&kind).is_some() && self.refresh_errors.is_empty() {
            self.message = None;
        }
    }
}

impl State {
    pub(crate) fn configuration_read_pending(&self) -> bool {
        self.backend.requests.contains_key(&ReadKind::Profile)
            || self.backend.requests.contains_key(&ReadKind::Models)
    }

    pub fn configuration_revision(&self) -> Option<u64> {
        let models = match &self.backend.models {
            Load::Ready(models) => Some(models.configuration_revision),
            _ => None,
        };
        let profile = match &self.backend.profile {
            Load::Ready(profile) => Some(profile.configuration_revision),
            _ => None,
        };
        models.into_iter().chain(profile).max()
    }

    pub fn refresh_page(&mut self) {
        match self.page {
            Page::Seed => {
                self.refresh_readiness();
                self.poll_maintenance_receipt_jobs();
                self.backend_read(ReadRequest::Models);
                self.backend_read(ReadRequest::Profile);
            }
            Page::Tools => self.backend_read(ReadRequest::Tools),
            Page::Vault => self.backend_read(ReadRequest::Profile),
            Page::Models => {
                self.backend_read(ReadRequest::Models);
                self.backend_read(ReadRequest::Profile);
            }
            Page::Profile => self.backend_read(ReadRequest::Profile),
            Page::Jobs => self.backend_read(ReadRequest::Jobs {}),
            Page::Workstation => {
                self.refresh_readiness();
                self.poll_maintenance_receipt_jobs();
                self.backend_read(ReadRequest::Profile);
                self.refresh_host_metrics();
            }
            _ => {}
        }
    }

    pub fn select_job(&mut self, id: &str) {
        let show_logs = self.backend.selected_job.is_none()
            && self.activity_tab == crate::logs::ActivityTab::Logs;
        if !show_logs {
            self.select_activity_tab(crate::logs::ActivityTab::Jobs);
        }
        let switching = self.backend.selected_job.as_deref() != Some(id);
        if switching {
            self.job_actions.confirmation = None;
            self.job_actions.message = None;
        }
        let Load::Ready(jobs) = &self.backend.jobs else {
            return;
        };
        if !jobs.rows.iter().any(|job| job.id == id) {
            return;
        }
        if switching {
            self.backend.detail = Load::Idle;
        }
        self.backend.animate_jobs_pane = self.page == Page::Jobs;
        self.backend.selected_job = Some(id.to_owned());
        self.selected_log_job_changed(id);
        self.backend.logs = Load::Idle;
        self.backend_read(ReadRequest::JobDetail { id: id.to_owned() });
        if show_logs {
            self.reveal_operational_logs();
        }
    }

    /// Leave the job log view without resetting the bounded job list or any submitted action.
    pub(crate) fn back_to_jobs(&mut self) -> Option<String> {
        let id = self.backend.selected_job.take()?;
        self.backend.animate_jobs_pane = self.page == Page::Jobs;
        self.backend.detail = Load::Idle;
        self.backend.logs = Load::Idle;
        self.job_actions.confirmation = None;
        self.job_actions.message = None;
        for kind in [ReadKind::JobDetail, ReadKind::Logs] {
            self.backend.requests.remove(&kind);
            self.backend.refresh_errors.remove(&kind);
            let revision = self.backend.revisions.entry(kind).or_default();
            *revision = revision.wrapping_add(1);
        }
        self.scoped_logs
            .select_target(crate::logs::LogTarget::Workstation);
        self.select_activity_tab(crate::logs::ActivityTab::Jobs);
        Some(id)
    }

    /// Cross-page links still resolve through the current registered node; the
    /// gateway may deny a job that is outside this workstation's associations.
    pub fn open_job(&mut self, id: &str) {
        let switching = self.backend.selected_job.as_deref() != Some(id);
        if switching {
            self.job_actions.confirmation = None;
            self.job_actions.message = None;
            self.backend.detail = Load::Idle;
        }
        if self.registration.context.is_none() {
            return;
        }
        let within_jobs = self.page == Page::Jobs;
        self.page = Page::Jobs;
        self.select_activity_tab(crate::logs::ActivityTab::Jobs);
        self.backend_read(ReadRequest::Jobs {});
        self.backend.animate_jobs_pane = within_jobs;
        self.backend.selected_job = Some(id.to_owned());
        self.selected_log_job_changed(id);
        self.backend.logs = Load::Idle;
        self.backend_read(ReadRequest::JobDetail { id: id.to_owned() });
    }

    pub fn refresh_job_logs(&mut self) {
        let Some(id) = &self.backend.selected_job else {
            return;
        };
        self.backend_read(ReadRequest::Logs { id: id.clone() });
    }

    /// Legacy fixture entrypoint; current activity is always workstation-scoped.
    pub fn set_activity_workspace_filter(&mut self, _narrow: bool) {
        self.backend.selected_workspace_only = false;
        self.scoped_logs
            .select_target(crate::logs::LogTarget::Workstation);
        self.backend.invalidate_activity();
        self.refresh_page();
    }

    pub fn backend_read(&mut self, request: ReadRequest) {
        if matches!(request, ReadRequest::Jobs { .. }) {
            self.refresh_scoped_jobs();
            return;
        }
        let kind = request.kind();
        let permission = if kind.is_activity() {
            Permission::ReadWorkstationActivity
        } else {
            Permission::ReadBackend
        };
        if !self.permission(permission) {
            self.backend
                .failed(kind, "Connect with permission for this read".into());
            return;
        }
        if kind.is_activity() && self.registration.context.is_none() {
            self.backend.failed(
                kind,
                "Register this workstation before loading its activity".into(),
            );
            return;
        }
        self.record(Intent::BackendRead { kind });
        if self.fixture {
            return;
        }
        let Some(client) = &self.client else { return };
        let client = if kind.is_activity() {
            let Some(context) = &self.registration.context else {
                return;
            };
            match client.with_registered_context(context) {
                Ok(client) => client,
                Err(error) => {
                    self.backend.failed(kind, error.to_string());
                    return;
                }
            }
        } else {
            client.clone()
        };
        self.backend.loading(kind);
        let revision = self.backend.revisions.entry(kind).or_default();
        *revision = revision.wrapping_add(1);
        let revision = *revision;
        self.backend.requests.remove(&kind);
        if let Some(services) = &self.services {
            if let Some(task) = services.backend_read(
                client,
                request,
                self.connection.epoch,
                self.origin_revision,
                revision,
            ) {
                self.backend.requests.insert(kind, task);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn complete_backend_read(
        &mut self,
        kind: ReadKind,
        revision: u64,
        result: Result<ReadResult, String>,
    ) {
        self.complete_backend_read_result(kind, revision, result, false);
    }

    pub(crate) fn complete_backend_read_result(
        &mut self,
        kind: ReadKind,
        revision: u64,
        result: Result<ReadResult, String>,
        authority_rejected: bool,
    ) {
        if self.backend.revisions.get(&kind) != Some(&revision) {
            return;
        }
        self.backend.requests.remove(&kind);
        let previous_configuration_revision = self.configuration_revision();
        match result {
            Ok(ReadResult::Tools(catalog)) => {
                self.backend.tools = Load::Ready(catalog);
                self.backend.clear_refresh_error(ReadKind::Tools);
            }
            Ok(ReadResult::Models(defaults)) => {
                self.backend.models = Load::Ready(defaults);
                self.backend.clear_refresh_error(ReadKind::Models);
            }
            Ok(ReadResult::Profile(profile)) => {
                if profile.configuration_format == 1 && profile.portable_schema_version == 4 {
                    self.backend.profile = Load::Ready(profile);
                    self.backend.clear_refresh_error(ReadKind::Profile);
                } else {
                    self.backend.failed(
                        ReadKind::Profile,
                        "Gateway profile requires the current explicit configuration format".into(),
                    );
                }
            }
            Ok(ReadResult::JobDetail(detail)) => {
                if self.backend.selected_job.as_deref() == Some(&detail.job.id) {
                    let reveal_logs = self.page == Page::Jobs
                        && self.activity_tab == crate::logs::ActivityTab::Logs
                        && !matches!(&self.backend.detail, Load::Ready(_));
                    let (transitioned, finished_active) = match &self.backend.detail {
                        Load::Ready(previous) if previous.job.id == detail.job.id => {
                            let changed = previous.job.state != detail.job.state
                                || previous.job.phase != detail.job.phase
                                || previous.job.progress_done != detail.job.progress_done
                                || previous.job.progress_total != detail.job.progress_total
                                || previous.job.error_summary != detail.job.error_summary;
                            let finished = job_is_active(&previous.job.state)
                                && !job_is_active(&detail.job.state);
                            (changed, finished)
                        }
                        _ => (false, false),
                    };
                    if let Load::Ready(jobs) = &mut self.backend.jobs {
                        if let Some(row) = jobs.rows.iter_mut().find(|row| row.id == detail.job.id)
                        {
                            *row = detail.job.clone();
                        }
                    }
                    self.scoped_jobs.update_row(&detail.job);
                    self.backend.detail = Load::Ready(*detail);
                    self.reconcile_job_action_on_detail();
                    self.sync_operational_logs_with_selected_job(transitioned);
                    if reveal_logs {
                        self.reveal_control(crate::logs::SECTION_KEY);
                    }
                    if finished_active && !self.fixture {
                        self.refresh_readiness();
                    }
                } else {
                    self.backend
                        .failed(kind, "Gateway returned a different job".into());
                }
            }
            Ok(ReadResult::Logs(logs)) => {
                if logs
                    .rows
                    .iter()
                    .all(|row| Some(row.job_id.as_str()) == self.backend.selected_job.as_deref())
                {
                    self.backend.logs = Load::Ready(logs);
                } else {
                    self.backend
                        .failed(kind, "Gateway returned logs for a different job".into());
                }
            }
            Err(error) => self.backend.failed_refresh(kind, error, authority_rejected),
        }
        if self.configuration_revision() != previous_configuration_revision {
            self.submissions.invalidate_confirmations();
            if self
                .maintenance
                .confirmation
                .as_ref()
                .is_some_and(|confirmation| !self.maintenance_confirmation_matches(confirmation))
            {
                self.cancel_maintenance_confirmation();
                self.maintenance.message =
                    Some("Backend configuration changed. Review the operation again.".into());
            }
            self.configuration.confirmation = None;
            self.transfer.confirmation = None;
        }
    }
}

impl GatewayEffects {
    fn backend_read(
        &self,
        client: Client,
        request: ReadRequest,
        epoch: u64,
        origin_revision: u64,
        revision: u64,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let kind = request.kind();
        let task = self.runtime.spawn(async move {
            let reply = read(&client, request).await;
            let authority_rejected = matches!(
                &reply,
                Err(fleetworks_contracts::ClientError::Status(401 | 403))
            );
            let result = reply.map_err(|error| error.to_string());
            ui.update(move |state, _| {
                if state.connection.epoch == epoch
                    && (!kind.is_activity() || state.origin_revision == origin_revision)
                {
                    state.complete_backend_read_result(kind, revision, result, authority_rejected);
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }
}

async fn read(
    client: &Client,
    request: ReadRequest,
) -> Result<ReadResult, fleetworks_contracts::ClientError> {
    #[derive(Serialize)]
    struct ActivityQuery<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a str>,
        limit: u16,
    }
    match request {
        ReadRequest::Tools => client.get("/api/v1/tools").await.map(ReadResult::Tools),
        ReadRequest::Models => client
            .get("/api/v1/models/defaults")
            .await
            .map(ReadResult::Models),
        ReadRequest::Profile => client.get("/api/v1/profile").await.map(ReadResult::Profile),
        // Lists use the registered Jobs controller's explicit newest/cursor
        // contract; this generic detail adapter cannot issue a legacy list.
        ReadRequest::Jobs { .. } => Err(fleetworks_contracts::ClientError::InvalidRequest),
        ReadRequest::JobDetail { id } => {
            let mut detail = read_job_detail(client, &id).await?;
            if client.supports_resource_admission()
                && detail.private_details_available
                && detail.job.private_details_available
                && !detail.job.status_only
                && job_is_active(&detail.job.state)
            {
                detail.resources =
                    match tokio::time::timeout(Duration::from_secs(2), client.job_resources(&id))
                        .await
                    {
                        Ok(Ok(resources)) => Load::Ready(resources),
                        _ => Load::Failed("Live resource details unavailable.".into()),
                    };
            }
            Ok(ReadResult::JobDetail(Box::new(detail)))
        }
        ReadRequest::Logs { id } => client
            .get_with_query(
                "/api/v1/logs",
                &ActivityQuery {
                    id: Some(&id),
                    limit: 100,
                },
            )
            .await
            .map(ReadResult::Logs),
    }
}

pub(crate) async fn read_job_detail(client: &Client, id: &str) -> Result<JobDetail, ClientError> {
    #[derive(Serialize)]
    struct DetailQuery<'a> {
        id: &'a str,
        limit: u16,
    }

    client
        .get_with_query(JOB_DETAIL_PATH, &DetailQuery { id, limit: 100 })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tools() -> ToolCatalog {
        ToolCatalog {
            tools: vec![ToolDefinition {
                id: "whois".into(),
                name: "WHOIS".into(),
                category: "domain".into(),
                description: "Domain lookup".into(),
                inputs: vec!["domain".into()],
                restrictions: String::new(),
                timeout_seconds: 30,
            }],
        }
    }

    fn sample_models() -> ModelDefaults {
        ModelDefaults {
            roles: vec!["extractor".into()],
            defaults: BTreeMap::new(),
            configuration_revision: 3,
            catalog: Vec::new(),
            model_variants: BTreeMap::new(),
        }
    }

    fn sample_profile() -> ProfileSnapshot {
        ProfileSnapshot {
            configuration_revision: 3,
            configuration_format: 1,
            accounts: Vec::new(),
            tool_credentials: Vec::new(),
            setup_required: false,
            portable_schema_version: 4,
        }
    }

    #[test]
    fn job_is_active_includes_retry_scheduled_and_excludes_terminal_states() {
        for active in [
            "queued",
            "pending",
            "running",
            "active",
            "waiting",
            "reconciling",
            "retry_scheduled",
            "RETRY_SCHEDULED",
        ] {
            assert!(job_is_active(active), "{active} should be active");
        }
        for terminal in ["completed", "failed", "cancelled", "dead", "succeeded"] {
            assert!(!job_is_active(terminal), "{terminal} should be terminal");
        }
    }

    #[test]
    fn transient_refresh_failures_preserve_loaded_tools_models_and_profile_with_unsynced_state() {
        let mut state = State::fixture();
        state.backend.tools = Load::Ready(sample_tools());
        state.backend.models = Load::Ready(sample_models());
        state.backend.profile = Load::Ready(sample_profile());

        for kind in [ReadKind::Tools, ReadKind::Models, ReadKind::Profile] {
            state.backend.revisions.insert(kind, 1);
            state.complete_backend_read_result(
                kind,
                1,
                Err("503 Service Unavailable".into()),
                false,
            );
            assert!(state.backend.is_unsynced(kind));
            assert_eq!(
                state.backend.refresh_error(kind),
                Some("503 Service Unavailable")
            );
        }
        assert!(matches!(state.backend.tools, Load::Ready(_)));
        assert!(matches!(state.backend.models, Load::Ready(_)));
        assert!(matches!(state.backend.profile, Load::Ready(_)));

        // Authority rejection clears loaded data immediately.
        state.complete_backend_read_result(
            ReadKind::Models,
            1,
            Err("401 Unauthorized".into()),
            true,
        );
        assert!(matches!(state.backend.models, Load::Failed(_)));
        assert!(!state.backend.is_unsynced(ReadKind::Models));

        // Authority/backend change via disconnect clears all loaded state and unsynced flags.
        state.disconnect();
        assert!(matches!(state.backend.tools, Load::Idle));
        assert!(matches!(state.backend.models, Load::Idle));
        assert!(matches!(state.backend.profile, Load::Idle));
        assert!(!state.backend.is_unsynced(ReadKind::Tools));
        assert!(!state.backend.is_unsynced(ReadKind::Profile));
    }
}
