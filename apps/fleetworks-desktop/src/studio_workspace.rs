//! Registered investigations and human review. Source payloads stay in their owning views.

use fleetworks_contracts::analysis::{AnalysisRun, DatasetRef, Finding};
use fleetworks_contracts::context::{Permission, RegisteredContext};
use fleetworks_contracts::studio::{
    Availability, Case, CaseChange, CasePage, FindingRef, Review, ReviewPage, ReviewSummary,
    Source, StudioRequest, StudioResponse, CAPABILITY, MAX_PAGE_SIZE, REVIEW_LIST_CAPABILITY,
    REVIEW_PROGRESS_CAPABILITY,
};
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::ClientError;
use rune::{Cx, El, TextEdit, Tx};
use rune_kit::{Kit, TextInput};

use crate::accessibility::ViewPreferences;
use crate::app::{Load, State};
use crate::connection::RequestTask;
use crate::icons;
use crate::theme;
use crate::ui_components::ActionButton;
use crate::views;
use crate::visual_primitives::{self, Segment};
use crate::workspace_navigation::WorkspaceRoute;

#[derive(Clone)]
enum Draft {
    Create,
    Rename,
    Add,
}

#[derive(Default)]
pub(crate) struct Workspace {
    cases: Vec<Case>,
    cursor: Option<String>,
    case: Option<Case>,
    selected_case: Option<String>,
    title: TextEdit,
    draft: Option<Draft>,
    selected_source: Option<Source>,
    show_archived: bool,
    show_case_timeline: bool,
    show_unlinked: bool,
    pub(crate) show_cases: bool,
    observation: Option<(RegisteredContext, Observation)>,
    request: Option<RequestTask>,
    case_generation: u64,
    uncertain: Option<StudioRequest>,
    error: Option<String>,
    review_request: Option<RequestTask>,
    review_generation: u64,
    review_read: Option<FindingRef>,
    review_error: Option<(FindingRef, String)>,
    review_retry: Option<StudioRequest>,
    reviews: Vec<Review>,
    review_queue: Vec<ReviewSummary>,
    review_queue_cursor: Option<String>,
    review_queue_request: Option<RequestTask>,
    review_queue_generation: u64,
}

const MAX_REVIEW_PROJECTION: usize = 96;

impl Workspace {
    pub(crate) fn has_selected_case(&self) -> bool {
        self.selected_case.is_some()
    }

    pub(crate) fn select_imported_source(&mut self, source: &DatasetRef) {
        if matches!(self.draft, Some(Draft::Create)) {
            self.selected_source = Some(Source::Dataset {
                dataset: source.key.clone(),
                revision: source.revision.clone(),
            });
            self.show_cases = true;
        }
    }
}

