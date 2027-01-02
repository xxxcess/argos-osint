# Selected native UI verification

[Code route](index.md) · [Fleetworks](fleetworks.md) · [Cache guidance](contributing.md#build-cache-hygiene)

The existing [Fleetworks verifier](../../../scripts/fleetworks_verify.py) exposes
`native-ui` for selected same-view Rune fixture captures. Its
[stdlib helper](../../../scripts/fleetworks_native_verify.py) builds
`native_fixture` once per invocation, queries that executable's actual
`--list-scenes`, then runs the requested scenes, viewports and scripts. Inventory
size is not a release contract; new scenes do not require changing a universal
test count.

[![Native Runtime, capture inspection and separate acceptance](../../diagrams/native-verification.svg)](../../diagrams/native-verification.html)

This command requires a supported physical Mac (`x86_64-apple-darwin` or `aarch64-apple-darwin`) or Linux x86_64 host (`x86_64-unknown-linux-gnu`) with Vulkan (or Mesa Lavapipe) and the repository-pinned Rust toolchain. It does not install prerequisites, invoke Node/Docker, contact a backend, package/install the app or launch a GUI. An explicit execution target must match the physical host. Default `--target host` rejects an ambiguous Rosetta or mismatched Rust host and omits Cargo's `--target` argument so the existing implicit host debug graph stays reusable. On Linux, `HOME` and `XDG_CACHE_HOME` remain isolated and `DBUS_SESSION_BUS_ADDRESS` is excluded from fixture captures. Explicit matching targets remain available when that distinct graph is intentional.

## Select the affected views

Use `--agent` for agent work: it calls `agent_cargo.py build --locked` with the
shared `target/agents` cache. Human invocations without `--agent` use direct Cargo.
Both use debug builds and the compiler-artifact executable path, including paths
affected by Cargo target-directory overrides. Keep one build owner and freeze the
selected source before generating final evidence. A dirty checkout is recorded
as dirty and does not establish immutable commit-only provenance.

Scenes `assistant-open`, `assistant-opaque`, `command-panel` and
`command-panel-opaque` are baseline fixture names for a synthetic Assistant conversation
and the command overlay in their glass and opaque forms, and `catalog` and
`catalog-opaque` draw the component catalog. The Mac lane captures all six; the
Linux lane captures the glass ones. They send nothing and use no
backend.

The `inbox-qa-ready` scene renders the empty production Inbox transcript
and enough synthetic notifications to exercise compact overflow. Capture
it at compact and wide sizes to check that the composer remains visible
and the transcript stays empty until the generator returns reply text.

A selected baseline capture:

```sh
python3 scripts/fleetworks_verify.py native-ui --agent \
  --scene brain-search-ready --size 1280x800 --scale 2 \
  --output .agent-scratch/native-ui/brain-review
```

Check Venture My apps and the Workstation Data source collections separately. The Workstation navigation offers Today, Data, Actors, Jobs and System. Confirm that opening a source preserves its authorization and leaves the game and monitoring state idle. Verify play and consented collection in the standalone windows.

For the Venture review book, use its page numbers to pair each proposed design
with the matching production Rune scene. Match the open dock, selected source,
dialog and viewport before judging spacing. Keep the main-shell account circle
out of the captures and report any differences due to real fixture data or a
platform-specific control. Record each installed or private IPC handoff alongside
the visual review, including which package and revision the test exercised.
Replay pointer and keyboard selection on wide charts and compact controls. Check
that scrollable result lists have a visible viewport and retain keyboard focus
when loading another batch.
The standalone BBK and Vigil binaries accept `--capture-review <directory>` for
the numbered review scenes. Keep using `--capture <directory>` for the full
responsive and alternate-state sweep.

```sh
python3 scripts/fleetworks_verify.py native-ui --agent \
  --scene studio-bbk-data --scene studio-vigil-data --scene studio-vigil-observation \
  --scene venture-applications --scene venture-bbk --scene venture-vigil --scene venture-bundled \
  --size 1280x800 --size 640x480 --output .agent-scratch/native-ui/suite-review
```

An additional scripted actor-selection case, alongside that scene's baseline:

```sh
python3 scripts/fleetworks_verify.py native-ui --agent \
  --scene brain-search-ready --size 1280x800 --scale 2 \
  --script brain-search-ready=apps/fleetworks-desktop/tests/fixtures/scripts/brain-search-open.json \
  --script-expect-key brain-search-ready=dossier-name \
  --output .agent-scratch/native-ui/brain-selection-review
```

These are usage examples; they are not recorded verification results. Repeat
`--scene`, `--size` and `--scale` to select their Cartesian product. Scripts add
cases for their selected scene at every chosen size/scale. Baseline virtual time
defaults to zero; `--script-at` defaults to one second and must cover the script's
event times. Optional expected keys verify the scripted final state structurally,
not its visual appearance. Script files must be bounded JSON inside the repository.
For reads that depend on window focus, send a focus event before selecting the
row. The Jobs replay requires the scoped log table after opening the selected job.

The capture limit is 128 cases, with 64–4096-point viewports, integer scales 1–3
and a 16-megapixel per-image limit. The default profile is 1280×800 points at 2×.
Select only affected combinations. Zero scenes, unknown runtime names, invalid
dimensions/scales, escaping scripts and incomplete outputs fail.

To discover names, use a separate `native-ui --agent --list-scenes` invocation.
Generation already validates the runtime inventory automatically. `--dry-run`
prints the requested plan without building or asserting scene availability.

For Dataset Intelligence, use `analysis-data-collections`,
`analysis-data-filtered`, `analysis-import`, and `analysis-profile` to check the
catalog and ingest path. The `analysis-build-*` scenes cover confirmation,
edited and invalid drafts, submitting, resource wait, running, failed, and
ready builds. Review the role controls, footer reachability, and originating
button at 1280×800 and 640×480.

The Studio preview pairs the running and completed CSV profiles. When an
`--agent` run selects both `analysis-profiling` and `analysis-studio-related`,
the verifier includes `analysis-profile` once per size and scale. These extra
baseline captures count toward the 128-case limit. Check that field Patterns
and its explanation appear only after profiling finishes. Single-scene runs
keep their original selection.

Output must be a new/empty review directory outside installed applications and
real protected native settings or preserved legacy folder containers. The default creates a new directory under
`.agent-scratch/native-ui`; existing evidence is not overwritten. Use ignored
scratch or an output directory outside the checkout to keep clean-source checks
meaningful. `--revision SHA --require-clean` is available for exact CI evidence.

For the R3 workspace, select production views at 1280×800 and 640×480
and compare the measured result width and focus order. The compact test
must keep Areas, a named return, pinned source and reachable composer.
Review entering and leaving context at both sizes, including after a resize.

| Revamp slice | Evidence to record |
| --- | --- |
| Shell, Today and Inbox | All destination groups, disconnected recovery, scoped queue and unread counts, capped attention and continuation, quiet live arrivals, and focus restoration. Verify review only changes on acknowledgement. Check J/K, Enter and E in the queue and while focus belongs to input, dialog, chart or composer. |
| Studio and durable review | Restart and paging, retry and conflict, owner isolation, stable finding/observation identities, revoked or expired member states, and exact return to originating result. Measure that a fresh result has one canvas and a closed Inspector. |
| Visual selection | Pointer and keyboard selection across supported representations, matching exact-source evidence and table/list fallback, available-only values, stream ordering and actual coverage gaps. Follow compact Back and verify critical qualifiers with panes closed. |
| Studio and standalone apps | Confirm that Today and Inbox exclude BBK sessions and Vigil observations. Check **View in Studio** for the exact observation, permission loss and expiration. Verify that Assistant neither opens nor lists Vigil threads and that collection remains under standalone Vigil controls. |
| Secondary Settings and pairing | Real window open/focus/hide/reopen and main exit, isolated draft before request, valid focus transfer, explicit storage recovery, scoped reconnect and real platform secret-store behavior. |
| Library, System and BBK | All route entries and existing operations, compact scroll and disclosure behavior, accurate unavailable states, standalone BBK replay and authorized perspectives. |
| Appearance | Visible source-order keyboard focus and 2px ring, long critical text wrapping, bounded table scroll, opaque/reduced-motion state parity, and inspected production images and accessibility trees. |

Exercise startup, unavailable/degraded and loading states. Include clean
exact-head platform package and CI results where applicable, along with the
[packaged Assistant benchmark](../../../deploy/inbox-qa.md#workstation-question-benchmark).
Record commands, nonzero test counts, inspected artifacts and separate
platform results. A pre-change capture cannot close an R3 case.

## Read the evidence correctly

When reviewing the numbered Venture screen pairs, record the PDF page, baseline
Rune scene, target revision and inspected capture dimensions. The prospective panel
shows a layout and the baseline panel shows an earlier build with its own fixture
values. Compare the same state where possible, and explain any unavailable feature
or differing data. Follow with production input and focus checks, then installed
launcher/IPC, package manifest and signing checks on the supported platforms.

The manifest records source SHA/dirty state, pinned Rune revision, toolchain,
physical/process architecture, target mode, Cargo.lock and executable hashes,
actual runtime inventory, commands, bounded stdout/stderr logs and timings. Each
capture records its selected profile, virtual time, script hash and PNG/tree/trace
hashes. PNG chunks/checksums and dimensions, tree viewport/scale/fixture marker and
script trace metadata are validated. Failures retain a failed manifest and bounded
diagnostics; oversized logs are labeled truncated and fail rather than passing.

Rendering uses a temporary fixture home and stripped runtime environment. The
fixture uses the production view/handler path with synthetic effects; this is not
a filesystem/network sandbox or live backend integration proof.

The `--local-review-fixture` option is limited to `pairing-waiting` and injects a
synthetic, nonexistent approval-socket path into that fixture process only. CI
uses it to capture the local confirmation wording and retry control; it does not
start a helper, contact a gateway, or approve a pairing request.

For log-consuming, job-streaming, readiness, and backpressure/error recovery paths,
native unit/Runtime checks may bind an offline loopback `TcpListener` gateway over
`127.0.0.1:0` to serve scripted [`fleetworks_contracts::operational_logs`](../../../crates/fleetworks-contracts/src/operational_logs.rs)
responses into live `rune::Runtime` instances (see [log_tests.rs](../../../apps/fleetworks-desktop/src/log_tests.rs)).
This tests real HTTP wire framing, registered headers, `429`/`503` backpressure
degradation, error rows, and cursor validation while keeping `apps/fleetworks-desktop`
free of backend Docker engines.

| Evidence | What this command records |
| --- | --- |
| Runtime generation | Exit status plus validated nonempty PNG/tree and optional script trace |
| Visual inspection | `not_performed`; inspect the generated images separately and record actual findings |
| Real app/GUI behavior | `not_run`; use the separately built app and record actual window/input/lifecycle evidence |
| Unit tests | `not_run_by_this_command`; retain scoped test results separately |
| Backend/inference | Not exercised; source-to-visible search and real model/checkpoint gates remain separate |

The [Linux x86_64 workflow](../../../.github/workflows/fleetworks-native-linux.yml) supplies the branch-push package, scoped tests and Rune artifacts, including the settled `backend-choice` fixture. The `backend-choice-opening` and `backend-choice-reduced-motion` scenes capture the first pose and the accessibility fallback. Review the package as soon as it is available for the exact head and record the visual verdict. [Nightly merge and dev promotion](ci.md#nightly-merge-and-dev-promotion)

For a shared backend change, exercise the same affected native operation with Embedded IPC and Distributed HTTP under equivalent capabilities and authority.

## Workstation workflow coverage

Use the supported startup and shell entry points to select the relevant Runtime
tests and capture cases. CI includes compact and wide `workstation-flows` and
Inbox QA batches alongside its startup, accessibility and settings captures.

| Entry point | Interactions covered by the native suites |
| --- | --- |
| Startup and workstation folders | Backend choice, Default and saved folders, first launch, registration checks, recovery and reduced motion. [Startup tests](../../../apps/fleetworks-desktop/src/startup.rs) · [Folder tests](../../../apps/fleetworks-desktop/src/connection_profiles/tests.rs) |
| Today, Settings and Commands | Shell and keyboard navigation, readiness disclosure and handoffs, diagnostics, secondary-window and pairing-sheet focus, Embedded start and stop, and independent CPU and memory presets. [Shell tests](../../../apps/fleetworks-desktop/src/tests.rs) · [Settings tests](../../../apps/fleetworks-desktop/src/workstation_settings.rs) · [Embedded tests](../../../apps/fleetworks-desktop/src/local_backend/tests.rs) · [Command tests](../../../apps/fleetworks-desktop/src/command_panel.rs) |
| Distributed connection | URL entry, pending approval, retry and re-pair, registration, and explicit session-only access. [Pairing Runtime tests](../../../apps/fleetworks-desktop/src/views.rs) · [Pairing transport tests](../../../apps/fleetworks-desktop/src/pairing/tests.rs) |
| Datasets and Collections | Dataset-name filtering, direct profile navigation, the Ingest CSV action beside the filter, and restoration of catalog focus and scroll. Use the `analysis-data-collections`, `analysis-data-filtered`, `analysis-data-opaque`, `analysis-data-reduced-motion`, and `analysis-import` Rune scenes. |
| Actor Maintenance and Search | CSV selection and review, seed and index eligibility, ambiguous request recovery, search editing and stale results, and actor dossier disclosure. [Maintenance tests](../../../apps/fleetworks-desktop/src/maintenance/tests.rs) · [Search tests](../../../apps/fleetworks-desktop/src/tests.rs) |
| Tools, Vault, and Roles | Tool and key filtering, full tool names and description previews, masked key drafts, review and cancellation, explicit key clearing, catalog model and variant selection, and fallback order. [Configuration Runtime tests](../../../apps/fleetworks-desktop/src/backend_views.rs) |
| Jobs | Continuous paging and restart after expiry, job details, running Stop, paused Resume and Cancel, queued Cancel, terminal Delete, and logs follow, selection, unread rows and return navigation. [Jobs tests](../../../apps/fleetworks-desktop/src/jobs_query_tests.rs) · [Job action tests](../../../apps/fleetworks-desktop/src/job_actions/tests.rs) · [Log tests](../../../apps/fleetworks-desktop/src/log_tests.rs) |
| Inbox and Assistant | Notification and source thread entry, exact attachment preview, supported General starters grounded in current workstation facts, saved thread restore and deletion, scoped history recovery, collapsed thread shortcuts, draft retention, Thinking context, Sources, and return to the reply. [Activity actions](../../../apps/fleetworks-desktop/src/activity_triage.rs) · [Assistant Runtime tests](../../../apps/fleetworks-desktop/src/inbox_qa.rs) · [Saved thread tests](../../../apps/fleetworks-desktop/src/inbox_qa/threads.rs) |

Record the run and commit with each result. Use the real packaged Assistant
benchmark for intent, evidence freshness and inference performance. Verify native
folder dialogs, system keyring access and installed app lifecycle on matching
hardware when those OS integrations are in scope. [Assistant verification](../../../deploy/inbox-qa.md)

For affected Inbox Assistant changes, the user can choose scoped local checks and the packaged workstation benchmark followed by installed-app testing on their machine. Hand off the matching app, benchmark report and exact steps, then wait for user feedback. Record installed-app testing and broader gates as pending at this handoff. [Verification choices](contributing.md#choose-a-verification-scope)

## Hosted macOS packages

On pushes to `nightly`, `dev` and `main`, the
[dual-Mac workflow](../../../.github/workflows/fleetworks-native.yml) jobs start
alongside Linux. The workflow runs on `macos-15-intel`
and `macos-15`. It runs `cargo fmt --check`,
scoped `fleetworks-desktop`, `fleetworks-workstation` and `fleetworks-contracts`
unit tests, and then invokes this same `native-ui --agent --require-clean`
helper across its explicit `--scene` and `--script` selections (`1280x800` and
`640x480` at `1×` and `2×`) before building the debug `.app` (or packaging and
verifying the release ZIP on trusted channel runs). The debug app ZIP, checksum
and manifest are retained for review even when the Inbox Assistant smoke is
outside the scope. PR checks omit native packages.
Adding or renaming native scenes
or interaction scripts requires coordinating
`.github/workflows/fleetworks-native.yml` updates with Code Architect.
[Mac package checks](ci.md#mac-packages-and-manual-previews)

Use the exact-revision debug package that matches the review host's OS and architecture. Record the revision, backend type, interaction results and remaining gaps. Inspect the generated captures and verify live and installed-app behavior as separate checks.

For a Mac handoff on the review machine, install the verified app and its receipt in the main checkout's `target/native/<target>/<profile>/` before reporting it ready. Verify that a new Embedded package contains the worker and default Assistant model declared by its `inbox_qa_pack` receipt. Stage and verify a replacement first, then publish it after the current bundle has stopped. The standard Quick Start command opens the latest compatible package from that shared cache, including when invoked from a linked worktree. [Mac Quick Start](../../../apps/fleetworks-desktop/README.md#macos-quick-start)

The [offline Python fixtures](../../../scripts/test_fleetworks_native_verify.py)
cover selection/artifact-path fences, implicit debug cache reuse, bounded profiles,
runtime inventory, missing/corrupt PNG/tree, dimensions, failed renderer exits,
script final keys, stale output protection and physical target mismatches. For
packaged app launch debugging, `fleetworks_candidate.py` `build-native` / `package-native` /
`verify-native --open --diagnostic` runs the executable directly with `--diagnostic`,
initializing stderr tracing, non-secret startup preflight, and early non-zero crash
capture before handoff. Actual helper tests/rendering must be executed by the integration owner and recorded in
the active acceptance tracker (for the cutover baseline, see
[cutover acceptance](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-11-rune-macos-cutover/acceptance.md)).

## Glass Canvas target review

The approved [Glass Canvas theme](../../design/matte-canvas/theme.md),
[interaction/state contract](../../design/matte-canvas/interaction-state.md) and
[motion guide](../../design/matte-canvas/motion.md) define a **target**, not a
recorded native implementation or verification result (the `docs/design/matte-canvas/`
directory path is retained for link stability). The historical
[implementation handoff](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-16-matte-canvas/handoff.md)
maps baseline production symbols. Existing verification commands and
historical evidence above remain applicable and unchanged. Run product checks
only within the task's authorized verification scope.

Register affected production-view scenes before selecting them with the existing
helper; do not invent a scene name or infer availability from a mockup filename.
Use controlled Runtime effects for state ordering and scripts for input/scroll
behavior, then inspect captures and real temporal sequences separately.

| Target | Focused review |
| --- | --- |
| [Today and the workspace shell](../../design/product-workspace.md) | Check three bands, conditional authorized queue bar, single Host Pulse, compact Areas and named return. Inspect semantic status and opaque fallback at the same bounds. |
| [Gateway setup](native-connections.md#pairing-and-keychain-agreed-target) | Preserve approval, credential and focus boundaries. Inspect the attached Settings sheet and read **Not requested** before submission. Restrict fractured material to eligible committing actions. |
| [Jobs and Logs](../../design/matte-canvas/mockups/03-jobs-logs.png) | Continuous scrolling replaces Previous/Next/page numbers without changing opaque cursor/authorization contracts. Verify stable row identity, anchor/focus/selection, boundary loading/retry, finite cache behavior and no extra log toolbar. |
| Backend chooser → setup → service loading/live state | Complete fractured crescent + molten-core logo materials (no orbit triangles) and two keyboard-usable choices from the first frame. Check the three-second orbit for clearance, settled and reduced-motion poses, Back focus without replay, explicit Start and Connect, and the shared deep-space Glass Canvas throughout. |

Exercise native **640×480 and 1600×900 at 1×/2×**, both default Glass Canvas and
opaque `ViewPreferences::matte()` fallback states, plus the affected measured
breakpoints and actual production Linux preferences. Reduced motion must retain
the same static geometry. Inspect functional focus and error affordances
independently of glass blur and liquid-metal rim highlights. Compare the whole
flow at the same exposure and size; approved mockups are design references,
never substitute Runtime PNGs.

Required temporal cases are initial load → data/verified empty; repeated unchanged
refresh; empty log success → several empty follows; readiness refresh failure →
retry → recovery; late obsolete query/scope/generation replies; mutation acceptance
versus completion; and active interruption versus terminal completion. Headings,
connection health and retained content must not be remounted or renamed per poll.
Skeletons retain a steady base with a translated cool sheen; completion/error must
not wait for an animation or cosmetic timer.

For continuous lists, drive repeated boundary events, duplicate/repeated/empty
cursors, tail failures and local retries, then invalidate scope during an in-flight
read. Assert one admitted read per query/cursor, deduplicated rows, no-progress
pause, honest end-versus-bound state and no all-backend fallback. Insert, prepend
and evict while the reader is scrolled away or a row is focused/expanded: preserve
the row/pixel anchor, and resume log live-edge following only when the reader
returns. Record chosen cache/overscan caps and observed memory, rather than calling
unbounded accumulation continuous scrolling.

Keep separate evidence for documentation review, unit/Runtime assertions,
capture generation, actual visual/temporal inspection and installed-app behavior.
Static screenshots alone cannot prove absence of flicker or scroll jumps. This
target-review addition records no new product test, capture or GUI pass.

## Dispatchable UI visual review

Use the merged revision’s Linux and Mac artifacts for Nightly native review. For additional native or Web capture, dispatch
[`ui-visual-review.yml`](../../../.github/workflows/ui-visual-review.yml) with the
open PR number, full head SHA and the smallest affected capture selection. The
workflow checks out the exact revision, generates Rune/Playwright images, retains
the full evidence artifact and attaches selected PNGs inline to a PR comment. The
comment states the source SHA and selected scenes. Inspect the images and record
that visual review separately from successful generation. Link curated comment
attachments from the affected design docs, or supply `release_tag` for an existing
trusted Release whose commit is the same SHA; the workflow can attach its image
bundle there. A workflow artifact alone expires and is not a GitHub Release asset.

GitHub accepts a manual dispatch once the workflow is present on the default
branch (`main`). The workflow also loads its trusted review helper from that
branch. Until both reach `main`, inspect the exact-head CI artifacts and attach
selected PNGs to the pull request with `gh pr comment --attach`.
[GitHub manual dispatch requirements](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_dispatch)

```sh
UI_PR_NUMBER=67
UI_HEAD_SHA="$(git rev-parse HEAD)"
UI_BRANCH="$(git branch --show-current)"
gh workflow run ui-visual-review.yml -R xxxcess/argos-osint --ref "$UI_BRANCH" \
  -f pr="$UI_PR_NUMBER" -f head="$UI_HEAD_SHA" -f scope=native \
  -f native_scenes=registration-ready -f native_script=settings
```

Use `scope=web -f web_surface=bulletin` for a web-only change, choosing
`brief`, `topology`, `actors` or `all` only when affected. `scope=both` runs both
paths. Native scene names are comma-separated; `native_script=none` is the default.
Keep the PR open through capture and comment publication. Inspect the exact run
and record the visual verdict.
