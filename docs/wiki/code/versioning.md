# Versioning, commits and releases

[Code route](index.md) · [Wiki](../../index.md)

Fleetworks uses [Semantic Versioning 2.0.0](https://semver.org/) and
[Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/).
One version covers the main Rust workspace, including the native macOS app, Linux service host, private search and shared crates. Each member
inherits `workspace.package.version` from `Cargo.toml` with
`version.workspace = true`.
Database schema numbers and provider/API/model versions are separate contracts.

`Cargo.toml`, local-package entries in `Cargo.lock`, `version.txt` and the retained
`.release-please-manifest.json` agree on the source baseline. Published artifact
versions are calculated separately from reachable commits and release tags.
`release-please-config.json` retains the historical bootstrap boundary; the old
automatic Release Please workflow is retired. Do not move that boundary to hide
unreleased work or rewrite shipped tags.


## Venture Nightly product, build and installer identities

Each platform bootstrap release publishes an immutable `versions.json` alongside
`suite.json` and the installer. The native packaging receipt pins its digest.
The same product rows are embedded before packaging in Venture/Workstation and
in each companion archive under `Contents/Resources/versions.json` (macOS) or
`share/fleetworks/versions.json` (Linux).

| Identity | Meaning | When it changes |
| --- | --- | --- |
| Product version (`1.0.0+product.<digest>`) | Shared source SemVer baseline plus a product-specific hash of owned committed runtime source paths, modes and blob IDs | Owned runtime sources or source baseline change |
| Build version (`b1.<digest>`) | Target-specific hash of the existing Nightly component input fingerprints | Target or relevant build inputs change |
| Installer version (`1.0.1-nightly.N.g<full SHA>`) | Existing package identity and updater ordering contract | New installer release |

The product ownership policy is in `scripts/fleetworks_nightly_versions.py`.
Venture owns launcher and update code; Workstation owns its desktop feature
surfaces, embedded services and assistant; BBK and Vigil own their standalone
source and dedicated engine/runtime crates. Shared IPC, UI, dependency and
packaging changes can change build identity without changing product identity.
A product hash change identifies owned source changes, not necessarily a visible
feature or release qualification. Hashes are equality identifiers, not ordered
SemVer counters; reverting owned sources can restore a prior hash. Build hashes
identify inputs, not byte-for-byte binary output. Producer source, workflow run
and attempt are recorded separately to distinguish recompiled and reused components.
Venture and Workstation share a desktop executable; Workstation's build also
includes the Embedded and Assistant inputs.

Existing package versions, signed update catalog, Noziro suite schema and
initial-install flow remain unchanged. A legacy release without this metadata
has unknown product/build identities. Device reports can join a verified release
using the installed exact package version and target; never infer a product
identity just from a Nightly number.

## Commit and PR convention

Use `<type>(optional-scope)!: description`, omitting `!` for compatible changes.
Types and scopes are lowercase. Prefer a short behavior-focused subject; use a
body to explain the problem, resulting behavior, validation and material limits.
Suggested scopes include `native`, `recon`, `intel`, `atlas`, `brain`, `osint`,
`models`, `profile`, `store`, `providers`, `api`, `opencode`, `release`, `deps`
and `graph`. Comma-separated scopes are supported when one coherent change
crosses surfaces. Scopes describe the change; they do not select a crate version.

| Change | Type | Release impact |
| --- | --- | --- |
| New user or library capability | `feat` | Minor |
| Correct existing behavior, including security/dependency fixes | `fix` | Patch |
| Improve runtime or workflow efficiency | `perf` | Patch |
| Internal restructuring without behavior change | `refactor` | None by itself |
| Documentation, tests, build, CI, maintenance, formatting | `docs`, `test`, `build`, `ci`, `chore`, `style` | None by itself |
| Revert housekeeping | `revert` | None by itself; use `fix` when restoring user behavior |
| Incompatible public change, with any type | `!` and `BREAKING CHANGE:` | Minor during 0.x, major from 1.0.0 |

Before 1.0.0, compatible features still bump minor and compatible fixes bump
patch: 0.1.0 → 0.2.0 for a feature or breaking change, 0.1.0 → 0.1.1 for a fix.
From 1.0.0, features bump minor and breaking changes bump major. The highest
impact across unreleased changes wins. Maintenance commits join the next release
without causing one themselves; release notes emphasize features, fixes,
performance and compatibility changes.

Public compatibility includes supported backend/admin commands and machine-readable output,
core library APIs, persisted configuration/portable import formats, user data
readability and documented workflows. An additive database migration that
preserves existing data is normally compatible; a schema counter increment is
not automatically a breaking change. Native/browser layout refinements are normally fixes
or features; removal of a documented workflow needs compatibility assessment.
Never use `chore` to conceal user-facing fixes or breaking changes.

```text
fix(recon): preserve paused transcript position during updates

Keep the retained history anchor when incoming synthesis adds content.
Validated with the transcript follow/history regression tests.
```

```text
feat(api)!: replace the legacy export payload

BREAKING CHANGE: Export now emits the portable configuration schema.
Consumers must migrate their parser to the documented fields before upgrading.
```

This repo requires a nonempty `BREAKING CHANGE:` footer for `!` subjects,
including PR titles; `BREAKING-CHANGE:` is also supported. Footer-only breaking
changes are recognized, but agents should include `!` to make them visible.
Keep the footer in the final squash commit body. `Release-As: X.Y.Z` is reserved
for an explicitly requested maintainer release operation, such as promotion to
1.0.0; agents do not invent an override or bump every commit's version.

## Agent commit tasks

Read this policy when asked to commit, prepare a PR or change release files.
Inspect `git status` and the current staged diff, preserve unrelated/pre-staged
work, and stage exact task files or hunks. Inspect the entire staged diff before
committing. Do not use `git add .` for a dirty shared workspace. Stage only the
relevant portions of mixed files; leave unrelated generated graphs/evidence out.
An editor reports compatibility impact to its parent; the parent owns commits.

Classify planning artifacts using [planning-artifacts.md](planning-artifacts.md).
Include relevant maintained shared docs and curated durable deliverables; keep session
working memory, generated evidence and host selectors local. Do not force-add
ignored files or stage the whole `.planning/` directory.

Use a task-owned scratch message file with actual newlines, then run:

```sh
node scripts/release_check.mjs message --file .agent-scratch/<task>/commit.txt
node scripts/release_check.mjs versions
git diff --cached --check
git commit --file .agent-scratch/<task>/commit.txt
```

Node 20+ is required; the checker has no npm dependencies. It checks commit
syntax, breaking footers and synchronized versions, and reports release impact.
It does not decide whether a change really breaks compatibility or replace the
Rust fmt → Clippy → test gate, scoped native/browser review or other relevant checks. Agents
record actual validation in the commit body and report the SHA. Existing task
authorization governs commits, pushes, merges and releases. The read-only
OpenCode `architect` agent prepares messages/impact only; it does not stage or commit.

OpenCode `coder` and `architect` can load `argos-commit`; `/ecc-commit` routes to it.
`argos-plan`, `argos-implement`, editors and reviewers carry the same policy.
Never manually edit release versions/changelog for an ordinary feature/fix.
Artifact CI calculates versions without editing those source files. Explicit
maintainer baseline/repair tasks may update them together and must pass the checker.

## Release automation

[CI event and scope map](ci.md) · [Native checks and publication](../../diagrams/native-release.html)

| Landing branch | Artifact channel | Version shape |
| --- | --- | --- |
| `nightly` | `nightly` | `X.Y.Z-nightly.<commit-count>.g<full-sha>` |
| `dev` | `dev` | `X.Y.Z-dev.<commit-count>.g<full-sha>` |
| `main` | `stable` | `X.Y.Z` |

The [release planner](../../../scripts/fleetworks_release.py) runs without network
writes. It takes an exact source/scope plan, finds reachable published ancestors,
and applies the highest Conventional Commit impact since those releases.
Production uses stable history. Prereleases cannot hide unreleased changes on
`main`. A new production build advances at least one patch when the previous
release already used that version. Retries preserve the exact revision’s tag.

Releases on `dev` and `main` use GitHub-hosted runners and build release
images with Docker Buildx. Image staging and publication require owner approval
through `fleetworks-stable-release`. Nightly prereleases use `fleetworks-release-images`.

For an explicit desktop-only release, put `Release-Components: native` and the
matching `Release-As: X.Y.Z` on the trusted release source commit. Publication
requires the native packages and their normal verification checks. The verified
Assistant worker ships inside each package. Pending changes for other components
remain eligible for a later release.

Historical untyped feature commits conservatively contribute patch impact and
are reported as `untyped_commits`; they are not silently discarded. Recorded PR
titles and breaking footers in actual merge commits retain their impact. New
malformed breaking commits still fail policy. The PR title/body gate and
integration first-parent landing checks permit feature WIP without requiring
history rewrites.

Every release inventory records the full source SHA. Maintenance-only changes
can rebuild an affected component with the same base SemVer and a distinct build
identity. The workspace baseline remains a floor; source version files and
changelog are not rewritten on every build.

### Artifact and channel identities

| Output | Identity / ownership |
| --- | --- |
| Immutable GitHub Release tag | `v<artifact-version>` using the table above. Never repoint published tags. |
| Native app | Versioned ZIPs for both supported Mac targets and a versioned tarball for Linux x86_64, each with a SHA256 and source/bundle manifest |
| Immutable GHCR image & archive | `ghcr.io/<owner>/fleetworks-<role>:<artifact-version>` verified AMD64/ARM64 index, plus `fleetworks-images-linux-{amd64,arm64}.tar.gz` and `.sha256` |
| Atlas BERT worker bundle | `atlas-bert-linux-{amd64,arm64}.tar.gz`, `.sha256` and `atlas-bert-evidence-{amd64,arm64}.json` when selected |
| Channel aliases | Git refs `nightly` / `dev` / `stable` and corresponding image aliases; advance only after artifact verification |
| Release inventory | `release.json` and per-architecture image identity/digest records; exact source, version and selected components |

Runtime, SurrealDB, private search and Web are the only production image targets.
API, control, Jobs, tools, NLP/classifier and worker roles share the runtime image.
No terminal executable or Venture image is released.
Verified Rust-BERT Linux worker bundles and exported image archives are attached to the GitHub Release when selected.

### Scope, publication and retries

```mermaid
flowchart LR
  A[Nightly PR creation / update] --> B[Policy and all selected non-native checks]
  B --> C[Merge into nightly]
  C --> I[Verify merged packages before promotion]
  I --> J[Merge verified revision into dev]
  C --> D[Recover unpublished source scope]
  J --> D
  D --> E[Checks + native app verification]
  E --> F[Build / smoke selected images]
  F --> G[Verify versioned assets + digests]
  G --> H[Publish release and advance channel]
```

Publication scope includes every changed component since the last reachable
published artifact, even when a pending workflow was replaced or an earlier
build failed. The first publication covers all production targets. Later
native-only or web-only changes leave unrelated images alone; every branch push,
including a documentation-only change, builds all three native packages.

Scoped checks gate entry to `nightly`. Post-merge native and scoped checks for the selected
revision gate promotion to `dev`. Trusted integration pushes publish only after
their selected checks pass. [Nightly merge and dev promotion](ci.md#nightly-merge-and-dev-promotion)

Native release packaging receives the
calculated `--version`, so app metadata, its manifest and archive agree without
editing Cargo source versions. Linux jobs smoke exact loaded image IDs, verify
pushed per-architecture digests and verify their combined index before promotion.

Retries preserve already published source/version identities and original assets.
A changed source, incomplete architecture set, mismatched digest or failed
publication cannot pass **Fleetworks required**. A release/build failure needs its
original diagnostic and affected retry; do not move immutable tags or reset the
version baseline as a workaround.

## Release candidates

The previous candidate workflows and their duplicate image-tar builds are
retired. Use exact-revision verification dispatches without publication:

```sh
python3 scripts/fleetworks_verify.py dispatch full --ref <published-branch>
python3 scripts/fleetworks_verify.py dispatch pr --ref <published-branch> --base <full-base-sha>
```

Local app review still uses `scripts/fleetworks_candidate.py build-native` and
`verify-native`. `--archive` produces an optional local ZIP; `--version` requires
an explicit valid artifact SemVer and must also be supplied when verifying that
archive. The image candidate module remains a shared native-daemon/image-ID
helper and optional manual export tool, not an automatic CI archive lane.

Published app archives are unsigned. Signing/notarization, installed GUI/input/
accessibility and minimum-OS testing remain separate evidence. A configured
workflow does not prove that its hosted builds or publication passed.

## GitHub repository setup

1. Protect `dev`, `nightly` and `main` with reviews, **Fleetworks required** and
   **Conventional commits and shared version**. The files do not change external
   branch rules or remove old required-check names from existing rulesets.
2. Use Conventional Commit PR titles and retain breaking footers in squash or
   recorded merge messages. Squash and normal PR merges are supported; direct
   integration commits must satisfy landing policy.
3. Allow the workflow's `GITHUB_TOKEN` to publish repository release assets and
   GHCR packages. Only trusted publisher jobs request writes; PR jobs stay
   read-only. No Release Please App/PAT or bot-created release PR is required.
4. Keep source/version tags protected and immutable. Permit the workflow-owned
   channel refs to advance. Existing package ownership or organization policies
   may require granting this repository Actions access to its GHCR packages.
5. After landing, inspect the exact revision's required checks, Release assets,
   all three native target records and multiarchitecture registry digests.
   Missing or pending hosted evidence stays unverified.

An explicit promotion to `1.0.0` remains a maintainer decision after assessing
API, configuration and persisted-data guarantees. Do not invent `Release-As` or
retroactively tag a baseline during ordinary feature work.

### Venture download refresh

Each successful platform publisher on a push to `nightly` requests a fresh verification
in [Noziro](https://github.com/xxxcess/noziro/actions/workflows/distribute.yml).
The refresh runs separately so that the verifier can see a completed publisher.
It does not wait for other platforms or supply download URLs.

Set the Actions secret `NOZIRO_DISPATCH_TOKEN` in `xxxcess/argos-osint` to a
fine-grained token limited to `xxxcess/noziro` with Actions read and write access.
Rotate it before expiry. The built-in workflow token is repository-scoped.
A missing or expired token leaves an error annotation on the refresh job.
To recover, run **Fleetworks distribution** on Noziro master with redeploy disabled.
The scheduled watcher remains a fallback.
