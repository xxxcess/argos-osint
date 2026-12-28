# Pricing evidence before collection and selecting a ranker

## Scope and verification plan

The experimental branch experiment/shared-resource-policy-1226 starts this round at 40832e3ad78c8656f4725339b932d551cf0abd1f. Add an opt-in offline selector and real-source preflight. Verify public inputs, fixed control identity, acquired bytes, retained answers, inference counts, discovery recall and paired timing locally on CPU. Native review, packaging, integration and deployment are outside this experiment. The earlier stopping model remains available separately. This comparison isolates the new decisions under a fixed action ceiling.

## Four BBK arms

Each arm begins with all 60 public shortlists and the same learned logistic allocator with interaction features. It has a shared cap of 75% of available actions, rounded per pool. The common WAIT gate remains in force. On an episode with skipped inference, invalidate recurrent state and pass the public history on the next neural call. No held-out truth, family labels or episode identities enter the quotes.

- **fixed75** invokes the frozen neural ranker every turn, including waits, following the earlier fixed control.
- **stat** ranks probes by their already computed logistic scores. It never runs the neural ranker.
- **hybrid** estimates ambiguity from the best two scores. The second score and 0.25 minus the top-two gap must both exceed 0.10 at a nominal 7 ms neural quote. Otherwise use the statistical ranker. A forced wait skips inference. This is a heuristic applied to learned scores. The score gap does not measure causal benefit.
- **priced** uses hybrid ranking and decides whether to reopen each case before the next shortlist is read. Pending arrivals preserve eligibility. Otherwise compare the highest remaining public score with 0.12 times the weighted quote. Forecast a 0.3 ms screen, 66 bytes per remaining candidate plus STOP and a one-byte probe, and a four-byte receipt. Normalize by 7 ms, 600 bytes and four bytes with 40%, 45% and 15% weights. Skip final refresh at the cap. A declined refresh closes the case for this investigation. These are nominal preferences. The earlier fit traces had median total step cost around 7.93 ms and 605 input bytes. Timing fluctuations do not change the selected methods.

## Measurement

Eight paired repetitions each contain fresh and shifted pools for both destinations. Reuse the existing split, trusted backbone, fitted domain rankers and shared allocator. These panels were used in earlier experiments. They are held out from fitting but are not a new independent qualification set. Randomize arm and panel order within each repetition and destination. Each run executes independently. Label access follows finalization. SHA-256 covers the complete answer of 60 summaries and all ordered receipts. Compare against the old shared arm at 75%.

Process CPU and elapsed time cover the policy loop, public shortlist encoding and probes, simulation steps, neural calls, bounded summaries and serialization. Include one synced checkpoint write selected by median CPU of three trials and its paired wall time. Exclude imports, fixture construction, model fitting/loading, evaluator labels and audit files. Byte counts are explicit benchmark encodings, including WAIT and STOP candidates. Storage measures serialized answers and allocated disk blocks. Neither includes resident weights, transient RAM or raw source archives. The 16 retained positive IDs per summary are separate from discovery counts. There are no measured dollar, energy or network charges.

Recall pools verified hits over feasible targets. The comparison file includes percentile intervals for paired changes from 10,000 resamples of the eight seed pairs within each panel. They are descriptive and unadjusted for multiple comparisons. The sparse family has one or two targets. Delayed Infil is a timing stress test. Seattle heavy rain is the real rare-event test. See REAL_ACQ.md for the separate real panels, which have no validated neural ranker.

## Replay

Use RESOURCE_EXPERIMENT.md and PRICE_EXPERIMENT.md for the environment, checkpoint and prior traces. From tools/bbk-trainer/neural run the following. An optional --cache directory can supply trusted tmp{rep}-{domain}.pt ranker fits. Without it the script fits the same architecture from training cases.

```bash
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
python -m unittest -v test_acq test_price_policy test_resource_policy
for rep in 0 1 2 3 4 5 6 7; do
  python acq_bbk.py --rep "$rep" --base "$CHECKPOINT" --model results/allocator0.json --out acquisition
done
python acq_audit.py acquisition --prior priced
python acq_real.py --cache priced --out acquisition
```

The evidence bundle also supplies allocator.json as a copy of results/allocator0.json. Omit --prior for standalone BBK checks without the historical fixed-control comparison.

## Measured BBK results

All 32 fixed-control hashes matched the prior 75% traces. Across 128 runs, all non-timing fields matched an independent concurrent execution of the same experiment. These totals use the sequential execution. Each arm spent 7,188 actions across the same 32 pools.

| Method | Hits / 4,449 | Recall | Rank calls | CPU seconds | Observations | Input bytes | Stored bytes |
|---|---:|---:|---:|---:|---:|---:|---:|
| fixed75 | 3,673 | 82.56% | 7,188 | 61.27 | 70,178 | 4,177,853 | 382,032 |
| stat | 3,712 | 83.43% | 0 | 2.07 | 71,076 | 4,236,991 | 382,032 |
| hybrid | 3,720 | 83.61% | 2,682 | 25.44 | 70,884 | 4,225,034 | 382,032 |
| priced | 3,720 | 83.61% | 2,682 | 26.14 | 69,351 | 4,123,856 | 382,032 |

| Panel | Fixed recall | Priced recall | CPU saved | Input change |
|---|---:|---:|---:|---:|
| kingdoms fresh | 85.86% | 85.77% | 47.6% | -2.00% |
| kingdoms shift | 79.91% | 81.28% | 45.8% | -3.16% |
| infil fresh | 84.37% | 87.07% | 63.7% | +0.03% |
| infil shift | 80.09% | 80.27% | 70.5% | +0.30% |

Sparse Kingdoms improved from 219/252 to 228/252. Statistical ranking alone also found 228. Delayed Infil improved from 370/448 to 386/448. Shifted drift and shifted missingness remained at 177/225 and 183/251. The small overall gain on shifted Infil includes zero in its paired resampling interval.

The hybrid and priced runs produced identical receipts in every pool. Method selection accounts for the discovery change. Pricing avoided 237 refreshes, including final frames, saving 101,178 input bytes relative to hybrid alone. All arms allocated 12,288 bytes per answer. Total input slightly increased for Infil compared with fixed75. The statistical arm used much less CPU for only eight fewer discoveries across all panels. Keep it as the efficiency reference.

The independent concurrent pass used eight workers and measured 116.20 CPU seconds for fixed75 and 46.65 for priced. Use CPU as a host-specific observation. Scheduling, warm-up and filesystem latency can vary substantially between passes.

