# Fleetworks native client

**Approved visual target:** [Glass Canvas design reference](../../docs/design/matte-canvas/README.md) (deep-space `#060709` backdrop, layered smoked/frosted glass across shell chrome, cards, controls and overlays, static liquid-metal rim highlights, warm molten-gold & cyan accents, and crescent-moon action textures, with opaque reduced-transparency fallbacks). The [native verification guide](../../docs/wiki/code/native-verification.md) describes how to review the production views and exact-head packages.

The Rune/rune-kit macOS and Linux x86_64 API client supports **Embedded** and **Distributed** backends. Embedded uses a bundled companion started explicitly by the user over a private Unix socket. Distributed connects to an operator-managed gateway. Backend engines run outside the desktop process. Its navigation offers Data, Vault, Roles, Tools, and Jobs. The brand avatar opens Workstation Status and its **Health** checklist. **Seed DB** on the Actor catalog check opens the CSV wizard in Data. In Embedded mode, the fixed bottom-left **Workstation** avatar opens **Choose folder** above it, including while offline. When Embedded connects, the Distributed cloud appears above **Choose folder** and **Seed actors** appears below it if the catalog needs data. After a folder is selected, the bottom-right **Connect** avatar shows overall health and opens **Start Embedded** or **Stop Embedded** above it. **Settings → General → Backend** shows connection details and Embedded runtime diagnostics. **Settings → Computer** holds the Embedded Assistant switch and resource settings. Distributed setup uses a gateway URL, operator approval and macOS Keychain or Linux D-Bus Secret Service, with explicit Linux session-only mode also available.

