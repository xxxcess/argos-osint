//! BBK-only evidence for the Auto pilot model choice, and the decision protocol.
//!
//! The prompt is built from one unit's belief state (see
//! [`super::perspective::belief_state`]): its own state, the public board, its team's
//! bombs, the upcoming order and the deterministic shortlist. Opponent-hidden bombs,
//! RNG and other units' plans never enter it. The model only picks a plan number; the
//! companion turns that into `{"v":1,"decision":"D<revision>","choice":"C<n>"}` and
//! validates it against the issued shortlist.

use std::fmt::Write as _;

use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::UnitKind;
use serde::Deserialize;
use serde::Serialize;

use super::planner::Plan;
use super::rules::GameState;

/// Version of the decision record.
pub const DECISION_VERSION: u16 = 1;
/// Prompt size cap, matching the worker's constrained-choice limit.
pub const MAX_PROMPT_BYTES: usize = 4096;

/// The decision record bound to one issued shortlist.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub v: u16,
    pub decision: String,
    pub choice: String,
}

impl Decision {
    /// Decision ID for a shortlist issued at `revision` under `epoch`.
    #[must_use]
    pub fn id(revision: u64, epoch: u64) -> String {
        format!("D{revision}_{epoch}")
    }

    /// Build the record for the model's selected plan label (`"1"`..).
    #[must_use]
    pub fn from_label(decision: &str, label: &str) -> Self {
        Self {
            v: DECISION_VERSION,
            decision: decision.to_owned(),
            choice: format!("C{label}"),
        }
    }

    /// The plan index this record selects, or `None` for a stale, foreign or out-of-range
    /// record (the caller then falls back to the top deterministic plan).
    #[must_use]
    pub fn plan_index(&self, decision: &str, plans: usize) -> Option<usize> {
        if self.v != DECISION_VERSION || self.decision != decision {
            return None;
        }
        let number: usize = self.choice.strip_prefix('C')?.parse().ok()?;
        (1..=plans).contains(&number).then(|| number - 1)
    }

    /// Parse a JSON record; malformed input is `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

/// Option labels for a shortlist: `"1"`..`"n"`.
#[must_use]
pub fn labels(plans: &[Plan]) -> Vec<String> {
    (1..=plans.len()).map(|number| number.to_string()).collect()
}

fn kind_name(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Bomber => "bomber",
        UnitKind::Banner => "banner",
        UnitKind::Knight => "knight",
    }
}

/// The unit-perspective prompt. `belief` must already be the acting unit's belief state.
#[must_use]
pub fn prompt(belief: &GameState, rules: &Ruleset, plans: &[Plan]) -> Option<String> {
    let mut text = packet(belief, rules, "Pick the best plan")?;
    text.push_str("Plans:\n");
    for (index, plan) in plans.iter().enumerate() {
        let _ = writeln!(text, "{}. {}", index + 1, plan.summary());
    }
    text.push_str("Best plan number:");
    (text.len() <= MAX_PROMPT_BYTES).then_some(text)
}

/// Model labels for the posture call, in [`Posture::ALL`] order. Each starts with a
/// distinct word so the worker scores distinct first tokens.
pub const POSTURE_LABELS: [&str; 3] = ["advance", "retreat", "end"];
/// Model label for "end the turn now" in the route call.
pub const END_TURN_LABEL: &str = "0";

/// Call 1: the unit's own view and the three postures; no move list.
#[must_use]
pub fn posture_prompt(belief: &GameState, rules: &Ruleset) -> Option<String> {
    let mut text = packet(belief, rules, "Choose a posture")?;
    text.push_str(
        "Postures:\n- advance: close in, set up or deal damage, never end at lethal risk\n\
         - retreat: get safe, leave threat ranges, fields and bomb cells\n\
         - end: end the turn now and do nothing\nPosture:",
    );
    (text.len() <= MAX_PROMPT_BYTES).then_some(text)
}

/// Call 2: the same view, the chosen posture and its numbered routes; `0` ends the turn.
/// `note` says why fewer routes than usual exist.
#[must_use]
pub fn route_prompt(
    belief: &GameState,
    rules: &Ruleset,
    posture: Posture,
    routes: &[Plan],
    note: Option<&str>,
) -> Option<String> {
    let mut text = packet(belief, rules, "Choose a route")?;
    let _ = writeln!(text, "Posture: {}", posture.label());
    text.push_str("Routes:\n");
    for (index, route) in routes.iter().enumerate() {
        let _ = writeln!(
            text,
            "{}. {}{}: {}",
            index + 1,
            posture.route_prefix(),
            index + 1,
            route.summary()
        );
    }
    let _ = writeln!(text, "{END_TURN_LABEL}. End turn");
    if let Some(note) = note {
        let _ = writeln!(text, "Note: {note}.");
    }
    text.push_str("Best route number:");
    (text.len() <= MAX_PROMPT_BYTES).then_some(text)
}

/// Route-call labels: `1`..`n`, then [`END_TURN_LABEL`].
#[must_use]
pub fn route_labels(routes: &[Plan]) -> Vec<String> {
    (1..=routes.len())
        .map(|number| number.to_string())
        .chain(std::iter::once(END_TURN_LABEL.to_owned()))
        .collect()
}

/// The acting unit's own view: itself, the other living units by role and the bombs
/// its team can see. It holds no history, no RNG and no opponent-hidden bomb.
fn packet(belief: &GameState, rules: &Ruleset, task: &str) -> Option<String> {
    let unit = belief.active()?;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "BBK tactics on a {0}x{0} grid. {task} for {1}, a {2} of team {3}.",
        rules.board_size,
        unit.id,
        kind_name(unit.kind),
        unit.team.label()
    );
    let _ = writeln!(
        text,
        "You: cell {},{} health {} shield {} AP {}.",
        unit.cell.x, unit.cell.y, unit.health, unit.shield, unit.ap
    );
    text.push_str("Units:\n");
    for other in belief
        .units
        .iter()
        .filter(|other| other.alive && other.id != unit.id)
    {
        let side = if other.team == unit.team {
            "ally"
        } else {
            "enemy"
        };
        let field = if other.field_active { " field on" } else { "" };
        let _ = writeln!(
            text,
            "- {side} {} at {},{} health {} shield {}{field}",
            kind_name(other.kind),
            other.cell.x,
            other.cell.y,
            other.health,
            other.shield
        );
    }
    let own_bombs: Vec<_> = belief
        .bombs
        .iter()
        .filter(|bomb| bomb.team == unit.team)
        .collect();
    for bomb in own_bombs {
        let _ = writeln!(text, "- your bomb at {},{}", bomb.cell.x, bomb.cell.y);
    }
    Some(text)
}
