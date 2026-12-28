# Conditional graph experiment for Kingdoms and Infil

## Frozen protocol

This offline experiment tests whether choosing a neighborhood for each legal probe
improves verified, budgeted work. It runs the current selective model and the
parallel adapter on the same immutable scenarios. Two fixed graph controls and
one learned selector use the same parallel head. No application defaults change.

- Reuse the [parallel comparison](parallel_labs.py) training recipe, seeds
  80121–80123 and simulator. Refit the frozen group investigator and local
  readout on 64 training scenarios per family. Keep the existing planner gate
  fitted separately on 16 scenarios per family at offset +100.
- Fit the graph selector on **new training scenarios** at +900 (64 per family).
  Fit one ridge regression per alternative to predict the reduction in binary
  cross-entropy for a visible probe compared with its ordinary group graph.
  The penalty is 2 except for the intercept. Use public candidate measurements,
  peer count and feature differences. Hidden outcomes supervise fitting only.
  Inference selects the largest predicted improvement when strictly positive.
  This objective approximates local prediction quality, not total episode utility.
- Graphs are directed recipient rows. Choices are all visible same-key peers,
  no incoming peer messages, or the nearest same-key peer in squared distance
  over the first eight public cues. Break nearest ties by lowest visible ID.
  Prefer all peers when options are identical. No hidden nodes, cross-key edges,
  self-loops, or links involving STOP or WAIT. Removing peer messages retains
  global pooling, receipt memory, the parallel local path and the planner.
- Run Kingdoms and Infil on new held-out episodes at +1000 and +1100
  (degraded), 48 per family per panel per fit. Check IDs and content against
  training, gate, selector and all prior lab panels. The simulator enforces the
  same action budget and valid actions. Rotate arm order. No evaluation tuning.
- Primary measure is [utility per episode](labs.md). Also report precision,
  recall, F1, exact success, false probes, premature stops, waits and work.
  Time actual online decisions on a single CPU thread, including public cue
  assembly, topology choice and policy execution. Report p50 and p95 CPU time
  per decision and end-to-end episode CPU including simulator overhead. Timing
  is local and affected by concurrent activity. These simulated tasks and three
  fits cannot establish production performance or physical energy savings.

## Reproduce

With the dependencies in [labs.md](labs.md), from the repository root, run

```sh
export OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1 OMP_NUM_THREADS=1
python3 tools/layered/topology_labs_test.py -v
python3 tools/layered/topology_labs.py --output .agent-scratch/topology-labs
```

The output includes per-fit fingerprints, policy and family metrics, paired
utility changes, topology use and per-episode receipts. The evidence directory
is disposable. No trained checkpoint is installed.

## Frozen transfer extension

Run on the identical paired panels, leaving the original evaluation untouched.
Replace only the learned selector of the target domain with its counterpart from
the other domain, pairing by fit seed. Retain target features, GRU, local weights,
group investigator, router, eligibility, STOP/WAIT and action budgets. Verify
source coefficients and target hashes against the main report. No target selector
fine-tuning or score-driven policy choice. Compare pooled utility and F1 on each
domain and panel with all three fixed graph choices and the target-trained selector.
This tests selector transfer between simulations sharing feature semantics.

Use the same CPU settings as the main evaluation and run these commands in order.

```sh
OUT=.agent-scratch/topology-labs
python3 tools/layered/topology_labs_transfer.py --output "$OUT/transfer"
python3 tools/layered/topology_labs_transfer.py --output "$OUT/transfer" --reference "$OUT"
```

The first command refits the models on their original training folds to recover
the same frozen coefficients. The second checks their exact identity, scene
alignment and all paired utility deltas. The optional cache shortcut restores
only the original target investigators and planner routers and must pass the
same identity checks. Recipient choice counts in the transfer result use the
order full, disconnected, nearest and exclude recipients without peers.

## Results

All 3,456 distinct cases ran under all six policies. Three fits per domain
matched the prior group and local weight hashes, planner coefficients and
population fingerprints. Each transfer reused the opposite fit's selector
coefficients exactly. Summaries pool 1,728 episodes per domain and policy.

| Lab | Policy | Utility | F1 | Recall | False probes | Decision p50 / p95 CPU, ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Kingdoms | Selective | 1.7207 | 65.84% | 86.28% | 2,967 | 0.81 / 1.68 |
| Kingdoms | Parallel, all peers | 1.7324 | 66.26% | 86.61% | 2,928 | 1.16 / 2.37 |
| Kingdoms | Parallel, no peers | 1.7246 | 65.47% | 86.87% | 3,073 | 1.17 / 2.34 |
| Kingdoms | Parallel, nearest | 1.7321 | 66.21% | 86.66% | 2,940 | 1.46 / 2.91 |
| Kingdoms | Learned | 1.7299 | 65.88% | 86.77% | 2,999 | 1.66 / 3.28 |
| Kingdoms | Transferred from Infil | 1.7284 | 65.95% | 86.69% | 2,983 | 1.80 / 4.48 |
| Infil | Selective | 1.7828 | 65.31% | 86.60% | 3,371 | 0.69 / 1.45 |
| Infil | Parallel, all peers | 1.7825 | 65.56% | 86.76% | 3,343 | 0.98 / 1.94 |
| Infil | Parallel, no peers | 1.7867 | 65.56% | 86.88% | 3,353 | 0.99 / 1.94 |
| Infil | Parallel, nearest | 1.7849 | 65.54% | 86.88% | 3,356 | 1.22 / 2.41 |
| Infil | Learned | 1.7799 | 65.45% | 86.67% | 3,353 | 1.38 / 2.70 |
| Infil | Transferred from Kingdoms | 1.7827 | 65.45% | 86.78% | 3,363 | 1.78 / 3.83 |

On fresh panels the all-peer parallel arm achieved the highest utility in
both domains. On degraded panels the nearest arm led Kingdoms and the no-peer
arm led Infil. These are descriptive comparisons, not a validated rule for
choosing a graph based on noise. Neither task-trained nor transferred selectors
beat the strongest fixed policy on any panel. Transfer timings were collected
in a separate pass with overlapping host workloads. Compare them cautiously.
The selector shares the same public feature layout across these simulations.
Transfer into Studio, Vigil or board-game inputs requires separate tests.
