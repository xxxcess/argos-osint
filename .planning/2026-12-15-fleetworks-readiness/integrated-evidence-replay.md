# Integrated development checks for Studio, Assistant and Jobs

Source `a21b4697fd2c848ff3f3bb9250a11a1760c8e3aa` was assessed in the Linux x86_64 development environment with Rust 1.95, locked dependencies and Embedded storage. The assessment covers the recorded fixtures and source revision. Platform installation and release qualification are separate checks.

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

### Evidence access and revision changes

The [isolation report](evidence-isolation.md) describes the failure reproduced before this change and the registered replay on this source. The integrated desktop run repeated all seven checks. The product inspector showed a source row while an Assistant turn had provisional text and an unsent draft. Both workstation replacement and revocation removed the row, detached the thread, cleared drafts and rejected the previous ticket at 640×480 and 1280×800. Replacing a revision with repeated job and row IDs cleared the prior disclosure. A separate publication switch reused a finding ID and rejected the old answer in the new thread. These cover EVD-5. The producer audit still needs stored continuation and rule fallback findings.

### Assistant cancellation and revision isolation

The two Embedded test targets ran with ARGOS_SURREAL_MODE=embedded and ARGOS_SURREAL_REQUIRED=1. Run the locked core tests with the Embedded feature, selecting storage_contracts and storage_workstation_activity and filtering on qa_. The 30 cases cross five registered readiness sources, two interruption phases (before text and with a provisional draft), and three stale delivery times (before retry, during retry and after completion). Each canceled request retained no text. Only the retry committed an answer, with its fresh citation. Reopening the saved thread found exactly one answer. A different thread stayed empty. Disabling and re-enabling Assistant during a further lease revoked the prior generation, including replay.

Thirty additional host tests passed for the worker and Inbox service. Run the Embedded argos-api-host binary tests with the filters `qa_worker::` and `inbox_qa_service::`.

The Rune publication fixture switches to a new dataset revision and a new publishing job while retaining the finding identifier, both before and during writing. At 640×480 and 1280×800, the old draft and late completion remained outside the new thread. The desktop Assistant filter passed 77 tests, also included in the full desktop count. The storage tests use real leases and injected worker output. AST-3 covers recovery and context behavior. Packaged worker latency, complete offline recovery and unseen grading still need evidence.

### BBK restart

The Linux development companion loaded a locally trained pack with five seeds. Three processes reopened one deployment. The second process encountered a truncated checkpoint and reported Planner fallback. The third checked the restored digest on its next learned decision. Both reopened earlier histories verbatim. The recorded phase data below covers BBK-3. No packaged installation or policy advantage is inferred.

### Vigil and keyboard review

The pinned public chronology replay in Rust found 125 missed links in the original window and zero in the advisory summary, with zero false links in the 100 expired and 100 future examples. Separate tests cover same-host concurrent jobs, retry bursts, cold start, missing identity and sleep gaps. Required Embedded tests cover saved history, restart and expiration. This tests available links. The shipped policy was unchanged.

Run the export and native test in tools/watch-trainer/README.md and the storage_bootstrap watch_ tests with Embedded required. Run history_comparison.py --five-seeds for the development comparison. Across seeds 20261215 through 20261219, the current window omitted 125, 134, 124, 132 and 127 of 200 positives. The FIFO and summary each missed zero under the same 65,536-byte ceiling. Actual peak Python retained sizes were 13,065 bytes for the current window, 29,354 for the FIFO and 37,664 for the summary. The FIFO ties at a smaller footprint. These measurements do not establish matched native memory, model accuracy or release qualification.

Keyboard review at 640×480 and 1280×800 verifies interrupted Vigil investigations preserve unread state and restore the opener. A reviewed snapshot moves focus to the row. The Assistant retry regression exercises recovery and focus return. No installed usability study is claimed.

### Dataset Studio

