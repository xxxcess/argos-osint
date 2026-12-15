//! Full-page review queue. Work identity and notice-read state are independent.

use std::cell::Cell;
use std::rc::Rc;

use fleetworks_contracts::context::Permission;
use fleetworks_contracts::studio::FindingRef;
use rune::{El, Key, KeyEvent, Tx};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{age_label, Topic};
use crate::accessibility::ViewPreferences;
use crate::backend::job_is_active;
use crate::material;
use crate::views::{heading, line, quiet};
use crate::visual_primitives::{self, Segment};
use crate::workspace_navigation::WorkspaceRoute;
use crate::State;

const SCROLL: &str = "inbox-triage-scroll";
const LIST: &str = "inbox-triage-list";
const DISPLAY_LIMIT: usize = 24;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TriageFilter {
    #[default]
    Attention,
    Active,
    Reviewed,
}

impl TriageFilter {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Attention => "Needs attention",
            Self::Active => "Active work",
            Self::Reviewed => "Reviewed",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Vigil,
    Studio,
    Jobs,
    Notice,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Vigil => "Vigil",
            Self::Studio => "Studio",
            Self::Jobs => "Jobs",
            Self::Notice => "Workstation",
        }
    }

    fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Vigil => &crate::icons::WATCH,
            Self::Studio => &crate::icons::DATA,
            Self::Jobs => &crate::icons::JOBS,
            Self::Notice => &crate::icons::WORKSTATION,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Watch(u64),
    Finding(FindingRef),
    Product(String),
    Job(String),
    Notice(u64),
}

#[derive(Default)]
pub(super) struct Triage {
    filter: TriageFilter,
    source: Option<Source>,
    selected: Option<Target>,
    hover: Option<Target>,
    shown: Option<Vec<Target>>,
    scroll: Rc<Cell<f32>>,
    older: usize,
}

struct Row {
    target: Target,
    source: Source,
    title: String,
    detail: String,
    age: Option<String>,
    review: Option<bool>,
}

impl Row {
    fn key(&self) -> String {
        match &self.target {
            Target::Watch(id) => format!("inbox-triage-watch-{id}"),
            Target::Finding(reference) => {
                format!(
                    "inbox-triage-finding-{}:{}",
                    reference.job_id, reference.finding_id
                )
            }
            Target::Product(id) => format!("inbox-triage-product-{id}"),
            Target::Job(id) => format!("inbox-triage-job-{id}"),
            Target::Notice(id) => format!("inbox-triage-notice-{id}"),
        }
    }

    fn primary(&self) -> &str {
        match self.target {
            Target::Watch(_) => "Investigate",
            Target::Finding(_) | Target::Product(_) => "Review",
            Target::Job(_) => "Open job",
            Target::Notice(_) => "Open notice",
        }
    }
}

impl State {
    pub(crate) fn open_triage(&mut self, tx: &mut Tx) {
        self.inbox.close();
        self.assistant.preference = crate::assistant::Preference::Closed;
        if self.connected() {
            self.backend_read(crate::backend::ReadRequest::Jobs {});
        }
        tx.scroll_to_y(SCROLL, self.inbox.triage.scroll.get());
    }

    pub(crate) fn open_triage_filter(&mut self, filter: TriageFilter, tx: &mut Tx) {
        if self.inbox.triage.filter != filter {
            self.set_triage_filter(filter, tx);
        }
        self.open_workspace_route(WorkspaceRoute::Inbox, tx);
        tx.focus(LIST, tx.focus_visible());
    }

    fn set_triage_filter(&mut self, filter: TriageFilter, tx: &mut Tx) {
        let queue = &mut self.inbox.triage;
        queue.filter = filter;
        queue.source = None;
        queue.selected = None;
        queue.hover = None;
        queue.shown = None;
        queue.older = 0;
        queue.scroll.set(0.0);
        tx.scroll_to_y(SCROLL, 0.0);
    }

    fn set_triage_source(&mut self, source: Option<Source>, tx: &mut Tx) {
        let queue = &mut self.inbox.triage;
        queue.source = if queue.source == source { None } else { source };
        queue.selected = None;
        queue.hover = None;
        queue.shown = None;
        queue.older = 0;
        tx.scroll_to_y(SCROLL, 0.0);
        tx.focus(LIST, tx.focus_visible());
    }

