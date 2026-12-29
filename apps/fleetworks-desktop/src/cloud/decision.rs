//! Shared playback clock for recorded examples and measured decisions.
//! A replay never supplies a score between the two measured conditions.
use super::{live::Receipt, Cloud};
use crate::State;
use serde::Deserialize;
use std::sync::{Arc, LazyLock};

#[derive(Deserialize)]
pub(super) struct Example {
    pub task: String,
    pub id: String,
    pub options: [String; 2],
    pub before: [f64; 2],
    pub after: [f64; 2],
    pub story: [String; 3],
    pub influence: String,
    pub feature: String,
    pub alternative: [f64; 2],
}

pub(super) static EXAMPLES: LazyLock<Vec<Example>> = LazyLock::new(|| {
    serde_json::from_str::<Vec<Example>>(include_str!("decisions.json"))
        .expect("checked-in decision examples")
});

pub(super) const STAGES: [&str; 3] = ["Initial", "Contenders", "Settled"];
pub(super) const COLORS: [&str; 2] = ["#55e4f0", "#ffc17b"];
const STEP: f64 = 2.8;

pub(super) struct Replay {
    pub index: usize,
    pub receipt: Option<Arc<Receipt>>,
    pub follow: bool,
    pub stage: usize,
    pub progress: f32,
    pub focus: Option<usize>,
    pub restored: bool,
    pub turn: f32,
    started: Option<f64>,
}

impl Replay {
    fn new(index: usize, now: f64, animate: bool) -> Self {
        Self {
            index,
            receipt: None,
            follow: false,
            stage: if animate { 0 } else { 2 },
            progress: if animate { 0. } else { 1. },
            focus: None,
            restored: false,
            turn: 0.,
            started: animate.then_some(now),
        }
    }

    pub fn live(receipt: Arc<Receipt>, now: f64, animate: bool, follow: bool) -> Self {
        Self {
            receipt: Some(receipt),
            follow,
            ..Self::new(0, now, animate)
        }
    }

    pub fn first(&self) -> usize {
        self.receipt
            .as_ref()
            .and_then(|r| r.data.initial)
            .unwrap_or(0)
    }

    pub fn leader(&self) -> Option<usize> {
        if let Some(r) = &self.receipt {
            if self.stage == 2 {
                Some(r.data.winner)
            } else {
                r.data.initial
            }
        } else {
            Some(self.winner())
        }
    }

    pub fn example(&self) -> &Example {
        debug_assert!(
            self.receipt.is_none(),
            "live decisions cannot access example data"
        );
        &EXAMPLES[self.index]
    }

    pub fn scores(&self) -> [f64; 2] {
        let e = self.example();
        if self.restored {
            e.alternative
        } else if self.stage == 2 {
            e.after
        } else {
            e.before
        }
    }

    pub fn winner(&self) -> usize {
        let scores = self.scores();
        usize::from(scores[1] > scores[0])
    }

    pub fn playing(&self) -> bool {
        self.started.is_some()
    }

    pub fn inspect(&mut self, stage: usize) {
        self.follow = false;
        self.stage = stage;
        self.restored = false;
        self.progress = 1.;
        self.focus = None;
        self.started = None;
    }

    pub fn select(&mut self, route: Option<usize>) {
        self.follow = false;
        let previous = self.focus;
        self.started = None;
        self.progress = 1.;
        self.focus = route
            .filter(|&i| i == self.first() || self.stage > 0)
            .filter(|&i| Some(i) != previous);
    }

    // Use Venture's poll clock for finite playback. Stage and geometry always
    // advance together. Manual review has no animation deadline.
    fn update(&mut self, now: f64, animate: bool) -> Option<f64> {
        let start = self.started?;
        let steps = ((now - start) / STEP).max(0.);
        let end = start + 3. * STEP;
        if !animate || now >= end || steps >= 3. {
            let follow = self.follow;
            self.inspect(2);
            self.follow = follow;
            return None;
        }
        self.stage = steps as usize;
        self.progress = steps.fract() as f32;
        Some((now + 1. / 24.).min(end))
    }
}

impl Cloud {
    pub(super) fn tick_replay(&mut self, now: f64, animate: bool, tx: &mut rune::Tx) -> bool {
        let mut changed = false;
        if let Some(replay) = self.decision.as_mut().filter(|r| r.playing()) {
            changed = true;
            if let Some(deadline) = replay.update(now, animate && self.open) {
                tx.wake_at(deadline);
            }
        }
        if self.follow_latest(now, animate) {
            if animate {
                tx.wake_at(now + 1. / 24.);
            }
            changed = true;
        }
        changed
    }
}

impl State {
    pub(super) fn start_decision(&mut self, index: usize, tx: &mut rune::Tx) {
        if index >= EXAMPLES.len() {
            return;
        }
        let animate =
            !self.cloud.still && !self.cloud.reduced.get() && self.scoped_logs.window_focused;
        let enter = self.cloud.decision.is_none();
        self.cloud.decision = Some(Replay::new(index, self.clock, animate));
        if enter {
            tx.focus("decision-return", tx.by_keys());
        }
        if animate {
            tx.wake_at(self.clock + 1. / 24.);
        }
    }

    pub(super) fn leave_decision(&mut self, tx: &mut rune::Tx) {
        let live = self.cloud.live.waiting
            || self
                .cloud
                .decision
                .as_ref()
                .is_some_and(|p| p.receipt.is_some());
        self.cloud.decision = None;
        self.cloud.live.waiting = false;
        tx.focus(
            if live {
                "cloud-live-decisions"
            } else {
                "cloud-decisions"
            },
            tx.by_keys() || tx.focus_visible(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_reads_only_the_measured_scores_and_stops_on_its_own() {
        assert!(EXAMPLES.len() >= 2);
        let mut changes = 0;
        for (index, e) in EXAMPLES.iter().enumerate() {
            assert!(EXAMPLES[..index].iter().all(|other| other.id != e.id));
            assert_ne!(e.options[0], e.options[1]);
            assert!(e.before[0] > e.before[1] && e.after[0] != e.after[1]);
            assert_ne!(e.after[0] > e.after[1], e.alternative[0] > e.alternative[1]);
            changes += usize::from(e.after[1] > e.after[0]);
            let mut p = Replay::new(index, 0.25, true);
            for (step, t) in [0.5, 3.4, 6.4].into_iter().enumerate() {
                assert!(p.update(t, true).unwrap() > t);
                assert_eq!(p.stage, step);
                assert_eq!(p.scores(), if step < 2 { e.before } else { e.after });
            }
            assert!(p.update(9., true).is_none());
            assert!(!p.playing());
            assert_eq!(p.scores(), e.after);
            let mut paused = Replay::new(index, 0., true);
            assert!(paused.update(0.2, false).is_none());
            assert_eq!(paused.stage, 2);
            assert!(paused.update(0.3, true).is_none());
        }
        assert!(changes > 0 && changes < EXAMPLES.len());
    }
}
