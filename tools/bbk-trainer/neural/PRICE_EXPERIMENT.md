# Learned stopping and resource pricing

Offline extension to RESOURCE_EXPERIMENT.md on experiment/shared-resource-policy-1226. No deployment, CI workflow or checkpoint changes.

## Decision

After each of 1, 5, 10, 25, 50 and 75 percent of work, predict the additional yield and CPU time, decoded input bytes and retained evidence required to reach each later checkpoint. Continue one stage if any predicted gain per weighted marginal cost exceeds the configured price. Reconsider at the next checkpoint. The final stage always stops. An early stop ends this investigation. A separate safety decision would be needed before ending live monitoring.

Each model has 21 multi-output ridge regressions. Inputs are a constant, cumulative and recent public signal density, and bounded signal count. Only alarms, including incorrect ones, are visible on historical streams. Ground truth enters supervised training and scoring only. The CPU forecast adapts to measured recent CPU per observation with a bounded multiplier. Other resource rates come from training. Costs already spent are sunk for stopping but counted in reported utility. A lower price favors additional evidence. The premiums 0.35, 0.8 and 1.25 and the 40% CPU, 45% input and 15% storage weights are experimental choices, not estimated cloud prices or learned user preferences.

Value is verified hits divided by total reachable targets, with a debit of 0.25 hits per false alarm. For streams, unobserved later events still count in the denominator. Quality is separate from the objective. It reports recall for BBK, absolute mean error in population standard deviations for tables and signed-alert F1 for streams. Utility is value minus the price times weighted cost. Compare methods in the same utility column. The cost denominator for CPU is training median full-run CPU per capacity unit times the case capacity. Retention uses median training terminal bytes. BBK input uses training median bytes per capacity unit, tables use 8 bytes per target and streams use 2 bytes per monitoring timestamp for quarter-rate sampling. Units are dimensionless after scaling. Cost can exceed one. Evidence, balanced and frugal are sensitivity settings. No source-specific threshold was optimized on evaluation returns.

Fixed arms truncate at each checkpoint. Plateau continues to 25% and then stops when recent signal density falls to half the cumulative average or lower. The policy sees only the measured prefix, but all comparisons are offline prefix replays, not independent live runs. The final selected result is actually written, flushed, fsynced, closed, measured and read back three times per distinct prefix. The median CPU trial and its paired wall time are charged to each method selecting that prefix. This removes unequal I/O charges for identical answers. The initial independent single-write pass is provided as a sensitivity check. Application CPU and wall time include this write and policy evaluation. Read-back verification is outside timing. OS allocation is st_blocks times 512 on the scratch filesystem. Logical bytes enter the policy, since filesystem allocation depends on host and block size. Payloads are answers, not complete resumable process images. No charges are inferred for unobserved network or billing behavior.

## Measurement boundaries

- Single-thread CPU evaluation on preloaded sources. CPU is process time, wall is monotonic elapsed. Prefix CPU includes actual screening, local environment steps, observation decoding or encoding, neural forward passes, state and checkpoint serialization. Measurements include instrumentation and may vary with host load. Prefixes share work. Engine setup, constructing fixtures, importing CSVs, ranker and allocator training, loading weights, scoring labels, audit files and process memory are excluded from decision costs. Stop-model fitting time and serialized model footprint are separate in fits.csv. Policy bytes are amortizable across investigations. Repeated decisions do not each require a model copy.
- BBK counts a 66-byte serialized record per visible candidate including WAIT and STOP when present. The implementation reuses the current shortlist. Each verified probe adds one result byte. Simulator legality checks are timed, not charged again as new observations. One rank call per action. Payloads are 60 fixed 184-byte summaries and a four-byte record per action, including waits. Initial shortlists and fixed summaries are substantial overhead. The public cue and record sizes are explicit benchmark encodings, not production IPC measurements.
- A single pooled BBK model trains on 16 training paths, separate from the eight fresh and eight shifted pools for each destination. It uses the existing frozen rankers and shared allocator. Each real-source family uses leave-one-source-out training. Both Seattle variants are held out together. Twelve sampling orders per source reuse the same source values. Only three distinct table sources and four distinct histories are available. Scores are exploratory.
- The real-source experiments retain the prior protected table sampler and bounded drift detector. The experimental BBK allocator is not applied to the real tables. Seattle proxy ranking charges three side columns per row before any stopping decision. The blind variant uses no proxy reads. Stream prefixes include a fully read reference and one monitoring reading per four timestamps. A 100% horizon is not a census of all readings. Observations use packed float64 cells. For exact task definitions see price_real.py. No independent incident labels were supplied.

## Reproduction

Use the versions and trusted checkpoint from RESOURCE_EXPERIMENT.md. From tools/bbk-trainer/neural run the following.

```bash
export OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1
python -m unittest -v test_price_policy test_resource_policy
python price_bbk.py --base "$CHECKPOINT" --model results/allocator0.json --out priced
python price_run.py priced --collect-real
python price_run.py priced
python price_audit.py priced --previous results
```

The measured run reused the 16 trusted ranker files from the earlier transfer experiment via --cache. Without the cache, the same data and seeds regenerate the fits. The model SHA-256 for allocator0.json is ee835b7a026595a52d9d6840894fe613bbd26e2af99455c6b1651a18739bdbab. To replay from supplied JSON traces only, run the last two commands omitting --previous if earlier results are unavailable. Replays reuse recorded acquisition costs and remeasure stopping and I/O. Input paths use separate fit, fresh and shift partitions. Real records aggregate across sampling orders only after each decision. The script writes fresh output to its selected directory.
