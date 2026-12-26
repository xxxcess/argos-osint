# Real evidence acquisition before screening

The test compares a deterministic price check with the fixed 75% control and the earlier balanced learned stopping model. A decision can save the initial side-column scan only when it precedes that scan.

## Seattle heavy rain

The goal is to identify days with precipitation at least 25 mm. There are 34 such days in 1,461. At unit cost per numeric cell, buying wind and two temperature columns would cost 4,383 observations before reading any precipitation. The price check compares that lower bound with the 1,461 reads needed for a census. It takes only schema counts and the budget as inputs. Under a hard cap of 1,096 cells, it instead chooses the existing no-side sampler. A direct census is feasible under the original proxy route's total budget but exceeds the hard target-only cap.

| Method | Mean hits | Recall | Target + side cells | Decoded bytes | CPU ms | Wall ms | Answer bytes |
|---|---:|---:|---:|---:|---:|---:|---:|
| Fixed 75%, with side scan | 33.33 | 98.04% | 1,096 + 4,383 | 43,832 | 12.16 | 37.31 | 368 |
| Balanced stopping after side scan | 21.33 | 62.75% | 365 + 4,383 | 37,984 | 9.51 | 22.38 | 368 |
| Preflight, direct census | 34 | 100% | 1,461 + 0 | 11,688 | 4.41 | 24.69 | 184 |
| Preflight, hard 75% cap | 26 | 76.47% | 1,096 + 0 | 8,768 | 10.36 | 28.29 | 368 |

These are arithmetic means for 12 placements on one table. The direct scan is deterministic. It needs one summary because population estimates no longer require a separate representative sample. All answers occupied 4,096 physical bytes on this host. The summary preserves total hit count and the latest 16 positive IDs. A 100% discovery rate does not imply retention of all event IDs.

## Other panels

The price check left the fixed 75% path unchanged when no optional side acquisition was offered. This is a control, not an improvement claim. The chronological tests stop at 75% of elapsed post-reference time under quarter-rate monitoring. All reference reads are charged. Signed shifts are defined by the original benchmark, including unobserved later windows in the denominator.

| Source | Recall | Mean observations | CPU ms | Answer bytes |
|---|---:|---:|---:|---:|
| Fertility missing values | 99.94% | 8,541 | 90.28 | 368 |
| Weekly CO₂ missing values | 98.31% | 1,713 | 12.57 | 368 |
| Seattle without proxies | 76.47% | 1,096 | 10.36 | 368 |
| Nile | 61.90% | 35 | 0.45 | 206 |
| Unemployment | 100% | 70 | 0.72 | 215 |
| Electrical turnover | 70.59% | 86.17 | 0.88 | 300 |
| Niño | 72.22% | 254.25 | 2.54 | 324 |

## Replay and checks

From the neural trainer directory, use the dependencies and prior real trace generation from PRICE_EXPERIMENT.md. Run the following with the supplied priced/real.json or an equivalent prior real trace.

```bash
OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 python acq_real.py --cache priced --out acquisition
```

The preflight freezes routes before collecting fresh metered prefixes. The separate proxy reference arm still reads its own side columns. Only the earlier balanced control fits the previous stopping model, excluding both Seattle variants together and each other evaluated source in turn. All methods share its cost scales. No training data or scores enter the preflight. No neural calls are needed on these real sources. Acquisition uses the preloaded float64 reader in price_real.py, excluding CSV ingestion, fixture construction, evaluator labels, model fitting and reporting. Measurements include policy dispatch and decisions, decoding, summary updates and serialization, and one flushed and synced answer write. Identical prefixes share acquisition costs and the median-CPU trial of three paired writes, with matched wall time. The shared host had concurrent jobs, so wall times include substantial scheduling and storage variability. The cost weights and scales are illustrative preferences, not currency or measured energy.

Outputs are real.csv (384 decisions), real-summary.csv (arm means), and real-io.csv (write trials). The embedded checks cover side-price sensitivity, the pre-read cap, no optional sources, accounting identity, census completeness, matched no-side outcomes, fixed work and measured byte sizes. This is an offline comparison on the same historical sources. It does not establish general improvement on new data.
