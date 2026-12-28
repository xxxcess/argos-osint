# When should the cloud reorganize?

**Retain the existing defaults.** The learned policies changed graphs less often. Monitoring still cost CPU time, and the gains in task quality did not consistently survive comparison with a simpler policy. The most promising result for efficiency was eliminating unnecessary checks when training found no useful alternatives.

This is an offline comparison of selective changes during an investigation. It extends the opening survey and repeated selection study on the same model families. The gate starts with an initial graph, retains memory, and considers a switch when visible evidence changes. A candidate must clear a minimum predicted benefit. The specific supervision and legal graph options differ by task. No production weights, alert authority, live monitoring or runtime defaults changed.

## Did a change matter?

On two BBK investigation tasks, 1,440 new cases ran through eight policies each. Against holding the opening graph throughout, **615 investigations switched at least once, 155 took a different sequence of actions, and 58 finished with a different utility score.** The changes improved 26 outcomes and worsened 32. The rest tied. Multiple switches can occur in one investigation.

| Outcome against opening only | Kingdoms | Infiltration | Total |
|---|---:|---:|---:|
| Investigations | 720 | 720 | 1,440 |
| Changed graph at least once | 290 | 325 | 615 |
| Different actions | 77 | 78 | 155 |
| Higher utility | 11 | 15 | 26 |
| Lower utility | 17 | 15 | 32 |
| Same utility | 692 | 690 | 1,382 |

We verified identical action receipts up to the first change. In a separate diagnostic, the three fixed graphs disagreed on final utility in **86 of 615** switched episodes (14.0%) and **126 of 825** held episodes (15.3%). This proxy gives no indication that the gate reliably concentrated changes on graph-sensitive cases. It compares fixed policies from the start and cannot identify the causal effect of an individual mid-session switch.

The more useful training target is the expected value of changing the **next consequential decision**. A controlled follow-up would branch from the exact same live state, continue with and without the proposed switch and charge for monitoring. The current comparisons of matching prefixes can only approximate this when later actions diverge.

## Kingdoms and Infiltration

A confirmed check involving a remaining peer, or the arrival of new probes, makes the current graph eligible for review. The model compares all visible same-key peers, the nearest eligible peer and no peer messages. The gate needs over 0.02 predicted improvement to switch and over 0.05 to reverse a change. It waits at least one intervening decision before switching again.

| Measure | Kingdoms | Infiltration |
|---|---:|---:|
| Utility, opening only | 1.7311 | 1.8333 |
| Utility, selective changes | 1.7335 | 1.8249 |
| Utility, strongest fixed graph | 1.7399, no peers | 1.8314, nearest |
| F1, opening → selective | 66.31% → 66.26% | 66.01% → 65.86% |
| Recall, opening → selective | 88.60% → 88.79% | 85.75% → 85.43% |
| Switches, unrestricted → selective | 870 → 292 | 1,090 → 342 |
| Median episode CPU, opening | 4.168 ms | 4.795 ms |
| Median episode CPU, unrestricted | 5.035 ms | 5.828 ms |
| Median episode CPU, selective | 5.028 ms | 5.770 ms |

Relative to the opening survey, utility changed by +0.0024 in Kingdoms (95% interval −0.0069 to +0.0124) and −0.0084 in Infiltration (−0.0181 to +0.0008). The intervals use 4,000 resamples of complete paired episodes within each fit and panel. A few large gains offset a larger number of losses in Kingdoms. In Infiltration, gains and losses were equally frequent, and the losses were larger in total.

Switches fell **67.7%** versus unrestricted rescoring. Median CPU was close to unrestricted and about 20% above opening only. The timing pass disabled trace collection and verified the original receipts on 4,320 additional replays. The gate still spends time summarizing observations when no switch occurs. Three paired fits used separate fresh and degraded panels. Earlier confirmation data became training material and were excluded from the new test data.

## Classic, Control and Discovery