impl State {
    pub(crate) fn studio_cases_supported(&self) -> bool {
        self.permission(Permission::ReadWorkstationActivity)
            && self.registration.context.is_some()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == CAPABILITY)
                })
    }

    fn studio_request(
        &self,
        request: StudioRequest,
        apply: impl FnOnce(&mut State, Result<StudioResponse, ClientError>) + Send + 'static,
    ) -> Option<RequestTask> {
        if !self.studio_cases_supported()
            || (request.is_write() && !self.permission(Permission::SubmitInteractive))
        {
            return None;
        }
        self.registered_analysis_launch(
            move |client| async move { Ok(client.studio(request).await) },
            move |state, result| apply(state, result.unwrap_or(Err(ClientError::Transport))),
        )
    }

    pub(crate) fn refresh_studio_workspace(&mut self) {
        if !self.studio_cases_supported() {
            return;
        }
        self.refresh_analysis_catalog();
        if self.studio_workspace.request.is_none() && self.studio_workspace.uncertain.is_none() {
            if let Some(case_id) = self.studio_workspace.selected_case.clone() {
                self.read_studio_case(case_id);
            } else {
                self.list_studio_cases(false);
            }
        }
        self.refresh_active_studio_review();
        self.refresh_studio_review_queue();
    }

    fn list_studio_cases(&mut self, append: bool) {
        if self.studio_workspace.request.is_some() || !self.studio_cases_supported() {
            return;
        }
        let after = if append {
            let Some(cursor) = &self.studio_workspace.cursor else {
                return;
            };
            Some(cursor.clone())
        } else {
            None
        };
        self.studio_workspace.error = None;
        self.studio_workspace.case_generation =
            self.studio_workspace.case_generation.wrapping_add(1);
        let generation = self.studio_workspace.case_generation;
        self.studio_workspace.request = self.studio_request(
            StudioRequest::List {
                after,
                limit: MAX_PAGE_SIZE,
            },
            move |state, result| {
                let studio = &mut state.studio_workspace;
                if studio.case_generation != generation {
                    return;
                }
                studio.request = None;
                match result {
                    Ok(StudioResponse::Cases(CasePage {
                        cases, next_cursor, ..
                    })) => {
                        if !append {
                            studio.cases.clear();
                        }
                        for case in cases {
                            if let Some(existing) = studio
                                .cases
                                .iter_mut()
                                .find(|existing| existing.id == case.id)
                            {
                                *existing = case;
                            } else {
                                studio.cases.push(case);
                            }
                        }
                        studio.cursor = next_cursor;
                    }
                    Err(error) => studio.error = Some(error.to_string()),
                    _ => studio.error = Some("Investigation list unavailable.".to_owned()),
                }
            },
        );
    }

    pub(crate) fn studio_case_targets(&self) -> impl Iterator<Item = (&str, &str)> {
        let permitted = self.studio_cases_supported();
        self.studio_workspace
            .cases
            .iter()
            .filter(move |case| permitted && !case.archived)
            .map(|case| (case.id.as_str(), case.title.as_str()))
    }

    pub(crate) fn open_studio_case(&mut self, case_id: String, tx: &mut Tx) {
        if !self.studio_cases_supported() || self.studio_workspace.uncertain.is_some() {
            return;
        }
        let from = self.workspace_route();
        self.studio_workspace.observation = None;
        self.studio_workspace.selected_case = Some(case_id);
        self.studio_workspace.request = None;
        self.studio_workspace.case = None;
        self.studio_workspace.show_case_timeline = false;
        self.studio_workspace.show_unlinked = false;
        self.studio_workspace.draft = None;
        self.studio_workspace.show_cases = true;
        self.open_workspace_route(WorkspaceRoute::Studio, tx);
        if from != WorkspaceRoute::Studio {
            self.set_workspace_return(from, "analysis-studio-cases".to_owned());
        }
        tx.scroll_to_y("studio-investigations-scroll", 0.0);
    }

    fn read_studio_case(&mut self, case_id: String) {
        self.studio_workspace.error = None;
        self.studio_workspace.case = None;
        self.studio_workspace.case_generation =
            self.studio_workspace.case_generation.wrapping_add(1);
        let generation = self.studio_workspace.case_generation;
        self.studio_workspace.request = self.studio_request(
            StudioRequest::Get {
                case_id: case_id.clone(),
            },
            move |state, result| {
                let studio = &mut state.studio_workspace;
                if studio.case_generation != generation
                    || studio.selected_case.as_ref() != Some(&case_id)
                {
                    return;
                }
                studio.request = None;
                match result {
                    Ok(StudioResponse::Case(case)) if case.id == case_id => {
                        studio.case = Some(case)
                    }
                    Err(error) => studio.error = Some(error.to_string()),
                    _ => studio.error = Some("This investigation is unavailable.".to_owned()),
                }
            },
        );
    }

    fn case_request(&mut self, request: StudioRequest) {
        self.studio_workspace.error = None;
        self.studio_workspace.uncertain = Some(request.clone());
        self.studio_workspace.request = self.studio_request(request, |state, result| {
            let studio = &mut state.studio_workspace;
            studio.request = None;
            match result {
                Ok(StudioResponse::Case(case)) => {
                    studio.uncertain = None;
                    studio.draft = None;
                    studio.selected_source = None;
                    studio.selected_case = Some(case.id.clone());
                    studio.show_archived = case.archived;
                    let mut metadata = case.clone();
                    metadata.members.clear();
                    studio.cases.retain(|known| known.id != case.id);
                    studio.cases.insert(0, metadata);
                    studio.case = Some(case);
                    studio.cursor = None;
                }
                Err(error) => {
                    if !uncertain_write(&error) {
                        studio.uncertain = None;
                    }
                    let reload = matches!(error, ClientError::Status(409))
                        .then(|| studio.selected_case.clone())
                        .flatten();
                    if let Some(id) = reload {
                        state.read_studio_case(id);
                    }
                    state.studio_workspace.error = Some(error.to_string());
                }
                _ => studio.error = Some("Could not confirm the investigation change.".to_owned()),
            }
        });
        if self.studio_workspace.request.is_none() {
            self.studio_workspace.uncertain = None;
            self.studio_workspace.error = Some("Investigation changes are unavailable.".to_owned());
        }
    }

    fn submit_case_change(&mut self, change: CaseChange) {
        let Some(case) = &self.studio_workspace.case else {
            return;
        };
        if self.studio_workspace.request.is_some()
            || self.studio_workspace.uncertain.is_some()
            || case.archived != matches!(change, CaseChange::Restore)
        {
            return;
        }
        let Ok(request_id) = crate::platform::request_id() else {
            return;
        };
        let request = StudioRequest::Update {
            request_id,
            case_id: case.id.clone(),
            expected_revision: case.revision,
            change,
        };
        self.case_request(request);
    }

    fn submit_studio_draft(&mut self) {
        use Draft::{Add, Create, Rename};
        let draft = self.studio_workspace.draft.clone();
        let title = self.studio_workspace.title.text.trim().to_owned();
        let source = self.studio_workspace.selected_source.clone();
        match (draft, source) {
            (Some(Create), Some(source)) if !title.is_empty() => {
                if self.studio_workspace.request.is_some()
                    || self.studio_workspace.uncertain.is_some()
                {
                    return;
                }
                let Ok(request_id) = crate::platform::request_id() else {
                    return;
                };
                self.case_request(StudioRequest::Create {
                    request_id,
                    title,
                    source,
                });
            }
            (Some(Rename), _) if !title.is_empty() => {
                self.submit_case_change(CaseChange::Rename { title })
            }
            (Some(Add), Some(source)) => self.submit_case_change(CaseChange::Add { source }),
            _ => (),
        }
    }

    fn back_to_studio_cases(&mut self, tx: &mut Tx) {
        if self.studio_workspace.uncertain.is_some() {
            return;
        }
        let studio = &mut self.studio_workspace;
        studio.request = None;
        studio.case = None;
        studio.selected_case = None;
        studio.draft = None;
        studio.error = None;
        self.list_studio_cases(false);
        tx.focus("analysis-studio-cases", tx.focus_visible());
    }

    pub(crate) fn can_start_investigation(&self) -> bool {
        self.studio_cases_supported()
            && self.permission(Permission::SubmitInteractive)
            && self.studio_workspace.uncertain.is_none()
            && self.studio_workspace.draft.is_none()
    }

    pub(crate) fn start_investigation(&mut self, source: Source, tx: &mut Tx) {
        let authorized = match &source {
            Source::Actor { .. } => self.permission(Permission::ReadBackend),
            Source::Observation { observation_id } => self
                .studio_observation()
                .is_some_and(|observation| observation.id == *observation_id),
            _ => false,
        };
        if !authorized || !self.can_start_investigation() {
            return;
        }
        let origin = self.workspace_route();
        if self.analysis_pinned_product_visible() {
            self.close_analysis_output();
        }
        let studio = &mut self.studio_workspace;
        studio.case_generation = studio.case_generation.wrapping_add(1);
        studio.request = None;
        studio.case = None;
        studio.selected_case = None;
        studio.observation = None;
        studio.show_cases = true;
        studio.show_archived = false;
        studio.draft = Some(Draft::Create);
        studio.title.replace_text("");
        studio.selected_source = Some(source);
        if origin != WorkspaceRoute::Studio {
            self.open_workspace_route(WorkspaceRoute::Studio, tx);
            self.set_workspace_return(origin, "actor-start-investigation".into());
        }
        tx.scroll_to_y("studio-investigations-scroll", 0.0);
        tx.focus("studio-investigation-title", tx.focus_visible());
    }

    pub(crate) fn show_studio_cases(&mut self, tx: &mut Tx) {
        self.studio_workspace.observation = None;
        self.studio_workspace.show_cases = true;
        self.refresh_studio_workspace();
        tx.focus("analysis-studio-cases", tx.focus_visible());
    }

    pub(crate) fn studio_finding_targets(&self) -> Vec<(FindingRef, &str)> {
        if !self.analysis_supported() || !self.permission(Permission::ReadWorkstationActivity) {
            return Vec::new();
        }
        let live = self
            .analysis
            .exploration
            .as_ref()
            .and_then(|exploration| exploration.snapshot.as_ref())
            .map(|snapshot| &snapshot.run);
        live.or(self.analysis.run.as_ref())
            .map_or_else(Vec::new, |run| {
                run.findings
                    .iter()
                    .take(24)
                    .filter_map(|finding| {
                        Some((finding_reference(run, finding)?, finding.title.as_str()))
                    })
                    .collect()
            })
    }

    pub(crate) fn open_studio_finding(&mut self, finding: FindingRef, tx: &mut Tx) {
        if self.analysis_supported() && self.permission(Permission::ReadWorkstationActivity) {
            let opener = "analysis-studio-cases";
            let from = self.workspace_route();
            if from != WorkspaceRoute::Studio {
                self.open_workspace_route(WorkspaceRoute::Studio, tx);
                self.set_workspace_return(from, opener.to_owned());
            }
            self.open_pinned_studio_result(
                finding.dataset.clone(),
                finding.revision.clone(),
                finding.job_id.clone(),
                Some(finding.finding_id.clone()),
                opener,
                tx,
            );
        }
    }

    fn studio_review_list_supported(&self) -> bool {
        self.studio_cases_supported()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == REVIEW_LIST_CAPABILITY)
                })
    }

    pub(crate) fn refresh_studio_review_queue(&mut self) {
        self.load_studio_review_queue(false);
    }

    pub(crate) fn load_more_studio_reviews(&mut self) {
        self.load_studio_review_queue(true);
    }

    pub(crate) fn studio_review_queue_has_more(&self) -> bool {
        self.studio_review_list_supported()
            && self.studio_workspace.review_queue_cursor.is_some()
            && self.studio_workspace.review_queue.len() < MAX_REVIEW_PROJECTION
    }

    fn load_studio_review_queue(&mut self, append: bool) {
        if !self.studio_review_list_supported()
            || self.studio_workspace.review_queue_request.is_some()
        {
            return;
        }
        let after = if append {
            if !self.studio_review_queue_has_more() {
                return;
            }
            self.studio_workspace.review_queue_cursor.clone()
        } else {
            None
        };
        let queue = &mut self.studio_workspace;
        queue.review_queue_generation = queue.review_queue_generation.wrapping_add(1);
        let generation = queue.review_queue_generation;
        self.studio_workspace.review_queue_request = self.studio_request(
            if self.connection.capabilities.as_ref().is_some_and(|caps| {
                caps.features
                    .iter()
                    .any(|feature| feature == REVIEW_PROGRESS_CAPABILITY)
            }) {
                StudioRequest::ListReviewProgress {
                    after,
                    limit: MAX_PAGE_SIZE,
                }
            } else {
                StudioRequest::ListReviews {
                    after,
                    limit: MAX_PAGE_SIZE,
                }
            },
            move |state, result| {
                let queue = &mut state.studio_workspace;
                if queue.review_queue_generation != generation {
                    return;
                }
                queue.review_queue_request = None;
                let Ok(StudioResponse::Reviews(ReviewPage {
                    reviews,
                    next_cursor,
                    ..
                })) = result
                else {
                    if !append {
                        queue.review_queue.clear();
                        queue.review_queue_cursor = None;
                    }
                    return;
                };
                if !append {
                    queue.review_queue.clear();
                }
                for summary in reviews {
                    if let Some(existing) = queue
                        .review_queue
                        .iter_mut()
                        .find(|entry| entry.review.finding == summary.review.finding)
                    {
                        if existing.review.revision <= summary.review.revision {
                            *existing = summary;
                        }
                    } else if queue.review_queue.len() < MAX_REVIEW_PROJECTION {
                        queue.review_queue.push(summary);
                    }
                }
                queue.review_queue_cursor = next_cursor;
            },
        );
    }

    /// Never infer completion from a single disposition or an older companion.
    pub(crate) fn missing_studio_reviews(&self, job_id: &str) -> Option<usize> {
        if !self.studio_review_list_supported() {
            return None;
        }
        let summary = self
            .studio_workspace
            .review_queue
            .iter()
            .find(|item| item.review.finding.job_id == job_id)?;
        let key = &summary.review.finding;
        let known = self
            .studio_reviews()
            .filter(|review| {
                review.finding.job_id == job_id
                    && review.finding.dataset == key.dataset
                    && review.finding.revision == key.revision
            })
            .count();
        let missing = summary.reviewable?.checked_sub(known)?;
        // A later page may already contain some of these dispositions.
        (missing == 0 || self.studio_workspace.review_queue_cursor.is_none()).then_some(missing)
    }

    pub(crate) fn studio_review_title(&self, finding: &FindingRef) -> Option<&str> {
        if !self.studio_review_list_supported() {
            return None;
        }
        self.studio_workspace
            .review_queue
            .iter()
            .find(|summary| &summary.review.finding == finding)
            .map(|summary| summary.title.as_str())
    }

    pub(crate) fn studio_reviews(&self) -> impl Iterator<Item = &Review> {
        let permitted = self.studio_cases_supported();
        let queue_available = self.studio_review_list_supported();
        let workspace = &self.studio_workspace;
        let exact = workspace.reviews.iter().filter(move |review| {
            permitted
                && (!queue_available
                    || !workspace.review_queue.iter().any(|queued| {
                        queued.review.finding == review.finding
                            && queued.review.revision >= review.revision
                    }))
        });
        let listed = workspace
            .review_queue
            .iter()
            .map(|summary| &summary.review)
            .filter(move |review| {
                queue_available
                    && !workspace.reviews.iter().any(|exact| {
                        exact.finding == review.finding && exact.revision > review.revision
                    })
            });
        exact.chain(listed)
    }

    pub(crate) fn refresh_active_studio_review(&mut self) {
        let active = self
            .active_studio_finding()
            .and_then(|(run, finding)| finding_reference(run, finding));
        if let Some(finding) = active {
            self.read_studio_review(finding);
        }
    }

    pub(crate) fn read_studio_review(&mut self, finding: FindingRef) {
        if self.studio_workspace.review_read.as_ref() == Some(&finding)
            || !self.studio_cases_supported()
            || self.studio_workspace.review_retry.is_some()
        {
            return;
        }
        self.studio_workspace.review_read = Some(finding.clone());
        self.studio_workspace.review_error = None;
        self.studio_workspace.review_generation =
            self.studio_workspace.review_generation.wrapping_add(1);
        let generation = self.studio_workspace.review_generation;
        self.studio_workspace.review_request = self.studio_request(
            StudioRequest::GetReview {
                finding: finding.clone(),
            },
            move |state, result| {
                if state.studio_workspace.review_generation != generation
                    || state.studio_workspace.review_read.as_ref() != Some(&finding)
                {
                    return;
                }
                state.studio_workspace.review_request = None;
                if let Ok(StudioResponse::Review(review)) = result {
                    state.record_studio_review(review);
                } else {
                    state.studio_workspace.review_error =
                        Some((finding, "Review disposition could not be read.".to_owned()));
                }
            },
        );
    }

    pub(crate) fn review_studio_finding(&mut self, finding: FindingRef, reviewed: bool) {
        if self.studio_workspace.review_retry.is_some()
            || self.studio_workspace.review_request.is_some()
        {
            return;
        }
        let Some(revision) = self
            .studio_reviews()
            .find(|review| review.finding == finding)
            .map(|review| review.revision)
        else {
            return;
        };
        let Ok(request_id) = crate::platform::request_id() else {
            return;
        };
        self.send_studio_review(StudioRequest::SetReview {
            request_id,
            finding,
            expected_revision: revision,
            reviewed,
        });
    }

    fn send_studio_review(&mut self, request: StudioRequest) {
        let StudioRequest::SetReview { finding, .. } = &request else {
            return;
        };
        let finding = finding.clone();
        let missing_review_finding = finding.clone();
        self.studio_workspace.review_retry = Some(request.clone());
        self.studio_workspace.review_error = None;
        self.studio_workspace.review_generation =
            self.studio_workspace.review_generation.wrapping_add(1);
        let generation = self.studio_workspace.review_generation;
        self.studio_workspace.review_request =
            self.studio_request(request, move |state, result| {
                if state.studio_workspace.review_generation != generation {
                    return;
                }
                state.studio_workspace.review_request = None;
                match result {
                    Ok(StudioResponse::Review(review)) => {
                        state.studio_workspace.review_retry = None;
                        state.record_studio_review(review);
                        state.studio_workspace.review_queue_request = None;
                        state.refresh_studio_review_queue();
                        state.refresh_active_studio_review();
                    }
                    Err(error) => {
                        if !uncertain_write(&error) {
                            let studio = &mut state.studio_workspace;
                            studio.review_retry = None;
                            studio.review_read = None;
                            studio.reviews.retain(|review| review.finding != finding);
                            state.read_studio_review(finding.clone());
                        }
                        state.studio_workspace.review_error = Some((finding, error.to_string()));
                    }
                    _ => {
                        state.studio_workspace.review_error =
                            Some((finding, "Could not confirm finding review.".to_owned()))
                    }
                }
            });
        if self.studio_workspace.review_request.is_none() {
            self.studio_workspace.review_retry = None;
            self.studio_workspace.review_error = Some((
                missing_review_finding,
                "Finding review is currently unavailable.".into(),
            ));
        }
    }

    fn record_studio_review(&mut self, review: Review) {
        let reviews = &mut self.studio_workspace.reviews;
        reviews.retain(|entry| entry.finding != review.finding);
        // This is a projection for these views, not an authoritative review inventory.
        if reviews.len() >= MAX_REVIEW_PROJECTION {
            reviews.remove(0);
        }
        reviews.push(review);
    }
}

