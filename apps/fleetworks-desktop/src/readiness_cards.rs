//! Shared status check summaries, disclosures, and admitted repairs.

use std::fmt::Write as _;

use fleetworks_contracts::chat::QaAvailabilityReason;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::ReadinessActionId;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use rune::El;
use rune::Icon;
use rune::Key;
use rune::LiveRegion;
use rune::Mods;
use rune::Tx;
use rune_kit::glyphs;
use rune_kit::ControlSize;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::connection::ConnectionStatus;
use crate::icons;
use crate::inbox_qa::AssistantHealth;
use crate::material::MetalFinish;
use crate::startup_checks;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::line;
use crate::views::quiet;
use crate::views::unsynced_glyph;

pub(crate) const ACTOR_INDEX_CATCH_UP: &str = "Actor index catching up in the background";

impl State {
    pub(crate) fn readiness_check_applies(&self, check: &ReadinessCheck) -> bool {
        // Older Embedded companions used Unknown for absent standalone probes.
        check.state != ReadinessState::NotApplicable
            && !(self.is_local_backend()
                && check.id.requires_distributed_backend()
                && check.state == ReadinessState::Unknown
                && check.reason_code == "owner_not_configured")
    }

    pub(crate) fn readiness_check_fresh(&self, check: &ReadinessCheck) -> bool {
        self.readiness_check_fresh_at(check, self.clock)
    }

    pub(crate) fn readiness_check_fresh_at(&self, check: &ReadinessCheck, now: f64) -> bool {
        check.fresh_for_ms > 0
            && self.readiness_received_at.is_some_and(|received| {
                now >= received && (now - received) * 1000.0 <= check.fresh_for_ms as f64
            })
    }
}

fn status_checks<'a>(
    state: &'a State,
    readiness: &'a WorkstationReadiness,
) -> impl Iterator<Item = &'a ReadinessCheck> {
    readiness.checks.iter().filter(move |check| {
        check.id != ReadinessCheckId::ClassifierTraining && state.readiness_check_applies(check)
    })
}

pub(crate) fn compact_check_status(
    check: &ReadinessCheck,
    fresh: bool,
) -> (&'static str, StatusTone) {
    if !fresh {
        return ("Stale", StatusTone::Neutral);
    }
    let status = CheckStatus::of(check, true);
    (status.label(), status.tone())
}

pub(crate) fn workstation_health(state: &State) -> (&'static str, StatusTone) {
    if state.local_backend.pressure_paused.is_some() && state.is_local_backend() {
        return ("Resource pressure", StatusTone::Warn);
    }
    if state.registration.context.is_none() {
        return ("Registration required", StatusTone::Warn);
    }
    match &state.readiness {
        Load::Idle => ("Health unchecked", StatusTone::Neutral),
        Load::Pending | Load::Loading => ("Checking health", StatusTone::Info),
        Load::Failed(_) => ("Health checks unavailable", StatusTone::Warn),
        Load::Ready(readiness) => observed_backend_health(state, readiness),
    }
}

fn observed_backend_health(
    state: &State,
    readiness: &WorkstationReadiness,
) -> (&'static str, StatusTone) {
    let mut observed = false;
    let mut unresolved = false;
    let mut attention = false;
    let mut checking = false;
    for check in status_checks(state, readiness) {
        observed = true;
        if !state.readiness_check_fresh(check) {
            unresolved = true;
            continue;
        }
        let status = CheckStatus::of(check, true);
        if status == CheckStatus::Failed {
            return ("Service failure", StatusTone::Err);
        }
        attention |= status.is_blocker();
        checking |= status == CheckStatus::Checking;
        unresolved |= status != CheckStatus::Ready;
    }
    if attention {
        ("Needs attention", StatusTone::Warn)
    } else if state.readiness_error.is_some() {
        ("Health checks unsynced", StatusTone::Warn)
    } else if !observed {
        ("Health unchecked", StatusTone::Neutral)
    } else if checking {
        ("Checks in progress", StatusTone::Info)
    } else if unresolved {
        ("Checks unresolved", StatusTone::Neutral)
    } else {
        ("Workstation ready", StatusTone::Ok)
    }
}

/// Current scoped workstation health used by the Health disclosure and both control avatars.
pub(crate) fn connect_health(state: &State) -> (&'static str, StatusTone) {
    match state.connection.status {
        ConnectionStatus::Disconnected => return ("Backend offline", StatusTone::Neutral),
        ConnectionStatus::Connecting => return ("Connecting to backend", StatusTone::Info),
        ConnectionStatus::Failed(_) => return ("Backend connection failed", StatusTone::Err),
        ConnectionStatus::Connected => {}
    }
    if state.registration.context.is_none() {
        return ("Registration required", StatusTone::Warn);
    }
    let backend = if matches!(state.readiness, Load::Ready(_)) {
        startup_checks::scoped_readiness(state)
            .map_or(("Health checks unsynced", StatusTone::Warn), |readiness| {
                observed_backend_health(state, readiness)
            })
    } else {
        workstation_health(state)
    };
    if backend.1 == StatusTone::Err {
        return backend;
    }
    let assistant = state.assistant_health();
    if let Some(AssistantHealth::Failed(reason)) = assistant {
        let label = match reason {
            QaAvailabilityReason::PackMissing => "Assistant pack missing",
            QaAvailabilityReason::SandboxUnsupported => "Assistant sandbox unavailable",
            _ => "Assistant health check failed",
        };
        return (label, StatusTone::Err);
    }
    if state.is_local_backend() && state.local_backend.pressure_paused.is_some() {
        return ("Resource pressure", StatusTone::Warn);
    }
    if backend.1 == StatusTone::Warn {
        return backend;
    }
    match assistant {
        Some(AssistantHealth::Unavailable) => ("Assistant unavailable", StatusTone::Warn),
        Some(AssistantHealth::Unreachable) => ("Assistant unreachable", StatusTone::Warn),
        Some(AssistantHealth::Off) => ("Assistant off", StatusTone::Warn),
        Some(AssistantHealth::Stopping) => ("Assistant stopping", StatusTone::Info),
        Some(AssistantHealth::Waiting) if backend.1 == StatusTone::Ok => {
            ("Assistant waiting", StatusTone::Info)
        }
        Some(AssistantHealth::Busy) if backend.1 == StatusTone::Ok => {
            ("Assistant busy", StatusTone::Info)
        }
        Some(
            AssistantHealth::Checking | AssistantHealth::Starting | AssistantHealth::Startup(_),
        ) if backend.1 == StatusTone::Ok => ("Checking Assistant", StatusTone::Info),
        None if backend.1 == StatusTone::Ok && state.assistant_settings_unconfirmed() => {
            ("Checking Assistant", StatusTone::Info)
        }
        _ => backend,
    }
}

pub(crate) fn actor_catalog_icon(state: &State) -> &'static rune::Icon {
    let catalog = startup_checks::scoped_readiness(state).and_then(|snapshot| {
        snapshot
            .checks
            .iter()
            .find(|check| check.id == ReadinessCheckId::ActorCatalog)
    });
    match catalog.map(|check| check.state) {
        Some(ReadinessState::Ready) => &icons::PERSON,
        Some(ReadinessState::NotReady | ReadinessState::Running) => &icons::SEED,
        _ => &icons::DATA,
    }
}

fn open_actors(state: &mut State, tx: &mut rune::Tx) {
    state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Actors, tx);
}

