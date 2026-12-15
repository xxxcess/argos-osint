//! Workstation home and its scoped projections of current work and unresolved issues.

use std::cell::Cell;
use std::rc::Rc;

use chrono::DateTime;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessState;
use rune::Cx;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::LiveRegion;
use rune::Mods;
use rune::ScrollSpec;
use rune::Tx;
use rune_kit::Button;
use rune_kit::ButtonVariant;
use rune_kit::Kit;
use rune_kit::Progress;

use crate::accessibility::ViewPreferences;
use crate::app::Page;
use crate::app::State;
use crate::app::JOBS_ACTIVE_POLL_SECS;
use crate::app::JOBS_BACKGROUND_DISCOVERY_SECS;
use crate::backend::ActivityJob;
use crate::icons;
use crate::jobs_query::JobsBinding;
use crate::jobs_query::JobsLoad;
use crate::jobs_query::JobsPage;
use crate::jobs_query::JobsQueryState;
use crate::material;
use crate::readiness_cards::HealthCard;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::views::quiet;

const SCROLL: &str = "workstation-body";
const HEALTH: &str = "workstation-health-card";
const ACTIVE: &str = "workstation-active-work";
const ACTIVE_SCROLL: &str = "workstation-active-work-scroll";
const ATTENTION: &str = "workstation-attention";
const ATTENTION_INBOX: &str = "workstation-attention-inbox";
const GAP: f32 = 8.0;
const CONTENT_PADDING: f32 = 20.0;
const CONTENT_TOP_PADDING: f32 = 12.0;
const PANEL_PADDING: f32 = 8.0;
const SIDE_BY_SIDE_WIDTH: f32 = 840.0;
const COMPACT_HEALTH_WIDTH: f32 = 600.0;
const ATTENTION_PREVIEW_LIMIT: usize = 3;

#[derive(Default)]
pub(crate) struct WorkstationStatus {
    scroll: Rc<Cell<f32>>,
    work_scroll: Rc<Cell<f32>>,
    pub(crate) health_anchor: Option<HealthCard>,
    pub(crate) activity_open: bool,
    health_open: bool,
    pub(crate) folder_size: crate::workstation_folder_size::FolderSize,
    pub(crate) active_jobs: JobsQueryState,
    pub(crate) next_read_at: f64,
    failed_reads: u8,
}

impl WorkstationStatus {
    pub(crate) fn bind(&mut self, binding: Option<JobsBinding>, permitted: bool) -> bool {
        let revision = self.active_jobs.revision();
        self.active_jobs.bind(binding, permitted);
        let changed = self.active_jobs.revision() != revision;
        if changed {
            self.health_anchor = None;
            self.work_scroll.set(0.0);
            self.next_read_at = 0.0;
            self.failed_reads = 0;
        }
        changed
    }

    pub(crate) fn invalidate_origin(&mut self) {
        self.active_jobs.invalidate_origin();
        self.health_anchor = None;
        self.activity_open = false;
        self.health_open = false;
        self.scroll.set(0.0);
        self.work_scroll.set(0.0);
        self.next_read_at = 0.0;
        self.failed_reads = 0;
    }

    pub(crate) fn suspend(&mut self) -> bool {
        if !self.active_jobs.busy() {
            return false;
        }
        self.active_jobs.cancel_reads();
        true
    }

    pub(crate) fn refresh_failed(&self) -> bool {
        let query = &self.active_jobs;
        query.connected() && query.message.is_some()
    }

    pub(crate) fn schedule_next_read(&mut self, now: f64) {
        let interval = if self.refresh_failed() {
            let factor = 2_u32.pow(u32::from(self.failed_reads));
            self.failed_reads = self.failed_reads.saturating_add(1).min(2);
            JOBS_BACKGROUND_DISCOVERY_SECS * f64::from(factor)
        } else {
            self.failed_reads = 0;
            if self.active_jobs.page.as_ref().is_some_and(|page| {
                !page.rows.is_empty()
                    || page.has_more
                    || page.matched_total.is_some_and(|total| total > 0)
            }) {
                JOBS_ACTIVE_POLL_SECS
            } else {
                JOBS_BACKGROUND_DISCOVERY_SECS
            }
        };
        self.next_read_at = now + interval;
    }

    pub(crate) fn restore_scroll(&self, tx: &mut Tx) {
        tx.scroll_to_y(SCROLL, self.scroll.get());
        tx.scroll_to_y(ACTIVE_SCROLL, self.work_scroll.get());
    }
}

