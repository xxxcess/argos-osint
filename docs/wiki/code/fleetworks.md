# Fleetworks

[Code route](index.md) · [Architecture](architecture.md) · [Deployment guide](../../../deploy/README.md) · [Watch](watch.md)

Fleetworks is a local-first AI intelligence workstation for exploring data, connecting evidence, and investigating security-relevant activity. Use the [product identity](../concepts/product-identity.md) for application areas and supporting evidence. The [Vigil availability guide](../concepts/product-identity.md#vigil) identifies revisions that expose its app launcher, collection, and tools.

Fleetworks Desktop is the API-only macOS and Linux x86_64 control hub. The left rail opens Data, Vault, Roles, Tools and Jobs. Select the Home avatar to open **Workstation Status**. Open **Data** and select an ingested dataset for [Dataset Intelligence](dataset-analysis.md). The startup wizard guides workstation health review. The health checklist follows the selected backend and includes Atlas BERT inference for Distributed. **Health** summarizes the applicable checks and collapses when they are ready. Each expanded row offers a matching icon action, including actor search or index progress when available. **Seed actors** opens the actor CSV wizard in Data. In Embedded mode, the fixed bottom-left **Workstation** avatar opens **Choose folder** upward. The Distributed cloud appears above **Choose folder** while Embedded is connected. **Seed actors** appears below **Choose folder** when the catalog needs data. After selecting a folder, the bottom-right **Connect** avatar shows cumulative status and opens the Embedded start or stop control above it. With Distributed selected, open **Connect** to reach the cloud action. **Settings → General → Backend** shows connection and runtime details. **Settings → Computer** holds Embedded Assistant and resource settings. The Inbox shows notifications and a grounded QA transcript when backend inference is enabled. The transcript places the backend’s observed execution phases and available recovery actions beneath the submitted question. Backend resources remain shared within permissions, while activity is attributed to the registered workstation. Embedded startup requires an explicit action. Operators manage Distributed and Intel Web separately. [Native connections](native-connections.md) · [Protected identity](native-workspaces.md) · [Design system](native-design-system.md) · [Native build and fixture guide](../../../apps/fleetworks-desktop/README.md)

Distributed Linux domain services share the network datastore. Jobs exclusively owns its SQLite operational logs and embedded RocksDB queue; [actor discovery](actor-search.md) has a separate private Tantivy service. The [isolated native-review deployment](../../../deploy/README.md) builds backend-only images and leaves web/client launch independent. Backend network readers accept explicit current-format configuration and saved credentials; they do not migrate historical files or revive environment provider keys during ordinary reads.

Venture, the six Fleetworks terminal clients and the legacy `argos` executable are retired. Use the native app, Intel Web and direct Docker deployment. Historical terminal evidence is retained under the [retirement disposition](../../archive/cli-retirement.md); it is not a current startup recipe.

[![Fleetworks service boundaries](../../diagrams/fleetworks.svg)](../../diagrams/fleetworks.html)

## Follow workstation activity

**Health** groups the current status check cards into pages. Use the chevrons or page dots to reach more checks. The Datastore card shows the selected Embedded folder's measured size. Actor catalog shows the total record count, and Actor search shows the records indexed in the serving generation.

**Active work** sits beside **Needs attention** below **Health** in wide windows. Narrow windows stack the two panels. **Apps** follows on authorized Embedded workstations. Launch [Vigil](watch.md) or start or resume [BBK](bbk.md) there. **Activity** appears below Apps.

**Active work** previews up to six authorized jobs through its own workstation-scoped query, grouped by recovery, progress, and waiting. It keeps the Jobs page's filters and selection independent. Use **View jobs** for the full Jobs page or open a preview row for its details. A completed analysis can offer **Review product**. **Needs attention** connects current import failures, job failures, health checks and Vigil findings to their recovery or review actions. **Run monitor** in a private job shows recorded timing, reported stage states, and a link to the operational logs.

**Activity** shows local observations of connection, health, job, and Assistant lifecycle changes. Each row shows the local time with AM or PM and a short elapsed label beneath it. Activity starts with five matching records and loads five more as you scroll to the bottom. Use the filters and search to find retained events, then expand a row for context. The Tools filter selects tool jobs from the same feed. Scroll away from the latest events to keep your reading position and select **Return to live** to catch up. Opening these rows leaves Inbox unread counts alone. A scope change clears prior observations.

## Build and connect the native app

The [native connection guide](native-connections.md#backend-types-and-parity) describes both backend types and their shared contracts. [Verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md) distinguishes implemented behavior from pending runtime/platform evidence.

On macOS, Quick Start builds the app and companion from `nightly`, an open PR targeting `nightly`, or a commit. Select a workstation folder and choose **Start Embedded** to launch the companion. Automation can explicitly select the default folder with `--start-embedded`. [macOS Quick Start](../../../apps/fleetworks-desktop/README.md#macos-quick-start)

For manual Embedded packaging on macOS or Linux x86_64, supply the verified Assistant pack and digest receipt that match the checkout revision and target. [Pack verification](../../../deploy/inbox-qa.md)

```sh
python3 scripts/fleetworks_candidate.py build-native --target host --profile debug \
  --inbox-pack-archive "$FLEETWORKS_QA_PACK" --inbox-pack-digests "$FLEETWORKS_QA_DIGESTS"
```

The helper prints the complete `.app` (macOS) or bundle directory (Linux) and manifest paths. Add `--open` to launch the app. Select **Default folder** or a saved workstation folder to start the bundled Embedded companion and make **Connect** available. On first launch, **Continue offline** reaches Status without starting Embedded. Use **Workstation → Choose folder** when you are ready to select a folder. For a managed gateway, open **Workstation** on Status and select the cloud avatar above **Choose folder** while Embedded is connected. With Distributed selected, open the bottom-right **Connect** avatar to find the cloud. Enter the gateway URL and choose **Connect**. The operator approves the displayed request and code. The app authenticates, saves access in Keychain or Secret Service (or process memory in session-only mode) and registers the installation. Saved access reconnects to that exact origin and deployment.

To start or stop Embedded, open the bottom-right **Connect** avatar on Status. Its power avatar opens the folder chooser to start Embedded or asks you to confirm **Stop Embedded**. **Workstation → Choose folder** also opens the full chooser, including **Add folder**. Closing the chooser without a backend selection returns to the current session. Explicit `--api-origin` and `--api-token-file` still select operator/headless file mode. [Connection flow](native-connections.md)

Protected settings initialize without creating a default child. The opaque backend workstation ID is the Connect ID; optional mutable IP metadata does not define identity. New contexts and activity queries contain no workspace narrowing. Existing folders and immutable historical origins remain preserved. [Identity ownership](native-workspaces.md)

**Settings → Computer** has the Embedded **Assistant** switch and independent CPU, memory, and disk limits. Each share starts at 40% and can be changed to 60% or 80%. With resource admission available, the companion can adopt saved limits at safe checkpoints while it runs. [How Embedded applies the shares](native-connections.md#embedded-resource-settings)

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

Pass `--platform-display-name "<name>"` with `--role bootstrap` to label this backend. Clients show it on the Home control, with **Backend** as the fallback. It takes 1–64 printable characters (at most 256 UTF-8 bytes), with no control characters. Leaving the flag out keeps any stored name. The name is never taken from the host's OS, chip, hostname or address, and renaming keeps the deployment ID.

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