The board gate uses visible changes and teacher agreement. It waits three decisions per unit, requires a choice between legal actions and switches only above a predicted 0.10 advantage. The recurrent state follows the unit across changes. An independent second panel used fresh seeds with the same frozen selector. Each cell below counts wins against the planner out of 48 games per mode across the two panels. Discovery V2 counts targets found out of 384.

| Policy | Classic | Control | Discovery | Total wins | Discovery V2 |
|---|---:|---:|---:|---:|---:|
| MoE recipe refit | 24 | 22 | 6 | 52 | 256 |
| Repeated selection | 25 | 24 | 5 | 54 | 256 |
| Opening only | 25 | 22 | 4 | 51 | 256 |
| Selective changes | 26 | 24 | 5 | 55 | 256 |

The first panel favored selective changes over MoE by 30 wins to 26. The second finished 25 to 26. The pooled difference was +2.08 percentage points (95% interval −2.08 to +6.25). Against repeated selection, the pooled gain was one win in 144 games. The 95% intervals include zero. The board comparison uses a refit of the MoE recipe. Identity with installed tensors is unverified.

The switch rate fell from 1,663/9,074 to 964/9,071 transitions, about **42% fewer**. Mean board decision CPU rose from 1.970 to 2.037 ms, compared with 1.741 ms for opening only and 1.752 ms for MoE. All 192 Classic replay and visibility checks passed. Every arm exceeded the Classic latency budget once per panel on the shared host.

In Discovery V2 the gate never switched. All four neural policies located 256 targets. The adaptive heuristic located 305. None of the 1,417 V2 training observations separated the graph options by teacher agreement. The stronger signal here is the gap in search strategy.

## Checked-in Dataset Studio and Fleetworks Vigil models

These packaged interfaces make a single decision per case. The corresponding experiment learns whether to override the default connectivity once. It never carries state between unrelated tables or events. All results here use the checked-in artifacts in offline harnesses.

**Studio.** On 800 fresh generated tables, primary selection stayed at 85 verified role matches, 68 wrong roles and 647 abstentions. Expanded selection stayed at 82 matches, 95 wrong roles and 623 abstentions. The new gate overrode two expanded routes and changed no winners. A fixed shared-field graph gained three matches, four fixes and one loss. All policies abstained on all seven public snapshots. Expanded p95 CPU rose from 1.69 to 26.10 microseconds for the reranking step alone.

**Vigil.** A correct decision here means the chosen action was acceptable under the challenge rubric. A miss means deferring a required action. These categories answer different questions.

| Policy | Accepted / 3,456 | Missed / 1,800 | Unnecessary | p95 CPU |
|---|---:|---:|---:|---:|
| Bundled | 2,867 | 115 | 4 | 0.333 ms |
| Related observations | 2,886 | 106 | 0 | 0.569 ms |
| Earlier learned policy | 2,899 | 125 | 0 | 0.349 ms |
| Selective override | 2,885 | 122 | 4 | 0.386 ms |

Selective routing overrode 341 cases, changed 37 outputs, recovered five misses and introduced twelve. Even with a four-unit training penalty for each new miss, it missed **seven more required actions** overall. Related observations reduced net misses but introduced 13 new misses. No intervention qualifies on this evidence. A second run reproduced the non-timing results for both applications.

## Sequential pilot models

In these separate simulators a policy can react to later observations within the same session. Five paired fits each used 3,072 shifted sessions per task. The same sessions repeat across fits. We verified the old backbone fingerprints and the test cohort digests. The nightly reference uses its own isolated hybrid trainer. Pilot accuracy is separate from packaged-model accuracy.

| Policy | Studio finding F1 | Vigil alert recall | Vigil false alerts |
|---|---:|---:|---:|
| Nightly hybrid refit | 68.33% | 14.74% | 5.12% |
| Existing selective exit | 76.96% | 50.19% | 4.04% |
| Earlier three-way selector | 76.96% | 50.46% | 4.02% |
| New gate, opening only | 76.96% | 51.34% | 4.15% |
| New gate, rescore every step | 76.96% | 50.17% | 4.09% |
| New gate, selective changes | 76.96% | 49.86% | 4.01% |

