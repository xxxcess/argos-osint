# Learned topology on V4 boards

## Frozen protocol before evaluation

Hold the PR 236 layered weights fixed. Compare the refitted primary MoE recipe, the selective graph worker, the PR 238 parallel mixture, a fixed masked graph (no incoming messages), a pruned graph (no nearby or remembered edges) and a learned selector choosing one of those three graph structures before each forward pass. All arms use the same visible V4 inputs and legal greedy action budget. The selector cannot inspect hidden targets or board truth. There is one live history per observing unit, updated by the chosen topology even on forced turns.

Fit only from a fresh training export of 48 planner games (seed 421973) and 32 Discovery V2 training episodes with a 64-action cap (seed 421987). At each training decision, evaluate all three structures from the same incoming full-graph recurrent state. Learn a regularized linear predictor of teacher agreement on rows where the structures differ in correctness. Predictors see only action and board summaries and typed edge frequencies. Pick the highest estimate, breaking ties in favor of the full graph. No evaluation feedback, fitting of the neural weights or hyperparameter search. This is imitation of the training teachers. Its routing targets do not represent causal win estimates. Mixed-topology histories at evaluation can differ from full-graph training histories.

Test once with 72 paired starts (24 per mode, seats reversed, match seed 938227) and 32 held-out Discovery V2 maps (8 per family, 64 actions each, seed 393241). Primary comparisons are win fraction against the deterministic planner and V2 target recall, relative to both MoE and selective. Record p50/p95 decision time, replay consistency, visibility and branch counts. Use 4,000 resamples of whole starts or family-stratified maps. The intervals cover scenario variation with one fit. They exclude fitting uncertainty and multiple-comparison correction. Runs share a host and timing includes worker costs. No promotion or native runtime changes.

## Transfer diagnostic specified separately

For a supplementary leave-one-mode-out probe, reconstruct the four groups of teacher demonstrations (Classic, Control, Discovery and Discovery V2) from the disjoint training exports. Fit a new selector for each target group, omitting every observation of that group. Score it on the omitted group's teacher actions. No trajectory or features from that group enter the new selector fit. Compare it with each fixed topology on the very same frames and same incoming full-graph history. Include all non-forced decisions with at least two actions and separately count those where teacher agreement depends on topology. This diagnostic reuses training demonstrations with mode-held-out gates and a shared pretrained backbone exposed to board modes. It tests imitation transfer only. It does not estimate gameplay returns or tune the frozen evaluation model.

## Reproduce

Use the CPU PyTorch and release trainer setup from [board.md](board.md).
The source directory must contain the completed board experiment with
the original checkpoints, probe and summary. Every stage verifies the
trainer, worker, checkpoint and probe hashes against that summary.
Use an empty output directory. From the repository root run

```sh
export OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1
trainer=.agent-scratch/target/release/bbk-trainer
source_dir=.agent-scratch/board
out=.agent-scratch/topology-board
python3 tools/layered/topology_board_tests.py -v
for stage in fit moe selective parallel local pruned learned; do
  python3 tools/layered/topology_board.py "$trainer" "$source_dir" "$out" "$stage" || exit 1
done
python3 tools/layered/topology_board_transfer.py "$trainer" "$source_dir" "$out"
python3 tools/layered/topology_board.py "$trainer" "$source_dir" "$out" report
```

The output includes a fitted selector in `fit.json`, paired matches,
search results, branch counts, omitted-mode results in `transfer.json`
and an aggregate `summary.json`. The raw JSONL training exports stay local.
The selector uses 20 visible quantities and ridge penalty 10. The local
control removes relation messages but retains the board CNN, action inputs
and recurrent state. All three graph options use the selective expert head.
The dense tensor sizes stay fixed even when a relation is removed.

## Results on the frozen schedule

The six neural arms played 864 planner games and 192 searches. Each board
cell gives wins / draws / losses across 48 games with both seats. Discovery V2
reports targets found across 32 hidden maps. The MoE is a frozen refit of
the primary recipe. Its identity with a shipped model remains unverified.

