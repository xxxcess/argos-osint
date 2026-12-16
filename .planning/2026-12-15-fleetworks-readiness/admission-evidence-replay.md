# Integrated development checks for Studio, Assistant and Jobs

Source `727565c1bf15049e5819adc2e9f3a68cf399c294` was assessed in the Linux x86_64 development environment with Rust 1.95, locked dependencies and Embedded storage. The assessment covers the recorded fixtures and source revision. Platform installation and release qualification are separate checks.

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

The [isolation report](evidence-isolation.md) describes the failure reproduced before this change and an earlier registered replay. The integrated desktop run repeated all seven checks. The product inspector showed a source row while an Assistant turn had provisional text and an unsent draft. Both workstation replacement and revocation removed the row, detached the thread, cleared drafts and rejected the previous ticket at 640×480 and 1280×800. Replacing a revision with repeated job and row IDs cleared the prior disclosure. A separate publication switch reused a finding ID and rejected the old answer in the new thread. These cover EVD-5.
### Saved producers and scheduler

For EVD-1 the [registered replay](../../services/api-host/tests/dataset_studio.rs) checked five saved publications. It compared owner, revision, method, ordered roles, coverage, evidence identifiers and explicit or neural producer on each finding. Three contract tests retained unknowns on older receipts. The [IPC restart test](../../services/api-host/tests/http_ipc_parity.rs) also checked the saved rule policy with an unconfigured model and the predecessor job on a follow-up selected from weekly changes. It reopened the follow-up by job ID after restarting the companion. Reproduce with `cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-api-host --no-default-features --features embedded --test http_ipc_parity -- --exact analysis_jobs_publish_over_embedded_ipc_and_survive_restart`.

The [paired admission benchmark](queued-admission.md) records the JOB-4 comparison on this revision. Both p95 metrics met the 110% limit against Nightly 1ad2661. All restarts reconciled 200 terminal identities on nine pages. SQLite timings below are a separate component exercise.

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

### Recovery and navigation

Ten workers submitted 3,000 requests for 1,000 logical jobs. The SQLite and Embedded brief recovery trials covered separate stores. For Embedded, 25 trials each stopped before claim, after claim, before publication acknowledgement and after publication. The test uses a real five-second lease and a ten-second restart limit. A complete production claim, domain commit and acknowledgement sequence spanning both stores remains open.

The CSV checks cover owner, revision, digest and committed byte offset. Independent parser comparisons read persisted rows at 100 MiB and 1 GiB. Rejected files left no published data. Cancellation and process-local filesystem limits exercised rollback and recovery. The Embedded disk-full fixture injects `ENOSPC` on the isolated RocksDB WAL and verifies the committed staging keys and retried digest.

The Studio replay fixture restarted the companion and replayed committed exploration, delivery and supplier submissions. Evidence identities and the run inventory matched. The removed supplier source returned an explicit unavailable reason for the original citation. The separate paging regression found an older authorized citation and denied access after ownership was no longer unique.

The desktop suite exercises shared bounded chapter navigation, the retained Today destination, compact Inbox focus and loaded-page Jobs filtering. Its Linux fixture results cover application behavior at the measured revision.

## Captured trace binary digests

- `argos-api-host` `e30d4f6f8e9bb998b5da6e639579b3d41f27a2193057163dbf9d1642b777dc80`
- `dataset_studio-38cbdc0a71d7aad3` `780d4f8a0b723d6fe6b8c1b236ebc2f601e439208afdd5563c60884c30ab7ec9`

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
test result: ok. 44 passed; 0 failed; 0 ignored; 0 measured; 1100 filtered out; finished in 0.19s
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
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 38.26s
```

### Keyboard review

```text
test inbox::tests::keyboard_vigil_review_restores_the_inbox_without_acknowledging_an_interruption ... ok
test inbox_qa::threads::tests::thread_history_retry_recovers_and_revoked_source_disappears ... ok
```

### Jobs

```text
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=21530
JOB-4 concurrency=8 samples=200 dispatch_p95_us=32198 queue_wait_p95_us=987173
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=536577
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=29117
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=5183
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=7139
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.56s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Embedded storage

```text
test storage::analysis::tests::csv_resumable_checkpoints_recover_from_faults_and_reject_changed_inputs ... ok
test storage::analysis::tests::csv_resumes_after_embedded_disk_full ... ok
test storage::analysis::tests::csv_resumes_after_embedded_file_limit ... ok
test storage::analysis::runs::tests::published_evidence_finds_older_private_citation_after_a_full_page ... ok
test storage::analysis::profile::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test result: ok. 41 passed; 0 failed; 2 ignored; 0 measured; 1101 filtered out; finished in 66.10s
```

### CSV comparison

```text
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1143 filtered out; finished in 275.89s
```

### Brief process loss

