//! Live receipts are independent of the observation ring and the static
//! examples. Each entry belongs to the current Cloud authority.
use super::{decision::Replay, Cloud};
use crate::telemetry::LiveDecision;
use crate::State;
use std::collections::VecDeque;
use std::sync::Arc;

const LIMIT: usize = 32;

pub(super) struct Receipt {
    pub id: u64,
    pub at: f64,
    pub data: LiveDecision,
}

#[derive(Default)]
pub(super) struct History {
    pub records: VecDeque<Arc<Receipt>>,
    pub waiting: bool,
    sequence: u64,
}

impl Cloud {
    pub(crate) fn record_decision(&mut self, d: LiveDecision, now: f64) {
        if !d.is_valid() || !now.is_finite() {
            return;
        }
        let history = &mut self.live;
        history.sequence += 1;
        if history.records.len() == LIMIT {
            history.records.pop_front();
        }
        history.records.push_back(Arc::new(Receipt {
            id: history.sequence,
            at: now,
            data: d,
        }));
        self.dirty = true;
    }

    // Never interrupt an in-flight comparison or a user inspection. During a
    // burst, jump to the latest at the next boundary. Intermediate decisions
    // remain available in history. A reviewed copy can outlive its ring slot.
    pub(super) fn follow_latest(&mut self, now: f64, animate: bool) -> bool {
        if !self.open {
            return false;
        }
        let Some(last) = self.live.records.back() else {
            return false;
        };
        if !self.live.waiting
            && !self.decision.as_ref().is_some_and(|p| {
                p.follow && !p.playing() && p.receipt.as_ref().is_some_and(|r| r.id < last.id)
            })
        {
            return false;
        }
        self.live.waiting = false;
        self.decision = Some(Replay::live(last.clone(), now, animate, true));
        true
    }
}

impl State {
    pub(super) fn open_live_decisions(&mut self, tx: &mut rune::Tx) {
        self.cloud.live.waiting = true;
        self.cloud.decision = None;
        self.cloud.follow_latest(
            self.clock,
            !self.cloud.still && !self.cloud.reduced.get() && self.scoped_logs.window_focused,
        );
        tx.focus("decision-return", tx.by_keys());
        tx.wake_at(self.clock);
    }

    pub(super) fn browse_live(&mut self, direction: i8, tx: &mut rune::Tx) {
        let Some(active) = self
            .cloud
            .decision
            .as_ref()
            .and_then(|p| p.receipt.as_ref())
        else {
            return;
        };
        let h = &self.cloud.live.records;
        let next = match direction {
            -1 => h.iter().rev().find(|r| r.id < active.id),
            1 => h.iter().find(|r| r.id > active.id),
            _ => Some(active),
        };
        if let Some(next) = next {
            let animate =
                !self.cloud.still && !self.cloud.reduced.get() && self.scoped_logs.window_focused;
            self.cloud.decision = Some(Replay::live(next.clone(), self.clock, animate, false));
            tx.scroll_to("decision-details", 0., 0.);
            tx.wake_at(self.clock);
        }
    }
}

// Only the explicitly synthetic cloud-detail Runtime scene calls this.
// These records cannot appear in a normal workstation or in Decision replay.
pub(super) fn fixture(cloud: &mut Cloud) {
    use super::Source;
    cloud.record_decision(
        LiveDecision {
            source: Source::Bbk,
            task: "BBK · Synthetic rule",
            options: ["Hold position".into(), "Advance".into()],
            before: None,
            after: None,
            initial: None,
            winner: 0,
            story: [
                "Holding position was available.".into(),
                "Advancing was also considered.".into(),
                "The rule selected Hold position.".into(),
            ],
            influence: "The rule kept the last defender in place.".into(),
        },
        6.,
    );
    cloud.record_decision(
        LiveDecision {
            source: Source::Vigil,
            task: "Vigil · Synthetic confidence guard",
            options: ["Wait".into(), "Review the job".into()],
            before: None,
            after: Some([0.44, 0.48]),
            initial: None,
            winner: 0,
            story: [
                "Waiting was an eligible choice.".into(),
                "The selector also considered reviewing the job.".into(),
                "The confidence guard chose Wait.".into(),
            ],
            influence: "Review scored 0.48, below the 0.50 cutoff for taking action.".into(),
        },
        7.,
    );
    cloud.record_decision(
        LiveDecision {
            source: Source::Studio,
            task: "Dataset Studio · Synthetic comparison",
            options: ["Review gaps".into(), "Check spikes".into()],
            before: Some([1.1, 1.4]),
            after: Some([1.6, 1.2]),
            initial: Some(1),
            winner: 0,
            story: [
                "Check spikes led on the first pass.".into(),
                "Review gaps trailed by 0.3 points.".into(),
                "Review gaps moved ahead on the second pass.".into(),
            ],
            influence: "The sample had more missing values. Review gaps gained 0.5 points.".into(),
        },
        8.,
    );
}
