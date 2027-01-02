//! Venture-only observation history. A path is a stable visual encoding of an
//! operation, never a claim about hidden model activations or job dependencies.
mod decision;
mod galaxy;
mod live;
mod narrative;
mod panel;

pub(crate) use panel::{avatar, overlay};

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;

use rune::Tween;

use crate::State;

const HISTORY: usize = 128;
const QUEUE: usize = 8;
const RECENT: f64 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Studio,
    Vigil,
    Bbk,
    Jobs,
}
impl Source {
    const ALL: [Self; 4] = [Self::Studio, Self::Vigil, Self::Bbk, Self::Jobs];
    fn label(self) -> &'static str {
        match self {
            Self::Studio => "Dataset Studio",
            Self::Vigil => "Vigil",
            Self::Bbk => "BBK",
            Self::Jobs => "Jobs",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Transfer,
    Process,
    Waiting,
    Aggregate,
    Finding,
    Verified,
    Warning,
    Critical,
}
impl Signal {
    const ALL: [Self; 8] = [
        Self::Critical,
        Self::Waiting,
        Self::Warning,
        Self::Finding,
        Self::Verified,
        Self::Transfer,
        Self::Aggregate,
        Self::Process,
    ];
    fn info(self) -> (&'static str, &'static str) {
        match self {
            Self::Transfer => ("Transfer", "#37dcec"),
            Self::Process => ("Process", "#c4d5fb"),
            Self::Waiting => ("Waiting", "#79aaff"),
            Self::Aggregate => ("Aggregate", "#c19bff"),
            Self::Finding => ("Finding", "#ccfa64"),
            Self::Verified => ("Verified", "#57e6b0"),
            Self::Warning => ("Warning", "#ffae51"),
            Self::Critical => ("Critical", "#ff646e"),
        }
    }
    fn color(self) -> rune::Color {
        crate::theme::hex(self.info().1)
    }
}

#[derive(Clone, Copy, Debug)]
struct Event {
    id: u64,
    source: Source,
    signal: Signal,
    label: &'static str,
    units: u64,
    at: f64,
    route: [usize; 3],
}

struct Pulse {
    event: Event,
    start: f64,
    until: f64,
    trail: Tween<[f32; 2]>,
    spark: Tween<[f32; 2]>,
    wake: Tween<[f32; 2]>,
    tail: Tween<[f32; 2]>,
}

impl Pulse {
    // Visible fraction of the active route.
    const TRAIL: f32 = 0.21;

    fn with_kickoff(event: Event, start: f64, ms: u64, delay: f64) -> Self {
        let duration = Duration::from_millis(ms);
        // Keep the lane deadline unchanged. Negative trim endpoints hide
        // the local wake until the central light reaches its actual origin.
        let offset = (delay / (duration.as_secs_f64() - delay)) as f32;
        let track =
            |length: f32| Tween::linear([-length - offset, -offset], [1. - length, 1.], duration);
        Self {
            event,
            start: start + delay,
            until: start + duration.as_secs_f64(),
            trail: track(Self::TRAIL),
            spark: track(0.009),
            wake: track(0.048),
            tail: track(0.12),
        }
    }
}

// A completed hop flashes once on the render clock. Keep the terminal
// sparkle separate from the lane so the next packet can start immediately.
struct Arrival {
    event: Event,
    until: f64,
    opacity: Tween<f32>,
}

impl Arrival {
    const FADE: Duration = Duration::from_millis(155);

