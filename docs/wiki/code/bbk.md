# BBK app (Bombs, Banners & Knights)

[Code route](index.md) · [Fleetworks](fleetworks.md) · [Storage](storage.md)

[BBK](../../../apps/fleetworks-bbk) is a standalone Classic game with local saves and replay. For the earlier Embedded implementation, see the [combined player diagram](../../diagrams/bbk-flow.html). [Product readiness](../concepts/product-readiness.md)

## Independent rules and replay checks

The [engine](../../../crates/fleetworks-bbk-engine/src/lib.rs) and [wire types](../../../crates/fleetworks-bbk-contracts/src/lib.rs) build without the desktop, Embedded database, HTTP client or offline trainer. The companion and trainer use the same engine package. Existing callers can still import `argos_osint_core::bbk` and `fleetworks_contracts::bbk`. The standalone player uses its own private SQLite store. The original combined player continues to use Embedded.

```sh
python3 scripts/agent_cargo.py test --locked -p fleetworks-bbk-contracts -p fleetworks-bbk-engine
```

## Moving saved games

With the standalone player installed, pause active Classic games and close BBK.
In Venture, open the BBK hub and select **Migrate workstation saves** while
connected to the registered Embedded workspace. The [handoff guide](../../../crates/fleetworks-migration/README.md)
covers the private backup, retry, verification and rollback. Subsequent writes
block rollback until the two histories can be reconciled.

## Open BBK

Select **BBK** on the Venture product rail. If BBK is missing, use its Venture detail to install it. If BBK is running, the rail brings that window forward.

On the BBK landing page, **New match**, **Local opponent** and **Pass and play** open Classic setup. Choose **Human** or **Local planner** for each unit and select **Start Classic**. **Resume match** loads the latest authorized live revision, and **View in Studio** opens replay for that same match. **Match history** lists saved Classic matches with their timestamps and separate resume and review actions. The [player](../../../apps/fleetworks-bbk/src/view.rs) works offline.

The BBK window shows the board and game controls with a **Settings** cog in the upper right. **Why this move?** reads saved local receipts. On compact windows, **Narration & turns** opens local details.

For analysis in Venture, choose **Workstation → Studio** and select authorized BBK data. The [source adapter](dataset-analysis.md) exposes session summaries and selected closed-turn fields. Play and replay stay in BBK.

## Rules

The standalone player starts **Classic V4** at noon, with per-unit Human or Local planner controllers. Earlier clients can create V3 games through the companion by omitting the V4 configuration. Saved Classic V1–V3 games use their stored rulesets and canonical replay hashes.

In V4, the 14×14 board has one to three connected structures. Structures block movement and line of sight. Lit tiles mark the active unit’s current observation. Last-seen contacts reflect dated observations. The clock advances two hours each completed unit turn, including terminal turns. Sight ranges from five cells at midnight to eight at noon.

| Mode | Availability | Objective |
| --- | --- | --- |
| Classic | Native play and offline training | Elimination and the inherited sudden-death rules |
| Control | Offline training | Hold the central 2×2 zone uncontested at the end of a pair of turns. More points wins at turn 60. |
| Discovery | Offline training | Reveal unique traversable cells. More discovered cells wins at turn 60. |

Elimination can finish any mode. V4 uses the V3 unit roster and costs below, with structure-aware targeting and effects.

| Area | V3 | V1 differences |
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

The standalone Classic board shows the active unit’s visible and remembered squares, public structures and legal movement targets. Select a square with the pointer or focus the board and use the arrow keys. The inspector shows the projected controller, health, shield, action points and available commands. **End turn** advances the current authorized live turn. **Confirm move** and **Cancel** appear for eligible commands when confirmation is enabled. Controller choices are made during setup.

The earlier combined Embedded player used the following controls.

- Movement and turn controls sit below the board. Circles mark Player 1, rounded squares mark Player 2 and a bright outline marks the active unit. On compact screens turn details stack below the controls.
- Drag from the active unit to trace a path cell by cell. The panel shows `Path N AP of M` live (Knight free step included). Units block the trace and it stops at the AP budget. Releasing never moves.
- Clicking a cell traces the straight path to it. Arrow keys trace from the keyboard; Enter opens the confirm card; Escape clears.
- **Every AP spend** (path, attack, plant, throw, field on/off) opens a confirm card with its cost and the AP left. Only **Confirm** sends. **End turn** is not an AP spend and sends directly.
- The P1/P2 switch changes only what this client shows.

