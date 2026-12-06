//! BBK (Bombs, Banners & Knights): the pure game engine behind the Fleetworks BBK app.
//!
//! - [`rules`]: the authoritative transition function over [`rules::GameState`].
//! - [`perspective`]: player projections and the belief state planning uses.
//! - [`planner`]: the deterministic plan shortlist for Auto pilot.
//! - [`autopilot`]: route features and ranking for the unit-perspective policy.
//! - [`policy`]: the local BBK policy network.
//! - [`graph`]: entity and relation projection stored with each closed turn.
//!
//! The engine has no I/O. Storage lives in `storage::bbk`; the numbers live in the
//! versioned [`fleetworks_contracts::bbk::Ruleset`].

pub mod autopilot;
mod features;
pub mod graph;
pub mod perspective;
pub mod planner;
pub mod policy;
pub mod rules;
pub mod search;

#[cfg(test)]
mod tests;

pub use rules::Actor;
pub use rules::GameState;
pub use rules::Step;
