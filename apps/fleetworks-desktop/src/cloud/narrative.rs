//! Same-source observations grouped in session order. There are no job IDs
//! here, so a message can describe what happened but cannot infer a cause.
use super::{Cloud, Event, Signal, Source, RECENT};
use std::collections::VecDeque;

#[derive(Clone, Copy)]
pub(super) struct Message {
    first: u64,
    pub(super) last: Event,
    pub(super) count: usize,
}

impl Message {
    pub(super) fn includes(self, e: Event) -> bool {
        self.last.source == e.source && (self.first..=self.last.id).contains(&e.id)
    }

    pub(super) fn key(self) -> String {
        format!("cloud-message-{}", self.last.id)
    }

    pub(super) fn text(self) -> String {
        let e = self.last;
        let n = e.units;
        match (e.source, e.label) {
            (Source::Studio, "New findings") if n == 1 => {
                "Dataset Studio found one new result.".into()
            }
            (Source::Studio, "New findings") => {
                format!("Dataset Studio reported {n} new findings.")
            }
            (Source::Studio, "Checks passed") => "Dataset Studio’s checks passed.".into(),
            (Source::Studio, "Checks failed") => "Dataset Studio’s checks failed.".into(),
            (Source::Studio, "Analysis complete") => "Dataset Studio finished an analysis.".into(),
            (Source::Studio, "Profile complete") => {
                "Dataset Studio finished profiling the data.".into()
            }
            (Source::Vigil, "Coverage limited") => "Vigil reported limited coverage.".into(),
            (Source::Vigil, "Coverage gaps") => "Vigil reported gaps in coverage.".into(),
            (Source::Vigil, "Review requested") => "Vigil asked for a review.".into(),
            (Source::Vigil, "New warnings") if n == 1 => "Vigil raised a new warning.".into(),
            (Source::Vigil, "New warnings") => format!("Vigil raised {n} new warnings."),
            (Source::Bbk, "Command saved") => "BBK saved a command.".into(),
            (Source::Bbk, "Command rejected") => "BBK rejected a command.".into(),
            (Source::Jobs, "Job completed") => "A job finished successfully.".into(),
            (Source::Jobs, "Job failed") => "A job failed.".into(),
            (Source::Studio, "Analysis failed") => "A Dataset Studio analysis failed.".into(),
            (Source::Studio, "Profile failed") => {
                "Dataset Studio could not finish profiling.".into()
            }
            (Source::Studio, "Duplicate join invalidated totals") => {
                "Dataset Studio reported that a duplicate join invalidated totals.".into()
            }
            _ if e.signal == Signal::Critical => {
                format!("{} reported a failure in “{}”.", e.source.label(), e.label)
            }
            _ => format!("I saw “{}” in {}.", e.label, e.source.label()),
        }
    }
}

#[derive(Default)]
pub(super) struct Narrative {
    pending: [Option<Message>; Source::ALL.len()],
    pub(super) messages: VecDeque<Message>,
    pub(super) active: Option<Message>,
    pub(super) expanded: bool,
}

impl Narrative {
    pub(super) fn observe(&mut self, e: Event) {
        let slot = &mut self.pending[e.source as usize];
        let mut message = slot
            .take()
            .filter(|m| e.at - m.last.at < RECENT)
            .unwrap_or(Message {
                first: e.id,
                last: e,
                count: 0,
            });
        message.count += 1;
        message.last = e;
        let milestone = matches!(
            e.signal,
            Signal::Finding | Signal::Verified | Signal::Warning | Signal::Critical
        ) || matches!(e.label, "Profile complete" | "Analysis complete");
        if milestone || message.count == 6 {
            self.messages.push_back(message);
        } else {
            *slot = Some(message);
        }
    }

    // The first contributor can be older than a different source's earlier
    // message. Remove by membership, never by global completion order.
    pub(super) fn expire(&mut self, id: u64) {
        self.messages.retain(|m| m.first != id);
        for slot in &mut self.pending {
            if slot.is_some_and(|m| m.first == id) {
                *slot = None;
            }
        }
        if self.active.is_some_and(|m| m.first == id) {
            self.active = None;
        }
        if self.messages.is_empty() {
            self.expanded = false;
        }
    }
}

impl Cloud {
    pub(super) fn linked(&self, m: Message) -> bool {
        if let Some(e) = self.selected {
            return m.includes(e);
        }
        if let Some(pick) = self.picked {
            return self
                .events
                .iter()
                .any(|&e| m.includes(e) && pick.matches(e));
        }
        self.narrative
            .active
            .is_some_and(|a| a.last.id == m.last.id)
    }

    pub(super) fn reveal_link(&mut self, tx: &mut rune::Tx) {
        if let Some((index, message)) = self
            .narrative
            .messages
            .iter()
            .rev()
            .copied()
            .enumerate()
            .find(|(_, m)| self.linked(*m))
        {
            self.narrative.expanded |= index >= 3;
            tx.scroll_into_view(message.key());
        }
    }
}
