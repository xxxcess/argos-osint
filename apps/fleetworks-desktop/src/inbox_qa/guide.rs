//! Manual, read-only walkthrough of an already authorized reply.
//! Never infer a measure from prose or join a reply to a newer workstation reading.

use fleetworks_contracts::chat::{
    ChatSourceKind, QaEvidenceProvenance, QaFinding, QaMeasurementUnit, QaThreadScope, QaTurn,
    QaTurnState,
};
use rune::{El, Tx};
use rune_kit::{Button, ButtonVariant, Kit};

use super::InboxQa;
use crate::theme::StatusTone;
use crate::State;

const TOGGLE: &str = "inbox-qa-guide-toggle";
const MAX_STEPS: usize = 3;

// Only a cursor is retained. Resolve the evidence again from the displayed turn on every render.
pub(super) struct Position {
    thread: Option<QaThreadScope>,
    turn_id: String,
    index: usize,
}

impl Position {
    pub(super) fn matches(&self, turn: &QaTurn) -> bool {
        self.turn_id == turn.turn_id
            && self.thread == turn.thread
            && turn.state == QaTurnState::Answered
            && turn.limitation.is_none()
            && self.index < turn.findings.len()
    }
}

fn action(turn: &QaTurn, label: &str, key: &'static str, index: Option<usize>, kit: &Kit) -> El {
    let id = turn.turn_id.clone();
    let thread = turn.thread.clone();
    Button::new(label.to_owned())
        .variant(ButtonVariant::Ghost)
        .on_press_tx(move |state: &mut State, tx: &mut Tx| {
            let Some(current) = state.displayed_inbox_qa_turn() else {
                return;
            };
            if current.turn_id != id || current.thread != thread || state.displayed_sources_open() {
                return;
            }
            let next = index.map(|index| Position {
                thread: thread.clone(),
                turn_id: id.clone(),
                index,
            });
            if next.as_ref().is_some_and(|step| !step.matches(current)) {
                return;
            }
            state.inbox_qa.guide = next;
            tx.focus(TOGGLE, tx.focus_visible());
            tx.scroll_into_view(TOGGLE);
        })
        .build(kit)
        .key(key)
}

fn measure(finding: &QaFinding) -> Option<(String, Option<u64>)> {
    let reading = finding.measurement.as_ref()?;
    let subject = reading.subject.trim();
    if subject.is_empty() {
        return None;
    }
    let n = reading.value;
    match (finding.source.kind, reading.unit) {
        (ChatSourceKind::HostMetric | ChatSourceKind::Job, QaMeasurementUnit::PercentTenths)
            if n <= 1000 =>
        {
            Some((format!("{subject} · {}.{}%", n / 10, n % 10), Some(n)))
        }
        (ChatSourceKind::JobCount, QaMeasurementUnit::Jobs) => {
            Some((format!("{subject} · {n}"), None))
        }
        _ => None,
    }
}

fn visual(finding: &QaFinding, expanded: bool, kit: &Kit) -> Option<El> {
    let (label, percentage) = measure(finding)?;
    let mut content = rune::col().w_full().min_w(0.0).gap(5.0).child(
        rune::text(label)
            .font(if expanded {
                kit.ty.body_medium
            } else {
                kit.ty.small_medium
            })
            .color(if expanded {
                StatusTone::Cyan.fg()
            } else {
                kit.c.std_text
            })
            .wrap_anywhere(),
    );
    if let Some(value) = percentage {
        // The adjacent exact value provides the accessible equivalent, including zero and full.
        let mut bar = rune::row()
            .key("inbox-qa-guide-bar")
            .w_full()
            .h(if expanded { 18.0 } else { 8.0 })
            .radius(4.0)
            .fill(kit.c.layer_02)
            .a11y_hidden();
        if value > 0 {
            bar = bar.child(
                rune::el()
                    .min_w(0.0)
                    .h_full()
                    .grow(value as f32)
                    .fill(StatusTone::Accent.fg()),
            );
        }
        if value < 1000 {
            bar = bar.child(rune::el().min_w(0.0).h_full().grow((1000 - value) as f32));
        }
        content = content.child(bar);
    }
    Some(content)
}

fn explanation(finding: &QaFinding) -> &'static str {
    match finding.source.kind {
        ChatSourceKind::JobCount => "This counts jobs in the named group. It does not measure how much work each job has finished.",
        ChatSourceKind::HostMetric => "This is a reading from the backend host. A single reading cannot show whether the load is sustained.",
        ChatSourceKind::Job if measure(finding).is_some() => "The bar shows the recorded percentage on a scale from 0 to 100. It cannot predict how much time remains.",
        ChatSourceKind::Job => "This describes one job at the time of the observation. Its status may have changed since then.",
        ChatSourceKind::Readiness => "Readiness tells you whether the feature could be used at that moment. A simultaneous job does not establish the cause.",
        ChatSourceKind::VigilObservation => "Vigil recorded this event within its monitoring scope. A single observation cannot establish whether the activity was safe.",
        ChatSourceKind::Actor => "This evidence describes the selected actor. A shared attribute alone cannot confirm identity.",
        _ => "Check the observation time and scope before applying this evidence to a different period.",
    }
}

