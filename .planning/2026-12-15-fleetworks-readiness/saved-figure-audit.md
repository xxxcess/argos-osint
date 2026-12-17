# Saved figures and evidence retrieval

Linux x86_64 development checks on `05048439b15c1e7160e4a1f8d16d917dfedb91d6`. The integrated score remains pinned to `727565c` until the full assessment runs on a common revision.

## Source opens (EVD-4)

All 100 authorized references resolved after restarting the Embedded companion. Each lookup returned the expected row ID and all field values. A different owner was denied one sampled reference from each dataset. The nearest-rank p95 was **58.726 ms**, down 24.0% from **77.245 ms** on Nightly `1ad266162ed77597ac8ef3e1fa0a1ba170afb47c`. This meets the 110% limit on the registered IPC path. It excludes UI rendering.

The [raw samples and executable digests](source-open-results.json) cover one 100-open run per revision on the same host, alternating the two 48,000-row files. Follow the [benchmark procedure](../../docs/wiki/code/dataset-analysis.md#saved-evidence-open-benchmark). Use the same benchmark module and declaration on both revisions. Build each companion and test executable with separate Cargo targets or invalidate changed packages when switching checkouts. A preliminary run reused cached dependencies and was excluded. The reported baseline rebuilt the Jobs, contracts, core, search index, API and host packages from the pinned source. Both runs used the build profile recorded in the JSON.

## Independent figure checks (EVD-2)

The [audit](../../services/api-host/tests/fixtures/dataset-studio/evidence_audit.rs) recomputed selected findings from three source files. Delivery comparisons, churn coverage and leakage, and supplier pair scores passed. The negative controls rejected a wrong denominator and a confirmed match with conflicting tax IDs. The audit uses exact counts, a 0.000500001 table tolerance and a 1e-9 chart tolerance. Run the Embedded dataset_studio test `dataset_studio_csv_products_survive_restart` with locked dependencies and the profile above.

The three-source regression alone does not close the 30-brief requirement. Run the [mixed brief audit](../../services/api-host/tests/fixtures/dataset-studio/mixed_briefs.rs) against the exact candidate with no companion override.

```sh
unset FLEETWORKS_PARITY_COMPANION_PATH FLEETWORKS_PARITY_REQUIRE_COMPANION
ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1 \
  python3 -B scripts/agent_cargo.py test --locked -p argos-api-host \
  --no-default-features --features embedded --test dataset_studio -- \
  mixed_briefs::audit_thirty_mixed_saved_briefs --exact --ignored --nocapture
```

The audit publishes ten distinct inputs per lens for Change investigation, Entity link review and Model readiness. It requires 30 distinct run IDs and revisions, checkpoints the companion, then opens every saved result through Latest. It checks unchanged publications and recomputes the expected charts and graphs from the CSVs. An unexpected or missing figure fails the audit. Counts and denominators must match exactly. Absolute tolerances are 0.000500001 for rounded table numbers and 0.000000001 for chart numbers. Retain the revision, binary digests, test result and figure count with the evidence. These generated cases provide development coverage only.

## Integration replay on 23f3945

On Linux x86_64, the registered Embedded companion at `23f39456b69ed8603478c484b7f3f2fa40b5efdc` reopened all 100 references after one restart. Nearest-rank p95 was 80.260425 ms, 3.9% above the stored Nightly baseline of 77.245369 ms and within the 110% limit. The baseline was reused on the same development host. The source fixture hash and build profile match the earlier measurement. See the `integration` entry in [the raw samples](source-open-results.json) for individual timings and binary hashes. No rendered UI timing or other revision is covered.