| Policy | Classic | Control | Discovery | Discovery V2 |
| --- | --- | --- | --- | --- |
| MoE | 23 / 2 / 23 | 25 / 4 / 19 | 8 / 32 / 8 | 237 / 384 |
| Selective full | 23 / 1 / 24 | 24 / 3 / 21 | 7 / 33 / 8 | 237 / 384 |
| Parallel | 24 / 1 / 23 | 22 / 3 / 23 | 6 / 34 / 8 | 237 / 384 |
| Local | 23 / 1 / 24 | 24 / 2 / 22 | 5 / 34 / 9 | 237 / 384 |
| Pruned | 23 / 3 / 22 | 25 / 2 / 21 | 6 / 33 / 9 | 237 / 384 |
| Learned | 22 / 2 / 24 | 24 / 4 / 20 | 8 / 33 / 7 | 237 / 384 |

The learned policy recovered the MoE win count in Discovery and trailed it
by one win each in Classic and Control. Every paired 95% interval against
MoE or selective included zero. Classic replay and visibility checks passed
on all 288 games. No games were truncated. The search-specific adaptive
heuristic found 309 targets. All neural policies found equal target counts
on every individual test map.

| Task | Learned full / pruned / local uses | Win change vs MoE in points (95%) | vs selective (95%) |
| --- | --- | --- | --- |
| Classic | 488 / 1,804 / 257 | −2.1 (−6.3, 0) | −2.1 (−6.3, 0) |
| Control | 311 / 1,365 / 5 | −2.1 (−10.4, 4.2) | 0 (−8.3, 8.3) |
| Discovery | 1,003 / 1,952 / 2,241 | 0 (0, 0) | +2.1 (0, 6.3) |
| Discovery V2 | 0 / 1,984 / 0 | recall 0 (0, 0) | recall 0 (0, 0) |

Elapsed milliseconds per decision, p50 / p95, include the worker round trip.
Two single-threaded runs shared a host with other experiments. Each arm had
one Classic decision above 750 ms. Timings describe this run only.

| Policy | Classic | Control | Discovery | Discovery V2 |
| --- | --- | --- | --- | --- |
| MoE | 1.78 / 3.01 | 1.80 / 2.94 | 1.77 / 2.94 | 2.49 / 3.41 |
| Selective full | 1.90 / 4.55 | 1.92 / 4.70 | 1.90 / 4.31 | 1.85 / 2.94 |
| Parallel | 3.80 / 11.38 | 3.81 / 9.58 | 3.70 / 11.61 | 3.08 / 10.63 |
| Local | 1.90 / 9.22 | 1.85 / 7.87 | 1.79 / 7.93 | 2.84 / 9.03 |
| Pruned | 2.78 / 8.91 | 2.83 / 10.64 | 2.70 / 6.54 | 2.49 / 3.76 |
| Learned | 2.80 / 3.84 | 2.83 / 3.77 | 2.74 / 3.85 | 3.08 / 4.71 |

## What transferred

Only 213 of 5,595 board records and zero of 1,417 V2 records gave a
non-forced teacher choice on which the three structures differed in
correctness. The table counts matching actions on non-forced decisions
after omitting each target mode entirely from its gate fit.

| Omitted mode | Decisions | Discriminating decisions | Full | Pruned | Local | Learned |
| --- | --- | --- | --- | --- | --- | --- |
| Classic | 1,186 | 69 | 1,162 | 1,145 | 1,115 | 1,159 |
| Control | 867 | 57 | 845 | 834 | 812 | 849 |
| Discovery | 2,758 | 87 | 2,719 | 2,690 | 2,701 | 2,729 |
| Discovery V2 | 1,222 | 0 | 587 | 587 | 587 | 587 |

Discovery showed the largest transfer gain over fixed full, ten additional
teacher matches. The main gate tied MoE on wins in the separate
game panel for that mode. V2 supplied no training signal for choosing among these graphs.
The gate used pruning on every V2 test decision and remained far below
the adaptive heuristic on target recall. Keep this selector experimental.
