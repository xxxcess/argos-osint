# Jobs recovery development run

Revision `225196dd47c0cdf688072ae20111274e23346feb` on Linux x86_64 with the locked workspace, test profile, debug info off and incremental compilation off. Reproduce on this exact revision with `cargo test --locked -p fleetworks-jobs --test reliability -- --nocapture`.

JOB-2 checks three submissions per logical request, the accepted completions, the unique publish outbox entries and terminal records after reopening SQLite. The test rejects stale and repeated completions. This assessment applies to the Jobs store on this source revision only.

JOB-3 remains open for an independent domain commit. Each worker below exits without unwinding. Recovery starts when the parent observes exit. The measured limit is two 500 ms leases. JOB-4 remains open for a matched baseline and hardware controls. Concurrent compilation was active during this run.

## Test output

```text
Finished `test` profile [unoptimized] target(s) in 0.89s
     Running tests/reliability.rs (target/agents/debug/deps/reliability-2b026ba3d1658874)

running 6 tests
test job_5_fresh_init_upgrade_fencing_single_writer_rollback_and_owner_isolation ... ok
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=156421
JOB-4 concurrency=8 samples=200 dispatch_p95_us=104623 queue_wait_p95_us=2417813
test job_4_fixed_concurrency_dispatch_metrics_and_restart_pagination_reconciliation ... ok
test writer_epoch_and_last_attempt_survive_cutover_and_rollback ... ok
test job_3_crash_injection_boundaries_recover_within_two_lease_intervals ... ok
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
test job_2_thousand_job_ten_worker_duplicate_replay_and_stale_lease_fencing ... ok
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=585276
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=5072
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=31059
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=11165
test process_loss::abrupt_worker_loss ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 18.82s
```