**Studio.** No eligible training decision distinguished local, single-emitter and full routes by teacher correctness on any fit. The learned plan stayed local. Mandatory full checks for close calls and proposed stops still occurred on 22,975 of 40,437 active decisions. These are safety overrides. They do not represent learned changes.

**Vigil.** The new gate changed routes 6,492 times across 272,205 later decisions. Rescoring every step changed routes 8,669 times across 272,138. Alert recall fell 0.34 percentage points against the existing selective exit (95% interval −1.03 to +0.12). The small reduction in false alerts did not offset the recall concern. The fixed single emitter reached 51.95% recall with 4.16% false alerts. Alert recall includes alerts with the wrong type. The evidence also reports type macro F1 and exact sessions.

**Execution cost.** A second implementation precomputes change decisions and removes the monitor entirely when every context prefers the local route. On Studio this reduces to the existing guarded exit. The mean of per-fit 95th percentile CPU times was 0.288 ms for both. On Vigil it measured 0.164 ms versus 0.208 ms for the existing exit, 0.156 ms for the opening-only version and 0.168 ms for full rescoring. The lower cost against the existing exit came with lower recall. The original array implementation of the new gate cost 0.357 ms at p95 on Vigil. The additional timing pass checked action scores and active routing against the batch implementation on separate examples. Performance depends on implementation and workload.

## Scope and interpretation

The policies learn from labeled or simulated training episodes and remain frozen during evaluation. They adapt their routes during a session. These runs do not update weights from live user data. Each harness reports its own CPU window. Timings exclude installation and training and should be compared only within the same harness. All tests ran on a shared Linux CPU. Generated tasks, simulated outcomes and selected replays do not establish production accuracy.

The interactive replay shows logged graph choices. The opening pulse, color, particle positions and illuminated paths illustrate the sequence. The geometry itself was never an accuracy target.

## Reproduce

Follow the [baseline setup](README.md), [board study](reorg_board.md), [laboratory study](reorg_labs.md) and [packaged controls](reorg_bundled.md). All outputs are offline. The three prior topology studies must be available for identity checks and development prefixes. Run the following from the repository root after preparing the original [topology pilot outputs](topology.md) and the separate nightly pilot directory.

```sh
set -eu
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
p=tools/layered
out=.agent-scratch/reorg
mkdir -p "$out"
for test in reorg_tests reorg_board_tests reorg_labs_test reorg_bundled_tests routing_tests topology_tests; do
  python3 "$p/$test.py" -v
done
for task in workstation vigil; do
  python3 "$p/reorg_eval.py" "$task" --out "$out" --previous .agent-scratch/topology --nightly .agent-scratch/tools/rl-pilot
  python3 "$p/reorg_eval.py" "$task" --out "$out" --previous .agent-scratch/topology
done
python3 "$p/reorg_online.py" "$out"
python3 "$p/reorg_summary.py" "$out"
python3 "$p/reorg_trace.py" "$out"
python3 "$p/reorg_diagnostic.py" .agent-scratch/reorg-labs
```

Each pilot uses 4,096 training sessions at 816000 plus the fit seed. The learned table estimates teacher agreement gain versus local with 32 zero-gain observations per context and a 0.004 graph price. Context uses local margins and coverage for Vigil or margin and winner family for Studio. A changed context after two decisions may move to a graph above a 0.010 margin or return to local above 0.002. Vigil uses a provisional common cutoff for supervision and separately calibrates each final policy on 181101. Evaluation panels are 695611–695613. CPU measurements use the same active observation stream at 695600 after warming up 16 of 192 sessions. The optimized check uses 695699. The optional pilot cache contains numeric tensors from the same fit procedure and requires verified fingerprints. Intervals enumerate bootstrap resamples over five fits with test panels fixed. They do not cover all variation or multiple comparisons.
