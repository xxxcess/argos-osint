# Fleetworks

[Code route](index.md) · [Architecture](architecture.md) · [Deployment guide](../../../deploy/README.md)

Fleetworks Desktop is the API-only macOS and Linux x86_64 control hub. Its sidebar lists Actor Maintenance, Search, Tool Box, Model Assignments and Jobs & Logs. The startup wizard guides actor seeding, indexing and workstation health review. The health checklist follows the selected backend and includes Atlas BERT inference for Distributed. The sidebar opens Workstation Status and Workstation Settings. Workstation Status opens with the status checks expanded. Each row offers a matching icon action, including actor search or index progress when available. **Settings → General** shows the app name and version, **Settings → Connection** walks through Embedded and Distributed setup, and **Settings → Resources** configures Embedded CPU, memory, and disk shares. The Inbox shows notifications and a grounded QA transcript when backend inference is enabled. Backend resources remain shared within permissions, while activity is attributed to the registered workstation. Start with [native connections](native-connections.md), [protected identity](native-workspaces.md), the [design system](native-design-system.md) and [native build/fixture guide](../../../apps/fleetworks-desktop/README.md). Embedded startup requires an explicit action. Operators manage Distributed and Intel Web separately.

Distributed Linux domain services share the network datastore. Jobs exclusively owns its SQLite operational logs and embedded RocksDB queue; [actor discovery](actor-search.md) has a separate private Tantivy service. The [isolated native-review deployment](../../../deploy/README.md) builds backend-only images and leaves web/client launch independent. Backend network readers accept explicit current-format configuration and saved credentials; they do not migrate historical files or revive environment provider keys during ordinary reads.

Venture, the six Fleetworks terminal clients and the legacy `argos` executable are retired. Use the native app, Intel Web and direct Docker deployment. Historical terminal evidence is retained under the [retirement disposition](../../archive/cli-retirement.md); it is not a current startup recipe.

[![Fleetworks service boundaries](../../diagrams/fleetworks.svg)](../../diagrams/fleetworks.html)

## Build and connect the native app

