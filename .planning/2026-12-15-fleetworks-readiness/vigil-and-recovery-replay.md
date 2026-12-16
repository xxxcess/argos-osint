# Vigil, keyboard navigation and worker recovery

Source `85cfeb0c3feb1024dd8510aeaa67a8b29656987d` was assessed in the Linux x86_64 development environment with Rust 1.95, locked dependencies and Embedded storage. The assessment covers the recorded fixtures and source revision. Platform installation and release qualification are separate checks.

## Reproduction

Use the listed source revision. The Embedded test profile used zero optimization for `argos-osint-core`, with debug information and incremental compilation disabled. The runner commands for the integrated Embedded suites are identified by the digest of `next-core.sh` below.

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

Run the registered proposal-switch fixture with `RUST_LOG=warn,fleetworks::studio=debug` in the companion environment and capture the companion stderr as well as the test result. The observed companion emitted both proposal bounds.

## Observations

### Vigil and keyboard review

The pinned public chronology replay in Rust found 125 missed links in the original window and zero in the advisory summary, with zero false links in the 100 expired and 100 future examples. Separate tests cover same-host concurrent jobs, retry bursts, cold start, missing identity and sleep gaps. Required Embedded tests cover saved history, restart and expiration. This tests available links. The shipped policy was unchanged.

Run the export and native test in tools/watch-trainer/README.md and the storage_bootstrap watch_ tests with Embedded required. Run history_comparison.py --five-seeds for the development comparison. Across seeds 20261215 through 20261219, the current window omitted 125, 134, 124, 132 and 127 of 200 positives. The FIFO and summary each missed zero under the same 65,536-byte ceiling. Actual peak Python retained sizes were 13,065 bytes for the current window, 29,354 for the FIFO and 37,664 for the summary. The FIFO ties at a smaller footprint. These measurements do not establish matched native memory, model accuracy or release qualification.

Keyboard review at 640×480 and 1280×800 verifies interrupted Vigil investigations preserve unread state and restore the opener. A reviewed snapshot moves focus to the row. The Assistant retry regression exercises recovery and focus return. No installed usability study is claimed.

### Dataset Studio

The registered IPC fixture profiled the same two-row CSV revision before and after switching from `baseline` to `calendar-numeric`. Numeric and temporal counts each moved from one to two. Ambiguous slash dates stayed unclassified. The new profile and run had new identities, while replaying the original request returned the original run and its saved decode mode. The startup test covers `baseline`, `calendar`, `numeric` and `calendar-numeric`, each with one or three proposals. The decoder unit test exercises independent numeric and calendar options and restoration of task-local scope. The run-reuse test requires the same decoding mode for stage reuse.

A separate registered IPC fixture restarted from one proposal to three on the same source revision. It kept the committed exploration, generated a new profile, and rejected the old build configuration. The trainer fixture compares candidate IDs, rejection stages, and winner selection across training records, diagnostic comparison, and the shared runtime ranker. Runtime and training consume the shared bounded enumerator in `crates/argos-osint-core/src/storage/analysis/profile/recommendation.rs`. The companion logs each candidate ID and its rejection stage from the same diagnostics. Every candidate in the captured companion trace had `rejection_stage=None`. The shared evaluator tests exercise nonempty rejection stages and compare stage records across the trainer and diagnostic paths.

This covers STU-1 development behavior. Sealed admission, selection and publication denominators, comparative resource budgets, and physical installations remain separate gates.

### Recovery and navigation

Ten workers submitted 3,000 requests for 1,000 logical jobs. The SQLite and Embedded brief recovery trials covered separate stores. For Embedded, 25 trials each stopped before claim, after claim, before publication acknowledgement and after publication. The test uses a real five-second lease and a ten-second restart limit. A complete production claim, domain commit and acknowledgement sequence spanning both stores remains open.

The CSV checks cover owner, revision, digest and committed byte offset. Independent parser comparisons read persisted rows at 100 MiB and 1 GiB. Rejected files left no published data. Cancellation and process-local filesystem limits exercised rollback and recovery. The Embedded disk-full fixture injects `ENOSPC` on the isolated RocksDB WAL and verifies the committed staging keys and retried digest.

