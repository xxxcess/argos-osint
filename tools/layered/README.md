# Layered intelligence research

Local CPU evaluation for Dataset Studio, Fleetworks Vigil and BBK. These are isolated experiment adapters with domain-specific weights. They have no production registration, installation, telemetry collection, model activation, external inference or alert authority. The repository's runtime models are not replaced.
See [decision replay](intention.md) for the paired model scores, competing paths and controlled input changes behind the six cloud examples.

See the [execution signal study](cognition.md) for readability, sparse feedback, competing decisions and selective computation.


See the [selective reorganization study](reorg.md) for switch supervision, task outcomes, paired timings and playback evidence.

See the [learned topology study](topology.md) for the opening survey, conditional graph experiments and transfer results.

See the [five-primitive parallel experiment](parallel.md) for paired trials, scheduling checks and bundled-model controls.

## Decision path

1. In the [Studio and Vigil actor](policy.py) a supervised encoder maps each analytical lens or activity channel to its own node. Observation-dependent messages pass between nodes. These edges represent learned context, not established relationships.
2. A GRU retains causal history per node within one session. The actor scores only legal inspections, verifications and stopping, or alert types and deferral. The shared critic estimates return during training.
3. Training uses 20 rounds of imitation and 60 rounds of clipped on-policy updates with continuing teacher supervision. The simulator charges for work, delay, misses and mistakes. After supervised warm-up the policy collects its own trajectories. The imitation arm omits the reward update. The no-graph arm bypasses messages while retaining the same parameter allocation.
4. The simulator verifies legal actions, available resources and outcomes. In Vigil one informational alert ends a session. Each fit calibrates its own cutoff using the maximum alert margin of benign sessions in a separate 4,096-session population, targeting 5% false alerts. False alert rates on tests can differ.
5. [Review allocation](review.py) separately extends the repository's adaptive review scorer with a residual graph ranker, GRU over confirmed feedback and return-based allocation. It samples legal checks and STOP against a four-unit work budget, with observed feedback only. The secondary guarded run replaces the learned STOP with the existing support-aware gate. That diagnostic was added after observing early stops. Interpret it on these same cases as exploratory.
6. [BBK board play](board.md) uses the actual V4 engine, its supervised MoE and outcome PPO with a resource-aware training penalty. [Kingdoms and Infil](labs.md) use their own scenario and evidence contracts. No shared checkpoint or cross-domain transfer is assumed.
7. [Narration](explain.py) is downstream only. A small GRU language model learns six allowed comparison phrasings. A deterministic check constrains direction and inserts scored values and source references. It can describe benchmark differences only. It cannot diagnose a cause or write findings to the app.

## Protocol

The original pilot comes from nightly `672dc55b019726ea8f7d7f5a6d91d09ce22404a3`. The second reference comes from PR 235 at `2bcc4113718da1cee98c077d45070d16846b46c3` (the parent of this experiment). Both use unchanged environments. Each version reruns supervised feed-forward, supervised recurrent and hybrid. Five paired training seeds use 80 rounds of 64 sessions and 320 updates, with unequal model sizes, active decisions and compute. The common test seeds 181201–181203 are shifted populations of 1,024 sessions each. The calibration seed is 181101. Session counts repeat across fits. The summary checks population hashes and averages per-cohort metrics before aggregating across fits. Intervals resample five fit seeds with fixed test populations, so uncertainty is incomplete. The pilot trainers perform their usual internal evaluations too. Elapsed fit time includes different overhead and must not be used for speed comparisons.

Studio precision is verified findings divided by verification attempts. Exact session means the attempted set matches all supported findings. Vigil recall counts timely or late post-onset alerts, even with the wrong type. Type macro F1 penalizes type errors and premature alerts. Exact session requires silence on benign activity or a correct post-onset type. Delay is conditional on detection. The review study separately follows the repository's seed and rank selection on calibration data. Its useful checks are proxy outcomes. Eight evaluation-only tables retain source metadata and hashes. None establish production accuracy.

Use timing reports for single-thread CPU cost. Seed 31 is retrained and its fitted weight hash checked. The same 1,000 common decisions follow 100 warm-ups per policy. Actor, legality masking and selection are included. Environment and reporting are excluded. NumPy actor parity is checked on all three held-out cohorts against the PyTorch model using the same cutoff and history. The primary scores use PyTorch. No energy or installed-app claim follows from this test.

## Reproduction

Python 3.12, NumPy 2.3.5 and CPU PyTorch 2.16.0. From the repository root use an empty scratch directory. The two reference revisions must be available locally. For a checkout containing later pilot changes, use this experiment's original revision.