fn actor_catalog_data_check(state: &State) -> Option<&ReadinessCheck> {
    let readiness = startup_checks::scoped_readiness(state)?;
    status_checks(state, readiness)
        .find(|check| check.id == ReadinessCheckId::ActorCatalog)
        .filter(|check| {
            state.readiness_check_fresh(check)
                && CheckStatus::of(check, true) == CheckStatus::NeedsData
        })
}

pub(crate) fn actor_catalog_needs_data(state: &State) -> bool {
    actor_catalog_data_check(state).is_some()
}

pub(crate) fn can_seed_actor_catalog(state: &State) -> bool {
    actor_catalog_data_check(state)
        .is_some_and(|check| admitted_action(state, check) == Some(ReadinessActionId::SeedActors))
}

pub(crate) fn today_checks(
    state: &State,
    width: f32,
    _compact: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    checks(state, preferences, kit, CheckLayout::Workstation { width })
}

pub(crate) fn setup_section(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    rune::col()
        .w_full()
        .gap(6.0)
        .child(ui_components::inline_toggle_row(
            "setup-advanced-toggle",
            state.setup_advanced_open,
            summary_label(state),
            Some("Show individual checks and their details"),
            false,
            kit,
            |state: &mut State| state.setup_advanced_open = !state.setup_advanced_open,
        ))
        .children(
            state
                .setup_advanced_open
                .then(|| checks(state, preferences, kit, CheckLayout::Setup)),
        )
}

impl State {
    pub(crate) fn sync_workstation_status_disclosure(&mut self) -> bool {
        let ready = connect_health(self).1 == StatusTone::Ok;
        let was_ready = std::mem::replace(&mut self.workstation_status_checks_were_ready, ready);
        if ready && !was_ready && self.workstation_status_checks_open {
            self.workstation_status_checks_open = false;
            return true;
        }
        false
    }

    pub(crate) fn reveal_readiness_check(&mut self, id: ReadinessCheckId, tx: &mut Tx) {
        if self.setup_gateway {
            self.setup_advanced_open = true;
        } else {
            self.workstation_status_checks_open = true;
            self.workstation_status_checks_were_ready = connect_health(self).1 == StatusTone::Ok;
            self.workstation_status.health_anchor = Some(HealthCard::Check(id));
        }
        self.expanded_readiness.insert(id);
        self.selected_readiness = Some(id.as_str().to_owned());
        let trigger = check_trigger_key(id);
        tx.scroll_into_view(trigger.clone());
        tx.focus(trigger, tx.focus_visible());
    }
}

fn check_trigger_key(id: ReadinessCheckId) -> String {
    format!("readiness-trigger-{}", id.as_str())
}

fn summary_label(state: &State) -> String {
    let assistant = state.assistant_health();
    let Load::Ready(readiness) = &state.readiness else {
        let progress = match state.readiness {
            Load::Idle => "not observed",
            Load::Pending | Load::Loading => "checking",
            Load::Failed(_) => "refresh failed",
            Load::Ready(_) => unreachable!(),
        };
        return match assistant {
            Some(health) => format!(
                "Status checks · {progress} · Assistant {}",
                health.caption()
            ),
            None => format!("Status checks · {progress}"),
        };
    };
    if readiness.checks.is_empty() && assistant.is_none() {
        return "Status checks · no observations".to_owned();
    }
    let (mut passed, mut failed, mut unresolved) = (0, 0, 0);
    for check in status_checks(state, readiness) {
        let fresh = state.readiness_check_fresh(check);
        match CheckStatus::of(check, fresh) {
            CheckStatus::Ready => passed += 1,
            CheckStatus::Failed if fresh => failed += 1,
            _ => unresolved += 1,
        }
    }
    match assistant {
        Some(AssistantHealth::Ready | AssistantHealth::Waiting | AssistantHealth::Busy) => {
            passed += 1
        }
        Some(AssistantHealth::Failed(_)) => failed += 1,
        Some(_) => unresolved += 1,
        None => {}
    }
    if passed + failed + unresolved == 0 {
        return "Status checks · none applicable".to_owned();
    }
    let mut label = "Status checks".to_owned();
    for (count, caption) in [
        (passed, "passed"),
        (failed, "failed"),
        (unresolved, "unresolved"),
    ] {
        if count > 0 {
            let _ = write!(label, " · {count} {caption}");
        }
    }
    label
}

const SERVICE_ICON_SIZE: f32 = 16.0;
const SERVICE_LABEL_INSET: f32 = 8.0 + SERVICE_ICON_SIZE + 6.0;
const STATUS_COLUMN_WIDTH: f32 = 148.0;
const ACTION_COLUMN_WIDTH: f32 = 52.0;
const HEALTH_CARD_GAP: f32 = 6.0;
const HEALTH_CARD_MIN_WIDTH: f32 = 190.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HealthCard {
    Check(ReadinessCheckId),
    Assistant,
}

struct StatusCheckRow<'a> {
    check: &'a ReadinessCheck,
    fresh: bool,
    status: CheckStatus,
    primary: Option<ReadinessActionId>,
}

enum WorkstationCard<'a> {
    Check(StatusCheckRow<'a>),
    Assistant(AssistantHealth),
}

