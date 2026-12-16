# Efficient agent execution

[Code route](index.md) · [Contributor commands](contributing.md) · [Testing](../../../.opencode/skills/argos-testing/SKILL.md)

Canonical execution policy for repository agents. Host instructions and user authorization take precedence. Role-specific workflows apply only when selected.

## Scope and finish line

- Pin the requested outcome, non-goals, acceptance and verification scope before substantial work. Use an existing plan; do not create ceremony for a small edit.
- Complete the smallest useful implementation. Optional refactors, adjacent bugs, extra benchmarks and documentation sweeps are follow-ups unless required for the requested acceptance. Finding an issue does not authorize expanding the task.
- Review risky contracts and exercise one realistic end-to-end case early. Finish the scoped review and edits before expensive final checks; freeze that revision.
- After freeze, reopen only for a demonstrated failure that blocks the agreed acceptance. Record the failure, make the smallest repair and rerun affected checks. Defer independent findings. Do not start another general audit or review cycle because the work is nearly finished.
- Plan one final verification pass. Repeat a broad gate only when changed inputs or a diagnosed failure require it; identify why affected checks are insufficient. A required failure stays failed, never becomes a pass through a retry limit or omission.
- Keep documentation, plans, provenance and cleanup proportional to the change. They support delivery; they are not independent improvement projects.
- When the user asks to stop or wrap up, start no new edits, audits or checks. Stop only task-owned work when appropriate, preserve evidence, and hand off exact completed, failed and unverified items. Do not make a “last fix” after that request.

## Establish the critical path

Confirm the intended PR base branch with the user before starting changes. Carry that branch into the named plan and use it as the PR base; a branch stated by the user in the current session is already confirmed.

