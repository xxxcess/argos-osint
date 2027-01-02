# Selective graph reorganization in the BBK research labs

## Protocol fixed before evaluating new episodes

Use the same fit-specific opening survey as topology_confirm. Keep all
investigator, GRU, local head and planner router parameters frozen. Treat the
previous +1200/+1300 confirmation rollouts as development data. They no longer
serve as independent evidence for this policy. For each domain and parameter
seed separately, learn a pairwise ridge estimate of remaining utility gain.
Use only fixed-topology comparisons whose action and verified receipt prefixes
are identical. Include tied outcomes. Stop following a pair at its first
different action. Differences in final utility at identical prefixes cancel
the accrued reward. This is a switch-to-and-hold training target. After an
actual switch, later reorganization can invalidate that approximation.

Legal graphs use all visible same-key neighbors, the nearest such neighbor or
no peer messages. The expected utility gate observes the current public survey,
changes in that survey since entry and the previous step, observed feedback,
queue and arrivals. No hidden outcomes enter inference. Ridge penalty 4,
unpenalized intercept. Fit only where graph rows can actually differ. The
selective policy reconsiders after a new arrival or a verified check on a
key with remaining candidates. To switch, the predicted advantage over the
incumbent must exceed 0.02 utility. A reverse move to the previous graph needs
0.05. Hold the new graph for at least one intervening decision. A matched
unrestricted comparator rescores every step after entry and changes on any
positive predicted advantage. Other controls are the incumbent selective
model, all three static parallel graphs, the prior per-recipient selector
and the opening survey alone. All retain the ordinary Infil stopping guard.

Primary comparison is mean utility versus the opening survey. Also compare
F1, recall, precision, verified false probes, work, decision and full episode
CPU, graph transitions and eligibility. Use 20 scenarios per family for each
of three paired fits (80121–80123) on previously unused +2400 and +2500
(degraded) panels. Check content and ID disjointness from historical panels.
Rotate policy order. Simulations use one CPU thread. Do not choose thresholds
from new results. No production activation or native benchmarks.

## Results

The 1,440 synthetic episodes yielded 11,520 policy runs. Each domain has
720 paired episodes, split evenly between fresh and degraded. Utility is
per episode. F1 and recall pool verified probes and targets within a domain.

| Domain | Policy | Fresh utility | Degraded utility | Pooled utility | F1 | Recall |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Kingdoms | Incumbent selective | 1.7807 | 1.6793 | 1.7300 | .6628 | .8860 |
| Kingdoms | All neighbors | 1.7675 | 1.6887 | 1.7281 | .6629 | .8835 |
| Kingdoms | Disconnected | 1.7791 | 1.7007 | 1.7399 | .6616 | .8936 |
| Kingdoms | Nearest | 1.7702 | 1.6970 | 1.7336 | .6643 | .8867 |
| Kingdoms | Per recipient | 1.7767 | 1.6844 | 1.7305 | .6621 | .8860 |
| Kingdoms | Opening | 1.7699 | 1.6922 | 1.7311 | .6631 | .8860 |
| Kingdoms | Unrestricted | 1.7755 | 1.7003 | 1.7379 | .6629 | .8904 |
| Kingdoms | Reorganize | 1.7691 | 1.6979 | 1.7335 | .6626 | .8879 |
| Infil | Incumbent selective | 1.8967 | 1.7511 | 1.8239 | .6583 | .8537 |
| Infil | All neighbors | 1.9053 | 1.7421 | 1.8237 | .6586 | .8548 |
| Infil | Disconnected | 1.9062 | 1.7415 | 1.8239 | .6599 | .8537 |
| Infil | Nearest | 1.9096 | 1.7532 | 1.8314 | .6605 | .8575 |
| Infil | Per recipient | 1.9079 | 1.7487 | 1.8283 | .6589 | .8564 |
| Infil | Opening | 1.9086 | 1.7581 | 1.8333 | .6601 | .8575 |
| Infil | Unrestricted | 1.8990 | 1.7413 | 1.8202 | .6580 | .8526 |
| Infil | Reorganize | 1.9051 | 1.7448 | 1.8249 | .6586 | .8543 |