fn uncertain_write(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Transport
            | ClientError::Timeout
            | ClientError::Status(500..=599)
            | ClientError::InvalidResponse
            | ClientError::ResponseTooLarge
    )
}

pub(crate) fn finding_reference(run: &AnalysisRun, finding: &Finding) -> Option<FindingRef> {
    let id = finding.id.as_ref()?;
    run.finding(id).map(|_| {
        FindingRef::new(
            run.scope.dataset.clone(),
            run.scope.revision.clone(),
            run.job_id.clone(),
            id.clone(),
        )
    })
}

pub(crate) fn review_action(
    state: &State,
    run: &AnalysisRun,
    finding: &Finding,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let Some(reference) = finding_reference(run, finding) else {
        return views::quiet("Review unavailable · no unique finding ID", kit).wrap_anywhere();
    };
    if !state.studio_cases_supported() {
        return views::quiet("Finding review unavailable on this companion", kit).wrap_anywhere();
    }
    let studio = &state.studio_workspace;
    let error = studio
        .review_error
        .as_ref()
        .filter(|(finding, _)| finding == &reference)
        .map(|(_, error)| views::quiet(error, kit).role("alert").wrap_anywhere());
    let retry = studio.review_retry.as_ref().filter(|request| {
        matches!(request, StudioRequest::SetReview { finding, .. } if finding == &reference)
    });
    if let Some(request) = retry.filter(|_| studio.review_request.is_none()).cloned() {
        let check = reference.clone();
        return rune::row()
            .gap(6.0)
            .flex_wrap()
            .children(error)
            .child(
                ActionButton::new("Retry review")
                    .on_press(move |state: &mut State| state.send_studio_review(request.clone()))
                    .build(kit, preferences, None),
            )
            .child(
                ActionButton::new("Check review state")
                    .on_press(move |state: &mut State| {
                        state.studio_workspace.review_retry = None;
                        state.studio_workspace.review_read = None;
                        state.read_studio_review(check.clone());
                    })
                    .build(kit, preferences, None),
            );
    }
    if let Some(review) = state
        .studio_reviews()
        .find(|review| review.finding == reference)
    {
        let reviewed = review.reviewed;
        return rune::row()
            .gap(6.0)
            .center_y()
            .flex_wrap()
            .children(error)
            .child(views::quiet(
                if reviewed { "Reviewed" } else { "Not reviewed" },
                kit,
            ))
            .children(state.permission(Permission::SubmitInteractive).then(|| {
                ActionButton::new(if reviewed {
                    "Mark unreviewed"
                } else {
                    "Mark reviewed"
                })
                .key("studio-review-disposition")
                .disabled(studio.review_request.is_some())
                .on_press(move |state: &mut State| {
                    state.review_studio_finding(reference.clone(), !reviewed)
                })
                .build(kit, preferences, None)
            }));
    }
    rune::row().gap(6.0).flex_wrap().children(error).child(
        ActionButton::new("Check review status")
            .key("studio-read-review")
            .disabled(studio.review_request.is_some())
            .on_press(move |state: &mut State| {
                state.studio_workspace.review_read = None;
                state.read_studio_review(reference.clone());
            })
            .build(kit, preferences, None),
    )
}