pub(crate) fn view(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    health_notice: Option<El>,
) -> El {
    if state.connection.status == crate::connection::ConnectionStatus::Disconnected {
        return rune::col()
            .key(SCROLL)
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .child(
                rune::col()
                    .key(HEALTH)
                    .role("region")
                    .label("Health · Backend offline")
                    .gap(12.0)
                    .padding(20.0)
                    .center()
                    .child(crate::views::empty_banner(
                        &icons::WORKSTATION,
                        StatusTone::Cyan,
                    ))
                    .child(crate::views::heading("You’re offline", kit))
                    .child(quiet(
                        "Connect a workstation to see activity and health checks.",
                        kit,
                    ))
                    .children(health_notice)
                    .child(
                        material::primary_action(
                            Button::new("Open workstation setup").on_press_tx(
                                |state: &mut State, tx| {
                                    state.open_workstation_setup_from(Some("today-setup"), tx)
                                },
                            ),
                            kit,
                        )
                        .key("today-setup"),
                    ),
            );
    }
    let content_width = cx
        .layout_size("page-content")
        .map_or(580.0, |size| (size[0] - 2.0 * CONTENT_PADDING).max(0.0));
    let active_count = state
        .workstation_status
        .active_jobs
        .page
        .as_ref()
        .filter(|_| active_work_authorized(state))
        .and_then(|page| page.matched_total);
    let warning_count = state.unreviewed_watch_warnings().count();
    let retained_review_count = state.reviewed_watch_warnings().count()
        + state
            .studio_reviews()
            .filter(|review| review.reviewed)
            .count();
    let (health, tone) = crate::readiness_cards::connect_health(state);
    let first_check = actionable_health(state).next().map(|check| check.id);
    let needs_catalog = crate::readiness_cards::actor_catalog_needs_data(state);
    let (summary, action, route) = if needs_catalog {
        (
            "The actor catalog needs data".to_owned(),
            "Open Actors",
            Some(crate::workspace_navigation::WorkspaceRoute::Actors),
        )
    } else if warning_count > 0 {
        (
            format!(
                "{} to review",
                crate::views::count_label(warning_count as u64, "Vigil warning")
            ),
            "Review warnings",
            Some(crate::workspace_navigation::WorkspaceRoute::Inbox),
        )
    } else if let Some(id) = first_check {
        (
            format!("Check {}", crate::readiness_cards::title(id)),
            "View check",
            None,
        )
    } else if let Some(count) = active_count.filter(|count| *count > 0) {
        (
            format!("{} in progress", crate::views::count_label(count, "job")),
            "Track jobs",
            Some(crate::workspace_navigation::WorkspaceRoute::Jobs),
        )
    } else if state.connected() && state.analysis_supported() {
        (
            "Explore a dataset".to_owned(),
            "Open Studio",
            Some(crate::workspace_navigation::WorkspaceRoute::Studio),
        )
    } else {
        (health.to_owned(), "Health details", None)
    };
    let primary = material::primary_action(
        Button::new(action).icon(&icons::CHEVRON_RIGHT).on_press_tx(
            move |state: &mut State, tx| {
                use crate::workspace_navigation::WorkspaceRoute;
                match route {
                    Some(WorkspaceRoute::Inbox) => open_attention_inbox(state, tx),
                    Some(destination) => state.open_workspace_route(destination, tx),
                    None => {
                        if let Some(id) = first_check {
                            state.reveal_readiness_check(id, tx);
                        } else {
                            state.expand_today_health(tx);
                        }
                    }
                }
            },
        ),
        kit,
    )
    .key("today-next-action");
    let highlight = route.is_some() || first_check.is_some();
    let orientation =
        material::glass_panel(
            rune::col()
                .key(HEALTH)
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .padding(12.0)
                .radius(10.0)
                .children(highlight.then(|| {
                    rune::row()
                        .w_full()
                        .gap(12.0)
                        .center_y()
                        .child(
                            crate::views::task_heading(summary, kit)
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(primary)
                        .children(
                            (content_width >= SIDE_BY_SIDE_WIDTH)
                                .then(|| crate::orbit::today_horizon(content_width / 4.0).h(56.0)),
                        )
                }))
                .child(
                    rune::row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            rune::icon(&icons::SHIELD_CHECK, 18.0)
                                .color(tone.fg())
                                .a11y_hidden(),
                        )
                        .child(
                            (if highlight {
                                crate::views::heading(format!("Workstation · {health}"), kit)
                            } else {
                                crate::views::task_heading(health, kit)
                            })
                            .role("heading")
                            .grow(1.0)
                            .min_w(0.0),
                        )
                        .children(state.connected().then(|| {
                            Button::new(if state.workstation_status.health_open {
                                "Hide checks"
                            } else {
                                "Health details"
                            })
                            .variant(ButtonVariant::Ghost)
                            .on_press(|state: &mut State| {
                                state.workstation_status.health_open =
                                    !state.workstation_status.health_open;
                                if state.workstation_status.health_open {
                                    state.workstation_status_checks_open = true;
                                }
                            })
                            .build(kit)
                            .key("today-health-details")
                            .expanded(state.workstation_status.health_open)
                        })),
                )
                .children(crate::readiness_cards::health_overview(state, kit))
                .children(health_notice)
                .children(
                    (!state.connected())
                        .then(|| quiet("Choose a workstation to see its latest work.", kit)),
                )
                .children(state.connected().then(|| {
                    rune::row()
                        .gap(8.0)
                        .flex_wrap()
                        .children((warning_count > 0).then(|| {
                            queue_count(
                                warning_count as u64,
                                crate::inbox::TriageFilter::Attention,
                                kit,
                            )
                        }))
                        .children(active_count.map(|count| {
                            queue_count(count, crate::inbox::TriageFilter::Active, kit)
                        }))
                        .children((retained_review_count > 0).then(|| {
                            queue_count(
                                retained_review_count as u64,
                                crate::inbox::TriageFilter::Reviewed,
                                kit,
                            )
                        }))
                }))
                .children(
                    (state.workstation_status.health_open
                        || state.fixture && state.workstation_status_checks_open
                        || !state.connected()
                        || state.workstation_status.health_anchor.is_some())
                    .then(|| {
                        crate::readiness_cards::workstation_section(
                            state,
                            (content_width - 2.0 * PANEL_PADDING).max(0.0),
                            content_width <= COMPACT_HEALTH_WIDTH,
                            preferences,
                            kit,
                        )
                    }),
                ),
            preferences,
        );
    let active = active_work(state, preferences, kit);
    let mut resume = continue_working(state, preferences, kit);
    let attention = needs_attention(state, preferences, kit);
    let wide = content_width >= SIDE_BY_SIDE_WIDTH;
    let work = if wide {
        dashboard_row(content_width, active, attention)
    } else {
        rune::col()
            .child(attention)
            .children(resume.take())
            .child(active)
    }
    .w_full()
    .min_w(0.0)
    .gap(GAP);
    let height = cx
        .layout_size("native-canvas")
        .map_or(480.0, |size| size[1]);
    let activity_height = (height - 210.0).clamp(270.0, 300.0);
    let count = state.workstation_activity.loaded_count(state);
    let activity = Button::new(format!("Recent activity ({count})"))
        .variant(ButtonVariant::Ghost)
        .on_press(|state: &mut State| {
            state.workstation_status.activity_open = !state.workstation_status.activity_open
        })
        .build(kit)
        .key("workstation-activity-toggle")
        .self_start()
        .expanded(state.workstation_status.activity_open);
    // Keep the full activity feed at canvas width for its search, filters and keyboard navigation.
    let activity = if wide {
        let mut recent = rune::col()
            .key("today-recent-activity")
            .min_w(0.0)
            .gap(6.0)
            .padding(10.0)
            .radius(12.0)
            .child(activity);
        if !state.workstation_status.activity_open {
            recent = recent.child(crate::workstation_activity::preview(state, kit));
        }
        let recent = material::glass_panel(recent, preferences);
        match resume {
            Some(resume) => dashboard_row(content_width, resume, recent),
            None => recent.w_full(),
        }
    } else {
        activity
    };
    let offset = Rc::clone(&state.workstation_status.scroll);

    rune::col()
        .key(SCROLL)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(4.0)
        .scroll_anchor()
        .on_scroll_offset(move |position| offset.set(position.offset[1]))
        .child(
            rune::col()
                .key("workstation-status-content")
                .role("region")
                .label("Today")
                .w_full()
                .px(CONTENT_PADDING)
                .pt(CONTENT_TOP_PADDING)
                .pb(12.0)
                .gap(GAP)
                .child(orientation)
                .child(work)
                .child(activity)
                .children(state.workstation_status.activity_open.then(|| {
                    crate::workstation_activity::section(state, preferences, kit).h(activity_height)
                })),
        )
}

