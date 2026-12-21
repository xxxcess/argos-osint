# Fleetworks readiness

Development snapshot [1307d85a](https://github.com/xxxcess/argos-osint/commit/1307d85a7d70ec27eb922063ec301bea54c3aea5). [Work list](work.csv) · [Receipts](replay-receipts.json) · [Ledger](ledger.json) · [Rubric](gates.json) · [Later runs on separate revisions](follow-up.md)

**Verified** means a specific development check passed on this revision. **Partial** links to work that still needs proof. **Open** needs implementation or a run. **External** needs an evaluator, participants or platform access. Only reviewed ledger entries earn points. Each component needs all five mandatory gates and at least 90 points. Extension work cannot replace mandatory gates.

**49 of 156 mandatory tasks verified (31%).** This percentage counts tasks equally. It measures verification coverage only.

**10 of 55 mandatory gates passed.** Task counts below exclude extensions. The sections include all tasks.

## Component progress

|Component|Mandatory gates|Evidence points|Verified tasks|Partial|Open|External|
|---|---:|---:|---:|---:|---:|---:|
|[Real-world validation](#val)|0/5|Unassessed|0/13 (0%)|0|1|12|
|[Jobs and scheduling](#job)|2/5|40/100|8/13 (62%)|3|2|0|
|[Dataset ingestion](#ing)|2/5|45/100|6/11 (55%)|3|0|2|
|[Dataset Studio](#stu)|1/5|25/100|6/15 (40%)|5|1|3|
|[Evidence and provenance](#evd)|1/5|20/100|7/15 (47%)|4|4|0|
|[Vigil](#vig)|1/5|20/100|6/15 (40%)|4|1|4|
|[Neural model reliability](#mod)|0/5|0/100|3/19 (16%)|8|6|2|
|[Assistant](#ast)|1/5|20/100|6/15 (40%)|3|0|6|
|[BBK simulation](#bbk)|0/5|Unassessed|1/12 (8%)|4|6|1|
|[Native UI and navigation](#ui)|2/5|45/100|6/13 (46%)|2|1|4|
|[Packaging and distribution](#pkg)|0/5|Unassessed|0/15 (0%)|1|4|10|

## Work by responsibility

|Section|Verified|Partial|Open|External|
|---|---:|---:|---:|---:|
|Engineering|0|19|4|0|
|Regression and replay|48|11|11|0|
|Performance|1|4|10|5|
|Platform verification|0|3|0|19|
|Independent evaluation|0|0|1|18|
|Participant study|0|0|0|2|

## Release blockers

- Development assessment only. Freeze an integrated candidate and its binary and model digests after CI and review.
- Independent panel receipts, two-reviewer labels and uncoached study outcomes are missing.
- Three-platform clean install, performance, physical trust and final Nightly receipts are missing.
- Complete mandatory gate review and critical/high defect triage before release.

## VAL

**Real-world validation** · [Back to overview](#component-progress)

### VAL-1 · mandatory · 25 points · unknown

Reserve independent source, entity, time and device-session groups before any tuning. Freeze two reviewers’ answers, allowed actions, tolerances and dependency clusters. Run the six development tables separately.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`development` · Run the six development tables|Regression and replay|Each table has separate counts and excludes sealed cases|Open|
|`reserve` · Reserve data before tuning|Independent evaluation|Independent source, entity, time and device groups are frozen|External|
|`review` · Freeze two independent reviews|Independent evaluation|Answers, actions, tolerances and dependency clusters are signed off|External|

### VAL-2 · mandatory · 20 points · unknown

Meet the Studio panel minimums below and score 3,200 independent Vigil decisions plus 256 single-choice controls. Audit all source and cluster hashes for split overlap. Require zero leaks.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`overlap` · Compare split hashes|Independent evaluation|No source or dependency cluster overlaps|External|
|`studio` · Check Studio panel coverage|Independent evaluation|Every lens and family meets the panel minimums|External|
|`vigil` · Check Vigil denominators|Independent evaluation|3,200 independent decisions and 256 single-choice controls|External|

### VAL-3 · mandatory · 20 points · unknown

Run both sealed graders on frozen binaries. Meet every release threshold below. Recompute each published result from original source records, including correct abstentions and unsupported cases.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`grade` · Run both sealed graders|Independent evaluation|Both reports meet the release thresholds on the pinned binaries|External|
|`recompute` · Recompute from original records|Independent evaluation|Every publication, abstention and unsupported case reconciles|External|

### VAL-4 · mandatory · 15 points · unknown

Run ten uncoached participants per OS family through both journeys below. At least nine of ten per journey per family must finish and reopen the correct result. Count abandoned attempts.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`journeys` · Observe both journeys without coaching|Participant study|Ten participants per OS family with abandoned attempts counted|External|
|`reopen` · Verify successful reopen|Participant study|At least nine of ten per journey and OS family reopen the correct result|External|

### VAL-5 · mandatory · 10 points · unknown

Keep private inputs with the evaluator. Reopen one result after revocation and after a source revision change per OS. Require zero cross-owner disclosure, stale substitution or unauthorized reads.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`custody` · Keep raw cases with evaluator|Independent evaluation|Only aggregate receipts leave private storage|External|
|`revision` · Reopen after a revision change|Platform verification|Every OS rejects stale substitution|External|
|`revoke` · Reopen after revocation on each OS|Platform verification|No unauthorized reads or cross-owner disclosure|External|

### VAL-6 · extension · 10 points · unknown

Have a second evaluator reproduce aggregate scores and denominators from an independently prepared panel with the same protocol.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`compare` · Reconcile both evaluations|Independent evaluation|Aggregate scores and denominators reproduced|External|
|`replicate` · Reserve a second independent panel|Independent evaluation|Separate evaluator uses the frozen protocol|External|

## JOB

**Jobs and scheduling** · [Back to overview](#component-progress)

### JOB-1 · mandatory · 25 points · unknown

Route admission, leases, heartbeats, retry, cancel, completion, dashboard reads and retention through one generation-fenced authority. Start with read-only shadow comparisons.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`authority` · Unify admission and execution|Engineering|One generation fences admission, leases, heartbeats, retry, cancellation and completion|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-jobs/src/operations.rs)|
|`dashboard` · Cut over dashboard and retention|Engineering|Dashboard and retention read the same generation as workers|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-jobs/src/read.rs)|
|`shadow` · Compare scheduler reads in shadow mode|Engineering|Read-only comparisons reconcile ownership, generation and state before cutover|Open|

### JOB-2 · mandatory · 20 points · pass

Replay 1,000 jobs with 10 workers and duplicate submissions. Require one terminal record per logical request, zero duplicate publications and zero accepted stale leases.

> SQLite replay of 3,000 submissions on 10 workers yielded 1,000 terminal jobs and 1,000 unique outbox publications, rejecting stale leases.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`publication` · Audit outbox publication and stale writes|Regression and replay|Exactly 1,000 publications, zero duplicates and zero accepted stale or repeated leases|[Verified](replay-receipts.json) · fleetworks-jobs|
|`submissions` · Replay duplicate SQLite submissions|Regression and replay|Ten workers submit 3,000 requests with exactly 1,000 distinct terminal records|[Verified](replay-receipts.json) · fleetworks-jobs|

### JOB-3 · mandatory · 20 points · pass

Inject process loss before and after claim, domain commit and acknowledgement, 25 trials per boundary. Recover within two configured lease intervals. Reject expired or cancelled writes.

> Embedded profile recovery passed 25 trials at each of six process loss boundaries within two leases. Expired and cancelled writes rejected.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`boundaries` · Kill the Embedded profile worker at each boundary|Regression and replay|25 trials before and after claim, domain commit and acknowledgement recover within two leases|[Verified](replay-receipts.json) · process|
|`stale` · Reject expired and cancelled profile deliveries|Regression and replay|Neither invalid delivery can advance a profile checkpoint|[Verified](replay-receipts.json) · core|

### JOB-4 · mandatory · 15 points · unknown

Compare p95 dispatch and queue wait with the current backend under fixed concurrency. Keep each within 10% of baseline. Reconcile all terminal states across restart and pagination.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`compare` · Compare both latencies against the live backend|Performance|Both p95 values are at most 110% of the matched baseline|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-jobs/tests/reliability.rs)|
|`reconcile` · Walk terminal records after restart|Regression and replay|SQLite pagination reproduces all terminal states after reopening|[Verified](replay-receipts.json) · fleetworks-jobs|
|`sample` · Measure fixed-concurrency SQLite scheduling|Performance|Record dispatch and queue wait p95 for 200 samples at concurrency eight|[Verified](replay-receipts.json) · fleetworks-jobs|

### JOB-5 · mandatory · 10 points · unknown

Prove fresh initialization, upgrade fencing and rollback with one active writer. Verify workers cannot read another owner’s jobs. Confirm telemetry readers and writers switch together.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`isolation` · Check worker ownership in SQLite|Regression and replay|A worker cannot read jobs belonging to another owner|[Verified](replay-receipts.json) · fleetworks-jobs|
|`telemetry` · Switch telemetry reads and writes together|Engineering|Across production upgrade and rollback both sides use the same active generation|Open|
|`writer` · Test SQLite initialization, upgrade and rollback|Regression and replay|Fresh initialization and generation switches permit only one active writer|[Verified](replay-receipts.json) · fleetworks-jobs|

### JOB-6 · extension · 10 points · unknown

Run a 24-hour mixed workload with no orphaned leases, inconsistent counters or duplicate notifications.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`audit` · Reconcile the soak trace|Regression and replay|Zero orphaned leases, inconsistent counters or duplicate notifications|Open|
|`soak` · Run a 24-hour mixed workload|Performance|Retain a full trace of leases, transitions and notification IDs|Open|

## ING

**Dataset ingestion** · [Back to overview](#component-progress)

### ING-1 · mandatory · 25 points · pass

Add resumable batches keyed by owner, input digest, revision and committed offset. Publish only complete revisions. Reject changed inputs on resume.

> Embedded checkpoints with owner, digest, revision and offset reject changed inputs and publish complete revisions only.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`resume` · Resume from committed batch boundaries|Regression and replay|Owner, input digest, revision and committed offset identify each Embedded resume|[Verified](replay-receipts.json) · core|
|`visibility` · Protect publication across retries|Regression and replay|Partial revisions stay hidden and changed inputs fail on resume|[Verified](replay-receipts.json) · core|

### ING-2 · mandatory · 20 points · blocked

Import 100 MiB and 1 GiB fixtures with malformed records, wide rows, quoted newlines and UTF-8 boundaries. Match an independent parser on accepted rows, rejected rows and content digests.

> Large imports and malformed fixtures ran. Rejected record positions are not independently compared at this revision.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`invalid` · Match malformed rows against the independent parser|Regression and replay|Rejected counts and physical line positions agree at both sizes with no published dataset|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/storage/analysis/tests.rs)|
|`valid` · Compare valid multiline and wide UTF-8 inputs|Regression and replay|100 MiB and 1 GiB match the independent parser on 14,532 and 148,801 rows and both content digests|[Verified](replay-receipts.json) · parser|

### ING-3 · mandatory · 20 points · pass

Interrupt at 10%, 50% and 95%, inject disk full and cancel during indexing. Each retry must produce the clean-run digest with no missing or duplicate rows.

> 10%, 50%, 95%, index cancellation and Linux WAL disk full recovered with counts and digests matching a clean run.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`disk` · Recover after Linux disk exhaustion|Regression and replay|An Embedded WAL write hits ENOSPC and the reopened retry restores the clean row set and digest|[Verified](replay-receipts.json) · core|
|`index` · Cancel during indexing|Regression and replay|Retry after cancellation at the index update matches the clean count and digest|[Verified](replay-receipts.json) · core|
|`interrupt` · Interrupt imports at 10%, 50% and 95%|Regression and replay|Each retry matches the clean digest and row set without gaps or duplicates|[Verified](replay-receipts.json) · core|

### ING-4 · mandatory · 15 points · unknown

On the same machine and fixture, improve median 1 GiB throughput by 15% or more over pinned Nightly, keeping peak RSS within 110% and interactive p95 within 120% of baseline.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`impact` · Check memory and interaction during import|Performance|Peak RSS stays within 110% and interactive p95 within 120% of baseline|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/storage/analysis/tests.rs)|
|`speed` · Benchmark median throughput on the same host|Performance|Identical 1 GiB fixture runs at least 15% faster than pinned Nightly|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/storage/analysis/tests.rs)|

### ING-5 · mandatory · 10 points · unknown

Install and reopen the import on all three platforms. Denied folders and revoked access must stop reads, preserve the previous revision and show a usable recovery action.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`deny` · Deny and revoke folder access per target|Platform verification|Reads stop, the previous revision survives and a working recovery action appears|External|
|`reopen` · Install and reopen the import on all targets|Platform verification|Linux x86_64 and both Mac architectures reopen the installed import offline|External|

### ING-6 · extension · 10 points · unknown

Sustain a 10 GiB import with peak memory within 125% of the 1 GiB run at the same width.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`memory` · Compare the two peak memory samples|Performance|10 GiB peak memory is at most 125% of 1 GiB peak memory|Open|
|`scale` · Run equal-width 1 GiB and 10 GiB imports|Performance|Both imports complete with matching expected row counts and recorded peak RSS|Open|

## STU

**Dataset Studio** · [Back to overview](#component-progress)

### STU-1 · mandatory · 25 points · pass

Ship independently switchable typed decoding and bounded proposal enumeration through the registered worker. Reuse one enumerator for training, diagnostics and runtime. Log candidate IDs and rejection stages.

> Registered worker switched typed decoding and proposal bounds independently. Shared enumeration, candidate identity and diagnostics passed for K=1 and K=3.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`enumerator` · Reuse the trainer and diagnostic enumerator|Regression and replay|Baseline K=1 and bounded K=3 share enumeration and candidate IDs|[Verified](replay-receipts.json) · bbk-trainer|
|`switches` · Switch decoding and proposal limits independently|Regression and replay|Registered worker reprofiles the same source for each switch and preserves prior results|[Verified](replay-receipts.json) · studio|
|`trace` · Check runtime rejection diagnostics|Regression and replay|Candidate IDs remain stable and rejected plans record their rejection stages|[Verified](replay-receipts.json) · core|

### STU-2 · mandatory · 20 points · unknown

On sealed data, achieve at least 90% correct admission per lens and 80% per family. Confirm K=1 reproduces baseline. Test 255, 256, 257, 4,096, 4,097 and 48,000 rows and a 16 MiB boundary.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`baseline` · Reproduce baseline with one proposal|Regression and replay|K=1 matches baseline choices and K=3 enumerates independently|[Verified](replay-receipts.json) · core|
|`boundaries` · Exercise admission limits|Regression and replay|255, 256, 257, 4,096, 4,097 and 48,000 rows plus the 16 MiB boundary pass|[Verified](replay-receipts.json) · core|
|`sealed` · Grade admission independently|Independent evaluation|Sealed admission reaches 90% per lens and 80% per family|External|

### STU-3 · mandatory · 20 points · unknown

Meet 70% conditional selection and 63% independently verified neural publication per lens. Require zero unsupported publications and exact recovery after restart.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`publication` · Recompute neural publications independently|Independent evaluation|At least 63% verified neural publication per lens and zero unsupported publications|External|
|`recovery` · Reopen the published neural results|Regression and replay|Recovered choices and receipts exactly match pre-restart publications|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/services/api-host/tests/dataset_studio.rs)|
|`selection` · Grade neural selection by lens|Independent evaluation|Conditional selection reaches at least 70% per lens|External|

### STU-4 · mandatory · 15 points · unknown

Use one initial decision and one verification of its winner. Keep warm p95 decision CPU within 125% and peak RSS within 110% of baseline. Report scans separately.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`cost` · Benchmark warm decisions separately from scans|Performance|Warm p95 CPU stays within 125% and peak RSS within 110% of baseline|Open|
|`passes` · Count decisions and winner verifications|Engineering|A single initial decision leads to one verification of the winner with scans reported separately|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/storage/analysis/profile/continuation.rs)|

### STU-5 · mandatory · 10 points · unknown

Show actual sample, window, eligible and total counts on every result. Require explicit scope for ambiguous dates or units. Reject stale or unauthorized revisions and distinguish assisted choices.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`ambiguity` · Require explicit date and unit scope|Engineering|All ambiguous dates and units require an explicit interpretation before use|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/analysis/history.rs)|
|`authority` · Reject unauthorized and stale Studio requests|Regression and replay|Registered IPC rejects changed owner, mismatched revision and retired registration|[Verified](replay-receipts.json) · studio|
|`choice` · Distinguish assisted and explicit choices|Engineering|Each visible result accurately identifies who selected its lens|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/storage/analysis/profile/continuation.rs)|
|`counts` · Expose result coverage across all lenses|Engineering|Each result shows the correct sample, window, eligible and total counts|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-contracts/src/analysis/selection.rs)|

### STU-6 · extension · 10 points · unknown

Qualify a separate monthly method on two unseen families, including missing months and partial periods.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`method` · Separate monthly aggregation from weekly analysis|Engineering|Dedicated monthly logic handles missing months and partial periods|Open|
|`unseen` · Qualify monthly results on unseen sources|Independent evaluation|Two unseen families pass independent checks including missing and partial periods|External|

## EVD

**Evidence and provenance** · [Back to overview](#component-progress)

### EVD-1 · mandatory · 25 points · blocked

Bind every finding to owner, immutable revision, method, ordered roles, coverage, evidence IDs and actual producer. Preserve legacy receipts with explicit unknown fields.

> Owner, scope, evidence, coverage and legacy provenance checks passed on the replay. Oracle results still bind the selector on this revision.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`actual-producer` · Audit actual producers across saved runs|Engineering|Saved deterministic, learned, rule fallback and continuation findings identify the producer that made the finding|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/storage/analysis/runs.rs)|
|`bound-metadata` · Replay finding metadata and evidence binding|Regression and replay|Stored fixture binds owner, revision, method, roles, coverage and evidence IDs without borrowing another stage's coverage|[Verified](replay-receipts.json) · core|
|`legacy-unknown` · Replay legacy receipt decoding|Regression and replay|Older missing provenance remains explicitly unknown and bound provenance round-trips|[Verified](replay-receipts.json) · fleetworks-contracts|

### EVD-2 · mandatory · 20 points · unknown

Independently recompute every published figure in 30 mixed briefs. Require exact counts and predeclared numeric tolerances. Reject conflicting identity assertions and denominator errors.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`independent-oracles` · Extend independent figure oracles to mixed briefs|Engineering|Oracle implementations use source rows, exact counts and tolerances declared before the 30 runs|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/services/api-host/tests/fixtures/dataset-studio/evidence_audit.rs)|
|`recompute-thirty` · Recompute the published figures in 30 mixed briefs|Regression and replay|Every published figure across the 30 matches its independent exact or tolerance-bounded result|Open|
|`reject-wrong-identities` · Replay conflicting identity and denominator inputs|Regression and replay|Fixtures show conflicting identities and incorrect denominators cannot pass publication verification|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/services/api-host/tests/fixtures/dataset-studio/evidence_audit.rs)|

### EVD-3 · mandatory · 20 points · pass

Replay committed submissions after restart. Require identical evidence IDs and zero additional publications. Expired sources must be labeled unavailable with no substitution.

> Registered private IPC reopened five saved publications, verified stable evidence references and expired-source behavior. No duplicate publications.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`expired-references` · Resolve expired evidence after restart|Regression and replay|Registered replay returns explicit unavailable for the original saved citation with no replacement value|[Verified](replay-receipts.json) · studio|
|`restart-replay` · Replay committed submissions across restart|Regression and replay|Original dataset run and evidence IDs match and the five publications remain five|[Verified](replay-receipts.json) · studio|

### EVD-4 · mandatory · 15 points · unknown

Open 100 saved evidence references across large datasets. Require all authorized references to resolve correctly and p95 open time within 110% of baseline.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`hundred-reference-fixture` · Prepare 100 saved reference checks|Engineering|Registered IPC benchmark prepares two 48k-row sources and exact expected rows for 100 authorized citations|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/services/api-host/tests/fixtures/dataset-studio/evidence_benchmark.rs)|
|`paired-open-latency` · Compare saved reference latency to baseline|Performance|Matched-host p95 over 100 saved opens stays within 110% of pinned Nightly|Open|
|`reference-resolution` · Resolve all 100 references after restart|Regression and replay|Report shows 100 correct authorized opens with matching source revision, row ID and value|Open|

### EVD-5 · mandatory · 10 points · blocked

Switch owner, revoke access and change revision with an open inspector and Assistant thread. Require zero leaked citations, values or retained unauthorized drafts.

> Owner and registration retirement paths passed. Combined inspector and Assistant revision change requires the follow-up patch.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`combined-revision-switch` · Replay revision switch with both contexts retained|Engineering|One fixture changes the live revision with an open inspector and admitted Assistant thread and exposes no old values, citations or drafts|Open|
|`native-revision-guards` · Replay separate inspector and Assistant revision guards|Regression and replay|Rune tests hide stale cached rows and late Assistant answers under repeated identities|[Verified](replay-receipts.json) · desktop|
|`owner-switch` · Switch owner with evidence and Assistant open|Regression and replay|Present fixture verifies old values, citations and drafts retire and a stale reply is rejected|[Verified](replay-receipts.json) · desktop|
|`revoke-access` · Revoke access with evidence and Assistant open|Regression and replay|Present fixture verifies the old inspector, citation and draft disappear and stale replies remain fenced|[Verified](replay-receipts.json) · desktop|

### EVD-6 · extension · 10 points · unknown

Demonstrate offline export and independent replay of a redacted report with matching evidence hashes.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`independent-hash-replay` · Replay and compare a redacted export independently|Independent evaluation|Offline reviewer reproduces the report from the export and every evidence hash matches|External|
|`offline-redacted-export` · Export a redacted report offline|Engineering|Export contains sufficient scoped facts and original evidence hashes for replay without restricted values|Open|

## VIG

**Vigil** · [Back to overview](#component-progress)

### VIG-1 · mandatory · 25 points · unknown

Compare a bounded summary of prior relevant observations with the current window at equal memory. Preserve scope, cutoff, gaps and attribution. Keep model decisions advisory.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`advisory` · Preserve advisory model behavior|Engineering|Only deterministic checks authorize actions and warnings when the summary is active|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-vigil-runtime/src/watch/model.rs)|
|`compare` · Compare bounded history at equal memory|Performance|Summary and current window run under a shared measured memory cap with separate results|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/tools/watch-trainer/history_comparison.py)|
|`scope` · Check causal retention and attribution|Regression and replay|Scope changes, expiration, cutoffs, dropped gaps and host attribution pass bounded summary tests|[Verified](replay-receipts.json) · core|

### VIG-2 · mandatory · 20 points · unknown

Meet the sealed Vigil grader and the proposed 95% macro target. Require missed actions at most 5%, unnecessary checks at most 2%, no unsupported action and 256/256 single-choice checks.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`controls` · Check all single-choice controls|Independent evaluation|All 256 single-choice controls select the allowed action|External|
|`error` · Audit action errors on the sealed panel|Independent evaluation|Missed actions at most 5%, unnecessary checks at most 2% and zero unsupported actions|External|
|`macro` · Grade independent Vigil decisions|Independent evaluation|Sealed grader passes with macro score of at least 95%|External|

### VIG-3 · mandatory · 20 points · pass

Replay rapid retries, concurrent jobs, host collisions, cold start, sleep, restart and expired history. Reduce omitted positive links on the development stress set from 125/200 to at most 20/200 without using future events.

> Public chronology replay reduced missed links from 125 to zero of 200 without introducing false links. Embedded stress and restart checks passed.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`history` · Stress history under interruption and concurrency|Regression and replay|Cold start, retries, concurrent jobs, collisions, sleep, restart and expiry preserve causal links|[Verified](replay-receipts.json) · core|
|`omissions` · Replay the public retention chronology|Regression and replay|Missed links fall from 125 of 200 to at most 20 without future evidence|[Verified](replay-receipts.json) · retention|

### VIG-4 · mandatory · 15 points · unknown

Measure idle, burst and concurrent operation for eight hours per platform. Keep p95 inference within 120% of baseline, RSS growth after warmup below 10%, and zero scans after stop acknowledgement.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`budgets` · Compare inference latency and memory per target|Performance|Inference p95 stays within 120% of baseline and RSS growth below 10% after warmup|Open|
|`soak` · Run eight hours per platform|Performance|Each target records idle, burst and concurrent workloads with post-warmup RSS|External|
|`stop` · Check shutdown during every workload|Regression and replay|Zero scans occur after stop acknowledgement on any platform|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-vigil-runtime/src/watch/net/requests.rs)|