fn investigation_sources(state: &State, kit: &Kit) -> El {
    use crate::theme::StatusTone;
    let choices = [
        (
            WorkspaceRoute::Datasets,
            "Browse datasets",
            "Compare records and explore changes",
            &icons::DATA,
            StatusTone::Cyan,
            state.analysis_supported(),
        ),
        (
            WorkspaceRoute::Actors,
            "Find an actor",
            "Trace relationships and evidence",
            &icons::PERSON,
            StatusTone::Violet,
            state.permission(Permission::ReadBackend),
        ),
        (
            WorkspaceRoute::Vigil,
            "Inspect observations",
            "Investigate changes on this device",
            &icons::WATCH,
            StatusTone::Warn,
            state.watch_supported(),
        ),
    ];
    let sources = rune::row().w_full().gap(10.0).flex_wrap().children(
        choices.into_iter().filter(|choice| choice.5).map(
            |(route, label, detail, icon, tone, _)| {
                let key = format!("studio-source-{}", route.key());
                let opener = key.clone();
                let open = move |state: &mut State, tx: &mut Tx| {
                    state.open_workspace_route(route, tx);
                    state.set_workspace_return(WorkspaceRoute::Studio, opener.clone());
                };
                let keyboard = open.clone();
                rune::col()
                    .key(key)
                    .role("button")
                    .label(label)
                    .description(detail)
                    .w(220.0)
                    .min_w(0.0)
                    .grow(1.0)
                    .gap(9.0)
                    .padding(16.0)
                    .radius(12.0)
                    .fill(tone.fg().alpha(0.055))
                    .hover(kit.c.hover)
                    .focusable(true)
                    .focus_ring(2.0, 2.0, kit.c.border_focus)
                    .child(
                        rune::row()
                            .center_y()
                            .gap(8.0)
                            .child(rune::icon(icon, 22.0).color(tone.fg()).a11y_hidden())
                            .child(rune::el().grow(1.0))
                            .child(
                                rune::icon(&icons::CHEVRON_RIGHT, 14.0)
                                    .color(kit.c.icon_muted)
                                    .a11y_hidden(),
                            ),
                    )
                    .child(views::heading(label, kit))
                    .child(
                        rune::text(detail)
                            .font(kit.ty.small)
                            .color(kit.c.text_muted)
                            .wrap(),
                    )
                    .on_press_tx(open)
                    .on_key(move |state: &mut State, event, tx| {
                        if event.key != rune::Key::Enter || event.mods != rune::Mods::default() {
                            return false;
                        }
                        if !tx.key_repeat() {
                            keyboard(state, tx);
                        }
                        true
                    })
            },
        ),
    );
    rune::col()
        .key("studio-sources")
        .gap(14.0)
        .w_full()
        .pb(12.0)
        .child(views::task_heading("Start with a source", kit))
        .child(sources)
}

