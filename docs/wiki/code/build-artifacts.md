# Build artifacts, paths and tools

[Contributing](contributing.md) · [Native loop](../../diagrams/dev-loop-native.html) · [Local IPC companion](../../diagrams/local-ipc-companion.html) · [Deployment](../../../deploy/README.md) · [Verification evidence](native-verification.md)

[![Tools, build outputs, QA evidence and persistent data](../../diagrams/build-artifacts.svg)](../../diagrams/build-artifacts.html)

**A large Cargo test executable is a QA harness, not another deployed service.** Affected storage/compatibility tests link embedded SurrealDB and RocksDB into their test process. The Rune native app uses the API-only client graph and does not embed those engines. Production Linux services and their private stores have separate ownership.

Paths below are relative to the repository root unless marked **inside image**. These are output categories, not a cache-cleanup list.

## Rust: reusable compilation versus runnable products

Rust 1.95.0/Cargo/rustc use `Cargo.lock`; macOS packaging also checks Xcode command-line tools/SDK. Agent commands go through [agent_cargo.py](../../../scripts/agent_cargo.py) with `--locked`. Selected engine/native dependencies may also use C/C++, CMake and libclang/bindgen.

| Path | Role |
| --- | --- |
| `target/debug/` | User's implicit-host debug graph; agents preserve it |
| `target/agents/debug/` | Shared agent implicit-host debug graph; one build owner |
| `target/<triple>/debug/`, `target/agents/<triple>/debug/` | Explicit-target graphs; not interchangeable with implicit host |
| Corresponding `release/` | Only for required packaging, performance or release evidence; routine local checks/tests stay debug |
| `<profile>/fleetworks-desktop`, `argos-api-host`, `fleetworks-search-index` | Selected Cargo binary target, when built for that platform; an executable is not a packaged app/image or a running service |
| `<profile>/examples/native_fixture` | Synthetic Rune QA executable; shares production views/handlers |

Within a selected graph:

| Directory/file | Why it exists |
| --- | --- |
| `deps/<test-name>-<hash>` | Unit/integration test executable; the suffix distinguishes compilation inputs, not service instances |
| `deps/*.rlib`, `deps/*.rmeta` | Compiled Rust libraries / compiler metadata; not standalone programs |
| `deps/libfleetworks_workstation-*.rlib` | Native settings/identity, credential-file references, durable recovery and legacy-folder compatibility; linked into the app, no separate service |
| `*.d` | Source-dependency information used for rebuild decisions |
| `.fingerprint/`, `incremental/` | Cargo freshness and incremental compiler state; preserve active/reusable graphs |
| `build/*/out/` | Build-script outputs, generated bindings and native/static libraries such as `.a` archives, including C/C++ engine artifacts where features require them |

`check`/Clippy can populate libraries/metadata without producing an app; `cargo fmt` changes source only.

| Owner / use | RocksDB role |
| --- | --- |
| Embedded domain QA — [core manifest](../../../crates/argos-osint-core/Cargo.toml) | SurrealDB's `kv-rocksdb` engine runs inside the isolated test process. |
| Production Jobs — [Jobs manifest](../../../crates/fleetworks-jobs/Cargo.toml) | The same `surrealdb-rocksdb` binding supplies the C++ engine for durable dispatch. Backend network-storage builds still include this queue dependency. |

The native API client stays engine-free. A backend using a separate network SurrealDB service still builds Jobs' embedded RocksDB queue. [Store ownership and boundaries](jobs-persistence.md)

### Build cost signals

