# CI workflows

[Code route](index.md) · [Contributing](contributing.md) · [Versioning](versioning.md)

The [Fleetworks workflow](../../../.github/workflows/fleetworks.yml) selects checks, calls GSD Nightly Core and UI, and gates publication. Feature and fix PRs into `dev`, `nightly` or `main` run all selected non-native checks together on creation and every pushed update. Automatic PR verification excludes Linux and macOS app builds. Pushes to `nightly`, `dev` and `main` build Linux x86_64, Intel Mac and Apple Silicon packages. A new Nightly push cancels the older Nightly run, including its other checks. Verify only the current Nightly tip and never retry superseded runs. Nightly and Dev prereleases use `vX.Y.Z-nightly.N.gSHA` and `vX.Y.Z-dev.N.gSHA`. Production on `main` uses `vX.Y.Z`. [Artifact identities](versioning.md#artifact-and-channel-identities)

[![Events, selected checks and channel publication](../../diagrams/ci-scopes.svg)](../../diagrams/ci-scopes.html)

| Event | Checks | Output |
| --- | --- | --- |
| PR opened, synchronized, marked ready or reopened into `dev`, `nightly`, `main` or a stacked parent branch | Policy and selected backend, Embedded, classifier, Web and image checks | Scoped test and image evidence |
| Push to `nightly` or `dev` | All native apps plus selected component and artifact checks | Versioned prerelease on the matching branch channel |
| Push to `main` | All native apps plus selected component and artifact checks | Version-only production release on `stable` |
| Manual Fleetworks dispatch | Full or exact-base scoped checks | Evidence only; no channel publication |
| Direct embedded / mutation dispatch | Explicit compatibility / diagnostic matrix | Diagnostic evidence only |

For a same-repository stacked PR, the base branch must be the exact head of an open or merged parent PR. Opening, reopening, marking ready, changing the base branch or pushing to the child starts the same scoped review. Title and description edits leave the scoped review running. Same-repository PRs targeting other bases use GitHub Buildx for selected images without Depot credentials. Publication stays restricted to integration pushes. If the parent advances, sync it into the child and push to refresh the gate.

PR synchronization covers each feature or fix push. Commit-policy title/body edits and path-scoped dataset integrity retain their own triggers. No independent scheduled full rebuild, retired terminal build, duplicate candidate workflow or automatic Release Please PR remains.

## `fleetworks.yml` — scoped branch checks

The [shared planner](../../../scripts/fleetworks_verify.py) compares PR merge bases or push revisions; pull requests run the planner from the trusted base revision (or fall back directly to the full matrix when the base lacks the planner). Pure web UI changes select web checks and its image immediately. PR checks exclude native apps even when a full comparison is needed. Core storage paths and the actor-catalog parser (`crates/argos-osint-core/src/actor_catalog*`) also select storage, because the embedded storage lane is the one that runs every `argos-osint-core` unit test. The API crate (`crates/argos-osint-api/`), the service-host integration tests (`services/api-host/tests/`) and the service-host modules built only with `embedded` (`inbox_qa_service.rs`, `local_ipc.rs`, `qa_model_assets.rs`, `qa_worker.rs`, `workstation_context.rs`) select storage for the same reason: their tests run only in that lane. Shared Rust contracts select backend checks in PRs and native checks on branch pushes. Known workflow and planner paths select their owning checks for the current stage. Unknown inputs or unavailable comparisons widen the selection. Documentation alone selects repository policy checks (`scripts/fleetworks_doc_links.py`, `scripts/release_check.mjs`, `.opencode/tests/*.test.mjs`, `.github/scripts/test_*.py` and `scripts/test_fleetworks_*.py`). Standard manual dispatch accepts `mode` (`full` or `pr`), `base`, `head` and `components` (`auto`, `native`, `macos`, `backend`, `intel-web`, `all`). Scoped `pr` dispatches require an exact `base` SHA. Explicit component dispatches require an exact `head` SHA.

For trusted publication, the [release planner](../../../scripts/fleetworks_release.py) widens the same check/build plan to include changes since the last reachable published artifact. The first publication covers every production target. This prevents a replaced pending run or earlier failure from losing an unpublished component. Checks and publication consume this one authoritative plan.

| Selected scope | Required evidence |
| --- | --- |
| Rune native | On integration pushes or explicit manual previews, run scoped units, real-view Runtime PNG/tree/input fixtures, packaging and verification. |
| Backend | Native AMD64 and ARM64. Service build/units, isolated pinned datastore, bootstrap/network roles and selected storage and queue recovery contracts |
| Embedded storage | Native AMD64 and ARM64. Applies to selected storage and compatibility changes |
| Images / Compose | Selected backend and Web images on AMD64 and ARM64 with applicable Compose checks. Tests use exact loaded image IDs and an isolated deployment |
| React Native Web | Locked dependencies, types, Hooks/compiler lint, units, Next build guard, live relay and Chromium contracts, with the development profile when selected |
| Rust-BERT | Native AMD64 and ARM64. Debian bookworm build, pinned real checkpoint inference and extracted bundle checks |

The scope job classifies the target before checking out code. A stacked PR must match the parent head SHA in the same repository. A failed parent lookup fails planning. On PRs the `source_checks` job reports **Fleetworks required** directly and records the event base SHA. This saves two runner allocations per review. On integration pushes the same job reports `Fleetworks source checks`. It rejects failed planning, missing/failed/cancelled selected Linux and Web jobs and unexpected skips. **Fleetworks required** covers policy and every selected PR check in one run. Integration pushes independently verify all three native packages. Trusted image staging (`release_images` or `release_images_nightly` in [fleetworks.yml](../../../.github/workflows/fleetworks.yml) via [release_images.py](../../../.github/scripts/release_images.py)) then builds, smokes, pushes exact digests and exports `fleetworks-images-linux-{amd64,arm64}.tar.gz` archives once. `prepublish` gates trusted publication (`publish` via [publish_release.py](../../../.github/scripts/publish_release.py)), which attaches selected macOS app ZIPs, Linux image archives, Atlas BERT Linux worker bundles and `release.json`, and final **Fleetworks required** requires every selected check and publication step to succeed. An unselected lane must skip intentionally.

```sh
base="$(git rev-parse HEAD^)"
python3 scripts/fleetworks_verify.py plan --base "$base" --head "$(git rev-parse HEAD)"
python3 scripts/fleetworks_verify.py local --base "$base"
```

`--event pull_request` compares the merge base. `--json-output <file>` retains source/scope identity. Local mode includes working-tree changes. Manual hosted checks require a pushed exact revision:

```sh
python3 scripts/fleetworks_verify.py dispatch pr --ref <branch> --base <full-base-sha>
python3 scripts/fleetworks_verify.py dispatch full --ref <branch>
```

### Mac packages and manual previews

Every integration push builds both Mac architectures alongside Linux. Each Mac package uses its own verified Assistant pack. The jobs run scoped units, production-view fixtures, package verification and HTTP/IPC parity. Selected Inbox Assistant changes also run the packaged offline smoke.

A manual preview is independent of PR verification. Verify the actual merged revision before promotion.

Mac debug unit tests, Rune fixtures, packaging and HTTP/IPC parity use Cargo's implicit host target after the runner architecture is verified. They share the compatible debug graph in `target/agents`. Both architectures allow up to 180 minutes for debug and release app jobs. The packaging command also lets each Cargo invocation run for up to 180 minutes within the overall job deadline. Preview packages use the shared debug graph with debug info disabled. Trusted releases use Cargo's release profile.

The embedded matrix runs the workspace tests and the required storage pass separately. Before the storage pass it compares both locked Cargo graphs and checks whether the three workspace crates read the default feature marker. Matching graphs let Cargo reuse compiled tests. Any mismatch or failed probe keeps the original default build. Both paths require real storage and retain every selected test target.

The [BBK curriculum workflow](../../../.github/workflows/bbk-curriculum.yml) builds the release trainer in each of its three parallel training jobs. The learning comparison and three architecture trials reuse the Classic control trainer in the same run. The architecture job installs PyTorch once and runs seeds 42, 43 and 44 in separate processes on one runner. It uploads each successful trial separately and computes the summary locally only after all three succeed. This removes three runner allocations and the summary download. Each consumer checks the checkout, source revision and executable checksum before restoring execute permission. A missing or mismatched artifact fails the job. The checksum detects corruption. It does not establish independent model qualification.

Embedded and server checks restore available Rust caches on PRs and write shared entries on integration pushes. A cache written to a PR merge ref is unavailable to sibling PRs. Limiting these writes keeps the shared cache budget available for reusable dependencies. The BBK and dataset training workflows have no push trigger, so only direct integration PRs and manual runs can save their caches. All three curriculum jobs restore matching dependencies. Only Classic control saves the shared training key on an eligible run. A new BBK PR revision supersedes the older run for that same PR.

Mac jobs restore compatible Rust caches from eligible base or default branches. Integration pushes save shared dependency caches. Manual previews restore eligible caches. [GitHub Actions cache access](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#restrictions-for-accessing-a-cache)

Use a standard dispatch with `components=macos` as a scoped fallback when you need a fresh exact-head Mac preview. This dispatch runs both architectures and their normal app checks and production-view fixtures.

Dispatch the candidate branch with its exact head, or dispatch a branch that contains the preview workflow and identify the open, same-repository Nightly PR with `pr`. For cross-branch previews, choose a workflow branch that uses the candidate's Mac packaging contract. A source revision that requires a verified Assistant pack needs a workflow branch whose Mac package job prepares and verifies that pack.

```sh
gh workflow run fleetworks.yml --ref "$workflow_branch" \
  -f stage=standard -f components=macos -f pr="$pr_number" -f head="$pr_head"
```

For a cross-branch preview, the Actions run belongs to the workflow branch. Use the package manifest and artifact digest to verify the candidate source and target. Quick Start's `--app-artifact` handle requires the Actions run and package to have the same source SHA.

## GitHub Actions and Depot build routing

The server Dockerfile and the classifier and Assistant Python jobs pull from `mirror.gcr.io` using SHA-256 image index digests. This avoids dependence on Docker Hub login availability during runner startup. The default server bases and Dockerfile frontend match the inputs from [run 49874563479](https://github.com/xxxcess/argos-osint/actions/runs/49874563479). When updating an image, verify the upstream index digest, confirm the mirror serves that digest and its Linux amd64 and arm64 manifests, and run Buildx Bake checks for both platforms. Keep all three Python jobs on the same reviewed digest.

Scoped checks for same-repository PRs into `nightly` default to Depot CI for selected Linux backend and Intel Web checks and to Depot Container Builds for selected images. Image smoke tests run on the matching GitHub-hosted Linux architecture against the exact loaded image IDs. The GitHub Actions scope and required checks bind the results to the same PR head and base.

Selected Embedded Assistant verification exercises the packaged apps after the branch push. The offline smoke checks the GPT-2 Small default, measured Thinking and Writing inputs against their independent 512-token targets and 928 Thinking / 896 Writing input ceilings on current 1,024-position checkpoints, worker reuse, cancellation and unload. The Linux pack job also runs an isolated streaming workload for FLAN-T5 Base.

The Linux x86_64 debug Assistant lane runs the workstation question benchmark with the verified pack in a loopback-only network namespace. Read `workstation-benchmark-x86_64-unknown-linux-gnu.json` in the `Fleetworks-Inbox-QA-Embedded-*` artifact for exact-revision facts, route checks, citations and timing. Use the separate native capture artifacts to review the Inbox flow at 640 × 480 and 1280 × 800. Record the package revision and capture verdict alongside the headless result. [Benchmark and visual review](../../../deploy/inbox-qa.md#workstation-question-benchmark)

The [image helper](../../../.github/scripts/release_images.py) builds and loads CI images from the [shared Bake file](../../../deploy/docker-bake.hcl). The backend closure is `runtime`, `search-index` and `surrealdb`, with `web` added when selected. A full review also verifies the preloaded development Web image when selected. The Compose profiles run with `--no-build` against the loaded image IDs, and Web-only packaging retains its standalone smoke. Both builders produce images under the same tags for smoke, digest verification and release staging.

### Switch the default provider

Nightly PRs use independent Actions repository variables to select the Linux compute provider and image builder. Review builds default to Depot. Base the duration estimate on the affected targets, build profile, cache state and comparable runs.

| Variable | Default | Choices |
| --- | --- | --- |
| `FLEETWORKS_REVIEW_PROVIDER` | `depot` | `github`, `depot` |
| `FLEETWORKS_REVIEW_IMAGE_BUILDER` | Matches the review provider | `buildx`, `depot` |

For existing installations, unset review variables inherit the previous `FLEETWORKS_FIRST_PASS_PROVIDER` and `FLEETWORKS_FIRST_PASS_IMAGE_BUILDER` settings before falling back to the defaults above. These settings select compute only.

Changing one variable takes effect in the next run of the review. Buildx keeps image builds on the GitHub runner. Depot runs the image build remotely and loads the result onto the GitHub runner for smoke tests. For example, keep the Linux checks on Depot and build its Docker images on GitHub.

```sh
gh variable set FLEETWORKS_REVIEW_IMAGE_BUILDER --repo xxxcess/argos-osint --body buildx
```

Depot CI uses Ubuntu 24.04 x86_64 and Arm64 sandboxes for the canonical Linux jobs. GitHub Actions checks out the verified base to run the credential-bearing API broker and imports evidence for the exact candidate SHA. Link the review organization through the Depot Code Access app. Set its ID as the repository variable `DEPOT_REVIEW_CI_ORG_ID` and its organization token as the Actions secret `DEPOT_REVIEW_CI_TOKEN`. Depot gives trusted jobs registry and package access across the organization. A dedicated review organization isolates that access from releases. Keep publication secrets out of review jobs. Missing access or evidence fails a selected lane. [Depot sandboxes](https://depot.dev/docs/ci/overview#depot-ci-sandboxes) · [Depot CI API](https://depot.dev/docs/api/ci/reference) · [Depot job tokens](https://depot.dev/docs/packages/authentication#use-depot-ci-and-runners)

When a failed-jobs rerun keeps the successful preparation job, the broker downloads that job's definition by artifact ID and verifies its Actions run, branch ref and source SHA. The native package records the retry attempt and the attempt that supplied its verified Assistant pack. Packaged Assistant smoke uses the stream gate from the same pack attempt. The review receipt records the Depot run and job IDs.

When a Depot lane fails, the broker verifies the run's source, selected job and current terminal attempt before requesting logs. It publishes redacted test-failure signals and up to 400 collected tail lines as a 64 KiB excerpt in the GitHub job log, summary and seven-day `Fleetworks-Depot-Failure-Log-*` artifact. Log reads are limited to 15 seconds and 12 pages of up to 512 KiB each. Source or job mismatches produce metadata-only errors. On timeout, the broker requests cancellation and reports the timeout with the run link. Failed diagnostic requests produce a warning and preserve the original lane failure. The broker uses the attempt-scoped reporter from the verified base, so a PR gets excerpts once its base contains it.

This personally owned repository uses Depot CI's Linux sandboxes and GitHub-hosted `macos-15-intel` and `macos-15` runners for Intel and Apple Silicon. Depot's GitHub Actions runners require an organization-owned repository, and its macOS offerings use Apple Silicon. [Depot runner requirements](https://depot.dev/docs/github-actions/overview) · [Depot runner types](https://depot.dev/docs/github-actions/runner-types#macos-runners)

### Standard dispatches and release builds

Set the repository variable `FLEETWORKS_CI_PROVIDER` in **Settings → Secrets and variables → Actions → Variables** or use the GitHub CLI. An unset variable selects GitHub. Start a fresh workflow after a change so its scope plan selects the intended provider.

Select Depot for standard dispatches, eligible same-repository Linux checks and Nightly release builds.

```sh
gh variable set FLEETWORKS_CI_PROVIDER --repo xxxcess/argos-osint --body depot
```

Return to GitHub-hosted builds.

```sh
gh variable set FLEETWORKS_CI_PROVIDER --repo xxxcess/argos-osint --body github
```

With `depot` selected, the Linux native job builds the verified Assistant pack on Depot before building the native package. The release package uses the release profile. Actions validates and publishes the resulting archives and evidence for the exact revision and attempt. GitHub-hosted macOS jobs verify the Intel and Apple Silicon packages. A selected Depot route fails its gate if its credentials, build or load fail. Standard manual dispatches can override the image builder with `image_builder=depot` or `image_builder=buildx`.

- **Review.** Set `DEPOT_REVIEW_PROJECT_ID` to a dedicated project with GitHub OIDC trust for this repository. Keep public fork PR access disabled. The project serves same-repository reviews targeting `nightly`, standard Nightly dispatches, exact-head Intel Web dispatches and explicit Depot dispatches. Fork PRs skip the protected image lanes. [Depot GitHub OIDC](https://depot.dev/docs/container-builds/integrations/github-actions#authentication)
- **Stable releases.** Pushes to `dev` and `main` use GitHub-hosted runners and Docker Buildx for release images. Image staging and publication use `fleetworks-stable-release`, which requires owner approval and allows deployments from `dev` and `main`. [GitHub deployment branch rules](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments#deployment-branches-and-tags)
- **Nightly releases.** Nightly image staging and publication use `fleetworks-release-images`. When Nightly uses Depot, set `DEPOT_RELEASE_PROJECT_ID` to a project distinct from the review project and store the project-scoped `DEPOT_RELEASE_TOKEN` in that environment. [Depot project tokens](https://depot.dev/docs/cli/authentication#project-tokens)

### Build one component

Use `components=intel-web` in an exact-head standard dispatch to run Intel Web checks and standalone Web image smoke on AMD64 and ARM64. It selects only the `web` image. Use `components=backend` for the Distributed runtime, search service and datastore images. Use the engine-free desktop or bundled Embedded commands for local workstation packaging. [Build artifacts by component](build-artifacts.md)

```sh
gh workflow run fleetworks.yml --ref "$review_branch" \
  -f stage=standard -f components=intel-web -f head="$review_head"
```

The hosted server check resolves the normal and build dependency graph for `argos-api-host` with `server,nlp,classifier` and default features off. It fails if the runtime can build the local search crate or Tantivy. The private search image builds the engine separately. Native package verification requires the local engine in the Embedded companion and excludes it from the desktop client. [Architecture](architecture.md#fleetworks-service-boundaries)

### Compare build times

Dispatch `image_builder=depot` and `image_builder=buildx` at the same exact head and scope. Use `components=backend` for the backend closure and `components=intel-web` for the standalone Web image. Repeat with warm builders and compare the per-architecture artifact's `timings_seconds.bake_and_load` and `timings_seconds.smoke` alongside total job duration. Record the project and cache conditions for each measurement.

```sh
gh workflow run fleetworks.yml --ref "$review_branch" \
  -f mode=full -f components=backend -f head="$review_head" -f image_builder=depot
```

## Nightly Linux native pilot on Depot

GitHub Actions runs the normal Linux debug verification as a baseline and dispatches two replays of the same native job to Depot’s Ubuntu 24.04 x86_64 runner with 8 vCPUs. Every job checks out the exact same SHA, runs the native tests and Lavapipe fixtures, verifies the package and packaged companion, and checks HTTP/IPC parity.

The Depot cold run must miss its isolated Cargo cache. It saves the registry and build graph after verification passes. The warm run must restore that exact cache and reruns the verification. The GitHub baseline uses its standard cache. Read the Actions job summary and the `Fleetworks-Linux-Desktop-Depot-Pilot-x86_64-*` artifact for the run links, phase timings, cache evidence and verified packages.

Add the Depot CI organization token to GitHub Actions as `DEPOT_LINUX_NATIVE_PILOT_TOKEN`. The Depot Code Access app must have access to the repository. The existing container-build OIDC trust covers Docker image builds. [Depot CI quickstart](https://depot.dev/docs/ci/quickstart) · [Depot authentication](https://depot.dev/docs/cli/authentication)

Run the pilot against a pushed branch and its current exact SHA:

```sh
gh workflow run fleetworks.yml --ref "$review_branch" \
  -f head="$review_head" -f depot_linux_native_pilot=true
```

Depot CI supports Linux on x86_64 and Arm64. GitHub’s macOS jobs provide real Intel and Apple Silicon package verification for a personally owned repository. [Depot CI sandbox types](https://depot.dev/docs/ci/overview#depot-ci-sandboxes) · [Depot GitHub Actions runner requirements](https://depot.dev/docs/github-actions/overview)

## Embedded desktop Docker image

A standard manual Fleetworks run with `native_embedded_image=true` builds a Linux x86_64 development image from its verified Linux app package. It uses the selected builder, verifies the loaded image with the Embedded Unix-socket smoke, and uploads `Fleetworks-Embedded-Desktop-Docker-Archive-*` with a loadable compressed image and checksum. Supply the exact commit and `components=native` or `components=all`. This optional image belongs to the development loop and does not publish to GHCR.

```sh
gh workflow run fleetworks.yml --ref "$review_branch" \
  -f mode=full -f components=native -f head="$review_head" \
  -f image_builder=buildx -f native_embedded_image=true
```

### Find the right Actions artifact

| Artifact prefix | Contents |
| --- | --- |
| `Fleetworks-Linux-Desktop-App`, `Fleetworks-macOS-Desktop-App` | Packaged desktop app and companion, manifest and checksum |
| `Fleetworks-Embedded-Desktop-Docker-Archive` | Loadable Linux x86_64 development image, with checksum |
| `Fleetworks-Docker-Smoke-and-Timings` | Compose or web smoke evidence and build/load times, labeled by builder and architecture |
| `Fleetworks-Release-Docker-Images` | Checked release image archive, checksums, and staging digests |
| `Fleetworks-Linux-Desktop-UI-Captures`, `Fleetworks-Native-UI-PNGs-and-Accessibility-Trees` | Rune screenshots and accessibility trees |
| `Fleetworks-Inbox-QA-Embedded` | Packaged companion smoke and the Linux debug workstation benchmark report |
| `Fleetworks-Intel-Web-Playwright-Reports-and-Captures` | Browser test reports and captures |
| `Fleetworks-Atlas-BERT-Worker-Bundle` | Packaged Atlas worker, model and libraries, with the runtime `evidence.json` that publication checks |

When manual previews supply verified packages, open same-repository pull requests targeting `nightly` get `linux`, `macos(Apple)`, and `macos(Intel)` as their x86_64 Linux, Apple Silicon, and Intel Mac review packages pass verification and become downloadable for the current head. Each platform updates independently. A new head clears stale package labels. The label job links to the downloads in its Actions summary.

To refresh labels for an existing Nightly PR without rebuilding, run the `Fleetworks` workflow on `nightly` with `components=review-labels`, the PR number, and its full head SHA. Set `review_labels_dry_run=true` to inspect eligible packages before updating any labels.

## Native app review evidence

[Native verification](native-verification.md) uses [fleetworks-native.yml](../../../.github/workflows/fleetworks-native.yml) on `macos-15-intel` (`x86_64-apple-darwin`) and `macos-15` (`aarch64-apple-darwin`), plus [fleetworks-native-linux.yml](../../../.github/workflows/fleetworks-native-linux.yml) (`desktop_linux`) on `ubuntu-24.04` (`x86_64-unknown-linux-gnu`), when the scope plan selects each platform. The workflows cache `target/agents` by target, toolchain, `Cargo.lock` and native/companion manifests. The native workflows run `verify-engine-free`, `cargo fmt --check`, scoped unit tests (`fleetworks-desktop`, `fleetworks-workstation`, `fleetworks-contracts`) via `scripts/agent_cargo.py`, explicit `fleetworks_verify.py native-ui --agent --require-clean` captures (using Mesa Lavapipe on Ubuntu), `scripts/fleetworks_candidate.py build-native` (bundling desktop + companion `argos-api-host`), and Docker-free `scripts/fleetworks_local_backend_smoke.py`. The Linux job includes the `backend-choice` capture and exercises Embedded IPC alongside a real HTTP gateway fixture with disposable storage. The selected backend jobs supply separate Distributed Compose and service evidence. A manual debug preview supplies app and fixture evidence. Each trusted channel build packages a release macOS ZIP / Linux `.tar.gz` with the calculated artifact version and verifies the archive's ID, SHA256, source revision, architecture, linked libraries, and local-IPC smoke on the extracted bundle. Release promotion currently attaches the macOS ZIPs while Linux candidate archives remain non-release CI artifacts (`Fleetworks-Linux-Desktop-App-*`).

[![Native checks and trusted versioned app publication](../../diagrams/native-release.svg)](../../diagrams/native-release.html)

New native bundles that include Embedded ship the checked Assistant worker and default GPT-2 Small model. Each hosted packaging lane takes the verified pack for the app's exact source revision and target, then checks the archive and worker manifest digests while bundling it. [Native app and Rune artifacts](build-artifacts.md#native-app-and-rune-evidence)

App assets are unsigned. Fixture generation and downloaded-byte verification do not establish human visual approval, installed GUI/input/accessibility, minimum-OS behavior, signing or notarization. Those remain separate evidence. Actions evidence expires; verified GitHub Release assets persist.

## `embedded.yml` — affected storage compatibility

[Embedded compatibility](../../../.github/workflows/embedded.yml) is reusable for selected Linux storage changes. It runs format, Clippy with warnings denied, workspace tests, and required in-process storage contracts via `scripts/local_matrix.sh --storage embedded`. The workspace tests check role help on the built service-host binary. CI enforces Jobs-only direct SQLite ownership and rejects LanceDB.

A scoped run names every integration target gated on `feature = "embedded"`, in `argos-osint-core`, `argos-osint-api` and `argos-api-host`, because a pull request never reaches the workspace gate. `EmbeddedTargetTests` in `scripts/test_fleetworks_verify.py` fails when a new embedded-only target is neither named in the workflow nor excused (`http_ipc_parity` runs in the native lanes; two benchmarks are `#[ignore]`d).

A direct manual dispatch retains the four-platform diagnostic, including both Macs:

```sh
gh workflow run embedded.yml --ref <branch>
```

Normal Rune lanes do not install backend engines. The [local embedded gate](contributing.md#full-local-embedded-gate--github-ci-monitoring) still applies to affected compatibility changes.

## `intel-web.yml` — local web client checks

The reusable [web workflow](../../../.github/workflows/intel-web.yml) gets the exact event revision. Node comes from `.node-version`; pnpm is pinned by `package.json`. It has no duplicate automatic branch trigger. Direct dispatch remains available.

Units and browser checks retain permission, reconnect, responsive-layout and React Compiler contracts. Screenshots are inspected evidence, not permission to relax pixel thresholds. Keep production and development results distinct. For local builds/browser checks, set `ARGOS_WEB_TEST_DEV=1` to preserve the user's `.next` output and locks. [Browser workflow](react-ui-testing.md)

## `atlas-bert.yml` — classifier worker checks

The [BERT workflow](../../../.github/workflows/atlas-bert.yml) runs only for affected classifier inputs or explicit full selection. Both physical Linux architectures use `python:3.11-bookworm`, matching deployment ABI. It configures the exact checkout's Git ownership before source checks, then verifies pinned Torch/checkpoint dependencies and real inference from the extracted worker bundle. An explicit exact-head `standard` PR dispatch with `components=backend` also runs the AMD64 classifier candidate proof. Native app checks are separate. [Classifier boundary and commands](classifier.md)

## Release, policy and diagnostics

| Workflow | Responsibility |
| --- | --- |
| [fleetworks-native.yml](../../../.github/workflows/fleetworks-native.yml) | Reusable two-target native `package` + `verify` checks and trusted versioned app packaging |
| [ui-visual-review.yml](../../../.github/workflows/ui-visual-review.yml) | Dispatchable PR visual evidence capture and inline PR comment attachment via [ui_visual_review.py](../../../.github/scripts/ui_visual_review.py) |
| [commit-policy.yml](../../../.github/workflows/commit-policy.yml) | **Conventional commits and shared version** checks for PR title/body and integration landing policy; publication also runs policy inside its own dependency chain |
| [datasets.yml](../../../.github/workflows/datasets.yml) | Path-scoped (`datasets/**`, `.gitattributes`) LFS pointer and full object integrity checks, never database seeding |
| [mutation.yml](../../../.github/workflows/mutation.yml) | Explicit hosted Linux diagnostic (`ubuntu-24.04`); local agents do not run mutation tests |
| [fleetworks-depot-review.yml](../../../.github/workflows/fleetworks-depot-review.yml) | Reusable Depot review broker. Stages exact-revision Linux jobs, runs them on Depot and verifies the reported results and artifacts |
| [fleetworks-native-linux-route.yml](../../../.github/workflows/fleetworks-native-linux-route.yml) | Reusable Linux native build and verification for an exact head; builds the verified Assistant pack and can capture UI evidence and release assets |
| [fleetworks-native-linux-depot-pilot.yml](../../../.github/workflows/fleetworks-native-linux-depot-pilot.yml) | Reusable Linux native Depot pilot for an exact head; checks the pilot revision and builds the verified Assistant pack for the build-time comparison |
| [fleetworks-inbox-qa-pack.yml](../../../.github/workflows/fleetworks-inbox-qa-pack.yml) | Reusable exact-head Inbox QA pack build for one target and runner (Debian bookworm CPU worker on Linux) |
| [fleetworks-inbox-qa-smoke.yml](../../../.github/workflows/fleetworks-inbox-qa-smoke.yml) | Reusable offline Inbox QA check of the packaged Embedded app for one target and runner |
| [fleetworks-inbox-qa-evaluation.yml](../../../.github/workflows/fleetworks-inbox-qa-evaluation.yml) | Reusable comparison of the pinned Inbox reply candidates (`flan-t5-small`, `flan-t5-base`) on Linux x86_64 |

Policy/helper tests run in the lightweight scope job. The backend resolves `ARGOS_SURREAL_BIN` and required server mode **before API unit tests**; passing checks without a configured datastore cannot replace storage evidence. Container Rust builds use the installed Git CLI for pinned Git dependencies; a source fetch is distinct from compiling the Rune UI or C++ storage engine.

Only trusted integration pushes get publication writes, with packages permissions confined to image staging/promotion and contents writes confined to the publisher. All selected artifacts must verify before channel aliases move. Retries preserve existing immutable assets. [Artifact identities, channels and recovery](versioning.md#release-automation)

## Timing reports

The [readiness workflow](../../../.github/workflows/readiness.yml) checks the two scheduler
comparisons and saved-source timings in the readiness kit. It recomputes each p95
and checks sample counts, paired revisions and recorded outcomes. These three
JSON files alone select no application builds. A mixed change still selects
all checks for the changed code. Unrecognized inputs retain full verification.
Checking the arithmetic gives no release credit.

## Nightly gsd order

Orchestrate affected checks, tests, builds, smoke runs and captures through GitHub Actions using the [review provider settings](#switch-the-default-provider). Reuse exact-head artifacts for review. Use a scoped dispatch when the normal jobs lack a required capture. Keep local execution for authorized host-specific evidence that hosted runners cannot supply. [GSD verification policy](../../../.agents/skills/gsd/SKILL.md#github-ci-first)

[Fleetworks](../../../.github/workflows/fleetworks.yml) starts each selected Core and UI lane directly after scope planning. The required gate reads each job result directly, including the selected GitHub or Depot provider. This avoids a separate runner queue for each result collector. The [backend suite](../../../.github/workflows/gsd-nightly-core.yml) owns the GitHub server matrix. Linux package checks can start as soon as the selected native build succeeds, independently of web tests.

| Changed scope | Core | UI |
| --- | --- | --- |
| Backend, storage, queue, or classifier implementation | Affected backend checks and post-merge companion parity | |
| Rune views, theme, or accessibility | | Inspect Linux and both Mac apps on the merged revision |
| React Native Web presentation | | Web build, browser checks and visual review during PR review |
| Shared Rust API contracts or mixed logic and UI | Affected backend checks | Affected native or Web checks |
| Documentation only | | |

The trusted push verifies the Linux native package, smoke, parity and UI captures. Image and Compose checks use one shared matrix so both workflows can rely on the same verified images. The [GSD poll report](../../../.agents/skills/gsd/scripts/gsd_poll.py) tracks Core and UI outcomes alongside the required gate. Record performance, scalability, and security evidence by track and exact revision. Use comparable measurements or focused contract evidence and label unmeasured gains. [KPI evidence](../../../.agents/skills/gsd/SKILL.md#kpi-evidence)

The GSD agent tracks operate on open PRs targeting `nightly`. UI reviews the generated views and posts or updates a consolidated feedback comment. Core reviews unresolved threads from all authors and replies within the operator’s authorization. It independently verifies fixes and rechecks the authorized PR head before pushing. GitHub repository permissions establish who can give task direction within the authorized scope. Fork pushes require operator authorization for the exact ref and independently verified push access. [Review authority](../../../.agents/skills/gsd/SKILL.md#review-authority) The reusable CI workflows produce the artifacts and checks for those reviews. [Track responsibilities](../../../.agents/skills/gsd/SKILL.md#nightly-workflow-canonical)

UI review requires tool-generated images of the actual affected UI states. Use Rune Runtime PNGs and accessibility trees for native views and Playwright screenshots of the built React Native Web app. Select the affected scene, interaction, and viewport. Open the images and record the exact SHA, platform or viewport, state, and artifact link. Use the normal exact-head CI artifacts when they cover the affected states. Generate targeted captures with the same tools when coverage is missing. A visual verdict stays pending until the images are available and inspected. Live app checks supply separate evidence. [Capture tools and artifacts](native-verification.md#dispatchable-ui-visual-review)

1. Push a focused change. The planner uses the PR merge-base diff to start all selected non-native checks together, including affected AMD64, ARM64, Web and image jobs.
2. Review the change and resolve blocking findings. Request a manual preview only when pre-merge visual evidence is needed.
3. Confirm **Fleetworks required** is green for the current head and base. Track results in the [GSD workflow](../../../.agents/skills/gsd/SKILL.md#nightly-workflow-canonical).

## Nightly merge and dev promotion

1. **Merge to `nightly`.** With authorization, merge proactively after selected non-native checks, required checks and reviews pass. Confirm the **Fleetworks required** base SHA, current head, dependency order and absence of blocking findings or holds. Pin the merge to the verified head. Never bypass a pending required gate, including one from an older workflow.
2. **Verify the revision going to `dev`.** Record the Nightly merge SHA and follow its trusted push run. Confirm that successful jobs cover all selected native and non-native checks for the changes being promoted, including any earlier Nightly merges in the promotion. Use an exact-revision scoped dispatch against the current `dev` base for missing coverage. Record run links, intentional scope skips and review of [native packages and Rune evidence](#native-app-review-evidence) on all three platforms and applicable Web review. A failed or pending check keeps promotion pending.
3. **Promote by PR to `dev`.** Pin the promotion to the verified Nightly SHA. If changes on `dev` alter the resulting tree, verify the combined candidate. Before merging, confirm all applicable scoped checks and required PR checks have passed for the candidate and current base, and that required review and owner holds are resolved. Recheck the head and base and use an expected-head merge. The resulting `dev` push verifies publication independently.

For missing coverage, use a scoped standard dispatch on the pinned candidate branch. Set the image builder explicitly so affected image checks run from that branch.

```sh
gh workflow run fleetworks.yml --ref "<candidate-branch>" \
  -f stage=standard -f mode=pr -f base="<dev-base-sha>" -f head="<candidate-sha>" \
  -f image_builder="<depot-or-buildx>"
```

## Local verification before CI

Follow the [scope/freeze policy](agent-workflow.md#scope-and-finish-line). Use one build owner, the reusable debug graph and only affected checks. Source, fixture, downloaded-artifact and real deployment results prove different things; report skips and blockers explicitly.

```sh
python3 deploy/verify.py --name fresh-review --platform linux/amd64 --web --atlas --source-journey
```

This authorized smoke owns a fresh project and synthetic data. `--no-build --image-ids <file>` verifies preloaded images without building/pulling. It never owns the user's running stack. No workflow dispatch or release is implied merely by editing documentation.
