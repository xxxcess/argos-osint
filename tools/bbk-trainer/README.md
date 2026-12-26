# BBK calibration and simulation

`bbk-trainer` builds the pure BBK engine and deterministic planner used by the Embedded companion. It produces seeded games and unit-local transition data for the graph-policy work. See the [BBK app and evaluation guide](../../docs/wiki/code/bbk.md) for the live rules and replay contract.

## Simulate version 4

```sh
python3 scripts/agent_cargo.py build --locked --release -p bbk-trainer
bbk=target/agents/release/bbk-trainer
out=.agent-scratch/bbk
"$bbk" simulate --games 24 --seed 0 --transitions "$out/transitions.jsonl"
"$bbk" simulate --games 24 --seed 0 --split held-out
"$bbk" profile-encoder
```

The default 24 games cover Classic and Control at each of the twelve starting clock phases. The simulator varies rosters, rotates unit order, and streams optional JSONL to a file. Each record contains the actor’s current and next observations, the bounded primitive candidates, selected index, closed-turn flag and terminal outcome or truncation. The report groups outcomes, decisions and objective scores by mode. The held-out split reserves separate roster pairings and seed space.

The encoder profile uses a synthetic graph. It measures CPU message passing independently of learned policy quality. A transfer experiment needs trained BBK and analysis heads, matched budgets and held-out task results.

## Intelligence curriculum transfer

The offline adapter consumes seeded, unit-local V4 decisions. It compares Classic, Control and Discovery alongside procedural Kingdoms and Infiltration proxies. Each arm fits an encoder on a matched donor budget, freezes the representation, and fits an equal-size target head. Reports compare target-only, individual modes, combinations and leave-one-mode-out arms on fresh synthetic Workstation, file and network cohorts. [BBK architecture](../../docs/wiki/code/bbk.md)

```sh
mkdir -p "$out"
"$bbk" neural-training --mode-suite all --games 96 --seed 42 > "$out/intelligence-decisions.jsonl"
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python3 tools/bbk-trainer/intelligence_transfer.py \
  --decisions "$out/intelligence-decisions.jsonl" --output "$out/intelligence-transfer.json"
```

