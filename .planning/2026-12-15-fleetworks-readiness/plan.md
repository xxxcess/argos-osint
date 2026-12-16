# Fleetworks Component Readiness (>85% / ≥90 Evidence Points)

## Current work

Start with the [component dashboard](work.md) or filter [the task list](work.csv). Each row is a single checkable unit of work. The five mandatory gates per component, evidence points and release blockers remain under the original validator. The [prior assessment](https://github.com/xxxcess/argos-osint/blob/1307d85a7d70ec27eb922063ec301bea54c3aea5/.planning/2026-12-15-fleetworks-readiness/ledger.json) remains available for historical comparison. Never add scores across revisions.

### Choose a section

1. **Engineering** can proceed on identity, authority, storage and model routing while CI runs.
2. **Regression and replay** checks behavior against a fixed revision. Save commands, log hashes, denominators and results in [replay receipts](replay-receipts.json).
3. **Performance** needs a pinned baseline, comparable hardware and a declared budget. Keep timing runs separate from contended builds.
4. **Platform verification** needs the same Nightly revision on Linux x86_64, Intel Mac and Apple Silicon. Run affected non-native checks together on each PR update. Native packaging follows merge.
5. **Independent evaluation** begins with reserving panels before tuning. Keep private data and labels with evaluators. Record only aggregate results.
6. **Participant study** follows the [study protocol](study.md) on the frozen candidate. Count abandonments.

### Maintain the tracker

Run these commands in this directory.

```sh
python3 -B track.py --component MOD
python3 -B track.py --lane engineering --state partial
python3 -B track.py --state external --extensions
python3 -B track.py --write
python3 -B -m unittest discover
python3 -B readiness.py ledger.json
```

Keep the gate and task ID stable when changing the task wording. Every task needs a proof condition. Mark implementation as partial with a source path. Mark a task verified only after reviewing the named successful test result and pinning its revision. A new candidate needs fresh receipts. Clear old task verifications and re-evaluate every gate when changing revisions. Regenerate the dashboard after edits. The existing readiness CI runs these integrity tests without launching another workflow.

A reviewer records a gate pass in `ledger.json` only when all its original criteria hold. The validator returns 1 for incomplete and 2 for invalid evidence. A passing CI job alone cannot qualify a component.

## Historical planning baseline

- **Spec date:** 2026-12-15
- **PR base branch:** `codex/analytical-presentation` (stacked on `#140` → `#141` → `#142`; `origin/nightly` at `aeb2333c04acaa6b95b8d1f58bd1dfa5548591e5`, `#142` head at `155ba3d0d5297589fdfb75849a0bc2be66fcf418`)
- **Verification mode:** GitHub CI first (exact-head hosted runs and artifacts for Linux x86_64, Intel Mac, Apple Silicon, and Web; scoped local unit/contract tests for iteration; physical-host checks only when authorized)
- **Evidence kit:** `gates.json`, `ledger.json`, `readiness.py`, `test_readiness.py` in this directory

## Outcome, non-goals, and exit contract

- **Requested outcome:** Demonstrate at least **90 of 100** evidence points in each of all **11 components** (`VAL`, `JOB`, `ING`, `STU`, `EVD`, `VIG`, `MOD`, `AST`, `BBK`, `UI`, `PKG`) on one integrated release candidate, with **zero** open critical or high-severity defects and **zero** missing mandatory evidence. The lowest component score determines the product result.
- **Scoring rubric:** Five mandatory gates per component (`25`, `20`, `20`, `15`, `10` = `90` points) plus one extension gate (`10` points). All-or-nothing per gate; no partial credit, rounding up, or scope reduction. A failed mandatory gate blocks release even if extension points bring the total to 90.
- **Non-goals:** Changing required CI checks to make a score pass; tuning on sealed evaluation panels; discarding existing workstation state to simplify cutover; modifying `.github/` outside Code Architect ownership; editing the user's dirty root checkout.

## Integrated verification after #147

The next PR targets `nightly` from `0dab13d`. Run affected non-native jobs together on the PR. Check the policy tests, development ledger and Vigil fixtures separately from release qualification. Verify the new scripted Rune paths at 1364×1024, 1280×800 and 640×480 on the merged Linux build, alongside packaging and platform checks. Keep the previous development ledger scoped to its recorded revision until a new candidate has its own evidence.

The [#146 Nightly run](https://github.com/xxxcess/argos-osint/actions/runs/49690537458) produced three packages. Its ARM64 Embedded cancellation timing failure prevented publication. Neither those binaries nor the [#147 review fixtures](https://github.com/xxxcess/argos-osint/actions/runs/49705237652/artifacts/16958722513) qualify a later candidate. Preserve the frozen gate definitions and require independent results, physical installs and uncoached studies before closing the corresponding gates.

## What PRs #140–#142 already landed (delta over `origin/nightly` `aeb2333c`)

| PR | Branch / Head | Landed behavior | Remaining gaps for readiness |
| --- | --- | --- | --- |
| **#140** | `codex/fleetworks-beta-qualification` (`ecf1a0e8`) | Offline `compare-sampled-fields` alternatives & abstention-stage distinction (`recommendation.rs`, `sampled_stream.rs`); Vigil development challenge (`tools/watch-trainer/challenge.py`, baseline 125/200 omitted positive links); 48k-row `verify_delivery_recovery` test covering lost-ack replay, stale-revision `409`, and cross-workstation `404` isolation (`dataset_studio.rs`); cached/staged app Assistant pack verification in `fleetworks_quick_start.py`. | Apple Silicon Assistant pack CI job cancelled at review; production STU selection & Vigil policies unchanged; JOB/ING/EVD/PKG Slice 01–02 fault & baseline harnesses still needed. |
| **#141** | `codex/guided-analysis` (`132e25eb`) | Guided source exploration (`analysis_views/{brief,guide}.rs`), `inbox_qa/guide.rs`, Vigil replay (`watch/replay.rs`), `EvidenceGuide.tsx` in Intel Web, and native fixture additions (`native_fixture.rs`). | Intel Mac and final integrated fixtures pending; AST-1..5 grounding/fault/120-prompt evals still needed. |
| **#142** | `codex/analytical-presentation` (`155ba3d0`) | Shared presentation modules (`presentation/{comparison,evidence_inspector,visual_primitives}.rs`), chapter navigation for Vigil & BBK (`bbk_timeline.rs`, `watch/replay.rs`), routine-work views (`backend_views.rs`, `data_catalog.rs`, `workstation_status.rs`), paired counts & original citations in published briefs. | Shared evidence navigation still needs full BBK/Assistant parity; `1364×1024` capture matrix, enlarged-text accessibility, and 50-switch latency benchmark still needed. |

## Delivery slices

### Slice 01 — Baseline and reservation (`in_progress`)
- **Can start when:** Immediately.
- **Scope:** Pin inputs and baseline timings across `VAL`, `JOB`, `ING`, `EVD`, `STU`, `VIG`, `MOD`, `AST`, `BBK`, `UI`, `PKG`; land this readiness plan and `readiness.py` evidence kit; add split/cluster overlap auditor (`VAL-1`/`VAL-2`) and 3-target manifest/asset/arch validator (`PKG-1`); establish SurrealDB job dispatch baseline (`JOB-4`), 100-ref evidence open baseline (`EVD-4`), and 1 GiB ingest baseline (`ING-4`); wire Journey A & B smoke checkpoints; close cancelled #140 Apple Silicon Assistant CI coverage.
- **Merge evidence & rollback:** Instrumentation on/off yields identical outputs; additive harnesses/tools are independently reversible.

### Slice 02 — Reliability (`pending`)
- **Can start when:** Slice 01 baseline is pinned.
- **Scope:**
  - **JOB (`JOB-1..5`):** Tenant `owner`, `generation`, logical `request_id`, and keyset pagination in `crates/fleetworks-jobs`; read-only shadow comparisons; 1,000-job/10-worker duplicate+stale-lease replay; 25-trial/boundary crash injection; single-writer fresh-init/upgrade-fence/rollback proofs.
  - **ING (`ING-1..5`):** Resumable batches keyed by `(owner, digest, revision, committed_offset)` rejecting changed inputs on resume; 100 MiB & 1 GiB differential parser checks; 10%/50%/95% interrupt + disk-full + cancel-during-indexing fault tests; ≥15% 1 GiB throughput improvement within RSS/p95 budgets.
  - **EVD (`EVD-1..5`):** Bind `owner`, `revision`, ordered `roles`, `producer`, explicit `unavailable` status, and legacy-receipt `unknown` compatibility in `fleetworks-contracts`; 30-brief independent recomputation; restart replay idempotency; owner-switch/revocation/revision-change isolation.
  - **PKG (`PKG-1..5`):** Interrupted download, bad cache, low disk, upgrade/backup/restore/rollback fault tests across macOS and Linux packages.
- **Merge evidence & rollback:** Keep one active writer; disable new submissions during cutover; roll back only after fencing workers and reconciling committed outputs.

### Slice 03 — Analytical coverage (`pending`)
- **Can start when:** EVD role IDs and ING revision fences are ready.
- **Scope:** Switchable typed calendar/numeric decoding, high-cardinality group recounts, conflict disclosure (e.g. Gapminder `KOR/410`), and shared bounded `K≤3` proposal enumerator with candidate IDs and rejection stages (`STU-1..5`); boundary suite (`255`, `256`, `257`, `4,096`, `4,097`, `48,000` rows + `16 MiB`); `K=1` baseline equivalence.
- **Merge evidence & rollback:** Restore old decoder, `K=1`, and bundled checkpoint independently.

### Slice 04 — Device and model quality (`pending`)
- **Can start when:** Sealed evaluation splits (`VAL-1`) are frozen.
- **Scope:**
  - **VIG (`VIG-1..5`):** Bounded past-only summary by scoped job & host at equal memory; 5-seed matched-cost comparison; reduce omitted positive links from `125/200` to `≤20/200` without future leakage; stress-replay, stop-ack, and 8-hour soak harnesses.
  - **MOD (`MOD-1..5`):** Unified `bundled`/`staged`/`loaded`/`fallback` identity & decision receipts across Complete Dense, Sampled Dense, Vigil, BBK, and Assistant plus Oracle fit/split receipts; rollback to `previous` on failed activation/interrupted install; 5-seed stochastic recipes; independent qualification receipt gate and revocation tests.
- **Merge evidence & rollback:** Restore known-good weights and bounded state on failure.

### Slice 05 — Consumer integration (`pending`)
- **Can start when:** EVD and MOD receipt schemas are stable.
- **Scope:**
  - **AST (`AST-1..5`):** Ground explanations in selected/rejected candidates, uncertainty/abstention reasons, and Vigil gaps; keep General guided and gate typing on admitted context; 120-prompt unseen eval, 30-case fault suite, and ≤2s visible cancellation.
  - **BBK (`BBK-1..5`):** Shell-free local MoE pack install/remove with manifest/SHA-256 checks; 100 mirrored Classic pairs (200 matches); corrupt/remove restart fallback and digest restore.
  - **UI (`UI-1..5`):** Shared evidence navigation across Studio, Vigil, Assistant, and BBK; explicit Jobs loaded-page filtering or server-side search; `1364×1024`, `1280×800`, `640×480` Rune captures + a11y trees; 50-warm-route-switch latency benchmark (`p95 < 250 ms`); enlarged-text support.
- **Merge evidence & rollback:** Retain guided General, offline operation, and explicit fallback; revert individual view or pack changes independently.

### Slice 06 — Qualification (`pending`)
- **Can start when:** Integrated candidate SHA, binaries, and model hashes are frozen.
- **Scope:** Run sealed `VAL` graders (`qualification.py`, `holdout_v2.py`), 10-participant/OS uncoached Journey A & B studies, and clean-machine `PKG` installs across Linux x86_64, Intel Mac, and Apple Silicon. Populate a fresh `ledger.json` for the frozen SHA, triage all critical/high blockers, and run `python3 readiness.py ledger.json` (must exit `0`, minimum score `≥90`).
- **Merge evidence & rollback:** Reopen all affected checks after any fix. A failed sealed panel becomes development evidence; reserve a new panel before any new superiority claim.

## Evidence tracking

Use the [uncoached study procedure](study.md) to check aggregate journey outcomes against frozen package hashes before independent review.

The [ledger](ledger.json) records the development assessment for the source revision named in its `revision` field. The [local results](development-results.json) list the test commands, aggregate counts, Studio panel availability and Vigil replay measurements for that revision. The results cover 191 local tests, including 15 native verification script tests and 10 ledger tests. The tracking commit follows the code it evaluates.

- **Integration.** #140 and [#141](https://github.com/xxxcess/argos-osint/commit/83be9ce58a9b9e5598f7317af968ce6dc06fba83) merged into Nightly. Follow #142, #143 and #144 in that order. Recheck the head, base, CI and review state before each merge.
- **Evidence.** Read blocked rows as partial observations and missing checks. Source paths identify the implementation or test under review. Only an independently reviewed result satisfying the full criterion can receive points. Extension gates remain open.
- **Candidate changes.** Preserve the previous assessment in Git. Re-run affected checks and refresh the ledger for one frozen candidate before claiming readiness. Keep private source records and reviewer labels with the evaluator. Reference only aggregate receipts and artifact digests.
- **Validation.** Run `python3 readiness.py ledger.json` from this directory. Exit 1 means incomplete evidence and exit 2 indicates invalid input. A zero result requires the recorded gates and blocker review to pass.

### UI-2 and UI-5 development findings

The Linux fixture archives for [#141 at 76d51a64](https://github.com/xxxcess/argos-osint/actions/runs/49649084698/artifacts/16931544413) and [#142 at 8c6b0871](https://github.com/xxxcess/argos-osint/actions/runs/49649371818/artifacts/16935265542) each contained 505 PNG and accessibility tree pairs. Manifest revisions, hashes and dimensions matched. At 640×480 the Commands dialog started at y = −35 and its Close button occupied y = −21 through −1 in three variants. Each archive also contained 38 unnamed clickable toggle rows and one unnamed Assistant dismissal target.

On [#144 at 3f41c227](https://github.com/xxxcess/argos-osint/actions/runs/49660138212/artifacts/16936649246), the Linux desktop unit test step passed. The archive SHA-256 was `dc793249d54d0c0ac28a73b0250c231d2218752a0fae410fce77ff781f5ed1e4`. The 505 PNG and accessibility pairs matched the clean source revision and manifest digests. All three compact Close buttons moved to y = 38. The accessibility scan found zero unnamed buttons. The running analysis fixture still showed a verified finding before completion.

The [d00a97b0 Linux archive](https://github.com/xxxcess/argos-osint/actions/runs/49664981910/artifacts/16941540727) matched SHA-256 `bab2cf73f86b249c0b410b17e0738d9b9831881b65029be18a705121f33570b1`. All 505 PNG and tree pairs matched their manifests. At both 640×480 and 1280×800, the running Verify fixture displayed Observed and the published fixture displayed Verified. These synthetic fixtures do not qualify live verification or replace the 1364×1024 review.

On the integrated revision, run the desktop command search and status switch tests in hosted CI. Inspect the Linux and Mac captures for visible controls, keyboard focus and named actions. Capture 1364×1024 in addition to 1280×800 and 640×480, then complete the state matrix and installed journeys at both text settings. Keep both gates blocked pending that review.

### Reliability development evidence

On [#143 at d31e38d9](https://github.com/xxxcess/argos-osint/actions/runs/49653657618/job/152934033398), all five reliability tests passed. The replay asserted 1,000 completed logical requests, one publication each and no stale or duplicate lease acceptances with ten workers. The dispatch test enforces absolute bounds. JOB-4 still needs the paired p95 comparison against the baseline. Repeat all measurements on the integrated candidate before awarding credit.

### Candidate evidence collection

Use the integrated checkout for the candidate. Retrieve each native archive and its standalone manifest together. Supply trusted SHA-256 values for the inner archives from the packaging jobs. The GitHub artifact wrapper has a different digest. Run from the repository root on a machine with sufficient temporary space to extract the largest archive.

```sh
python3 -B scripts/fleetworks_candidate.py verify-native-set \
  --revision "$REVISION" --version "$ARTIFACT_VERSION" \
  --package x86_64-unknown-linux-gnu "$LINUX_ARCHIVE" "$LINUX_SHA256" \
  --package x86_64-apple-darwin "$INTEL_ARCHIVE" "$INTEL_SHA256" \
  --package aarch64-apple-darwin "$ARM_ARCHIVE" "$ARM_SHA256" \
  > "$PRIVATE/candidate.json"
```

Stop on error. Missing Dense, Vigil or BBK model resources block the inventory even when the Assistant pack is present. Record any missing producer separately. Check dependencies on the target hosts and perform physical installation, trust, offline, upgrade and removal tests separately. Use the successful inventory for the [uncoached study](study.md).

Run the packaged workstation benchmark on each target with the same hardware, warmup, cases and token limits for baseline and candidate. Use the same benchmark script for both. Compare the resulting reports with `python3 -B scripts/fleetworks_qa_latency.py "$BASELINE" "$CANDIDATE"`. Retain the report digests, target and both p95 values. IPC measurements alone cannot demonstrate visible response or cancellation. No command here grants automatic release credit.

For the Assistant portion of MOD-4, measure the bundled GPT-2 Small worker with the clean candidate and the trusted native manifest digest. Use the same logical CPU IDs for comparable Linux runs. Select IDs from the runner's available scheduler affinity.

```sh
python3 -B scripts/fleetworks_assistant_performance.py \
  --app "$APP" --revision "$REVISION" --app-manifest-sha256 "$APP_MANIFEST_SHA256" \
  --cpu-set "$CPU_SET" > "$PRIVATE/assistant-performance.json"
```

The Linux report records fresh worker activation after bundle verification, warm IPC latency, separate companion and worker RSS, paired request overlap across two companions constrained to the same CPUs, and the cost of rejecting turns when the pack is missing. On macOS, omit `--cpu-set` to measure sequential activation, latency and sampled RSS. Shared-budget concurrency and the missing-pack measurement remain pending on macOS. Use the AST-4 paired workstation benchmark for the Assistant latency comparison. MOD-4 still needs component-budget checks and performance receipts for the other models on each target.

### Neural reliability development replay

At `3fbc668e86ebb50389bcfe1f6f1a9f2fd6f6c053` the Linux x86_64 debug BBK trainer
(`1edbe8ad41efcaadf7c3288604d883ff083fc8fa25f12057ba964985a9a0b66b`)
completed the [workstation replay](../../tools/bbk-trainer/README.md#replay-the-workstation-moe-fit)
with `--smoke`. Two runs of each frozen seed matched teacher data, encoder and head
checkpoint bytes, and fit metrics excluding wall time. The aggregate report SHA-256
was `73d0c3db601a703a0dcd982ed246dfe2d81f19a85d33175ec673031968023054`.
This development run used three games and one epoch per fit. MOD-3 still requires
the full recipe on the candidate plus failed activation, interrupted installation
and restart recovery evidence. No score was assigned.

### Guided analysis and Today integration

- Keep the native work on one integration branch. Test the shared engine on Linux x86_64 with the locked BBK trainer tests. Check Sentinel reconstruction, Resolve candidate links and Pulse temporal holdouts, including abstention, full scans and replay.
- Exercise Studio as a single catalog with source shortcuts, search, CSV ingestion and collections. Check previous results and restoration of the current selection across three lenses. Reject mismatched revisions, profiles, jobs and unpublished results. Keep the latest run independent from the result on screen.
- Run desktop Rust tests and Clippy. Use the local Linux Rune fixture to inspect the intro, a return to Pulse from Spectrum, compact lesson controls and the health carousel. Check that status refresh preserves unchanged ticks.
- Inspect the hosted Linux and macOS artifacts after integration. Development fixtures and replay tests grant no qualification credit. Independent evaluation, participant studies and clean installs still require matching candidate evidence.