pub(crate) fn view(state: &State, cx: &Cx<State>, kit: &Kit) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let studio = &state.studio_workspace;
    if let Some(observation) = state.studio_observation() {
        return observation_view(state, observation, preferences, kit);
    }
    let allowed = state.studio_cases_supported();
    let writable = allowed && state.permission(Permission::SubmitInteractive);
    let occupied = studio.request.is_some() || studio.uncertain.is_some();
    let case = studio.case.as_ref().filter(|_| allowed);
    let title = case.map_or(
        if studio.show_archived {
            "Archived investigations"
        } else {
            "Saved investigations"
        },
        |case| case.title.as_str(),
    );
    let mut content = rune::col()
        .key("analysis-studio-cases")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .children(
            (case.is_none() && studio.selected_case.is_none() && studio.draft.is_none())
                .then(|| investigation_sources(state, kit)),
        )
        .child(if case.is_some() {
            views::task_heading(title, kit)
        } else {
            views::heading(title, kit).role("heading").wrap_anywhere()
        })
        .children(case.map(|case| evidence_availability(case, kit)));
    if state.analysis.data.is_some() {
        content = content.child(
            ActionButton::new("Return to result")
                .key("studio-return-to-result")
                .on_press(|state: &mut State| state.studio_workspace.show_cases = false)
                .build(kit, preferences, None),
        );
    }
    if !allowed {
        return views::scroll(
            content.child(views::empty_workspace(
                &icons::SOURCES,
                "Case storage unavailable",
                "Saving investigations requires a registered workstation with case support.",
                kit,
            )),
            "studio-investigations-scroll",
        );
    }
    if let Some(error) = &studio.error {
        content = content.child(views::line(error, kit).role("alert").wrap_anywhere());
    }
    if let Some(request) = studio
        .uncertain
        .as_ref()
        .filter(|_| studio.request.is_none())
        .cloned()
    {
        content = content.child(
            rune::row()
                .gap(8.0)
                .flex_wrap()
                .child(
                    ActionButton::new("Retry saved request")
                        .on_press(move |state: &mut State| state.case_request(request.clone()))
                        .build(kit, preferences, None),
                )
                .child(
                    ActionButton::new("Check saved state")
                        .on_press(|state: &mut State| {
                            state.studio_workspace.uncertain = None;
                            if let Some(id) = state.studio_workspace.selected_case.clone() {
                                state.read_studio_case(id);
                            } else {
                                state.list_studio_cases(false);
                            }
                        })
                        .build(kit, preferences, None),
                ),
        );
    }
    if let Some(case) = case {
        content = content
            .child(
                ActionButton::new("Back to investigations")
                    .icon(&icons::CHEVRON_LEFT)
                    .disabled(occupied)
                    .on_press_tx(State::back_to_studio_cases)
                    .build(kit, preferences, None),
            )
            .child(case_detail(
                case,
                writable && !occupied,
                state,
                preferences,
                kit,
            ));
    } else if studio.selected_case.is_some() {
        content = content.child(
            views::quiet(
                if studio.request.is_some() {
                    "Opening investigation…"
                } else {
                    "Investigation unavailable."
                },
                kit,
            )
            .role("status"),
        );
        content = content.child(
            ActionButton::new("Back to investigations")
                .icon(&icons::CHEVRON_LEFT)
                .on_press_tx(State::back_to_studio_cases)
                .build(kit, preferences, None),
        );
    } else {
        content = content.child(
            rune::row()
                .gap(8.0)
                .flex_wrap()
                .children(writable.then(|| {
                    ActionButton::new("New investigation")
                        .key("studio-create-case")
                        .icon(&icons::PLUS)
                        .disabled(occupied)
                        .on_press(|state: &mut State| {
                            state.studio_workspace.draft = Some(Draft::Create);
                            state.studio_workspace.title.replace_text("");
                            state.studio_workspace.selected_source = None;
                            state.refresh_analysis_catalog();
                        })
                        .build(kit, preferences, None)
                }))
                .child(
                    ActionButton::new(if studio.show_archived {
                        "Show open"
                    } else {
                        "Show archived"
                    })
                    .on_press(|state: &mut State| {
                        state.studio_workspace.show_archived =
                            !state.studio_workspace.show_archived;
                    })
                    .build(kit, preferences, None),
                )
                .child(
                    ActionButton::new("Refresh")
                        .icon(&icons::REFRESH)
                        .disabled(occupied)
                        .on_press(|state: &mut State| state.list_studio_cases(false))
                        .build(kit, preferences, None),
                ),
        );
    }
    content = content.children(
        studio
            .draft
            .as_ref()
            .map(|draft| case_draft(state, draft, occupied, preferences, kit)),
    );
    if studio.selected_case.is_none() {
        let cases: Vec<_> = studio
            .cases
            .iter()
            .filter(|case| case.archived == studio.show_archived)
            .collect();
        if cases.is_empty() && studio.draft.is_none() {
            if studio.request.is_none() {
                content = content.child(rune::row().w_full().center().child(views::empty_banner(
                    &icons::SOURCES,
                    theme::StatusTone::Violet,
                )));
            }
            content = content.child(
                views::quiet(
                    if studio.request.is_some() {
                        "Reading investigations…"
                    } else if studio.show_archived {
                        "No archived investigations."
                    } else if writable {
                        "Create an investigation to keep evidence and findings together."
                    } else {
                        "No saved investigations to display."
                    },
                    kit,
                )
                .role("status"),
            );
        }
        for case in cases {
            let id = case.id.clone();
            content = content.child(
                rune::row().w_full().gap(8.0).flex_wrap().center_y().child(
                    ActionButton::new(&case.title)
                        .key(format!("studio-case-{id}"))
                        .icon(&icons::DATA)
                        .disabled(occupied)
                        .on_press_tx(move |state: &mut State, tx| {
                            state.open_studio_case(id.clone(), tx)
                        })
                        .build(kit, preferences, None)
                        .help(format!("Last updated {}", case.updated_at)),
                ),
            );
        }
        if studio.cursor.is_some() {
            content = content.child(
                ActionButton::new("Load more")
                    .disabled(occupied)
                    .on_press(|state: &mut State| state.list_studio_cases(true))
                    .build(kit, preferences, None),
            );
        }
    }
    views::scroll(content, "studio-investigations-scroll")
}

fn evidence_availability(case: &Case, kit: &Kit) -> El {
    if case.members.is_empty() {
        let label = if case.archived {
            "Archived · No sources added"
        } else {
            "No sources added"
        };
        return views::quiet(label, kit).role("status");
    }
    let mut available = 0;
    let mut expired = 0;
    let mut unavailable = 0;
    for member in &case.members {
        match member.availability {
            Availability::Available if member.source.is_some() => available += 1,
            Availability::Expired => expired += 1,
            _ => unavailable += 1,
        }
    }
    let segments = [
        Segment {
            key: "available",
            label: "Available",
            count: available,
            color: theme::hex(visual_primitives::CYAN),
            activate: None,
        },
        Segment {
            key: "expired",
            label: "Expired",
            count: expired,
            color: theme::hex(visual_primitives::SLATE),
            activate: None,
        },
        Segment {
            key: "unavailable",
            label: "Unavailable",
            count: unavailable,
            color: theme::hex(visual_primitives::GOLD),
            activate: None,
        },
    ];
    let legend = rune::row()
        .gap(12.0)
        .flex_wrap()
        .children(
            segments
                .iter()
                .filter(|segment| segment.count > 0)
                .map(|segment| {
                    rune::row()
                        .center_y()
                        .gap(5.0)
                        .child(
                            rune::el()
                                .size(6.0, 6.0)
                                .radius(3.0)
                                .fill(segment.color)
                                .a11y_hidden(),
                        )
                        .child(views::quiet(
                            format!("{} {}", segment.count, segment.label),
                            kit,
                        ))
                }),
        )
        .children(case.archived.then(|| views::quiet("Archived", kit)));
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(
            visual_primitives::proportional_bar(
                "studio-evidence-availability",
                "Sources in this investigation",
                &segments,
                kit,
            )
            .max_w(320.0),
        )
        .child(legend)
}