```sh
set -eu
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
out=.agent-scratch/results
mkdir -p "$out"
git archive 672dc55b019726ea8f7d7f5a6d91d09ce22404a3 tools/rl-pilot | tar -x -C .agent-scratch
for test in test_policy labs_test board_tests; do python3 tools/layered/"$test".py -v; done
for suite in tools/rl-pilot tools/adaptive; do python3 -m unittest discover -s "$suite"; done
for task in workstation vigil; do
  for variant in nightly pilot layered no_graph imitation; do
    python3 tools/layered/compare.py "$task" "$variant" --output "$out/$variant-$task.json"
  done
  python3 tools/layered/review.py "$task" --output "$out/guard-$task.json"
done
python3 tools/layered/summarize.py "$out"
for variant in nightly pilot layered; do python3 tools/layered/timing.py "$variant" "$out"; done
```

Follow [board reproduction](board.md#reproduce) and [lab reproduction](labs.md#reproduction) before running `python3 tools/layered/explain.py .agent-scratch`. Keep full run outputs outside Git.

## December 28, 2026 run

| Endpoint | Current research reference | Layered |
|---|---:|---:|
| Studio F1, PR 235 MLP | 71.39% | 74.31% |
| Vigil type macro F1, PR 235 recurrent | 53.60% | 55.08% |
| Studio adaptive review hits, 240 panels | 323 | 295, guarded 320 |
| Studio eight snapshots, useful checks | 8 | 3, guarded 8 |
| Vigil adaptive review hits, 1,600 panels | 802 | 802, guarded 802 |
| Classic wins vs planner | 24/48 | 22/48 |
| Control wins vs planner | 20/48 | 20/48 |
| Discovery wins vs planner | 6/48 | 6/48 |
| Discovery V2 targets vs MoE | 268/384 | 268/384 |
| Kingdoms fresh, utility | 1.663 | 1.719 |
| Infil fresh, utility | 1.904 | 1.911 |

Keep current defaults. The full pilot beat the PR 235 primary reference on F1 in only three of five fits per domain. Vigil without graph messages had better recall, and supervised graph memory beat full planning on F1 in every Kingdoms and Infil panel. The eight snapshots were already known regression data. Board results use a single retrained reference recipe, with paired starts and both seats. All board win intervals include zero. No candidate is qualified for deployment.

## Original selective execution results

The original report above is retained for comparison. The selective experiments rerun the controls and keep optional computation behind different gates for each decision contract.

- [Studio and Vigil](routing.md) carry temporal state across both exits. Fresh Studio F1 was 75.50% selective versus 76.52% always refined. Vigil reached 58.43% versus 58.19%. Graph use was 25.13% and 34.89%, respectively. Keep the always-on option for Studio when retrieval quality matters most.
- [Adaptive review](review.md) preserves the support-aware stop rule and skips the allocator on simple panels. Studio found 324 useful checks versus 323 under the reference with identical work. The eight previous tables tied at eight. Vigil used no allocator calls and matched the reference at 802 hits.
- [Board execution](board.md) preserves memory and skips nonlinear experts only for greedy decisions whose outcome is already determined. Reruns matched the full layered game outcomes and Discovery V2 search records. Tail latency can still rise.
- [Kingdoms and Infil](labs.md) gate continuation planning. The independent panels used the planner on 25.83% and 33.14% of decisions. Infil lost 5.60 percentage points of recall relative to full planning.

Run each linked protocol in its own output directory. For the original narration command, pass a copy of the labs report at `.agent-scratch/labs/summary.json` as well. The four gates have different units. Do not aggregate their activation percentages or infer device power from CPU times.

## Checking the two early-stop regressions

Run the [routing comparison](routing.md) and [lab comparison](labs.md) with the same seeds and shared frozen models across exits. The previous policies remain available for paired comparisons.

| Task | Previous policy | Revised selective policy | Check |
|---|---|---|---|
| Dataset Studio | `gain` | Refine every proposed stop and uncertain inspection or verification | Compare finding F1, action digests and graph calls against `always` across all three panels. |
| Infil | `utility_gate` | Reconsider stopping when another window can arrive or a visible probe warrants inspection | Compare recall, false probes, precision, F1, utility and planner calls against `layered` on all five panels. |

Vigil retains its calibrated alert policy. Kingdoms keeps its existing planner gate. The review and board studies use separate policies. Rerun them with the linked protocols to check that the change stays confined to the intended tasks. Compare original cohorts for reproducibility and reserve the new cohorts for evaluation. A match on simulated sessions alone cannot establish behavior on installed systems.