pub(super) fn view(qa: &InboxQa, turn: &QaTurn, kit: &Kit) -> Option<El> {
    if turn.state != QaTurnState::Answered || turn.limitation.is_some() {
        return None;
    }
    let index = qa
        .guide
        .as_ref()
        .filter(|p| p.matches(turn))
        .map(|p| p.index);
    let count = turn.findings.len().min(MAX_STEPS);
    let chapter =
        crate::presentation::Chapter::at(&turn.findings[..count], index.unwrap_or_default())?;
    let finding = chapter.selected;
    let mut pane = rune::col().w_full().min_w(0.0).gap(5.0);
    if index.is_some() {
        pane = pane.gap(8.0).child(crate::presentation::lesson_heading(
            "What does this evidence show?",
            kit,
        ));
    }
    if let Some(chart) = visual(finding, index.is_some(), kit) {
        pane = pane.child(chart);
    }
    let mut controls = rune::row().w_full().min_w(0.0).gap(4.0).flex_wrap();
    if index.is_some() {
        let age = match finding.provenance {
            Some(QaEvidenceProvenance::PreviousObservation) => "Previous reading",
            Some(QaEvidenceProvenance::Historical { has_gaps: true, .. }) => "History with gaps",
            Some(QaEvidenceProvenance::Historical { .. }) => "Historical reading",
            _ => "Observed",
        };
        let heading = format!("{} · {age} {}", finding.label, finding.observed_at);
        pane = pane
            .child(
                rune::text(heading)
                    .key("inbox-qa-guide-step")
                    .font(kit.ty.text_xsmall_medium)
                    .color(kit.c.text_muted)
                    .wrap_anywhere(),
            )
            .child(
                rune::text(explanation(finding))
                    .font(kit.ty.small.lh(16.0))
                    .color(kit.c.std_text)
                    .wrap_anywhere(),
            );
        if turn.findings.len() > count {
            pane = pane.child(
                rune::text("Open Sources for the remaining observations.")
                    .font(kit.ty.small)
                    .color(kit.c.text_muted)
                    .wrap_anywhere(),
            );
        }
        if let Some(previous) = chapter.previous() {
            controls = controls.child(action(
                turn,
                "Back",
                "inbox-qa-guide-back",
                Some(previous),
                kit,
            ));
        }
        if chapter.count > 1 {
            controls = controls.child(crate::presentation::dots(chapter.index, chapter.count, kit));
        }
        if let Some(next) = chapter.next() {
            controls = controls.child(action(turn, "Next", "inbox-qa-guide-next", Some(next), kit));
        }
        controls = controls.child(action(turn, "Hide explanation", TOGGLE, None, kit));
    } else {
        controls = controls.child(action(turn, "How to read this", TOGGLE, Some(0), kit));
    }
    Some(pane.child(controls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::chat::{ChatSourceReference, QaMeasurement};

    #[test]
    fn only_typed_in_range_percentages_render_a_bar() {
        let mut finding = QaFinding::new(
            ChatSourceReference::new(ChatSourceKind::HostMetric, "memory".into()).unwrap(),
            "Memory".into(),
            "Usage 60%".into(),
            0,
            9,
            "2026-01-01T00:00:00Z".into(),
        );
        assert_eq!(measure(&finding), None);
        for (value, expected) in [(0, "0.0%"), (603, "60.3%"), (1000, "100.0%")] {
            finding.measurement = Some(QaMeasurement::new(
                value,
                QaMeasurementUnit::PercentTenths,
                "Memory".into(),
            ));
            assert_eq!(
                measure(&finding),
                Some((format!("Memory · {expected}"), Some(value)))
            );
        }
        finding.measurement = Some(QaMeasurement::new(
            1001,
            QaMeasurementUnit::PercentTenths,
            "Memory".into(),
        ));
        assert_eq!(measure(&finding), None);
        finding.measurement = Some(QaMeasurement::new(
            12,
            QaMeasurementUnit::Jobs,
            "Running".into(),
        ));
        assert_eq!(measure(&finding), None);
        finding.source =
            ChatSourceReference::new(ChatSourceKind::JobCount, "running".into()).unwrap();
        assert_eq!(measure(&finding), Some(("Running · 12".into(), None)));
    }
}