fn dashboard_row(width: f32, left: El, right: El) -> El {
    let column = (width - GAP) / 2.0;
    rune::row()
        .w_full()
        .gap(GAP)
        .items_start()
        .child(left.w(column).min_w(0.0).shrink())
        .child(right.w(column).min_w(0.0).shrink())
}

impl State {
    pub(crate) fn expand_today_health(&mut self, tx: &mut Tx) {
        self.workstation_status.health_open = true;
        self.workstation_status_checks_open = true;
        tx.scroll_into_view("today-health-details");
        tx.focus("today-health-details", tx.focus_visible());
    }
}

fn queue_count(count: u64, filter: crate::inbox::TriageFilter, kit: &Kit) -> El {
    use crate::inbox::TriageFilter;
    let (label, icon, tone) = match filter {
        TriageFilter::Attention => ("Vigil warnings", &icons::ALERT, StatusTone::Warn),
        TriageFilter::Active => ("Active jobs", &icons::JOBS, StatusTone::Info),
        TriageFilter::Reviewed => ("Reviewed sources", &icons::CHECK, StatusTone::Ok),
    };
    let label = if count == 1 {
        label.trim_end_matches('s')
    } else {
        label
    };
    let scope = if filter == TriageFilter::Active {
        "Workstation"
    } else {
        "Loaded"
    };
    Button::new(format!("{scope} · {label} · {count}"))
        .variant(ButtonVariant::Ghost)
        .label_with(move |font, color| {
            rune::row()
                .center_y()
                .gap(6.0)
                .child(rune::icon(icon, 14.0).color(tone.fg()))
                .child(rune::text(count.to_string()).font(font).color(tone.fg()))
                .child(rune::text(label).font(font).color(color))
        })
        .on_press_tx(move |state: &mut State, tx| state.open_triage_filter(filter, tx))
        .build(kit)
}

