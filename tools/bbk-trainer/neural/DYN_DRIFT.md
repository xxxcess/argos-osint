# Dynamic observation reserve for historical streams

Run `OPENBLAS_NUM_THREADS=1 python dyn_drift.py --out dynamic` from this directory with the offline environment used for LEARN_DRIFT.md. The run repeats the four histories and 12 sampling placements per source. There are 94 nonoverlapping windows with 41 sustained signed departures under the original benchmark definition. Repeated placements are correlated replays, not independent incident labels.

## Design and checks

The original fixed75 trace is replayed with the original sampler. At both elapsed horizons the statistical and previously learned threshold arms are rerun, and a further matched pair shares one mandatory anchor in the first quarter of each completed window. A fixed reserve distributes reads evenly across windows. The dynamic reserve assigns one to four observations per window using only the anchor, the remaining read count and remaining complete window count. Optional probes sample nonoverlapping strata of the rest of that window. The two arms share the same candidate positions and the same one-sigma detector. They differ only in quota selection. There is no borrowing from future readings. A 100% elapsed schedule cannot supply an answer by the earlier deadline.

For each held-out source and horizon a three-output ridge regression learns the benefit of one, two or three extras relative to the anchor alone. It uses 16 counterfactual placements per eligible training window on the other three histories. Signed correct alarms earn one unit, incorrect ones cost half a unit and silence earns zero. The features are the clipped absolute seasonal residual, its square, four hinge terms and an intercept. The ridge penalty is two except on the intercept. A fixed quadratic pacing penalty of 0.04 discourages diverging too far from the remaining average quota. The controller constrains quotas to preserve at least one and at most four observations for each later window.

Training excludes the evaluation source and a poisoned-source refit must give identical coefficients. Runtime assertions verify strictly chronological reads, no horizon overruns, equal observation budgets and equal answer sizes within each horizon. Ground truth is joined for evaluation only, charging misses even beyond the 75% deadline. All arms charge the same historical reference and retain the same summary encoding as LEARN_DRIFT.md. CPU includes reading, inference, plan construction, sampling, serialization and the median CPU write among three fsync trials with paired wall time. The original fixed75 records extra intermediate snapshots. Training time, the 168-byte per-model coefficient payload, fixture preparation, label evaluation and verification are separate from online totals. Host timings vary.

## Outcomes

Micro scores pool signed counts across sources and placements. The remaining columns average totals for a four-source replay. The 432 paths all matched their paired input counts. The 240 reruns of previous controls matched the saved hit, goal, error, observation and retained-byte counts exactly. All 1,296 checkpoint writes passed read-back verification.

| Method | Recall | False alerts | F1 | CPU ms | Wall ms |
|---|---:|---:|---:|---:|---:|
| Fixed 75 | 75.20% | 2.83 | 82.59% | 13.92 | 39.27 |
| Statistical 75 | 75.00% | 1.92 | 83.48% | 8.95 | 32.88 |
| Learned threshold 75 | 76.02% | 2.83 | 83.11% | 9.38 | 34.46 |
| Fixed reserve 75 | 75.20% | 2.58 | 82.87% | 9.38 | 45.06 |
| Dynamic reserve 75 | 75.61% | 2.08 | 83.69% | 13.87 | 36.48 |
| Statistical 100 | 91.87% | 4.92 | 90.13% | 11.41 | 45.36 |
| Learned threshold 100 | 93.29% | 6.83 | 88.87% | 11.76 | 33.19 |
| Fixed reserve 100 | 92.48% | 4.75 | 90.64% | 15.10 | 46.28 |
| Dynamic reserve 100 | 93.90% | 4.42 | 91.76% | 17.01 | 54.66 |

Across four sources each method read 445.42 cells on average, including 252 fully observed reference cells. This is 3,563.33 decoded bytes. All persisted answers used 1,045 logical bytes at 75% elapsed and 1,070 at full time, with 16,384 bytes allocated across the four files. The dynamic controller changed quotas in an average 16 of 69 windows at 75%, and 45.17 of 94 windows at full elapsed.

At full elapsed the dynamic reserve improved pooled F1 over its matched fixed reserve by 1.12 percentage points. Niño F1 rose from 75.77% to 82.46%, and US unemployment from 85.17% to 86.11%, though unemployment had three additional false alarms across all placements. Electrical turnover was unchanged and Nile F1 declined from 95.00% to 91.61%. The 75% F1 margin over statistical sampling was only 0.21 points and CPU cost rose. These are exploratory comparisons on the same previously evaluated sources, insufficient to select a production policy.