    fn queue_rows(&self, filter: TriageFilter) -> Vec<Row> {
        let mut rows = Vec::new();
        if filter != TriageFilter::Active {
            let reviewed = filter == TriageFilter::Reviewed;
            let warnings = if reviewed {
                self.reviewed_watch_warnings().collect::<Vec<_>>()
            } else {
                self.unreviewed_watch_warnings().collect::<Vec<_>>()
            };
            rows.extend(warnings.into_iter().map(|warning| {
                Row {
                    target: Target::Watch(warning.id),
                    source: Source::Vigil,
                    title: format!("Vigil observation #{}", warning.id),
                    detail: warning.warning.clone().unwrap_or_default(),
                    age: i64::try_from(warning.at_ms)
                        .ok()
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|time| time.format("%b %-d · %H:%M UTC").to_string()),
                    review: Some(reviewed),
                }
            }));
            rows.extend(
                self.studio_reviews()
                    .filter(|review| review.reviewed == reviewed)
                    .map(|review| Row {
                        target: Target::Finding(review.finding.clone()),
                        source: Source::Studio,
                        title: self.studio_review_title(&review.finding).map_or_else(
                            || format!("Finding {}", review.finding.finding_id),
                            str::to_owned,
                        ),
                        detail: format!(
                            "Run {} · Revision {}",
                            review.finding.job_id, review.finding.revision
                        ),
                        age: review.updated_at.clone(),
                        review: Some(reviewed),
                    }),
            );
        }
        let authorized = self.permission(Permission::ReadWorkstationActivity)
            && self.registration.context.as_ref().is_some_and(|context| {
                self.scoped_jobs
                    .bound_to(context, self.connection.epoch, self.origin_revision())
            });
        if authorized && filter != TriageFilter::Reviewed {
            rows.extend(self.scoped_jobs.iter_rows().filter_map(|job| {
                if filter == TriageFilter::Active && job_is_active(&job.state)
                    || filter == TriageFilter::Attention
                        && matches!(job.state.as_str(), "failed" | "error")
                {
                    Some(Row {
                        target: Target::Job(job.id.clone()),
                        source: Source::Jobs,
                        title: job.display_name(),
                        detail: if job.status_only || job.visible_phase().is_empty() {
                            job.state.clone()
                        } else {
                            job.visible_phase().to_owned()
                        },
                        age: None,
                        review: None,
                    })
                } else if filter == TriageFilter::Attention
                    && self.can_review_inbox_analysis_job(&job.id)
                {
                    let title = match self.missing_studio_reviews(&job.id) {
                        Some(0) => return None,
                        Some(count) => format!("{} · {count} remaining", job.display_name()),
                        None => job.display_name(),
                    };
                    Some(Row {
                        target: Target::Product(job.id.clone()),
                        source: Source::Studio,
                        title,
                        detail: "Open the result to review individual findings.".into(),
                        age: None,
                        review: None,
                    })
                } else {
                    None
                }
            }));
        }
        if filter == TriageFilter::Attention {
            rows.extend(self.inbox.groups().into_iter().filter_map(|group| {
                let item = group.items.into_iter().find(|item| !item.read)?;
                match &item.topic {
                    Topic::Connection | Topic::Readiness(_) | Topic::Import(_) => Some(Row {
                        target: Target::Notice(item.id),
                        source: Source::Notice,
                        title: item.title.clone(),
                        detail: item.detail.clone(),
                        age: Some(age_label(self.clock, item.at)),
                        review: None,
                    }),
                    Topic::Watch(_) | Topic::Job(_) => None,
                }
            }));
        }
        rows
    }

    fn queue_selection(&self, tx: &Tx) -> Option<Target> {
        let focus = tx.focused()?;
        if focus == LIST {
            return self.inbox.triage.selected.clone();
        }
        self.queue_rows(self.inbox.triage.filter)
            .into_iter()
            .find(|row| focus == row.key())
            .map(|row| row.target)
    }

    fn select_queue_target(&mut self, target: Target) {
        if self.inbox.triage.shown.is_none() {
            self.show_new_queue_items();
        }
        self.inbox.triage.selected = Some(target);
    }

    fn show_new_queue_items(&mut self) {
        self.inbox.triage.shown = Some(
            self.queue_rows(self.inbox.triage.filter)
                .into_iter()
                .map(|row| row.target)
                .collect(),
        );
    }

    pub(crate) fn sync_triage_focus(&mut self, tx: &Tx) -> bool {
        if self.workspace_route() != WorkspaceRoute::Inbox || tx.focused() == Some(LIST) {
            return false;
        }
        let Some(target) = self.queue_selection(tx) else {
            return false;
        };
        if self.inbox.triage.selected.as_ref() == Some(&target) {
            return false;
        }
        self.select_queue_target(target);
        true
    }

    fn triage_step(&mut self, delta: isize, tx: &mut Tx) {
        let rows = self.queue_rows(self.inbox.triage.filter);
        let rows: Vec<_> = rows
            .into_iter()
            .filter(|row| {
                self.inbox
                    .triage
                    .source
                    .is_none_or(|source| row.source == source)
                    && self
                        .inbox
                        .triage
                        .shown
                        .as_ref()
                        .is_none_or(|shown| shown.contains(&row.target))
            })
            .take(DISPLAY_LIMIT + self.inbox.triage.older)
            .collect();
        let selected = self
            .queue_selection(tx)
            .or_else(|| self.inbox.triage.selected.clone());
        let index = rows
            .iter()
            .position(|row| Some(&row.target) == selected.as_ref());
        let next = index
            .map_or(0, |index| index.saturating_add_signed(delta))
            .min(rows.len().saturating_sub(1));
        if let Some(row) = rows.get(next) {
            self.select_queue_target(row.target.clone());
            tx.scroll_into_view(row.key());
            tx.focus(row.key(), true);
        }
    }

    fn inspect_queue_target(&mut self, target: Target, ask: bool, tx: &mut Tx) {
        let Some(row) = self
            .queue_rows(self.inbox.triage.filter)
            .into_iter()
            .find(|row| row.target == target)
        else {
            return;
        };
        let opener = row.key();
        self.select_queue_target(target.clone());
        match target {
            Target::Watch(id) => {
                if self.open_retained_watch_observation(id, &opener, tx) && ask {
                    self.activate_vigil_assistant(id, tx);
                }
            }
            Target::Finding(reference) => {
                self.open_workspace_route(WorkspaceRoute::Studio, tx);
                self.set_workspace_return(WorkspaceRoute::Inbox, opener.clone());
                self.open_pinned_studio_result(
                    reference.dataset,
                    reference.revision,
                    reference.job_id,
                    Some(reference.finding_id),
                    &opener,
                    tx,
                );
            }
            Target::Product(id) => {
                if self.can_review_inbox_analysis_job(&id) {
                    self.open_workspace_route(WorkspaceRoute::Studio, tx);
                    self.set_workspace_return(WorkspaceRoute::Inbox, opener.clone());
                    if ask {
                        self.ask_inbox_analysis_job(&id, opener, tx);
                    } else {
                        self.review_inbox_analysis_job(&id, opener, tx);
                    }
                }
            }
            Target::Job(id) => {
                self.open_workspace_route(WorkspaceRoute::Jobs, tx);
                self.set_workspace_return(WorkspaceRoute::Inbox, opener);
                self.open_job(&id);
            }
            Target::Notice(_) => self.open_inbox(),
        }
    }

    fn mark_queue_target(&mut self, target: Target) -> bool {
        match target {
            Target::Watch(id) => self.review_triage_watch(id),
            Target::Finding(finding)
                if self.permission(Permission::SubmitInteractive)
                    && self
                        .studio_reviews()
                        .any(|review| review.finding == finding && !review.reviewed) =>
            {
                self.review_studio_finding(finding, true);
                true
            }
            Target::Notice(id)
                if self
                    .inbox
                    .items
                    .iter()
                    .any(|item| item.id == id && !item.read) =>
            {
                self.inbox.mark_read(id);
                true
            }
            _ => false,
        }
    }
}