fn continue_working(state: &State, preferences: ViewPreferences, kit: &Kit) -> Option<El> {
    let mut cards = Vec::new();
    for (id, title) in state.studio_case_targets().take(3) {
        let id = id.to_owned();
        cards.push(
            Button::new(format!("{title} · Case"))
                .variant(ButtonVariant::Ghost)
                .icon(&icons::DATA)
                .on_press_tx(move |state: &mut State, tx| state.open_studio_case(id.clone(), tx))
                .build(kit),
        );
    }
    if cards.len() < 3 && state.apps_supported() {
        if let Some(app) = crate::bbk::listed_apps(&state.bbk.apps)
            .into_iter()
            .find(|app| app.id == fleetworks_contracts::bbk::BBK_APP_ID)
        {
            if let Some(session) = app.resume_session {
                cards.push(
                    Button::new("Resume BBK · Board")
                        .variant(ButtonVariant::Ghost)
                        .icon(&icons::BBK)
                        .on_press_tx(move |state: &mut State, tx| {
                            state.open_bbk(Some(session.clone()), tx)
                        })
                        .build(kit)
                        .key("workstation-app-resume"),
                );
            }
        }
    }
    if cards.len() < 3 && state.analysis_supported() {
        if let crate::app::Load::Ready(datasets) = &state.analysis.datasets {
            for dataset in datasets.iter().take(3 - cards.len()) {
                let key = dataset.key.clone();
                let revision = dataset.revision.clone();
                cards.push(
                    Button::new(format!("{} · Dataset", dataset.title))
                        .variant(ButtonVariant::Ghost)
                        .icon(&icons::DATA)
                        .on_press_tx(move |state: &mut State, tx| {
                            use crate::workspace_navigation::WorkspaceRoute;
                            state.open_workspace_route(WorkspaceRoute::Studio, tx);
                            state.set_workspace_return(
                                WorkspaceRoute::Today,
                                "workstation-continue".into(),
                            );
                            state.open_pinned_studio_dataset(key.clone(), revision.clone(), tx);
                        })
                        .build(kit),
                );
            }
        }
    }
    (!cards.is_empty()).then(|| {
        material::glass_panel(
            rune::col()
                .key("workstation-continue")
                .padding(10.0)
                .radius(12.0)
                .gap(6.0)
                .child(crate::views::heading("Continue working", kit))
                .child(rune::col().w_full().min_w(0.0).gap(6.0).children(cards)),
            preferences,
        )
    })
}