```text
JOB-3 brief boundary=before-claim trials=25 max_reopen_ms=1870 limit_ms=10000
JOB-3 brief boundary=after-claim trials=25 max_reopen_ms=6963 limit_ms=10000
JOB-3 brief boundary=pending trials=25 max_reopen_ms=2357 limit_ms=10000
JOB-3 brief boundary=published trials=25 max_reopen_ms=1474 limit_ms=10000
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 6 filtered out; finished in 889.57s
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
test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 131.63s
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
test result: ok. 144 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.95s
```

### Registered companion trace

```text
test registered_studio_proposal_mode_switch_uses_a_fresh_profile ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 15.29s
profile_job_id=profile-c928b706fcf372e4c2ac25fd4abc8014bd887095b05d0f961ffa037641b2cfd1 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-c928b706fcf372e4c2ac25fd4abc8014bd887095b05d0f961ffa037641b2cfd1 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-6acc6d94bb50fb8d13e86f058d9ea0e89e42515a71600cb60eba568bce219a48 candidate_id=change:o0:g1:t2 lens=change_investigation rejection_stage=None selected=true
profile_job_id=profile-6acc6d94bb50fb8d13e86f058d9ea0e89e42515a71600cb60eba568bce219a48 candidate_id=change:o0:g1:t3 lens=change_investigation rejection_stage=None selected=false
profile_job_id=profile-6acc6d94bb50fb8d13e86f058d9ea0e89e42515a71600cb60eba568bce219a48 candidate_id=change:o0:g1:t4 lens=change_investigation rejection_stage=None selected=false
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
test result: ok. 636 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 225.77s
```

### Assistant worker and inbox service

```text
test inbox_qa_service::tests::evidence_expiry_does_not_cancel_a_late_thinking_result ... ok
test inbox_qa_service::tests::expired_turn_drain_consumes_late_frames_to_keep_the_worker ... ok
test inbox_qa_service::tests::expired_turn_requires_reap_if_drain_fails_times_out_or_stops ... ok
test inbox_qa_service::tests::generated_comparison_requires_usage_freshness_and_both_verified_citations ... ok
test inbox_qa_service::tests::idle_authority_does_not_survive_denial_or_its_last_confirmed_deadline ... ok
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
test result: ok. 30 passed; 0 failed; 0 ignored; 0 measured; 71 filtered out; finished in 14.19s
```

### Interrupted turns

```text
test qa_interruptions::qa_interrupted_turns_fence_late_workers_across_30_retries ... ok
test qa_saved_thread_outlives_live_inference_and_keeps_next_scoped ... ok
test qa_off_serializes_with_worker_and_health_writes_and_retires_their_generation ... ok
test qa_source_thread_erasure_fences_reopen_and_preserves_general ... ok
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 74.23s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 17.48s
```

### Revision isolation

```text
test inbox_qa::tests::publication_assistant_isolates_the_same_finding_across_dataset_revisions ... ok
test inbox_qa::tests::publication_assistant_keeps_late_replies_with_their_selected_finding ... ok
test inbox_qa::threads::tests::thread_inventory_denial_removes_saved_metadata_and_fences_an_inflight_reply ... ok
test inbox_qa::tests::general_next_cannot_attach_a_source_or_enable_the_editor ... ok
test inbox_qa::tests::embedded_inference_failures_keep_notifications_available_and_distinguish_recovery ... ok
test inbox_qa::tests::disconnected_inbox_opens_guided_workstation_setup ... ok
test result: ok. 77 passed; 0 failed; 0 ignored; 0 measured; 559 filtered out; finished in 48.11s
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
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 629 filtered out; finished in 8.72s
```

### BBK restart

```text
{
  "scope": "development only, locally trained pack and raw Linux companion",
  "revision": "727565c1bf15049e5819adc2e9f3a68cf399c294",
  "companion_sha256": "e30d4f6f8e9bb998b5da6e639579b3d41f27a2193057163dbf9d1642b777dc80",
  "pack_sums_sha256": "993122bd5dfbce7970bb6375243c8958b96859f3b25594b03527a873b11329b2",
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
      "history_sha256": "7efc0035e0da0e38f439941034ef507fbc73a916d5986088c28507851684aa33"
    },
    "corrupt": {
      "accepted": 5,
      "turn_source": "fallback",
      "first_decision_checksum": null,
      "first_decision_fallback": "invalid_policy",
      "first_decision_model_version": null,
      "history_sha256": "e06fbf48ec5549d5ed6da731eac48a20e1098228542f57db7d72b72fda2a9b45"
    },
    "restored": {
      "accepted": 5,
      "turn_source": "autopilot",
      "first_decision_checksum": "dd878682b7b33fbb9155b77d86ce760aed039af053bae140d0ac54bf41779a92",
      "first_decision_fallback": null,
      "first_decision_model_version": 1,
      "history_sha256": "2ae4da2a59f5c54412bde6873aa437e0df44dd485ee475f964995453d7a72f87"
    }
  }
}
```

### Rule and findings continuation

```text
test analysis_jobs_publish_over_embedded_ipc_and_survive_restart ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 45 filtered out; finished in 31.58s
```