fn list_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let unmodified = !event.mods.cmd && !event.mods.ctrl && !event.mods.alt && !event.mods.logo;
    if !unmodified || state.has_active_confirmation() {
        return false;
    }
    let target = state.queue_selection(tx);
    if tx.focused() != Some(LIST) && target.is_none() {
        return false;
    }
    match &event.key {
        Key::Down => state.triage_step(1, tx),
        Key::Up => state.triage_step(-1, tx),
        Key::Text(value) if value.eq_ignore_ascii_case("j") => state.triage_step(1, tx),
        Key::Text(value) if value.eq_ignore_ascii_case("k") => state.triage_step(-1, tx),
        Key::Enter => {
            if let Some(target) = target.filter(|_| !tx.key_repeat()) {
                state.inspect_queue_target(target, false, tx);
            }
        }
        Key::Text(value) if value.eq_ignore_ascii_case("e") => {
            return target
                .filter(|target| !matches!(target, Target::Notice(_)))
                .is_some_and(|target| !tx.key_repeat() && state.mark_queue_target(target));
        }
        _ => return false,
    }
    true
}

pub(crate) fn triage_page(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let queue = &state.inbox.triage;
    let rows = state.queue_rows(queue.filter);
    let total = rows.len();
    let count = |filter| {
        if filter == queue.filter {
            total
        } else {
            state.queue_rows(filter).len()
        }
    };
    let notices = rows
        .iter()
        .filter(|row| row.source == Source::Notice)
        .count();
    let segments = [
        Segment {
            key: "vigil",
            label: "Vigil",
            color: crate::theme::hex(visual_primitives::CYAN),
            count: rows
                .iter()
                .filter(|row| row.source == Source::Vigil)
                .count() as u64,
            activate: Some(|state, tx| state.set_triage_source(Some(Source::Vigil), tx)),
        },
        Segment {
            key: "studio",
            label: "Studio",
            color: crate::theme::hex(visual_primitives::GOLD),
            count: rows
                .iter()
                .filter(|row| row.source == Source::Studio)
                .count() as u64,
            activate: Some(|state, tx| state.set_triage_source(Some(Source::Studio), tx)),
        },
        Segment {
            key: "jobs",
            label: "Jobs",
            color: crate::theme::hex(visual_primitives::SLATE),
            count: rows.iter().filter(|row| row.source == Source::Jobs).count() as u64,
            activate: Some(|state, tx| state.set_triage_source(Some(Source::Jobs), tx)),
        },
        Segment {
            key: "notice",
            label: "Workstation",
            color: crate::theme::StatusTone::Violet.fg(),
            count: notices as u64,
            activate: Some(|state, tx| state.set_triage_source(Some(Source::Notice), tx)),
        },
    ];
    let compare_sources = segments.iter().filter(|part| part.count > 0).count() > 1;
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| queue.source.is_none_or(|source| source == row.source))
        .collect();
    let loaded = rows.len();
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| {
            queue
                .shown
                .as_ref()
                .is_none_or(|shown| shown.contains(&row.target))
        })
        .collect();
    let pending = loaded - rows.len();
    let header = rune::col()
        .gap(12.0)
        .child(crate::views::task_heading(
            match queue.filter {
                TriageFilter::Attention => "Review incoming items",
                TriageFilter::Active => "Track work in progress",
                TriageFilter::Reviewed => "Revisit reviewed items",
            },
            kit,
        ))
        .child(
            rune::row().gap(6.0).flex_wrap().children(
                [
                    TriageFilter::Attention,
                    TriageFilter::Active,
                    TriageFilter::Reviewed,
                ]
                .into_iter()
                .map(|filter| {
                    let (icon, color) = match filter {
                        TriageFilter::Attention => {
                            (&crate::icons::INBOX, crate::theme::StatusTone::Warn.fg())
                        }
                        TriageFilter::Active => {
                            (&crate::icons::JOBS, crate::theme::StatusTone::Cyan.fg())
                        }
                        TriageFilter::Reviewed => {
                            (&crate::icons::CHECK, crate::theme::StatusTone::Ok.fg())
                        }
                    };
                    let n = count(filter);
                    Button::new(format!("{} · {n} loaded", filter.label()))
                        .label_with(move |font, ink| {
                            rune::row()
                                .gap(6.0)
                                .center_y()
                                .child(rune::icon(icon, 16.0).color(color))
                                .child(rune::text(filter.label()).font(font).color(ink))
                                .child(rune::text(n.to_string()).font(font).color(color))
                        })
                        .variant(ButtonVariant::Ghost)
                        .on_press_tx(move |state: &mut State, tx| {
                            state.set_triage_filter(filter, tx)
                        })
                        .build(kit)
                        .focus_selected(queue.filter == filter)
                        .fill(if queue.filter == filter {
                            crate::theme::hex(crate::theme::SELECTION_SURFACE)
                        } else {
                            rune::Color::TRANSPARENT
                        })
                        .key(format!(
                            "inbox-filter-{}",
                            filter.label().replace(' ', "-").to_lowercase()
                        ))
                }),
            ),
        )
        .children(compare_sources.then(|| {
            visual_primitives::proportional_bar(
                "inbox-source-split",
                "Sources on this loaded page",
                &segments,
                kit,
            )
        }))
        .child(
            rune::row()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(quiet(format!("{total} loaded"), kit))
                .children(
                    queue
                        .source
                        .map(|source| quiet(format!("{loaded} from {}", source.label()), kit)),
                )
                .children(
                    segments
                        .iter()
                        .filter(|part| compare_sources && part.count > 0)
                        .map(|part| {
                            let color = part.color;
                            let label = format!("{} {}", part.count, part.label);
                            let activate = part.activate.expect("triage sources are selectable");
                            Button::new(label.clone())
                                .variant(ButtonVariant::Ghost)
                                .label_with(move |font, ink| {
                                    rune::row()
                                        .gap(5.0)
                                        .center_y()
                                        .child(rune::el().size(8.0, 8.0).radius(4.0).fill(color))
                                        .child(rune::text(label).font(font).color(ink))
                                })
                                .on_press_tx(activate)
                                .build(kit)
                                .key(format!("inbox-source-label-{}", part.key))
                                .focus_selected(
                                    queue
                                        .source
                                        .is_some_and(|source| source.label() == part.label),
                                )
                        }),
                )
                .children(queue.source.map(|_| {
                    Button::new("Clear filter")
                        .variant(ButtonVariant::Ghost)
                        .on_press_tx(|state: &mut State, tx| state.set_triage_source(None, tx))
                        .build(kit)
                })),
        )
        .children((pending > 0).then(|| {
            Button::new(format!("New items ({pending})"))
                .variant(ButtonVariant::Ghost)
                .on_press(State::show_new_queue_items)
                .build(kit)
                .key("inbox-new-items")
                .self_start()
        }));
    let scroll = Rc::clone(&queue.scroll);
    let list = rune::col()
        .key(LIST)
        .role("list")
        .label("Inbox triage")
        .description("J/K navigate · Enter inspect · E mark reviewed")
        .w_full()
        .gap(5.0)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .on_key(list_key)
        .children(
            rows.iter()
                .take(DISPLAY_LIMIT + queue.older)
                .map(|row| queue_row(state, row, preferences, kit)),
        )
        .children(rows.is_empty().then(|| {
            let (title, guidance, icon) = if !state.connected() {
                (
                    "Connect a workstation",
                    "Workstation notices, jobs and findings appear here.",
                    &crate::icons::WORKSTATION,
                )
            } else if queue.source.is_some() && loaded == 0 {
                (
                    "No matches for this source",
                    "Clear the filter to see other sources.",
                    &crate::icons::INBOX,
                )
            } else if pending > 0 {
                (
                    "New items are waiting",
                    "Show new items to update this list.",
                    &crate::icons::INBOX,
                )
            } else {
                match queue.filter {
                    TriageFilter::Attention => (
                        "Nothing awaiting review",
                        "New warnings, findings and workstation notices appear here.",
                        &crate::icons::CHECK,
                    ),
                    TriageFilter::Active => (
                        "No active jobs loaded",
                        "Running and queued jobs appear here.",
                        &crate::icons::JOBS,
                    ),
                    TriageFilter::Reviewed => (
                        "No reviewed items loaded",
                        "Findings and warnings you mark reviewed appear here.",
                        &crate::icons::INBOX,
                    ),
                }
            };
            rune::col()
                .w_full()
                .center()
                .padding(28.0)
                .gap(9.0)
                .child(crate::views::empty_banner(
                    icon,
                    if state.connected()
                        && queue.source.is_none()
                        && queue.filter == TriageFilter::Attention
                        && pending == 0
                    {
                        crate::theme::StatusTone::Ok
                    } else {
                        crate::theme::StatusTone::Cyan
                    },
                ))
                .child(heading(title, kit))
                .child(quiet(guidance, kit))
                .children((!state.connected()).then(|| {
                    Button::new("Workstation setup")
                        .on_press_tx(State::open_workstation_setup)
                        .build(kit)
                }))
        }))
        .children((rows.len() > DISPLAY_LIMIT + queue.older).then(|| {
            Button::new("Show older loaded items")
                .variant(ButtonVariant::Ghost)
                .on_press(|state: &mut State| state.inbox.triage.older += DISPLAY_LIMIT)
                .build(kit)
        }))
        .children(
            queue
                .selected
                .as_ref()
                .filter(|selected| !rows.iter().any(|row| &row.target == *selected))
                .map(|_| {
                    Button::new("Next item")
                        .variant(ButtonVariant::Ghost)
                        .on_press_tx(|state: &mut State, tx| state.triage_step(1, tx))
                        .build(kit)
                }),
        );
    let list = list.children(
        (queue.filter != TriageFilter::Active
            && queue.source.is_none_or(|source| source == Source::Studio)
            && state.studio_review_queue_has_more())
        .then(|| {
            Button::new("Load more Studio reviews")
                .variant(ButtonVariant::Ghost)
                .on_press(State::load_more_studio_reviews)
                .build(kit)
        }),
    );
    rune::col()
        .key(SCROLL)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .scroll_anchor()
        .on_scroll_offset(move |position| scroll.set(position.offset[1]))
        .child(
            rune::col()
                .w_full()
                .padding(20.0)
                .gap(12.0)
                .child(header)
                .child(list),
        )
}