### VIG-5 · mandatory · 10 points · unknown

Test denied scope, symlinks, opt-out, network unavailability and revocation. Require zero unauthorized collection or egress. Explicitly label missing macOS socket visibility and unassigned interface traffic.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`egress` · Disable collection and disconnect networking|Regression and replay|Opt-out and network unavailability yield zero unauthorized egress|[Verified](replay-receipts.json) · core|
|`macos` · Verify missing socket visibility on macOS|Platform verification|Mac views state socket coverage is unavailable without implying safety|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/apps/fleetworks-desktop/src/watch/tests.rs)|
|`scope` · Exercise denied scope, symlinks and revocation|Regression and replay|Linux disk tests collect no unauthorized file observations|[Verified](replay-receipts.json) · core|
|`traffic` · Label unattributed interface traffic|Regression and replay|Desktop traffic views explicitly state that bytes cannot be assigned to an app|[Verified](replay-receipts.json) · desktop|

### VIG-6 · extension · 10 points · unknown

Qualify a consented macOS socket provider with independent attribution checks and no unsupported process claims.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`attribution` · Verify process attribution independently|Independent evaluation|Independent comparison finds zero unsupported process claims|External|
|`consent` · Implement a consented macOS socket provider|Engineering|Collection requires explicit consent and stops on revocation|Open|

