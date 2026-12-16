# Integrated development replay

Source `6f2fbb6b26afeefb2411af9d819701de7a11e267` combines the readiness branches on Linux x86_64. The checks used Rust 1.95, locked dependencies and Embedded storage. They do not establish release qualification on the other platforms. The ledger applies only to this source revision. Later test harness additions require a new assessment.

## Reproduction

Run these commands at the source revision. The core test profile used zero optimization for the core crate, with debug information and incremental compilation disabled.

```sh
cargo test --locked -p fleetworks-desktop --lib -- --test-threads=2
cargo test --locked -p fleetworks-jobs -- --nocapture
cargo test --locked -p argos-osint-core --no-default-features --features embedded --lib storage::analysis:: -- --test-threads=2
cargo test --locked -p argos-osint-core --no-default-features --features embedded --lib csv_independent_parser_comparison -- --ignored --nocapture
ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1 cargo test --locked -p argos-osint-core --no-default-features --features embedded --test storage_brief_publish -- --include-ignored --nocapture --test-threads=2
cargo test --locked -p argos-api-host --no-default-features --features embedded --test dataset_studio dataset_studio_csv_products_survive_restart -- --nocapture
```

## Observations

The Jobs replay used ten workers and three submissions for each of 1,000 logical jobs. The SQLite and brief publication fault tests still use separate stores. A complete claim, domain commit and acknowledgement sequence spanning both stores remains open.

The CSV checkpoint checks cover owner, revision, digest and byte offset. The persisted content was compared with Python's independent parser at both file sizes. Malformed inputs left no published data. A kernel file limit exercised a failed write-ahead log append. A second isolated child redirected the disposable RocksDB write-ahead log to /dev/full after 128 committed rows. The kernel returned ENOSPC. After restart the staged keys matched all 128 rows, and the retried 256-row digest matched a clean import. This injects a disk-full error without filling a shared volume.

The Studio fixture shut down its first companion, removed a previously readable supplier source and started a different companion against the same database. It replayed the original exploration, delivery and supplier submissions. Job identities, findings and evidence IDs matched. An offline inventory before and after replay compared every run ID, save timestamp and publication flag, including unpublished work. The removed citation returned the original row ID and revision with an explicit unavailable reason. Uncited rows, another owner and a neighboring scope returned 404. A separate test found an older citation past eight false positives and denied it after a second owner associated with the job. This assessment covers the replayed submissions in the fixture.

### Navigation review

In the desktop app, `presentation.rs` implements the bounded `Chapter` cursor shared by Studio (`analysis_views/guide.rs` and `analysis_views/brief.rs`), Vigil (`watch/replay.rs`), Assistant (`inbox_qa/guide.rs`) and BBK (`bbk.rs` and `bbk_timeline.rs`). Each view limits navigation to available records. Studio and Vigil share the inspector. Assistant and BBK retain their own source and replay views. UI-1 assesses shared navigation. It does not require identical inspectors.

The dashboard retains Today and the compact Inbox restores focus on resize. The Jobs filter in `backend_views.rs` labels its loaded-page scope, suppresses automatic paging while filtering and keeps explicit Load more available. The results below cover the navigation, retention and filtering behaviors on Linux. They do not establish installed journeys or accessibility at enlarged text sizes.

## Selected test output

### Jobs

```text
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.17s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=13350
JOB-4 concurrency=8 samples=200 dispatch_p95_us=18751 queue_wait_p95_us=802633
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=531577
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=4379
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=2756
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=3644
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 15.51s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Storage

```text
test storage::analysis::runs::tests::published_evidence_finds_older_private_citation_after_a_full_page ... ok
test storage::analysis::tests::csv_resumable_checkpoints_recover_from_faults_and_reject_changed_inputs ... ok
test storage::analysis::tests::csv_resumes_after_embedded_disk_full ... ok
test storage::analysis::tests::csv_resumes_after_embedded_file_limit ... ok
test result: ok. 39 passed; 0 failed; 2 ignored; 0 measured; 1098 filtered out; finished in 91.07s
```

### Imports

```text
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1138 filtered out; finished in 356.71s
```

### Briefs

```text
JOB-3 brief boundary=pending trials=25 max_reopen_ms=2099 limit_ms=240000
JOB-3 brief boundary=published trials=25 max_reopen_ms=3011 limit_ms=240000
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 422.30s
```

### Replay

```text
Dataset Studio regression passed: delivery_events · 48000 stored rows
Dataset Studio regression passed: suppliers · 8 stored rows
Dataset Studio regression passed: churn · 1200 stored rows
Dataset Studio opaque link review passed with 384 rows
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.92s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.95s
EVD-3 published_before=5 published_after=5 new_publications=0
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 110.55s
```

### Desktop

```text
test tests::today_action_bands_stack_in_compact_and_activity_reveals_on_request ... ok
test tests::compact_logo_opens_areas_and_preserves_the_today_destination ... ok
test inbox::tests::resizing_the_inbox_preserves_state_and_releases_the_compact_focus_trap ... ok
test backend_views::workflow_tests::jobs_loaded_filter_matches_visible_fields_and_clears_with_activity ... ok
test presentation::tests::navigation_stops_at_bounds_and_rejects_missing_evidence ... ok
test analysis::tests::studio_dismissing_saved_evidence_returns_focus_to_its_opener ... ok
test watch::tests::keyboard_investigation_keeps_the_record_across_graph_and_replay ... ok
test inbox_qa::tests::guided_reply_uses_authorized_measurements_and_never_submits_a_question ... ok
test inbox_qa::tests::inbox_thread_reply_opens_its_citations_and_returns_to_the_same_reply ... ok
test bbk::tests::replay_perspective_restores_the_selected_recorded_turn_across_pages ... ok
test result: ok. 631 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 247.31s
```
