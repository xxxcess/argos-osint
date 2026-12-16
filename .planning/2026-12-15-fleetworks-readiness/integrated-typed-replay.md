# Integrated development replay with typed Studio decoding

Source `b055be73bfe1be42446a1a87a3cb94b7840a4193` was assessed in the Linux x86_64 development environment with Rust 1.95, locked dependencies and Embedded storage. The assessment covers the recorded fixtures and source revision. Platform installation and release qualification are separate checks.

## Reproduction

Use the listed source revision. The Embedded test profile used zero optimization for `argos-osint-core`, with debug information and incremental compilation disabled. The runner commands for the integrated Embedded suites are identified by the digest of `typed-tests.sh` below.

```sh
python3 scripts/agent_cargo.py test --locked -p fleetworks-jobs -- --nocapture
python3 scripts/agent_cargo.py test --locked -p fleetworks-desktop --lib -- --test-threads=2
python3 scripts/agent_cargo.py test --locked -p bbk-trainer
python3 scripts/agent_cargo.py test --locked -p argos-osint-api -p argos-osint-core --features embedded --lib decoding
python3 scripts/agent_cargo.py test --config 'profile.test.package.argos-osint-core.opt-level=0' --locked -p argos-api-host --no-default-features --features embedded --bin argos-api-host --test dataset_studio -- studio_ --test-threads=1 --nocapture
python3 scripts/agent_cargo.py test --config 'profile.test.package.argos-osint-core.opt-level=0' --locked -p argos-osint-core --no-default-features --features embedded --lib storage::analysis:: -- --test-threads=2
python3 scripts/agent_cargo.py test --config 'profile.test.package.argos-osint-core.opt-level=0' --locked -p argos-osint-core --no-default-features --features embedded --lib csv_independent_parser_comparison -- --ignored --nocapture
ARGOS_SURREAL_MODE=embedded ARGOS_SURREAL_REQUIRED=1 python3 scripts/agent_cargo.py test --config 'profile.test.package.argos-osint-core.opt-level=0' --locked -p argos-osint-core --no-default-features --features embedded --test storage_brief_publish -- --include-ignored --test-threads=2 --nocapture
```

Run the registered proposal-switch fixture with `RUST_LOG=warn,fleetworks::studio=debug` in the companion environment and capture the companion stderr as well as the test result. An initial trace attempt hit the fixture's request timeout. A separate trace run completed and recorded both proposal bounds.

## Observations

### Dataset Studio

The registered IPC fixture profiled the same two-row CSV revision before and after switching from `baseline` to `calendar-numeric`. Numeric and temporal counts each moved from one to two. Ambiguous slash dates stayed unclassified. The new profile and run had new identities, while replaying the original request returned the original run and its saved decode mode. The startup test covers `baseline`, `calendar`, `numeric` and `calendar-numeric`, each with one or three proposals. The decoder unit test exercises independent numeric and calendar options and restoration of task-local scope. The run-reuse test requires the same decoding mode for stage reuse.

A separate registered IPC fixture restarted from one proposal to three on the same source revision. It kept the committed exploration, generated a new profile, and rejected the old build configuration. The trainer fixture compares candidate IDs, rejection stages, and winner selection across training records, diagnostic comparison, and the shared runtime ranker. Runtime and training consume the shared bounded enumerator in `crates/argos-osint-core/src/storage/analysis/profile/recommendation.rs`. The companion logs each candidate ID and its rejection stage from the same diagnostics. Every candidate in the captured companion trace had `rejection_stage=None`. The shared evaluator tests exercise nonempty rejection stages and compare stage records across the trainer and diagnostic paths.

This covers STU-1 development behavior. Sealed admission, selection and publication denominators, comparative resource budgets, and physical installations remain separate gates.

### Recovery and navigation

Ten workers submitted 3,000 requests for 1,000 logical jobs. The SQLite and Embedded brief recovery trials covered separate stores. A complete production claim, domain commit and acknowledgement sequence spanning both stores remains open.

The CSV checks cover owner, revision, digest and committed byte offset. Independent parser comparisons read persisted rows at 100 MiB and 1 GiB. Rejected files left no published data. Cancellation and process-local filesystem limits exercised rollback and recovery. The Embedded disk-full fixture injects `ENOSPC` on the isolated RocksDB WAL and verifies the committed staging keys and retried digest.

The Studio replay fixture restarted the companion and replayed committed exploration, delivery and supplier submissions. Evidence identities and the run inventory matched. The removed supplier source returned an explicit unavailable reason for the original citation. The separate paging regression found an older authorized citation and denied access after ownership was no longer unique.

The desktop suite exercises shared bounded chapter navigation, the retained Today destination, compact Inbox focus and loaded-page Jobs filtering. Its Linux fixture results cover application behavior at the measured revision.

## Captured trace binary digests

- `argos-api-host` `6260af6a8629cd9b99a6c5ae88fbdd5d6fa2961879cf7550e57470e34dddd37f`
- `dataset_studio-38cbdc0a71d7aad3` `b3b07f3b052d55134101e5add28aca1f5388b52e0bcdc21b28621a928bd381ba`

## Selected test output

### Jobs