A third Knight attack is rejected with `attack_limit` and spends nothing. The client disables **Attack** with that reason, and the planner never proposes a third attack.

## Auto pilot

The standalone **Local planner** runs offline and uses the engine’s observations and legal action checks. For the earlier Embedded player, use the setup and operator procedures below.

Toggle **Auto pilot** per unit during setup. The companion reports its startup configuration in the app catalog. Setup shows Fleetworks MoE, the legacy checkpoint, Planner only or an unknown pack status for older companions. The worker validates the checkpoint on first use. Check replay for the source of each decision. The Embedded companion prefers Fleetworks MoE for V4 when the hybrid model pack is installed. Its shared encoder and combined dense and routed decision head rank eligible actions from the acting unit’s observations and the public environment. The engine validates and commits one action before the worker advances that unit’s memory. BBK receipts identify the actual model and checkpoint for learned decisions.

The deterministic planner is the training and evaluation baseline. The companion also uses it for legacy rulesets and as a fallback when the model cannot score a V4 decision. Auto pilot runs independently of the Inbox Assistant.

### Local decision activity in Venture

With both apps open in the same workspace, Venture can display a comparison
from the standalone Classic planner. BBK sends this only after the saved
move commits and only for the active planner's authorized perspective.
The display compares the top two proposals or, if the first failed a legal
check, the original leader and the accepted choice. A tie records the
planner's deterministic tie-break. A single ranking supplies one pair of
scores. A legal fallback keeps the original scores and identifies the
changed choice without assigning a new score. Single-option decisions,
manual actions, previews and replay supply no planner comparison.

The local notification carries the mode, two action or route categories,
bounded numeric scores when available, the selected side of the pair,
an earlier preference when available and a reason category. Two routes
can have the same category. The channel excludes command text, target
names, coordinates, identifiers, board snapshots and private receipts.
The comparison stays out of saved games. Delivery is best effort, so a
busy or closed viewer can miss events. BBK works independently.

For a local Rust trainer run on Linux or macOS, opt in by setting
`FLEETWORKS_CLOUD_WORKSPACE` to the workspace ID used by the listening
Venture instance. Omit the variable to leave training activity off.
For example, with a built trainer on the path and the workspace ID
in `WORKSPACE_ID`, these commands exercise the three V4 objectives,
the Rust graph readout and both Discovery V2 teacher and control runs.

```sh
(
  export FLEETWORKS_CLOUD_WORKSPACE="$WORKSPACE_ID"
  bbk-trainer neural-training --mode-suite all --games 3 --seed 42 >/dev/null
  bbk-trainer benchmark-policy --training-games 1 --pairs 2 --seed 42 >/dev/null
  bbk-trainer discovery-v2-training --games 4 --budget 8 --seed 42 >/dev/null
  bbk-trainer discovery-v2-benchmark --games 4 --budget 8 --seed 42 >/dev/null
)
```

The display uses each policy's own units. The planner reports heuristic
points, the Rust graph readout reports logits and the V2 route comparison
uses negative remaining distance to a goal selected from the observed
map. A random choice has no measured ranking. Hidden target placement
and privileged training features stay outside the activity channel.
Trainer stdout retains its usual reports or training examples.

The same opt-in applies to local neural workers and the Kingdoms and
Infiltration evaluation scripts. In the two labs, independent gates can
stop or wait without comparing a probe logit against a gate probability.
Hybrid runs can report a normalized neural rank followed by a blended
score for the same pair. These are different units. Compare the ordering
within each pass. A tie in the first pass supplies no initial preference.
Training scenarios, oracle labels and outcomes are excluded from the
packet. Run latency benchmarks with the display disabled.

### Install, verify, or remove the local MoE pack

The neural comparison workflow produces the `workstation-models` artifact and benchmarks its Fleetworks MoE checkpoint against the Planner. Use an extracted artifact from the companion’s full source revision and the trusted SHA-256 of that artifact’s `SHA256SUMS`. Prepare a local Python virtual environment with CPU PyTorch before starting. [Neural comparison workflow](../../../.github/workflows/bbk-neural.yml)

In Fleetworks Desktop, choose **Workstation → Stop Embedded** and confirm. Set `STATE_ROOT` to the selected Embedded folder, `COMPANION_REVISION` to the companion’s source revision, `PACK_SUMS_SHA256` to the trusted digest, `WORKSTATION_MODELS` to the extracted directory, and `CPU_VENV` to the local virtual environment. From the repository root, run the operator command for the action you want.

