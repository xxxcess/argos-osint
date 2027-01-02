# Selective adaptive review

This is a second, separate comparison from the sequential pilot. It uses the
repository's adaptive panels, with a four-unit work budget per panel. It
runs offline and cannot publish findings or affect device monitoring.

## Protocol

- Refit the current adaptive scorer and the graph allocator using the same five
  seeds and calibration selection as [review.py](review.py). Keep the two model
  choices fixed while training the router.
- For each training panel with at least two checks, replay the incumbent and the
  guarded graph allocator. Compute the difference in verified hits less 0.06 per
  work unit and 0.12 per unsuccessful check. Fit a ridge regression with a 0.1
  diagonal penalty to predict this difference from the check count, total cost,
  top-two rank gap, positive score fraction, availability of support, relationship
  and temporal flags, missingness and coverage. These are training-set estimates
  and may be optimistic. No calibration, holdout or frozen table is used as a
  router training case.
- At inference, the selective arm calls the graph and GRU allocator only on
  panels with a choice and predicted utility gain above 0.01. Otherwise the
  lightweight incumbent ranks checks directly. The bypass creates no graph
  features or recurrent state. Both paths apply the existing stopping test
  to all remaining affordable checks, preserving the observable support veto.
  The model receives an outcome only after committing the corresponding check.
- Compare four arms on identical panels. The incumbent, full learned policy with
  its original learned stop, and graph policy with the incumbent stopping rule
  must reproduce the original batched hit and work totals. For each selective
  panel, verify its complete action order against the chosen reference arm.
  A deferred panel with no graph calls counts as inactive.
- F1 pools verified hits, probes and available useful checks across panels.
  Exact session accuracy credits a panel only when all useful checks and no
  other checks were selected. An empty panel with no work counts as exact.
  These are review-proxy metrics. They do not measure incident detection or
  externally assessed insight quality. The eight Studio snapshots are previously
  exposed regression cases. The output retains their source and credit metadata.
- Timings rotate policy order per panel after 64 calibration warm-ups. Each
  single-thread CPU sample includes the scorer, routing and selection loop
  and simulated feedback. Input generation, real tool execution, training and
  result aggregation are excluded. Compare these panel timings within this study.

## Reproduction

Use the same Python environment as the [main experiment](README.md) and run
the following from the repository root.

```sh
set -eu
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1
python3 tools/layered/review_tests.py -v
for domain in vigil workstation; do
  python3 tools/layered/review_select.py "$domain" --output ".agent-scratch/select/review/$domain.json"
done
```