## MOD

**Neural model reliability** · [Back to overview](#component-progress)

### MOD-1 · mandatory · 25 points · blocked

Expose bundled, staged, loaded and fallback identities for complete Dense, sampled Dense, Vigil, BBK and Assistant. Record actual producer and digest per decision. Record Oracle fit and split identities separately.

> The selected-model receipt test passed. Bundled, staged, loaded and fallback identities and decision digests require reconciliation across all five runtimes and separate Oracle fit/split records.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`activation` · Trace both Dense activation paths|Engineering|Bundled, staged, loaded and fallback hashes match complete and sampled decisions|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-contracts/src/analysis/selection.rs)|
|`assistant` · Trace Assistant reply producer|Engineering|Bind the admitted assets to the worker and distinguish calculated answers|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-contracts/src/chat/qa.rs)|
|`bbk` · Trace BBK pack activation|Engineering|Reconcile requested pack, loaded worker, decision digest and Planner fallback|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-contracts/src/bbk.rs)|
|`dense` · Check Dense selection attribution|Regression and replay|Receipt names only the model that scored|[Verified](replay-receipts.json) · core|
|`oracle` · Separate Oracle fit and split identities|Engineering|Both fingerprints survive save, reopen and independent recomputation|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-core/src/analysis/oracle.rs)|
|`vigil` · Separate Vigil activation from action|Engineering|Identify scored decisions, forced waits and fallback rules|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-vigil-runtime/src/watch/model.rs)|