fn queue_row(state: &State, row: &Row, preferences: ViewPreferences, kit: &Kit) -> El {
    let key = row.key();
    let selected = state.inbox.triage.selected.as_ref() == Some(&row.target);
    let target = row.target.clone();
    let select = target.clone();
    let hover_target = target.clone();
    let preview = state.inbox.triage.hover.as_ref() == Some(&target);
    let select_key = key.clone();
    let open = target.clone();
    let primary = Button::new(row.primary()).on_press_tx(move |state: &mut State, tx| {
        state.inspect_queue_target(open.clone(), false, tx)
    });
    let primary = if selected {
        crate::material::primary_action(primary, kit)
    } else {
        primary.variant(ButtonVariant::Ghost).build(kit)
    }
    .key(format!("{key}-open"));
    let content = rune::row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            rune::icon(row.source.icon(), 16.0)
                .color(kit.c.icon_base)
                .a11y_hidden(),
        )
        .child(heading(row.title.clone(), kit).grow(1.0).min_w(0.0))
        .child(quiet(
            row.age.as_ref().map_or_else(
                || row.source.label().into(),
                |age| format!("{} · {age}", row.source.label()),
            ),
            kit,
        ))
        .child(primary);
    let mut entry = rune::col()
        .key(key.clone())
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .role("listitem")
        .label(row.title.clone())
        .expanded(selected)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .hover(kit.c.layer_02)
        .padding(8.0)
        .radius(8.0)
        .on_hover_change(move |state: &mut State, hovering, _| {
            if hovering {
                state.inbox.triage.hover = Some(hover_target.clone());
            } else if state.inbox.triage.hover.as_ref() == Some(&hover_target) {
                state.inbox.triage.hover = None;
            }
        })
        .on_press_tx(move |state: &mut State, tx| {
            state.select_queue_target(select.clone());
            tx.focus(select_key.as_str(), tx.focus_visible());
        })
        .child(content);
    if selected {
        let ask = target.clone();
        let ask_available = match &target {
            Target::Watch(id) => {
                state.supports_vigil_assistant()
                    && state.can_start_inbox_explanation()
                    && state.vigil_source_ready(*id)
            }
            Target::Product(id) => state.can_ask_inbox_analysis_job(id),
            _ => false,
        };
        let mark_label = match &target {
            Target::Notice(_) => Some("Mark read"),
            Target::Watch(id) if state.can_review_triage_watch(*id) => Some("Mark reviewed"),
            Target::Finding(_)
                if row.review == Some(false) && state.permission(Permission::SubmitInteractive) =>
            {
                Some("Mark reviewed")
            }
            _ => None,
        };
        entry = entry
            .fill(crate::theme::hex(crate::theme::SURFACE_RAISED))
            .border_sides(
                [0.0, 0.0, 0.0, 2.0],
                crate::theme::hex(crate::theme::NAV_MARK),
            )
            .child(quiet(row.detail.clone(), kit).wrap_anywhere())
            .child(
                rune::row()
                    .gap(6.0)
                    .flex_wrap()
                    .children(ask_available.then(|| {
                        Button::new("Ask Assistant")
                            .variant(ButtonVariant::Ghost)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.inspect_queue_target(ask.clone(), true, tx)
                            })
                            .build(kit)
                    }))
                    .children(mark_label.map(|label| {
                        Button::new(label)
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |state: &mut State| {
                                state.mark_queue_target(target.clone());
                            })
                            .build(kit)
                    })),
            );
    }
    if preview && !selected {
        entry = entry.child(quiet(row.detail.clone(), kit));
    }
    material::glass_panel(entry, preferences)
}

