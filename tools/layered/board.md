# BBK layered policy experiment

The reference is the primary Fleetworks MoE fit from `workstation_pack.fit`.
Each run locally retrains the current primary recipe, so shipped tensor
identity is unknown. No packaged model, live worker or game rules change.

## Protocol

- **Perception and imitation.** The unit sees board tiles, action candidates,
  typed graph edges, contacts and its own GRU and temporal convolution
  history. The shared CNN/GNN/GRU/TCN is trained on 96 games with seed 42.
  The frozen encoder then receives the hybrid MoE head fitted on 96 games
  from seed 42031. Both stages use eight epochs with fitting seed 42.
- **Common experience.** The MoE samples actions against the planner on 36
  training starts, both seats. The two PPO arms replay exactly those game
  sequences and confirm behavior log probabilities. Each performs two actor
  passes in identical batch order with unchanged learning rate and clipping.
  The standard control centers returns by mode and seat.
- **Layered credit and resources.** The candidate estimates expected final
  outcome from the unit's local graph and memory embeddings. Two critics
  alternate full three-mode cycles of paired starts, giving every decision
  an estimate fitted on other starts. PPO learns from the difference between
  actual and predicted outcomes. A weighted squared Hellinger penalty
  restrains drift from the supervised distribution. Its multiplier is 0.3
  and each action has weight 1 plus three times its fraction of remaining AP,
  capped at four. The critic and anchor add training cost only. Both control
  and candidate use the original observation-only worker and legality checks.
- **Evaluation.** Each arm faces the deterministic planner on identical
  held-out rosters, 24 starts per mode with both seats. Win rates include
  draws and truncations in the denominator. Percentile intervals resample
  starts with both seats together (4,000 draws) and reflect scenario
  uncertainty for one fit. Mode timing arrays are in microseconds with
  candidate first and planner second. Parallel host load affects latency.
  A separate 36-game, fresh-seed probe uses the training roster pool and
  scores top-1 planner agreement only on genuine choices. It measures
  imitation fidelity separately from game outcomes.
- **Discovery V2.** This extra search study transfers each strategy without
  additional fitting to 32 held-out hidden-target maps, 64 actions each,
  with eight maps per family. The repository validator checks map identity
  and unchanged deterministic controls. V2 target recall and ordinary
  Discovery board coverage measure different tasks.

## Reproduce

Use a release bbk-trainer, Python 3.12 and CPU PyTorch. Choose an empty
output directory for each run. From the repository root run the following.

```sh
export OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1
python3 tools/layered/board_tests.py
trainer=.agent-scratch/target/release/bbk-trainer
CARGO_TARGET_DIR="$PWD/.agent-scratch/target" cargo build --release --locked -p bbk-trainer
out=.agent-scratch/board
for stage in prepare train probe moe ppo layered report; do
  python3 tools/layered/board.py "$trainer" "$out" "$stage" || exit 1
done
python3 tools/layered/board_timing.py "$out"
```

The separate timing pass rotates model order on identical frames, retains
unit-specific history and times forward inference and action selection on
one warmed CPU thread. It records thread CPU time in microseconds in
`timing.json`. This excludes frame construction, transport, scheduling and
worker startup. The game benchmark in `summary.json` includes worker costs.

The output directory includes the summary, match reports, search reports,
training logs, probe scores, private training exports and experimental
checkpoints. Only the JSON reports belong in review evidence.
