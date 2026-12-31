# Fleetworks Venture native client

[Download Venture](https://xxxcess.github.io/noziro/) · [Changelog](https://xxxcess.github.io/noziro/#changes) · [Engineering release archives](https://github.com/xxxcess/argos-osint/releases)

**Approved visual target:** [Glass Canvas design reference](../../docs/design/matte-canvas/README.md) (deep-space `#060709` backdrop, layered smoked/frosted glass across shell chrome, cards, controls and overlays, static liquid-metal rim highlights, warm molten-gold & cyan accents, and crescent-moon action textures, with opaque reduced-transparency fallbacks). The [native verification guide](../../docs/wiki/code/native-verification.md) describes how to review the production views and exact-head packages.

The Rune macOS and Linux x86_64 client supports **Embedded** and **Distributed**. Embedded launches the bundled companion over private Unix IPC on explicit action. Distributed connects to an operator-managed gateway. Backend engines run outside the desktop process.

The native Work destinations are **Today**, **Inbox** and **Studio**. Library opens **Datasets**, **Actors** and **Collections**. System groups **Jobs**, **Tools**, **Roles** and **Vault**. Use **Host Pulse** to check resource usage and backend status. Open **Settings → Workstation** for connection controls and runtime details. [Native control allowlist](../../docs/wiki/code/native-design-system.md) · [Connection contracts](../../docs/wiki/code/native-connections.md) · [Protected identity](../../docs/wiki/code/native-workspaces.md)

[![Native routes and Inspector](../../docs/diagrams/native-workstation-layout.svg)](../../docs/diagrams/native-workstation-layout.html)

## Applications and the workstation

The self-contained Nightly opens **Applications** first. Select a product avatar in the left rail, then choose **Install** to install from the matching archive included with Venture. Keep the complete bundle together for **Details → Repair**. **Launch** opens either app offline. BBK supports local play. Vigil needs a registered Embedded workstation for live activity and explicit confirmation before collection. Embedded and Assistant are bundled.

**Applications** also opens from the startup chooser or the workstation sidebar. Choosing it at startup leaves Embedded stopped. **Workstation** returns to the calling screen. **Details** shows platform, verified package availability, storage needs, release notes and permissions. Use the bell for **Inbox** and the down arrow on the left for **Downloads**. Select the profile avatar to open preferences. Hover over an icon for its name or use Tab and Enter to navigate. Escape closes the current disclosure before leaving Applications.

The launcher keeps the existing desktop executable and workstation identity. A normal shortcut focuses Venture if it is already running. BBK and Vigil open in separate windows. The offline profile has its own records, separate from each registered deployment and workstation. **Settings → General** owns application defaults. A Vigil preference can propose scope but cannot authorize collection.

**BBK → Details → Save management** requests transfer from an authorized Embedded owner. Close the player first. Save ownership determines which records can be transferred. Use **Applications** to install a missing player. Removal of software keeps local records. Review any newer progress before returning ownership.

**Settings → General → Updates and storage** displays the current channel and install location. Before installing optional software, you can choose a parent directory you own without group or world write access. Venture creates a new private Fleetworks directory there. Close optional apps, remove their software and cancel partial downloads before changing the location. The development preview requires an explicit opt-in and a trusted preview root. Nightly builds keep a separate channel.

Online installs require a compatible signed target and a build with a pinned trust root. The self-contained Nightly checks its included archives against an inventory built into Venture and never falls back to remote downloads. Previously installed applications can launch offline. Public preview graphics and the combined download catalog provide no release authority.

For isolated native review, use the `venture-bundled`, `venture-bundled-installed`, `venture-applications`, `venture-vigil`, `venture-bbk`, `venture-inbox`, `venture-downloads`, `venture-loading`, `venture-unavailable`, `venture-installed`, `venture-running`, `venture-cancelled`, `venture-stale` and `venture-update` scenes at 640×480 and 1280×800. These use synthetic values and disable package operations.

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

| Flag             | Build source                                                                                                                                      |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--nightly`      | Fetch and build the latest `origin/nightly`.                                                                                                      |
| `--pr 78`        | Build the exact head of open PR #78. The PR can target `nightly` directly or the branch of one open PR in this repository that targets `nightly`. |
| `--commit <sha>` | Build a Git commit. Supply the full SHA if the commit is unavailable locally.                                                                     |
| `--source-dir .` | Build the current checkout, including uncommitted edits. You can also point to another worktree of the same repository.                           |

Each flag skips the source prompt. Nightly, PR, and commit selections switch the dedicated `.agent-scratch/worktrees/quick-start-source/` worktree to the selected revision. For every source selection, Quick Start builds the desktop and Embedded companion using the main repository checkout’s `target/` as the shared Cargo target directory.

To replace an ongoing build, run Quick Start again for the same workstation profile and choose your source. Quick Start stops the old build and waits for its processes to exit before using the worktree and cache. If installation or launch has begun, the new run waits for that handoff to finish. A request for a different `--profile-dir` reports that Quick Start is busy. If an older launcher holds the lock, stop it from its original RustRover run or terminal and retry.

Once a source build succeeds, Quick Start asks the running app for the selected bundle and profile to quit, waits for its Embedded companion to exit, then installs and opens the replacement. A build failure leaves the running app available. Each checkout keeps its private profile under `~/Library/Application Support/Fleetworks/Quick Start/`. To open a profile from an earlier Quick Start, pass `--profile-dir .agent-scratch/native-quick-start-profile`.

The debug bundle is `target/native/aarch64-apple-darwin/debug/Fleetworks.app` on Apple Silicon and `target/native/x86_64-apple-darwin/debug/Fleetworks.app` on Intel, relative to the main checkout. Use `--profile release` for the optimized bundle in the sibling `release` directory. Use `--reuse-bundle` to require that the cached bundle also matches the checkout’s app build inputs, or `--app-artifact <id>` to open a compatible verified Actions app. Use `--help` for custom paths.

For a desktop-only change, `--app-artifact <id> --rebuild-desktop` builds the desktop in the shared Cargo cache and retains the verified companion and its bundled Assistant pack from the compatible hosted app.

#### Enable Assistant

New Embedded bundles include the verified worker and GPT-2 Small model. Turn on **Assistant** in **Settings → Workstation** and open an admitted Assistant source. The Embedded companion verifies and loads the included files on the device.

#### Add the Assistant pack

An older app without bundled support can use a compatible, smoke-verified Assistant pack installed in the selected Embedded profile. Verified profile installations and model upgrades persist across app rebuilds. [Offline installation and resource requirements](../../deploy/inbox-qa.md#verified-offline-packs)

If an older copy of the launcher reports `Select the root of a Fleetworks checkout` from the repository root, run `git --version`. Older Git versions such as 2.30 can trigger this error on either Mac architecture. The current launcher resolves Git's checkout paths on both older and newer versions. To run an older copy, use Apple Git by prepending `/usr/bin` to `PATH` for that command.

#### Clear Default workstation data

Quit Fleetworks and run this command from the repository root to clear the Default folder's Embedded database, jobs, logs, search index, and Assistant conversations.

```sh
python3 -B scripts/fleetworks_reset_local_data.py --apply
```

Omit `--apply` to preview the directories. The script defaults to the Quick Start profile. Pass `--profile-dir "$HOME"` for the standard desktop profile or specify the home used by a custom Quick Start profile.

The reset preserves API keys, model assignments, saved connections, resource preferences, and installed model files. Embedded registers again automatically when it starts with the fresh database. Turn on **Assistant** again in **Settings → Workstation**.

### Build and backend options

Select **Default folder** or a saved folder and choose **Start Embedded**. Each folder holds private companion state. For Distributed, use **Settings → Workstation → Pair Distributed…**. [Pairing and Keychain](../../docs/wiki/code/native-connections.md#pairing-and-keychain-agreed-target) · [Backend types and parity](../../docs/wiki/code/native-connections.md#backend-types-and-parity)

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

Open **Settings → Workstation → Pair Distributed…**. Enter the helper's gateway URL and choose **Request pairing**. Share the displayed request ID and code with the gateway operator. The app authenticates the approved access, saves it in the platform keyring or eligible session-only memory, and registers the installation. Later connections reuse access for the exact origin and deployment. **Retry** preserves an uncertain request; **Pair again** explicitly replaces it. [Operator approval and revocation](../../docs/wiki/code/native-connections.md#operator-approval-and-revocation)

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

**Datasets** filters ingested revisions and provides **Ingest CSV** when available. Open a result in **Studio** for profile and evidence. **Actors** opens authorized search and dossiers. **Collections** holds accessible member lists. Use **Studio** for authorized BBK session data and Vigil observations. Start a game or confirm observation in the separate app from **Applications**. **Vault** opens masked key inputs, **Roles** manages assignments, **Tools** shows advertised capabilities, and **Jobs** keeps authorized actions and operational logs together. [Dataset Intelligence](../../docs/wiki/code/dataset-analysis.md)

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

Discover scene names from the current executable and inspect the generated captures. Record minimum OS, installed GUI/input/accessibility, signing/notarization and real backend integration separately. The acceptance tracker records actual pass, fail and skip results. [Native verification](../../docs/wiki/code/native-verification.md)

Automatic PR verification excludes Linux and macOS app builds. Pushes to `nightly`, `dev` and `main` build Linux x86_64, Intel Mac and Apple Silicon packages. A new Nightly push cancels the older Nightly run, including its other checks. Verify only the current Nightly tip and never retry superseded runs. Nightly and Dev prereleases use `vX.Y.Z-nightly.N.gSHA` and `vX.Y.Z-dev.N.gSHA`. Production on `main` uses `vX.Y.Z`. [Scoped CI review](../../docs/wiki/code/ci.md#nightly-gsd-order) Verify downloads by artifact ID, digest and checksum. These automatically published apps remain unsigned; signing/notarization and installed-hardware acceptance are separate evidence. [Release flow](../../docs/diagrams/native-release.html) · [Artifact map](../../docs/wiki/code/build-artifacts.md#hosted-artifacts-and-publication)

Pairing tests use injected Keychain stores. Installed-app launch, real Keychain approval/reconnect and backend integration need separate evidence within the current task's authorized scope. Record actual results and remaining gaps in its acceptance tracker.

## Startup, utilities and materials

A cold launch shows the full-screen workstation chooser beneath the Fleetworks mark. Select **Default folder** or a saved folder, then choose **Start Embedded** to proceed through registration and health checks. **Connect to Distributed** opens gateway setup. Each completed setup slide advances within one second. **Enter Workstation** is available as soon as the final checklist opens. **Choose folder** opens the path field and directory picker. **Continue offline** opens Today without selecting a folder. **Back** from an Embedded setup step returns focus to **Start Embedded**. Launches with `--api-origin` or `--api-token-file` bypass the chooser. The `backend-choice` fixture uses synthetic data.

Use the **Workstation** switcher to choose a folder, explicitly start or stop Embedded, or open Distributed setup. Stop requires confirmation. Cancelling keeps the active companion running. Closing the folder chooser keeps the current session. [Startup and connection guide](../../docs/wiki/code/native-connections.md#cold-launch-startup)

Glass surfaces (the Assistant composer and the command panel) use a same-window blur. They draw opaque, with the same bounds, when macOS Reduce Transparency is on or when `FLEETWORKS_OPAQUE_MATERIALS` is `1`, `true`, `yes` or `on`. Linux no longer forces the opaque mode.

### Venture neural cloud and Active trace

The centered Cloud button under Search opens a local session trace. Enlarge opens the detailed galaxy. Selecting a row replays its two straight hops once while the avatar continues to show live activity. At rest, five spiral arms feed the center. Cyan represents Perception, blue Memory, violet Association, gold Prediction and mint Attention. Incoming work unfolds these particles into a borderless, rotatable cloud with one neighborhood each for Dataset Studio, Vigil, BBK and Jobs. Each neighborhood has its own five primitive locations. When activity begins or you replay an event, its source node fades in before short branches spread to nearby particles. The opening takes up to 360 ms and shortens during bursts to leave time for the signal to travel. You can select the source immediately. The branches add no events or selectable connections. Each electrical pulse then travels directly from its source through one relay to its destination. A fainter set of branches marks each neighborhood as the opening pulse arrives. A short wake marks the part of the connection you can select while the pulse moves. The visited regions stay lit after the wake fades. Review a past event or enable Still to see the full route. The particles return to their arms after 12 quiet seconds. Selecting past evidence keeps the detailed view on the relevant paths. Choose a signal, open Processes to inspect an operation, or drag the cloud and select a lit node or connection to see matching events. Back to live clears the selection. Select the backend label to use the existing explicit Embedded start and stop or Distributed pairing and disconnect actions. Switching authority clears the history. No credential or account is needed for offline BBK.

**Live decisions** follows measured choices reported to this workspace. It waits for a comparison if none has arrived. Paired observations can show an initial preference, a contender and a final choice. A one-pass decision starts with an unranked candidate. The order of the routes does not imply that the model ever preferred it. Scores appear only for passes that reported them. A confidence guard or rule can choose an option with a lower score. The final highlight follows the reported choice. The accompanying explanation comes from the source. The routes and animation timing are illustrative.

**Older** and **Newer** browse the last 32 decisions. Selecting a stage or route, rotating the cloud or browsing history holds the current decision. **Follow latest** resumes automatic updates. Incoming decisions leave an animation in progress alone and the newest available decision plays next. Still and Reduce Motion show the final choice immediately. A held decision can remain visible after it leaves the 32-entry list. **Active trace** and Escape return to the original observation selection. A workspace or authority change clears the history and the held decision.

**Decision replay** opens six recorded examples from Dataset Studio and Vigil on simulated inputs. The live trace keeps collecting events in the background. The first stage shows the initial leader. The second adds a competing route using the same first-pass scores. The third compares the two measured passes and lights the higher-scoring route. A lead can hold or change. Scores are task-specific, unnormalized and rounded for display. Vigil includes its wait cutoff. Paths and timing illustrate the comparison. They do not measure internal activations or inference latency.

Select a stage to pause on its evidence. Choose a score row or a lit branch to inspect that option, then select it again to clear the focus. At settlement, restore the earlier value of the named feature to view a recorded what-if comparison with the rest of that input held fixed. **Show recorded result** reverses the change. **Previous** and **Next** switch examples. **Replay** restarts the sequence. Still and system Reduce Motion open on the settled comparison and offer **Step** for manual review. **Active trace** or Escape returns to the session. Examples use local data and trigger no workstation actions.

**Cloud updates** shows the newest message and up to two earlier previews below the trace. **History** opens the full list of retained messages. Select a message to see its contributing events together. Their paths, nearby particles and clusters light up even with motion off. Select a highlighted connection, event or operation to find related messages. **Show latest** or Escape collapses the history. **Back to live** clears the review.

Each message groups successive observations from one source. A finding, verification, warning, critical signal, completed profile or completed analysis closes a group. During sustained activity, six observations also close a group. A gap of 12 seconds starts a fresh group. Grouping reflects observation order. It cannot establish that two updates came from the same job. The summaries use local templates and recorded labels. A message leaves history when its first supporting event leaves the trace.

- The source and reported signal determine the two hops. Labels, counts and timestamps stay attached to the original event. Dim particles mark stable routes through the local Association cluster. Only a pulse, review or Still mode lights a connection. Selecting an event shows its primitive route. These are visual explanations of activity, not additional telemetry.
- Transfers run from Perception to Memory. Aggregation and BBK planning run from Memory to Prediction. Processing starts at Perception for Studio and Vigil, and at Attention for Jobs. Waiting leads from Attention to Memory, verification from Prediction to Memory, and findings, warnings and critical failures reach Attention from Memory, Perception and Prediction respectively.
- Dataset Studio reports accepted CSV, profile, analysis, exploration and tracked product updates. Vigil reports coarse changes through its authorized Embedded window bridge. BBK reports planning and command outcomes through a private, nonblocking workspace socket. Jobs reuse authorized activity snapshots, including on Distributed. Distributed access does not enable Embedded-only features.
- The last 128 observations stay in memory. Times use the Venture session clock. Counts reflect reported work units and may describe a whole batch. Delivery is best effort. This is an activity view, not an audit log. Paths represent operations, not measured model activations. No file names, row values, network addresses, match details or job arguments enter this trace.
- Each source gets one finite journey at a time. A burst shortens new journeys from 1.1 seconds to 0.5 seconds. Motion buffers hold eight per source and shed old work first, favoring errors, warnings and findings. The list is independent of playback. Still and system Reduce Motion retain observations without moving pulses. The 720 ms change of shape can reverse mid-flight. Only a visible, focused trace animates the idle lights, using a 20 fps Rune paint cycle. Its closed rail avatar holds a static idle pose. Still, system Reduce Motion and loss of focus immediately settle the shape and stop animation.
- Rune fixture scenes include `venture-cloud-idle`, `venture-cloud-spiral`, `venture-cloud`, `venture-cloud-review`, `venture-cloud-pulse`, `venture-cloud-detail`, `venture-cloud-critical` and `venture-cloud-controls`. Use `venture-cloud-origin` for a single import. Sample it with `--at` at 0, 0.12, 0.26, 0.5 and 1.1 seconds to inspect the fade, branches, travel and arrival. Use the pulse scene for concurrent activity. Synthetic fixtures never connect to a real workstation.