## Input digests

- `next-jobs.log` `b49569607c7dc277c9f8a5c05cae94102b563c4f8d17d3788071ced60bcec348`
- `next-analysis.log` `0dd0dd1e97b555c9b71431d7440e1349c52956f4514c97259bff603d5795b2ba`
- `next-csv.log` `5e370e0a6bf2ec9d76f054656bfc144db3082b179d97e35780db55286f22898b`
- `next-brief.log` `bc89fc6cba31f5a793b944c27deccefc805814154d32ead98ab30df4e16ba870`
- `next-restart.log` `a83652fc5ad8d3980fab4772e9db04a25974a97bd42a97d484ac563c4dbc87ac`
- `next-decode.log` `20ccf8c7c5a3748a5621da2f2a1684ddd7e1de898d553d0f618f8baa02b464bd`
- `next-trainer.log` `19d3c122e9bedc537c5cab31b57a3633f99907692e2a3a17583c471bd753cde1`
- `next-offline.log` `88dcb3a1d534372764c30c11a6eb9edd5441cbb02c931b756b37ccfb39509c7c`
- `next-observed.log` `7e1d231b895a3416f58f8e85cb3241cb0631250ae5192100007abfe9a8dfa6c5`
- `next-events.log` `4d7067860370a44686a1395baaa8662495b65eec8cbeb383923e96f0506ee68e`
- `next-replay.sh` `da10c7c5be05aca8273eec0d0333dcc030aa494a908b6b857999a42dab9fc64f`
- `next-watch.log` `c987e8efa4f1fc6292da2c3f454a5f5716f43a4b40be46c88f43adba09b878a5`
- `next-five.json` `69e536d708b0e77973c8fe8f60d0a8e15fab8783a5b9b2a11678c9e9076ead93`
- `next-vigil-storage.log` `f3854d56203a520e7ada40930e599600272a54f36bd1cbd4c36bbad4b2d17bdf`
- `next-vigil.log` `27966b1cea98b5256a8ae3874cd49644a52d88b21a367d8b74e1896f917b93c9`
- `next-brief-regular.log` `5b700876efa5bccec47956dea6bdcf185b271cb2fb9edd7a654904ca9c4c2385`
- `next-exact-contracts.log` `ef13aae4b216eb80b6cc66c09f2b6b87634a4fb0ca8284a406f057e2c587ddfe`
- `next-exact-desktop.log` `03356821f0ef7383a79953699d3f32db87da6d4b76947bfb548d2abb9f3c0cec`
- `next-binaries` `2337935626b30c2bc5927d4284cff8279681ff97ee115d450fd56cf92d1f0587`
- `next-sha` `2d883508d06fe52421d0d2e1ce4ecc56f4894d56ef404357ed998e06e5fd11b6`
- `next-core.sh` `d97a953e130ce41638e80d896e30471b843f1971dbc1be9141fcf552633a52e1`
- `assistant-host.log` `250f321d4bd1782324de5e8f23b296bb5fd93f31eec09990d640dfbfb6a9d9c9`
- `isolation.log` `4ec329e36f7d0218e58b7aefc0748c8ef8cbfb243487deab3c26ed399d412621`
- `assistant-storage.log` `e20af49f63d2edcdbfea18e314148746c9ab9be113313fb4ac98d0a2067d064f`
- `assistant-rune.log` `8645dfbe1cf357f7a717de782abd36cafa9aecc21cc961ea26db7b9cc740f0cf`
- `fit.sh` `7157c80db606145dca2d75024c6006d6de53c780d1900239eb68c185ad3d0634`
- `bbk-verify.py` `4edc683e1ccb8299c3bfc3a2a0a66af8773af3cdfce5edbf0407a045bbd54069`
- `bbk-local-727565c/development-recovery.json` `f3fb44caff162cc4efac5420d9e6ff77bb8ced3ea11f16adffffd51fcf870016`
- `ipc.log` `3ccef3431d2059e95532574b55ba6b56f84ac43338c820aafca68b6a2ff18303`
- `desktop.sh` `8a7b6817cd60e51eb21d1ebab163d78c071325c2b88c52705d4d15efad1711cb`
- `backend.sh` `93ce33801fff90294604097e94fd8954b01e07bcc1f6c599e0756d0794f98f8c`

## Native Vigil retained memory

The native Vigil comparison can be repeated from the repository root with `python3 tools/watch-trainer/native-history/run.py`. The standalone probe uses the checkout's Rust implementation and counts live requested heap bytes plus inline history state after admission, excluding shared inputs, allocator overhead and temporary allocations. Each arm has the same 65,536-byte ceiling. Five order offsets repeat the same eight burst sizes. On the 23f3945 source, each 200-case replay measured up to 15,489 bytes for the arrival window and 10,803 for the bounded summary. Missed links were 125 and zero respectively. Future, expired and late-arrival controls did not produce summary links. This is development evidence only. The offsets are not independent panels.