In the [Fleetworks workstation](../../docs/wiki/concepts/product-identity.md), open **Data** to import supported CSVs and enter [Dataset Studio](../../docs/wiki/code/dataset-analysis.md), then inspect and reopen revision-pinned results. Use **Apps** on Workstation Status for [BBK](../../docs/wiki/code/bbk.md). See [Vigil scope and availability](../../docs/wiki/concepts/product-identity.md#vigil) for the security app, collection, and tools on supporting revisions.

[Design and control allowlist](../../docs/wiki/code/native-design-system.md) · [Connection contracts](../../docs/wiki/code/native-connections.md) · [Protected identity](../../docs/wiki/code/native-workspaces.md) · [Implementation/verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

[![Five destinations and selected content](../../docs/diagrams/native-workstation-layout.svg)](../../docs/diagrams/native-workstation-layout.html)

## Build and provision

### macOS quick start

Quick Start uses Python 3. A source build also needs the pinned Rust **1.95.0** toolchain on your `PATH`, Xcode Command Line Tools, and the bundled actor catalog checked out through Git LFS. Sign in with `gh auth login` using an account with repository access. Before packaging from source, Quick Start obtains the Assistant pack with a matching Embedded smoke receipt for the selected revision and Mac architecture.

**RustRover.** Open the repository root, choose **Build and open Fleetworks** from the run configuration menu, and click **Run**. [Shared run configuration](../../.idea/runConfigurations/Build_and_open_Fleetworks_Embedded.xml)

**Terminal.** Run the same command from the repository root.

```sh
python3 -B scripts/fleetworks_quick_start.py --profile debug
```

Quick Start checks the shared `target/` bundle against the invoking checkout's committed app inputs, Mac architecture, build profile, and Rune revision. It opens a matching bundle immediately. If the cached bundle's source is stale, it builds the invoking checkout's committed revision with the same shared Cargo cache, then installs and opens the new bundle. Quick Start prompts for a source on first use or when the cached package is incompatible with the requested platform or profile.

On launch, select **Default folder** or a saved workstation folder and choose **Start Embedded**. The app validates access before starting the companion. For automation, pass `--start-embedded` to select **Default folder** explicitly.

At the source prompt, press Enter for the latest `origin/nightly`. Type `pr` to list open PRs targeting `nightly`, then enter a PR number. You can also enter a PR number or commit SHA directly.

| Flag | Build source |
| --- | --- |
| `--nightly` | Fetch and build the latest `origin/nightly`. |
| `--pr 78` | Build the exact head of open PR #78. The PR can target `nightly` directly or the branch of one open PR in this repository that targets `nightly`. |
| `--commit <sha>` | Build a Git commit. Supply the full SHA if the commit is unavailable locally. |
| `--source-dir .` | Build the current checkout, including uncommitted edits. You can also point to another worktree of the same repository. |

Each flag skips the source prompt. Nightly, PR, and commit selections switch the dedicated `.agent-scratch/worktrees/quick-start-source/` worktree to the selected revision. For every source selection, Quick Start builds the desktop and Embedded companion using the main repository checkout’s `target/` as the shared Cargo target directory.

To replace an ongoing build, run Quick Start again for the same workstation profile and choose your source. Quick Start stops the old build and waits for its processes to exit before using the worktree and cache. If installation or launch has begun, the new run waits for that handoff to finish. A request for a different `--profile-dir` reports that Quick Start is busy. If an older launcher holds the lock, stop it from its original RustRover run or terminal and retry.

Once a source build succeeds, Quick Start asks the running app for the selected bundle and profile to quit, waits for its Embedded companion to exit, then installs and opens the replacement. A build failure leaves the running app available. Each checkout keeps its private profile under `~/Library/Application Support/Fleetworks/Quick Start/`. To open a profile from an earlier Quick Start, pass `--profile-dir .agent-scratch/native-quick-start-profile`.

The debug bundle is `target/native/aarch64-apple-darwin/debug/Fleetworks.app` on Apple Silicon and `target/native/x86_64-apple-darwin/debug/Fleetworks.app` on Intel, relative to the main checkout. Use `--profile release` for the optimized bundle in the sibling `release` directory. Use `--reuse-bundle` to require that the cached bundle also matches the checkout’s app build inputs, or `--app-artifact <id>` to open a compatible verified Actions app. Use `--help` for custom paths.

For a desktop-only change, `--app-artifact <id> --rebuild-desktop` builds the desktop in the shared Cargo cache and retains the verified companion and its bundled Assistant pack from the compatible hosted app.

#### Enable Assistant

New Embedded bundles include the verified worker and GPT-2 Small model. Turn on **Assistant** in **Settings → Computer** and open the Inbox Assistant. The Embedded companion verifies and loads the included files on the device.

#### Add the Assistant pack

An older app without bundled support can use a compatible, smoke-verified Assistant pack installed in the selected Embedded profile. Verified profile installations and model upgrades persist across app rebuilds. [Offline installation and resource requirements](../../deploy/inbox-qa.md#verified-offline-packs)

If an older copy of the launcher reports `Select the root of a Fleetworks checkout` from the repository root, run `git --version`. Older Git versions such as 2.30 can trigger this error on either Mac architecture. The current launcher resolves Git's checkout paths on both older and newer versions. To run an older copy, use Apple Git by prepending `/usr/bin` to `PATH` for that command.

#### Clear Default workstation data

Quit Fleetworks and run this command from the repository root to clear the Default folder's Embedded database, jobs, logs, search index, and Assistant conversations.

```sh
python3 -B scripts/fleetworks_reset_local_data.py --apply
```

Omit `--apply` to preview the directories. The script defaults to the Quick Start profile. Pass `--profile-dir "$HOME"` for the standard desktop profile or specify the home used by a custom Quick Start profile.

The reset preserves API keys, model assignments, saved connections, resource preferences, and installed model files. Embedded registers again automatically when it starts with the fresh database. Turn on **Assistant** again in **Settings → Computer**.

### Build and backend options

Select **Default folder** or a saved folder to make **Connect** available. On Status, select the cloud avatar to open a gateway dialog with operator pairing and the system keyring. With Embedded connected, the cloud is above **Choose folder**. With Distributed selected, open the bottom-right **Connect** avatar to find it. Each Embedded folder holds private companion state. [Pairing and Keychain](../../docs/wiki/code/native-connections.md#pairing-and-keychain-agreed-target) · [Backend types and parity](../../docs/wiki/code/native-connections.md#backend-types-and-parity)

Use the complete-app helper; agent builds add `--agent` and reuse the shared debug graph. Opening the app is an explicit action.

Build flow: live Cargo progress/diagnostics and stage markers on stderr → package/validate → artifact paths and result metadata. `--open` opens only after validation and preserves an already running app; add `--diagnostic` (`fleetworks-desktop --diagnostic`) for foreground stderr startup diagnostics and early-crash capture instead of silent GUI exit. [Build loop](../../docs/diagrams/dev-loop-native.html)

Supply the verified worker archive and digest receipt for the checkout revision and host target when building an Embedded bundle. Use `--without-companion` for a client-only Distributed build.

```sh
python3 scripts/fleetworks_candidate.py build-native --agent --target host --profile debug \
  --inbox-pack-archive "$QA_ARCHIVE" --inbox-pack-digests "$QA_DIGESTS"
```

For a fresh or existing Distributed review using a loopback gateway, run:

```sh
python3 deploy/native_review.py up
```

This command auto-detects host platform and initializes `native-local` on port `18091` if needed (without overwriting an existing root `compose.env`), preserves existing credentials/data, adds missing Operator provisioning, validates local Docker/configuration, builds the configured images with live output, then restarts only that review after a successful build and waits for readiness. On supported macOS and Linux x86_64 hosts it then builds and opens the client with `build-native --target host --profile debug --without-companion --open`. A native build failure leaves the healthy backend running. Add `--backend-only` to skip the app step. Unsupported hosts such as Linux ARM64 skip it automatically. It prints the actual gateway URL and approval command. Use `prepare --name native-local` for an offline provisioning/command preview or [`init`](../../deploy/README.md#initialize-a-fresh-review) for offline setup. [Backend review workflow](../../deploy/README.md#prepare-an-existing-review)

On Workstation Status, use **Workstation → Choose folder** if you have yet to select a folder. Open **Workstation** and select the cloud avatar above **Choose folder** when Embedded is connected. With Distributed selected, open the bottom-right **Connect** avatar to find the cloud. In the dialog, enter the helper's gateway URL and choose **Connect**. Share the displayed pairing request ID and code with the gateway operator. The app authenticates approved access, saves it in macOS Keychain or Linux D-Bus Secret Service (or keeps it in process memory when explicit Linux session-only mode is selected) and registers the installation. Select **Open Workstation** after registration. Later connections reuse access for that exact origin and deployment. **Retry** preserves an uncertain request. **Pair again** explicitly replaces it. [Operator approval and revocation](../../docs/wiki/code/native-connections.md#operator-approval-and-revocation)

Protected settings create no default child and contain no polling/access secrets. The opaque workstation ID is the browser Connect ID, not a credential. Optional IP metadata never defines identity; WebRelay remains independent.

**Operator/headless option:** explicitly launch the executable with both file-mode flags:

```sh
/path/to/Fleetworks.app/Contents/MacOS/fleetworks-desktop \
  --api-origin https://gateway.example.test \
  --api-token-file /absolute/private/native-token
```

Add `--provision-gateway-credential` to save a protected exact-origin file reference and exit without GUI/network/service startup. This optional catalog operation does not configure normal GUI pairing. Files must remain private, bounded, single-link regular files; reprovision after replacement/rotation. Existing operator files remain untouched.

## Embedded desktop in Docker

Use the Linux x86_64 development image when you want the Rune app and its Embedded companion in one container. Select **Default folder** to start the packaged companion over a private Unix socket. The container needs no published backend port.

Download the `Fleetworks-Embedded-Desktop-Docker-Archive-*` artifact from an [opt-in image run](../../docs/wiki/code/ci.md#embedded-desktop-docker-image), verify its checksum, then load the image.

```sh
archive="$(find . -maxdepth 1 -type f -name 'fleetworks-native-embedded-linux-x86_64-*.tar.gz' -print -quit)"
test -n "$archive"
sha256sum -c "$archive.sha256"
docker load --input "$archive"
```

On a Linux x86_64 Wayland desktop, use the image tag reported by `docker load`. Forward just your compositor socket and use a dedicated private home for Fleetworks settings and Embedded data.

```sh
image_tag='fleetworks-native-embedded:dev-<run-id>.<attempt>'
state_home="$HOME/.local/share/fleetworks-container-home"
install -d -m 700 "$state_home"
docker run --rm --init \
  --user "$(id -u):$(id -g)" --cap-drop ALL --security-opt no-new-privileges \
  --tmpfs "/run/fleetworks:uid=$(id -u),gid=$(id -g),mode=0700" \
  --env XDG_RUNTIME_DIR=/run/fleetworks --env WAYLAND_DISPLAY=/tmp/fleetworks-wayland \
  --mount "type=bind,source=$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY,target=/tmp/fleetworks-wayland" \
  --mount "type=bind,source=$state_home,target=/home/fleetworks" \
  "$image_tag"
```

This example assumes the host compositor uses a relative `WAYLAND_DISPLAY` socket name. The development image does not expose the host Secret Service socket. Use the packaged host application for system-keyring review.

To build from a verified Linux package on Linux x86_64, pass the package archive, adjacent checksum, exact source commit and artifact version to [the image helper](../../scripts/fleetworks_native_embedded_image.py). The helper builds locally by default and accepts `--builder depot --depot-project <id>` for remote execution.

## Selected views and durable actions

Backend resources stay shared within caller permissions. New registration/context/activity contracts have no workspace narrowing; existing folders and immutable historical receipts are preserved. There is no active folder/Trash workflow, saved-profile CRUD, account/base-URL administration or import/export screen.

[![Readiness and confirmed maintenance flow](../../docs/diagrams/workstation-readiness.svg)](../../docs/diagrams/workstation-readiness.html)

**Actor Maintenance:** the catalog CSV picker first checks required columns locally, before any network request or backend worker. The app streams a valid file to the selected backend for schema, hash and size validation and immutable staging. The operator then confirms the job. Progress and errors stay visible. An invalid header stops validation on the workstation. [Required columns, upload rules and sample files](../../deploy/README.md#configured-native-maintenance-inputs)

Actor CSVs merge by stable actor ID: add actors, update selected fields on matching actors and keep actors absent from the new CSV. Existing/manual aliases remain; new aliases are upserted without deletions, with full source metadata retained. Each job uses its exact selected dataset/hash/revision.

On Linux, use **Enter actor CSV path** to type an absolute path to a local `.csv` file. The path prompt also offers **Browse…**. If a file chooser cannot open on another desktop, the app offers the same path prompt. Both inputs use the same validation. The source path stays on the workstation.

**Seed Actors** must complete with actors in the database before **Build Search Index** enables. A queued or active reseed keeps it disabled. Confirm the index job, then wait for reader readiness. Setup reports Atlas BERT inference from the connected backend. Atlas model maintenance is an operator operation. Confirmation pins the actual configuration revision (fresh **0** is valid). Focused auto-refresh and **Refresh checks** reconcile readiness and the exact job accepted for each operation. The originating card shows its job progress and terminal result while **View job** opens the full Jobs detail. Start each seed or index job with explicit confirmation. Distributed HTTP uses authentication-bound, single-use upload tickets retained in the shared database until five-minute expiry. HTTP 429 leaves the URL unused. Embedded IPC transfers the same dataset bytes through bounded frames. Accepted jobs remain durable. [Capacity and shared-staging requirements](../../deploy/README.md#configured-native-maintenance-inputs)

After updating maintenance code, close an already running Fleetworks app, then run `python3 deploy/native_review.py up --name native-local` to coordinate schema 11 bootstrap/services and rebuild backend and native app. The helper's `--open` preserves an existing running instance, so leaving it open would retain the older app.

**Data** filters the catalog by dataset name. Select **Actors** to search the actor index, browse the catalog, and open dossiers. Vault filters tool-provider key slots and opens a masked key editor from each authorized provider avatar. Roles opens model assignments and ordered fallbacks from a role avatar grid. Tools filters the advertised tool grid. Jobs shows server-enforced workstation activity and the selected job's authorized actions above its operational logs.

On Embedded, use **Data → Ingest CSV** to add a CSV, or select a row under **Ingested datasets**. The dataset workspace profiles the stored revision, suggests products, and opens the selected analysis and its evidence. Actors and BBK offer authorized dataset projections through Data. To start or resume BBK, open **Workstation Status** and find **Apps** below **Active work** and **Needs attention**. [Dataset Intelligence](../../docs/wiki/code/dataset-analysis.md)

Durable acceptance is queued, not completed. Uncertain requests retain the exact request/body/context and original registration for read-only reconciliation. Changing a gateway fences old responses, caches and confirmations. Missing optional services disable only affected actions. Unknown values remain unavailable; app navigation never submits backend work.

## Verification

Use the engine-free app/contracts/workstation loop for native changes; storage compatibility tests belong to the heavier backend loop. Choose commands and preflight from [contributing](../../docs/wiki/code/contributing.md#development-loops-local-cli-and-docker); the [artifact/path map](../../docs/wiki/code/build-artifacts.md) distinguishes app output, QA harnesses and persistent data.

Production and fixtures share State, Rune views and handlers. Fixtures inject synthetic effects and do not access user homes, gateways, browser or clipboard. Use selected actual Runtime scenes, wide/compact sizes, PNG/tree/script inspection and separate installed-app evidence:

```sh
python3 scripts/fleetworks_verify.py native-ui --agent --list-scenes
python3 scripts/fleetworks_verify.py native-ui --agent \
  --scene brain-search-ready --size 1180x780 --size 640x480 \
  --scale 2 --output .agent-scratch/native-ui/brain-review
```

Discover scene names from the current executable and inspect the generated captures. For same-repository Nightly PRs, hosted first-pass evidence covers Linux x86_64 and both Mac architectures when selected. Record minimum OS, installed GUI/input/accessibility, signing/notarization and real backend integration separately. The acceptance tracker records actual pass, fail and skip results. [Native verification](../../docs/wiki/code/native-verification.md)

Selected first-pass checks build the Linux x86_64 debug package and Rune evidence. For same-repository Nightly PRs, Intel and Apple Silicon package jobs run alongside Linux. After the first pass succeeds, dispatch the second pass for the same head and base. It reuses verified Mac results while native package and visual review continue. [CI review passes](../../docs/wiki/code/ci.md#nightly-gsd-order) Trusted branch pushes package versioned release ZIPs, verify downloads by artifact ID/digest/checksum and publish after required checks: `nightly` → nightly prereleases, `dev`/`main` → stable. These automatically published apps remain unsigned; signing/notarization and installed-hardware acceptance are separate evidence. [Release flow](../../docs/diagrams/native-release.html) · [Artifact map](../../docs/wiki/code/build-artifacts.md#hosted-artifacts-and-publication)

Pairing tests use injected Keychain stores. Installed-app launch, real Keychain approval/reconnect and backend integration need separate evidence within the current task's authorized scope. Record actual results and remaining gaps in its acceptance tracker.

## Startup, utilities and materials

A cold launch shows the full-screen workstation chooser beneath the Fleetworks mark. Select **Default folder** or a saved folder, then choose **Start Embedded** to proceed through registration and health checks. **Connect to Distributed** opens gateway setup. Each completed setup slide advances within one second. **Enter Workstation** is available as soon as the final checklist opens. **Choose folder** opens the path field and directory picker. **Continue offline** opens Workstation Status without selecting a folder. **Back** from an Embedded setup step returns focus to **Start Embedded**. Launches with `--api-origin` or `--api-token-file` bypass the chooser. The `backend-choice` fixture uses synthetic data.

The bottom-left **Workstation** avatar stays fixed over the scrolling Status content. In Embedded mode, **Workstation** opens upward with **Choose folder** and an up chevron, including after **Continue offline**. When Embedded connects, the Distributed cloud appears above **Choose folder** and **Seed actors** appears directly below it when the catalog needs data. After selecting a folder, the fixed bottom-right **Connect** avatar stays visible with **Workstation** collapsed. Open **Connect** to show **Stop Embedded** when connected or **Start Embedded** when offline. An up chevron sits between **Connect** and the power action above it. With Distributed selected, **Workstation** opens **Choose folder** to the right and the cloud action is in **Connect**. Opening either group closes the other. Escape closes the open group and returns focus to its avatar. The full chooser also offers **Choose folder** for adding a new location. The cloud avatar opens Distributed setup in a dialog over Status. Starting Embedded opens the folder chooser. From Status, confirm **Stop Embedded** to shut down the running companion gracefully. **Cancel** or Escape keeps it running. Closing the folder chooser without making a backend selection returns to the current session. [Startup and connection guide](../../docs/wiki/code/native-connections.md#cold-launch-startup)

Glass surfaces (the Assistant composer and the command panel) use a same-window blur. They draw opaque, with the same bounds, when macOS Reduce Transparency is on or when `FLEETWORKS_OPAQUE_MATERIALS` is `1`, `true`, `yes` or `on`. Linux no longer forces the opaque mode.