impl WorkstationCard<'_> {
    fn anchor(&self) -> HealthCard {
        match self {
            Self::Check(row) => HealthCard::Check(row.check.id),
            Self::Assistant(_) => HealthCard::Assistant,
        }
    }

    fn priority(&self) -> (u8, bool, Option<ReadinessCheckId>) {
        match self {
            Self::Check(row) => (row.status.rank(), row.primary.is_none(), Some(row.check.id)),
            Self::Assistant(health) => {
                let status = match health {
                    AssistantHealth::Failed(_) => CheckStatus::Failed,
                    AssistantHealth::Off
                    | AssistantHealth::Unavailable
                    | AssistantHealth::Unreachable => CheckStatus::Unavailable,
                    AssistantHealth::Ready => CheckStatus::Ready,
                    _ => CheckStatus::Checking,
                };
                (status.rank(), true, None)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum CheckLayout {
    Setup,
    Workstation { width: f32 },
}

impl CheckLayout {
    fn page_size(self) -> Option<usize> {
        let Self::Workstation { width } = self else {
            return None;
        };
        let columns = (width + HEALTH_CARD_GAP) / (HEALTH_CARD_MIN_WIDTH + HEALTH_CARD_GAP);
        Some((columns as usize).max(1))
    }

    fn cell_width(self) -> Option<f32> {
        let Self::Workstation { width } = self else {
            return None;
        };
        let columns = self.page_size()? as f32;
        Some(
            ((width - HEALTH_CARD_GAP * (columns - 1.0)) / columns)
                .floor()
                .max(0.0),
        )
    }
}

fn checks(state: &State, preferences: ViewPreferences, kit: &Kit, layout: CheckLayout) -> El {
    let assistant = state.assistant_health();
    let assistant_row = || assistant.map(|health| assistant_check_row(state, health, layout, kit));
    let assistant_table = || assistant_row().map(|row| status_table([row], kit, layout));
    let mut body = rune::col()
        .key("backend-readiness-checks")
        .w_full()
        .min_w(0.0)
        .gap(4.0);
    let readiness = match &state.readiness {
        Load::Idle => {
            return body
                .child(quiet(
                    "Refresh checks to inspect current backend health.",
                    kit,
                ))
                .child(refresh_button("readiness-retry", state, preferences, kit))
                .children(assistant_table());
        }
        Load::Pending | Load::Loading => {
            return body
                .child(ui_components::skeleton_readiness_list(preferences, kit))
                .children(assistant_table());
        }
        Load::Failed(error) => {
            return body
                .child(
                    rune::text("Status checks unavailable")
                        .font(kit.ty.small)
                        .color(kit.c.std_text)
                        .role("alert")
                        .description(error.clone()),
                )
                .child(refresh_button(
                    "workstation-readiness-retry",
                    state,
                    preferences,
                    kit,
                ))
                .children(assistant_table());
        }
        Load::Ready(readiness) => readiness,
    };
    if let Some(error) = &state.readiness_error {
        body = body.child(
            rune::row()
                .key("readiness-update-failed")
                .center_y()
                .gap(6.0)
                .child(unsynced_glyph(
                    "readiness-refresh-unsynced",
                    format!("Status check refresh failed: {error}"),
                    kit,
                ))
                .child(refresh_button("readiness-retry", state, preferences, kit)),
        );
    }
    if readiness.checks.is_empty() && assistant.is_none() {
        return body.child(quiet("No check observations", kit));
    }
    let mut rows: Vec<_> = status_checks(state, readiness)
        .map(|check| {
            let fresh = state.readiness_check_fresh(check);
            let status = if crate::views::actor_search_is_background_indexing(state, check) {
                CheckStatus::BackgroundIndexing
            } else {
                CheckStatus::of(check, fresh)
            };
            StatusCheckRow {
                check,
                fresh,
                status,
                primary: if fresh && status.is_blocker() {
                    admitted_action(state, check)
                } else {
                    None
                },
            }
        })
        .collect();
    if rows.is_empty() && assistant.is_none() {
        return body.child(quiet("No applicable status checks", kit));
    }
    let Some(size) = layout.page_size() else {
        rows.sort_by_key(|row| {
            (
                row.status != CheckStatus::Failed,
                row.primary.is_none(),
                row.status.rank(),
                row.check.id,
            )
        });
        let rows = rows
            .into_iter()
            .map(|row| check_row(state, row, layout, preferences, kit))
            .chain(assistant_row());
        return body.child(status_table(rows, kit, layout));
    };
    let mut cards: Vec<_> = rows
        .into_iter()
        .map(WorkstationCard::Check)
        .chain(assistant.map(WorkstationCard::Assistant))
        .collect();
    cards.sort_by_key(WorkstationCard::priority);
    let current = state
        .workstation_status
        .health_anchor
        .and_then(|anchor| cards.iter().position(|card| card.anchor() == anchor))
        .unwrap_or(0)
        / size;
    let anchors: Vec<_> = cards.chunks(size).map(|chunk| chunk[0].anchor()).collect();
    let shown = cards
        .into_iter()
        .skip(current * size)
        .take(size)
        .map(|card| match card {
            WorkstationCard::Check(row) => check_row(state, row, layout, preferences, kit),
            WorkstationCard::Assistant(health) => assistant_check_row(state, health, layout, kit),
        });
    body.child(status_table(shown, kit, layout))
        .children((anchors.len() > 1).then(|| health_pagination(&anchors, current, kit)))
}

fn health_page_key(page: usize) -> String {
    format!("workstation-health-page-{}", page + 1)
}

fn page_control(control: El, anchor: HealthCard, focus_page: Option<usize>) -> El {
    let select = move |state: &mut State, tx: &mut Tx| {
        state.workstation_status.health_anchor = Some(anchor);
        tx.scroll_into_view("workstation-health-pagination");
        if let Some(page) = focus_page {
            tx.focus(health_page_key(page), tx.by_keys() || tx.focus_visible());
        }
    };
    control
        .on_press_tx(select)
        .on_key(move |state: &mut State, event, tx| {
            if event.mods != Mods::default()
                || !(event.key == Key::Enter
                    || matches!(&event.key, Key::Text(text) if text == " "))
            {
                return false;
            }
            if !tx.key_repeat() {
                select(state, tx);
            }
            true
        })
}

fn health_pagination(anchors: &[HealthCard], current: usize, kit: &Kit) -> El {
    let total = anchors.len();
    let arrow = |key, icon, label, target: Option<usize>| {
        let control = IconButton::new(icon)
            .variant(IconButtonVariant::Ghost)
            .label(label)
            .help(label)
            .disabled(target.is_none())
            .build(kit)
            .key(key);
        match target {
            Some(page) => {
                let boundary = page == 0 || page + 1 == total;
                page_control(control, anchors[page], boundary.then_some(page))
            }
            None => control,
        }
    };
    rune::row()
        .key("workstation-health-pagination")
        .role("group")
        .label("Health pages")
        .a11y_value(format!("{} of {total}", current + 1))
        .w_full()
        .center()
        .gap(3.0)
        .child(arrow(
            "workstation-health-previous",
            &icons::CHEVRON_LEFT,
            "Previous health page",
            current.checked_sub(1),
        ))
        .children(anchors.iter().enumerate().map(|(page, &anchor)| {
            let selected = page == current;
            let color = if selected {
                crate::theme::hex(crate::theme::MOLTEN_ACCENT)
            } else {
                kit.c.icon_muted
            };
            let control = rune::row()
                .key(health_page_key(page))
                .role("button")
                .label(format!("Health page {} of {total}", page + 1))
                .checked(selected)
                .focusable(true)
                .focus_ring(2.0, 0.0, kit.c.border_focus)
                .size(26.0, 26.0)
                .center()
                .radius(13.0)
                .hover(kit.c.layer_02)
                .child(
                    rune::el()
                        .size(7.0, 7.0)
                        .radius(3.5)
                        .fill(color)
                        .a11y_hidden(),
                );
            page_control(control, anchor, None)
        }))
        .child(arrow(
            "workstation-health-next",
            &icons::CHEVRON_RIGHT,
            "Next health page",
            (current + 1 < total).then_some(current + 1),
        ))
}

fn status_table(rows: impl IntoIterator<Item = El>, kit: &Kit, layout: CheckLayout) -> El {
    let header = matches!(layout, CheckLayout::Setup).then(|| {
        let heading = |title: &'static str| {
            rune::text(title)
                .role("columnheader")
                .font(kit.ty.text_xsmall)
                .color(kit.c.text_muted)
                .wrap()
        };
        table_cells(
            heading("Service").pl(SERVICE_LABEL_INSET),
            heading("Status"),
            heading("Action"),
        )
        .key("readiness-status-table-header")
        .role("row")
        .min_h(24.0)
    });
    let table = if let Some(width) = layout.cell_width() {
        rune::row()
            .items_start()
            .gap(HEALTH_CARD_GAP)
            .children(rows.into_iter().map(|row| {
                row.w(width)
                    .min_w(0.0)
                    .shrink()
                    .radius(6.0)
                    .border(1.0, kit.c.border_base)
                    .fill(kit.c.surface_base)
            }))
    } else {
        rune::col().gap(3.0).children(header).children(rows)
    };
    table
        .key("readiness-status-table")
        .role("table")
        .label("Service status checks")
        .w_full()
        .min_w(0.0)
}

fn table_cells(service: El, status: El, action: El) -> El {
    rune::row()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(service.grow(1.0).min_w(0.0))
        .child(status.w(STATUS_COLUMN_WIDTH))
        .child(rune::row().w(ACTION_COLUMN_WIDTH).child(action))
}

fn check_cells(service: El, status: El, action: El, layout: CheckLayout) -> El {
    if layout.cell_width().is_none() {
        return table_cells(service, status, action);
    }
    rune::row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .py(5.0)
                .child(service)
                .child(status.pl(8.0)),
        )
        .child(action)
}

fn assistant_check_row(
    state: &State,
    health: AssistantHealth,
    layout: CheckLayout,
    kit: &Kit,
) -> El {
    let service = rune::row()
        .pl(8.0)
        .py(4.0)
        .gap(6.0)
        .items_start()
        .a11y_hidden()
        .child(service_icon("assistant", &icons::ASSISTANT, kit))
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(disclosure_text("Assistant", kit))
                .children(
                    health
                        .detail()
                        .map(|detail| quiet(detail, kit).wrap_anywhere()),
                ),
        );
    let tone = health.tone();
    let status = status_tag(health.caption(), "assistant", None, tone, kit)
        .px(8.0)
        .radius(999.0)
        .fill(tone.bg().alpha(kit.c.bg_button_neutral.a))
        .a11y_hidden();
    let action =
        if state.page == Page::Workstation && !state.setup_gateway && state.can_manage_inbox_qa() {
            row_icon(&icons::SETTINGS, "Open Assistant settings")
                .on_press_tx(|state: &mut State, tx| {
                    if state.can_manage_inbox_qa() {
                        state.open_assistant_settings();
                        tx.focus("settings-section-title", tx.by_keys() || tx.focus_visible());
                    }
                })
                .build(kit)
                .key("readiness-assistant-settings")
        } else {
            rune::el().a11y_hidden()
        };
    let mut row = check_cells(service, rune::row().child(status), action, layout)
        .key("readiness-assistant-health")
        .role("row")
        .label(format!("Assistant: {}", health.caption()))
        .live_region(LiveRegion::Polite);
    if let Some(detail) = health.detail() {
        row = row.description(detail);
    }
    row
}

