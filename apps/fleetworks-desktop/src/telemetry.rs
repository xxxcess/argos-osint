//! A bounded projection of one observed choice. No paths, job IDs or raw inputs.
use crate::cloud::Source;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LiveDecision {
    pub(crate) source: Source,
    pub(crate) task: &'static str,
    pub(crate) options: [String; 2],
    pub(crate) before: Option<[f64; 2]>,
    pub(crate) after: Option<[f64; 2]>,
    pub(crate) initial: Option<usize>,
    pub(crate) winner: usize,
    pub(crate) story: [String; 3],
    pub(crate) influence: String,
}

impl LiveDecision {
    pub(crate) fn is_valid(&self) -> bool {
        let clean = |s: &str, limit| {
            !s.trim().is_empty() && s.chars().count() <= limit && !s.chars().any(char::is_control)
        };
        self.winner < 2
            && self.initial.is_none_or(|i| i < 2)
            && (self.initial.is_some() || self.before.is_none())
            && self
                .before
                .iter()
                .chain(self.after.iter())
                .flatten()
                .all(|v| v.is_finite())
            && self.options[0] != self.options[1]
            && self.options.iter().all(|s| clean(s, 40))
            && self.story.iter().all(|s| clean(s, 160))
            && clean(&self.influence, 160)
            && clean(self.task, 48)
    }
}

use fleetworks_contracts::bbk::telemetry::{Basis, Choice, Decision, Mode};

pub(crate) fn bbk(d: Decision) -> Option<LiveDecision> {
    if !d.is_valid() {
        return None;
    }
    let task = match d.mode {
        Mode::Classic => "BBK · Classic",
        Mode::Control => "BBK · Control",
        Mode::Discovery => "BBK · Discovery",
        Mode::DiscoveryV2 => "BBK · Discovery v2",
        Mode::Kingdoms => "BBK · Kingdoms",
        Mode::Infiltration => "BBK · Infiltration",
    };
    let mut options = d.options.map(|choice| match choice {
        Choice::EndTurn => "End turn".into(),
        Choice::Field => "Raise field".into(),
        Choice::Release => "Release field".into(),
        other => format!("{other:?}"),
    });
    if options[0] == options[1] {
        options[0].push_str(" A");
        options[1].push_str(" B");
    }
    let influence = match d.basis {
        Basis::Legality => "The preferred route failed validation. The planner used a legal alternative.",
        Basis::Planner => "The planner ranked the selected route higher on the visible board.",
        Basis::Neural => "The policy gave the selected action the higher score.",
        Basis::Search => "The policy evaluated alternatives with a bounded search.",
        Basis::Exploration => "The policy sampled an action during exploration.",
        Basis::Fallback => "The policy used its fallback selection rule.",
        Basis::Objective => "The control policy used its task rule to select an action.",
        Basis::TieBreak => "Both scores were equal. The policy broke the tie.",
        Basis::Threshold => "A separate gate selected a wait or stop action independently of the probe ranking.",
        Basis::CueFusion => "The policy blended its neural ranking with cues from the current observation.",
        Basis::ProbabilityFusion => "The policy blended its neural ranking with estimated probe success.",
        Basis::ForecastFusion => "The policy considered success estimates, future opportunities and expected information gain.",
    };
    let winner = usize::from(d.winner);
    let initial = d.initial.map(usize::from);
    let first = initial.unwrap_or(0);
    let start = if initial.is_some() {
        format!("{} led the first pass.", options[first])
    } else {
        format!("{} was available.", options[first])
    };
    let change = match initial {
        Some(i) if i != winner => "Switched to",
        Some(_) => "Kept",
        None => "Selected",
    };
    let story = [
        start,
        format!("{} was the alternative.", options[1 - first]),
        format!("{change} {}.", options[winner]),
    ];
    let data = LiveDecision {
        source: Source::Bbk,
        task,
        options,
        before: d.before,
        after: d.after,
        initial,
        winner,
        story,
        influence: influence.into(),
    };
    data.is_valid().then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revisions_need_a_recorded_first_pass() {
        for mode in [
            Mode::Classic,
            Mode::Control,
            Mode::Discovery,
            Mode::DiscoveryV2,
            Mode::Kingdoms,
            Mode::Infiltration,
        ] {
            let mut d = Decision {
                mode,
                options: [Choice::Move; 2],
                before: None,
                after: None,
                initial: None,
                winner: 1,
                basis: Basis::Exploration,
            };
            let single = bbk(d).unwrap();
            assert_ne!(single.options[0], single.options[1]);
            assert!(single.story[2].starts_with("Selected"));
            d.before = Some([5., 2.]);
            assert!(bbk(d).is_none());
            d.initial = Some(0);
            d.basis = Basis::Legality;
            let revision = bbk(d).unwrap();
            assert!(revision.story[2].starts_with("Switched"));
            assert_eq!(revision.after, None);
            d.winner = 2;
            assert!(bbk(d).is_none());
        }
    }
}