Offer the applicable [verification choices](contributing.md#choose-a-verification-scope) once unless scope is already authorized. Record the build and test venue and when to hand off. When the user selects the local Assistant benchmark and review option, finish the scoped checks and benchmark, then hand off and wait for their installed-app feedback.

During Nightly GSD, select GitHub Actions for affected checks, tests, builds and captures whenever available. Use exact-head hosted artifacts for review. The [GSD verification policy](../../../.agents/skills/gsd/SKILL.md#github-ci-first) defines when local execution is needed.

Plan Nightly landing and dev promotion as separate milestones. Scoped checks and applicable PR requirements gate the Nightly merge. Merged native verification and applicable review for the pinned promotion candidate gate dev. Record the Nightly merge SHA so verification continues after the PR closes. [Nightly merge and dev promotion](ci.md#nightly-merge-and-dev-promotion)

Read the active plan, dirty-tree baseline and relevant contracts. Reuse existing authorization. Identify dependencies, the earliest decisive check and the remaining required work. Build realistic isolated fixtures through public services; never forge authority or relax guards to make tests pass. Smoke a costly fixture before repetitions.

## Coordinate work that can actually run in parallel

Use available subagents early for useful independent implementation, review or documentation. Assign concrete outcomes, disjoint writable paths, shared interfaces and a return point. One owner integrates changes and owns the shared Cargo cache. Delegation creates no new approval gate.

Wake completed workers explicitly, integrate results promptly, and reuse their valid evidence. Do not create workers, layers or duplicated reviews merely to keep agents busy. Finish edits before compilation; never edit a compiling unit or launch competing builds. Preserve user services and frontend locks.

## Keep one reusable build graph

Before compiling, inspect the existing cache and select the matching shared debug graph. Record host, storage mode, features, target/profile, exact activating package/target set and concurrency. Prefer scoped debug checks/tests for iteration; matching a gate may require its full workspace graph even for one test filter. Make a new smaller graph deliberate rather than guessing flags repeatedly. Follow the [canonical graph choices](contributing.md#verification-ownership-and-host-resources) and [build recipes](contributing.md#targeted-local-rust-builds-and-tests-fast-iteration). Zero-match companion targets are not test passes.

Choose build/test concurrency from memory and observed pressure; two build jobs are a starting point on this 16 GiB host. Serialize shared-state or timing-sensitive fixtures. For slow active builds, inspect CPU time, memory and host throttling once before changing course; do not repeatedly poll diagnostics or restart useful compilation. Follow [cache hygiene](contributing.md#build-cache-hygiene); preserve `target/debug` and the reusable agent cache.

## Diagnose before repeating

Start with the [formatting gate](contributing.md#build-and-test). Preserve the original error and bounded relevant state, diagnose it, then rerun the repaired contract. Reuse checks whose relevant inputs did not change. An unchanged failure needs new evidence or an honest blocker, not identical retries or an unrelated repair campaign. Stop irrecoverably failed task-owned checks when useful; never stop unrelated processes.

Terminal checks must reconstruct current cells/state, not concatenate ANSI history. Use deliberate input and wait for its transition; repeated keys can cross child-process boundaries.

## Separate evidence by what it proves

Record actual commands, exits, executed/skipped counts and limitations. Queued, interrupted, skipped or unreached phases, zero matches and generated-but-uninspected screenshots are not passes. Keep implementation and verification status separate; link final outcomes to the task's acceptance record.

Use the [product identity](../concepts/product-identity.md) and the owning operational guide. State the revision and evidence for a capability claim. Track source implementation, merged availability, packaged availability and installed verification. Describe learned selection, deterministic computation and verification, and Assistant explanation as distinct roles. Bind synthetic qualification to the measured task.

Identify whether a visual claim comes from a generated concept, a CI capture of production views, or an installed interaction. Record the exact source and state, and reserve claims about OS dialogs, platform credential stores, lifecycle, and live accessibility for matching installed evidence.

Bind performance evidence to the relevant corpus/model, workload, binary and environment. Do not repeat measurements or hash large unrelated artifacts merely because prose or another independent file changed. Capture affected UI states early; reuse inspected evidence only when relevant inputs match.

Select Fleetworks checks with the [shared scope planner](ci.md#fleetworksyml--scoped-branch-checks). Run affected local checks in the integration checkout and record selected hosted results separately. Use an isolated pinned domain server or embedded queue fixture for an authorized targeted network contract. Pull requests into `dev`, `nightly` and `main` run selected checks on creation and pushed updates. Linux embedded compatibility is selected for affected storage; direct dispatch retains the four-platform diagnostic. Trusted integration pushes publish only verified, commit-versioned [channel artifacts](versioning.md#release-automation). Dispatch mutation separately; do not run it locally.

When the authorized scope includes hosted verification and interactive native review, build in GitHub CI first. A passing app build for the user's exact platform and architecture enables review while broader Linux and storage gates run. The integration owner records the app revision, downloads the matching package, and updates only the changed files in the locally synced shared cache under the repository root `target/` folder. Rebuild locally for an authorized check that the hosted artifact cannot support. Keep unfinished or failed hosted checks visible in the plan and PR.

For authorized hosted review of native or web UI deltas, dispatch [UI visual review](native-verification.md#dispatchable-ui-visual-review) at the frozen PR head with only affected scenes/surfaces. Inspect PNG/tree or Playwright captures, attach selected images inline to the open PR comment, and keep the full artifact. Record durable image references in affected design docs or use an existing exact-head release. Generated-but-uninspected images remain pending visual evidence. A newly introduced dispatch workflow is available only after it reaches the default branch; until then, use the existing native/web CI captures and attach selected images manually.

When the authorized scope reaches embedded or compatibility verification, run the applicable [native embedded gate](contributing.md#full-local-embedded-gate--github-ci-monitoring) after the focused check passes. Leave storage-mode variables unset so its required storage phase runs once. Inspect companion target contracts because some native tests also execute in the workspace phase.

## Communicate and improve the workflow

Report the completed outcome, current blocker and next decisive check. Base estimates on observed complete command times and remaining stages; do not repeatedly promise “almost done.” If work overruns, explain the cause and reduce optional work instead of moving the finish line.

Use [Fleetworks retro](../../../.opencode/skills/fleetworks-retro/SKILL.md) to turn observed workflow friction into a small verified change or a concrete follow-up. Keep guidance at its canonical source and link it from other entry points. The final handoff states what changed, what was verified and what remains.