The Studio replay fixture restarted the companion and replayed committed exploration, delivery and supplier submissions. Evidence identities and the run inventory matched. The removed supplier source returned an explicit unavailable reason for the original citation. The separate paging regression found an older authorized citation and denied access after ownership was no longer unique.

The desktop suite exercises shared bounded chapter navigation, the retained Today destination, compact Inbox focus and loaded-page Jobs filtering. Its Linux fixture results cover application behavior at the measured revision.

## Captured trace binary digests

- `argos-api-host` `91729fd9d25ee63b88f3e8bb7237e8a4b554ef4cc99906912d995a3ba81dde7a`
- `dataset_studio-38cbdc0a71d7aad3` `207e254547948644fa74086c1a1d4691aed54abc368b173c648927f66997c51b`

## Selected test output

### Vigil native observations

```text
test watch::evidence::tests::expired_history_and_sleep_gaps_never_leak_stale_links_or_baselines ... ok
test watch::evidence::tests::review_links_only_the_known_job_and_labels_missing_identity ... ok
test watch::model::tests::bounded_summary_handles_cold_start_rapid_retries_and_concurrent_jobs ... ok
test watch::model::tests::bounded_summary_is_versioned_expiring_scope_cleared_and_memory_bounded ... ok
test watch::model::tests::bounded_summary_strictly_excludes_future_events_and_preserves_attribution ... ok
test watch::model::tests::bounded_summary_eliminates_omitted_positive_links_under_stress_replay ... ok
VIG-3 baseline_omitted=125/200 summary_omitted=0/200 false_links=0/200
test result: ok. 44 passed; 0 failed; 0 ignored; 0 measured; 1100 filtered out; finished in 0.21s
```

### Vigil restart

```text
test watch_preserves_owner_decisions_and_review_state_across_reopen ... ok
test studio_v23_upgrade_preserves_existing_watch_history ... ok
test watch_restart_requires_a_fresh_interface_baseline ... ok
test watch_rechecks_restore_the_original_window_and_report_expiry ... ok
test watch_rolls_up_only_committed_interface_deltas_in_a_bounded_window ... ok
test watch_rotates_warning_slots_without_reusing_review_status ... ok
test watch_session_replays_prior_evidence_and_defaults_to_offline ... ok
test watch_upgrade_preserves_v21_analysis_and_starts_empty ... ok
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 41.37s
```

### Keyboard review

```text
test inbox::tests::keyboard_vigil_review_restores_the_inbox_without_acknowledging_an_interruption ... ok
test inbox_qa::threads::tests::thread_history_retry_recovers_and_revoked_source_disappears ... ok
```

### Jobs

```text
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=22360
JOB-4 concurrency=8 samples=200 dispatch_p95_us=31336 queue_wait_p95_us=999874
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=556223
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=11123
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=6292
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=6134
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.10s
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
test result: ok. 41 passed; 0 failed; 2 ignored; 0 measured; 1101 filtered out; finished in 73.98s
```

### CSV comparison

```text
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1143 filtered out; finished in 299.32s
```

### Brief process loss

```text
JOB-3 brief boundary=before-claim trials=25 max_reopen_ms=2558 limit_ms=10000
JOB-3 brief boundary=after-claim trials=25 max_reopen_ms=6228 limit_ms=10000
JOB-3 brief boundary=pending trials=25 max_reopen_ms=3376 limit_ms=10000
JOB-3 brief boundary=published trials=25 max_reopen_ms=1304 limit_ms=10000
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out; finished in 1062.05s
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
test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 125.08s
```

### Decoder scope and reuse

```text
test local_dispatch::analysis_dispatch::tests::analysis_stages_require_the_same_decoding_mode_for_reuse ... ok
test analysis_decoding::tests::nested_and_concurrent_decoders_restore_their_original_scope ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 185 filtered out; finished in 0.00s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1143 filtered out; finished in 0.00s
```

### Shared trainer and diagnostic enumerator