// Rune reveals the next control in its nearest scroll view. Keep the lists
// inside the outer Status viewport too, including when Tab leaves a text field.
pub(crate) fn reveal_panel_on_tab(event: &KeyEvent, tx: &mut Tx, panel: &'static str) -> bool {
    let mods = event.mods;
    if event.key == Key::Tab && !mods.cmd && !mods.ctrl && !mods.alt && !mods.logo {
        tx.scroll_into_view(panel);
    }
    false
}

fn active_work_authorized(state: &State) -> bool {
    state.permission(Permission::ReadWorkstationActivity)
        && state.registration.context.as_ref().is_some_and(|context| {
            state.workstation_status.active_jobs.bound_to(
                context,
                state.connection.epoch,
                state.origin_revision(),
            )
        })
}

fn activation_key(event: &KeyEvent) -> bool {
    event.mods == Mods::default()
        && (event.key == Key::Enter || matches!(&event.key, Key::Text(text) if text == " "))
}

fn view_jobs(state: &mut State, tx: &mut Tx) {
    if active_work_authorized(state) {
        state.navigate_destination(Page::Jobs, tx);
    }
}

fn section_title(kit: &Kit) -> El {
    rune::row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(
            rune::icon(&icons::JOBS, 16.0)
                .color(kit.c.icon_base)
                .a11y_hidden(),
        )
        .child(
            rune::text("Active work")
                .key("workstation-active-work-heading")
                .role("heading")
                .font(kit.ty.body_medium)
                .color(kit.c.std_text)
                .wrap(),
        )
}

fn preview_count(page: &JobsPage, shown: usize) -> String {
    if let Some(total) = page
        .matched_total
        .filter(|&total| total > shown as u64 || (!page.has_more && total == shown as u64))
    {
        return if total > shown as u64 {
            format!("Showing {shown} of {total}")
        } else {
            format!("{total} active")
        };
    }
    if page.has_more {
        format!("Showing {shown}")
    } else {
        format!("{shown} active")
    }
}

