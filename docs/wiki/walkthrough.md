# Walk through the repository

[Repository map](../index.md) · [Wiki routes](index.md)

Follow these routes from setup to implementation.

[![Native setup and workstation browser connection](../diagrams/native-connections.svg)](../diagrams/native-connections.html)

## What this repository is

Fleetworks is a local-first AI intelligence workstation for exploring data, connecting evidence, and investigating security-relevant activity. The macOS and Linux x86_64 desktop opens a private Embedded companion or pairs to an independently deployed Distributed gateway. [Product identity and capability evidence](concepts/product-identity.md)

Start with the [README](../../README.md), [concepts](concepts/index.md), and [glossary](concepts/glossary.md). Follow the [code map](code/index.md) and [diagrams](../diagrams.md) for implementation.

## Run the client and backend

Install the pinned Rust 1.95.0 toolchain and the host packaging tools. On macOS, Quick Start builds the selected `nightly`, PR, or commit revision and can start Embedded in its private profile. On Linux x86_64, build the bundle and open a workstation folder to start Embedded, or choose **Continue offline**. [Quick Start and manual packaging](../../README.md#quick-start)

Use Docker and Compose v2.20+ to operate Distributed. Connect the native app through its setup flow. [Native connections](code/native-connections.md) · [Direct deployment](../../deploy/README.md)

Use the same deployment env file, Compose files and project for startup, status, logs and stop. Keep backend data separate from the protected native container. Retired terminal instructions are preserved only as [historical evidence](../archive/cli-retirement.md).

## How a request moves

Registered desktop requests use a private Unix socket with Embedded or the configured HTTP(S) origin with Distributed. The Distributed gateway routes its retained operations to private services. Workers use Jobs-owned embedded delivery. Scheduling still uses SurrealDB during the [SQLite/RocksDB cutover](code/jobs-persistence.md). Retained API-key model calls use private execution. [Service boundaries](code/architecture.md#fleetworks-service-boundaries) · [Role configuration](code/fleetworks.md#run-the-network-api-and-workers)

## Product surfaces

| Surface | What it is | Read next |
| --- | --- | --- |
| Data and Dataset Studio | Ingest supported CSVs and investigate verified results, their method and source revision. | [Dataset Intelligence](code/dataset-analysis.md) |
| Fleetworks Vigil | Explicitly started local security awareness and review of retained observations and warnings. | [Scope and availability](concepts/product-identity.md#vigil) |
| BBK | Playable Embedded game, Studio replay and offline policy research. | [BBK](code/bbk.md) |
| Intel | Bulletin, Focus Briefs, claim analysis, and staged publication | [Usage](concepts/usage.md#intel) · [Brief chain](../diagrams/intel-brief-chain.html) · [Core](code/core.md#intel) |
| Atlas | Durable collection and six-domain admission | [Usage](concepts/usage.md#atlas) · [Classification](concepts/atlas-classification-and-related-articles.md) · [Taxonomy](concepts/strategic-domains-taxonomy.md) · [Pipeline](../diagrams/atlas-pipeline.html) |
| Brain | Sourced memory, associations, topology, and the seeded actor catalog | [Usage](concepts/usage.md#brain) · [Topology](concepts/topology-mapper.md) · [Actor catalog](code/actor-catalog.md) |
| Jobs and Logs | Durable work and operational events | [Usage](concepts/usage.md#jobs-and-logs) · [Lifecycle](../diagrams/jobs-lifecycle.html) |
| Tools and Model Assignments | Service cards, inline credential provisioning and supported shared role defaults | [Usage](concepts/usage.md#profile) · [Providers](concepts/providers.md) · [Model roles](../diagrams/model-roles.html) |

[Interfaces](code/interfaces.md) ties supported native, browser and service entry points to their verification.

## Persistence

Distributed services share the explicitly configured SurrealDB endpoint. Direct Compose provisions the review database. Embedded opens in-process SurrealDB and its own Jobs storage under the selected companion's protected state.

[Storage map](code/storage.md) · [Schema authority](code/storage.md#schema-and-runtime-authority) · [Persistence diagram](../diagrams/persistence.html) · [Recall](code/storage.md#recall-and-source-lifecycle)

## Models, classification, and local text

[Providers](concepts/providers.md) explains route selection, pacing, and where credentials stay. [Request scheduling](../diagrams/model-request-scheduling.html) shows the shared tickets and cooldowns. [Decision contracts](code/jev-decision-gates.md) compile to Jev-native questions or schema-constrained prompts.

Atlas admission uses the [classifier](code/classifier.md): a pinned Rust-BERT worker for inference, and a separately managed Natural training run. [Local NLP](concepts/nlp-preprocessing.md) is Compromise running inside the service, with no Node process at request time. The [NLP figure](../diagrams/nlp-preprocessing.svg) is the data flow.

Embedded dataset policies rank compatible work or defer to rules. Tools compute and verify findings before publication. The optional Embedded Assistant explains permitted evidence. Vigil ranks read-only local checks within eligible scope. BBK research evaluates separate decisions and rulesets. See the [model roles and evidence table](concepts/product-identity.md#capabilities-and-evidence).

## Intel web

The browser app is React Native Web, served by Next from [apps/web-desktop](../../apps/web-desktop). It relays to the API on the same origin. Shared screens live in [packages/intel](../../packages/intel), tokens and primitives in [packages/ui](../../packages/ui), and the typed Query client in [packages/api-client](../../packages/api-client).

Start with the [web contract](code/intel-web.md), then the [UI rules](code/react-ui.md) and [browser checks](code/react-ui-testing.md). The [request figure](../diagrams/intel-web.html) shows the relay and readiness boundaries.

## Native client and historical terminals

The Home avatar opens Workstation Status. The Rune sidebar opens Data, Vault, Roles, Tools and Jobs. Data provides actor catalog and dossier access as well as Dataset Studio on Embedded. Workstation settings and connection controls keep setup and diagnostics available. Venture, the six terminal clients and the older Ratatui executable are retired. [Native verification](code/native-verification.md) · [Historical disposition](../archive/cli-retirement.md)

## Where the code lives

Use the [repository map](../index.md#directory-map) for the directory index.

| Path | Role |
| --- | --- |
| [apps/fleetworks-desktop](../../apps/fleetworks-desktop) | Native Rune macOS and Linux x86_64 control hub |
| [Dataset source and policy maps](code/dataset-analysis.md) | Registry, staged work, coverage, verification and publication |
| [Vigil scope and source availability](concepts/product-identity.md#vigil) | Native local observation, checks, history and review |
| [crates/fleetworks-contracts](../../crates/fleetworks-contracts) | Client-safe contracts and origin-pinned SDK |
| [apps/web-desktop](../../apps/web-desktop) | Intel web server and relay |
| [packages](../../packages) | Shared React Native UI, Intel screens, and API client |
| [crates/argos-osint-core](../../crates/argos-osint-core) | Domain workflows and storage |
| [crates/argos-osint-api](../../crates/argos-osint-api) | Versioned HTTP contracts |
| [services/api-host](../../services/api-host) | Authenticated host and private roles |
| [crates/fleetworks-jobs](../../crates/fleetworks-jobs) | SQLite operational storage and embedded RocksDB queue |
| [deploy](../../deploy) | Compose files, images, and smoke scripts |
| [scripts](../../scripts) | Build, storage, release, and CI planning tools |
| [tools/atlas-bert](../../tools/atlas-bert) | Standalone Rust-BERT worker |
| [.github/workflows](../../.github/workflows) | Hosted checks and releases |

The [core map](code/core.md) is the module index inside the domain crate.

## Change, check, and release

Read [contributing](code/contributing.md) and [conventions](code/conventions.md) before editing. [CI scopes](code/ci.md#fleetworksyml--scoped-branch-checks) select checks by changed paths. Affected Linux storage selects embedded compatibility; the four-platform diagnostic remains available by direct dispatch. [Versioning](code/versioning.md) defines the shared workspace version, commits, and releases. Agents follow [execution policy](code/agent-workflow.md).

## Docs, tags, and history

[Tags](tags.md) connect a concern across pages and source comments. [Wiki maintenance](maintenance.md) is how to add or refresh a page without creating a second explanation. Dated investigations stay in the [archive](../archive/index.md).