### MOD-2 · mandatory · 20 points · blocked

Replay each packaged model against its reference. Require identical action masks and selections, declared numeric tolerance, correct model routing and no invalid accepted artifacts.

> Vigil Linux debug replay passed 1,619 reference cases. Maximum logit difference 0.000007362 or less versus 0.0001 allowed. Packaged parity for all models remains open.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`assistant` · Check Assistant runtime parity|Regression and replay|Packaged encoder and generation routing match the pinned reference|Open|
|`bbk` · Check BBK routing and selections|Regression and replay|Worker masks, expert routes and actions match the reference|Open|
|`dense` · Compare both Dense policies|Regression and replay|Exact masks and selections with bounded numeric error on both packages|Open|
|`inventory` · Reconcile packages on all targets|Platform verification|Every model matches its reference and zero invalid artifacts are accepted|External|
|`vigil` · Compare Vigil with the CPU reference|Regression and replay|1,619 Linux development cases within 0.0001 absolute logit tolerance|[Verified](replay-receipts.json) · parity|

### MOD-3 · mandatory · 20 points · blocked

Prove failed activation, interrupted installation and rollback restore the prior valid model after restart. No silent substitution. Exercise five frozen seeds per new stochastic training recipe.

> Recovery tooling tested. Full same-revision five-seed recipe replays and activation interruption and restart rollback matrix missing.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`activation` · Interrupt installs and fail activation|Regression and replay|Restart recovers the last valid digest with explicit fallback|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_bbk_recovery.py)|
|`rollback` · Replay manual rollback|Regression and replay|After restart each model restores the exact prior artifact|Open|
|`seeds` · Repeat every stochastic recipe|Regression and replay|Five frozen seeds per recipe with verified identities on the same revision|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/tools/bbk-trainer/neural/workstation_replay.py)|

