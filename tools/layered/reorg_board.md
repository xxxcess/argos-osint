# Selective reorganization on BBK V4

## Protocol fixed before evaluation

Use the frozen MoE refit and layered tensors from [board.md](board.md) and the
training exports and selector from [topology_board.md](topology_board.md).
Compare greedy MoE, the repeated three-graph selector, the same opening
selection frozen per unit, and sticky reorganization. All topology arms open
with the original selector and use a single live recurrent history per unit.
Reorganize only if there are at least two legal actions, three decisions
have used the current graph and the new predicted teacher advantage
exceeds 0.10. Reset all histories and choices between games.

Fit a second ridge gate with penalty 10 to the training teacher agreement
of each topology on informative rows with a previous observation of that
unit. Use current visible features and absolute changes since the previous
observation. The difference in predicted agreement between a candidate
and the active graph estimates the switch benefit conditional on contrast.
No evaluation tuning. Training uses a common full-graph incoming history
across all choices. Deployment carries forward the chosen graph's state.
This target measures imitation and omits the downstream effects of a switch.

Use 12 new starts per mode with both seats (seed 174233), then 16 new V2
search maps with 64 actions and four maps per family (seed 674233).
Report wins against the planner, target recall, paired 95% bootstrap
intervals over starts or family-stratified maps, CPU per decision, timing
through the engine, graph transitions and Classic replay consistency.
One CPU thread, one fit, shared host, offline only. No installation changes.

## Supplemental teacher probe

Score the frozen arms on 24 new teacher games (seed 473801) and 12 V2
training-pool searches (seed 473803). Count agreement only on non-forced
choices. Each arm sees the same teacher observations, advancing its own
unit histories and topology at every frame. This diagnostic is separate
from the primary game and search outcomes. No probe data enter fitting.

## Replication plan

After observing the first panel's wins and targets, repeat exactly once with
fresh match seed 374233 and search seed 874233. Freeze all weights, routing,
controls, thresholds and budgets. Report both panels and pooled results.
For the pooled intervals resample paired starts and family-stratified maps
over the combined data. This second look is exploratory.

## Reproduce

Use the CPU dependencies and completed output directories in [board.md](board.md)
and [topology_board.md](topology_board.md), including the two local training
exports. From the repository root, run the following with a fresh output directory.

```sh
export OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1 OMP_NUM_THREADS=1
trainer=.agent-scratch/target/release/bbk-trainer
source_dir=.agent-scratch/board
prior=.agent-scratch/topology-board
out=.agent-scratch/reorg-board
mkdir -p "$out"
python3 tools/layered/reorg_board_tests.py -v
python3 tools/layered/reorg_board_fit.py "$trainer" "$source_dir" "$prior" "$out"
python3 tools/layered/reorg_board.py "$trainer" "$source_dir" "$out" initial
python3 tools/layered/reorg_board_probe.py "$trainer" "$source_dir" "$out"
python3 tools/layered/reorg_board.py "$trainer" "$source_dir" "$out" replica
python3 tools/layered/reorg_board_report.py "$trainer" "$source_dir" "$out"
```

The report validates matched starts, seat reversals, search maps, deterministic
controls, replay and visibility and checks each graph transition against the
recorded proposal, gain and lifetime. Each panel's `replay.json` contains the
chronological histories of the first unit to switch in each mode or the first
observed unit if no switch occurred. The compressed traces store mode, game,
unit, free-choice flag, proposed graph, predicted gain, active graph,
zero-based action index and CPU nanoseconds in that order. Graphs 0, 1 and 2
are full, pruned and local. The full graph retains typed relations. Pruning
removes nearby and remembered edges. Local masks all relation messages.
All three retain temporal state and the visible board CNN. The sticky gate
skips rescoring during dwell and forced steps, recording the current graph
and zero gain. Gain is a regression score without probability calibration.

## Results

