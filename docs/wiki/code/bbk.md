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

The companion reports `AppPhase` through `apps_list` after probing BBK storage. The native client polls while Workstation Status or Apps is open.

## Rules

New games use `fleetworks_contracts::bbk::RULESET_V3`. Sessions store their ruleset, and V1 and V2 retain their original mechanics and canonical hashes.

| Area | V3 (new sessions) | V1 differences |
| --- | --- | --- |
| Board | 14×14 open field, orthogonal steps, Manhattan ranges; units block movement, bombs do not | same |
| Rosters | 1–3 units per player, any mix; locked order; first player drawn 50/50 once and recorded | same |
| Turn | 5 AP; one step costs 1 AP; End Turn keeps unused AP unspent. **The match's first unit turn has 3 AP** | 5 AP on every turn |
| Knight | Starts with **0** shields, max **3**; first step each own turn is free; attack 1 AP, range 1, 1 damage, **at most 2 attacks per own turn** (the count resets at turn start); **+1 shield at own turn end if it made no attack that turn** | starts with 1 shield, max 5; no attack cap; +1 shield if it took no damage |
| Bomber | Plant **2 AP**, range 2; throw 3 AP, range **3**. Throw: **2** to the target cell, 1 within radius 1. Planted bomb: 2 at center, 1 within radius 1, on entry or when its fuse ends after **3** completed unit turns (placement turn excluded) | plant 3 AP; throw range 2, 1 damage; fuse 2 |
| Bomb center hit | A Knight on the center cell (planted center or thrown target) **loses all shields before damage**; splash is absorbed by shields as before | shields absorb |
| Bomb visibility | Both players see it during the planting turn; then only the owner | same |
| Banner | Field on 3 AP (roots the Banner), off **0 AP**; radius **2**; one starting ghost and one permanent ghost per qualifying defeat. Ready ghosts each have one entry charge and can attack at turn end | off 1 AP; radius 3 |
| Ghost hit | 1 damage, **25%** Frighten chance and −1 starting AP on the target's next own turn; does not stack | 30% |
| Sudden death | From global unit turn 60 (the session's `turn` counter), every Banner field radius shrinks by 1 at each round start (every 2 unit turns, minimum 1; event `sudden_death`). If no unit takes damage for 5 rounds (10 unit turns, counted from turn 59 at the earliest), the game ends on total remaining health; equal totals are a draw | none |
| End | Last player with a surviving unit wins; simultaneous elimination is a draw | same |

V2 starts with two ghosts per Banner, rolls Frighten at 40%, and has no ghost acquisition. V1 also starts with two ghosts and rolls at 30%.

A qualifying defeat can be on either team and from any damage source. Each living Banner with an active field covering the defeat tile gains one ghost. One defeat can reward multiple Banners. The engine resolves simultaneous damage before deciding which field owners survived. A new ghost stays pending until its Banner's next turn, then gets the same entry and turn-end behavior as its other ghosts. Deactivating the field preserves acquired ghosts. `GhostAcquired` records the defeated unit, Banner, new ghost and count for replay.

### Balance calibration

The v2 numbers come from the owner's rulings plus seeded self-play calibration: deterministic top-plan policy, every equal-size mix (82 pairings over 1v1, 2v2 and 3v3), 40 games per pairing (2 initiative orders × 2 seats × 10 seeds), 300-turn limit. Calibration changed four numbers, one per kept iteration: throw damage 1→2, first-turn AP 4→3, Knight start shield 1→0, field radius 3→2.

| Measure | v1 | v2 |
| --- | --- | --- |
| Mirror first-player win (all sizes) | 70% | 60% |
| Cross-mix pairings won >65% (of 63) | 58 | 31 |
| Every unit type in a top-3 roster of each size | yes, Knight-heavy | yes |
| Stalled at 300 turns (of 3280) | 103 | 0 |
| Median length (unit turns) | 19 | 22 |

The documented V2 calibration missed the 45–55% mirror initiative target and still showed dominant matchups. V3 aims for lower opening Banner damage and stronger area control around later defeats. Evaluate Banner 1v1 viability and overlapping fields separately from inherited V2 imbalance. Longer survival also gives a Banner more chances to accumulate ghosts, so the win rate by ghost count measures association.

## Movement and AP spending in the client

- Drag from the active unit to trace a path cell by cell. The panel shows `Path N AP of M` live (Knight free step included). Units block the trace and it stops at the AP budget. Releasing never moves.
- Clicking a cell traces the straight path to it. Arrow keys trace from the keyboard; Enter opens the confirm card; Escape clears.
- **Every AP spend** (path, attack, plant, throw, field on/off) opens a confirm card with its cost and the AP left. Only **Confirm** sends. **End turn** is not an AP spend and sends directly.
- The P1/P2 switch changes only what this client shows.

A third Knight attack is rejected with `attack_limit` and spends nothing. The client disables **Attack** with that reason, and the planner never proposes a third attack.

## Auto pilot

Toggle **Auto pilot** per unit during setup. A ready Embedded BBK service runs its own decision engine on the CPU. The engine uses a deterministic route if the weights are missing, corrupt, or incompatible. The same controls work offline with the Assistant disabled.

The planner generates a bounded set of complete routes from the acting team's view, including End Turn. Its inputs exclude hidden bombs, private opponent decisions, and the engine's RNG checkpoint. The shared 256 → 128 → 64 → 1 FP32 network scores each route. The best route in each posture supplies its posture score, and the engine applies the highest-ranked route. The service replans after a committed interruption or rejection when it still owns the turn.

The native board shows each unit's class. Human players trace or target on the board. The dedicated Unit Controls section on the right shows AP, available actions and inline confirmation. The adjacent narration shows the active unit's profile and turn progress. It reads revision-scoped Observe, Posture, Route, Execute and Published events over private IPC. Execution rows come from committed actions and include ghost acquisitions. Candidate projections and raw ranking scores belong to the acting side. The other side sees the public actions. Completed turns can be reviewed from the pagination dots or Data → BBK.

Data → BBK stores numerical policy records as V3, including checksum, feature and planner versions, candidate scores, estimated outcomes, selections and fallback status. The timeline links the choice to executed or interrupted actions and recorded effects. V2 records retain their original GPT-2 diagnostic fields. Numerical policy scores are ranking values.

### Policy installation and training

The companion reads `bbk-policy.f32` from its workstation state root once at startup. The file carries its ruleset, feature schema, planner version and SHA-256 digest. Install a qualified `candidate-policy.bbk` checkpoint as `bbk-policy.f32` when deploying weights. Candidate builds work with the fallback before a checkpoint passes evaluation.

The `bbk-trainer` binary runs staged, seeded calibration, generates training data with bounded information-set search, trains the network on CPU, and evaluates it using held-out games. GitHub Actions runs a small smoke pipeline on matching PR changes. The **BBK policy calibration and training** workflow provides an opt-in training run and retains balance, training, and assessment artifacts. See the [trainer guide](../../../tools/bbk-trainer/README.md) for commands and balance results.

## Service and storage

- `argos_osint_api::bbk::BbkService` serializes each session, validates turn, controller epoch, AP and rules, and commits each atomic action before acknowledging it. Retrying a committed request ID reconciles its accepted steps with the live board without applying them again. An Auto pilot retry also restores the batch's saved decisions in the requested perspective. A stale revision is rejected without spending AP or drawing RNG.
- Tables (schema version 17): `bbk_session` (private live head), `bbk_turn` (immutable end-of-turn snapshot + canonical hash), `bbk_action`, `bbk_decision` (one Auto pilot selection per row, keyed by the revision its shortlist was issued at; written right after the plan's actions commit, so a lost write only reads as "not recorded"), `bbk_event` (ordered causal log), `bbk_entity`, `bbk_relation` (versioned per-turn relations: occupies, relative_to, inside_field, controls_ghost, threatens, blast_exposure, and V3 ghost acquisition).
- Views are projected before serialization. They never carry the RNG checkpoint, the hash, or an opponent's hidden bomb. Sessions are scoped to the registered workstation.
- BBK tables sit outside the OSINT memory graph and its retention policies.

## Timeline frames

The timeline shows each turn's end snapshot and an **event n of m** label. Stepping events derives intermediate frames from the previous turn's end snapshot plus this turn's recorded events (`SessionView::apply_recorded`); it applies recorded outcomes only and never runs rules or draws randomness.

While a game is active, earlier-turn boards and event details hide the opposing player's planted bomb squares. The event list still records that a unit planted a bomb. Completed timelines show the recorded planting details.

## Verification

- `bbk-trainer` tests and the calibration, training and evaluation workflow exercise the same pure game and policy modules used by the companion.
- `fleetworks-contracts` covers V3 events, legacy decision projection and typed progress IPC.
- `argos-osint-api` and the Embedded storage tests cover fallback, policy selection, replay, owner isolation and redaction. `argos-api-host` parity covers private Apps routes and the equivalent Distributed 404 responses.
- Native BBK tests and Rune scenes exercise the production setup, board, turn narration and timeline at 1280×800 and 640×480.
