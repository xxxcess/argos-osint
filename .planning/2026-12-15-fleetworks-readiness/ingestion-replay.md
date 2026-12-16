# Ingestion and Jobs development evidence

The source revision for all tests below is `6850435a5e0d7b9536cc19899158baf4767da572`. The local Linux x86_64 build used the locked dependency tree, Rust 1.95, and the Embedded storage backend. Reproduce in a checkout of that commit with Python 3 and sufficient temporary disk space.

```sh
cargo test --locked -p fleetworks-jobs --test reliability -- --nocapture
cargo test --locked -p argos-osint-core --no-default-features --features embedded --lib storage::analysis:: -- --test-threads=2
cargo test --locked -p argos-osint-core --no-default-features --features embedded --lib csv_independent_parser_comparison -- --ignored --nocapture
```

The reader in `scripts/fleetworks_csv_oracle.py` uses Python's standard CSV parser on generated files. Each positive file includes full-width cells, empty cells, quoted line breaks and a UTF-8 character spanning the 8 KiB boundary. It hashes logical rows in order. The Rust test independently imports the same input and reads all persisted rows through the pinned dataset revision. It rejects duplicate row IDs and checks both count and digest. A final record with a different column count invalidates the entire negative file. No partial product may appear.

The storage suite verifies that owner, source hash, revision and offset identify a resumable checkpoint. It checks raw staged rows and visibility after rollback. The separate ignored resource benchmark is outside this comparison. These tests provide no throughput, installed-client or sealed-panel qualification. Jobs timing was collected under shared load.

## Jobs

```text
running 6 tests
test job_5_fresh_init_upgrade_fencing_single_writer_rollback_and_owner_isolation ... ok
JOB-3 boundary=before_claim trials=25 lease_ms=500 max_recovery_us=44890
JOB-4 concurrency=8 samples=200 dispatch_p95_us=43911 queue_wait_p95_us=1413822
test job_4_fixed_concurrency_dispatch_metrics_and_restart_pagination_reconciliation ... ok
test writer_epoch_and_last_attempt_survive_cutover_and_rollback ... ok
test job_3_crash_injection_boundaries_recover_within_two_lease_intervals ... ok
JOB-3 boundary=after_claim trials=25 lease_ms=500 max_recovery_us=550526
JOB-3 boundary=after_outbox_commit trials=25 lease_ms=500 max_recovery_us=15447
JOB-2 workers=10 terminal_requests=1000 publications=1000 duplicate_publications=0 accepted_stale_or_duplicate_leases=0
test job_2_thousand_job_ten_worker_duplicate_replay_and_stale_lease_fencing ... ok
JOB-3 boundary=after_ack trials=25 lease_ms=500 max_recovery_us=17992
JOB-3 boundary=cancelled trials=25 lease_ms=500 max_recovery_us=60803
test process_loss::abrupt_worker_loss ... ok

test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 20.70s
```

## Embedded storage