```sh
python3 -B scripts/fleetworks_bbk_pack.py --state-root "$STATE_ROOT" install \
  --revision "$COMPANION_REVISION" --pack-sums-sha256 "$PACK_SUMS_SHA256" \
  --workstation-models "$WORKSTATION_MODELS" --cpu-venv "$CPU_VENV"

python3 -B scripts/fleetworks_bbk_pack.py --state-root "$STATE_ROOT" verify \
  --revision "$COMPANION_REVISION" --pack-sums-sha256 "$PACK_SUMS_SHA256"

python3 -B scripts/fleetworks_bbk_pack.py --state-root "$STATE_ROOT" remove
```

Install and verify check the manifest, digests, CPU PyTorch import, and the actual BBK worker’s checkpoint handshake. Keep the virtual environment at its original path. The command checks the pack against the revision you supply. It does not discover the running companion’s source revision or download dependencies. The operator CLI needs a stopped local Embedded workspace and is separate from a desktop install or removal flow.

The CLI preserves unrelated workspace files and the virtual environment. It refuses unmanaged BBK directories and managed directories with extra files. An existing manually installed `imitated.pt` pack remains loadable. Move any manually managed pack out of `models/bbk` before using the installer. To change the pack or virtual environment, remove the managed pack and install the new one. Restart Embedded after install or removal. BBK setup shows the configured pack before play. Replay shows the recorded checkpoint checksum or the Planner fallback reason.

The narration uses revision-scoped Observe, Posture, Route, Execute and Published events. It reads the latest authorized observation during a simulation. Projected decisions identify what the unit could act on and why. The BBK route and its collection read saved turn snapshots and historical policy receipts.

### Offline simulation

The `bbk-trainer` command records V4 transitions using the same observation and candidate contracts as live play. It supports paired starts in Classic, Control and Discovery, including comparison against the planner. It also retains deterministic V2/V3 balance diagnostics and a synthetic encoder profile. See the [trainer guide](../../../tools/bbk-trainer/README.md).

