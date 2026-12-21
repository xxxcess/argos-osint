# Fleetworks

[Code route](index.md) · [Architecture](architecture.md) · [Deployment guide](../../../deploy/README.md) · [Watch](watch.md)

Fleetworks is a local-first AI intelligence workstation for exploring data, connecting evidence, and investigating security-relevant activity. Use the [product identity](../concepts/product-identity.md) for application areas and supporting evidence. The [Vigil availability guide](../concepts/product-identity.md#vigil) identifies revisions that expose its app launcher, collection, and tools.

Fleetworks Desktop is the API-only macOS and Linux x86_64 workstation inside Venture. The product rail opens Home, Workstation, BBK and Vigil. Workstation has **Today**, **Data**, **Actors**, **Jobs** and **System**. Data opens Studio for dataset search, CSV ingestion and source collections. System groups Tools, Roles, Vault and connection controls. **Settings → Workstation** holds connection, resources and Embedded Assistant controls. The right context area holds Inbox, Assistant and **Host Pulse**. Backend resources are shared within permission and activity is attributed to a registered workstation. [Native design](native-design-system.md) · [Native build and fixture guide](../../../apps/fleetworks-desktop/README.md)

Distributed Linux domain services share the network datastore. Jobs exclusively owns its SQLite operational logs and embedded RocksDB queue; [actor discovery](actor-search.md) has a separate private Tantivy service. The [isolated native-review deployment](../../../deploy/README.md) builds backend-only images and leaves web/client launch independent. Backend network readers accept explicit current-format configuration and saved credentials; they do not migrate historical files or revive environment provider keys during ordinary reads.

[Venture](suite.md) is the native suite and application library. The six Fleetworks terminal clients and the legacy `argos` executable remain retired. Use the native app, Intel Web and direct Docker deployment. Historical terminal evidence is retained under the [retirement disposition](../../archive/cli-retirement.md); it is not a current startup recipe.

[![Fleetworks service boundaries](../../diagrams/fleetworks.svg)](../../diagrams/fleetworks.html)

## Follow workstation activity

**Today** summarizes workstation health and offers actions for issues that need attention. Expand the checks to see issues first. Use the dots below the row to page through the remaining checks. **Needs attention** shows up to three authorized issues, alongside **Active work** on wide windows and stacked on compact ones. **Continue working** restores authorized targets. Expand **Recent activity** to see retained changes. **Inbox** tracks explicit source review independently of notice unread state. Select a source again to clear the filter. The loaded total includes all sources. With `studio.reviews.v2`, the queue restores reopened findings and keeps the run reminder until every reviewable finding is accounted for. Older companions and incomplete review pages retain a reminder when the remaining count is unknown. Use **Jobs** for a scoped run, progress and logs.

Wide Jobs uses aligned Name, App, State and Details columns, while compact layouts keep grouped rows. The run monitor shows recorded progress and the available guarded actions above Logs. Actor connections and dossier views keep the authorized source and selected record visible. Switch between the relationship graph and the accessible list without losing the selection.

Open [Studio](dataset-analysis.md) to analyze datasets, authorized BBK session data and Vigil observations. Use the **BBK** or **Vigil** product tab to launch either standalone app for play, observation or replay. Fresh results keep the Inspector closed. Select evidence or an authorized contextual action to open it, with a named return when the Inspector needs the full pane.

## Build and connect the native app

[Download Venture](https://xxxcess.github.io/noziro/) for macOS (Apple silicon or Intel) or Linux x86_64. Check the [changelog](https://xxxcess.github.io/noziro/#changes) for highlights or browse the [engineering release archives](https://github.com/xxxcess/argos-osint/releases) for a specific build.

Choose **Download Venture nightly** for a self-contained preview. On macOS 14 or later, open the DMG and drag Venture into Applications. Apple has not notarized this preview. On Linux x86_64 with glibc 2.39 or later, open the downloaded file with Python 3 and Tk, or run `python3 <downloaded-file>.run --install` as your regular user.

Open **Home → My apps** in Venture. Choose **Install** for BBK or Vigil, then **Play Classic** or **Launch Vigil**. A running app offers **Focus**. The Nightly bootstrap includes both installers. BBK works offline. Vigil can open offline and requires a registered Embedded workstation and scope confirmation for live activity. **Open Studio** on the package detail uses the supported Workstation collection. In full Nightly builds, open Workstation, choose a workspace and start Embedded, then enable Assistant in Settings. [Suite installation and updates](suite.md)

The [native connection guide](native-connections.md#backend-types-and-parity) describes both backend types and their shared contracts. [Verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md) distinguishes implemented behavior from pending runtime/platform evidence.

On macOS, Quick Start builds the app and companion from `nightly`, an open PR targeting `nightly`, or a commit. Select a workstation folder and choose **Start Embedded** to launch the companion. Automation can explicitly select the default folder with `--start-embedded`. [macOS Quick Start](../../../apps/fleetworks-desktop/README.md#macos-quick-start)

For manual Embedded packaging on macOS or Linux x86_64, supply the verified Assistant pack and digest receipt that match the checkout revision and target. [Pack verification](../../../deploy/inbox-qa.md)

```sh
python3 scripts/fleetworks_candidate.py build-native --target host --profile debug \
  --inbox-pack-archive "$FLEETWORKS_QA_PACK" --inbox-pack-digests "$FLEETWORKS_QA_DIGESTS"
```

The helper prints the complete `.app` (macOS) or bundle directory (Linux) and manifest paths. Add `--open` to launch the app. **Continue offline** reaches Today without starting Embedded. Use **Workstation → Choose folder** and explicitly choose **Start Embedded** when ready. Choose **Stop Embedded** from the switcher and confirm to stop the companion. Explicit `--api-origin` and `--api-token-file` select operator/headless file mode.

For a managed gateway, open **Settings → Workstation → Pair Distributed…**. Enter the gateway URL and select **Request pairing**. The operator approves the displayed request and code. The app registers the installation and saves access for that exact origin and deployment in the platform keyring, or process memory after eligible explicit session-only recovery. [Connection flow](native-connections.md)

Protected settings initialize without creating a default child. The opaque backend workstation ID is the Connect ID; optional mutable IP metadata does not define identity. New contexts and activity queries contain no workspace narrowing. Existing folders and immutable historical origins remain preserved. [Identity ownership](native-workspaces.md)

**Settings → Workstation** has the Embedded **Assistant** switch and independent CPU, memory, and disk limits. Each share starts at 40% and can be changed to 60% or 80%. With resource admission available, the companion can adopt saved limits at safe checkpoints while it runs. [How Embedded applies the shares](native-connections.md#embedded-resource-settings)

<a id="launch-the-compose-stack"></a>

## Launch a Distributed backend with Compose

Use the [standalone backend recipe](../../../deploy/README.md#isolated-native-backend-review): one command auto-detects host platform / initializes `native-local` on port `18091` when missing, builds the backend service images, redeploys the Docker Compose containers, and triggers the native app build on supported macOS (`x86_64-apple-darwin` or `aarch64-apple-darwin`) and Linux x86_64 (`x86_64-unknown-linux-gnu`) hosts:

```sh
python3 deploy/native_review.py up
```

`native_review.py up` preserves existing credentials/data (and never overwrites an existing root `compose.env`), checks the Docker context and daemon architecture against `PLATFORM`, builds the `backend` Bake group (`runtime`, `surrealdb`, `search-index`), stops and recreates the Compose containers with `--force-recreate --detach --wait`, and runs `python3 scripts/fleetworks_candidate.py build-native --target host --profile debug --without-companion --open` on supported macOS and Linux x86_64 hosts (pass `--backend-only` to skip the native step; unsupported hosts such as Linux ARM64 skip it cleanly). Edit the private, Git-ignored root `compose.env` for local settings and keep the same Compose project for `ps`, `logs` and `down`. Stop preserves data; no startup resets configuration or rotates credentials.

Optional Intel Web and Atlas services require explicit deployment configuration. The browser authenticates its Connect form with an already registered Connect ID; the ID alone grants no authority. The registered Distributed API accepts Atlas collection requests when a worker is advertised. [Deployment](../../../deploy/README.md) · [Atlas](../../../deploy/atlas-dispatch.md)

## Run the network API and workers

Build the service host with network storage enabled.

```sh
cargo build --locked -p argos-api-host --no-default-features --features server,nlp,classifier
```

The service host compiles the embedded RocksDB queue. Linux source builds need `libclang-dev`; macOS builds need Xcode or its Command Line Tools. Set `LIBCLANG_PATH` when using a nonstandard LLVM installation. Client-only builds do not compile this engine.

Set `FLEETWORKS_WORKSPACE` and `ARGOS_HOME` to the same absolute workspace path. Set `FLEETWORKS_STORAGE_URL` to the SurrealDB `ws://` origin on a private network or `wss://` origin for TLS. The namespace, database, and runtime username default to `fleetworks`. Use `FLEETWORKS_STORAGE_NAMESPACE`, `FLEETWORKS_STORAGE_DATABASE`, and `FLEETWORKS_STORAGE_USERNAME` to override them.

Run `argos-api-host --role bootstrap` before serving against the authenticated datastore. It applies the schema and creates the database-scoped Editor account. Set `FLEETWORKS_STORAGE_ROOT_PASSWORD_FILE` and `FLEETWORKS_STORAGE_PASSWORD_FILE` to files containing the bootstrap and runtime passwords. The root username defaults to `root` and can be set with `FLEETWORKS_STORAGE_ROOT_USERNAME`. Use a randomly generated 32–256 character runtime password with letters, digits, or `-._~`. Keep the runtime password file across restarts. A new in-memory server starts with a new database identity.

Pass `--platform-display-name "<name>"` with `--role bootstrap` to label this backend. Clients can show it in workstation connection controls, with **Backend** as the fallback. It takes 1–64 printable characters (at most 256 UTF-8 bytes), with no control characters. Leaving the flag out keeps any stored name. The name is never taken from the host's OS, chip, hostname or address, and renaming keeps the deployment ID.

Then run the host with `--role api`, `--role worker` and `--role brief-worker` using the runtime credentials. The API additionally needs a purpose-scoped `FLEETWORKS_API_CREDENTIALS_FILE` manifest, matching access scope/epoch and `FLEETWORKS_API_ALLOWED_HOSTS`. The latter is a comma-separated list of exact Host authorities, such as `127.0.0.1:8080,localhost:8080`. Set `FLEETWORKS_API_ALLOWED_ORIGINS` to the allowed browser origins. The API binds to loopback unless `FLEETWORKS_API_BIND` is set explicitly. Both worker roles run without an HTTP listener.

Standalone private services use the same workspace and network storage settings. Start each with `argos-api-host --role <role>` and set `FLEETWORKS_<SERVICE>_BIND` and `FLEETWORKS_<SERVICE>_ALLOWED_HOSTS`, where `<SERVICE>` is the uppercase role name. Share each bearer file between the service and its callers. The direct Compose recipe provisions these connections explicitly.

| Role | Responsibility | Shared bearer variable |
| --- | --- | --- |
| `brain` | Actor dossiers, retained briefs and actions, Related articles, topology | `FLEETWORKS_INTERNAL_TOKEN_FILE` |
| `tools` | Tool catalog, submission and results | `FLEETWORKS_TOOLS_TOKEN_FILE` |
| `control` | Model defaults, Profile and configuration exports | `FLEETWORKS_CONTROL_TOKEN_FILE` |
| `jobs` | Job reads, retry, cancel, stop, delete, and SQLite operational logs | `FLEETWORKS_JOBS_TOKEN_FILE` |
| `execution` | Retained API-key model attempts | `FLEETWORKS_EXECUTION_TOKEN_FILE` |

Set `FLEETWORKS_BRAIN_ORIGIN`, `FLEETWORKS_TOOLS_ORIGIN`, `FLEETWORKS_CONTROL_ORIGIN`, and `FLEETWORKS_JOBS_ORIGIN` on the gateway. Set `FLEETWORKS_EXECUTION_ORIGIN` on Brain, the worker and brief worker. The gateway owns live event streams; the brief worker owns stage validation and publication. Profile identifies Control's process, while gateway readiness identifies the gateway.

Execution resolves captured provider accounts from workspace configuration and streams progress and results. Its callers load route metadata without provider API keys and cannot write `auth.json`; local endpoints and the ChatGPT subscription execute in the caller. Role-default edits apply to new work, and endpoint changes invalidate captured routes. Callers own retries and validation.

With the Atlas overlay, `atlas-worker` consumes Jobs-owned embedded queue deliveries after SurrealDB records the transitional job and outbox transaction. Stored job revisions and database identity govern cancellation, retries and completed-run replay. The `nlp` and `classifier` roles accept authenticated requests. The classifier role supplies the configured Atlas BERT inference model. Operators train and explicitly activate candidates through the backend. Historical Native Jobs retain their original Natural classifier receipts. [Classifier lifecycle](classifier.md)

## Rollout status

| Area | Implemented behavior |
| --- | --- |
| Native app and workstation identity | URL-only pairing, origin-bound Keychain access, stable workstation Connect ID and scoped request context |
| Direct Docker backend | Independently provisioned purpose credentials, private services, workers and persistent stores |
| Atlas | Durable dispatch and replay, separate NLP/Rust-BERT services, shared daily NewsAPI quota in SurrealDB |
| Brain and Intel | Canonical actor discovery, dossiers, retained briefs and publication recovery; explicit seed maintenance |
| Tools, Vault, and Roles | Searchable tool and key grids, masked tool-provider key editing, and shared model routing defaults with confirmed revisions |
| Jobs | Workstation membership before rows/counts/pagination, private-safe logs and explicitly authorized actions |

Installed-app, matching-hardware accessibility, both Mac architectures and real backend integration require their own recorded evidence. Retirement was explicitly authorized; it does not close those verification gaps or the separate production scheduler migration. [Native verification](native-verification.md) · [CI](ci.md#fleetworksyml--scoped-branch-checks)

## Verification

Use [the network smoke](../../../scripts/fleetworks_network_smoke.py) with the built host and the repository-pinned SurrealDB 3.3.4 binary. It creates isolated memory and disk fixtures and checks authenticated startup, retained routes and restart behavior.

## Operational persistence migration

The Jobs process exclusively opens `FLEETWORKS_JOBS_SQLITE_PATH` (default: `<workspace>/storage/jobs/jobs.sqlite3`). Compose mounts `storage/jobs/` only into Jobs at `/var/lib/fleetworks-jobs`; other processes use its authenticated HTTP endpoint. WAL mode and FULL synchronization persist acknowledged writes. Stop retains the database.

Standalone operational logs use SQLite; investigation traces and transactional job lifecycle events retain their domain storage. Job scheduling, leases, attempts, recovery and Profile telemetry still use SurrealDB. The SQLite crate supplies scheduling primitives, but production scheduler cutover is pending the domain handoff/fencing port. Setup uses a fresh deployment with new operational stores and no existing-job migration prerequisite.

Jobs already owns the embedded RocksDB delivery queue. The target pairs it with SQLite job state. See [ownership, rollout scopes and acceptance](jobs-persistence.md) before treating the scheduler migration as complete.