Reorganization cut graph switches from 870 to 292 in Kingdoms and 1,090
to 342 in Infil. Kingdoms had 292 switches after a related receipt.
Infil had 249 after arrivals and 93 after a related receipt, counting
simultaneous events as arrivals. The gate scored 1,674 versus 2,362
post-entry decisions in Kingdoms and 1,941 versus 2,659 in Infil.

Most switches had no measurable effect on final reward. Relative to opening,
Kingdoms reorganized in 290 episodes, gained utility in 11 and lost it in 17.
Infil reorganized in 325, gained in 15 and lost in 15. The fit-specific mean
utility deltas were −.0029, −.0036, +.0138 in Kingdoms and −.0089, −.0214,
+.0052 in Infil. Reorganization increased mean false probes from 1.7444
to 1.7569 in Kingdoms and reduced them from 1.8917 to 1.8903 in Infil.
The best static graph by observed utility beat reorganization in both labs.
These are descriptive comparisons across three fits. Leave the incumbent in place.

The main run includes common per-step observation summaries and replay trace
logging for the three dynamic arms. A second matched timing pass disabled
replay capture in all three and computed the opening-only survey once.
All six pooled receipt hashes matched. CPU time in milliseconds includes
routing and perception. The episode figures include simulator work. Machine
load differed between passes, so use only within-pass comparisons.

| Domain | Policy | Decision p50 / p95 | Episode p50 / p95 |
| --- | --- | ---: | ---: |
| Kingdoms | Opening | 0.858 / 1.449 | 4.168 / 6.809 |
| Kingdoms | Unrestricted | 1.038 / 1.605 | 5.035 / 7.733 |
| Kingdoms | Reorganize | 1.037 / 1.600 | 5.028 / 7.561 |
| Infil | Opening | 0.876 / 1.448 | 4.795 / 7.336 |
| Infil | Unrestricted | 1.076 / 1.713 | 5.828 / 8.806 |
| Infil | Reorganize | 1.065 / 1.700 | 5.770 / 8.634 |

Monitoring still requires a visible-frame summary on each decision, even
when the gate skips scoring. Median episode CPU rose about 20% over opening.
Only 1,039 of 11,895 Kingdoms and 917 of 12,317 Infil development prefixes
had unequal utility across the compared graphs. Prefixes share episodes,
and the fixed-graph comparisons provide little supervision for repeat
switches. These limitations warrant testing a cheaper event detector and
training on direct switch interventions before considering a rollout.

## Reproduction

Use the Python environment for the layered labs with NumPy and CPU PyTorch.
Start from the repository root with topology_labs, topology_opening and
topology_confirm outputs in the first directory. The optional cache argument
points to the frozen parallel_labs models. Omit it to refit the investigator.
The primary runner checks model and router identity against prior results.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
export PYTHONPATH="$PWD/tools/layered:$PWD/tools/bbk-trainer/neural:${PYTHONPATH:-}"
out=.agent-scratch/reorg-labs
python tools/layered/reorg_labs_test.py -v
python tools/layered/reorg_labs.py .agent-scratch/topology-labs "$out" --cache .agent-scratch/parallel-labs
python tools/layered/reorg_labs_timing.py "$out" --cache .agent-scratch/parallel-labs
```

The primary run writes fitted coefficients, population hashes, pooled metrics
and paired changes to `summary.json`, full policy outcomes to
`episodes.jsonl.gz` and all 4,320 dynamic traces to `trace.json`.
Each step records the graph before and after the decision, eligibility
evidence, estimated gain and threshold when scored, selected action, verified
hit, work and cumulative utility. STOP is −1 and WAIT is 10. The second run
writes `timing.json` only after confirming receipt parity.