fn active_work(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let preview = &state.workstation_status;
    let query = &preview.active_jobs;
    let authorized = active_work_authorized(state);
    let panel = rune::col()
        .key(ACTIVE)
        .on_key(|_: &mut State, event, tx| reveal_panel_on_tab(event, tx, ACTIVE))
        .role("region")
        .label("Active work")
        .w_full()
        .min_h(0.0)
        .padding(PANEL_PADDING)
        .gap(4.0)
        .radius(12.0)
        .child(
            rune::row()
                .key("workstation-active-work-header")
                .w_full()
                .min_h(32.0)
                .px(8.0)
                .center_y()
                .gap(6.0)
                .child(section_title(kit))
                .children(authorized.then(|| {
                    Button::new("View jobs")
                        .variant(ButtonVariant::Ghost)
                        .label_with(|font, _| {
                            rune::text("View jobs")
                                .font(font)
                                .color(StatusTone::Info.fg())
                        })
                        .on_press_tx(view_jobs)
                        .build(kit)
                        .key("workstation-active-work-view-jobs")
                        .on_key(|state: &mut State, event, tx| {
                            if !activation_key(event) {
                                return false;
                            }
                            if !tx.key_repeat() {
                                view_jobs(state, tx);
                            }
                            true
                        })
                })),
        );
    let mut content = rune::col().w_full().gap(4.0);
    if !authorized {
        content = content.child(
            quiet("Workstation activity access is unavailable.", kit)
                .px(8.0)
                .py(4.0),
        );
        return material::glass_panel(panel.child(content), preferences);
    }
    if preview.refresh_failed() {
        let message = if query.page.is_some() {
            "Refresh failed. Showing the last observed active work."
        } else {
            "Active work could not be loaded."
        };
        content = content.child(
            rune::row()
                .key("workstation-active-work-refresh-failed")
                .w_full()
                .center_y()
                .gap(6.0)
                .px(8.0)
                .child(
                    quiet(message, kit)
                        .role("status")
                        .live_region(LiveRegion::Polite)
                        .min_w(0.0)
                        .grow(1.0),
                )
                .child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Ghost)
                        .disabled(query.busy())
                        .on_press(State::retry_workstation_active_jobs)
                        .build(kit)
                        .key("workstation-active-work-retry")
                        .on_key(|state: &mut State, event, tx| {
                            if !activation_key(event) {
                                return false;
                            }
                            if !tx.key_repeat() {
                                state.retry_workstation_active_jobs();
                            }
                            true
                        }),
                ),
        );
    }
    if let Some(page) = &query.page {
        let rows: Vec<_> = query.iter_rows().take(8).collect();
        if rows.is_empty() && !page.has_more && page.matched_total.unwrap_or_default() == 0 {
            content = content.child(quiet("No active work.", kit).px(8.0).py(4.0));
        } else {
            content = content.child(
                quiet(preview_count(page, rows.len()), kit)
                    .key("workstation-active-work-count")
                    .px(8.0),
            );
            let mut recovering = Vec::new();
            let mut in_progress = Vec::new();
            let mut waiting = Vec::new();
            for job in rows {
                match job.state.as_str() {
                    _ if job.resource_wait().is_some() => waiting.push(job),
                    "retry_scheduled" | "reconciling" => recovering.push(job),
                    "queued" | "pending" | "waiting" => waiting.push(job),
                    _ => in_progress.push(job),
                }
            }
            let groups = [
                ("recovering", "Recovering", recovering),
                ("in-progress", "In progress", in_progress),
                ("waiting", "Waiting", waiting),
            ];
            // Keep row keys under the same parent so focus survives a job changing groups.
            for (key, label, rows) in groups.into_iter().filter(|(_, _, rows)| !rows.is_empty()) {
                content = content.child(
                    quiet(label, kit)
                        .key(format!("workstation-active-work-{key}"))
                        .role("heading")
                        .px(8.0),
                );
                for job in rows {
                    content = content.child(job_row(job, &page.observed_at, preferences, kit));
                }
            }
        }
    } else if matches!(query.status, JobsLoad::Idle | JobsLoad::Loading) {
        content = content.child(
            quiet("Loading active work…", kit)
                .role("status")
                .px(8.0)
                .py(4.0),
        );
    }
    if let Some(completed) = state
        .scoped_jobs
        .iter_rows()
        .find(|job| state.can_review_inbox_analysis_job(&job.id))
    {
        let id = completed.id.clone();
        let opener = format!("workstation-review-product-{id}");
        content = content.child(attention_row(
            &completed.display_name(),
            "Completed dataset analysis",
            "Review product",
            opener.clone(),
            StatusTone::Info,
            kit,
            move |state, tx| {
                use crate::workspace_navigation::WorkspaceRoute;
                if state.can_review_inbox_analysis_job(&id) {
                    state.open_workspace_route(WorkspaceRoute::Studio, tx);
                    state.set_workspace_return(WorkspaceRoute::Today, opener.clone());
                    state.review_inbox_analysis_job(&id, opener.clone(), tx);
                }
            },
        ));
    }
    let offset = Rc::clone(&preview.work_scroll);
    let rows = rune::col()
        .key(ACTIVE_SCROLL)
        .max_h(276.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_anchor()
        .on_scroll_offset(move |position| offset.set(position.offset[1]))
        .child(content);
    material::glass_panel(panel.child(rows), preferences)
}

fn actionable_health(state: &State) -> impl Iterator<Item = &ReadinessCheck> {
    crate::startup_checks::scoped_readiness(state)
        .into_iter()
        .flat_map(|readiness| &readiness.checks)
        .filter(|check| {
            state.permission(Permission::ReadBackend)
                && state.readiness_check_applies(check)
                && state.readiness_check_fresh(check)
                && matches!(
                    check.state,
                    ReadinessState::NotReady
                        | ReadinessState::Degraded
                        | ReadinessState::Unavailable
                )
        })
}

fn failed_jobs(state: &State) -> impl Iterator<Item = &ActivityJob> {
    let authorized = state.permission(Permission::ReadWorkstationActivity)
        && state.registration.context.as_ref().is_some_and(|context| {
            state
                .scoped_jobs
                .bound_to(context, state.connection.epoch, state.origin_revision())
        });
    state
        .scoped_jobs
        .iter_rows()
        .filter(move |job| authorized && matches!(job.state.as_str(), "failed" | "dead"))
}

fn open_attention_inbox(state: &mut State, tx: &mut Tx) {
    state.open_triage_filter(crate::inbox::TriageFilter::Attention, tx);
}

