# Integrated development checks including Assistant interruptions

Source `653a8e64cc92693b3c0aee0549d4161bd4338897` was assessed in the Linux x86_64 development environment with Rust 1.95, locked dependencies and Embedded storage. The assessment covers the recorded fixtures and source revision. Platform installation and release qualification are separate checks.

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

### Assistant cancellation and revision isolation

The two Embedded test targets ran with ARGOS_SURREAL_MODE=embedded and ARGOS_SURREAL_REQUIRED=1. Run the locked core tests with the Embedded feature, selecting storage_contracts and storage_workstation_activity and filtering on qa_. The 30 cases cross five registered readiness sources, two interruption phases (before text and with a provisional draft), and three stale delivery times (before retry, during retry and after completion). Each canceled request retained no text. Only the retry committed an answer, with its fresh citation. Reopening the saved thread found exactly one answer. A different thread stayed empty. Disabling and re-enabling Assistant during a further lease revoked the prior generation, including replay.

Thirty additional host tests passed for the worker and Inbox service. Run the Embedded argos-api-host binary tests with the filters `qa_worker::` and `inbox_qa_service::`.

The Rune publication fixture switches to a new dataset revision and a new publishing job while retaining the finding identifier, both before and during writing. At 640×480 and 1280×800, the old draft and late completion remained outside the new thread. The desktop Assistant filter passed 75 tests, also included in the full desktop count. The storage tests use real leases and injected worker output. AST-3 covers recovery and context behavior. Packaged worker latency, complete offline recovery and unseen grading still need evidence.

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
test result: ok. 44 passed; 0 failed; 0 ignored; 0 measured; 1100 filtered out; finished in 0.17s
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
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 96.84s
```

### Keyboard review

```text
test inbox::tests::keyboard_vigil_review_restores_the_inbox_without_acknowledging_an_interruption ... ok
test inbox_qa::threads::tests::thread_history_retry_recovers_and_revoked_source_disappears ... ok
```

### Jobs

```text
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=11020
JOB-4 concurrency=8 samples=200 dispatch_p95_us=16373 queue_wait_p95_us=724056
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=846943
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=7433
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=24694
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=7683
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 17.20s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Embedded storage

```text
test storage::analysis::tests::csv_resumable_checkpoints_recover_from_faults_and_reject_changed_inputs ... ok
test storage::analysis::tests::csv_resumes_after_embedded_disk_full ... ok
test storage::analysis::tests::csv_resumes_after_embedded_file_limit ... ok
test storage::analysis::runs::tests::published_evidence_finds_older_private_citation_after_a_full_page ... ok
test storage::analysis::profile::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test result: ok. 41 passed; 0 failed; 2 ignored; 0 measured; 1101 filtered out; finished in 58.12s
```

### CSV comparison

```text
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1143 filtered out; finished in 296.22s
```

### Brief process loss

```text
JOB-3 brief boundary=before-claim trials=25 max_reopen_ms=3923 limit_ms=10000
JOB-3 brief boundary=after-claim trials=25 max_reopen_ms=6628 limit_ms=10000
JOB-3 brief boundary=pending trials=25 max_reopen_ms=1746 limit_ms=10000
JOB-3 brief boundary=published trials=25 max_reopen_ms=2161 limit_ms=10000
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out; finished in 1041.18s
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
test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 111.77s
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
test result: ok. 144 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.51s
```

### Registered companion trace

```text
test registered_studio_proposal_mode_switch_uses_a_fresh_profile ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 10.89s
profile_job_id=profile-6273babc1c82174f08174550d713ef0a498399de6efa67bd8c6b86d8a358d57e candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-6273babc1c82174f08174550d713ef0a498399de6efa67bd8c6b86d8a358d57e candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-1954f569fe30ea9c37928125fd4d07314ac500b3e259126ab2000c7e71613868 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-1954f569fe30ea9c37928125fd4d07314ac500b3e259126ab2000c7e71613868 candidate_id=change:o0:g1:t3 lens=change_investigation rejection_stage=None selected=false
profile_job_id=profile-1954f569fe30ea9c37928125fd4d07314ac500b3e259126ab2000c7e71613868 candidate_id=change:o0:g1:t4 lens=change_investigation rejection_stage=None selected=false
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
test result: ok. 633 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 274.79s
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
test result: ok. 30 passed; 0 failed; 0 ignored; 0 measured; 71 filtered out; finished in 13.34s
```

### Interrupted turns

```text
test qa_interruptions::qa_interrupted_turns_fence_late_workers_across_30_retries ... ok
test qa_saved_thread_outlives_live_inference_and_keeps_next_scoped ... ok
test qa_off_serializes_with_worker_and_health_writes_and_retires_their_generation ... ok
test qa_source_thread_erasure_fences_reopen_and_preserves_general ... ok
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 62.88s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 17.12s
```

### Revision isolation

```text
test inbox_qa::tests::publication_assistant_isolates_the_same_finding_across_dataset_revisions ... ok
test inbox_qa::tests::publication_assistant_keeps_late_replies_with_their_selected_finding ... ok
test inbox_qa::threads::tests::thread_inventory_denial_removes_saved_metadata_and_fences_an_inflight_reply ... ok
test inbox_qa::tests::general_next_cannot_attach_a_source_or_enable_the_editor ... ok
test inbox_qa::tests::embedded_inference_failures_keep_notifications_available_and_distinguish_recovery ... ok
test inbox_qa::tests::disconnected_inbox_opens_guided_workstation_setup ... ok
test result: ok. 75 passed; 0 failed; 0 ignored; 0 measured; 558 filtered out; finished in 44.05s
```