fn row_icon(icon: &'static rune::Icon, label: &str) -> IconButton {
    IconButton::new(icon)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .label(label)
        .help(label)
}

fn toggle_details(state: &mut State, id: ReadinessCheckId) {
    let check_id = id.as_str();
    if state.expanded_readiness.remove(&id) {
        if state.selected_readiness.as_deref() == Some(check_id) {
            state.selected_readiness = None;
        }
    } else {
        state.expanded_readiness.insert(id);
        state.selected_readiness = Some(check_id.to_owned());
        if !state.setup_gateway {
            state.workstation_status.health_anchor = Some(HealthCard::Check(id));
        }
    }
}

fn workstation_row_action(state: &State, row: &StatusCheckRow<'_>, kit: &Kit) -> Option<El> {
    let id = row.check.id;
    if state.page != Page::Workstation || state.setup_gateway {
        return None;
    }
    let registered = state.registration.context.is_some();
    let can_read_jobs = registered && state.permission(Permission::ReadWorkstationActivity);
    if id == ReadinessCheckId::ActorSearch && state.maintenance.pending_reindex.is_some() {
        return Some(
            row_icon(&icons::REFRESH, "Check actor index request")
                .disabled(state.maintenance.busy())
                .on_press(State::reconcile_actor_reindex)
                .build(kit)
                .key("workstation-check-index-request"),
        );
    }
    let active_job = match id {
        ReadinessCheckId::ActorCatalog => state
            .maintenance
            .operation_job(MaintenanceOperation::SeedActors)
            .filter(|record| {
                record
                    .detail
                    .as_ref()
                    .is_none_or(|detail| crate::backend::job_is_active(&detail.job.state))
            })
            .map(|record| record.job_id.as_str()),
        ReadinessCheckId::ActorSearch => crate::views::active_actor_reindex(state)
            .map(|job| job.id.as_str())
            .or_else(|| crate::views::queued_actor_reindex_id(state)),
        _ => None,
    };
    if let Some(job_id) = active_job.filter(|_| can_read_jobs) {
        let job_id = job_id.to_owned();
        let label = if id == ReadinessCheckId::ActorSearch {
            "View actor index job logs"
        } else {
            "View actor seed job logs"
        };
        return Some(
            row_icon(&icons::JOBS, label)
                .on_press(move |state: &mut State| {
                    if state.permission(Permission::ReadWorkstationActivity) {
                        state.open_job(&job_id);
                        if state.backend.selected_job.as_deref() == Some(job_id.as_str()) {
                            state.reveal_operational_logs();
                        }
                    }
                })
                .build(kit)
                .key(format!("readiness-job-{}", id.as_str())),
        );
    }
    match id {
        ReadinessCheckId::ActorSearch
            if row.status == CheckStatus::Ready
                && state.permission(Permission::ReadBackend)
                && state
                    .connection
                    .capabilities
                    .as_ref()
                    .is_some_and(|capabilities| capabilities.require_actor_search().is_ok()) =>
        {
            Some(
                row_icon(kit.glyph.search, "Search actors")
                    .on_press_tx(State::open_actor_search)
                    .build(kit)
                    .key("workstation-search-actors"),
            )
        }
        ReadinessCheckId::Jobs if row.status == CheckStatus::Ready && can_read_jobs => Some(
            row_icon(&icons::JOBS, "Open Jobs")
                .on_press(|state: &mut State| {
                    if state.registration.context.is_some()
                        && state.permission(Permission::ReadWorkstationActivity)
                    {
                        state.select_activity_tab(crate::logs::ActivityTab::Jobs);
                        state.navigate(Page::Jobs);
                    }
                })
                .build(kit)
                .key("readiness-open-jobs"),
        ),
        _ => None,
    }
}

fn check_action(state: &State, row: &StatusCheckRow<'_>, expanded: bool, kit: &Kit) -> El {
    if let Some(action) = workstation_row_action(state, row, kit) {
        return action;
    }
    let id = row.check.id;
    match row.primary {
        Some(ReadinessActionId::RebuildActorIndex) => row_icon(&icons::BRAIN, "Build actor index")
            .on_press(|state: &mut State| {
                state.preview_maintenance(MaintenanceOperation::ReindexActors);
            })
            .build(kit)
            .key(crate::maintenance::WORKSTATION_REINDEX_ACTION_KEY),
        Some(ReadinessActionId::SeedActors) => row_icon(actor_catalog_icon(state), "Open Actors")
            .on_press_tx(open_actors)
            .build(kit)
            .key("readiness-action-actor_catalog-SeedActors"),
        _ => {
            let label = if expanded {
                format!("Hide {} details", title(id))
            } else {
                format!("View {} details", title(id))
            };
            row_icon(kit.glyph.eye, &label)
                .expanded(expanded)
                .on_press(move |state: &mut State| toggle_details(state, id))
                .build(kit)
                .key(format!("readiness-action-{}", id.as_str()))
        }
    }
}

fn check_measurement(
    state: &State,
    row: &StatusCheckRow<'_>,
    layout: CheckLayout,
) -> Option<String> {
    if !matches!(layout, CheckLayout::Workstation { .. }) {
        return None;
    }
    match row.check.id {
        ReadinessCheckId::Datastore => state.workstation_folder_size(),
        ReadinessCheckId::ActorCatalog | ReadinessCheckId::ActorSearch
            if row.fresh
                && matches!(
                    row.check.state,
                    ReadinessState::Ready
                        | ReadinessState::NotReady
                        | ReadinessState::Running
                        | ReadinessState::Degraded
                )
                && state.permission(Permission::ReadBackend)
                && startup_checks::scoped_readiness(state).is_some() =>
        {
            row.check.record_count.map(|count| {
                let kind = if row.check.id == ReadinessCheckId::ActorSearch {
                    "indexed"
                } else {
                    "actor"
                };
                let unit = if count == 1 { "record" } else { "records" };
                format!("{count} {kind} {unit}")
            })
        }
        _ => None,
    }
}