/// General Assistant shares its admitted starters and transcript with contextual QA.
pub(crate) fn general_assistant_page(
    state: &State,
    cx: &rune::Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    if state.general_assistant_inline() {
        return rune::col()
            .key("assistant-start")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(crate::inbox_qa::assistant_tab_panel(
                state,
                cx,
                kit,
                preferences,
                false,
            ));
    }
    crate::views::scroll(
        rune::col()
            .gap(10.0)
            .child(heading("Assistant", kit))
            .child(line("Connect a workstation to use Assistant.", kit))
            .child(
                Button::new("Workstation setup")
                    .variant(ButtonVariant::Ghost)
                    .on_press_tx(State::open_workstation_setup)
                    .build(kit),
            ),
        "assistant-start",
    )
}

impl State {
    pub(crate) fn general_assistant_inline(&self) -> bool {
        self.workspace_route() == WorkspaceRoute::Assistant
            && self.inbox.open
            && self.inbox.tab == super::DrawerTab::Assistant
            && self.inbox_focus_return() == "general-assistant-starter"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_a_source_label_filters_loaded_inbox_rows() {
        let mut state = crate::tests::registered_fixture();
        state.seed_watch_fixture("app");
        crate::inbox::seed_drawer(&mut state.inbox, state.clock);
        state.inbox.open = false;
        state.open_workspace_route(WorkspaceRoute::Inbox, &mut Tx::default());
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        runtime.frame(0.1);
        let (x, y) = runtime
            .find("inbox-source-label-vigil")
            .expect("Vigil legend");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.2);
        assert!(runtime.state.inbox.triage.source == Some(Source::Vigil));
        assert!(runtime.find("inbox-source-split").is_some());
        let (x, y) = runtime.find("inbox-source-label-vigil").unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.25);
        assert!(runtime.state.inbox.triage.source.is_none());
        runtime.update(|state, _| state.inbox.items.clear());
        runtime.frame(0.3);
        assert!(runtime.find("inbox-source-split").is_none());
    }

    #[test]
    fn inspecting_or_focusing_an_observation_leaves_review_to_the_source_acknowledgement() {
        let mut state = crate::tests::registered_fixture();
        state.seed_watch_fixture("app");
        state.open_workspace_route(WorkspaceRoute::Inbox, &mut Tx::default());
        let id = state
            .unreviewed_watch_warnings()
            .next()
            .expect("synthetic warning")
            .id;
        let target = Target::Watch(id);
        state.select_queue_target(target.clone());
        assert!(state
            .queue_rows(TriageFilter::Attention)
            .iter()
            .any(|row| row.target == target));
        assert!(!state
            .queue_rows(TriageFilter::Reviewed)
            .iter()
            .any(|row| row.target == target));

        let unread_before = state.inbox.unread();
        assert!(state.mark_queue_target(target.clone()));
        assert!(!state
            .queue_rows(TriageFilter::Attention)
            .iter()
            .any(|row| row.target == target));
        assert!(state
            .queue_rows(TriageFilter::Reviewed)
            .iter()
            .any(|row| row.target == target));
        assert_eq!(state.inbox.unread(), unread_before);
    }
}
