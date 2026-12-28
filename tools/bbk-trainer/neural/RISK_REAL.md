# Simulation-trained exploration on historical data

From the trainer directory use the environment in RESOURCE_EXPERIMENT.md and run `OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 python risk_real.py --out risk`. The three risk policies come entirely from Kingdoms training cases, Infil training cases or their union. They are applied without fine-tuning on any real source. Compare against statistical sampling, the previous fixed reserve and a source-specific allocation model fitted to the other tables or other streams. These comparisons measure simulation-to-archive transfer through hand-designed adapters. They cannot establish field performance. Twelve placements reuse the same archives.

## Table adapter

Use the original no-proxy statistical cues and random-access schedule. Keep the representative sample and random exploration slots. For each focused batch, reserve at least 10% rounded up for candidates with the least observed block support, tied by seeded permutation. The mean risk of the top batch-sized subset sets the budget up to 30% rounded up. Any additional protected slots prioritize high risk. Allocate remaining focused probes by statistical score. Scores use only information available before the batch. The floor guarantees work aimed at low-support regions, not coverage of every block, field, class or event. Verify that reads are unique and that the 75% target cap and retained answer size are identical within each comparison. Missing-rate error uses only the matched representative sample and therefore does not depend on targeted discovery. Seattle positives are days with at least 25 mm of rainfall. The Seattle comparison skips all auxiliary weather columns.

## Stream adapter

Reuse the chronological sampling plans from DYN_DRIFT.md, including the charged reference and one guaranteed anchor per complete window. Convert the absolute standardized anchor into bounded magnitude (half its size clipped at one) and proximity to the one-sigma alarm boundary (one minus the distance, floored at zero). Use magnitude as strength and deviation, proximity as relationship and novelty, 0.25 breadth, neutral 0.5 persistence and 0.7 for quality and attribution. The latter constants reflect missing context, not measured probabilities. Risk adjusts the current mean remaining quota by up to one observation in either direction. Clamp each choice to one through four observations while preserving feasible future quotas. The signed detector is unchanged. Future periods count against recall at the earlier deadline. Matching read counts over a longer horizon requires waiting for those later observations.

## Evidence

The per-placement CSV includes each reading count, observed bytes, logical answer and filesystem allocation, CPU and wall time. CPU includes the local decision loop, encoding and a synchronized write chosen by median CPU among three verified writes. Exclude setup, training, read-back verification, source loading and offline scoring. All schedules use preloaded eight-byte cells. Model storage, temporary tables and masks are separate from answer bytes. Timings vary on shared hosts. Real-means summarizes each source and real-streams pools each replay across the four histories. Only streams emit alerts. Checks include strict chronology, feasible quotas, exact per-source budget equality, matching denominators, protected counts and stable missing-rate estimates.

## Measured replay

All 840 trials met their budgets. All 444 historical control rows matched earlier hit, goal, input byte, retention and applicable false alarm counts. The shared model's table probe floors were 84 on Seattle, 131 on CO₂ and 626 on fertility, summed across the 13 batches. All sampled table answers took 368 bytes. Errors in representative missing-rate estimates were unchanged at 0.898 and 0.617 percentage points for CO₂ and fertility.

| Training or policy | Rain recall | CO₂ missing recall | Fertility missing recall | CPU ms across three tables |
|---|---:|---:|---:|---:|
| Statistical | 76.47% | 98.31% | 99.94% | 102.35 |
| Fixed reserve | 77.45% | 98.45% | 99.95% | 118.14 |
| Dynamic archive control | 75.74% | 98.16% | 99.96% | 120.57 |
| Kingdoms | 76.47% | 98.45% | 99.96% | 307.90 |
| Infil | 76.47% | 98.45% | 99.96% | 288.62 |
| Shared | 76.72% | 98.45% | 99.96% | 316.84 |

Each arm read 1,096 precipitation cells, 1,713 CO₂ cells and 8,541 fertility cells. The shared reserve found four more heavy rain days than the dynamic control across twelve orders, three fewer than fixed reserve. These results do not support replacing the fixed reserve with the more expensive shared adapter for static tables.

| Full elapsed coverage | Recall | False alarms | F1 | CPU ms |
|---|---:|---:|---:|---:|
| Statistical | 91.87% | 4.92 | 90.13% | 5.12 |
| Fixed reserve | 92.48% | 4.75 | 90.64% | 9.27 |
| Dynamic archive control | 93.90% | 4.42 | 91.76% | 9.91 |
| Kingdoms | 93.29% | 4.08 | 91.80% | 25.26 |
| Infil | 93.09% | 3.92 | 91.88% | 24.47 |
| Shared | 92.89% | 3.83 | 91.86% | 29.07 |

The streams used 445.42 cells per four-history replay on average. They retained 1,070 answer bytes at full elapsed time or 1,045 at 75%. Shared transfer lowered full-time false alerts with a roughly one-point loss in recall versus the dynamic archive control. At the earlier deadline shared F1 dropped to 81.87% with 3.25 false alerts versus 83.69% and 2.08 for the dynamic control. Alarm reductions did not generalize across deadlines.