The registered IPC fixture profiled the same two-row CSV revision before and after switching from `baseline` to `calendar-numeric`. Numeric and temporal counts each moved from one to two. Ambiguous slash dates stayed unclassified. The new profile and run had new identities, while replaying the original request returned the original run and its saved decode mode. The startup test covers `baseline`, `calendar`, `numeric` and `calendar-numeric`, each with one or three proposals. The decoder unit test exercises independent numeric and calendar options and restoration of task-local scope. The run-reuse test requires the same decoding mode for stage reuse.

A separate registered IPC fixture restarted from one proposal to three on the same source revision. It kept the committed exploration, generated a new profile, and rejected the old build configuration. The trainer fixture compares candidate IDs, rejection stages, and winner selection across training records, diagnostic comparison, and the shared runtime ranker. Runtime and training consume the shared bounded enumerator in `crates/argos-osint-core/src/storage/analysis/profile/recommendation.rs`. The companion logs each candidate ID and its rejection stage from the same diagnostics. Every candidate in the captured companion trace had `rejection_stage=None`. The shared evaluator tests exercise nonempty rejection stages and compare stage records across the trainer and diagnostic paths.

This covers STU-1 development behavior. Sealed admission, selection and publication denominators, comparative resource budgets, and physical installations remain separate gates.

### Embedded scheduler comparison

Median dispatch p95 32,570 → 30,815 µs (-5.4%). Queue wait 7,420,086 → 8,323,133 µs (+12.2%). Each restart reconciled 200 terminal jobs over nine pages.

JOB-4 failed the queue wait limit. Median time to admit 200 jobs rose from 7.562 s to 8.479 s. Median drain time fell from 5.010 s to 4.483 s. Each job's clock starts at acknowledgement, and workers start after the last admission. Early jobs therefore wait through most of the serial admission phase. The largest differences appeared in pairs 4 and 5. These measurements do not isolate a cause.

The [paired sample receipt](scheduler-comparison.json) records an instrumented source replay of Nightly `1ad266162ed77597ac8ef3e1fa0a1ba170afb47c` and the candidate. Only the [benchmark fixture](../../crates/argos-osint-core/tests/storage_jobs_scheduler_bench.rs) was copied into Nightly. Both builds used the same locked Embedded profile and identical fixture bytes. The test drove production admission, queue delivery and execution leases with synthetic job completion. It measures the current Embedded scheduler. It does not establish a SQLite cutover, remote throughput or installed performance.