fn case_detail(
    case: &Case,
    writable: bool,
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut body = rune::col().w_full().min_w(0.0).gap(8.0);
    if writable && case.archived {
        body = body.child(
            ActionButton::new("Restore investigation")
                .key("studio-restore-case")
                .on_press(|state: &mut State| state.submit_case_change(CaseChange::Restore))
                .build(kit, preferences, None),
        );
    }
    let writable = writable && !case.archived;
    if writable {
        body = body.child(
            rune::row()
                .gap(8.0)
                .flex_wrap()
                .child(
                    ActionButton::new("Add source")
                        .icon(&icons::PLUS)
                        .on_press(|state: &mut State| {
                            state.studio_workspace.selected_source = None;
                            state.studio_workspace.draft = Some(Draft::Add);
                            state.refresh_analysis_catalog();
                        })
                        .build(kit, preferences, None),
                )
                .child(
                    ActionButton::new("Rename")
                        .on_press(|state: &mut State| {
                            if let Some(case) = &state.studio_workspace.case {
                                state.studio_workspace.title.replace_text(&case.title);
                            }
                            state.studio_workspace.draft = Some(Draft::Rename);
                        })
                        .build(kit, preferences, None),
                )
                .child(
                    ActionButton::new("Archive")
                        .on_press(|state: &mut State| state.submit_case_change(CaseChange::Archive))
                        .build(kit, preferences, None),
                ),
        );
    }
    let has_timeline = case.members.iter().any(|member| {
        matches!(
            member.source,
            Some(Source::Run { .. } | Source::Finding(_) | Source::Observation { .. })
        ) || member.availability == Availability::Expired
    });
    if has_timeline {
        let selected = state.studio_workspace.show_case_timeline;
        let mut choices = rune::row()
            .role("radiogroup")
            .label("Investigation view")
            .gap(6.0)
            .flex_wrap();
        for (label, timeline) in [("Sources", false), ("Timeline", true)] {
            choices = choices.child(
                ActionButton::new(label)
                    .key(format!("studio-case-view-{timeline}"))
                    .on_press(move |state: &mut State| {
                        state.studio_workspace.show_case_timeline = timeline
                    })
                    .build(kit, preferences, None)
                    .role("radio")
                    .focus_selected(selected == timeline),
            );
        }
        body = body.child(choices);
        if selected {
            return body.child(case_timeline(case, state, preferences, kit));
        }
    }
    for (position, member) in case.members.iter().enumerate() {
        let mut row = rune::row().w_full().gap(8.0).center_y().flex_wrap();
        if let Some(source) = &member.source {
            let label = member
                .label
                .clone()
                .unwrap_or_else(|| source_kind(source).to_owned());
            let source = source.clone();
            let focus = format!("studio-member-{}", member.id);
            row = row.child(
                ActionButton::new(&label)
                    .key(&focus)
                    .icon(&icons::SOURCES)
                    .on_press_tx(move |state: &mut State, tx| {
                        state.open_studio_member(source.clone(), &focus, tx);
                    })
                    .build(kit, preferences, None),
            );
            if let Some(Source::Finding(finding)) = member.source.as_ref() {
                if let Some(review) = state
                    .studio_reviews()
                    .find(|review| &review.finding == finding)
                {
                    row = row.child(views::quiet(
                        if review.reviewed {
                            "Reviewed"
                        } else {
                            "Not reviewed"
                        },
                        kit,
                    ));
                }
            }
        } else {
            let message = if member.availability == Availability::Expired {
                "Expired evidence"
            } else {
                "Unavailable evidence"
            };
            row = row.child(views::quiet(message, kit));
        }
        if writable {
            let member_id = member.id.clone();
            row = row.child(
                ActionButton::new("Remove")
                    .on_press(move |state: &mut State| {
                        state.submit_case_change(CaseChange::Remove {
                            member_id: member_id.clone(),
                        })
                    })
                    .build(kit, preferences, None),
            );
            for (label, target) in [
                ("Move earlier", position.checked_sub(1)),
                (
                    "Move later",
                    (position + 1 < case.members.len()).then_some(position + 1),
                ),
            ] {
                if let Some(position) = target {
                    let member_id = member.id.clone();
                    row = row.child(
                        ActionButton::new(label)
                            .on_press(move |state: &mut State| {
                                state.submit_case_change(CaseChange::Move {
                                    member_id: member_id.clone(),
                                    position: position as u16,
                                })
                            })
                            .build(kit, preferences, None),
                    );
                }
            }
        }
        body = body.child(row.py(3.0));
    }
    body
}

fn case_timeline(case: &Case, state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut observations = Vec::new();
    let mut runs = Vec::new();
    let mut expired = 0;
    let mut unavailable = 0;
    for member in &case.members {
        match member.source.as_ref() {
            Some(Source::Observation { observation_id }) => {
                observations.push((*observation_id, member))
            }
            Some(Source::Run { .. } | Source::Finding(_)) => runs.push(member),
            None if member.availability == Availability::Expired => expired += 1,
            None => unavailable += 1,
            _ => (),
        }
    }
    observations.sort_by_key(|(id, _)| *id);
    runs.sort_by_key(|member| (member.recorded_at_ms.is_none(), member.recorded_at_ms));
    let mut body = rune::col()
        .key("studio-case-timeline")
        .min_w(0.0)
        .w_full()
        .gap(10.0);
    if !runs.is_empty() {
        let title = format!("Studio runs · {} available", runs.len());
        let ticks = runs.into_iter().filter_map(|member| {
            let source = member.source.clone()?;
            let time = member.recorded_at_ms.and_then(observation_timestamp);
            Some(timeline_tick(
                &member.id,
                source,
                member.label.as_deref().unwrap_or("Analysis result"),
                Some(time.map_or_else(
                    || "Submission time unavailable".to_owned(),
                    |time| format!("Submitted {time}"),
                )),
                preferences,
                kit,
            ))
        });
        body = body.child(timeline_lane(
            "studio-case-timeline-runs",
            title,
            "By submission",
            ticks,
            kit,
        ));
    }
    if !observations.is_empty() || expired > 0 {
        let title = format!(
            "Retained Vigil observations · {} available",
            observations.len()
        );
        let ticks = observations.into_iter().map(|(id, member)| {
            let timestamp = member
                .recorded_at_ms
                .or_else(|| {
                    state
                        .retained_watch_observation(id)
                        .map(|observation| observation.at_ms)
                })
                .and_then(observation_timestamp);
            timeline_tick(
                &member.id,
                Source::Observation { observation_id: id },
                member.label.as_deref().unwrap_or("Vigil observation"),
                Some(format!(
                    "Observation {id} · {}",
                    timestamp.as_deref().unwrap_or("Time unavailable")
                )),
                preferences,
                kit,
            )
        });
        let mut track = timeline_lane(
            "studio-case-timeline-vigil",
            title,
            "By arrival · Clock alignment unknown",
            ticks,
            kit,
        );
        if expired > 0 {
            track = track.child(
                views::quiet(
                    format!("Expired observations · {expired} · Position unavailable"),
                    kit,
                )
                .wrap_anywhere(),
            );
        }
        body = body.child(track);
    }
    body = body.children((unavailable > 0).then(|| {
        views::quiet(
            format!("Unavailable evidence · {unavailable} · Source and time unavailable"),
            kit,
        )
        .wrap_anywhere()
    }));
    let visible = case
        .members
        .iter()
        .filter(|member| member.source.is_some())
        .count();
    if visible > 0 {
        let expanded = state.studio_workspace.show_unlinked;
        body = body.child(
            ActionButton::new(format!("Unlinked ({visible})"))
                .key("studio-case-unlinked")
                .icon(&icons::CHEVRON_DOWN)
                .on_press(|state: &mut State| {
                    state.studio_workspace.show_unlinked = !state.studio_workspace.show_unlinked
                })
                .build(kit, preferences, None)
                .expanded(expanded),
        );
        if expanded {
            body = body
                .child(
                    views::quiet(
                        "No cross-source relationships are established in this case view.",
                        kit,
                    )
                    .wrap_anywhere(),
                )
                .children(case.members.iter().filter_map(|member| {
                    let source = member.source.clone()?;
                    let id = format!("unlinked-{}", member.id);
                    Some(timeline_tick(
                        &id,
                        source,
                        member.label.as_deref().unwrap_or("Source"),
                        None,
                        preferences,
                        kit,
                    ))
                }));
        }
    }
    body
}

fn timeline_lane(
    key: &str,
    title: String,
    chronology: &str,
    ticks: impl IntoIterator<Item = El>,
    kit: &Kit,
) -> El {
    rune::col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(
            rune::row()
                .center_y()
                .gap(8.0)
                .flex_wrap()
                .child(views::heading(title, kit).role("heading").wrap_anywhere())
                .child(views::quiet(chronology, kit).wrap_anywhere()),
        )
        .child(
            rune::row()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .flex_wrap()
                .children(ticks),
        )
}

fn timeline_tick(
    member_id: &str,
    source: Source,
    label: &str,
    time: Option<String>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let key = format!("studio-timeline-{member_id}");
    rune::col()
        .gap(4.0)
        .min_w(0.0)
        .max_w(270.0)
        .child(
            ActionButton::new(label)
                .key(&key)
                .icon(&icons::OBSERVE)
                .truncate_label()
                .on_press_tx(move |state: &mut State, tx| {
                    state.open_studio_member(source.clone(), &key, tx)
                })
                .build(kit, preferences, None)
                .help(label),
        )
        .children(time.map(|time| views::quiet(time, kit).wrap_anywhere()))
}

