# Studio evidence isolation and provenance

Linux x86_64 development replay on `a21b4697fd2c848ff3f3bb9250a11a1760c8e3aa`. The ledger still scores the broader assessment at `653a8e6`. These targeted checks use a different revision and add no points to that assessment.

## EVD-5

The failing control reused a job ID and row ID after a revision change. The previous row remained in the cache. The new check first refreshes the same run to verify that its row stays cached. Changing only the revision then clears the row and expanded disclosure. The accessibility tree no longer contains the old value.

The Rune test keeps an Assistant turn with provisional output and an unsent follow-up while the inspector shows a source value. It replaces the workstation registration or revokes it, then delivers a delayed answer using the previous ticket. At both 640×480 and 1280×800 the inspector closed, cached rows and drafts cleared, and no old answer, source value or finding identifier appeared. Separate tests cover changed publications, revoked source history and cancellation of only the matching stream.

## EVD-1

The registered Embedded companion replay inspected five saved publications. For every finding it compared the owner, dataset revision, method, ordered roles and coverage, and independently collected the ordered distinct evidence IDs from findings and chart marks. The assertions distinguish explicit runs, saved neural selectors with exact model identities, graph traversal, deterministic calculations and text embedding. The private inventory helper ran inside the restart test. Its top-level ignored entry avoids repeating that internal step. Replaying the submissions created zero new publications.

The three contract tests cover old receipts with missing or partial provenance. The fixture set does not cover all producer paths, including continuation and rule fallback. Independent recomputation of 30 mixed briefs and the 100-reference latency comparison remain outstanding.

## Reproduction

Use the source revision above and locked dependencies. The development build disabled incremental compilation and test debug info.

```sh
cargo test --locked -p fleetworks-desktop --lib -- evidence_cache_is_scoped product_inspector_and_assistant registration_change_retires publication_assistant_isolates open_product_inspector_hides revocation_aborts_only thread_history_retry_recovers --test-threads=2
cargo test --locked -p fleetworks-contracts --lib -- provenance
cargo --config 'profile.test.package.argos-osint-core.opt-level=0' test --locked -p argos-api-host --no-default-features --features embedded --bin argos-api-host --test dataset_studio -- studio_ --test-threads=1 --nocapture
```

## Observed results

Log SHA-256 `c84ac1927b4e84ceb5c48af74b83d95913675b467202986d27682e346dbb45b5`

```text
test analysis::tests::evidence_cache_is_scoped_to_the_revision_even_when_ids_repeat ... ok
test analysis::tests::open_product_inspector_hides_cached_rows_when_the_actor_revision_changes ... ok
test inbox_qa::tests::publication_assistant_isolates_the_same_finding_across_dataset_revisions ... ok
test inbox_qa::tests::product_inspector_and_assistant_retire_together_on_authority_change ... ok
test inbox_qa::threads::tests::revocation_aborts_only_the_matching_generation_stream ... ok
test inbox_qa::tests::registration_change_retires_open_citations_and_drafts ... ok
test inbox_qa::threads::tests::thread_history_retry_recovers_and_revoked_source_disappears ... ok
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 629 filtered out; finished in 6.48s
```

Log SHA-256 `248c230540898325c94389c25ff03a964ba2bbbe8a796eb4be02bac417b5947b`

```text
test analysis::provenance::tests::partial_legacy_provenance_serializes_unknown_fields_explicitly ... ok
test analysis::tests::older_exploration_and_verify_receipts_leave_provenance_unrecorded ... ok
test analysis::tests::legacy_findings_preserve_explicit_unknown_provenance_and_bound_provenance_round_trips ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 156 filtered out; finished in 0.01s
```

Log SHA-256 `c5c01ff407ddd9feb15b1e3de0d19c3223a9e3f1878ad4ce387600bc79cddc5b`

```text
test tests::studio_decoding_startup_is_independent_of_proposal_limit ... ok
test tests::studio_proposal_limit_accepts_only_embedded_one_or_three ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 99 filtered out; finished in 0.01s
test dataset_studio_csv_products_survive_restart ... Dataset Studio regression passed: delivery_events · 48000 stored rows
Dataset Studio regression passed: suppliers · 8 stored rows
Dataset Studio regression passed: churn · 1200 stored rows
test inspect_studio_store ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.94s
test inspect_studio_store ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 1.15s
EVD-3 published_before=5 published_after=5 new_publications=0
test registered_studio_decoding_switch_reprofiles_the_same_source_revision ... ok
test registered_studio_proposal_mode_switch_uses_a_fresh_profile ... ok
test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 104.03s
```
