//! BBK (Bombs, Banners & Knights): the pure game engine behind the Fleetworks BBK app.
//!
//! - [`rules`]: the authoritative transition function over [`rules::GameState`].
//! - [`perspective`]: player projections and the belief state planning uses.
//! - [`planner`]: the deterministic plan shortlist for Auto pilot.
//! - [`autopilot`]: deterministic route candidates for earlier rulesets.
//! - [`observed_policy`]: primitive candidates from a versioned unit observation.
//! - [`neural_input`]: observation-only decision requests and replies for neural ranking.
//! - [`graph`]: entity and relation projection stored with each closed turn.
//!
//! The engine has no I/O. Storage lives in `storage::bbk`; the numbers live in the
//! versioned [`fleetworks_bbk_contracts::Ruleset`].

pub mod autopilot;
pub mod decision;
mod environment;
pub mod graph;
pub mod neural_input;
pub mod observed_policy;
pub mod perspective;
pub mod planner;
pub mod rules;
pub mod search;

#[cfg(test)]
mod tests;

pub use rules::Actor;
pub use rules::GameState;
pub use rules::Step;