### MOD-4 · mandatory · 15 points · blocked

Measure cold load, warm p95 and RSS on each target. Keep runtime within the component budgets and report the cost of fallbacks. Verify concurrent workloads under a fixed CPU budget.

> Local Vigil timings and Assistant measurement tooling only. Cold load, p95, RSS, fallback and concurrency reports for all three targets missing.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`contention` · Measure concurrent workloads|Performance|Compare every runtime on the same fixed CPU budget per target|Open|
|`load` · Measure cold and warm execution|Performance|Per-target cold load, warm p95, RSS and fallback costs are within budget|Open|

### MOD-5 · mandatory · 10 points · blocked

Require an independent qualification receipt for each promoted checkpoint. Test corrupt manifests, incompatible encoders, missing weights and model revocation. Preserve deterministic verification.

> Incompatible Vigil checkpoint rejection passed and qualification validator tests ran. Independent receipts and negative controls for every promoted checkpoint are missing.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`negative` · Run promotion negative controls|Regression and replay|All runtimes reject corruption, encoder mismatch, absent weights and revoked digests|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_model_qualification.py)|
|`receipts` · Independently qualify each promotion|Independent evaluation|Each promoted checkpoint has a valid receipt tied to deterministic verification|External|
|`vigil` · Reject incompatible Vigil checkpoints|Regression and replay|Malformed weights and incompatible metadata fail closed|[Verified](replay-receipts.json) · core|