fn check_row(
    state: &State,
    row: StatusCheckRow<'_>,
    layout: CheckLayout,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let check = row.check;
    let status = row.status;
    let primary = row.primary;
    let id = check.id;
    let check_id = id.as_str();
    let expanded = state.expanded_readiness.contains(&id);
    let name = title(id);
    let observed = !check.observed_at.is_empty() || !check.reason_code.is_empty();
    let stale_reason = (!row.fresh)
        .then(|| format!("{name} observation unsynced. Open details for the last observation."));
    let mut label = format!("{name}: {}", status.label());
    let service_text = if let Some(measurement) = check_measurement(state, &row, layout) {
        let _ = write!(label, " · ");
        if id == ReadinessCheckId::Datastore {
            let _ = write!(label, "Selected folder size ");
        }
        let _ = write!(label, "{measurement}");
        rune::col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(disclosure_text(name, kit))
            .child(
                rune::text(measurement)
                    .key(format!("readiness-measurement-{check_id}"))
                    .font(kit.ty.text_xsmall)
                    .color(kit.c.text_muted)
                    .wrap()
                    .a11y_hidden(),
            )
    } else {
        disclosure_text(name, kit)
    };
    let mut service = disclosure_trigger(check_trigger_key(id), label, expanded, kit)
        .child(service_icon(check_id, check_icon(id), kit))
        .child(service_text)
        .child(chevron(expanded, kit))
        .on_press(move |state: &mut State| toggle_details(state, id));
    if let Some(description) = &stale_reason {
        service = service.description(description.clone());
    }

    let tone = if stale_reason.is_some() {
        StatusTone::Neutral
    } else {
        status.tone()
    };
    let status_cell = rune::row()
        .key(format!("readiness-status-cell-{check_id}"))
        .center_y()
        .gap(5.0)
        .child(
            status_tag(
                if status == CheckStatus::Unknown
                    && matches!(layout, CheckLayout::Workstation { .. })
                {
                    "—"
                } else {
                    status.label()
                },
                check_id,
                Some(status.glyph()),
                tone,
                kit,
            )
            .label(status.label()),
        )
        .children(stale_reason.map(|description| {
            unsynced_glyph(&format!("readiness-unsynced-{check_id}"), description, kit)
                .a11y_hidden()
        }));
    let action = check_action(state, &row, expanded, kit);
    let mut row = rune::col()
        .key(format!("readiness-{check_id}"))
        .role("row")
        .w_full()
        .min_w(0.0)
        .child(check_cells(service, status_cell, action, layout));
    if expanded {
        let mut detail = rune::col()
            .key(format!("readiness-details-{check_id}"))
            .role("region")
            .label(format!("{name} details"))
            .w_full()
            .min_w(0.0)
            .px(8.0)
            .pb(6.0)
            .gap(4.0)
            .children((!check.explanation.is_empty()).then(|| line(check.explanation.clone(), kit)))
            .children(observed.then(|| {
                quiet(
                    format!("Observed {} · {}", check.observed_at, check.reason_code),
                    kit,
                )
            }));
        if !observed
            && check.explanation.is_empty()
            && check.job_ids.is_empty()
            && check.artifact_ids.is_empty()
            && check.actions.is_empty()
        {
            detail = detail.child(quiet("No additional details were reported.", kit));
        }
        if status == CheckStatus::BackgroundIndexing {
            detail = detail.child(quiet(ACTOR_INDEX_CATCH_UP, kit));
        }
        if id == ReadinessCheckId::ActorSearch && !state.setup_gateway {
            detail = detail
                .children(crate::backend_views::actor_index_receipt_banner(
                    state,
                    preferences,
                    kit,
                ))
                .children(crate::backend_views::unresolved_actor_reindex_banner(
                    state,
                    preferences,
                    kit,
                ));
        }
        if !check.job_ids.is_empty() {
            detail = detail.child(quiet(format!("Jobs: {}", check.job_ids.join(", ")), kit));
        }
        if !check.artifact_ids.is_empty() {
            detail = detail.child(quiet(
                format!("Serving refs: {}", check.artifact_ids.join(", ")),
                kit,
            ));
        }
        for action in check
            .actions
            .iter()
            .filter(|action| Some(action.id) != primary)
        {
            let disabled_operation = maintenance_action(action.id)
                .filter(|_| !action.allowed || !state.permission(action.permission));
            if let Some((operation, _)) = disabled_operation {
                detail = detail.children(
                    state
                        .maintenance_disabled_reason(operation)
                        .or_else(|| action.disabled_reason.clone())
                        .map(|reason| quiet(reason, kit)),
                );
            } else if let Some((button, reason)) =
                maintenance_button(state, preferences, kit, check.id, action.id)
            {
                detail = detail
                    .child(button)
                    .children(reason.map(|reason| quiet(reason, kit)));
            }
        }
        row = row.child(detail);
    }
    row
}

fn service_icon(id: &str, icon: &'static Icon, kit: &Kit) -> El {
    rune::icon(icon, SERVICE_ICON_SIZE)
        .key(format!("readiness-service-icon-{id}"))
        .color(kit.c.icon_muted)
        .a11y_hidden()
}

fn status_tag(
    label: &'static str,
    check_id: &str,
    glyph: Option<&'static rune::Icon>,
    tone: StatusTone,
    kit: &Kit,
) -> El {
    rune::row()
        .key(format!("readiness-status-{check_id}"))
        .role("status")
        .label(label)
        .center_y()
        .gap(5.0)
        .h(22.0)
        .px(7.0)
        .radius(11.0)
        .fill(tone.bg())
        .children(glyph.map(|glyph| {
            rune::icon(glyph, 12.0)
                .key(format!("readiness-icon-{check_id}"))
                .color(tone.fg())
                .a11y_hidden()
        }))
        .child(
            rune::text(label)
                .font(kit.ty.text_xsmall)
                .color(tone.fg())
                .a11y_hidden(),
        )
}

fn disclosure_trigger(key: impl Into<String>, label: String, expanded: bool, kit: &Kit) -> El {
    rune::row()
        .key(key)
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .focus_ring(2.0, 0.0, kit.c.border_focus)
        .radius(6.0)
        .hover(kit.c.layer_02)
        .w_full()
        .min_w(0.0)
        .min_h(32.0)
        .px(8.0)
        .py(4.0)
        .gap(6.0)
        .center_y()
}

fn disclosure_text(text: impl Into<String>, kit: &Kit) -> El {
    rune::text(text.into())
        .font(kit.ty.text_small_medium)
        .color(kit.c.std_text)
        .grow(1.0)
        .min_w(0.0)
        .wrap()
        .a11y_hidden()
}

fn chevron(expanded: bool, kit: &Kit) -> El {
    rune::icon(
        if expanded {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON_RIGHT
        },
        14.0,
    )
    .color(kit.c.icon_weaker)
    .a11y_hidden()
}

fn refresh_button(key: &str, state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Refresh checks")
        .key(key)
        .icon(&icons::REFRESH)
        .finish(MetalFinish::Gunmetal)
        .busy(state.readiness_pending())
        .disabled(state.readiness_pending())
        .on_press(|state: &mut State| state.refresh_readiness())
        .build(kit, preferences, None)
}

