# Learned pricing, drift and protected exploration

## Plan and boundaries

Work on experiment/shared-resource-policy-1226 from 6e41d2e5d7e0c9458c60724ca31efedee0ddb611. Implement an opt-in BBK experiment and separate table and stream adapters. Verify splits, public inputs, paired controls, action budgets, persisted answers and CPU costs locally. No native integration, packaging, release or remote workflow dispatch. This round uses the previously evaluated panels to compare mechanisms. Treat results as exploratory, with no new independent qualification data.

## BBK policy

The shared statistical allocator supplies a probability for every legal probe. For each domain and repetition fit a two-output ridge model on the independent training seed 984000 + repetition. On each statistical trajectory with at least two choices, run a shadow neural ranking. Record the gain in immediate verified hits relative to the statistical choice (−1, 0 or +1) and incremental CPU milliseconds. Only the training evaluator can access both labels. The input includes the top two probabilities, margin, uncertainty, shortlist length and leading candidate's public features. The ridge coefficient is 2 with an unpenalized intercept.

At evaluation, buy inference if predicted gain exceeds 0.002 times predicted CPU milliseconds, floored at 0.1 ms. This exchange rate is a chosen preference. The gain and time predictions are learned. We predict one-step yield and do not train on long-run counterfactual trajectories. Shadow and purchased neural calls start with empty recurrent state and the current public history. Fixed75 retains its original recurrent behavior. Runtime timings include quote overhead. Neural ranking reuses the already acquired candidates and does not increase the receipt size. Machine load during fitting can change quotes and routing on a new run.

The reserve offers every tenth action to a public candidate scoring at least 0.20 on sparse novelty corroborated by deviation or relationship, or recent broad persistent deviation. Its score adds 0.35 times statistical probability. It searches already acquired shortlists, preserves the shared WAIT gate and returns unused slots to normal work when no candidate qualifies. No family labels enter selection. Reporting counts completed reserve probes, which may coincide with ordinary choices. Pending streams retain eligibility under the prior reopen quote.

The five arms share the same rounded 75% maximum. Fixed75 and stat reproduce the prior controls. Learned combines priced shortlist reopening with the learned router. Reserve applies priced reopening and the reserve to statistical ranking. Combined enables both. Use combined versus learned to isolate the reserve and combined versus reserve to isolate learned routing. A direct comparison to stat also includes the reopening policy.

## Reproduction

Use the environment, trusted base checkpoint and allocator described in RESOURCE_EXPERIMENT.md and ACQUISITION.md, from tools/bbk-trainer/neural. The published experiment uses trusted cached domain rankers via --cache. The command below regenerates them if omitted. The --learn flag runs all eight repetitions unless --rep is supplied. Use an empty output directory. The baseline-only experiment is still available without --learn.

```bash
export OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1
python -m unittest -v test_learn test_acq test_price_policy test_resource_policy
python acq_bbk.py --learn --base "$CHECKPOINT" --model results/allocator0.json --out learned
python learn_audit.py learned --prior sequential
python learn_drift.py --out learned
python learn_tables.py --out learned
```

The evidence archive includes allocator.json and the eight sequential control files. Use --model allocator.json when replaying from that archive. Without prior controls, omit --prior. The audit compares both reference payload hashes, targets and acquisition counts. The BBK recall CSV reports pooled hits and percentile intervals for paired changes in percentage points over 10,000 resamples of eight repetitions per panel. Intervals are descriptive and unadjusted. The fit CPU and model size copied into run rows should be counted once per domain and repetition. Router JSONs contain the learned weights used for this run.

Timing covers the measured policy loop on preloaded inputs, simulation, encoding, summaries and one synchronized output write chosen by median CPU of three verified trials. Exclude imports, fixture setup, fitting, weights loading, label scoring and audit files. Wall times include shared-host contention. Input bytes represent benchmark encodings. Storage measures final answer bytes and allocated blocks, excluding process memory and model weights. See LEARN_DRIFT.md and LEARN_TABLES.md for the real-source protocols. The table and BBK rankers are separate models. Historical stream sensitivity uses statistical threshold fitting.

## BBK results

All 64 reference answers matched historical hashes. The table sums runtime cost across 32 pools per method. Training cost appears separately. CPU measurements include a synchronized answer write.

| Method | Hits | Recall | CPU seconds | Calls | Reserved probes | Read bytes | Answer bytes |
|---|---:|---:|---:|---:|---:|---:|---:|
| combined | 3700 | 83.16% | 20.16 | 1516 | 692 | 4132180 | 382032 |
| fixed75 | 3673 | 82.56% | 68.71 | 7188 | 0 | 4177853 | 382032 |
| learned | 3720 | 83.61% | 18.83 | 1691 | 0 | 4131981 | 382032 |
| reserve | 3692 | 82.98% | 3.44 | 0 | 692 | 4130007 | 382032 |
| stat | 3712 | 83.43% | 2.43 | 0 | 0 | 4236991 | 382032 |

| Test | Fixed75 | Stat | Learned | Reserve | Combined |
|---|---:|---:|---:|---:|---:|
| kingdoms fresh all | 85.86% | 85.58% | 85.58% | 84.66% | 84.66% |
| kingdoms shift all | 79.91% | 80.37% | 80.73% | 79.82% | 80.28% |
| infil fresh all | 84.37% | 88.12% | 88.21% | 87.69% | 87.77% |
| infil shift all | 80.09% | 79.56% | 79.82% | 79.64% | 79.82% |
| kingdoms fresh sparse | 86.18% | 91.06% | 91.06% | 92.68% | 92.68% |
| kingdoms shift sparse | 87.60% | 89.92% | 91.47% | 91.47% | 92.25% |
| infil fresh delayed | 86.34% | 91.19% | 90.75% | 90.75% | 90.31% |
| infil shift delayed | 78.73% | 80.54% | 80.54% | 81.90% | 81.00% |
| infil fresh drift | 80.82% | 83.67% | 84.49% | 84.08% | 84.90% |
| infil shift drift | 78.67% | 78.67% | 76.89% | 78.67% | 77.33% |
| kingdoms fresh missingness | 82.35% | 86.97% | 84.87% | 84.87% | 84.03% |
| kingdoms shift missingness | 72.91% | 73.71% | 72.91% | 73.71% | 72.91% |

Fitting 16 routers took 46.80 CPU seconds on 4,721 training comparisons, producing 14,613 bytes of serialized weights and metadata. This is additional to the runtime table. Adding training once to learned brings the first experiment to 65.64 CPU seconds, excluding the pre-existing allocator and ranker fits common to the research setup.

Learned used 1,691 neural calls for eight more hits than stat. The combined reserve made three additional sparse discoveries relative to learned while losing 20 hits overall. Its gain on ordinary Infil drift did not survive the distribution shift. Treat this as a specialized recall tradeoff. Statistical ranking remains the efficiency reference.
