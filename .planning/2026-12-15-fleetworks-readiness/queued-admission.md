# Queued admission benchmark

Linux x86_64 development measurement of `727565c1bf15049e5819adc2e9f3a68cf399c294` for JOB-4. This run satisfies the two timing limits and the restart reconciliation requirement for this revision. The [earlier assessment](integrated-evidence-replay.md) remains tied to its original revision.

Median dispatch p95 37,200 → 34,790 µs (-6.5%). Queue wait 9,323,185 → 7,508,381 µs (-19.5%). Each restart reconciled 200 terminal jobs over nine pages.

Fresh dispatch submissions now create the queued state and its initial event directly within the existing transaction. This removes the second job update and the second write to the same event key. The dispatch regression checks the event identity, duplicate admission, outbox delivery, worker claim and ordinary running jobs.

Median time to admit 200 jobs changed from 9.492 s to 7.684 s. Median drain time changed from 5.679 s to 5.037 s. These numbers include host variability and compare the entire candidate against Nightly.

The [paired sample receipt](queued-admission-samples.json) records an instrumented source replay of Nightly `1ad266162ed77597ac8ef3e1fa0a1ba170afb47c` and the candidate. Only the [benchmark fixture](../../crates/argos-osint-core/tests/storage_jobs_scheduler_bench.rs) was copied into Nightly. Both builds used the same locked Embedded profile and identical fixture bytes. The test drove production admission, queue delivery and execution leases with synthetic job completion. It measures the current Embedded scheduler. It does not establish a SQLite cutover, remote throughput or installed performance.

Follow [the scheduler procedure](jobs-cutover.md#embedded-surrealdb-scheduler-benchmark) with the two pinned revisions above. Build both with `cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-osint-core --no-default-features --features embedded --test storage_jobs_scheduler_bench --no-run`. Run the two test binaries in alternating order on the same Linux host with four CPU equivalents after other local workloads finish. Exclude the first pair. Each measured run uses eight workers. Take the 190th ordered value of 200 per metric, then the median across five runs. The limit is 110% of the baseline median on each metric.

| Pair | Build | Dispatch p95 (µs) | Queue wait p95 (µs) | Reopened jobs |
| --- | --- | ---: | ---: | ---: |
| Warmup | baseline | 42,036 | 11,478,102 | 200 |
| Warmup | candidate | 30,884 | 8,044,382 | 200 |
| 1 | baseline | 31,670 | 8,203,324 | 200 |
| 1 | candidate | 30,656 | 6,871,554 | 200 |
| 2 | baseline | 31,813 | 9,323,185 | 200 |
| 2 | candidate | 36,486 | 8,195,973 | 200 |
| 3 | baseline | 37,200 | 10,389,251 | 200 |
| 3 | candidate | 34,790 | 7,508,381 | 200 |
| 4 | baseline | 39,174 | 8,863,979 | 200 |
| 4 | candidate | 35,250 | 9,118,779 | 200 |
| 5 | baseline | 45,098 | 9,459,947 | 200 |
| 5 | candidate | 30,359 | 7,486,043 | 200 |