The offline intelligence curriculum compares frozen representations derived from unit-local Classic, Control and Discovery observations and procedural Kingdoms and Infiltration scenarios. The transfer adapter generates separate Workstation and Vigil proxy targets and compares against matched target-only controls on fresh synthetic cohorts. Native monitoring, real datasets and model qualification each require their own evidence. [Curriculum commands](../../../tools/bbk-trainer/README.md#intelligence-curriculum-transfer)

## Service and storage

- `argos_osint_api::bbk::BbkService` serializes each session, validates turn, controller epoch, AP and rules, and commits each atomic action before acknowledging it. Retrying a committed request ID reconciles its accepted steps with the live board without applying them again. An Auto pilot retry also restores the batch's saved decisions in the requested perspective. A stale revision is rejected without spending AP or drawing RNG.
- Tables (schema version 17): `bbk_session` (private live head), `bbk_turn` (immutable end-of-turn snapshot + canonical hash), `bbk_action`, `bbk_decision` (one Auto pilot selection per row, keyed by the starting revision and written after action commit), `bbk_event` (ordered causal log), `bbk_entity`, `bbk_relation` (versioned per-turn relations: occupies, relative_to, inside_field, controls_ghost, threatens, blast_exposure, and V3 ghost acquisition).
- The registered workstation receives projected views. V4 player views follow the acting unit’s observation. **Public** shows both sides’ unit positions on one board, with team colors, terrain and the game clock. The observer board supports live Auto pilot and keeps its perspective between turns. Switch to a player view to issue manual moves. Bombs, private observations and policy input and output stay outside the Public view. Private snapshots retain canonical replay state and V4 skips global entity and relation indexing.
- BBK tables sit outside the OSINT memory graph and its retention policies.

## Timeline frames

In standalone BBK, the replay inspector shows the current saved revision, permission-filtered Public or unit perspectives, and links to recorded turns. Use **First**, **Previous**, **Next** when available, and **Latest** to navigate saved revisions. A missing revision is identified as a recording gap. Completed matches show the engine’s outcome and offer replay or a new setup.

The earlier combined Embedded timeline supports the workflows below.

The timeline shows recorded turn-end frames. **Public** shows both sides at each recorded turn end and includes public events and Auto pilot identity and source. V4 player playback uses the acting unit’s closed-turn observation and projected events. Legacy player timelines also step individual events by replaying the recorded effects into the view.

The replay shows the saved clock alongside the board. The position panel uses up to six recent snapshots for the selected turn’s unit, including the selected turn itself. Missing snapshots and positions outside the selected perspective appear as gaps. Board marks stop at the first gap. Recorded squares show where the unit appeared at the end of those turns.

Use **Save place** to bookmark a turn and **Jump to turn** to revisit it or select any loaded turn. Bookmarks expire when the replay closes or its perspective changes. The position panel sits beside the board when space permits. Compact windows place the full turn details below the playback area. **Focus board** keeps playback controls in view. Switching perspective clears the previous projection and restores the selected recorded turn when available. **Back to BBK** returns to the launcher without sending a game action.

### Why this move?

Standalone BBK's **Why this move?** shows the recorded decision receipt when the selected perspective is allowed to see it. The action log and board stay in the same window while you read it.

The live inspector and replay use the same local formatter. **Why this move?** reads the unit’s recorded observation, action points, source and selected plan. It checks the session, turn, revision, ruleset, unit and viewer before showing a comparison. It opens no chat and never waits for a language model. The formatter identifies missing reasons and labels a recorded planner fallback. Raw policy scores carry no likelihood interpretation.

Select a decision, then **Compare options** to return to its pre-choice board. Another route previews the saved commands on that same observation. V4 records individual commands. Its AP costs come from the recorded ruleset and remaining free steps. Older routes may also have projected damage and threat. **Back to outcome** restores the saved board. The action log and interruption count describe what actually ran. Changing turn or perspective discards the preview. Public, manual and missing records retain their permitted event history without inventing private options.

## Predictive planning experiment

The offline workstation-pack benchmark also compares the newly fitted packaged hybrid MoE against the **same frozen checkpoint** with bounded observation-only movement lookahead (eight held-out paired starts, Classic and Discovery, mirrored seats). It records checkpoint provenance, actual game outcomes, coverage, replay checks and inference costs in a separate `fleetworks-moe-predictive-matches.json` report. The experimental reranker does not alter the shipped checkpoint or production policy. It uses conservative same-turn movement hypotheses, not hidden-state search or a full transition model; additional inference cost is measured rather than held equal. See the [trainer procedure](../../../tools/bbk-trainer/README.md#offline-predictive-planning-experiment-packaged-moe).

## Hidden-target Discovery V2 research

Discovery V2 is an offline BBK trainer experiment alongside the existing
production rules. Rather than reward revealing the entire board, it rewards
detecting hidden targets within a fixed action budget. Clustered, sparse,
trail and mixed layouts exercise different search distributions. A local
observation can reveal a target; the policy cannot inspect the hidden layout.

The laboratory's existing match reports and live game settings remain
unchanged. The neural comparison workflow trains a separate copy of the
current packaged hybrid Fleetworks MoE, compares it against the frozen
original and search controls on fresh paired layouts, and assesses zero-shot
transfer on independently held-out Workstation and Vigil candidate-search
fixtures. Report target recall and actions alongside coverage, latency,
revisits and data provenance. A synthetic transfer result is not production
accuracy, and the candidate is not installed or activated. See the
[BBK trainer README](../../../tools/bbk-trainer/README.md) for reproduction.

## Verification

- `bbk-trainer` tests and the BBK observation simulation workflow exercise the pure engine and deterministic observation policy used by the companion.
- `fleetworks-contracts` covers V3 events, legacy decision projection and typed progress IPC.
- `argos-osint-api` and the Embedded storage tests cover per-action observations, replay, owner isolation and redaction. `argos-api-host` parity covers private Apps routes and the equivalent Distributed 404 responses.
- Native BBK tests and Rune scenes exercise the production setup, board, turn narration and timeline at 640×480, 1280×800 and 1440×844. The midnight fixture adds a 1364×1024 capture at scale 2. No real saves or suite IPC are used in these captures.

The offline comparison also executes [Discovery V2](../../../tools/bbk-trainer/neural/discovery_v2_moe.py),
[Kingdoms and Infil](../../../tools/bbk-trainer/neural/TWO_LABS.md) and the
[six mechanism follow-up](../../../tools/bbk-trainer/neural/FOLLOWUP.md).
The original packaged checkpoint stays frozen. Product-domain candidates
have a separate [training and parity path](../../../tools/adaptive/README.md).
