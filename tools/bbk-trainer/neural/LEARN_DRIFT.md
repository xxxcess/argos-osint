# Sensitivity and elapsed coverage

Run `OPENBLAS_NUM_THREADS=1 python learn_drift.py --out learned` with the same local dependencies as PRICE_EXPERIMENT.md. All results are offline. Four historical sources use 12 placements each. They provide 94 evaluation windows with 41 signed sustained departures under the original rule in resource_drift.py. Offsets repeat histories. These are neither independent incidents nor evidence of real security detection.

## Design

Fixed75 replays price_real.drift_path through 75% elapsed time. It buys one observation in each four-timestamp interval, with a possible extra reading in the final incomplete interval. The sample count is reproducible from metadata and the sampling seed alone. Other methods distribute that exact count over complete windows. Randomized quotas differ by at most one per window. Each window is partitioned into as many consecutive strata as its quota, and a single randomized reading is taken per stratum. All samples are observed chronologically. The detector compares the signed mean of sampled standardized residuals to one standard deviation (stat), or a learned scalar threshold. For each source and horizon, select the best threshold by mean source-level F1 over the other three histories, independent of the evaluation source's labels. Fixed75, stat75 and learned75 share elapsed horizon and budget. The 100 variants use the same reads over more elapsed time and cannot answer at the 75% deadline. No detector sees future samples. All missed later events count against recall.

## Measurements

Totals per four-source replay averaged across placements. Recall and F1 are micro scores pooling all sources and placements. Incorrect directions cost one miss and one false alarm.

| Arm | Recall | False alarms | F1 | Answer bytes | CPU ms | Wall ms |
|---|---:|---:|---:|---:|---:|---:|
| Fixed 75 | 75.20% | 2.83 | 82.59% | 1,045 | 8.31 | 22.25 |
| Statistical 75 | 75.00% | 1.92 | 83.48% | 1,045 | 6.83 | 22.45 |
| Learned 75 | 76.02% | 2.83 | 83.11% | 1,045 | 6.43 | 19.79 |
| Statistical 100 | 91.87% | 4.92 | 90.13% | 1,070 | 7.44 | 24.55 |
| Learned 100 | 93.29% | 6.83 | 88.87% | 1,070 | 7.33 | 18.94 |

The full-horizon statistical control gave the highest F1. Learned thresholds found more events but raised false alarms, especially Niño SST (5.25 per full replay versus 4.08 statistical). Gains came mainly from allowing more elapsed time. At 75% time, the statistical control lowered errors with nearly unchanged recall.

Each arm used 445.42 decoded cells (3,563.33 bytes), including 252 historical reference cells. Four persisted answers occupied 16,384 allocated bytes. Timing includes reference estimation, sampling, alarm generation, serialization and the median CPU write among three verified fsync trials with paired wall time. Fixed75 includes intermediate snapshots from the previous implementation. Training, fixture loading, read-back verification and scoring are outside decision timings. See drift-fits.csv for the source exclusions, fitted thresholds and separate training CPU. Times depend on host load. All 48 fixed runs reproduced the saved original counts and the 240 evaluations matched the per-run input budget.