Follow [the scheduler procedure](jobs-cutover.md#embedded-surrealdb-scheduler-benchmark) with the two pinned revisions above. Build both with `cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-osint-core --no-default-features --features embedded --test storage_jobs_scheduler_bench --no-run`. Run the two test binaries in alternating order on the same Linux host with four CPU equivalents after other local workloads finish. Exclude the first pair. Each measured run uses eight workers. Take the 190th ordered value of 200 per metric, then the median across five runs. The limit is 110% of the baseline median on each metric.

| Pair | Build | Dispatch p95 (µs) | Queue wait p95 (µs) | Reopened jobs |
| --- | --- | ---: | ---: | ---: |
| Warmup | baseline | 29,686 | 7,440,102 | 200 |
| Warmup | candidate | 31,297 | 7,910,064 | 200 |
| 1 | baseline | 33,301 | 8,477,285 | 200 |
| 1 | candidate | 30,815 | 8,339,284 | 200 |
| 2 | baseline | 39,976 | 8,414,695 | 200 |
| 2 | candidate | 35,555 | 8,461,946 | 200 |
| 3 | baseline | 32,570 | 7,420,086 | 200 |
| 3 | candidate | 32,007 | 7,362,920 | 200 |
| 4 | baseline | 30,880 | 7,140,157 | 200 |
| 4 | candidate | 28,103 | 8,323,133 | 200 |
| 5 | baseline | 28,035 | 6,674,624 | 200 |
| 5 | candidate | 27,704 | 7,457,106 | 200 |

### Recovery and navigation

Ten workers submitted 3,000 requests for 1,000 logical jobs. The SQLite and Embedded brief recovery trials covered separate stores. For Embedded, 25 trials each stopped before claim, after claim, before publication acknowledgement and after publication. The test uses a real five-second lease and a ten-second restart limit. A complete production claim, domain commit and acknowledgement sequence spanning both stores remains open.

The CSV checks cover owner, revision, digest and committed byte offset. Independent parser comparisons read persisted rows at 100 MiB and 1 GiB. Rejected files left no published data. Cancellation and process-local filesystem limits exercised rollback and recovery. The Embedded disk-full fixture injects `ENOSPC` on the isolated RocksDB WAL and verifies the committed staging keys and retried digest.

The Studio replay fixture restarted the companion and replayed committed exploration, delivery and supplier submissions. Evidence identities and the run inventory matched. The removed supplier source returned an explicit unavailable reason for the original citation. The separate paging regression found an older authorized citation and denied access after ownership was no longer unique.

The desktop suite exercises shared bounded chapter navigation, the retained Today destination, compact Inbox focus and loaded-page Jobs filtering. Its Linux fixture results cover application behavior at the measured revision.

## Captured trace binary digests

- `argos-api-host` `91729fd9d25ee63b88f3e8bb7237e8a4b554ef4cc99906912d995a3ba81dde7a`
- `dataset_studio-38cbdc0a71d7aad3` `8669852a3a11014cc209ba3c7c47d8a0b80e7b05fb228ef17d53443d10aa08a4`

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
test result: ok. 44 passed; 0 failed; 0 ignored; 0 measured; 1100 filtered out; finished in 0.32s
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
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 55.84s
```

### Keyboard review

```text
test inbox::tests::keyboard_vigil_review_restores_the_inbox_without_acknowledging_an_interruption ... ok
test inbox_qa::threads::tests::thread_history_retry_recovers_and_revoked_source_disappears ... ok
```

### Jobs

```text
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.36s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=26007
JOB-4 concurrency=8 samples=200 dispatch_p95_us=31860 queue_wait_p95_us=1284749
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=573833
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=22330
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=47076
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=20375
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 18.44s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.17s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Embedded storage

```text
test storage::analysis::tests::csv_resumable_checkpoints_recover_from_faults_and_reject_changed_inputs ... ok
test storage::analysis::tests::csv_resumes_after_embedded_disk_full ... ok
test storage::analysis::tests::csv_resumes_after_embedded_file_limit ... ok
test storage::analysis::runs::tests::published_evidence_finds_older_private_citation_after_a_full_page ... ok
test storage::analysis::profile::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test result: ok. 41 passed; 0 failed; 2 ignored; 0 measured; 1101 filtered out; finished in 67.58s
```

### CSV comparison

```text
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1143 filtered out; finished in 281.08s
```

### Brief process loss

```text
JOB-3 brief boundary=before-claim trials=25 max_reopen_ms=2666 limit_ms=10000
JOB-3 brief boundary=after-claim trials=25 max_reopen_ms=5803 limit_ms=10000
JOB-3 brief boundary=pending trials=25 max_reopen_ms=2468 limit_ms=10000
JOB-3 brief boundary=published trials=25 max_reopen_ms=1856 limit_ms=10000
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out; finished in 932.04s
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
test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 104.03s
```

### Decoder scope and reuse

```text
test local_dispatch::analysis_dispatch::tests::analysis_stages_require_the_same_decoding_mode_for_reuse ... ok
test analysis_decoding::tests::nested_and_concurrent_decoders_restore_their_original_scope ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 185 filtered out; finished in 0.01s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1143 filtered out; finished in 0.06s
```

### Shared trainer and diagnostic enumerator

```text
test sampled::stream::tests::k1_flag_matches_baseline_and_k3_shares_enumerator_candidate_ids ... ok
test sampled::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test sampled::stream::tests::a_logit_equal_to_the_cutoff_does_not_execute_verification ... ok
test result: ok. 144 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.71s
```

### Registered companion trace

```text
test registered_studio_proposal_mode_switch_uses_a_fresh_profile ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 15.89s
profile_job_id=profile-0a79e10a56b8a785a1478c592cdae20cc96c1a743d084e8605ee345588e2ba64 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-0a79e10a56b8a785a1478c592cdae20cc96c1a743d084e8605ee345588e2ba64 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-7ff1fceee8be331b9544ab5747093bb84730cb16f1e816a75d91fa5e8a7c64cb candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-7ff1fceee8be331b9544ab5747093bb84730cb16f1e816a75d91fa5e8a7c64cb candidate_id=change:o0:g1:t3 lens=change_investigation rejection_stage=None selected=false
profile_job_id=profile-7ff1fceee8be331b9544ab5747093bb84730cb16f1e816a75d91fa5e8a7c64cb candidate_id=change:o0:g1:t4 lens=change_investigation rejection_stage=None selected=false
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
test result: ok. 636 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 252.56s
```

### Assistant worker and inbox service

```text
test inbox_qa_service::tests::evidence_expiry_does_not_cancel_a_late_thinking_result ... ok
test inbox_qa_service::tests::expired_turn_drain_consumes_late_frames_to_keep_the_worker ... ok
test inbox_qa_service::tests::expired_turn_requires_reap_if_drain_fails_times_out_or_stops ... ok
test inbox_qa_service::tests::idle_authority_does_not_survive_denial_or_its_last_confirmed_deadline ... ok
test inbox_qa_service::tests::generated_comparison_requires_usage_freshness_and_both_verified_citations ... ok
test inbox_qa_service::tests::planned_history_retains_observation_time_and_excludes_guidance_from_citations ... ok
test inbox_qa_service::tests::retries_recording_confirmed_reap_without_repeating_shutdown ... ok
test inbox_qa_service::tests::retries_shutdown_after_an_error_and_timeout ... ok
test inbox_qa_service::tests::thinking_cutoff_does_not_fence_a_pending_renewal ... ok
test inbox_qa_service::tests::transient_idle_authority_requires_a_new_beat_before_dispatch ... ok
test inbox_qa_service::tests::writing_cutoff_does_not_fence_a_pending_renewal ... ok
test qa_worker::sandbox::linux::generator_filter_keeps_pipes_and_rejects_sockets ... ok
test qa_worker::sandbox::linux::types_missing_or_old_landlock_without_weakening_the_sandbox ... ok
test qa_worker::tests::alternate_models_find_named_small_runtime_when_preferred_pointers_are_missing ... ok
test qa_worker::tests::automatic_requires_gpt2_and_reserves_memory_for_the_workstation ... ok
test qa_worker::tests::bundled_small_pack_takes_priority_and_requires_matching_manifest_pins ... ok
test qa_worker::tests::choice_never_waits_for_inbox_and_needs_negotiation ... ok
test qa_worker::tests::choice_returns_only_a_requested_label_and_keeps_the_worker_ready ... ok
test qa_worker::tests::classifies_missing_and_invalid_local_pack_and_startup_failure ... ok
test qa_worker::tests::explicit_gpt2_preferences_admit_only_the_requested_target ... ok
test qa_worker::tests::gpt2_streaming_receipts_use_the_negotiated_window ... ok
test qa_worker::tests::profile_overrides_use_the_negotiated_model_defaults ... ok
test qa_worker::tests::reason_never_waits_for_inbox_and_needs_negotiation ... ok
test qa_worker::tests::reason_returns_plain_text_and_keeps_the_worker_ready ... ok
test qa_worker::tests::reply_plan_negotiation_is_fixed_at_startup ... ok
test qa_worker::tests::retained_flan_preferences_upgrade_to_gpt2_small ... ok
test qa_worker::tests::retry_reaps_an_interrupted_shutdown_without_reusing_the_worker ... ok
test qa_worker::tests::streaming_draft_arrives_before_the_canonical_completion ... ok
test qa_worker::tests::suppresses_startup_progress_only_for_the_same_incompatible_pack ... ok
test inbox_qa_service::tests::idle_pass_publishes_a_turn_admitted_before_lease_recovery_is_due ... ok
test result: ok. 30 passed; 0 failed; 0 ignored; 0 measured; 71 filtered out; finished in 9.22s
```

### Interrupted turns

```text
test qa_interruptions::qa_interrupted_turns_fence_late_workers_across_30_retries ... ok
test qa_saved_thread_outlives_live_inference_and_keeps_next_scoped ... ok
test qa_off_serializes_with_worker_and_health_writes_and_retires_their_generation ... ok
test qa_source_thread_erasure_fences_reopen_and_preserves_general ... ok
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 112.38s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 30.68s
```

### Revision isolation

```text
test inbox_qa::tests::publication_assistant_isolates_the_same_finding_across_dataset_revisions ... ok
test inbox_qa::tests::publication_assistant_keeps_late_replies_with_their_selected_finding ... ok
test inbox_qa::threads::tests::thread_inventory_denial_removes_saved_metadata_and_fences_an_inflight_reply ... ok
test inbox_qa::tests::general_next_cannot_attach_a_source_or_enable_the_editor ... ok
test inbox_qa::tests::embedded_inference_failures_keep_notifications_available_and_distinguish_recovery ... ok
test inbox_qa::tests::disconnected_inbox_opens_guided_workstation_setup ... ok
test result: ok. 77 passed; 0 failed; 0 ignored; 0 measured; 559 filtered out; finished in 59.74s
```

### Evidence access and revision changes

```text
test analysis::tests::evidence_cache_is_scoped_to_the_revision_even_when_ids_repeat ... ok
test analysis::tests::open_product_inspector_hides_cached_rows_when_the_actor_revision_changes ... ok
test inbox_qa::tests::product_inspector_and_assistant_retire_together_on_authority_change ... ok
test inbox_qa::tests::registration_change_retires_open_citations_and_drafts ... ok
test inbox_qa::tests::publication_assistant_isolates_the_same_finding_across_dataset_revisions ... ok
test inbox_qa::threads::tests::revocation_aborts_only_the_matching_generation_stream ... ok
test inbox_qa::threads::tests::thread_history_retry_recovers_and_revoked_source_disappears ... ok
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 629 filtered out; finished in 6.48s
```

### BBK restart

```text
{
  "scope": "development only, locally trained pack and raw Linux companion",
  "revision": "a21b4697fd2c848ff3f3bb9250a11a1760c8e3aa",
  "companion_sha256": "91729fd9d25ee63b88f3e8bb7237e8a4b554ef4cc99906912d995a3ba81dde7a",
  "pack_sums_sha256": "f6b32274190ac787501a9c01d31a6e971ad201a275d4636f57becd923c1a6e02",
  "checkpoint_sha256": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
  "install": "installed",
  "remove": "removed",
  "cpu_torch": "2.8.0+cpu",
  "seeds": [
    42,
    137,
    2026,
    4099,
    98231
  ],
  "replay_verified": {
    "corrupt": [
      "initial"
    ],
    "restored": [
      "initial",
      "corrupt"
    ]
  },
  "phases": {
    "initial": {
      "accepted": 5,
      "turn_source": "autopilot",
      "first_decision_checksum": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
      "first_decision_fallback": null,
      "first_decision_model_version": 1,
      "history_sha256": "86d443bc412a9ce64c9ee47785353b21ec9c9b4fff20152993c8ecdb72cdb82b"
    },
    "corrupt": {
      "accepted": 5,
      "turn_source": "fallback",
      "first_decision_checksum": null,
      "first_decision_fallback": "invalid_policy",
      "first_decision_model_version": null,
      "history_sha256": "7556198044df25ab429182077a8f717d98c9eb9144449a5d381714ff44d6b2d3"
    },
    "restored": {
      "accepted": 5,
      "turn_source": "autopilot",
      "first_decision_checksum": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
      "first_decision_fallback": null,
      "first_decision_model_version": 1,
      "history_sha256": "83b900e2a13ca3d8bf4c2d5f9731c4d3049a794a65b9bed963051348eb570f02"
    }
  }
}
```

## Input digests

- `next-jobs.log` `2a0d1dc78c59fb16f0fd2b0da0aa1d29710685c485ac56fa1b9514567035c8dc`
- `next-analysis.log` `24179c419fbc053e29263555959d49fad2a45ab51c65e6498937900ba42641e4`
- `next-csv.log` `5fcb694fce5776417f05df15e2016cd78055759f4fa6b2920c49fa89877ac27e`
- `next-brief.log` `c026d1cd611a874b8771c28fc18d465d8fd0f45904166a03c5a511ff99cb3cc8`
- `next-restart.log` `c5c01ff407ddd9feb15b1e3de0d19c3223a9e3f1878ad4ce387600bc79cddc5b`
- `next-decode.log` `22959e0e8f5ca4fb59f33f243e0e0bd358b74638cd5554f7eb32eca14d383613`
- `next-trainer.log` `5e58619a91428f3827a94fa9389baa7a4077624d32e2cdd0f0876261fc71f9e4`
- `next-offline.log` `e4f60c5bbd8177607d14d570f0c7143fcbb8ee5c6f3d5a3e1cb74ccbd037879a`
- `next-observed.log` `1ab76dceb86de265ce7c6d6c48eaff4358bbf76d6c7dc41183dd4a3c831ad124`
- `next-events.log` `b96eeb0d3211e32455c3308fa82c8421cf2241ec3906cf31c126c029910c9a8b`
- `next-replay.sh` `41814c9e63817b818d8b0c5a98d904e70a6078caf9329e35c33e54945cddc3a5`
- `next-watch.log` `16e73c218d566ee4535d741575489b02cf1068c2dc6b6546e3c983aa5226a7a3`
- `next-five.json` `69e536d708b0e77973c8fe8f60d0a8e15fab8783a5b9b2a11678c9e9076ead93`
- `next-vigil-storage.log` `3f02b5de44c5d6998f83e27516fbfa73305b880416e5ca9e30e194087dcb0df8`
- `next-vigil.log` `16b2ac13baffef50b5da3f7462584045c4a53eda1fc6443caa446e8db67574d1`
- `next-brief-regular.log` `acc87f7ad9576bed38ed0b19a0e770a3934bd4d7f356147a6c15de230e0b79f7`
- `next-exact-contracts.log` `248c230540898325c94389c25ff03a964ba2bbbe8a796eb4be02bac417b5947b`
- `next-exact-desktop.log` `860f4e3c7344bac8df974f24334a79adcc01ee994390abe9e54810c51d2fb707`
- `next-binaries` `4bd496df7d4f4d1e17c7425cc36bf86a230cba2b5c5bbef0a04ee9382d248378`
- `next-sha` `78934306506d8fd58af1266ebae16092baf785d5e28491ecdc63484f75754152`
- `next-core.sh` `cbe68dabe44ac7c48a61f7e2300be79e447cb3ca36d5793e10e41d85bd7e867b`
- `assistant-host.log` `af7615e1ba93e3dbeabe7af8ab421f5750c3ea6a792f17d2917ab464cbc27070`
- `isolation.log` `c84ac1927b4e84ceb5c48af74b83d95913675b467202986d27682e346dbb45b5`
- `assistant-storage.log` `ae77552e0853a12eddfa90c4d9dabfafc3878972925205a7cae2d7de753cae2c`
- `assistant-rune.log` `486de55cacf04fcf7b44d2cb4120963528fc6276e451ff38a9743b979fb0c3e8`
- `fit.sh` `fffa1fc19bed3570e98784c33dfaeb16438bb48a7df03b1bcab791bcd4592983`
- `bbk-verify.py` `4a54b27fe87fe209de1c239d3ddabea3bcf75d460a5f0db0b138c242bad58054`
- `bbk-local-a21b469/development-recovery.json` `8c11b177a5e8a3b1406db53ca94dbd7bb232282edbf447b3dcd4cba697cc2b85`
