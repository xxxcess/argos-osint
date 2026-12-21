//! Studio source navigation, exact evidence, and registered finding review.

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::studio::FindingRef;
use fleetworks_contracts::studio::Review;
use fleetworks_contracts::studio::ReviewPage;
use fleetworks_contracts::studio::ReviewSummary;
use fleetworks_contracts::studio::StudioRequest;
use fleetworks_contracts::studio::StudioResponse;
use fleetworks_contracts::studio::CAPABILITY as LEGACY_REVIEW_CAPABILITY;
use fleetworks_contracts::studio::MAX_PAGE_SIZE;
use fleetworks_contracts::studio::REVIEW_LIST_CAPABILITY;
use fleetworks_contracts::studio::REVIEW_PROGRESS_CAPABILITY;
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::ClientError;
use rune::Cx;
use rune::El;
use rune::Tx;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::connection::RequestTask;
use crate::icons;
use crate::theme::StatusTone;
use crate::ui_components::ActionButton;
use crate::views;
use crate::workspace_navigation::WorkspaceRoute;

const SOURCE_LAUNCH_KEY: &str = "studio-sources";

#[derive(Default)]
pub(crate) struct Workspace {
    observation: Option<(RegisteredContext, Observation)>,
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

impl State {
    fn studio_review_supported(&self) -> bool {
        self.permission(Permission::ReadWorkstationActivity)
            && self.registration.context.is_some()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities.features.iter().any(|feature| {
                        matches!(
                            feature.as_str(),
                            LEGACY_REVIEW_CAPABILITY
                                | REVIEW_LIST_CAPABILITY
                                | REVIEW_PROGRESS_CAPABILITY
                        )
                    })
                })
    }

    fn studio_review_request(
        &self,
        request: StudioRequest,
        apply: impl FnOnce(&mut State, Result<StudioResponse, ClientError>) + Send + 'static,
    ) -> Option<RequestTask> {
        if !self.studio_review_supported()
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
        self.studio_workspace.observation = None;
        self.refresh_analysis_catalog();
        self.refresh_active_studio_review();
        self.refresh_studio_review_queue();
    }

    pub(crate) fn studio_finding_targets(&self) -> Vec<(FindingRef, &str)> {
        if !self.analysis_supported() || !self.permission(Permission::ReadWorkstationActivity) {
            return Vec::new();
        }
        let live = self
            .analysis
            .exploration
            .as_ref()
            .and_then(|exploration| exploration.displayed_snapshot())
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
            self.studio_workspace.observation = None;
            let from = self.workspace_route();
            if from != WorkspaceRoute::Studio {
                self.open_workspace_route(WorkspaceRoute::Studio, tx);
                self.set_workspace_return(from, format!("nav-{}", from.key()));
            }
            self.open_pinned_studio_result(
                finding.dataset.clone(),
                finding.revision.clone(),
                finding.job_id.clone(),
                Some(finding.finding_id.clone()),
                SOURCE_LAUNCH_KEY,
                tx,
            );
        }
    }

    fn studio_review_list_supported(&self) -> bool {
        self.studio_review_supported()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities.features.iter().any(|feature| {
                        matches!(
                            feature.as_str(),
                            REVIEW_LIST_CAPABILITY | REVIEW_PROGRESS_CAPABILITY
                        )
                    })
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
        self.studio_workspace.review_queue_request = self.studio_review_request(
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
        let permitted = self.studio_review_supported();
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
            || !self.studio_review_supported()
            || self.studio_workspace.review_retry.is_some()
        {
            return;
        }
        self.studio_workspace.review_read = Some(finding.clone());
        self.studio_workspace.review_error = None;
        self.studio_workspace.review_generation =
            self.studio_workspace.review_generation.wrapping_add(1);
        let generation = self.studio_workspace.review_generation;
        self.studio_workspace.review_request = self.studio_review_request(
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
            self.studio_review_request(request, move |state, result| {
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
    if !state.studio_review_supported() {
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

fn source_launch(state: &State, kit: &Kit) -> El {
    let choices = [
        (
            None,
            "studio-source-datasets",
            "Browse datasets",
            "Search imported datasets and open a revision",
            &icons::DATA,
            StatusTone::Cyan,
            state.analysis_supported(),
        ),
        (
            Some(WorkspaceRoute::Actors),
            "studio-source-actors",
            "Find an actor",
            "Trace relationships and evidence",
            &icons::PERSON,
            StatusTone::Violet,
            state.permission(Permission::ReadBackend),
        ),
        (
            Some(WorkspaceRoute::Vigil),
            "studio-source-vigil",
            "Inspect observations",
            "Investigate changes on this device",
            &icons::WATCH,
            StatusTone::Warn,
            state.watch_supported(),
        ),
    ];
    let sources = rune::row().w_full().gap(10.0).flex_wrap().children(
        choices.into_iter().filter(|choice| choice.6).map(
            |(route, key, label, detail, icon, tone, _)| {
                let open = move |state: &mut State, tx: &mut Tx| {
                    if let Some(route) = route {
                        state.open_workspace_route(route, tx);
                        state.set_workspace_return(WorkspaceRoute::Studio, key.to_owned());
                    } else {
                        let filter = crate::data_catalog::FILTER;
                        tx.scroll_into_view(filter);
                        tx.focus(filter, tx.focus_visible());
                    }
                };
                let keyboard = open;
                rune::col()
                    .key(key)
                    .role("button")
                    .label(label)
                    .description(detail)
                    .w(160.0)
                    .min_w(0.0)
                    .grow(1.0)
                    .gap(9.0)
                    .padding(12.0)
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
                                rune::icon(
                                    if route.is_some() {
                                        &icons::CHEVRON_RIGHT
                                    } else {
                                        &icons::CHEVRON_DOWN
                                    },
                                    14.0,
                                )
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
        .key(SOURCE_LAUNCH_KEY)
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
    if let Some(observation) = state.studio_observation() {
        return observation_view(observation, preferences, kit);
    }
    crate::data_catalog::studio_catalog(state, preferences, kit, source_launch(state, kit))
}

fn observation_timestamp(at_ms: u64) -> Option<String> {
    let timestamp = i64::try_from(at_ms).ok()?;
    Some(crate::guided::local_time(timestamp))
}

impl State {
    fn studio_observation(&self) -> Option<&Observation> {
        let (context, observation) = self.studio_workspace.observation.as_ref()?;
        let active = self.registration.context.as_ref()?;
        (self.watch_supported() && context.same_request_context(active)).then_some(observation)
    }

    pub(crate) fn studio_observation_open(&self) -> bool {
        self.studio_observation().is_some()
    }

    fn close_studio_observation(&mut self, tx: &mut Tx) {
        self.studio_workspace.observation = None;
        let can_return = self.workspace_return.as_ref().is_some_and(|point| {
            point.route != WorkspaceRoute::Studio && point.authority == self.origin_revision()
        });
        if can_return {
            self.return_to_workspace_route(tx);
        } else {
            self.open_workspace_route(WorkspaceRoute::Vigil, tx);
        }
    }

    pub(crate) fn open_studio_observation(&mut self, id: u64, opener: &str, tx: &mut Tx) -> bool {
        let Some(observation) = self.retained_watch_observation(id).cloned() else {
            return false;
        };
        let Some(context) = self.registration.context.clone() else {
            return false;
        };
        if self.handoff_app(WorkspaceRoute::Vigil, Some(id.to_string())) {
            return true;
        }
        let origin = self.workspace_route();
        self.open_workspace_route(WorkspaceRoute::Studio, tx);
        self.studio_workspace.observation = Some((context, observation));
        self.set_workspace_return(origin, opener.to_owned());
        tx.focus("studio-observation-jump-back", tx.focus_visible());
        true
    }
}

fn observation_view(observation: &Observation, preferences: ViewPreferences, kit: &Kit) -> El {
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
                .on_press_tx(State::close_studio_observation)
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
                .key("studio-observation-open-vigil")
                .icon(&icons::OBSERVE)
                .on_press_tx(move |state: &mut State, tx| {
                    state.open_retained_watch_observation(id, SOURCE_LAUNCH_KEY, tx);
                })
                .build(kit, preferences, None),
        );
    views::scroll(body, "studio-observation-scroll")
}

#[cfg(test)]
impl State {
    pub(crate) fn fixture_review_queue(&mut self, reviews: Vec<ReviewSummary>) {
        self.connection
            .capabilities
            .as_mut()
            .unwrap()
            .features
            .push(REVIEW_LIST_CAPABILITY.to_owned());
        self.studio_workspace.review_queue = reviews;
    }
}

#[cfg(test)]
mod tests {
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
    fn browse_datasets_focuses_the_catalog_search_inside_studio() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            assert!(state.seed_analysis_fixture("data-collections"));
            state.open_workspace_route(WorkspaceRoute::Studio, &mut Tx::default());
            let mut app = Runtime::new(state, crate::app::view, size, rune::Env::new(true, 1.0));
            app.set_system_reduced_motion(true);
            app.frame(0.0);
            app.frame(0.1);
            assert!(app.find("studio-create-case").is_none());
            assert!(app.find("analysis-ingested-datasets").is_some());
            assert!(app.find("data-collections").is_some());
            let key = "studio-source-datasets";
            app.update(|_, tx| {
                tx.scroll_into_view(key);
                tx.focus(key, true);
            });
            app.frame(0.2);
            app.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            app.frame(0.3);
            assert_eq!(app.state.workspace_route(), WorkspaceRoute::Studio);
            assert!(app.elements().iter().any(|element| {
                (element.key.as_deref() == Some(crate::data_catalog::FILTER_INPUT)
                    || element.path.ends_with(crate::data_catalog::FILTER_INPUT))
                    && element.focused
                    && element.visible[3] > 0.0
            }));
        }
    }

    #[test]
    fn studio_observation_can_return_to_vigil_without_an_opener() {
        let mut state = crate::tests::registered_fixture();
        state.seed_watch_fixture("app");
        let mut tx = Tx::default();
        state.open_workspace_route(WorkspaceRoute::Vigil, &mut tx);
        assert!(state.open_studio_observation(21, "watch-investigate-in-studio", &mut tx));
        assert!(state.studio_observation_open());
        state.open_workspace_route(WorkspaceRoute::Studio, &mut tx);
        assert!(!state.studio_observation_open());

        state.open_workspace_route(WorkspaceRoute::Vigil, &mut tx);
        assert!(state.open_studio_observation(21, "watch-investigate-in-studio", &mut tx));
        state.workspace_return = None;
        let mut app = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        app.set_system_reduced_motion(true);
        app.frame(0.0);
        app.frame(0.1);
        assert!(app.find("studio-observation-open-vigil").is_some());
        let (x, y) = app.find("studio-observation-jump-back").unwrap();
        app.pointer_down(x, y);
        app.pointer_up(x, y);
        app.frame(0.2);
        assert_eq!(app.state.workspace_route(), WorkspaceRoute::Vigil);
        assert!(!app.state.studio_observation_open());
    }

    #[test]
    fn review_capability_is_independent_of_the_legacy_combined_capability() {
        let mut state = crate::tests::registered_fixture();
        let features = &mut state.connection.capabilities.as_mut().unwrap().features;
        features.retain(|feature| feature != LEGACY_REVIEW_CAPABILITY);
        features.push(REVIEW_PROGRESS_CAPABILITY.to_owned());
        assert!(state.studio_review_supported());
        assert!(state.studio_review_list_supported());

        state.registration.context = None;
        assert!(!state.studio_review_supported());
        assert!(!state.studio_review_list_supported());
    }
}
