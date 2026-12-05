# BBK app (Bombs, Banners & Knights)

[Code route](index.md) · [Fleetworks](fleetworks.md) · [Storage](storage.md)

BBK is the first Fleetworks **app**. It runs inside the Embedded companion on the companion's existing repository, namespace and database. The native client reaches it over private IPC. There are no distributed components: Distributed gateways have no Apps routes and answer 404.

[![BBK app flow](../../diagrams/bbk-flow.svg)](../../diagrams/bbk-flow.html)

## Where it appears

| Surface | Behavior |
| --- | --- |
| **Apps** tab | A primary destination (shortcut ⌘7 / Ctrl+7) shown when the Embedded backend serves apps to a registered workstation. Lists only apps whose service reports `ready`. |
| Workstation Status | An **Apps** row below Active work and Activity. Same health gate. Starting or unavailable apps are not listed; the row says why. |
| Data → **BBK** | A collection beside Actors. Paged sessions, newest first, then a read-only timeline. |

Health follows the Inbox Assistant pattern: the companion reports `AppPhase` (`starting`, `ready`, `unavailable`) through `apps_list`, and the client polls it every 5 seconds while Workstation Status or Apps is open.

## Rules (ruleset v1)

All numbers live in `fleetworks_contracts::bbk::RULESET_V1`.

| Area | v1 value |
| --- | --- |
| Board | 14×14 open field, orthogonal steps, Manhattan ranges; units block movement, bombs do not |
| Rosters | 1–3 units per player, any mix; locked order; first player drawn 50/50 once and recorded |
| Turn | 5 AP; one step costs 1 AP; End Turn keeps unused AP unspent |
| Knight | Starts with 1 shield (max 5); first step each own turn is free; attack 1 AP, range 1, 1 damage; +1 shield at own turn end if undamaged |
| Bomber | Plant or throw 3 AP, range 2. Throw: 1 to the target cell, 1 within radius 1. Planted bomb: 2 at center, 1 within radius 1, on entry or when its fuse ends after 2 completed turns |
| Bomb visibility | Both players see it during the planting turn; then only the owner |
| Banner | Field on 3 AP (roots the Banner), off 1 AP; radius 3; two ghosts with one entry charge each until the Banner's next turn starts; both ghosts also attack at the Banner's turn end |
| Ghost hit | 1 damage, 30% Frighten chance: −1 starting AP on the target's next own turn; does not stack |
| End | Last player with a surviving unit wins; simultaneous elimination is a draw |

Turn end resolves Banner attacks, expiring bombs, Knight recovery, status expiry, then the outcome, and snapshots before the next start.

## Movement and AP spending in the client

- Drag from the active unit to trace a path cell by cell. The panel shows `Path N AP of M` live (Knight free step included). Units block the trace and it stops at the AP budget. Releasing never moves.
- Clicking a cell traces the straight path to it. Arrow keys trace from the keyboard; Enter opens the confirm card; Escape clears.
- **Every AP spend** (path, attack, plant, throw, field on/off) opens a confirm card with its cost and the AP left. Only **Confirm** sends. **End turn** is not an AP spend and sends directly.
- The P1/P2 switch changes only what this client shows.

## Auto pilot

Each roster row has its own **Auto pilot** switch, off by default, bound to the unit ID. Auto pilot runs only while the existing Assistant setting is on and its phase is `ready` (`AutopilotAvailability::from_assistant`). Otherwise the switches are disabled with the reason and an **Open Settings** action, and Auto pilot units play manually. The companion plans from the unit's own belief state (hidden bombs removed, no RNG). This release runs the top deterministic plan and records it as `fallback`; model selection through the Inbox model owner is not wired yet.

## Service and storage

- `argos_osint_api::bbk::BbkService` serializes each session, validates turn, controller epoch, AP and rules, and commits each atomic action before acknowledging it. A retried request ID returns the earlier result. A stale revision is rejected without spending AP or drawing RNG.
- Tables (schema version 17): `bbk_session` (private live head), `bbk_turn` (immutable end-of-turn snapshot + canonical hash), `bbk_action`, `bbk_event` (ordered causal log), `bbk_entity`, `bbk_relation` (versioned per-turn relations: occupies, relative_to, inside_field, controls_ghost, threatens, blast_exposure).
- Views are projected before serialization. They never carry the RNG checkpoint, the hash, or an opponent's hidden bomb. Sessions are scoped to the registered workstation.
- BBK tables sit outside the OSINT memory graph and its retention policies.

## Tests

- `argos-osint-core` lib: `bbk::tests` (rules, timing, visibility, replay, planner determinism) and `storage::bbk::tests` (embedded commit, stale writer, owner isolation, paging).
- `fleetworks-contracts` lib: `bbk::tests`, `ipc::tests::bbk_operations_round_trip_through_typed_routes`.
- `argos-osint-api` lib: `context_boundary::tests::apps_routes_require_registered_context_and_never_fall_back_to_global_read`.
- `fleetworks-desktop` lib: `bbk::tests` (drag trace, confirm gate, Auto pilot fallback, health-gated listing, headless Runtime scenes at 1280×800 and 640×480).
- `services/api-host/tests/http_ipc_parity.rs`: BBK over IPC, 404 over Distributed HTTP.
- Fixture scenes: `bbk-workstation-apps`, `bbk-apps`, `bbk-apps-starting`, `bbk-setup`, `bbk-game`, `bbk-trace`, `bbk-confirm`, `bbk-target`, `bbk-autopilot`, `bbk-hidden-bomb-p2`, `bbk-ghost-entry`, `bbk-sessions`, `bbk-timeline`.
