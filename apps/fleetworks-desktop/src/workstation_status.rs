//! The Workstation Status layout and its scoped Active work preview.

use std::cell::Cell;
use std::rc::Rc;

use chrono::DateTime;
use fleetworks_contracts::context::Permission;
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
const GAP: f32 = 8.0;
const CONTENT_PADDING: f32 = 20.0;
const CONTENT_TOP_PADDING: f32 = 12.0;
const PANEL_PADDING: f32 = 8.0;
const SIDE_BY_SIDE_WIDTH: f32 = 840.0;
const COMPACT_HEALTH_WIDTH: f32 = 600.0;
const CONTROLS_SPACE: f32 = 78.0;
const WORK_PANEL_HEIGHT_FRACTION: f32 = 0.30;
const WORK_ROW: &str = "workstation-work-row";

#[derive(Default)]
pub(crate) struct WorkstationStatus {
    scroll: Rc<Cell<f32>>,
    pub(crate) health_anchor: Option<HealthCard>,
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
            self.next_read_at = 0.0;
            self.failed_reads = 0;
        }
        changed
    }

    pub(crate) fn invalidate_origin(&mut self) {
        self.active_jobs.invalidate_origin();
        self.health_anchor = None;
        self.scroll.set(0.0);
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
    }
}

pub(crate) fn view(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    health_notice: Option<El>,
) -> El {
    let health_size = cx.layout_size(HEALTH);
    let content_width = health_size.map(|size| size[0]).unwrap_or_else(|| {
        cx.layout_size("page-content")
            .map_or(0.0, |size| (size[0] - 2.0 * CONTENT_PADDING).max(0.0))
    });
    let side_by_side = content_width >= SIDE_BY_SIDE_WIDTH;
    let health = material::glass_panel(
        rune::col()
            .key(HEALTH)
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .padding(PANEL_PADDING)
            .radius(12.0)
            .child(crate::readiness_cards::workstation_section(
                state,
                (content_width - 2.0 * PANEL_PADDING).max(0.0),
                content_width <= COMPACT_HEALTH_WIDTH,
                preferences,
                kit,
            ))
            .children(health_notice),
        preferences,
    );
    let apps = crate::bbk_views::apps_row(state, preferences, kit);
    // Both panels track the full window, independent of Health expansion and Apps.
    let window_height = cx
        .layout_size("native-canvas")
        .map_or(480.0, |size| size[1]);
    let panel_height = window_height * WORK_PANEL_HEIGHT_FRACTION;
    let active = active_work(state, preferences, kit).h(panel_height);
    let activity = crate::workstation_activity::section(state, preferences, kit).h(panel_height);
    let work = if side_by_side {
        let active_width = (0.36 * content_width).clamp(320.0, 440.0);
        let activity_width = content_width - active_width - GAP;
        rune::row()
            .items_start()
            .child(active.w(active_width).min_w(0.0).shrink())
            .child(activity.w(activity_width).min_w(0.0).shrink())
    } else {
        rune::col().child(active).child(activity)
    }
    .key(WORK_ROW)
    .on_key(reveal_work_on_tab)
    .w_full()
    .min_w(0.0)
    .gap(GAP);
    let offset = Rc::clone(&state.workstation_status.scroll);

    rune::col()
        .key(SCROLL)
        // Reserve the fixed controls outside the scroll viewport. Padding the last
        // item alone lets earlier rows and their focus targets slide under the buttons.
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(CONTROLS_SPACE))
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // Leave room for the focus ring when Tab reveals a control at the viewport edge.
        .scroll_margin(4.0)
        .scroll_anchor()
        .on_scroll_offset(move |position| offset.set(position.offset[1]))
        .child(
            rune::col()
                .key("workstation-status-content")
                .role("region")
                .label("Workstation Status")
                .w_full()
                .px(CONTENT_PADDING)
                .pt(CONTENT_TOP_PADDING)
                .gap(GAP)
                .child(health)
                .children(apps)
                .child(work),
        )
}

// Rune reveals the next control in its nearest scroll view. Keep the lists
// inside the outer Status viewport too, including when Tab leaves a text field.
pub(crate) fn reveal_work_on_tab(_: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if event.key == Key::Tab && !mods.cmd && !mods.ctrl && !mods.alt && !mods.logo {
        tx.scroll_into_view(WORK_ROW);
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
        let rows: Vec<_> = query.iter_rows().collect();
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
    let rows = rune::col()
        .key("workstation-active-work-scroll")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_anchor()
        .child(content);
    material::glass_panel(panel.child(rows), preferences)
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
        .border(1.0, kit.c.border_weak)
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