```text
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.67s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=40746
JOB-4 concurrency=8 samples=200 dispatch_p95_us=37732 queue_wait_p95_us=969540
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=543273
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=6654
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=9623
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=39855
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.53s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Embedded storage

```text
test storage::analysis::tests::csv_resumable_checkpoints_recover_from_faults_and_reject_changed_inputs ... ok
test storage::analysis::tests::csv_resumes_after_embedded_disk_full ... ok
test storage::analysis::tests::csv_resumes_after_embedded_file_limit ... ok
test storage::analysis::runs::tests::published_evidence_finds_older_private_citation_after_a_full_page ... ok
test storage::analysis::profile::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test result: ok. 39 passed; 0 failed; 2 ignored; 0 measured; 1099 filtered out; finished in 70.81s
```

### CSV comparison

```text
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1139 filtered out; finished in 344.34s
```

### Brief process loss

```text
JOB-3 brief boundary=pending trials=25 max_reopen_ms=1992 limit_ms=240000
JOB-3 brief boundary=published trials=25 max_reopen_ms=2386 limit_ms=240000
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 608.89s
```

### Studio restart, decoding, and proposal bounds

```text
Dataset Studio regression passed: suppliers · 8 stored rows
Dataset Studio regression passed: churn · 1200 stored rows
Dataset Studio opaque link review passed with 384 rows
EVD-3 published_before=5 published_after=5 new_publications=0
test registered_studio_decoding_switch_reprofiles_the_same_source_revision ... ok
test registered_studio_proposal_mode_switch_uses_a_fresh_profile ... ok
test tests::studio_decoding_startup_is_independent_of_proposal_limit ... ok
test tests::studio_proposal_limit_accepts_only_embedded_one_or_three ... ok
test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 141.51s
```

### Decoder scope and reuse

```text
test local_dispatch::analysis_dispatch::tests::analysis_stages_require_the_same_decoding_mode_for_reuse ... ok
test analysis_decoding::tests::nested_and_concurrent_decoders_restore_their_original_scope ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 182 filtered out; finished in 0.01s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1139 filtered out; finished in 0.00s
```

### Shared trainer and diagnostic enumerator

```text
test sampled::stream::tests::k1_flag_matches_baseline_and_k3_shares_enumerator_candidate_ids ... ok
test sampled::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test sampled::stream::tests::a_logit_equal_to_the_cutoff_does_not_execute_verification ... ok
test result: ok. 141 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.90s
```

### Registered companion trace

```text
test registered_studio_proposal_mode_switch_uses_a_fresh_profile ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 40.81s
profile_job_id=profile-873b1cd038d95914c07b34c6a3051660ac2160cf89dec55430781dea557bea92 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-873b1cd038d95914c07b34c6a3051660ac2160cf89dec55430781dea557bea92 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-51b9f62ddaf45631ff9b17d1ced7d152caf744732612a22c7b935f2f7ec16568 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-51b9f62ddaf45631ff9b17d1ced7d152caf744732612a22c7b935f2f7ec16568 candidate_id=change:o0:g1:t3 lens=change_investigation rejection_stage=None selected=false
profile_job_id=profile-51b9f62ddaf45631ff9b17d1ced7d152caf744732612a22c7b935f2f7ec16568 candidate_id=change:o0:g1:t4 lens=change_investigation rejection_stage=None selected=false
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
test result: ok. 631 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 323.58s
```

## Input digests

- `typed-jobs.log` `2b21004653e6e7960a359e9633a9e497eb410aab2341a84723577051a9cea709`
- `typed-analysis.log` `d2811cea615037bcf8257a72e51f1497dbfe73df40357199e977c8a608aae643`
- `typed-csv.log` `27c7d5e64311d783dd8154df2e70b5c7cbb9ac337019888ea2a89a0d305c147f`
- `typed-brief.log` `815dab1004e0b2fb3f2184e50384eb44b0790730a495752d7f590590671aa4bc`
- `typed-restart.log` `3347e458c94fa05ec81598dfbf9f2de9c8492e6f971bbc06aac8ee5472f136b3`
- `decode-units.log` `73c952d96c9253b2e93de3a819ad43eceada1be70fea74c651df226710d7ff3e`
- `typed-trainer.log` `fef991ad625538be7804cdc7d53c4e63fdf63c5e9c11c35dd76ad800edadd850`
- `typed-offline.log` `5bb728dd215bea882b2680d687d915724d1d983aa0c7aea81810ce1644f081ea`
- `typed-observed.log` `e6e40023f68f4edf8494a41f3fba74b4d88fe7537dd622a10e2b3021481f3089`
- `typed-events.log` `3ebb053385c566bb6a63880cf3040c4c7d6002691ee33bb59bfa6511e5c540ac`
- `typed-trace.log` `836255f0ad0583cc94a35e4554dccd62dcde4d9761792e3634a300716dab2fb7`
- `typed-desktop.log` `b14ac2e65cd0da30c53cafbf785093cfe8b80bfa36f87436dc126e64d02c8715`
- `typed-binaries` `baff64a1deb3914f4e3c323d62bbcea239664b73da7a4eff9fa8efbfd3d005c3`
- `typed-sha` `4874cc5a07d6d350d53ad0552ee83479c6fd6dc2d7cbe12abadcfe986d228452`
- `typed-tests.sh` `08ee09a4f20eeb58d6ae8895b0fdc81fb2c756fd9e05343153c81cd5c2652f55`