### BBK restart

```text
{
  "scope": "development only, locally trained pack and raw Linux companion",
  "revision": "653a8e64cc92693b3c0aee0549d4161bd4338897",
  "companion_sha256": "91729fd9d25ee63b88f3e8bb7237e8a4b554ef4cc99906912d995a3ba81dde7a",
  "pack_sums_sha256": "ba78b9c71360c07baaad76a530a4f0f0cf908459776a5c7c1e46c0909546957d",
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
      "history_sha256": "7c5feb19b9298778393cd3744d6f69acf5a3616b33f5934ba9818e5fee430dbf"
    },
    "corrupt": {
      "accepted": 5,
      "turn_source": "fallback",
      "first_decision_checksum": null,
      "first_decision_fallback": "invalid_policy",
      "first_decision_model_version": null,
      "history_sha256": "3df46284982c71bf445122d7840c7d6526b387c6f2dee7b9d30c13d4c854f430"
    },
    "restored": {
      "accepted": 5,
      "turn_source": "autopilot",
      "first_decision_checksum": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
      "first_decision_fallback": null,
      "first_decision_model_version": 1,
      "history_sha256": "ce0f29c4b30c316f035d2f67dd8a2b2d4878918e4c0a597dce66cc571a024876"
    }
  }
}
```

## Input digests

- `next-jobs.log` `a9881159c9d0841995efbef195815ac77947042404a85c512565eb05b03c3561`
- `next-analysis.log` `78a835ea6625e8e63f741ac117ba5363f122ea35593e0500b8f72ab9871fdb7f`
- `next-csv.log` `68b2b9c3be2cd5da65de8444d0e34ed7d31a512c310286b5d498a999a87bc351`
- `next-brief.log` `6aef926e4f917ceeacacf9e01e2e36ed5bd1664a289f281a4138f0a793cfffb9`
- `next-restart.log` `950144201f6a59e46a1340097691e587810a4a81a493574f10ef20b9a286e564`
- `next-decode.log` `3d14e136172e769ff991a7d197c34a8f92dd7c67a8e3b0d85b60d09c569da1b4`
- `next-trainer.log` `0ed1396f40afb87563539201bacc9f539fc254aa900dad35da3f189eb71bdada`
- `next-offline.log` `48136c9e096e856e4c845acb4267b72cc701fc584fa2853d07fef6859c3d8201`
- `next-observed.log` `dc30737b4552e4f424e81715fd410008ff2bf2adf52e1c7a89881d1b4b2804a5`
- `next-events.log` `c4e21536e47060456ea95b7f3ecbfbfb73c49485e7b129aba1e9129b462967cc`
- `next-replay.sh` `00b17fb8cc785f9be8c50cb471c3a3897219f5977093bcf3d226d87623f45715`
- `next-watch.log` `ba7336c8a1f8f1a82a5b22b9037bd165a882a2b37ae9d511d62c3337d09e63c6`
- `next-five.json` `69e536d708b0e77973c8fe8f60d0a8e15fab8783a5b9b2a11678c9e9076ead93`
- `next-vigil-storage.log` `067efe613d4dc6714c42067a217065b94973fbb641eee17eec5952c50aa4bfed`
- `next-vigil.log` `b2c6dc8c07dfb9989b0822bc036531c3a9823da519c76d95fef864f664ed7676`
- `next-brief-regular.log` `652ca8b660c7ae8a92f6b4791df1212f38c3a969f87830f3daed3a65efe4ccd7`
- `next-exact-contracts.log` `09ff6bacd9b0d2f4751e1058127d2241b0b386c2823d6798a362501542874da5`
- `next-exact-desktop.log` `863b12d5288052b2f66f9f95117daa5534475ddde82afe7eb616535367c62ea7`
- `next-binaries` `7d29dbe19fc504af1d06dce255f0b78d8e37d182bb125cba45b0a3bdbbf36822`
- `next-sha` `648e805a48b65726857d22d1dbb4e7277b911cd11ea2389ab2ce4e8bd5b08001`
- `next-core.sh` `a4b9b1e813961be89daa66a35fdb3176ba4ad0d03f465f67f133368facd04704`
- `assistant-host.log` `1c3ae3d430787be11c593d268388548f35d06d06e4b547ac9d3ab7ce17d3d4d2`
- `assistant-storage.log` `86cecaafcc636e0ce6680428a00ec341b5168dfbd88fa9b1b0c8b8cb9402343d`
- `assistant-rune.log` `7a0b075f56ec705fb0f353e73ad8e83a26309009b866c0f4289b1b1542f1f923`
- `fit.sh` `d99bdd3fb01e90071fdaaae8f17a2a3c185183ba82d0e4476a791efe152541b4`
- `bbk-verify.py` `7e09865bb725c4987a130792eae3ebc7163ca6bc13d162ab489a7b59f47197ad`
- `bbk-local-653a8e6/development-recovery.json` `d4aa1aa2fd006cf7c466ce870fc5ab69164590dfc30f784f5eb8e518322984dc`