fn needs_attention(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut panel = rune::col()
        .key(ATTENTION)
        .role("region")
        .label("Needs attention")
        .w_full()
        .min_w(0.0)
        .padding(PANEL_PADDING)
        .gap(4.0)
        .radius(12.0)
        .child(
            rune::row()
                .w_full()
                .min_h(32.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .child(
                    rune::icon(&icons::ALERT, 16.0)
                        .color(StatusTone::Warn.fg())
                        .a11y_hidden(),
                )
                .child(
                    rune::text("Review queue")
                        .role("heading")
                        .font(kit.ty.body_medium)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .children(state.inbox_available().then(|| {
                    Button::new("Open Inbox")
                        .variant(ButtonVariant::Ghost)
                        .on_press_tx(open_attention_inbox)
                        .build(kit)
                        .key(ATTENTION_INBOX)
                        .on_key(|state: &mut State, event, tx| {
                            if !activation_key(event) {
                                return false;
                            }
                            if !tx.key_repeat() {
                                open_attention_inbox(state, tx);
                            }
                            true
                        })
                })),
        );

    let mut count = 0;
    if let Some((revision, detail)) = state.analysis_import_issue() {
        count += 1;
        let opener = "workstation-attention-import".to_owned();
        panel = panel.child(attention_row(
            "Dataset import",
            detail,
            "Fix import",
            opener.clone(),
            StatusTone::Warn,
            kit,
            move |state, tx| {
                state.repair_analysis_import_from_workstation(revision, opener.clone(), tx)
            },
        ));
    }
    for warning in state
        .unreviewed_watch_warnings()
        .take(ATTENTION_PREVIEW_LIMIT - count)
    {
        count += 1;
        let id = warning.id;
        let opener = format!("workstation-attention-watch-{id}");
        panel = panel.child(attention_row(
            "Vigil finding",
            "A security finding needs review.",
            "Investigate",
            opener.clone(),
            StatusTone::Warn,
            kit,
            move |state, tx| {
                if state
                    .unreviewed_watch_warnings()
                    .any(|warning| warning.id == id)
                {
                    state.open_retained_watch_observation(id, &opener, tx);
                }
            },
        ));
    }
    if let Some(job) = (count < ATTENTION_PREVIEW_LIMIT)
        .then(|| failed_jobs(state).next())
        .flatten()
    {
        count += 1;
        let id = job.id.clone();
        panel = panel.child(attention_row(
            &job.display_name(),
            "Job failed",
            "View job",
            format!("workstation-attention-job-{id}"),
            StatusTone::Err,
            kit,
            move |state, _| {
                if failed_jobs(state).any(|job| job.id == id) {
                    state.open_job(&id);
                    state.reveal_operational_logs();
                }
            },
        ));
    }
    for check in actionable_health(state).take(ATTENTION_PREVIEW_LIMIT - count) {
        count += 1;
        let id = check.id;
        panel = panel.child(attention_row(
            crate::readiness_cards::title(id),
            match check.state {
                ReadinessState::Degraded => "Health check degraded",
                ReadinessState::Unavailable => "Health check unavailable",
                _ => "Health check needs attention",
            },
            "View status",
            format!("workstation-attention-check-{}", id.as_str()),
            StatusTone::Warn,
            kit,
            move |state, tx| {
                if actionable_health(state).any(|check| check.id == id) {
                    state.reveal_readiness_check(id, tx);
                }
            },
        ));
    }
    if count == 0 {
        panel = panel.child(
            quiet(
                if state.registration.context.is_some() && state.connected() {
                    "No outstanding issues in the current checks."
                } else {
                    "Connect a workstation to see issues."
                },
                kit,
            )
            .px(8.0)
            .py(4.0),
        );
    }
    material::glass_panel(panel, preferences)
}

fn attention_row(
    title: &str,
    detail: &str,
    action: &str,
    key: String,
    tone: StatusTone,
    kit: &Kit,
    activate: impl Fn(&mut State, &mut Tx) + Clone + 'static,
) -> El {
    let key_activate = activate.clone();
    rune::row()
        .w_full()
        .min_w(0.0)
        .min_h(36.0)
        .center_y()
        .padding(8.0)
        .gap(8.0)
        .child(
            rune::icon(&icons::CHEVRON_RIGHT, 12.0)
                .color(tone.fg())
                .a11y_hidden(),
        )
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    rune::text(title.to_owned())
                        .font(kit.ty.text_small_medium)
                        .wrap_anywhere(),
                )
                .child(quiet(detail.to_owned(), kit).wrap_anywhere()),
        )
        .child(
            Button::new(action)
                .variant(ButtonVariant::Ghost)
                .on_press_tx(activate)
                .build(kit)
                .key(key)
                .on_key(move |state: &mut State, event, tx| {
                    if !activation_key(event) {
                        return false;
                    }
                    if !tx.key_repeat() {
                        key_activate(state, tx);
                    }
                    true
                }),
        )
}