    fn finished(pulse: &Pulse, now: f64) -> Option<Self> {
        let until = pulse.until + Self::FADE.as_secs_f64();
        (now >= pulse.until && now < until).then(|| Self {
            event: pulse.event,
            until,
            opacity: Tween::linear(1., 0., Duration::from_secs_f64(until - now)),
        })
    }
}

#[derive(Default)]
struct Lane {
    pending: VecDeque<Event>,
    pulse: Option<Pulse>,
}

impl Lane {
    fn advance(&mut self, now: f64, animate: bool, delay: f64) -> bool {
        if !animate {
            self.pending.clear();
            return self.pulse.take().is_some();
        }
        if self.pulse.as_ref().is_some_and(|p| p.until > now) {
            return false;
        }
        let changed = self.pulse.take().is_some();
        while let Some(event) = self.pending.pop_front() {
            if now - event.at > 5.0 {
                continue;
            }
            // A burst shortens the next journey, never an in-flight journey.
            let ms = (1100 - self.pending.len() as u64 * 100).max(500);
            self.pulse = Some(Pulse::with_kickoff(event, now, ms, delay));
            return true;
        }
        changed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Node(usize),
    Edge(usize, usize),
}
impl Pick {
    fn matches(self, event: Event) -> bool {
        match self {
            Self::Node(n) => event.route.contains(&n),
            Self::Edge(a, b) => event.route.windows(2).any(|p| p == [a, b] || p == [b, a]),
        }
    }
}

#[derive(Default)]
pub(crate) struct Cloud {
    events: VecDeque<Event>,
    sequence: u64,
    narrative: narrative::Narrative,
    decision: Option<decision::Replay>,
    live: live::History,
    lanes: [Lane; 4],
    arrivals: Vec<Arrival>,
    pub(crate) open: bool,
    selected: Option<Event>,
    enlarged: bool,
    filter: Option<Signal>,
    picked: Option<Pick>,
    expanded: Option<Source>,
    processes: bool,
    still: bool,
    reduced: Cell<bool>,
    dirty: bool,
    summarized: u64,
    expired: usize,
    formation: galaxy::formation::Formation,
}

impl Cloud {
    pub(crate) fn record(
        &mut self,
        source: Source,
        signal: Signal,
        label: &'static str,
        units: u64,
        at: f64,
    ) {
        self.sequence += 1;
        let event = Event {
            id: self.sequence,
            source,
            signal,
            label,
            units,
            at,
            route: galaxy::route(source, signal),
        };
        if self.events.len() == HISTORY {
            if let Some(old) = self.events.pop_front() {
                if self.selected.is_some_and(|event| event.id == old.id) {
                    self.reset_selection();
                }
                self.narrative.expire(old.id);
            }
        }
        self.events.push_back(event);
        self.narrative.observe(event);
        let queue = &mut self.lanes[source as usize].pending;
        if queue.len() == QUEUE {
            // Prefer keeping actionable observations. The list retains every
            // observation independently of the shorter motion queue.
            self.summarized += 1;
            if let Some(i) = queue.iter().position(|e| {
                !matches!(
                    e.signal,
                    Signal::Critical | Signal::Finding | Signal::Warning
                )
            }) {
                queue.remove(i);
            } else if matches!(signal, Signal::Critical | Signal::Finding | Signal::Warning) {
                queue.pop_front();
            } else {
                self.dirty = true;
                return;
            }
        }
        queue.push_back(event);
        self.dirty = true;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self {
            still: self.still,
            reduced: Cell::new(self.reduced.get()),
            ..Self::default()
        };
    }

    pub(crate) fn clear_jobs(&mut self) {
        // Removing history alone leaves linked messages and in-flight pulses visible.
        for event in &self.events {
            if event.source == Source::Jobs {
                self.narrative.expire(event.id);
            }
        }
        self.events.retain(|e| e.source != Source::Jobs);
        self.lanes[Source::Jobs as usize] = Lane::default();
        self.arrivals.retain(|a| a.event.source != Source::Jobs);
        if self.selected.is_some_and(|e| e.source == Source::Jobs) {
            self.reset_selection();
        }
        if self.expanded == Some(Source::Jobs) {
            self.expanded = None;
        }
        self.dirty = true;
    }

    fn reset_selection(&mut self) {
        self.narrative.active = None;
        self.selected = None;
        self.picked = None;
        self.filter = None;
    }

    #[cfg(test)]
    pub(crate) fn event_count(&self) -> usize {
        self.events.len()
    }

    #[cfg(test)]
    pub(crate) fn event_labels(&self) -> Vec<&'static str> {
        self.events.iter().map(|event| event.label).collect()
    }

    pub(crate) fn reset_visualization(&mut self, now: f64) {
        self.reset_selection();
        self.narrative.expanded = false;
        self.expanded = None;
        self.processes = false;
        self.decision = None;
        self.live.waiting = false;
        self.arrivals.clear();
        self.expired = 0;
        let active = self.recent(now);
        let animate = !self.still && !self.reduced.get();
        self.formation = galaxy::formation::Formation::default();
        self.formation.update(now, active, animate);
        self.dirty = true;
        self.advance(now, true);
    }

    fn recent(&self, now: f64) -> bool {
        self.events.back().is_some_and(|e| now - e.at < RECENT)
    }

    fn advance(&mut self, now: f64, visible: bool) -> (bool, Option<f64>) {
        let animate = visible && !self.still && !self.reduced.get();
        let mut changed = std::mem::take(&mut self.dirty);
        let mut next: Option<f64> = None;
        self.arrivals.retain(|a| animate && now < a.until);
        if animate {
            // Inspect the outgoing packet before advance replaces it. A lane
            // cannot finish twice within the fade, even in burst mode.
            for pulse in self.lanes.iter().filter_map(|l| l.pulse.as_ref()) {
                self.arrivals.extend(Arrival::finished(pulse, now));
            }
        }
        let delay = self.formation.kickoff_remaining(now);
        for lane in &mut self.lanes {
            changed |= lane.advance(now, animate, delay);
            if let Some(pulse) = &lane.pulse {
                next = Some(next.map_or(pulse.until, |t| t.min(pulse.until)));
            }
        }
        // Fade in discrete steps on Venture's existing IPC heartbeat. Never
        // create a repeating redraw timer for a dormant avatar.
        let stage = self
            .events
            .back()
            .map_or(0, |e| ((now - e.at).max(0.) / 3.).min(4.) as usize);
        changed |= visible && stage != self.expired;
        self.expired = stage;
        (changed, next)
    }
}

impl State {
    fn cloud_visible(&self) -> bool {
        self.scoped_logs.window_focused && (self.venture.open || !self.startup.active())
    }