The selector changed graphs less often in both panels. Its first-panel
win advantage over MoE did not repeat. All pooled 95% intervals included
zero. Keep the policy experimental.

| Policy | First wins / 72 | Second wins / 72 | Classic / 48 | Control / 48 | Discovery / 48 | Total wins / 144 |
| --- | --- | --- | --- | --- | --- | --- |
| MoE refit | 26 | 26 | 24 | 22 | 6 | 52 |
| Repeated | 29 | 25 | 25 | 24 | 5 | 54 |
| Opening only | 27 | 24 | 25 | 22 | 4 | 51 |
| Sticky | 30 | 25 | 26 | 24 | 5 | 55 |

Each interval below uses 4,000 bootstrap draws of paired starts with both
seats together, preserving the mode mix. These are changes in percentage
points for sticky versus each control. The intervals cover scenario variation
for one fit without correcting for multiple comparisons or the second look.

| Control | First change (95%) | Second change (95%) | Pooled change (95%) |
| --- | --- | --- | --- |
| MoE refit | +5.56 (1.39, 11.11) | −1.39 (−6.94, 4.17) | +2.08 (−2.08, 6.25) |
| Repeated | +1.39 (0, 4.17) | 0 (0, 0) | +0.69 (0, 2.08) |
| Opening only | +4.17 (0, 9.72) | +1.39 (−2.78, 6.94) | +2.78 (0, 6.25) |

All four neural arms found 139/192 targets on the first V2 panel and 117/192
on the second. Together they found 256/384 versus 305 for the adaptive
heuristic and 299 for serpentine. The sticky gate made zero V2 changes.
The fit used 213 teacher contrasts out of 5,595 training observations on
the three board modes. None of 1,417 V2 training observations differentiated
the graphs by agreement, so the V2 gate is entirely transferred.

| Policy | Board changes / transitions | Mean CPU ms per board decision | Classic CPU p50 / p95 ms | Control | Discovery | V2 |
| --- | --- | --- | --- | --- | --- | --- |
| MoE refit | 0 / 9,073 | 1.752 | 1.65 / 2.49 | 1.61 / 2.40 | 1.61 / 2.49 | 2.23 / 3.49 |
| Repeated | 1,663 / 9,074 | 1.970 | 1.84 / 2.77 | 1.86 / 2.73 | 1.78 / 2.64 | 1.89 / 2.71 |
| Opening only | 0 / 9,270 | 1.741 | 1.62 / 2.65 | 1.61 / 2.30 | 1.57 / 2.46 | 1.56 / 2.45 |
| Sticky | 964 / 9,071 | 2.037 | 1.85 / 2.91 | 1.90 / 3.06 | 1.86 / 2.93 | 1.82 / 2.59 |

Every decision after a unit's first observation counts as a transition.
Sticky changed topology on 11.0% then 10.2% of board transitions versus
19.3% then 17.2% for repeated. The pooled relative reduction was 42%.
Both still executed one dense trunk on every decision. Sticky CPU per
decision rose 3.4% over repeated. CPU covers worker-thread validation,
feature construction, routing, inference and action selection. It excludes
loading, IPC and trace serialization. Timings on this shared host vary
with load. Each arm exceeded the 750 ms engine budget once in Classic
on each panel. All 192 Classic replays and visibility checks passed.
No game was truncated. The MoE refit may differ from installed tensors.

| Teacher matches | Classic / 573 | Control / 571 | Discovery / 1,565 | V2 / 547 |
| --- | --- | --- | --- | --- |
| MoE refit | 561 | 555 | 1,550 | 242 |
| Repeated | 557 | 552 | 1,549 | 243 |
| Opening only | 540 | 528 | 1,533 | 243 |
| Sticky | 555 | 552 | 1,553 | 243 |

Sticky differed from repeated on just 18 of 2,709 genuine board choices
in the shared teacher probe. Frequent differences in graph choice can
leave the greedy action unchanged. Imitation also leaves long-term
game effects unresolved.