fn observation_timestamp(at_ms: u64) -> Option<String> {
    let timestamp = chrono::DateTime::from_timestamp_millis(i64::try_from(at_ms).ok()?)?;
    Some(timestamp.to_rfc3339())
}

fn case_draft(
    state: &State,
    draft: &Draft,
    occupied: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let studio = &state.studio_workspace;
    let need_title = matches!(draft, Draft::Create | Draft::Rename);
    let need_source = matches!(draft, Draft::Create | Draft::Add);
    let mut form = rune::col().min_w(0.0).w_full().gap(8.0);
    if need_title {
        form = form.child(
            TextInput::new(&studio.title)
                .label("Investigation title")
                .placeholder("Investigation title")
                .width(None)
                .on_edit(|state: &mut State| &mut state.studio_workspace.title)
                .build(kit)
                .key("studio-investigation-title"),
        );
    }
    if need_source {
        let choices = source_choices(state);
        form = form.child(views::quiet("Choose a source", kit));
        if choices.is_empty() {
            form = form.child(views::quiet("No authorized sources are loaded.", kit));
        }
        for (index, (source, label)) in choices.into_iter().enumerate() {
            let selected = studio.selected_source.as_ref() == Some(&source);
            form = form.child(
                ActionButton::new(&label)
                    .key(format!("studio-source-choice-{index}"))
                    .disabled(occupied)
                    .on_press(move |state: &mut State| {
                        state.studio_workspace.selected_source = Some(source.clone());
                    })
                    .build(kit, preferences, None)
                    .checked(selected),
            );
        }
        if matches!(draft, Draft::Create) && state.analysis_can_import() {
            form = form.child(
                ActionButton::new("Import a CSV")
                    .disabled(occupied)
                    .on_press_tx(State::open_studio_case_import)
                    .build(kit, preferences, None),
            );
        }
    }
    let submit = match draft {
        Draft::Create => "Create investigation",
        Draft::Rename => "Save title",
        Draft::Add => "Add selected source",
    };
    form = form.child(
        rune::row()
            .gap(8.0)
            .flex_wrap()
            .child(
                ActionButton::new(submit)
                    .key("studio-submit-case")
                    .disabled(
                        occupied
                            || (need_title && studio.title.text.trim().is_empty())
                            || (need_source && studio.selected_source.is_none()),
                    )
                    .on_press(State::submit_studio_draft)
                    .build(kit, preferences, None),
            )
            .child(
                ActionButton::new("Cancel")
                    .disabled(occupied)
                    .on_press(|state: &mut State| state.studio_workspace.draft = None)
                    .build(kit, preferences, None),
            ),
    );
    form
}

fn source_choices(state: &State) -> Vec<(Source, String)> {
    let mut choices = Vec::new();
    if let Some((run, finding)) = state.active_studio_finding() {
        if let Some(reference) = finding_reference(run, finding) {
            choices.push((Source::Finding(reference), finding.title.clone()));
        }
    }
    if let Some(run) = &state.analysis.run {
        choices.push((
            Source::Run {
                dataset: run.scope.dataset.clone(),
                revision: run.scope.revision.clone(),
                job_id: run.job_id.clone(),
            },
            format!("{} · {}", run.lens.label(), run.job_id),
        ));
    }
    if let Load::Ready(datasets) = &state.analysis.datasets {
        choices.extend(datasets.iter().take(24).map(|dataset| {
            (
                Source::Dataset {
                    dataset: dataset.key.clone(),
                    revision: dataset.revision.clone(),
                },
                format!("{} · {}", dataset.title, dataset.revision),
            )
        }));
    }
    if let Load::Ready(dataset) = &state.analysis.profile {
        let source = Source::Dataset {
            dataset: dataset.key.clone(),
            revision: dataset.revision.clone(),
        };
        if state.studio_workspace.selected_source.as_ref() == Some(&source)
            && !choices.iter().any(|(candidate, _)| candidate == &source)
        {
            choices.insert(
                0,
                (source, format!("{} · {}", dataset.title, dataset.revision)),
            );
        }
    }
    if state.permission(Permission::ReadBackend) {
        if let Load::Ready(actors) = &state.brain.results {
            choices.extend(actors.rows.iter().take(12).map(|actor| {
                (
                    Source::Actor {
                        actor_id: actor.actor_id.clone(),
                    },
                    format!("{} · {}", actor.label, actor.actor_id),
                )
            }));
        }
    }
    if let Some(snapshot) = state.watch_snapshot() {
        choices.extend(
            snapshot
                .observations
                .iter()
                .rev()
                .take(12)
                .map(|observation| {
                    (
                        Source::Observation {
                            observation_id: observation.id,
                        },
                        format!("Vigil observation {}", observation.id),
                    )
                }),
        );
    }
    // A dossier or a retained observation may be outside the current page.
    if let Some(source) = &state.studio_workspace.selected_source {
        let label = match source {
            Source::Observation { observation_id } if state.watch_supported() => {
                Some(format!("Vigil observation {observation_id}"))
            }
            Source::Actor { actor_id } if state.permission(Permission::ReadBackend) => {
                Some(format!("Actor · {actor_id}"))
            }
            _ => None,
        };
        if let Some(label) = label {
            choices.retain(|(candidate, _)| candidate != source);
            choices.insert(0, (source.clone(), label));
        }
    }
    choices
}

fn source_kind(source: &Source) -> &'static str {
    match source {
        Source::Dataset { .. } => "Dataset revision",
        Source::Run { .. } => "Analysis run",
        Source::Finding(_) => "Finding",
        Source::Observation { .. } => "Vigil observation",
        Source::Actor { .. } => "Actor dossier",
        _ => "Source",
    }
}

impl State {
    fn studio_observation(&self) -> Option<&Observation> {
        let (context, observation) = self.studio_workspace.observation.as_ref()?;
        let active = self.registration.context.as_ref()?;
        (self.watch_supported() && context.same_request_context(active)).then_some(observation)
    }

    pub(crate) fn open_studio_observation(&mut self, id: u64, opener: &str, tx: &mut Tx) -> bool {
        let Some(observation) = self.retained_watch_observation(id).cloned() else {
            return false;
        };
        let Some(context) = self.registration.context.clone() else {
            return false;
        };
        let origin = self.workspace_route();
        self.open_workspace_route(WorkspaceRoute::Studio, tx);
        self.studio_workspace.show_cases = true;
        self.studio_workspace.observation = Some((context, observation));
        self.set_workspace_return(origin, opener.to_owned());
        tx.focus("studio-observation-jump-back", tx.focus_visible());
        true
    }

    fn open_studio_member(&mut self, source: Source, focus: &str, tx: &mut Tx) {
        if !self.studio_cases_supported()
            || self.studio_workspace.case.as_ref().is_none_or(|case| {
                !case
                    .members
                    .iter()
                    .any(|member| member.source.as_ref() == Some(&source))
            })
        {
            return;
        }
        match source {
            Source::Dataset { dataset, revision } => {
                self.open_pinned_studio_dataset(dataset, revision, tx);
            }
            Source::Run {
                dataset,
                revision,
                job_id,
            } => {
                self.open_pinned_studio_result(dataset, revision, job_id, None, focus, tx);
            }
            Source::Finding(finding) => {
                self.open_pinned_studio_result(
                    finding.dataset,
                    finding.revision,
                    finding.job_id,
                    Some(finding.finding_id),
                    focus,
                    tx,
                );
            }
            Source::Observation { observation_id } => {
                if self.open_retained_watch_observation(observation_id, focus, tx) {
                    self.set_workspace_return(WorkspaceRoute::Studio, focus.to_owned());
                } else {
                    self.studio_workspace.error =
                        Some("This Vigil observation is unavailable.".into());
                }
            }
            Source::Actor { actor_id } => {
                if self.permission(Permission::ReadBackend) {
                    self.open_workspace_route(WorkspaceRoute::Actors, tx);
                    self.open_actor_record(actor_id, None);
                    self.set_workspace_return(WorkspaceRoute::Studio, focus.to_owned());
                } else {
                    self.studio_workspace.error = Some("This actor dossier is unavailable.".into());
                }
            }
            _ => (),
        }
    }
}