    pub(crate) fn toggle_cloud_motion(&mut self, tx: &mut rune::Tx) {
        self.cloud.still = !self.cloud.still;
        let now = self.clock;
        if self.cloud.still {
            self.cloud
                .formation
                .update(now, self.cloud.recent(now), false);
            self.cloud.advance(now, false);
        } else {
            let visible = self.cloud_visible();
            let active = self.cloud.recent(now);
            let animate = visible && !self.cloud.reduced.get();
            let (_, frame) = self.cloud.formation.update(now, active, animate);
            self.cloud.dirty = true;
            let (_, next) = self.cloud.advance(now, visible);
            if let Some(due) = next {
                tx.wake_at(due);
            }
            if let Some(due) = frame {
                tx.wake_at(due);
            }
            if visible && active {
                if let Some(last) = self.cloud.events.back() {
                    tx.wake_at(last.at + RECENT);
                }
            }
        }
    }

    pub(crate) fn poll_cloud(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        let visible = self.cloud_visible();
        let active = self.cloud.recent(now);
        let animate = visible && !self.cloud.still && !self.cloud.reduced.get();
        let (moved, frame) = self.cloud.formation.update(now, active, animate);
        let (changed, next) = self.cloud.advance(now, visible);
        let replayed = self.cloud.tick_replay(now, animate, tx);
        if let Some(due) = next {
            tx.wake_at(due);
        }
        if let Some(due) = frame {
            tx.wake_at(due);
        }
        if visible && active {
            // An isolated event must return to idle even without a later job.
            if let Some(last) = self.cloud.events.back() {
                tx.wake_at(last.at + RECENT);
            }
        }
        visible && (changed || moved || replayed)
    }
    pub(crate) fn escape_cloud(&mut self, tx: &mut rune::Tx) {
        if self.cloud.decision.is_some() || self.cloud.live.waiting {
            self.leave_decision(tx);
        } else if self.cloud.narrative.expanded {
            self.cloud.narrative.expanded = false;
            tx.focus("cloud-history", true);
        } else {
            self.close_cloud(tx);
        }
    }

    pub(crate) fn close_cloud(&mut self, tx: &mut rune::Tx) {
        self.cloud.narrative.expanded = false;
        self.cloud.decision = None;
        self.cloud.live.waiting = false;
        self.cloud.open = false;
        self.cloud.reset_selection();
        self.cloud.expanded = None;
        self.cloud.processes = false;
        tx.focus("venture-cloud", tx.by_keys() || tx.focus_visible());
    }
}

impl Cloud {
    pub(crate) fn fixture(&mut self, scene: &str) {
        if scene == "cloud-spiral" {
            self.open = true;
            self.enlarged = true;
            return;
        }
        if scene == "cloud-idle" {
            return;
        }
        self.open = true;
        if scene == "cloud-detail" {
            live::fixture(self);
        }
        self.enlarged = matches!(scene, "cloud-detail" | "cloud-critical");
        self.processes = scene == "cloud-review" || self.enlarged;
        for (i, (source, signal, label, units)) in [
            (Source::Studio, Signal::Transfer, "Import accepted", 2400),
            (Source::Vigil, Signal::Process, "File activity", 9),
            (Source::Studio, Signal::Waiting, "Profile queued", 1),
            (Source::Bbk, Signal::Process, "Planning move", 1),
            (Source::Vigil, Signal::Warning, "Coverage limited", 1),
            (Source::Studio, Signal::Aggregate, "Profiling rows", 2400),
            (Source::Bbk, Signal::Verified, "Command saved", 1),
            (Source::Vigil, Signal::Transfer, "Network activity", 12),
            (Source::Studio, Signal::Finding, "New findings", 3),
        ]
        .into_iter()
        .enumerate()
        {
            self.record(source, signal, label, units, i as f64);
        }
        self.advance(9., false);
        if scene == "cloud-critical" {
            self.record(
                Source::Studio,
                Signal::Critical,
                "Duplicate join invalidated totals",
                12,
                9.,
            );
            self.advance(9., false);
            self.expanded = Some(Source::Studio);
            self.selected = self.events.back().copied();
        } else if scene == "cloud-pulse" || self.enlarged {
            for (source, signal, label) in [
                (Source::Studio, Signal::Aggregate, "Building product"),
                (Source::Vigil, Signal::Warning, "Review requested"),
                (Source::Bbk, Signal::Process, "Planning move"),
            ] {
                self.record(source, signal, label, 1, 9.);
            }
            // The production poll starts these pulses when the window is focused.
        }
        if self.processes && !self.enlarged {
            self.expanded = Some(Source::Studio);
            self.selected = self.events.get(5).copied();
        }
    }
}

#[cfg(test)]
mod tests;
