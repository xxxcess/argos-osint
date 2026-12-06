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

## Rules (ruleset v2)

All numbers live in `fleetworks_contracts::bbk::RULESET_V2`, which new sessions use. `RULESET_V1` stays for replaying sessions recorded under it: each session keeps its own `ruleset` version, and v1 states serialize and hash as before.

| Area | v2 (new sessions) | v1 (replay only) |
| --- | --- | --- |
| Board | 14×14 open field, orthogonal steps, Manhattan ranges; units block movement, bombs do not | same |
| Rosters | 1–3 units per player, any mix; locked order; first player drawn 50/50 once and recorded | same |
| Turn | 5 AP; one step costs 1 AP; End Turn keeps unused AP unspent. **The match's first unit turn has 3 AP** | 5 AP on every turn |
| Knight | Starts with **0** shields, max **3**; first step each own turn is free; attack 1 AP, range 1, 1 damage, **at most 2 attacks per own turn** (the count resets at turn start); **+1 shield at own turn end if it made no attack that turn** | starts with 1 shield, max 5; no attack cap; +1 shield if it took no damage |
| Bomber | Plant **2 AP**, range 2; throw 3 AP, range **3**. Throw: **2** to the target cell, 1 within radius 1. Planted bomb: 2 at center, 1 within radius 1, on entry or when its fuse ends after **3** completed unit turns (placement turn excluded) | plant 3 AP; throw range 2, 1 damage; fuse 2 |
| Bomb center hit | A Knight on the center cell (planted center or thrown target) **loses all shields before damage**; splash is absorbed by shields as before | shields absorb |
| Bomb visibility | Both players see it during the planting turn; then only the owner | same |
| Banner | Field on 3 AP (roots the Banner), off **0 AP**; radius **2**; two ghosts with one entry charge each until the Banner's next turn starts; both ghosts also attack at the Banner's turn end | off 1 AP; radius 3 |
| Ghost hit | 1 damage, **40%** Frighten chance: −1 starting AP on the target's next own turn; does not stack | 30% |
| Sudden death | From global unit turn 60 (the session's `turn` counter), every Banner field radius shrinks by 1 at each round start (every 2 unit turns, minimum 1; event `sudden_death`). If no unit takes damage for 5 rounds (10 unit turns, counted from turn 59 at the earliest), the game ends on total remaining health; equal totals are a draw | none |
| End | Last player with a surviving unit wins; simultaneous elimination is a draw | same |

Turn end resolves Banner attacks, expiring bombs, Knight recovery, status expiry, then the outcome (including the sudden-death health count), and snapshots before the next start.

### Balance calibration

The v2 numbers come from the owner's rulings plus seeded self-play calibration: deterministic top-plan policy, every equal-size mix (82 pairings over 1v1, 2v2 and 3v3), 40 games per pairing (2 initiative orders × 2 seats × 10 seeds), 300-turn limit. Calibration changed four numbers, one per kept iteration: throw damage 1→2, first-turn AP 4→3, Knight start shield 1→0, field radius 3→2.

| Measure | v1 | v2 |
| --- | --- | --- |
| Mirror first-player win (all sizes) | 70% | 60% |
| Cross-mix pairings won >65% (of 63) | 58 | 31 |
| Every unit type in a top-3 roster of each size | yes, Knight-heavy | yes |
| Stalled at 300 turns (of 3280) | 103 | 0 |
| Median length (unit turns) | 19 | 22 |

Two targets are not met: mirror first-player 45–55% and no mix above 65%. Spawn cells are fixed and mirrored and the policy is deterministic, so Frighten rolls are the only randomness, results cluster at 0/25/50/75/100%, and a 1v1 mirror always goes to the unit that strikes first.

## Movement and AP spending in the client

- Drag from the active unit to trace a path cell by cell. The panel shows `Path N AP of M` live (Knight free step included). Units block the trace and it stops at the AP budget. Releasing never moves.
- Clicking a cell traces the straight path to it. Arrow keys trace from the keyboard; Enter opens the confirm card; Escape clears.
- **Every AP spend** (path, attack, plant, throw, field on/off) opens a confirm card with its cost and the AP left. Only **Confirm** sends. **End turn** is not an AP spend and sends directly.
- The P1/P2 switch changes only what this client shows.

A third Knight attack is rejected with `attack_limit` and spends nothing. The client disables **Attack** with that reason, and the planner never proposes a third attack.

## Auto pilot

Each roster row has its own **Auto pilot** switch, off by default, bound to the unit ID. Auto pilot runs only while the existing Assistant setting is on and its phase is `ready` (`AutopilotAvailability::from_assistant`). Otherwise the switches are disabled with the reason and an **Open Settings** action, and Auto pilot units play manually.

### Two decisions per turn: posture, then route

Everything below comes from the acting unit's own belief state (opponent-hidden bombs removed, no RNG, no future rolls). Rulesets v1 and v2 are unchanged, so recorded sessions replay as before; the new planner logic is versioned as `planner::ROUTE_VERSION` 1.

1. **Posture (model call 1).** The prompt (`autopilot::posture_prompt`) is the unit's view: itself, the other living units by role and its team's bombs, with no move list. The model picks `advance`, `retreat` or `end`, shown as `ADVANCE`, `RETREAT`, `END_TURN`.
2. **Route (model call 2).** The planner computes up to 4 distinct routes for that posture (`planner::routes`, at least 3 when the board allows). The prompt (`autopilot::route_prompt`) lists them as `1. A1: …` (or `R1`) plus `0. End turn`. When fewer than 3 exist, it says how many and why, e.g. `Note: only 2 distinct retreat routes: few reachable cells (blocked by units, the board edge or AP).` END_TURN is an option in both calls. A posture of END_TURN skips call 2.

| | ADVANCE | RETREAT |
| --- | --- | --- |
| Objective | Team value (the existing integer scoring) + 25 per cell closer to the nearest enemy − 120 per point of damage the unit could take before its next turn | 100 per own health and shield point − 120 per threat point + 40 per cell from the nearest enemy (cap 8) − 15 per cell from the nearest ally (cap 8) − field exposure |
| Rejected | Any route ending at expected lethal risk (threat ≥ health + shield), and routes that neither close in, deal damage nor act | Routes that end closer to the nearest enemy, and routes that do not move or act |

Threat is what the unit's team can see: enemy Knights within one turn's reach (2 attacks), enemy Bombers within move plus throw range 3, active enemy fields, and known enemy bombs. **Distinct** means a different end cell and either a different path class (left, right or straight of the line to the nearest enemy) or different actions. Each route is a full turn (moves and actions within AP, the attack cap and the free step) ending in END_TURN, found with the same beam and expansion limits as before, ranked by the posture's objective. The planner's own posture (`planner::best_posture`) is the one whose top route leaves the team best off, with ending the turn as the bar.

**Fallback per stage.** Call 1 fails: the planner's posture, then call 2 still asks the model. Call 2 fails: that posture's top route (END_TURN when it has none). Each stage records its own `fallback` reason: `busy`, `timeout`, `malformed`, `not_negotiated`, `unavailable` (no model attached), `single_plan`, `error`. The record's `source` is `autopilot` only when both stages were the model's picks.

The worker scores one first token per label in a single forward pass (`choose`); it never generates free text for a choice. It negotiates the command with `FLEETWORKS_QA_CHOICE=1` and reports `choice: true` in its two-pass ready reply, so older packs never receive it.

**Context.** The packed model is GPT-2 small: `n_positions` 1024 (`QA_GPT2_POSITIONS`). The worker counts prompt tokens with its own tokenizer and returns the count with each choice; the card shows `Tokens: <prompt>/<limit>` and, on the route stage, `(+40 for the reason)`. The prompts hold no history, only current tactical facts; prompts over 4096 bytes are refused before they reach the model.

### What Auto pilot received, thought and wrote

Every selection writes one versioned `AutopilotDecision` record (`v: 2`; records of another version read as "not recorded"), and the client shows it in two places:

- **Live game:** an **Auto pilot** card in the side panel holds the newest decision of the viewer's side. Its toggle (keyboard: Tab to it, then Space) expands both stages. The other side's newest decision appears only as one line: `hidden (opponent's Auto pilot)`.
- **Data → BBK timeline:** each recorded decision gets an expandable row right after the first Auto pilot action it caused. An Auto pilot turn recorded before these records existed shows `Auto pilot input and output: not recorded.`

Each stage (`DecisionStage`) shows:

| Section | Shown as |
| --- | --- |
| **Received** | The prompt exactly as sent, capped at 8 KB, with **Copy prompt**. When nothing was sent, the reason. |
| **Thought** | On the route stage, the written reason first: `Reason (model text): …`, or `No reason: <cause>` plus `Scores only (no written reasoning).` Then every option ranked by its first-token logit with the planner score beside it: `ADVANCE · 54.6% · logit 1.83 · planner -130`. Then `Tokens: 164/1024 (+40 for the reason)` and `Latency: choice 290 ms · reason 640 ms`. |
| **Wrote** | The worker's answer and the validated record, e.g. `Answer 2 -> {"v":2,"decision":"D18_2","stage":"route","choice":"A2"}`; then `A2 · model · 290 ms` or `A1 · fallback (worker busy) · 0 ms`. |

Then **Steps that ran**: each step of the chosen route marked `ran` or `cut short`. A route is cut short when an interruption (damage, defeat, game end) or a rejection stops it; the replan after an interruption is its own record.

**The written reason.** After the route is picked by the model (or END_TURN at the posture), the companion sends the same worker an isolated `reason` command: that stage's prompt, the model's answer and `Reason for <choice>:`. The worker writes greedily up to 40 tokens and stops at the first sentence end or its 2 s budget (`QaReasonRequest`); the companion backstop is 3 s. It uses `try_lock` like `choose`, so a busy worker means `No reason: worker busy` and never a wait on an Inbox turn. It runs alongside the route: the actions commit while the reason is written, and the reason never changes the choice. The text is reduced to plain one-sentence text of at most 320 bytes (`qa_plain_reason`). Fallback picks ask for no reason. The receipt returns once the reason is in or its budget ends, so a live Auto pilot turn can take up to about 2 s longer. The `reason` command ships with `choose` and uses the same `choice` negotiation.

Privacy: the record is the acting unit's own view. The companion projects it before serialization (`AutopilotDecision::project`): the other side's copy keeps only the unit, turn, revision and source, with `hidden: true`. The prompts are built from the unit's belief state, so they never hold the RNG checkpoint or an opponent-hidden bomb. The worker's typed failure (`FallbackReason`) travels inside its error, so the reason survives the companion boundary.

## Service and storage

- `argos_osint_api::bbk::BbkService` serializes each session, validates turn, controller epoch, AP and rules, and commits each atomic action before acknowledging it. A retried request ID returns the earlier result. A stale revision is rejected without spending AP or drawing RNG.
- Tables (schema version 17): `bbk_session` (private live head), `bbk_turn` (immutable end-of-turn snapshot + canonical hash), `bbk_action`, `bbk_decision` (one Auto pilot selection per row, keyed by the revision its shortlist was issued at; written right after the plan's actions commit, so a lost write only reads as "not recorded"), `bbk_event` (ordered causal log), `bbk_entity`, `bbk_relation` (versioned per-turn relations: occupies, relative_to, inside_field, controls_ghost, threatens, blast_exposure).
- Views are projected before serialization. They never carry the RNG checkpoint, the hash, or an opponent's hidden bomb. Sessions are scoped to the registered workstation.
- BBK tables sit outside the OSINT memory graph and its retention policies.

## Timeline frames

The timeline shows each turn's end snapshot and an **event n of m** label. Stepping events derives intermediate frames from the previous turn's end snapshot plus this turn's recorded events (`SessionView::apply_recorded`); it applies recorded outcomes only and never runs rules or draws randomness.

## Tests

- `argos-osint-core` lib: `bbk::tests` (two-stage planner: `each_posture_offers_three_or_more_distinct_routes_and_end_turn_stays_separate`, `boxed_in_units_get_fewer_routes_and_the_reason`, `an_advance_never_ends_at_expected_lethal_risk`; rules, timing, visibility, replay, planner determinism, v2 rulings: attack cap, shield strip, recovery, ranges, costs, first-turn AP, sudden-death shrink and health count, v1 replay unchanged) and `storage::bbk::tests` (embedded commit, stale writer, owner isolation, paging, decision record round trip and version skip).
- `fleetworks-contracts` lib: `bbk::tests` (including `autopilot_decisions_hide_from_the_other_side_cap_packets_and_round_trip`), `ipc::tests::bbk_operations_round_trip_through_typed_routes`.
- `argos-osint-api` lib: `context_boundary::tests::apps_routes_require_registered_context_and_never_fall_back_to_global_read`.
- `fleetworks-desktop` lib: `bbk::tests` (drag trace, confirm gate, attack cap, Auto pilot fallback, Auto pilot card and timeline rows with input, output, fallback reason, hidden opponent and keyboard toggle, health-gated listing, timeline frames, headless Runtime scenes at 1280×800 and 640×480).
- `argos-api-host` bin: `qa_worker::tests::choice_*` (choice protocol on a fake worker, no waiting on Inbox, negotiation). `argos-osint-api` lib: `bbk::tests::two_stages_pick_a_posture_then_a_route_and_record_both`, `each_stage_falls_back_on_its_own_and_end_turn_is_always_offered`, `the_route_reason_attaches_text_or_why_not_and_never_changes_the_choice` (both stages, per-stage fallback, END_TURN in both calls, reason text, busy, timeout and malformed reasons, tokens, the record and its projection) and, with `embedded`, `the_reason_is_written_after_the_move_commits_and_lands_in_the_record_and_history`. `argos-api-host` bin also runs `qa_worker::tests::reason_*` (plain text, no waiting on Inbox, negotiation).
- `services/api-host/tests/http_ipc_parity.rs`: BBK over IPC, 404 over Distributed HTTP.
- Fixture scenes: `bbk-workstation-apps`, `bbk-apps`, `bbk-apps-starting`, `bbk-setup`, `bbk-game`, `bbk-trace`, `bbk-confirm`, `bbk-target`, `bbk-autopilot`, `bbk-hidden-bomb-p2`, `bbk-ghost-entry`, `bbk-sessions`, `bbk-timeline`, `bbk-showcase` (mid-battle: a ghost hit, a thrown-bomb blast and a live traced path), `bbk-autopilot-io` and `bbk-autopilot-io-route` (the live Auto pilot card expanded, framed on the posture stage and on the route stage, each with Received, Thought, Wrote) and `bbk-autopilot-io-timeline` (a recorded decision expanded in the timeline log). The live board tints this turn's blast cells and ghost-hit units from the recent events.