fn observation_view(
    state: &State,
    observation: &Observation,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let observed_at =
        observation_timestamp(observation.at_ms).unwrap_or_else(|| "Time unavailable".to_owned());
    let id = observation.id;
    let body = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(
            ActionButton::new("Back to Vigil")
                .key("studio-observation-jump-back")
                .icon(&icons::CHEVRON_LEFT)
                .on_press_tx(|state: &mut State, tx| {
                    state.studio_workspace.observation = None;
                    state.return_to_workspace_route(tx);
                })
                .build(kit, preferences, None),
        )
        .child(
            views::heading(&observation.subject, kit)
                .role("heading")
                .wrap_anywhere(),
        )
        .child(
            views::quiet(format!("Vigil · Observation {id} · {observed_at}"), kit).wrap_anywhere(),
        )
        .children(observation.warning.as_ref().map(|warning| {
            views::quiet(
                format!(
                    "{} · {warning}",
                    if observation.reviewed {
                        "Reviewed"
                    } else {
                        "Needs review"
                    }
                ),
                kit,
            )
            .wrap_anywhere()
        }))
        .child(views::line(&observation.detail, kit).wrap_anywhere())
        .child(
            ActionButton::new("Open in Vigil")
                .key("studio-observation-timeline-tick")
                .icon(&icons::OBSERVE)
                .on_press_tx(move |state: &mut State, tx| {
                    state.open_retained_watch_observation(
                        id,
                        "studio-observation-timeline-tick",
                        tx,
                    );
                })
                .build(kit, preferences, None),
        )
        .children(state.can_start_investigation().then(|| {
            ActionButton::new("Start investigation")
                .key("studio-observation-start")
                .on_press_tx(move |state: &mut State, tx| {
                    state.start_investigation(Source::Observation { observation_id: id }, tx);
                })
                .build(kit, preferences, None)
        }))
        .child(
            ActionButton::new("Investigations")
                .key("studio-observation-cases")
                .on_press_tx(State::show_studio_cases)
                .build(kit, preferences, None),
        );
    views::scroll(body, "studio-investigations-scroll")
}

#[cfg(test)]
impl State {
    pub(crate) fn fixture_review_queue(&mut self, reviews: Vec<ReviewSummary>) {
        self.connection
            .capabilities
            .as_mut()
            .unwrap()
            .features
            .extend([CAPABILITY.to_owned(), REVIEW_LIST_CAPABILITY.to_owned()]);
        self.studio_workspace.review_queue = reviews;
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::studio::Member;
    use rune::Runtime;

    use super::*;

    #[test]
    fn studio_source_opens_actor_search_and_returns_to_its_opener() {
        let mut state = crate::tests::registered_fixture();
        state.open_workspace_route(WorkspaceRoute::Studio, &mut Tx::default());
        let mut app = Runtime::new(
            state,
            crate::app::view,
            (1180.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        app.set_system_reduced_motion(true);
        app.frame(0.0);
        app.frame(0.1);
        for (key, route, at) in [
            ("studio-source-actors", WorkspaceRoute::Actors, 0.2),
            ("workspace-route-return", WorkspaceRoute::Studio, 0.4),
        ] {
            let (x, y) = app.find(key).expect(key);
            app.pointer_down(x, y);
            app.pointer_up(x, y);
            app.frame(at);
            app.frame(at + 0.05);
            assert_eq!(app.state.workspace_route(), route);
        }
        assert!(app.find("studio-source-actors").is_some());
    }

    #[test]
    fn actor_investigation_pins_the_dossier_outside_the_search_page() {
        let mut state = crate::tests::registered_fixture();
        state.page = crate::app::Page::Brain;
        state.workspace_destination = Some(WorkspaceRoute::Actors);
        let capabilities = state.connection.capabilities.as_mut().unwrap();
        capabilities.features.push(CAPABILITY.into());
        capabilities.permissions.push(Permission::SubmitInteractive);
        let source = Source::Actor {
            actor_id: "actor-42".into(),
        };
        state.start_investigation(source.clone(), &mut Tx::default());
        assert_eq!(state.workspace_route(), WorkspaceRoute::Studio);
        assert!(matches!(state.studio_workspace.draft, Some(Draft::Create)));
        assert_eq!(source_choices(&state)[0].0, source);
        assert_eq!(state.studio_workspace.selected_source, Some(source));
        assert!(!state.can_start_investigation());
    }

    #[test]
    fn investigation_timeline_retains_independent_source_order_and_expiry() {
        let mut state = crate::tests::registered_fixture();
        state.page = crate::app::Page::Brain;
        state.workspace_destination = Some(WorkspaceRoute::Studio);
        state
            .connection
            .capabilities
            .as_mut()
            .unwrap()
            .features
            .push(CAPABILITY.into());
        let mut case = Case::new(
            "case-1".into(),
            "Delivery investigation".into(),
            "2026-12-14T09:00:00Z".into(),
        );
        case.members = vec![
            Member::new(
                "vigil-newer".into(),
                Source::Observation { observation_id: 8 },
                Availability::Available,
                Some("Second observation".into()),
            )
            .with_recorded_at_ms(Some(100)),
            Member::new(
                "analysis".into(),
                Source::Run {
                    dataset: DatasetKey::Actors,
                    revision: "fixture-revision".into(),
                    job_id: "fixture-job".into(),
                },
                Availability::Available,
                Some("Studio submission".into()),
            )
            .with_recorded_at_ms(Some(250)),
            Member::new(
                "vigil-older".into(),
                Source::Observation { observation_id: 3 },
                Availability::Available,
                Some("First observation".into()),
            )
            .with_recorded_at_ms(Some(1_000)),
            Member::new(
                "vigil-expired".into(),
                Source::Observation { observation_id: 1 },
                Availability::Expired,
                Some("Private expired label".into()),
            )
            .with_recorded_at_ms(Some(200)),
            Member::new(
                "revoked".into(),
                Source::Actor {
                    actor_id: "revoked-actor".into(),
                },
                Availability::Unavailable,
                Some("Private unavailable label".into()),
            ),
        ];
        state.studio_workspace.selected_case = Some(case.id.clone());
        state.studio_workspace.case = Some(case);
        state.studio_workspace.show_case_timeline = true;
        state.studio_workspace.show_cases = true;
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(0.5);
        assert!(runtime.find("studio-case-timeline-runs").is_some());
        assert!(runtime.find("studio-case-timeline-vigil").is_some());
        let elements = runtime.elements();
        let index = |key: &str| {
            elements
                .iter()
                .position(|element| element.key.as_deref() == Some(key))
                .unwrap()
        };
        assert!(index("studio-timeline-vigil-older") < index("studio-timeline-vigil-newer"));
        assert!(index("studio-evidence-availability") < index("studio-case-timeline-runs"));
        let tree = runtime.accessibility_json().to_string();
        for label in ["3 Available", "1 Expired", "1 Unavailable"] {
            assert!(tree.contains(label), "missing source count {label}");
        }
        assert!(tree.contains("Expired observations"));
        assert!(tree.contains("Unlinked (3)"));
        assert!(!tree.contains("Private expired label"));
        assert!(!tree.contains("Private unavailable label"));
    }
}