fn elapsed(started: &str, observed: &str) -> Option<String> {
    let started = DateTime::parse_from_rfc3339(started).ok()?;
    let observed = DateTime::parse_from_rfc3339(observed).ok()?;
    if started > observed {
        return None;
    }
    let seconds = (observed - started).num_seconds();
    let minutes = seconds / 60;
    let seconds = seconds % 60;
    if minutes >= 60 {
        Some(format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60))
    } else {
        Some(format!("{minutes:02}:{seconds:02}"))
    }
}

fn job_row(job: &ActivityJob, observed: &str, preferences: ViewPreferences, kit: &Kit) -> El {
    let (status, tone) = if let Some(wait) = job.resource_wait() {
        (wait.label(), StatusTone::Warn)
    } else if job.resource_draining() {
        ("Draining", StatusTone::Warn)
    } else {
        match job.state.as_str() {
            "running" | "active" => ("Running", StatusTone::Info),
            "queued" | "pending" | "waiting" => ("Queued", StatusTone::Neutral),
            "retry_scheduled" => ("Retry scheduled", StatusTone::Warn),
            "reconciling" => ("Reconciling", StatusTone::Warn),
            _ => ("Active", StatusTone::Neutral),
        }
    };
    let phase = job.visible_phase().trim();
    let progress = job
        .progress_done
        .zip(job.progress_total)
        .filter(|&(done, total)| (0..=total).contains(&done) && total > 0 && !job.status_only);
    let mut metadata = Vec::new();
    if !job.status_only && !phase.is_empty() && !phase.eq_ignore_ascii_case(&job.state) {
        metadata.push(phase.to_owned());
    }
    if let Some(duration) = (!job.status_only)
        .then(|| elapsed(&job.active_since, observed))
        .flatten()
    {
        metadata.push(duration);
    }
    let name = job.display_name();
    let title = rune::text(name.clone())
        .font(kit.ty.text_small_medium)
        .color(kit.c.std_text)
        .wrap_anywhere()
        .a11y_hidden();
    let detail = metadata.join(" · ");
    let mut summary = rune::col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(title)
        .children((!detail.is_empty() || progress.is_some()).then(|| {
            rune::row()
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .child(
                    quiet(detail, kit)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap_anywhere()
                        .a11y_hidden(),
                )
                .children(
                    progress
                        .map(|(done, total)| quiet(format!("{done} / {total}"), kit).a11y_hidden()),
                )
        }));
    if let Some((done, total)) = progress {
        metadata.push(format!("{done} of {total} complete"));
        summary = summary.child(
            Progress::new(Some(done as f32 / total as f32))
                .build(kit)
                .key("progress")
                .a11y_hidden(),
        );
    }
    let job_id = job.id.clone();
    let row_key = format!("workstation-active-job-{job_id}");
    let select_job = move |state: &mut State| {
        if active_work_authorized(state)
            && state
                .workstation_status
                .active_jobs
                .find_row(&job_id)
                .is_some()
        {
            state.open_job(&job_id);
        }
    };
    let select_from_key = select_job.clone();
    metadata.push("Opens details in Jobs".to_owned());
    rune::row()
        .key(row_key)
        .role("button")
        .label(format!("{name}, {status}"))
        .description(metadata.join(" · "))
        .focusable(true)
        .focus_ring(2.0, 0.0, kit.c.border_focus)
        .w_full()
        .min_w(0.0)
        .min_h(36.0)
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .hover(kit.c.layer_02)
        .child(ui_components::status_dot(tone, preferences))
        .child(summary)
        .child(ui_components::status_pill(status, None, tone, kit).a11y_hidden())
        .child(
            rune::icon(&icons::CHEVRON_RIGHT, 12.0)
                .color(kit.c.icon_muted)
                .a11y_hidden(),
        )
        .on_press(select_job)
        .on_key(move |state: &mut State, event, tx| {
            if !activation_key(event) {
                return false;
            }
            if !tx.key_repeat() {
                select_from_key(state);
            }
            true
        })
}