| What you see | Why it takes space/time | Development response |
| --- | --- | --- |
| Cold RocksDB/C++ compilation | Native engine objects compile before Rust test linking; cold builds can dominate elapsed time. | Retain reusable engine outputs and inspect host pressure before restarting. |
| Many large Rust objects/test executables | Most dev/test Rust units retain full debug information; a new dependency ABI can rebuild first-party libraries and their tests. Existing Rune/C++ profile exceptions remain separate. | Budget graph growth, linking and a reserve before starting. |
| Recompilation after changing package selectors | Cargo unifies dependency features across the selected package/target set; matching core feature names alone may leave different inputs. | Follow the [exact-graph choices](contributing.md#verification-ownership-and-host-resources). |
| Fast native iteration | The native API-only graph reuses its warm cache without backend engines. | Start with the [native loop](../../diagrams/dev-loop-native.html); widen only for affected backend contracts. |

Capacity recovery follows [proof-based cache hygiene](contributing.md#build-cache-hygiene); profile or test-lane changes require [separate validation](contributing.md#targeted-local-rust-builds-and-tests-fast-iteration). Record actual passes, interruptions and remaining checks in the task's acceptance tracker.

## Native app and Rune evidence

| Tool | Output |
| --- | --- |
| `scripts/fleetworks_candidate.py build-native --agent` | Default `dist/native/<resolved-triple>/<debug-or-release>/Fleetworks.app` (macOS) or `Fleetworks-linux-x86_64` (Linux x86_64) and its `.manifest.json`. The default `--with-companion` bundles `argos-api-host` and requires the matching `--inbox-pack-archive` and `--inbox-pack-digests` inputs. `--without-companion` produces client-only output. `--output <review-dir>` may select task-owned scratch |
| `scripts/fleetworks_quick_start.py` | Build and open the macOS desktop and Embedded companion under `target/native/<platform>/<profile>/`. Builds use the main repository checkout’s `target/` as the shared Cargo target directory, including when the revision is selected in `.agent-scratch/worktrees/quick-start-source/`. The private runtime profile for each checkout is under `~/Library/Application Support/Fleetworks/Quick Start/`. [RustRover and macOS Quick Start](../../../apps/fleetworks-desktop/README.md#macos-quick-start) |
| `scripts/fleetworks_candidate.py` with `--archive --version <artifact-version>` | `Fleetworks-<version>-<sha12>-<run>.<attempt>-<triple>.zip` (macOS) or `.tar.gz` (Linux x86_64) and `.sha256` beside the bundle. Trusted CI supplies the source-derived version. [Packaging and verification](../../../scripts/fleetworks_candidate.py) |
| App bundle | macOS ships the desktop and optional companion in `Contents/MacOS/`, a launch plist, and the plist's declared icon in `Contents/Resources/`. Linux ships its executables in `bin/`, a desktop entry in `share/applications/`, and one SVG icon in `share/icons/hicolor/scalable/apps/`. Both archive layouts include the installed manifest and the runtime resources below. The client crate stays engine-free (`verify-engine-free`). |
| Embedded Assistant resources | All new bundles with Embedded include the target-specific worker, libraries and default GPT-2 Small model under `Contents/Resources/inbox-qa-pack/` (macOS) or `share/fleetworks/resources/inbox-qa-pack/` (Linux). The native `inbox_qa_pack` receipt records the archive and worker manifest digests. [Offline pack contract](../../../deploy/inbox-qa.md#verified-offline-packs) |
| Startup CSV resources | Both package layouts include the pinned actor catalog and dataset receipt in `datasets/` under their resource root. Packaging verifies the catalog's byte count and SHA-256. A checkout with an actor Git LFS pointer retrieves the pinned media bytes during packaging. Native setup reads the installed catalog for offline seeding. [Dataset pins](../../../datasets/native-defaults.json) |
| `scripts/fleetworks_local_backend_smoke.py --app <bundle>` | Docker-free two-actor smoke against packaged `argos-api-host --role local-ipc` over an inherited unnamed Unix stream socket, with zero network sockets. Checks seed completion, index admission, checkpointed shutdown, restart with the same job ID and no duplicate, and reader-visible search. Reports [stage and RPC measurements](#local-ipc-performance-evidence); restart evidence does not prove the job was active at shutdown. |
| Exact Linux debug package companion verification | The package smoke checks the bundled resources and companion lifecycle. The explicit `--full-bundled-catalog` option adds an offline run that checks effective Embedded RocksDB options, imports and indexes the bundled actor catalog, and checks checkpointed shutdown. Its report includes sampled process RSS, workspace free space, and stage elapsed time. [Packaged QA](../../../scripts/fleetworks_qa_smoke.py) |
| Embedded desktop development image | A verified Linux x86_64 bundle is the only application content in the `fleetworks-native-embedded` Docker image. The desktop and companion run as separate processes under the same container user. The optional CI job retains a compressed Docker image and checksum in `Fleetworks-Embedded-Desktop-Docker-Archive-*`. [Build and use](../../../apps/fleetworks-desktop/README.md#embedded-desktop-in-docker) |
| `scripts/fleetworks_verify.py native-ui --agent` | Default `.agent-scratch/native-ui/selected-*/`, or new/empty `--output`; selected `.png`, `.tree.json`, optional `.trace.jsonl`, bounded command logs and `manifest.json` |

From the repository root, build a client-only package for a separately provisioned Distributed gateway or build the Embedded package with its exact-revision, matching-platform Assistant pack. [Native packaging options](../../../apps/fleetworks-desktop/README.md#build-and-backend-options) · [Verified offline packs](../../../deploy/inbox-qa.md#verified-offline-packs)

```sh
# Client-only package
python3 scripts/fleetworks_candidate.py build-native --agent --target host --profile debug \
  --without-companion
```

```sh
# Embedded package
python3 scripts/fleetworks_candidate.py build-native --agent --target host --profile debug \
  --with-companion --inbox-pack-archive "$FLEETWORKS_QA_PACK" \
  --inbox-pack-digests "$FLEETWORKS_QA_DIGESTS"
```

The bundled actor CSV retains its per-record provenance and license notices, including OpenSanctions’ noncommercial bulk-data terms. [OpenSanctions data terms](https://www.opensanctions.org/docs/commercial/exemption/)

The candidate helper streams build diagnostics on **stderr** and prints the validated app path and result metadata on **stdout**. Its `--open` mode preserves an already running app. A Quick Start source build stages the replacement before asking a matching app to quit and waiting for its companion to exit. Under the Quick Start lock, publication exchanges the entire verified output directory in one filesystem operation. After a process interruption, rerun Quick Start. It checks the old or new app and receipt together. A volume without atomic directory exchange support keeps the previous version and reports an error. Building, packaging, fixture generation, inspected captures and installed GUI approval are separate results.

Hosted packaging uses the checked pack for its exact source revision and target. Quick Start obtains a matching smoke-verified pack for a source build. With `--app-artifact <id> --rebuild-desktop`, it retains the hosted companion and its verified worker together. Older packless app receipts still support verification and replacement. [Mac Quick Start](../../../apps/fleetworks-desktop/README.md#macos-quick-start)

### Local IPC performance evidence

The packaged local-backend smoke retains its existing summary fields and adds a
`performance` record for the unchanged synthetic two-actor CSV. The fixture ID,
row and byte counts, and SHA-256 identify the workload. Compare results only with
matching fixture, platform, build profile, resource settings and index mode;
use the surrounding CI artifact and package manifest to bind the measurements
to their source revision, run and attempt.

Stage measurements separate seeding, reindex admission, restart/index recovery,
and search readiness. They use a monotonic client clock and include the relevant
submission, queueing, polling and readiness waits. Restart/index recovery also
includes companion startup and re-registration. Reusing existing index coverage
is explicitly distinguished from admitting a reindex job. Neither path measures
isolated index compute time, and a preserved job ID alone does not prove the job
was still running when shutdown began. The successful reader-visible search RPC
has its own elapsed measurement.

Per-operation RPC aggregates report bounded counts, total duration, maximum
duration and error outcomes for synchronous requests. These are client-observed
round trips, including backend work; they do not isolate IPC transport overhead.
Raw pipelined upload frames, handshake and shutdown frames are outside that RPC
aggregate. Deliberately rejected requests remain expected smoke coverage, so an
error response count alone is not evidence that the smoke failed.

On a caught smoke failure, `--output` retains the failed stage, exception type
and partial measurements while the command still exits unsuccessfully. The new
failure record excludes exception text and request payloads. A missing or failed
stage is not a successful zero-duration measurement. Full catalog seeding stays
behind `--full-bundled-catalog`; routine catalog staging and the manual 1 GiB
CSV benchmark remain separate workloads. This actor lifecycle smoke does not
measure model training or activation.

### Hosted artifacts and publication

[![PR checks and trusted publication](../../diagrams/native-release.svg)](../../diagrams/native-release.html)

| Event / stage | Output |
| --- | --- |
| PR first pass, targeting `dev`, `nightly` or `main` | Affected Linux x86_64 debug app and Rune PNG/tree evidence, plus selected AMD64 backend diagnostics |
| Early Mac jobs on same-repository Nightly PRs | Selected Intel and Apple Silicon debug app ZIPs, checksums, manifests and Rune evidence even when the offline Assistant smoke is outside the scope |
| Second pass for the matching head and base | Remaining backend and Web evidence and verified results for selected Mac apps. Produces Mac debug apps and Rune evidence when a successful exact-base first pass lacks matching Mac results |
| Trusted push to `nightly` / `dev` / `main` | Selected release-profile, versioned unsigned Mac ZIPs (Intel/Apple Silicon) and Linux x86_64 `.tar.gz` archives, with manifests and checksums |
| Native verification | Download by immutable artifact ID, require artifact digest, then verify ZIP / `.tar.gz` checksum/source/version/target/bundle identity without installing or launching |
| Selected Linux image verification | Native AMD64 + ARM64 build → exact-image-ID smoke → push verified digests and export `fleetworks-images-linux-{amd64,arm64}.tar.gz` + `.sha256`; `release-images-{amd64,arm64}.json` records source/version/image/archive identity. |
| Required checks pass | GitHub Release assets for selected native ZIPs, Linux image tarballs and Atlas BERT worker bundles (`atlas-bert-linux-{amd64,arm64}.tar.gz`); selected multiarchitecture GHCR image indexes with immutable version/full-SHA tags and `nightly` or `stable` aliases |

The publisher also attaches verified Assistant packs and digest receipts for Linux x86_64, Intel Mac and Apple Silicon when the Nightly release plan selects Inbox QA. [Release pack verification](../../../.github/scripts/publish_release.py)

Use the verified Mac ZIP for exact-revision Quick Start and matching-hardware review. Pass two waits for early Mac jobs in the matching first-pass run and uses their successful package and archive upload records. Deleting a preview after verification leaves that evidence available in GitHub Actions. [Mac package checks](ci.md#start-mac-packages-early)

Source checks and selected Mac verification gate trusted image staging. Artifact checks gate publication, and final **Fleetworks required** includes its result. `nightly` publishes prereleases/nightly images; `dev` and `main` share the stable channel. Publication and its verification scopes widen from the last published ancestor, so pending changes are covered; first publication selects all components, while docs-only changes skip products after a baseline. Pure RN Web UI changes select web checks and images for the second pass. [CI](ci.md) · [Version rules](versioning.md)

Published apps remain unsigned. Signing/notarization, minimum-macOS and matching-hardware GUI/Keychain evidence are separate; they are not implemented prerequisites for this automatic unsigned publication.

## Web: dependencies, compiler output and QA

Node 24/pnpm use the locked workspace dependencies. Next runs the React Compiler; `@argos/ui`, `@argos/intel` and `@argos/api-client` remain shared packages.

| Tool / path | Role |
| --- | --- |
| `node_modules/` | Installed dependencies and tool caches; not a deployable site |
| `pnpm --dir apps/web-desktop build` → `apps/web-desktop/.next/` | Intel Web's Next server output, static chunks, generated types and cache |
| `ARGOS_WEB_TEST_DEV=1` → `.agent-scratch/next-web-tests/` | Isolated Next dev or authorized production-build output; matching build/check/browser commands use this same mapping |
| `apps/web-desktop/.next/dev/lock`, `.agent-scratch/next-web-tests/dev/lock` | Active dev locks; build locking uses `<selected-output>/lock`. A different port does not isolate output. Never remove a user's lock |
| `pnpm typecheck`, `pnpm lint` | TypeScript `--noEmit` / ESLint diagnostics; no runnable JS product. Next's incremental TypeScript work may retain `.tsbuildinfo` |
| `pnpm test`, `pnpm test:live` | Vitest component/adapter and Node transport QA; console results, optional requested coverage reports, no deployed service artifact |
| `pnpm test:e2e` | Playwright default `test-results/` or explicit `--output`; retained failure traces. Default reporter is console, HTML report only when selected |
| `tests/web/<spec>-snapshots/` | Maintained screenshot reference PNGs; changes require deliberate inspection |
| `ARGOS_WEB_CAPTURE_DIR` | Screenshot-gate capture override; default `.agent-scratch/tester-gate/screenshots` |

Use `ARGOS_WEB_PROFILE=dev ARGOS_WEB_TEST_DEV=1` for the isolated repository dev browser loop. Preserve the user's frontend and normal `.next`. [Browser checks](react-ui-testing.md)

## Linux images, archives and generated classifier code

Run the Bake commands from the repository root with `VERSION` set from `version.txt`. [Deployment build commands](../../../deploy/README.md)

| Tool / target | Output and location |
| --- | --- |
| Docker Buildx/BuildKit | Builder-managed layers/caches; Rust builder `/src/target` is **inside the builder**, separate from host `target/agents`. Native dependencies use per-architecture cache mounts |
| `docker buildx bake -f deploy/docker-bake.hcl --load backend` | Loads the Distributed `runtime`, `surrealdb` and `search-index` images into Docker |
| `docker buildx bake -f deploy/docker-bake.hcl --load web` | Loads the independent Intel Web server image into Docker. The `server` Bake group builds all four images |
| Image names | `fleetworks-runtime`, `fleetworks-surrealdb`, `fleetworks-search-index`, `fleetworks-web`; explicit review tags or `local`/version aliases. Build output lives in the selected exporter/image store, not a host Cargo directory |
| `runtime` / `search-index` | **Inside image:** `/usr/local/bin/argos-api-host` / `/usr/local/bin/fleetworks-search-index`; the service host selects roles. `surrealdb` packages the pinned database, `web` packages Next output/server dependencies |
| `scripts/fleetworks_candidate_images.py pack --directory <dir>` | Optional **manual export**: `<dir>/images.tar.gz`, `images.tar.gz.sha256`, `images.json`. The helper also supplies shared image inspection/smoke and `save_images` functions used by `release_images.py` to export `fleetworks-images-linux-{amd64,arm64}.tar.gz` during trusted release staging. |
| `pnpm build:classifier` (historical contract fixtures) | Generated source assets under `crates/argos-osint-core/assets/classifier/`: `natural-classifier.js`, `natural-bayes.patch`, `source-manifest.json`, `bundle-identity.rs` |
| Optional Linux Rust-BERT worker | `tools/atlas-bert` is a separate LibTorch workspace, not the macOS client. Its Linux verification helper uses the agent debug graph with `--agent`, or `<output>/cargo-target/` otherwise; the [standalone release recipe](classifier.md#linux-deployment-and-retained-standalone-worker-setup) uses `target/atlas-bert/release/argos-atlas-bert` |
| Linux worker bundle helper | `tools/atlas-bert/scripts/verify_linux.py` writes selected `<output>/bundle/{bin,model,python,licenses}`, `manifest.json`/`SHA256SUMS` inside the bundle, `atlas-bert-linux-{amd64,arm64}.tar.gz`, `evidence.json` and bounded logs. It checks native Linux architecture, libraries and checkpoint inference. An explicit AMD64 proof adds the frozen candidate and held-out report under `proof/candidate/` |
| Historical classifier tools | Node/esbuild adapt the archived Natural/Apparatus inputs under `.agent-scratch/classifier-build-input/`. `pnpm check:classifier` verifies their provenance. Shipping builds exclude the archived engine. |

The Distributed runtime builds `argos-api-host` with `--no-default-features --features server,nlp,classifier`. Its Docker build copies the server source inputs and the manifests Cargo needs for workspace resolution. The runtime reaches the separate `search-index` image over HTTP. That image links Tantivy. The Embedded companion enables the in-process adapter through its `embedded` feature. Hosted build graph checks enforce the engine-free desktop, separate Distributed search service and retained Embedded adapter. [Docker build stages](../../../deploy/Dockerfile) · [API host features](../../../services/api-host/Cargo.toml) · [CI checks](ci.md)

Atlas NLP and classifier roles reuse the runtime image. Their architecture-matched worker, libraries and model remain separately staged deployment inputs.

[Bake definitions](../../../deploy/docker-bake.hcl) · [Dockerfile](../../../deploy/Dockerfile) · [Classifier builder](../../../scripts/build_classifier_bundle.mjs) · [Candidate/release policy](versioning.md#release-candidates)

## Persistent data is not build output

| Location | Keep separate |
| --- | --- |
| `~/.fleetworks/` | Protected identity, non-secret `.native-pairing.json` references/recovery and retained operator file references. [Pairing](native-connections.md#pairing-and-keychain-agreed-target) stores polling/access secrets in macOS Keychain; neither is build output. |
| `.agent-scratch/native-review/<name>/` | An isolated **deployment**, despite its scratch location: private `secrets/`, `config/`, `storage/{surrealdb,jobs,search-index}`, `staged-datasets/`, `models/`, logs and deployment metadata |
| `compose.env` with `--root-env` | Private ignored configuration pointing to retained deployment data; not generated code or disposable compilation cache |

Stop retains deployment data. Never clean user/global caches, active outputs, locks, credentials or unresolved evidence to free build space. Inspect ownership and reserve capacity first; cleanup follows [cache hygiene](contributing.md#build-cache-hygiene), not filename guesses.