The [native connection guide](native-connections.md#backend-types-and-parity) describes both backend types and their shared contracts. [Verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md) distinguishes implemented behavior from pending runtime/platform evidence.

On macOS, Quick Start builds the app and companion from `nightly`, an open PR targeting `nightly`, or a commit. Use `--start-embedded` to start the companion in the private Quick Start profile after launch. [macOS Quick Start](../../../apps/fleetworks-desktop/README.md#macos-quick-start)

For manual packaging on macOS or Linux x86_64, run the candidate helper.

```sh
python3 scripts/fleetworks_candidate.py build-native --target host --profile debug
```

The helper prints the complete `.app` (macOS) or bundle directory (Linux) and manifest paths. Add `--open` to launch the app. Select a workstation folder to start the bundled Embedded companion. For a managed gateway, open **Settings → Connection**, switch to **Distributed**, enter its URL and choose **Connect**. The operator approves the displayed request and code. The app authenticates, saves access in Keychain or Secret Service (or process memory in session-only mode) and registers the installation. Saved access reconnects to that exact origin/deployment. Explicit `--api-origin` + `--api-token-file` retains operator/headless file mode. [Connection flow](native-connections.md)

Protected settings initialize without creating a default child. The opaque backend workstation ID is the Connect ID; optional mutable IP metadata does not define identity. New contexts and activity queries contain no workspace narrowing. Existing folders and immutable historical origins remain preserved. [Identity ownership](native-workspaces.md)

**Settings → Resources** sets independent CPU, memory, and disk shares for the Embedded companion. Each starts at 40% and can be changed to 60% or 80%. The saved shares take effect the next time Embedded starts. [How Embedded applies the shares](native-connections.md#embedded-resource-settings)

<a id="launch-the-compose-stack"></a>

## Launch a Distributed backend with Compose

Use the [standalone backend recipe](../../../deploy/README.md#isolated-native-backend-review): one command auto-detects host platform / initializes `native-local` on port `18091` when missing, builds the backend service images, redeploys the Docker Compose containers, and triggers the native app build on supported macOS (`x86_64-apple-darwin` or `aarch64-apple-darwin`) and Linux x86_64 (`x86_64-unknown-linux-gnu`) hosts:

```sh
python3 deploy/native_review.py up
```

`native_review.py up` preserves existing credentials/data (and never overwrites an existing root `compose.env`), checks the Docker context and daemon architecture against `PLATFORM`, builds the `backend` Bake group (`runtime`, `surrealdb`, `search-index`), stops and recreates the Compose containers with `--force-recreate --detach --wait`, and runs `python3 scripts/fleetworks_candidate.py build-native --target host --profile debug --open` on supported macOS and Linux x86_64 hosts (pass `--backend-only` to skip the native step; unsupported hosts such as Linux ARM64 skip it cleanly). Edit the private, Git-ignored root `compose.env` for local settings and keep the same Compose project for `ps`, `logs` and `down`. Stop preserves data; no startup resets configuration or rotates credentials.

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

Then run the host with `--role api`, `--role worker`, `--role brief-worker`, and `--role native-worker` using the runtime credentials. The API additionally needs a purpose-scoped `FLEETWORKS_API_CREDENTIALS_FILE` manifest, matching access scope/epoch and `FLEETWORKS_API_ALLOWED_HOSTS`. The latter is a comma-separated list of exact Host authorities, such as `127.0.0.1:8080,localhost:8080`. Set `FLEETWORKS_API_ALLOWED_ORIGINS` to the allowed browser origins. The API binds to loopback unless `FLEETWORKS_API_BIND` is set explicitly. Worker roles (`worker`, `brief-worker`, `native-worker`) run without an HTTP listener. Additional host modes include `--role local-ipc` (Embedded companion over an inherited unnamed Unix socket), `--role combined` (all-in-one local service mode), and administrative CLI roles: `--role seed-actors` plus the Atlas BERT admin roles (`atlas-bert-revision`, `atlas-bert-activate`, `atlas-bert-provider-mapping`, `atlas-bert-review-export`, `atlas-bert-review-import`, and `atlas-bert-recalibrate`).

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

With the Atlas overlay, `atlas-worker` consumes Jobs-owned embedded queue deliveries after SurrealDB records the transitional job and outbox transaction. Stored job revisions and database identity govern cancellation, retries and completed-run replay. The `nlp` and `classifier` roles accept authenticated requests. The classifier role supplies the configured Atlas BERT inference model. Operators train, export/import review sets, recalibrate and explicitly activate candidates through the backend (`atlas-bert-*` admin roles). Historical Native Jobs retain their original Natural classifier receipts. [Classifier lifecycle](classifier.md)

## Rollout status

| Area | Implemented behavior |
| --- | --- |
| Native app and workstation identity | URL-only pairing, origin-bound macOS Keychain or Linux D-Bus Secret Service access (with explicit Linux session-only mode), stable workstation Connect ID and scoped request context |
| Direct Docker backend | Independently provisioned purpose credentials, private services, workers and persistent stores |
| Atlas | Durable dispatch and replay, separate NLP/Rust-BERT services, shared daily NewsAPI quota in SurrealDB |
| Brain and Intel | Canonical actor discovery, dossiers, retained briefs and publication recovery; explicit seed maintenance |
| Tools and Model Assignments | Provider/service cards, protected inline keys, shared routing defaults and confirmed revisions |
| Jobs & Logs | Workstation membership before rows/counts/pagination, private-safe logs and explicitly authorized actions |

Installed-app, matching-hardware accessibility, both Mac architectures and real backend integration require their own recorded evidence. Retirement was explicitly authorized; it does not close those verification gaps or the separate production scheduler migration. [Native verification](native-verification.md) · [CI](ci.md#fleetworksyml--scoped-branch-checks)

## Verification

Use [the network smoke](../../../scripts/fleetworks_network_smoke.py) with the built host and the repository-pinned SurrealDB 3.3.4 binary. It creates isolated memory and disk fixtures and checks authenticated startup, retained routes and restart behavior.

## Operational persistence migration

The Jobs process exclusively opens `FLEETWORKS_JOBS_SQLITE_PATH` (default: `<workspace>/storage/jobs/jobs.sqlite3`). Compose mounts `storage/jobs/` only into Jobs at `/var/lib/fleetworks-jobs`; other processes use its authenticated HTTP endpoint. WAL mode and FULL synchronization persist acknowledged writes. Stop retains the database.

Standalone operational logs use SQLite; investigation traces and transactional job lifecycle events retain their domain storage. Job scheduling, leases, attempts, recovery and Profile telemetry still use SurrealDB. The SQLite crate supplies scheduling primitives, but production scheduler cutover is pending the domain handoff/fencing port. Setup uses a fresh deployment with new operational stores and no existing-job migration prerequisite.

Jobs already owns the embedded RocksDB delivery queue. The target pairs it with SQLite job state. See [ownership, rollout scopes and acceptance](jobs-persistence.md) before treating the scheduler migration as complete.
