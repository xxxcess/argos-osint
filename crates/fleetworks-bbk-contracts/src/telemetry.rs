//! Closed, non-authoritative display data. No commands, unit IDs, targets or coordinates.
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Mode {
    Classic,
    Control,
    Discovery,
    DiscoveryV2,
    Kingdoms,
    Infiltration,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Choice {
    Advance,
    Retreat,
    Hold,
    EndTurn,
    Attack,
    Throw,
    Plant,
    Field,
    Release,
    Zone,
    Pursue,
    Reveal,
    Search,
    Move,
    Wait,
    Probe,
    Inspect,
    Route,
    Stop,
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Basis {
    Planner,
    Legality,
    Neural,
    Search,
    Exploration,
    Fallback,
    Objective,
    TieBreak,
    Threshold,
    CueFusion,
    ProbabilityFusion,
    ForecastFusion,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub mode: Mode,
    pub options: [Choice; 2],
    pub before: Option<[f64; 2]>,
    pub after: Option<[f64; 2]>,
    pub initial: Option<u8>,
    pub winner: u8,
    pub basis: Basis,
}

impl Decision {
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.winner <= 1
            && self.initial.is_none_or(|i| i <= 1)
            && (self.initial.is_some() || self.before.is_none())
            && self
                .before
                .iter()
                .chain(self.after.iter())
                .flatten()
                .all(|v| v.is_finite() && v.abs() <= 1e12)
    }
}
