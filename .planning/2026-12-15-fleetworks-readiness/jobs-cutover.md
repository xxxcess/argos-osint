# Jobs cutover and restart observations

## Jobs store at `d060553bcc6ebd1044003c0cc98a969b3b76b01c`

On Linux x86_64, the locked Jobs crate passed 36 tests. The fresh database,
legacy migration, wrong-owner requests, generation transitions and rollback
fixtures exercised the SQLite service. Two stale handles could no longer read
a scoped log page, append, purge or prune after rollback. The active handle
could read both prior and new events. A complete deployed scheduler and telemetry
cutover still needs testing.

Run `cargo test --locked -p fleetworks-jobs -- --nocapture` on this revision.

```text
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.18s
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=183926
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=560823
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=25346
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=20422
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=22740
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.74s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Paired development measurements

The runner from `124a446643827af25ab97f616846deb1557bfe5a` added timing
output to an isolated copy of Nightly `0dab13d1c287e17603458f71511b24ad9533bbaf`.
It measured the direct SQLite path with eight workers, 200 jobs, one warmup
and five timed repetitions per side. Each cell shows baseline → candidate
median of per-run p95 in microseconds. All runs reconciled after restart.
The shared virtual machine and overlay storage do not establish a controlled
hardware or deployed scheduler baseline.

| Concurrent work | Dispatch | Queue wait | Receipt SHA-256 |
| --- | ---: | ---: | --- |
| Rust builds and recovery | 21169 → 40131 | 613642 → 994935 | `0ad23fc031bf925b2ef24d3d7c2f2e7c70681fa62d30a4484af746144f17c48f` |
| Desktop tests | 38482 → 40921 | 923257 → 831784 | `ac8ed1909a66dd07541325d953f3a126c3f7393cf30f5717690be17a66d0e5e0` |
| Studio restart test active | 20316 → 19867 | 647772 → 658128 | `2377715333e66b003eec38dfe82333a55a0cf9f128501a92f70a08dc3e1eed45` |
| No concurrent local builds or tests | 11030 → 10340 | 457579 → 436512 | `bc652311be0b2145b85866923e54d2f14edf519ccf862890ae5d222588673f3f` |

## Brief publication at `38deb4b6debb3e1c2f59b2a5ccb05b697ed8dcd5`

Six embedded integration tests passed, including rejection of both late
success and late failure after cancellation or expiry. Run with
`ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1 cargo test --locked -p argos-osint-core --no-default-features --features embedded --test storage_brief_publish`.
The separate opt-in process-loss test adds `-- --ignored --exact brief_domain_process_loss --nocapture`.

```text
running 1 test
test brief_domain_process_loss has been running for over 60 seconds
JOB-3 brief boundary=pending trials=25 max_reopen_ms=4483 limit_ms=240000
JOB-3 brief boundary=published trials=25 max_reopen_ms=2815 limit_ms=240000
test brief_domain_process_loss ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out; finished in 671.02s
```

The SQLite and embedded tests cover separate stores and revisions. Combined recovery across all production boundaries is outstanding.

## CSV write failure at `a733bc395b2238a7b5aef6444853813031554d32`

The embedded storage suite passed 36 tests with two opt-in comparisons excluded.
On Linux, the child process lowered its own file-size ceiling after committing
128 rows. The kernel refused the next RocksDB write-ahead log append with
`EFBIG`. A new connection saw the same committed byte offset, exactly the
128 expected stage IDs, and no visible partial dataset. Retrying all 256 rows
produced the clean import digest. This exercises per-file capacity. A volume
exhaustion test with `ENOSPC` remains outstanding.

Run `cargo test --locked -p argos-osint-core --no-default-features --features embedded --lib storage::analysis:: -- --test-threads=2` on this revision.