### MOD-6 · extension · 10 points · unknown

Reproduce training from immutable inputs on a second clean runner with matching identity or a documented numerical equivalence test.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`freeze` · Freeze training inputs|Engineering|Immutable digests cover data, recipe and environment|Open|
|`repeat` · Train on a second clean runner|Platform verification|Identity matches or a declared numerical equivalence test passes|External|

## AST

**Assistant** · [Back to overview](#component-progress)

### AST-1 · mandatory · 25 points · unknown

Build explanations from stored facts, selected and rejected candidates, coverage, uncertainty and authorized citations. Keep General guided and enable typing only with admitted context.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`candidate-reasons` · Explain selected and rejected candidates|Engineering|Responses identify recorded selection and rejection reasons and label unavailable details explicitly|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-api/src/inbox_qa/analysis_evidence/selection.rs)|
|`composer-admission` · Replay guided General and contextual typing|Regression and replay|General never attaches a source or opens typing and a scoped composer renders only after admission|[Verified](replay-receipts.json) · desktop|
|`grounded-explanations` · Bind explanations to authorized stored evidence|Engineering|Findings describe recorded facts, coverage and uncertainty with citations belonging to the admitted scope|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/argos-osint-api/src/inbox_qa/analysis_evidence.rs)|

### AST-2 · mandatory · 20 points · unknown

Grade 120 unseen prompts, 20 each for findings, alternatives, coverage, ambiguous identities, Vigil gaps and unavailable evidence. Require at least 114 correct and useful replies and zero invented citations or unsupported factual claims.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`audit-claims-citations` · Audit claims and citations against source records|Independent evaluation|All 120 replies contain zero invented citations or unsupported factual claims|External|
|`grade-replies` · Score all unseen replies|Independent evaluation|At least 114 of 120 responses are independently graded correct and useful|External|
|`seal-prompt-set` · Seal the unseen prompt set|Independent evaluation|Record 20 unused prompts per each of the six named categories before any execution|External|

### AST-3 · mandatory · 20 points · pass

Interrupt thinking and writing, retry, switch revision and reopen saved threads. Preserve authorized context and produce one final answer per request across 30 fault cases.

> 30 Embedded interruptions and retries over five sources across thinking and writing plus authorized saved-thread reopening. Desktop tests separately exercised revision isolation.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`fault-matrix` · Replay interruption and retry faults|Regression and replay|Across 30 thinking and writing interruption cases only the authorized retry commits one final answer|[Verified](replay-receipts.json) · ast|
|`revision-switch` · Replay revision switches during active turns|Regression and replay|A reused finding ID accepts no old draft or late reply in the new publication thread at both tested widths|[Verified](replay-receipts.json) · desktop|
|`saved-thread-reopen` · Reopen the saved thread after inference restart|Regression and replay|The original thread retains authorized history and fresh replies stay in the admitted thread|[Verified](replay-receipts.json) · ast|

### AST-4 · mandatory · 15 points · unknown

Measure packaged CPU inference on all targets. Keep p95 time to first visible response and total completion within 110% of baseline at equal output budgets. Test visible cancellation within two seconds.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`latency-harness` · Capture comparable response timings|Engineering|The packaged benchmark emits clocked first visible answer text and terminal completion samples with matching output budgets|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_workstation_bench.py)|
|`packaged-latency` · Benchmark equivalent packaged CPU workloads|Performance|Both response-time p95 metrics stay within 110% of the equal-budget baseline on Linux and both Mac targets|External|
|`visible-cancellation` · Time cancellation on installed targets|Performance|Stop is reflected visibly within two seconds on each target while thinking or writing|External|

### AST-5 · mandatory · 10 points · unknown