```text
test sampled::stream::tests::k1_flag_matches_baseline_and_k3_shares_enumerator_candidate_ids ... ok
test sampled::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test sampled::stream::tests::a_logit_equal_to_the_cutoff_does_not_execute_verification ... ok
test result: ok. 141 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.64s
```

### Registered companion trace

```text
test registered_studio_proposal_mode_switch_uses_a_fresh_profile ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 12.21s
profile_job_id=profile-8b534ddc576a689e093f4feffa507077714b74483c6862be31a104b04c3e5ade candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-8b534ddc576a689e093f4feffa507077714b74483c6862be31a104b04c3e5ade candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-9402010b98fa3f2e1385df33b8df90918d8f97b06cb8836b02fb5292969cf3e1 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-9402010b98fa3f2e1385df33b8df90918d8f97b06cb8836b02fb5292969cf3e1 candidate_id=change:o0:g1:t3 lens=change_investigation rejection_stage=None selected=false
profile_job_id=profile-9402010b98fa3f2e1385df33b8df90918d8f97b06cb8836b02fb5292969cf3e1 candidate_id=change:o0:g1:t4 lens=change_investigation rejection_stage=None selected=false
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
test result: ok. 632 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 266.33s
```

## Input digests

- `next-jobs.log` `2af9efd34d7981bb90b4d0925bf985ff63fec98822054df0a3ad3ce90d48b617`
- `next-analysis.log` `2403d7a770d6d25d1436758abf250e2af3ce64ad74d6b0ffe3c8b8cb2ed93373`
- `next-csv.log` `d68dc6379be98893e08c57765a420271ae70c3e4fccc8bdbd08604c2cc27b983`
- `next-brief.log` `81ad6cd906a50ca80fc5cd20132590ccb498530723392bde801705f3d37834ca`
- `next-restart.log` `f5d6f1e16d1e809671c8427388576e077bd015a79f376454977dd9c0e867582e`
- `next-decode.log` `d05c9196973e384344d7b5923b046fb7e5573018e7a4df658e93e0cb4096215f`
- `next-trainer.log` `e6e09a0d83be043604b5392a24e3c2ed290ca66280239691ec3ce5ac204f9fe3`
- `next-offline.log` `5d8d086536cf1fe4d2a9a29ba20e348e20bdb47df1b6dd4fa73e58d1bc7c9971`
- `next-observed.log` `47dbb03e1f1cb69403474380d850d939d46ebc6aa334448f897124e30ef548e6`
- `next-events.log` `f2b08e6168a1080839303735bcab872502e6849e3278433291601bd0b021d817`
- `next-replay.sh` `c38231fa5b2e3919ddd22881d1b0c0e017726321585820f92114f84f0a412e47`
- `next-watch.log` `e8b2e83b00f5c81e82bafba760cdb06e22155c00bacda3a3b3d14e002463792d`
- `next-five.json` `69e536d708b0e77973c8fe8f60d0a8e15fab8783a5b9b2a11678c9e9076ead93`
- `next-vigil-storage.log` `fd39398649f39f3387af963ec9ba749a21f471eb73027e1f8e1d0356fcd00fa7`
- `next-vigil.log` `e1e8fdd22183ebc7358a8c36d8313f701192e6ea88f1de975b19545b73709e32`
- `next-brief-regular.log` `ee6be381c575f3d66b451b1da209052e9deaf270fdcc0568395098c6d940a880`
- `next-exact-contracts.log` `40b7871a70e89c0e6bba2d545f4abe823a45b8adeb3c436167e8ba2bdb153b6d`
- `next-exact-desktop.log` `05da69d49a6dabb5c3231735efcbfe5053adbfeeb160114e132154d9e1fd36d0`
- `next-binaries` `7d29dbe19fc504af1d06dce255f0b78d8e37d182bb125cba45b0a3bdbbf36822`
- `next-sha` `d4352be5b85fa3e55d2b185001a6ac55f4cae190f43815c079a742c86a765f28`
- `next-core.sh` `df1ffd39a399f53a5580f8f9634301ed78cc480dfeecee5973ca6236d0401ad8`
