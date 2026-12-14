//! Temporal relation projection for one snapshot.
//!
//! Relations are materialized per closed turn (bounded: at six units there are at most
//! 30 directed unit pairs). Cell reachability stays in memory; only occupancy and hazard
//! edges are written. Snapshots plus causal events remain the replay authority.

use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;

use super::rules::GameState;

/// Version of relation payloads.
pub const RELATION_VERSION: u16 = 1;

/// Who may read a relation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Public,
    Team(Team),
}

/// One directed relation between two entities.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Relation {
    pub kind: &'static str,
    pub from: String,
    pub to: String,
    pub visibility: Visibility,
    pub props: serde_json::Value,
}

/// Entities with stable IDs: units, fields, ghosts and bombs.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entity {
    pub id: String,
    pub kind: &'static str,
    pub visibility: Visibility,
}

/// AP to stand next to `to`, honouring the Knight's free step. `None` when the unit
/// cannot move (rooted Banner).
fn approach_ap(state: &GameState, rules: &Ruleset, from: &str, to: &str) -> Option<u32> {
    let unit = state.unit(from)?;
    let target = state.unit(to)?;
    if unit.kind == UnitKind::Banner && unit.field_active {
        return None;
    }
    let steps = u32::from(unit.cell.distance(target.cell)).saturating_sub(1);
    let free = if unit.kind == UnitKind::Knight {
        u32::from(rules.knight_free_steps)
    } else {
        0
    };
    Some(steps.saturating_sub(free) * u32::from(rules.move_cost))
}

/// Entities present in this snapshot (defeated units are retained).
#[must_use]
pub fn entities(state: &GameState) -> Vec<Entity> {
    let mut out = Vec::new();
    for unit in &state.units {
        out.push(Entity {
            id: unit.id.clone(),
            kind: "unit",
            visibility: Visibility::Public,
        });
        if unit.kind == UnitKind::Banner {
            out.push(Entity {
                id: format!("{}/field", unit.id),
                kind: "field",
                visibility: Visibility::Public,
            });
            for ghost in &unit.ghosts {
                out.push(Entity {
                    id: format!("{}/ghost{}", unit.id, ghost.slot),
                    kind: "ghost",
                    visibility: Visibility::Public,
                });
            }
        }
    }
    for bomb in &state.bombs {
        out.push(Entity {
            id: bomb.id.clone(),
            kind: "bomb",
            visibility: Visibility::Team(bomb.team),
        });
    }
    out
}

/// Relations of the snapshot: occupancy, unit pairs, fields, ghosts and threats.
#[must_use]
pub fn relations(state: &GameState, rules: &Ruleset) -> Vec<Relation> {
    let mut out = Vec::new();
    let alive: Vec<_> = state.units.iter().filter(|unit| unit.alive).collect();
    for unit in &alive {
        out.push(Relation {
            kind: "occupies",
            from: unit.id.clone(),
            to: format!("cell:{}:{}", unit.cell.x, unit.cell.y),
            visibility: Visibility::Public,
            props: json!({"x": unit.cell.x, "y": unit.cell.y}),
        });
    }
    for unit in &alive {
        for other in &alive {
            if unit.id == other.id {
                continue;
            }
            let dx = i16::from(other.cell.x) - i16::from(unit.cell.x);
            let dy = i16::from(other.cell.y) - i16::from(unit.cell.y);
            let enemy = unit.team != other.team;
            out.push(Relation {
                kind: "relative_to",
                from: unit.id.clone(),
                to: other.id.clone(),
                visibility: Visibility::Public,
                props: json!({
                    "dx": dx,
                    "dy": dy,
                    "distance": unit.cell.distance(other.cell),
                    "stance": if enemy { "enemy" } else { "ally" },
                    "approach_ap": approach_ap(state, rules, &unit.id, &other.id),
                }),
            });
            if enemy && unit.kind == UnitKind::Knight {
                let distance = unit.cell.distance(other.cell);
                if distance <= rules.knight_attack_range + 1 {
                    out.push(Relation {
                        kind: "threatens",
                        from: unit.id.clone(),
                        to: other.id.clone(),
                        visibility: Visibility::Public,
                        props: json!({"attack": "knight", "range": rules.knight_attack_range,
                            "damage": rules.knight_attack_damage, "distance": distance}),
                    });
                }
            }
            if (enemy || rules.acquires_ghosts)
                && unit.kind == UnitKind::Banner
                && unit.field_active
            {
                let distance = unit.cell.distance(other.cell);
                if distance <= state.field_radius(rules) {
                    let mut props = json!({"distance": distance});
                    if rules.acquires_ghosts {
                        props["enemy"] = json!(enemy);
                    }
                    out.push(Relation {
                        kind: "inside_field",
                        from: other.id.clone(),
                        to: format!("{}/field", unit.id),
                        visibility: Visibility::Public,
                        props,
                    });
                }
            }
        }
        for ghost in &unit.ghosts {
            let mut props = json!({"ready": ghost.ready, "reset_epoch": ghost.reset_epoch});
            if rules.acquires_ghosts {
                props["pending"] = json!(ghost.pending);
            }
            out.push(Relation {
                kind: "controls_ghost",
                from: unit.id.clone(),
                to: format!("{}/ghost{}", unit.id, ghost.slot),
                visibility: Visibility::Public,
                props,
            });
        }
    }
    for bomb in &state.bombs {
        for unit in &alive {
            let distance = bomb.cell.distance(unit.cell);
            if distance <= rules.bomb_splash_radius {
                let damage = if distance == 0 {
                    rules.bomb_center_damage
                } else {
                    rules.bomb_splash_damage
                };
                out.push(Relation {
                    kind: "blast_exposure",
                    from: bomb.id.clone(),
                    to: unit.id.clone(),
                    visibility: Visibility::Team(bomb.team),
                    props: json!({"distance": distance, "damage": damage,
                        "fuse_ends_turn": bomb.fuse_ends_turn}),
                });
            }
        }
    }
    out
}