Test offline, disabled and missing-pack behavior. Revoke context while generating. Require zero stale evidence, no automatic attachment and a clear recovery action.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`packaged-offline` · Check installed recovery offline, disabled and without a pack|Platform verification|Each unavailable state has a clear action, no automatic attachment and no stale evidence after live revocation|External|
|`recovery-fixtures` · Replay disabled and unavailable Assistant controls|Regression and replay|Rune failure fixtures retain Inbox and expose the matching pack or connection recovery action|[Verified](replay-receipts.json) · desktop|
|`revoke-admission` · Revoke active contextual admission|Regression and replay|Rune replay discards stale citations and late thread history and the General composer acquires no source automatically|[Verified](replay-receipts.json) · desktop|

### AST-6 · extension · 10 points · unknown

Reach at least 90% uncoached success interpreting why the system abstained on a new set of 30 questions.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`grade-interpretation` · Grade uncoached abstention interpretation|Participant study|At least 90% correctly explain why the system abstained against the sealed grading key|External|
|`prepare-abstention-questions` · Prepare 30 unseen abstention questions|Participant study|Seal 30 new questions and a grading key before exposing them to uncoached participants|External|

## BBK

**BBK simulation** · [Back to overview](#component-progress)

### BBK-1 · mandatory · 25 points · unknown

Provide a verified local MoE pack installation and removal flow with dependency checks. Show configured pack before play and actual model or Planner fallback in replay.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`pack` · Install and remove the MoE pack locally|Engineering|Dependencies checked and pack verified before activation|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_bbk_pack.py)|
|`source` · Compare setup and replay|Regression and replay|Configured pack shown before play and actual producer shown in replay|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/crates/fleetworks-contracts/src/bbk.rs)|

### BBK-2 · mandatory · 20 points · unknown

Run 100 mirrored Classic starting positions, 200 matches, at equal decision budgets. Require zero illegal committed moves, hidden-state reads and replay divergences. Report wins, draws and losses separately.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`audit` · Audit committed moves and replay|Regression and replay|No hidden reads, illegal commits or replay differences across the cohort|Open|
|`pairs` · Play mirrored Classic positions|Regression and replay|100 starts and 200 matches at equal budgets with separate win, draw and loss totals|Open|
|`visibility` · Vary unobservable state|Regression and replay|Foreign memory and private views do not change actor inputs in the regression|[Verified](replay-receipts.json) · bbk-trainer|

### BBK-3 · mandatory · 20 points · unknown

Remove or corrupt a pack between sessions. Verify explicit Planner fallback and exact saved replay after restart. Restore a valid pack and verify its digest on the next learned decision.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`remove` · Remove or damage the installed pack|Regression and replay|Planner fallback is explicit and saved replay survives restart|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_bbk_recovery.py)|
|`restore` · Restore and resume learned play|Regression and replay|The next learned decision carries the restored digest|Open|

### BBK-4 · mandatory · 15 points · unknown

Record p50 and p95 decision time, timeouts and RSS on each CPU target. Require at least 99% within the predeclared turn budget. Report Planner separately.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`budget` · Check the frozen turn limit|Performance|At least 99% of decisions meet budget|Open|
|`latency` · Profile each CPU target|Performance|p50, p95, timeout and RSS reports separate Planner from the learned policy|Open|

### BBK-5 · mandatory · 10 points · unknown

Verify installation without shell commands on all platforms. Preserve unit visibility, per-unit memory boundaries and offline operation. No claim of neural advantage without a paired comparison.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`claims` · Review performance claims|Engineering|Any advantage claim links to a paired comparison|Open|
|`install` · Install without a shell|Platform verification|Offline play works after installation on every platform|External|
|`memory` · Check per-unit isolation|Regression and replay|Unit visibility and memory boundaries hold across live play and replay|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/tools/bbk-trainer/src/simulation/visibility.rs)|

### BBK-6 · extension · 10 points · unknown

Demonstrate the lower 95% paired confidence bound above 50% for the MoE match score with draws worth half a point.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`interval` · Compute the paired interval|Regression and replay|The lower 95% confidence bound exceeds 50%|Open|
|`score` · Score paired results|Regression and replay|Draws count as half a point|Open|

## UI

**Native UI and navigation** · [Back to overview](#component-progress)

### UI-1 · mandatory · 25 points · pass

Preserve dashboard Today and compact Inbox. Use shared evidence navigation in Studio, Vigil, Assistant and BBK. Keep loaded-page Jobs filtering explicit or implement server-side search with stable pagination.

> Today, compact Inbox, bounded shared evidence navigation and the loaded Jobs filter passed in the 651-test Rune desktop suite.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`evidence-navigation` · Replay scoped evidence navigation|Regression and replay|Rune fixtures restore Studio findings, Vigil records, Assistant citations and BBK turn details|[Verified](replay-receipts.json) · desktop|
|`loaded-jobs-filter` · Replay the loaded-page Jobs filter|Regression and replay|Matches visible loaded rows and clears when leaving activity|[Verified](replay-receipts.json) · desktop|
|`today-inbox-layout` · Replay Today and compact Inbox layouts|Regression and replay|Rune tests preserve Today health disclosure and compact Inbox focus and resizing|[Verified](replay-receipts.json) · desktop|

### UI-2 · mandatory · 20 points · unknown

Capture Rune PNGs and accessibility trees at 1364×1024, 1280×800 and 640×480. Review normal, empty, busy, partial and error states for all core destinations. Zero clipped primary actions.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`capture-reference` · Capture Rune at 1364×1024|Platform verification|Same-revision PNG and accessibility tree pairs cover each core destination in all five required states|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_verify.py)|
|`capture-standard-compact` · Capture Rune at 1280×800 and 640×480|Platform verification|Same-revision PNG and accessibility tree pairs cover each core destination in all five required states at both sizes|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_verify.py)|
|`inspect-primary-actions` · Review primary actions across all captures|Independent evaluation|Inspect normal, empty, busy, partial and error states and record zero clipped primary actions|Open|

### UI-3 · mandatory · 20 points · pass

Exercise keyboard-only navigation, back, retry, focus restoration and interrupted review. Preserve unfinished Inbox items until the actual review completes.