```text
running 37 tests
test storage::analysis::csv::tests::checks_bounds_cancellation_and_digest ... ok
test storage::analysis::csv::tests::parses_bom_multiline_empty_and_quoted_delimiters ... ok
test storage::analysis::csv::tests::detects_only_unambiguous_separators ... ok
test storage::analysis::csv::tests::rejects_duplicate_headers_ragged_rows_and_non_utf8 ... ok
test storage::analysis::profile::checkpoint::distributions::tests::bounded_even_with_extremes_and_extra_fields ... ok
test storage::analysis::profile::checkpoint::distributions::tests::merged_bins_match_direct_counts_across_resume ... ok
test storage::analysis::profile::checkpoint::distributions::tests::missing_summary_and_mixed_fields_do_not_become_presentations ... ok
test storage::analysis::profile::continuation::tests::missing_verification_or_unavailable_lens_preserves_profile_fallback ... ok
test storage::analysis::profile::continuation::tests::published_weekly_evidence_reorders_the_same_unused_plans ... ok
test storage::analysis::profile::continuation::tests::stale_or_unpublished_results_cannot_drive_another_run ... ok
test storage::analysis::profile::eligibility::tests::dated_stored_data_promotes_trends_and_requires_an_outcome_choice ... ok
test storage::analysis::profile::eligibility::tests::high_cardinality_group_recount_requires_matching_pinned_revision ... ok
test storage::analysis::profile::eligibility::tests::latest_gap_blocks_change_and_large_source_reports_bounded_products ... ok
test storage::analysis::profile::eligibility::tests::latest_week_gap_excludes_a_date_even_when_the_older_sketch_is_full ... ok
test storage::analysis::profile::eligibility::tests::resumed_legacy_profiles_keep_incomplete_week_counts_unknown ... ok
test storage::analysis::profile::eligibility::tests::sixteen_mib_boundary_transitions_bounded_products_at_exact_limit ... ok
test storage::analysis::profile::recommendation::tests::equally_supported_measures_are_reported_and_exact_outcome_copies_are_rejected ... ok
test storage::analysis::profile::recommendation::tests::gapminder_conflicting_identity_pair_discloses_and_refuses_undisclosed_link ... ok
test storage::analysis::profile::recommendation::tests::high_cardinality_recount_unlocks_change_investigation_on_pinned_revision ... ok
test storage::analysis::profile::recommendation::tests::incident_recipe_pins_grouped_weekly_method_and_discloses_display_limit ... ok
test storage::analysis::profile::recommendation::tests::k1_reproduces_baseline_and_k3_enumerates_independently_with_candidate_ids ... ok
test storage::analysis::profile::recommendation::tests::larger_profile_joint_evidence_is_bounded_and_identifies_its_sample_scope ... ok
test storage::analysis::profile::recommendation::tests::link_classification_round_trips_the_current_numeric_mask ... ok
test storage::analysis::profile::recommendation::tests::marginal_coverage_does_not_substitute_for_joint_eligibility ... ok
test storage::analysis::profile::recommendation::tests::offline_measure_comparison_preserves_the_production_plan ... ok
test storage::analysis::profile::recommendation::tests::resuming_unclassified_profile_rows_preserves_manual_link_review ... ok
test storage::analysis::profile::recommendation::tests::row_and_byte_boundaries_255_256_257_4096_4097_48000_and_16_mib ... ok
test storage::analysis::graph::tests::nexus_publication_projects_degrees_and_retires_with_its_job ... ok
test storage::analysis::tests::actor_projection_uses_the_seeded_catalog_and_fences_obsolete_revisions ... ok
test storage::analysis::tests::analysis_job_checkpoint_and_completion_share_the_delivery_fence ... ok
test storage::analysis::tests::csv_import_resource_measurement ... ignored, opt-in isolated effort and resident-memory measurement for CSV import
test storage::analysis::tests::csv_independent_parser_comparison ... ignored, opt-in independent CSV parser and persisted row comparison
test storage::analysis::tests::bbk_source_is_owner_bound_and_keeps_only_public_turn_projection_at_pin ... ok
test storage::analysis::tests::csv_upload_is_owner_scoped_idempotent_and_keyset_paged ... ok
test storage::analysis::tests::finding_provenance_binds_metadata_and_preserves_legacy_receipts ... ok
test storage::analysis::tests::csv_resumable_checkpoints_recover_from_faults_and_reject_changed_inputs ... ok
test storage::analysis::tests::resolve_evidence_returns_explicit_unavailable_for_expired_changed_or_other_owner ... ok

test result: ok. 35 passed; 0 failed; 2 ignored; 0 measured; 1096 filtered out; finished in 31.87s
```

## Independent parser

```text
running 1 test
ING-2 bytes=104857600 input=094a29ebe1f622c238c74a06cffc4feafc3b5c4ed62d8cf091564a34b9a6b357 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=104857600 input=91310c2dd12921aea7a72cd6cb9745b6af9e1cc9952ea546494a026eb96f495f accepted=14532 rejected=0 rows_digest=5f8d297706d83d4cb2b880e4ae5b3605888c0fad96faead1b74d35a1f1216ead
test storage::analysis::tests::csv_independent_parser_comparison has been running for over 60 seconds
ING-2 bytes=1073741824 input=650378f7ae6ec2728254a8d08598e34ba2d57e157855332bcd7c6f2d95bba292 accepted=0 rejected=1 rows_digest=unpublished
ING-2 bytes=1073741824 input=5890a817d13d9544d6d90fedcc25db5527bf34e1a34a3d23de7052e5e5873a90 accepted=148801 rejected=0 rows_digest=655e4fab53698b9114aa06ecb4439495e6c76ed3ac25a7dcd667d057109d919e
test storage::analysis::tests::csv_independent_parser_comparison ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1132 filtered out; finished in 289.15s
```
