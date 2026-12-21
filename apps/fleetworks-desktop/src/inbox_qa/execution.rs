//! Assistant execution markers and inline recovery for the shared transcript.

use chrono::DateTime;
use chrono::Utc;
use fleetworks_contracts::chat::QaPhase;
use fleetworks_contracts::chat::QaTurn;
use fleetworks_contracts::chat::QaTurnLimitation;
use fleetworks_contracts::chat::QaTurnStage;
use fleetworks_contracts::chat::QaTurnState;
use rune::Align;
use rune::El;
use rune::LiveRegion;
use rune_kit::Kit;

use super::Pending;
use super::QaStatus;
use crate::accessibility::ViewPreferences;
use crate::theme;
use crate::theme::StatusTone;
use crate::State;

pub(super) const EXECUTION: &str = "inbox-qa-execution";
const STATUS: &str = "inbox-qa-execution-status";
const ISSUE: &str = "inbox-qa-execution-issue";
const ISSUE_BODY: &str = "inbox-qa-execution-issue-description";
const PHASES: [Phase; 3] = [Phase::Queued, Phase::Thinking, Phase::Writing];

/// Metadata from an accepted turn observation. Transcript and evidence text stay in the Inbox.
#[derive(Clone)]
pub(crate) struct AssistantLifecycle {
    pub(crate) turn_id: String,
    pub(crate) cursor: u64,
    pub(crate) state: QaTurnState,
    pub(crate) stage: Option<QaTurnStage>,
    pub(crate) observed_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Phase {
    Queued,
    Thinking,
    Writing,
}

impl Phase {
    fn from_observation(state: QaTurnState, stage: Option<QaTurnStage>) -> Option<Self> {
        match (state, stage) {
            (QaTurnState::Queued, _) | (QaTurnState::Running, Some(QaTurnStage::Working)) => {
                Some(Self::Queued)
            }
            (QaTurnState::Running, Some(QaTurnStage::Thinking)) => Some(Self::Thinking),
            (QaTurnState::Running, Some(QaTurnStage::Writing)) => Some(Self::Writing),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Thinking => "Thinking",
            Self::Writing => "Writing",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Queued => "Waiting for the backend to start.",
            Self::Thinking => "Preparing a response from workstation evidence.",
            Self::Writing => "Drafting a reply from the provided context.",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Queued => "inbox-qa-phase-queued",
            Self::Thinking => "inbox-qa-phase-thinking",
            Self::Writing => "inbox-qa-phase-writing",
        }
    }
}

/// Milestones observed within the latest adopted turn and its binding.
#[derive(Default)]
pub(super) struct ObservedPhases {
    cursor: Option<u64>,
    last: Option<Phase>,
    completed: [bool; PHASES.len()],
}

impl ObservedPhases {
    pub(super) fn observe(
        &mut self,
        cursor: u64,
        state: QaTurnState,
        stage: Option<QaTurnStage>,
    ) -> bool {
        if self.cursor.is_some_and(|previous| cursor <= previous) {
            return false;
        }
        self.cursor = Some(cursor);
        if let Some(next) = Phase::from_observation(state, stage) {
            if let Some(previous) = self.last.filter(|&previous| previous < next) {
                self.completed[previous as usize] = true;
            }
            self.last = Some(next);
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Marker {
    Current,
    Complete,
    LastObserved,
    Pending,
    Unobserved,
}

impl Marker {
    fn caption(self, phase: Phase) -> &'static str {
        match self {
            Self::Current => "In progress",
            Self::Complete if phase == Phase::Queued => "Request accepted",
            Self::Complete => "Completed",
            Self::LastObserved => "Last observed",
            Self::Pending => "Pending",
            Self::Unobserved => "Unobserved",
        }
    }

    fn tone(self) -> StatusTone {
        match self {
            Self::Current => StatusTone::Info,
            Self::Complete => StatusTone::Ok,
            Self::LastObserved => StatusTone::Accent,
            Self::Pending | Self::Unobserved => StatusTone::Neutral,
        }
    }
}

fn phase_marker(phase: Phase, marker: Marker, kit: &Kit) -> El {
    let caption = marker.caption(phase);
    let color = marker.tone().fg();
    let dot = rune::row()
        .size(13.0, 13.0)
        .radius(7.0)
        .center()
        .border(1.0, color)
        .fill(if matches!(marker, Marker::Complete | Marker::Current) {
            color
        } else {
            rune::Color::TRANSPARENT
        })
        .children(
            (marker == Marker::Complete)
                .then(|| rune::icon(kit.glyph.check, 9.0).color(theme::hex(theme::SURFACE))),
        );
    let connector = rune::el().w(1.0).grow(1.0).fill(kit.c.border_weak);
    rune::row()
        .key(phase.key())
        .role("group")
        .label(format!("{}, {caption}", phase.label()))
        .min_h(19.0)
        .gap(7.0)
        .child(
            rune::col()
                .w(15.0)
                .center_y()
                .a11y_hidden()
                .child(dot)
                .children((phase != Phase::Writing).then_some(connector)),
        )
        .child(
            rune::text(phase.label())
                .font(kit.ty.small_medium)
                .color(if marker == Marker::Current {
                    color
                } else {
                    kit.c.std_text
                })
                .a11y_hidden(),
        )
        .children((marker == Marker::LastObserved).then(|| {
            rune::text(caption)
                .font(kit.ty.text_xsmall)
                .color(color)
                .a11y_hidden()
        }))
}

fn centered_text(text: &str, kit: &Kit) -> El {
    super::hint(text, kit).align(Align::Center)
}

fn timeline(state: &State, pending: Option<&Pending>, turn: Option<&QaTurn>, kit: &Kit) -> El {
    let current = turn.and_then(|turn| Phase::from_observation(turn.state, turn.stage));
    let observed = turn
        .zip(state.inbox_qa.latest.as_ref())
        .filter(|(turn, latest)| turn.turn_id == latest.turn_id && turn.thread == latest.thread)
        .map(|_| &state.inbox_qa.execution);
    let last = turn
        .filter(|turn| turn.state.is_terminal())
        .and_then(|_| observed.and_then(|observed| observed.last));
    let phase_status = if pending.is_some() {
        Some((
            "Queued for admission",
            "Waiting for the backend to accept this question.",
        ))
    } else if let Some(phase) = current {
        Some((phase.label(), phase.description()))
    } else if turn.is_some_and(|turn| super::active(turn.state)) {
        Some(("Working · Phase unavailable", "Working · Phase unavailable"))
    } else if last.is_none() {
        Some(("Phase unavailable", "Phase unavailable"))
    } else {
        None
    };
    // Empty phase markers can push Retry below the compact drawer. Retain
    // the explicit unavailable status and any actual execution history.
    let show_markers = pending.is_some()
        || !turn.is_some_and(|turn| turn.state.is_terminal())
        || last.is_some()
        || observed.is_some_and(|history| history.completed.iter().any(|done| *done));
    let markers = PHASES.map(|phase| {
        let marker = if Some(phase) == current {
            Marker::Current
        } else if Some(phase) == last {
            Marker::LastObserved
        } else if observed.is_some_and(|observed| observed.completed[phase as usize]) {
            Marker::Complete
        } else if pending.is_some() || current.is_some_and(|current| phase > current) {
            Marker::Pending
        } else {
            Marker::Unobserved
        };
        phase_marker(phase, marker, kit)
    });
    rune::col()
        .w_full()
        .center_y()
        .gap(4.0)
        .children(show_markers.then(|| {
            rune::col()
                .key("inbox-qa-phase-markers")
                .role("group")
                .label("Reply phases")
                .min_w(130.0)
                .children(markers)
        }))
        .children(phase_status.map(|(name, description)| {
            let label = if name == description {
                name.to_owned()
            } else {
                format!("{name}. {description}")
            };
            centered_text(description, kit)
                .key(STATUS)
                .role("status")
                .label(label)
                .live_region(LiveRegion::Polite)
        }))
}

pub(super) fn inline_issue(
    heading: &str,
    description: &str,
    tone: StatusTone,
    actions: Vec<El>,
    kit: &Kit,
) -> El {
    rune::col()
        .key(ISSUE)
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(4.0)
        .child(
            centered_text(heading, kit)
                .font(kit.ty.small_medium)
                .color(tone.fg())
                .role("heading"),
        )
        .child(
            centered_text(description, kit)
                .key(ISSUE_BODY)
                .role("status")
                .live_region(LiveRegion::Polite),
        )
        .children((!actions.is_empty()).then(|| {
            rune::row()
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .justify_center()
                .gap(5.0)
                .children(actions)
        }))
}

fn terminal_issue(turn: &QaTurn) -> Option<(&'static str, &'static str, StatusTone)> {
    Some(match turn.state {
        QaTurnState::InsufficientContext => match turn.limitation {
            Some(QaTurnLimitation::CapabilityUnavailable) => (
                "Model capability unavailable",
                "The selected Assistant model cannot answer this question.",
                StatusTone::Warn,
            ),
            Some(QaTurnLimitation::QuestionTooLong) => (
                "Question exceeds the model context window",
                "Shorten the question and send it again.",
                StatusTone::Warn,
            ),
            Some(QaTurnLimitation::ObservationExpired) => (
                "Workstation data expired",
                "The observation expired before the Assistant could verify the reply.",
                StatusTone::Warn,
            ),
            _ => (
                "Verified answer unavailable",
                "The Assistant did not have enough verified evidence to answer.",
                StatusTone::Warn,
            ),
        },
        QaTurnState::Failed => (
            "Reply interrupted",
            "Backend inference could not finish.",
            StatusTone::Err,
        ),
        QaTurnState::Canceled => (
            "Reply stopped",
            "The backend stopped generating this reply.",
            StatusTone::Neutral,
        ),
        QaTurnState::Queued | QaTurnState::Running => return None,
        _ => (
            "Reply unavailable",
            "The backend did not provide a reply.",
            StatusTone::Warn,
        ),
    })
}

pub(super) fn has_contextual_issue(state: &State) -> bool {
    state.inbox_qa.status.is_some()
        || !state.inbox_generator_ready()
        || super::threads::has_conversation_status(state)
}

pub(super) fn view(
    state: &State,
    pending: Option<&Pending>,
    turn: Option<&QaTurn>,
    request_id: &str,
    kit: &Kit,
    preferences: ViewPreferences,
) -> Option<El> {
    let qa = &state.inbox_qa;
    let in_progress = (qa.pending_inference == Some(true))
        .then_some("Starting backend inference")
        .or_else(|| super::startup_label(state));
    let worker = (!state.inbox_generator_ready() && in_progress.is_none())
        .then(|| super::embedded_problem(state))
        .flatten();
    let availability = (!state.inbox_generator_ready() && in_progress.is_none()).then(|| {
        worker.as_ref().map_or_else(
            || {
                if qa.settings_refresh_required {
                    "Checking whether the selected Assistant generator is ready."
                } else if state.inbox_qa_settings().is_some_and(|settings| {
                    settings.phase == QaPhase::Starting
                        || settings
                            .generator
                            .is_some_and(|generator| generator.phase == QaPhase::Starting)
                }) {
                    "Preparing the selected Assistant generator."
                } else {
                    "The selected Assistant generator is unavailable."
                }
            },
            |problem| problem.status,
        )
    });
    let submitted = pending.is_some() || turn.is_some();
    let issue = turn
        .and_then(terminal_issue)
        .or_else(|| {
            pending.filter(|pending| pending.confirming).map(|_| {
                (
                    "Confirming your question",
                    "Checking whether the backend accepted this question…",
                    StatusTone::Info,
                )
            })
        })
        .or_else(|| match qa.status {
            Some(QaStatus::Composer(message)) => {
                Some(("Question not sent", message, StatusTone::Warn))
            }
            Some(QaStatus::Settings(message) | QaStatus::TurnRead(message)) => {
                Some(("Assistant unavailable", message, StatusTone::Warn))
            }
            Some(QaStatus::Conversation(message)) => {
                Some(("Conversation unavailable", message, StatusTone::Warn))
            }
            None => {
                availability.map(|message| ("Assistant unavailable", message, StatusTone::Warn))
            }
        });
    let recovery = super::question_recovery_view(state, turn, request_id, kit);
    let issue = issue.map(|(heading, description, tone)| {
        let description = availability
            .filter(|worker_status| *worker_status != description)
            .map_or_else(
                || description.to_owned(),
                |status| format!("{description}\n{status}"),
            );
        let mut actions = Vec::from_iter(recovery);
        if worker.is_some() {
            actions.push(super::problem_toggle(state, kit));
        }
        if availability.is_some()
            || turn.is_some_and(|turn| turn.state == QaTurnState::Failed)
            || matches!(qa.status, Some(QaStatus::TurnRead(_)))
        {
            actions.extend(super::settings_action(state, kit, preferences));
        }
        let worker_failed = worker.is_some();
        let issue = inline_issue(heading, &description, tone, actions, kit).children(
            worker
                .filter(|_| qa.details_open)
                .map(|problem| centered_text(problem.details, kit).key(super::DETAILS)),
        );
        if worker_failed && state.inbox_uses_inline_assistant() {
            crate::material::glass_panel(issue.padding(12.0).radius(10.0), preferences)
        } else {
            issue
        }
    });
    let thread_status = super::threads::conversation_status(state, kit);
    if !submitted && issue.is_none() && in_progress.is_none() && thread_status.is_none() {
        return None;
    }
    Some(
        rune::col()
            .key(EXECUTION)
            .role("group")
            .label("Reply execution")
            .w_full()
            .max_w(320.0)
            .min_w(0.0)
            .center_y()
            .gap(7.0)
            .instant_changes()
            .transition(rune::Transition::none())
            .children(submitted.then(|| timeline(state, pending, turn, kit)))
            .children(issue)
            .children(in_progress.map(|label| super::composer_startup_status(label, kit)))
            .children(thread_status),
    )
}