> Keyboard review, Back, evidence focus restoration and retry passed. Interrupted Vigil review remains unread.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`interrupted-review` · Replay interruption before Inbox review completion|Regression and replay|Backing out of a Vigil investigation restores its Inbox item without acknowledging it|[Verified](replay-receipts.json) · desktop|
|`keyboard-routes` · Replay keyboard navigation and Back|Regression and replay|Rune cases cover keyboard command navigation, Studio evidence Back and BBK catalog focus return|[Verified](replay-receipts.json) · desktop|
|`retry-focus` · Replay retry and focus restoration|Regression and replay|Assistant retry recovers scoped history and keyboard closing restores the invoking control|[Verified](replay-receipts.json) · desktop|

### UI-4 · mandatory · 15 points · unknown

Measure 50 warm route switches per platform. Require p95 under 250 ms on the declared reference hosts and no blocked interaction during concurrent import.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`concurrent-import-input` · Measure interaction while importing|Performance|Record on each reference platform that core route and input controls remain responsive during import|External|
|`warm-route-switches` · Measure warm route switching|Performance|Record 50 switches per reference platform with a p95 below 250 ms|External|

### UI-5 · mandatory · 10 points · unknown

Complete both installed journeys at standard and enlarged text settings. Require meaningful accessible names, visible focus and no stale cross-source panels.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`installed-enlarged-text` · Run both installed journeys at enlarged text size|Platform verification|Record completion and verify names, visible focus and source isolation on each target|External|
|`installed-standard-text` · Run both installed journeys at standard text size|Platform verification|Record completion and verify names, visible focus and source isolation on each target|External|

### UI-6 · extension · 10 points · unknown

Have a second accessibility reviewer reproduce the complete journeys with a screen reader on Linux and macOS.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`linux-screen-reader` · Repeat both journeys with a Linux screen reader|Independent evaluation|A second reviewer records both complete journeys and any accessibility defects on Linux|External|
|`mac-screen-reader` · Repeat both journeys with a macOS screen reader|Independent evaluation|A second reviewer records both complete journeys and any accessibility defects on macOS|External|

## PKG

**Packaging and distribution** · [Back to overview](#component-progress)

### PKG-1 · mandatory · 25 points · unknown

Produce same-revision Linux x86_64, Intel Mac and Apple Silicon packages with digest manifests, required model assets, correct worker architecture and executable permissions.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`arm` · Apple Silicon · Inspect the Nightly package|Platform verification|Same revision, digest manifest, assets, worker architecture and permissions verified|External|
|`intel` · Intel Mac · Inspect the Nightly package|Platform verification|Same revision, digest manifest, assets, worker architecture and permissions verified|External|
|`linux` · Linux x86_64 · Inspect the Nightly package|Platform verification|Same revision, digest manifest, assets, worker architecture and permissions verified|External|

### PKG-2 · mandatory · 20 points · unknown

Install on three clean target machines without development tools. Launch, pair where required, start Embedded, import, publish and reopen. Confirm offline operation after approved provisioning.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`arm` · Apple Silicon · Install on a clean host|Platform verification|No dev tools. Launch, pair if required, run Embedded, import, publish and reopen offline|External|
|`intel` · Intel Mac · Install on a clean host|Platform verification|No dev tools. Launch, pair if required, run Embedded, import, publish and reopen offline|External|
|`linux` · Linux x86_64 · Install on a clean host|Platform verification|No dev tools. Launch, pair if required, run Embedded, import, publish and reopen offline|External|

### PKG-3 · mandatory · 20 points · unknown

Test interrupted download, bad cache, low disk, upgrade, backup, restore and rollback. Preserve the previous usable installation and its data. Verify no duplicate jobs or lost evidence.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`faults` · Interrupt download and damage cache|Regression and replay|Interrupted, corrupt and low-space paths preserve the usable installation|[Partial](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/scripts/fleetworks_quick_start.py)|
|`upgrade` · Upgrade, back up, restore and roll back|Platform verification|Prior data remains usable with no duplicate jobs or missing evidence|External|

### PKG-4 · mandatory · 15 points · unknown

Record cold launch and time to first useful result over five clean starts per target. Keep median and worst case within 115% of baseline. Track installed size.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`arm` · Apple Silicon · Measure five clean launches|Performance|Median and worst launch and first-result times within 115% of baseline. Record installed size|Open|
|`intel` · Intel Mac · Measure five clean launches|Performance|Median and worst launch and first-result times within 115% of baseline. Record installed size|Open|
|`linux` · Linux x86_64 · Measure five clean launches|Performance|Median and worst launch and first-result times within 115% of baseline. Record installed size|Open|

### PKG-5 · mandatory · 10 points · unknown

Verify required platform trust checks, credential stores, folder dialogs, owner boundaries and model receipts on physical hosts. Require both applicable CI passes and final Nightly receipts.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`arm` · Apple Silicon · Verify physical host trust|Platform verification|Check credential store, trust, folder dialogs, owner boundaries and model receipts|External|
|`ci` · Reconcile CI and Nightly receipts|Regression and replay|All scoped checks and post-merge package reports match the frozen revision|Open|
|`intel` · Intel Mac · Verify physical host trust|Platform verification|Check credential store, trust, folder dialogs, owner boundaries and model receipts|External|
|`linux` · Linux x86_64 · Verify physical host trust|Platform verification|Check credential store, trust, folder dialogs, owner boundaries and model receipts|External|

### PKG-6 · extension · 10 points · unknown

Repeat the complete upgrade and restore path on a second supported OS version per platform family.

|Task|Work|Proof needed|State|
|---|---|---|---|
|`linux` · Repeat on a second Linux version|Platform verification|Full upgrade and restore verified|External|
|`mac` · Repeat on a second macOS version|Platform verification|Full upgrade and restore verified|External|