/// Keep the highest-priority observed blocker and a safe next action visible during setup.
pub(crate) fn setup_primary_issue(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if matches!(state.readiness, Load::Failed(_)) {
        return Some(
            rune::row()
                .key("readiness-critical")
                .w_full()
                .flex_wrap()
                .center_y()
                .gap(6.0)
                .child(line("Status checks unavailable", kit))
                .child(refresh_button(
                    "readiness-critical-action",
                    state,
                    preferences,
                    kit,
                )),
        );
    }
    let Load::Ready(readiness) = &state.readiness else {
        return None;
    };
    let (check, status) = status_checks(state, readiness)
        .filter(|check| check.id != ReadinessCheckId::Registration)
        .filter_map(|check| {
            if !state.readiness_check_fresh(check) {
                return None;
            }
            let status = CheckStatus::of(check, true);
            status.is_blocker().then_some((check, status))
        })
        .min_by_key(|(check, status)| (status.rank(), check.id))?;
    let id = check.id;
    let button = admitted_action(state, check)
        .and_then(|action| maintenance_button(state, preferences, kit, id, action))
        .map(|(button, _)| button.key("readiness-critical-action"))
        .unwrap_or_else(|| {
            if status == CheckStatus::Failed || status == CheckStatus::Unavailable {
                return refresh_button("readiness-critical-action", state, preferences, kit);
            }
            ActionButton::new("Inspect check")
                .key("readiness-critical-action")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(move |state: &mut State, tx| state.reveal_readiness_check(id, tx))
                .build(kit, preferences, None)
        });
    Some(
        rune::row()
            .key("readiness-critical")
            .w_full()
            .flex_wrap()
            .center_y()
            .gap(6.0)
            .child(status_icon(status, "status".to_owned()))
            .child(line(format!("{} · {}", title(id), status.label()), kit))
            .child(button),
    )
}

fn maintenance_action(action: ReadinessActionId) -> Option<(MaintenanceOperation, &'static str)> {
    Some(match action {
        ReadinessActionId::SeedActors => (MaintenanceOperation::SeedActors, "Open Actors"),
        ReadinessActionId::RebuildActorIndex => {
            (MaintenanceOperation::ReindexActors, "Build actor index")
        }
        _ => return None,
    })
}

fn admitted_action(state: &State, check: &ReadinessCheck) -> Option<ReadinessActionId> {
    check
        .actions
        .iter()
        .filter(|action| action.allowed && state.permission(action.permission))
        .find_map(|action| {
            let (operation, _) = maintenance_action(action.id)?;
            state
                .maintenance_disabled_reason(operation)
                .is_none()
                .then_some(action.id)
        })
}

fn maintenance_button(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
    check: ReadinessCheckId,
    action: ReadinessActionId,
) -> Option<(El, Option<String>)> {
    let (operation, caption) = maintenance_action(action)?;
    let reason = state.maintenance_disabled_reason(operation);
    let button = ActionButton::new(caption)
        .key(format!("readiness-action-{}-{action:?}", check.as_str()))
        .finish(MetalFinish::Gunmetal)
        .disabled(reason.is_some())
        .on_press_tx(move |state: &mut State, tx| match operation {
            MaintenanceOperation::SeedActors => open_actors(state, tx),
            MaintenanceOperation::ReindexActors => state.preview_maintenance(operation),
            _ => {}
        })
        .build(
            kit,
            preferences,
            (!preferences.matte()).then_some(&state.pointer_offset),
        );
    Some((button, reason))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CheckStatus {
    Failed,
    NeedsData,
    NotReady,
    Degraded,
    Unavailable,
    Checking,
    BackgroundIndexing,
    Unknown,
    RememberedReady,
    Ready,
}

impl CheckStatus {
    fn of(check: &ReadinessCheck, fresh: bool) -> Self {
        match check.state {
            ReadinessState::Ready if fresh => Self::Ready,
            ReadinessState::Ready => Self::RememberedReady,
            ReadinessState::NotReady if check.reason_code == "process_not_ready" => Self::Failed,
            ReadinessState::NotReady if check.id == ReadinessCheckId::ActorCatalog => {
                Self::NeedsData
            }
            ReadinessState::NotReady => Self::NotReady,
            ReadinessState::Degraded => Self::Degraded,
            ReadinessState::Running => Self::Checking,
            ReadinessState::Unavailable => Self::Unavailable,
            _ => Self::Unknown,
        }
    }

    fn is_blocker(self) -> bool {
        matches!(
            self,
            Self::Failed | Self::NeedsData | Self::NotReady | Self::Degraded | Self::Unavailable
        )
    }

    fn label(self) -> &'static str {
        match self {
            Self::Failed => "Failed",
            Self::NeedsData => "Needs data",
            Self::NotReady => "Not ready",
            Self::Degraded => "Degraded",
            Self::Unavailable => "Unavailable",
            Self::Checking => "Checking",
            Self::BackgroundIndexing => "Background indexing",
            Self::Unknown => "Unknown",
            Self::RememberedReady => "Last ready",
            Self::Ready => "Ready",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Failed => 0,
            Self::NeedsData | Self::NotReady | Self::Degraded => 1,
            Self::Unavailable => 2,
            Self::Checking | Self::BackgroundIndexing => 3,
            Self::Unknown | Self::RememberedReady => 4,
            Self::Ready => 5,
        }
    }

    fn tone(self) -> StatusTone {
        match self {
            Self::Failed => StatusTone::Err,
            Self::NeedsData | Self::NotReady | Self::Degraded => StatusTone::Warn,
            Self::Checking | Self::BackgroundIndexing => StatusTone::Neutral,
            Self::Ready => StatusTone::Ok,
            Self::Unavailable | Self::Unknown | Self::RememberedReady => StatusTone::Neutral,
        }
    }
    fn glyph(self) -> &'static rune::Icon {
        match self {
            Self::Failed => &glyphs::CLOSE,
            Self::NeedsData | Self::NotReady | Self::Degraded => &icons::ALERT,
            Self::Checking | Self::BackgroundIndexing => &icons::JOBS,
            Self::Ready => &glyphs::CHECK,
            Self::Unavailable | Self::Unknown | Self::RememberedReady => &glyphs::DASH,
        }
    }
}

fn status_icon(status: CheckStatus, key: String) -> El {
    rune::icon(status.glyph(), 14.0)
        .key(key)
        .color(status.tone().fg())
        .a11y_hidden()
}

pub(crate) fn title(check: ReadinessCheckId) -> &'static str {
    match check {
        ReadinessCheckId::Gateway => "Gateway",
        ReadinessCheckId::Datastore => "Datastore",
        ReadinessCheckId::Jobs => "Jobs",
        ReadinessCheckId::Brain => "Brain",
        ReadinessCheckId::Control => "Backend control",
        ReadinessCheckId::Nlp => "Language service",
        ReadinessCheckId::Classifier => "Classifier",
        ReadinessCheckId::Registration => "Registration",
        ReadinessCheckId::ActorCatalog => "Actor catalog",
        ReadinessCheckId::ActorSearch => "Actor search",
        ReadinessCheckId::ClassifierInference => "Atlas BERT inference",
        ReadinessCheckId::ClassifierTraining => "Classifier training",
        _ => "Backend check",
    }
}