Use Python 3.12, NumPy 2.3.5 and scikit-learn 1.8.0. Keep the game export with its trainer revision and seed. The report records export, adaptation and held-out cohort digests, fitted weight digests, training budgets and detection metrics by domain and coverage profile. The adapter derives features from observed board positions. Target episodes are generated separately and receive their own proxy labels. Replay hash checks and native detector qualification have separate verification paths. [Original transfer research](https://github.com/xxxcess/argos-osint/pull/217)

## Compare neural policies in BBK

The [neural comparison workflow](../../.github/workflows/bbk-neural.yml) fits `cnn-gnn-gru-tcn` on planner games, then fine-tunes it using wins and losses from sampled games against the planner. Both checkpoints play Classic and Control against the planner from the same held-out starts, once per seat. The policy fuses recurrent memory and a causal window of recent observations with the shared spatial and graph architecture. The runner and its CPU PyTorch dependency are scoped to the offline trainer.

Use the already built release simulator and a Python environment with CPU PyTorch to reproduce one variant:

```sh
mkdir -p "$out"
worker=tools/bbk-trainer/neural/runner.py
variant=cnn-gnn-gru-tcn
"$bbk" neural-training --games 96 --seed 42 > "$out/neural-training.jsonl"
python3 "$worker" train --data "$out/neural-training.jsonl" --variant "$variant" \
  --checkpoint "$out/imitated.pt" --seed 42 --epochs 8
python3 tools/bbk-trainer/neural/outcome_train.py --trainer "$bbk" \
  --checkpoint "$out/imitated.pt" --output "$out/outcome-tuned.pt" \
  --rounds 4 --pairs 48 --seed 17319
for checkpoint in imitated outcome-tuned; do
  "$bbk" benchmark-neural --pairs 96 --seed 79013 --variant "$variant" \
    --python python3 --worker "$worker" --checkpoint "$out/$checkpoint.pt"
done
```

Each model ranks the same engine-generated shortlist from the active unit's observation and route features. Outcome training uses sampled actions on the training split and clips updates with PPO. The comparison counts wins, draws, and turn limits on held-out games. It reports round-trip latency for observation encoding, process transport, and policy inference. See `comparison.json` in the run artifact for aggregate results and the per-checkpoint match JSON files for individual games.

### Audit the BBK-2 Classic comparison

Use a frozen checkpoint and its matching worker. The existing two-mode schedule supplies 100 Classic starts and 100 Control starts, with both policies playing each seat.

```sh
"$bbk" benchmark-neural --mode-suite classic-control --pairs 200 --seed 79013 \
  --variant cnn-gnn-gru-tcn --python python3 --worker "$worker" \
  --checkpoint "$checkpoint" > "$out/bbk-readiness-matches.json"
python3 tools/bbk-trainer/neural/bbk_readiness.py "$out/bbk-readiness-matches.json"
```

The checker also reports completed decision timing by mode and policy for BBK-4. The trainer measures candidate generation through selection, including worker transport for the learned policy. Observation construction, replay checks and engine updates fall outside the clock. Samples round up to microseconds. Percentiles use nearest ranks. The 750 ms reference matches the deployed worker exchange deadline. Both seats use the same reference. The report counts decisions over budget independently of p95 and tests the 99% threshold on exact counts.

The offline trainer waits for completed replies. An overrun does not imply a production timeout. Older reports without budget counts return null timing. Record actual worker timeouts, peak resident memory and target hardware separately before assessing BBK-4.

The checker validates 200 Classic matches, matching start digests, shared decision limits, and outcome totals. It reports wins, draws, losses, and turn limits from the learned policy's perspective. The benchmark aborts on invalid policy choices or engine-rejected commands. For each Classic seat, the benchmark redeploys the same roster, rules and seed, reapplies every command and compares the initial state, ordered events and final state. A divergence stops the run. The checker reconciles each seat's command count and visibility checks against its recorded decisions and the aggregate `classic_replay` fields. Reports without replay data retain the outstanding replay requirement.

Outside the timed decision, the benchmark changes internal counters, an unseen opponent's health and a hidden bomb when present. It compares observations, ordered choices, worker input bytes and the action index map. A visible health change acts as a positive control. It also removes other units’ memories and varies unseen teammates’ and opponents’ private observations. The actor’s own saved memory must still influence the request in a separate positive control. The greedy worker interface takes no rollout or critic data. Both training and greedy decisions use the same typed request on the pipe. Only the original request reaches the worker. The policy callback has no engine state reference and receives no critic features on held-out games.

The audit keeps BBK-2 pending. These checks can detect hidden data that changes a tested input. They cannot establish that no hidden read occurred internally or cover every private memory value.

## Test transfer to dataset lens selection

Generate the benchmark cases with the application's deterministic lens and verification code:

```sh
"$bbk" dataset-fixtures > "$out/dataset-fixtures.jsonl"
python3 tools/bbk-trainer/neural/dataset_benchmark.py \
  --fixtures "$out/dataset-fixtures.jsonl" --checkpoint "$out/outcome-tuned.pt" \
  --output "$out/dataset-transfer.json"
```

The benchmark covers Change Investigation, Entity Link Review, Model Readiness, and cases where the first action should be to abstain. The BBK-initialized and random-initialized policies fit separate dataset adapters and lens scorers on the same training cases. The BBK model supplies the graph and temporal weights. The tabular input adapter activates those branches with schema relationships and ordered aggregates. The report scores first-lens choices against independent fixture expectations and production verification receipts.

## Reproduce calibration

```sh
python3 scripts/agent_cargo.py build --locked --release -p bbk-trainer
bbk=target/agents/release/bbk-trainer
out=.agent-scratch/bbk
"$bbk" balance --suite calibration --seeds 10 --output "$out/balance.json"
"$bbk" balance --suite varied --seeds 4 --output "$out/balance-varied.json"
"$bbk" balance --suite unequal --seeds 4 --output "$out/balance-unequal.json"
```

The calibration suite compares every equal-size roster pairing using the historical top-plan selection, fixed mirrored spawns, both initiative orders and both roster seats. Each V2/V3 comparison uses the same seeds, initial configurations and opponent styles. The varied suite rotates locked order, legal spawn depth and deterministic, randomized, offensive, defensive and sacrifice policies. Unequal rosters have their own report.

### Local V2/V3 baseline

The canonical run completed 3,280 matches per ruleset, across 82 pairings and 40 games per pairing. The engine ran with a 300-unit-turn limit.

| Measure | V2 | V3 |
| --- | ---: | ---: |
| First-player win rate in 760 mirror games | 64.5% | 63.9% |
| Descriptive 95% Wilson interval | 61.0–67.8% | 60.5–67.3% |
| Cross-mix pairings with a winner above 65% (of 63) | 32 | 46 |
| Median unit turns | 23 | 23 |
| 300-turn stalls | 0 | 0 |
| Solo Banner wins against solo Knight | 20/40 | 0/40 |
| Solo Banner wins against solo Bomber | 20/40 | 0/40 |

Both rulesets missed the 45–55% mirror first-player target. Of 46 V3 matchups with a winner above 65%, 25 also did in V2 and 21 crossed the threshold in V3. Deterministic play and repeated initial states correlate the games within a seed. The JSON report includes paired changes clustered across each seed's seats and initiative orders. The planner uses the evaluation terms of the active ruleset, so the comparison measures the combined rules and planner behavior.

In V3, 1,410 games produced 674 allied-death awards and 2,927 enemy-death awards. There were 320 deaths that rewarded multiple fields. The average first acquisition happened on unit turn 19.5 in games with an award. The highest count was six ghosts. All 158 teams with a peak of at least five ghosts won their match. Surviving longer also gives a Banner more chances to accumulate ghosts, so this association cannot quantify the mechanic's causal effect. Ghost attacks caused Frighten on 4,544 of 18,222 eligible rolls (24.9%).

The varied run added 1,312 matches per ruleset. V2 to V3 mirror first-player wins moved from 52.0% to 64.5%, cross-mix dominance from 21 to 38 pairings, median length from 38 to 25 unit turns, and stalls from two to zero. Solo Banner recorded no wins and six draws across 32 varied matchups against solo Knight or Bomber. V3 saw 122 deaths reward multiple fields. The deliberate sacrifice policy selected seven routes with a projected allied death and ghost award. Five attempts produced an allied award and four attempts came from the eventual winner.

In canonical V3 3v3 matches, combined-arms Knight–Bomber–Banner won 246 of 440 roster appearances. Bomber–Bomber–Banner won 236, Knight–Banner–Banner won 113, triple Banner won 85, triple Knight won 317, and triple Bomber won 271. Each mirror contributes two roster appearances. These results support checking the solo Banner's early pressure and Knight-heavy matchups in any future balance iteration.

The unequal diagnostic added 1,728 matches per ruleset over 108 smaller-versus-larger roster pairings. The smaller side won 425 V2 games and 498 V3 games. V2 and V3 recorded five and three stalls, with median lengths of 26 and 19 unit turns. V3 had 74 deaths that rewarded multiple fields.

## GitHub Actions

The **BBK observation simulation** workflow tests the standalone simulator and produces exact-head transition, simulation and encoder-profiling artifacts.

### Training mode comparison

The [BBK training mode comparison](../../.github/workflows/bbk-curriculum.yml)
fits Classic + Control, Classic + Discovery and all three objectives with the
same architecture, seeds, total games and epochs. All checkpoints face the
planner on the same held-out starts in all three modes. Discovery uses the
historical unique-traversable-cell scoring at turn 60 and is available in the
offline trainer.

The dataset comparison fits equal-capacity adapters to frozen BBK graph and
temporal encoders from each checkpoint. It also tests a frozen random encoder,
Deep Sets and the dataset rules baseline. The fixtures score the first lens
using real verification receipts on held-out synthetic cases. They do not
measure sequential evidence acquisition.

### Memory and actor-critic pilot

The same workflow runs a one-seed comparison on paired 2v2 and 3v3 starts.
The GRU comparison resets recurrent state at every decision while carrying
the same causal convolution history. A receipt probe scores one follow-up
after an earlier action on synthetic, verifier-backed dataset fixtures.

The tuning stages compare a mean-return baseline with a local value head.
Three follow-up stages start at that local actor checkpoint. They continue
against the planner, use a frozen checkpoint pool with a local head, or use
the same pool with a centralized critic. Each stage scores the same number
of decisions in each mode, seat, and roster-size stratum, with matched optimizer
updates. The centralized critic reads team-relative state only from offline
training records. The exported model contains the observation-only actor.

The learning artifact includes per-stage training budgets, checkpoint hashes,
match records, CPU round-trip latency and receipt-probe results. It also
contains the Classic + Discovery versus Classic + Control matchup on the
existing 144 held-out starts. Those curriculum arms match game counts and
can differ in training decision counts.

### Second-generation self-play and dataset transfer

The learning job continues from the first self-play actor on two fresh
rollout seeds. The control plays the planner. The league plays frozen
copies of the first self-play actor and its centralized-training sibling.
Both use the same local critic design, decision quotas and optimizer budget.
Each faces the planner on the original held-out squad starts and then plays
the other from both seats. See `league-duel-matches.json` in the learning
artifact. The rematch reports record the checkpoint hashes for every round.

`league-transfer.json` compares rules with a frozen random encoder,
imitation, planner continuation, self-play and both rematches. Only the
graph and temporal weights transfer. Each donor gets the same dense
adapter design, training trajectories and three paired fit seeds. Measure
new verified findings per six-slot session, follow-ups, repeats, blocked
proposals, unsupported executions and CPU p95. Challenge templates are
withheld from training and scored separately. Reusing the held-out
synthetic sessions across fits measures fit variability. The game
checkpoints still come from one training schedule.

To reproduce using the two downloaded curriculum arms and CPU PyTorch,
set `arms` to the parent of `bbk-mode-classic-control` and
`bbk-mode-classic-discovery` and use their exact Git revision.

```sh
python3 tools/bbk-trainer/neural/learning_benchmark.py \
  --trainer target/agents/release/bbk-trainer --arms "$arms" \
  --source "$(git rev-parse HEAD)" --output .agent-scratch/bbk/learning
```

### Dense, MoE, and hybrid head comparison

The architecture trials freeze the same all-mode BBK encoder and fit similarly
sized dense, top-two routed, and dense-plus-routed scoring heads. Each of three
paired fit seeds uses the same labeled decisions and seat-swapped planner starts.
The exported checkpoints work through the existing simulator worker.

Dataset trials fit a shared adapter design with each head on the same
supervised trajectories. The policy chooses a lens, reveals the next scope,
or stops with six slots per session. The synthetic scopes replay precomputed
production verifier receipts. A finding counts once per scope and lens.
Report verified findings per budgeted step, findings after advancement,
unsupported actions, and p95 ranking latency on shared inputs. The artifact
includes per-seed results, candidate checkpoints, and their input fingerprints.

### Replay the workstation MoE fit

Use CPU PyTorch and the trainer binary and SHA-256 from the same frozen source
revision to check the BBK training portion of MOD-3.

```sh
PYTHONDONTWRITEBYTECODE=1 python3 tools/bbk-trainer/neural/workstation_replay.py \
  --trainer "$trainer" --trainer-sha256 "$trainer_sha256" \
  --source "$(git rev-parse HEAD)" > bbk-fit-replay.json
```

The check exports fresh teacher data and fits both the encoder and hybrid head
twice for each of the five frozen seeds. It compares teacher data, checkpoint
bytes, and fit metrics other than elapsed time. Each hybrid fit also reloads
through the live worker and checks the frozen encoder. The default uses the
workstation recipe of 96 games and eight epochs per fit. `--smoke` records a
reduced run with three games and one epoch per fit. The report covers repeated
fits on the same CPU environment. Installation, activation, and rollback need
separate runtime evidence.

### Replay packaged BBK inference

Use the pack source revision and `SHA256SUMS` digest from the artifact
inventory. Supply a frozen JSONL panel of up to 64 synthetic V4 decisions in
wire order. Use the trainer's observation and action shortlist, omitting any
`teacher` and `critic_state` fields. Include both singleton and competing
actions, and a sequence of decisions for the same unit to exercise committed
history. Pin the panel digest before running the comparison.

```sh
"$cpu_python" -B scripts/fleetworks_bbk_parity.py \
  --pack "$unpacked_model_pack" --source "$source_sha" \
  --pack-sums-sha256 "$pack_sums_sha256" \
  --cases "$synthetic_decisions" --cases-sha256 "$cases_sha256" > bbk-worker-parity.json
```

The verifier checks all pinned BBK pack files before loading the checkpoint.
It runs the unmodified live worker and a second run with inference hooks.
The reference independently evaluates the network from the packaged weights
and captured feature tensors in float64. It compares the padded action mask,
expert choices, and selected action exactly, and checks legal logits and
expert weights within `1e-5 + 1e-5 * abs(reference)`. The report records both
artifact and replay identities. This covers CPU BBK worker inference from
prepared features through its live reply. Engine-side observation encoding,
native routing to the worker or Planner, and other packaged models require
separate MOD-2 evidence.

## Sampled profile training

The offline Rust exporter shares the production checkpoint, bounded row sampler, field sketches, recipe validation, feature encoding and product verification paths. It streams 2,880 synthetic cases from 24 combinations of time and link patterns, including sparse weeks, mix shifts, missing values and disjoint matches. Source sizes include 257, 4,096, 4,097 and 48,000 rows. First fit on 2,160 seeds and set the abstention threshold on 240 independent seeds. Reserve 480 other seeds for scoring. The same pattern families occur in each partition. These results measure synthetic recipe selection within those families.

With the debug trainer built, run from the repository root with NumPy (tested with 2.3.5). The candidate stays in scratch until separately reviewed.

```sh
mkdir -p .agent-scratch/sample
trainer=target/agents/debug/bbk-trainer
out=.agent-scratch/sample
"$trainer" sampled-fixtures > "$out/cases.jsonl"
OPENBLAS_NUM_THREADS=1 python3 tools/bbk-trainer/neural/sampled_policy.py "$out/cases.jsonl" "$out/candidate.json"
"$trainer" sampled-fixtures --validate "$out/candidate.json"
```

Each candidate is scored before selection. A change needs an observed, verified comparison. A link needs two corroborating fields in the top published pair. A successful link score supports review only. The training objective is binary cross entropy, with separate mean-pooled column and pair encoders. The exporter rejects unsupported selections, missing parity probes, inadequate recall or insufficient coverage of either lens. CI replays the bundled weights in Rust. An abstention allows the existing rules to choose a plan.

### Field selection checks

The runtime tests candidate pairs on the bounded joint sample before the model scores them. Run `python3 scripts/agent_cargo.py test --locked -p bbk-trainer -- sampled::value_tests` to check anonymous and reordered headers, competing attributes, conflict controls, coverage and publication. The offline fixture exporter preserves explicit two-attribute training proposals, including disjoint negative examples. The `--validate` run uses current automatic proposals. Compare the CSV and feature semantics before replacing a checkpoint.

### Full synthetic training cycle

Use the [100,000-case lifecycle](../dataset-scenarios/sampled-policy.md) to fit a new research checkpoint and run qualification. The smaller fixture suite above remains a regression test for its own bundled checkpoint. Its exact counts do not apply to the full corpus.

### Offline predictive planning experiment (packaged MoE)

The existing workstation pack benchmark additionally emits
`fleetworks-moe-predictive-matches.json`: a small, exploratory head-to-head
between the packaged hybrid Fleetworks MoE checkpoint and the **same frozen
checkpoint** acting greedily. Eight held-out starts (seed 122501; four Classic
and four Discovery) are played in both seats, with identical action/turn limits.
Use the normal `neural/workstation_pack.py --benchmark` invocation after fitting
the pack. The original planner comparison remains independent.

The experimental worker only reranks eligible adjacent movement choices if
the greedy MoE would select one. It hypothesizes the same unit's next cell
and AP/free-step cost using only its current observation, retains a conservative
subset of visibility, excludes known entry hazards, and computes a fresh
production observed shortlist. No new sightings, opponent action, damage,
future turns or objective points are predicted. Up to four hypotheses are
evaluated with the same model and recurrent history; only the actual root
observation enters committed history. The score adds 0.35 times the model's
local softmax mass on positive-score continuation actions to the root local
log-softmax. This bounded heuristic is not a calibrated value or a learned
transition model.

Reports preserve the source/pack/checkpoint hashes, starts, seats, modes,
outcomes, Discovery coverage, actual replay/visibility evidence for Classic,
and both policies' measured CPU round-trip and evaluation work. The engine
validates every committed root command. The evaluation measures compute cost,
including the existing decision-time reference, rather than enforcing a
wall-clock timeout. A small held-out result is not proof of improvement or a
promotion gate.

## Hidden-target Discovery V2 (research)

This is a separate offline search objective, not a change to the production
V4 Classic or Discovery rules. A seeded layout hides targets in clustered,
sparse, trail and mixed families. Targets are revealed only by observation.
The game ends when all treats have been found or a fixed action budget
expires; covering the entire map is not the goal. Record unique target
recall, the first detection and subsequent detection steps, actions, unique
inspected cells, revisits and CPU inference latency. Coverage is a diagnostic,
not a success criterion. The offline teacher uses adaptive search; compare
against seeded random movement and a systematic serpentine sweep.

The BBK neural comparison workflow first trains and verifies the unchanged
packaged hybrid MoE, then adapts a separate copy on Discovery V2 teacher
trajectories. The original and adapted models use the same held-out episode
seeds and action budgets. No research checkpoint is copied into the model
pack or activated.

Run from a clean checkout with the verified trainer and CPU PyTorch
environment, after the normal packaged MoE fit:

```sh
python -B tools/bbk-trainer/neural/discovery_v2_moe.py \
  --trainer target/agents/release/bbk-trainer --output "$out" --source "$(git rev-parse HEAD)"
python -B tools/bbk-trainer/neural/discovery_v2_transfer.py \
  --dataset-fixtures "$out/dataset-fixtures.jsonl" \
  --original "$out/workstation-models/models/bbk/fleetworks-moe.pt" \
  --adapted "$out/fleetworks-discovery-v2-adapted.pt" \
  --moe-report "$out/fleetworks-discovery-v2-moe.json" \
  --output "$out/fleetworks-discovery-v2-transfer.json" --source-sha "$(git rev-parse HEAD)"
```

The experiment artifacts include the original and adapted checkpoint
identities, the training data, both held-out match reports and the transfer
report. The transfer panels project independently labeled synthetic
Workstation dataset fixtures and Vigil holdout scenarios into the same
bounded observation/action interface and evaluate zero-shot search, with no
target labels available to the model before inspection. They are not native
app accuracy or confirmation that the model generalizes to customer data.
Compare the original, adapted and observable search controls before drawing
conclusions; negative results are valid. Native exploration or model
activation requires separately reviewed integration and real data evaluation.