fn check_icon(check: ReadinessCheckId) -> &'static Icon {
    match check {
        ReadinessCheckId::Gateway => &icons::SERVER,
        ReadinessCheckId::Datastore => &icons::DATA,
        ReadinessCheckId::Jobs => &icons::JOBS,
        ReadinessCheckId::Brain => &icons::BRAIN,
        ReadinessCheckId::Control => &icons::SETTINGS,
        ReadinessCheckId::Nlp => &glyphs::FILE_TEXT,
        ReadinessCheckId::Classifier => &icons::MODELS,
        ReadinessCheckId::Registration => &icons::SHIELD_CHECK,
        ReadinessCheckId::ActorCatalog => &icons::ROLES,
        ReadinessCheckId::ActorSearch => &glyphs::SEARCH,
        ReadinessCheckId::ClassifierInference => &icons::CPU,
        ReadinessCheckId::ClassifierTraining => &icons::THINKING,
        _ => &icons::WORKSTATION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::chat::QaPhase;
    use fleetworks_contracts::chat::QaSettings;
    use fleetworks_contracts::chat::INBOX_QA_V2_FEATURE;
    use fleetworks_contracts::connect::RegistrationReceipt;
    use fleetworks_contracts::readiness::ReadinessAction;
    use fleetworks_workstation::native::BackendKind;

    const OBSERVED: &str = "2026-12-01T00:00:00Z";

    fn state_with_checks(mut checks: Vec<ReadinessCheck>) -> State {
        let mut state = crate::tests::registered_fixture();
        let context = state.registration.context.as_ref().unwrap();
        for check in &mut checks {
            check.fresh_for_ms = 1000;
        }
        let receipt = RegistrationReceipt::new(
            context.deployment_id.clone(),
            context.workstation_id.clone(),
            context.registration_id.clone(),
            None,
            context.registration_revision,
        );
        let mut readiness =
            WorkstationReadiness::new(context.deployment_id.clone(), OBSERVED.into(), checks);
        readiness.registration = Some(receipt);
        state.readiness = Load::Ready(readiness);
        state.readiness_received_at = Some(0.0);
        state
    }

    #[test]
    fn connect_health_uses_current_checks_and_includes_enabled_assistant() {
        let mut state = state_with_checks(vec![ReadinessCheck::new(
            ReadinessCheckId::Gateway,
            ReadinessState::Ready,
            "ready".into(),
            String::new(),
            OBSERVED.into(),
        )]);
        state.backend_kind = BackendKind::Local;
        assert_eq!(
            connect_health(&state),
            ("Workstation ready", StatusTone::Ok)
        );
        let mut starting = QaSettings::new(true, QaPhase::Starting, 1, 1, true);
        starting.availability_reason = Some(QaAvailabilityReason::PackMissing);
        state.seed_inbox_qa_fixture(starting, None);
        assert_eq!(
            connect_health(&state),
            ("Checking Assistant", StatusTone::Info)
        );
        let mut failed = QaSettings::new(true, QaPhase::Unavailable, 2, 1, true);
        failed.availability_reason = Some(QaAvailabilityReason::PackInvalid);
        state.seed_inbox_qa_fixture(failed, None);
        assert_eq!(
            connect_health(&state),
            ("Assistant health check failed", StatusTone::Err)
        );
        assert_eq!(
            workstation_health(&state),
            ("Workstation ready", StatusTone::Ok)
        );

        let mut blocked = QaSettings::new(true, QaPhase::Unavailable, 3, 2, true);
        blocked.availability_reason = Some(QaAvailabilityReason::SandboxUnsupported);
        state.seed_inbox_qa_fixture(blocked, None);
        assert_eq!(
            connect_health(&state),
            ("Assistant sandbox unavailable", StatusTone::Err)
        );

        let mut off = QaSettings::new(false, QaPhase::Off, 4, 3, true);
        off.availability_reason = Some(QaAvailabilityReason::PackMissing);
        state.seed_inbox_qa_fixture(off, None);
        state.clock = 2.0;
        assert_eq!(
            connect_health(&state),
            ("Checks unresolved", StatusTone::Neutral)
        );
        if let Load::Ready(readiness) = &mut state.readiness {
            readiness.registration = None;
        }
        assert_eq!(
            connect_health(&state),
            ("Health checks unsynced", StatusTone::Warn)
        );
        state.readiness = Load::Loading;
        assert_eq!(
            connect_health(&state),
            ("Checking health", StatusTone::Info)
        );
    }

    #[test]
    fn connect_health_follows_running_and_ready_checks() {
        let mut state = state_with_checks(vec![
            ReadinessCheck::new(
                ReadinessCheckId::Gateway,
                ReadinessState::Ready,
                "ready".into(),
                String::new(),
                OBSERVED.into(),
            ),
            ReadinessCheck::new(
                ReadinessCheckId::ActorSearch,
                ReadinessState::Running,
                "index_building".into(),
                String::new(),
                OBSERVED.into(),
            ),
        ]);
        assert_eq!(
            connect_health(&state),
            ("Checks in progress", StatusTone::Info)
        );

        let Load::Ready(readiness) = &mut state.readiness else {
            panic!("expected workstation readiness");
        };
        readiness.checks[1].state = ReadinessState::Ready;
        assert_eq!(
            connect_health(&state),
            ("Workstation ready", StatusTone::Ok)
        );
    }

    #[test]
    fn health_cards_show_actor_counts_only_for_current_authorized_observations() {
        const CATALOG: &str = "readiness-measurement-actor_catalog";
        const SEARCH: &str = "readiness-measurement-actor_search";
        let mut catalog = ReadinessCheck::new(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::Ready,
            "database_seeded".into(),
            String::new(),
            OBSERVED.into(),
        );
        catalog.record_count = Some(12);
        let mut search = ReadinessCheck::new(
            ReadinessCheckId::ActorSearch,
            ReadinessState::Running,
            "index_catching_up".into(),
            String::new(),
            OBSERVED.into(),
        );
        search.record_count = Some(0);
        let mut state = state_with_checks(vec![catalog, search]);
        state.workstation_status_checks_open = true;
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);

        assert!(runtime.find(CATALOG).is_some());
        assert!(runtime.find(SEARCH).is_some());
        for (id, measurement) in [
            (ReadinessCheckId::ActorCatalog, "12 actor records"),
            (ReadinessCheckId::ActorSearch, "0 indexed records"),
        ] {
            let key = check_trigger_key(id);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key.as_str())
                    && element
                        .label
                        .as_deref()
                        .is_some_and(|label| label.ends_with(measurement))
            }));
        }

        runtime.update(|state, _| {
            let Load::Ready(readiness) = &mut state.readiness else {
                panic!("expected workstation readiness");
            };
            readiness.checks[1].record_count = None;
        });
        runtime.frame(0.05);
        assert!(runtime.find(CATALOG).is_some());
        assert!(runtime.find(SEARCH).is_none());

        runtime.update(|state, _| state.readiness_received_at = None);
        runtime.frame(0.05);
        assert!(runtime.find(CATALOG).is_none());
        assert!(runtime.find("readiness-unsynced-actor_catalog").is_some());

        runtime.update(|state, _| {
            state.readiness_received_at = Some(state.clock);
            state
                .connection
                .capabilities
                .as_mut()
                .expect("registered capabilities")
                .permissions
                .retain(|permission| *permission != Permission::ReadBackend);
        });
        runtime.frame(0.05);
        assert!(runtime.find("readiness-trigger-actor_catalog").is_some());
        assert!(runtime.find(CATALOG).is_none());
    }

    #[test]
    fn today_health_pages_are_one_row_and_show_failures_first() {
        use ReadinessCheckId as Check;
        use ReadinessState as Status;

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = state_with_checks(
                [
                    (Check::Gateway, Status::Ready, "ready"),
                    (Check::ActorCatalog, Status::NotReady, "catalog_empty"),
                    (Check::ActorSearch, Status::Running, "index_building"),
                    (Check::Brain, Status::Ready, "ready"),
                    (Check::Control, Status::Ready, "ready"),
                    (Check::Datastore, Status::NotReady, "process_not_ready"),
                ]
                .into_iter()
                .map(|(id, status, reason)| {
                    ReadinessCheck::new(id, status, reason.into(), String::new(), OBSERVED.into())
                })
                .collect(),
            );
            state.backend_kind = BackendKind::Local;
            let mut assistant = QaSettings::new(true, QaPhase::Unavailable, 1, 1, true);
            assistant.availability_reason = Some(QaAvailabilityReason::PackInvalid);
            state.seed_inbox_qa_fixture(assistant, None);
            let mut runtime =
                rune::Runtime::new(state, crate::app::view, size, rune::Env::new(true, 1.0));
            runtime.set_system_reduced_motion(true);
            runtime.update(|state, tx| state.expand_today_health(tx));
            runtime.frame(0.0);
            runtime.frame(0.05);

            let elements = runtime.elements();
            let cards: Vec<_> = elements
                .iter()
                .filter(|el| {
                    !el.exiting && el.role == "row" && el.path.contains("readiness-status-table")
                })
                .collect();
            assert!(cards.len() >= 2);
            assert_eq!(cards[0].key.as_deref(), Some("readiness-assistant-health"));
            assert_eq!(cards[1].key.as_deref(), Some("readiness-datastore"));
            assert!(cards.windows(2).all(|pair| {
                (pair[0].rect[1] - pair[1].rect[1]).abs() < 1.0 && pair[0].rect[0] < pair[1].rect[0]
            }));
            assert!(cards
                .iter()
                .all(|card| card.rect[0] + card.rect[2] <= size.0));

            let second_page = health_page_key(1);
            runtime.update(|_, tx| tx.scroll_into_view(second_page.clone()));
            runtime.frame(0.08);
            let (x, y) = runtime.find(&second_page).expect("health page selector");
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.1);
            assert!(runtime.find("readiness-assistant-health").is_none());
            assert!(runtime.state.workstation_status.health_anchor.is_some());
        }
    }

    #[test]
    fn health_disclosure_collapses_on_a_fresh_all_ready_transition() {
        const TRIGGER: &str = "today-health-details";
        const GATEWAY: &str = "readiness-trigger-gateway";
        let mut state = state_with_checks(vec![ReadinessCheck::new(
            ReadinessCheckId::Gateway,
            ReadinessState::Ready,
            "ready".into(),
            String::new(),
            OBSERVED.into(),
        )]);
        state.backend_kind = BackendKind::Local;
        state
            .connection
            .capabilities
            .as_mut()
            .unwrap()
            .features
            .push(INBOX_QA_V2_FEATURE.into());
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        runtime.poll = crate::app::spec().poll;
        runtime.set_system_reduced_motion(true);
        runtime.update(|state, tx| state.expand_today_health(tx));
        let assert_health =
            |runtime: &mut rune::Runtime<State>, summary, tone: StatusTone, open| {
                runtime.settle_all();
                runtime.frame(0.0);
                let elements = runtime.elements();
                let header = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some(TRIGGER))
                    .expect("Health disclosure");
                assert_eq!(
                    header.label.as_deref(),
                    Some(if open {
                        "Hide checks"
                    } else {
                        "Health details"
                    })
                );
                let card = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some("workstation-health-card"))
                    .expect("Health card");
                assert_eq!(card.label.as_deref(), Some(summary));
                let dot = elements
                    .iter()
                    .find(|el| el.key.as_deref() == Some("workstation-health-dot"))
                    .expect("Health status dot");
                assert_eq!(dot.fill, tone.fg());
                assert_eq!(runtime.find(GATEWAY).is_some(), open);
            };
        runtime.frame(0.0);
        assert_health(
            &mut runtime,
            "Health · Checking Assistant",
            StatusTone::Info,
            true,
        );

        runtime.update(|state, tx| {
            state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Starting, 1, 1, true), None);
            tx.focus(GATEWAY, true);
        });
        runtime.frame(0.05);
        assert_health(
            &mut runtime,
            "Health · Checking Assistant",
            StatusTone::Info,
            true,
        );
        assert!(runtime.find("readiness-assistant-health").is_some());
        assert!(runtime.find("readiness-service-icon-assistant").is_some());
        assert!(runtime
            .elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some(GATEWAY)));

        runtime.update(|state, _| {
            state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 2, 1, true), None);
        });
        runtime.frame(0.05);
        assert_health(
            &mut runtime,
            "Health · Workstation ready",
            StatusTone::Ok,
            false,
        );
        assert!(runtime
            .elements()
            .iter()
            .any(|el| el.focused && el.path.ends_with(TRIGGER)));

        runtime.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: rune::Mods::default(),
        });
        runtime.frame(0.05);
        assert_health(
            &mut runtime,
            "Health · Workstation ready",
            StatusTone::Ok,
            true,
        );
        runtime.update(|state, _| state.readiness_received_at = Some(state.clock));
        runtime.frame(0.05);
        assert_health(
            &mut runtime,
            "Health · Workstation ready",
            StatusTone::Ok,
            true,
        );

        runtime.update(|state, _| state.readiness_received_at = None);
        runtime.frame(0.05);
        assert_health(
            &mut runtime,
            "Health · Checks unresolved",
            StatusTone::Neutral,
            true,
        );
        runtime.update(|state, _| state.readiness_received_at = Some(state.clock));
        runtime.frame(0.05);
        assert_health(
            &mut runtime,
            "Health · Workstation ready",
            StatusTone::Ok,
            false,
        );

        runtime.update(|state, _| state.readiness_received_at = None);
        runtime.frame(0.05);
        runtime.update(|state, tx| {
            state.readiness_received_at = Some(state.clock);
            state.reveal_readiness_check(ReadinessCheckId::Gateway, tx);
        });
        runtime.frame(0.05);
        assert_health(
            &mut runtime,
            "Health · Workstation ready",
            StatusTone::Ok,
            true,
        );
        assert!(runtime.find("readiness-details-gateway").is_some());
    }

    #[test]
    fn connect_seed_action_uses_fresh_needs_data_and_existing_admission() {
        let mut catalog = ReadinessCheck::new(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::NotReady,
            "database_catalog_empty".into(),
            String::new(),
            OBSERVED.into(),
        );
        catalog.actions.push(ReadinessAction::new(
            ReadinessActionId::SeedActors,
            Permission::MaintainBackend,
            true,
        ));
        let mut state = state_with_checks(vec![catalog]);
        state.backend.profile = Load::Ready(crate::backend::ProfileSnapshot {
            configuration_revision: 1,
            configuration_format: 1,
            accounts: Vec::new(),
            tool_credentials: Vec::new(),
            setup_required: false,
            portable_schema_version: 4,
        });
        assert!(actor_catalog_needs_data(&state));
        assert!(can_seed_actor_catalog(&state));
        state
            .connection
            .capabilities
            .as_mut()
            .unwrap()
            .permissions
            .retain(|permission| *permission != Permission::MaintainBackend);
        assert!(actor_catalog_needs_data(&state));
        assert!(!can_seed_actor_catalog(&state));
        state.clock = 2.0;
        assert!(!actor_catalog_needs_data(&state));
    }
}
