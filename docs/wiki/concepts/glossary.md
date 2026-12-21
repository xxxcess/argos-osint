# Concepts

[Concept route](index.md) · [Wiki](../../index.md)

Service and evidence terms used across [Fleetworks](product-identity.md). See the [architecture](../code/architecture.md) for implementation boundaries.

## Apps and services

[![Fleetworks workspace](../../diagrams/workspace.svg)](../../diagrams/workspace.html)

| Name | Role |
| --- | --- |
| Fleetworks Desktop | API-only native macOS and Linux x86_64 hub; protected installation identity identifies workstation requests and registered activity |
| Embedded | Backend type that runs a bundled companion and state directory on the workstation. The desktop uses a private Unix socket. |
| Distributed | Backend type that uses an operator-managed HTTP(S) gateway, including an isolated Docker Compose gateway on the workstation. |
| Venture | Native workstation and [Applications library](../code/suite.md). The [earlier terminal launcher](../../archive/cli-retirement.md) remains retired. |
| Data and Dataset Studio | Data manages sources and collections. Dataset Studio builds and reviews saved findings with source and method receipts. |
| Fleetworks Vigil | Native Embedded security awareness with explicit activation and owner-scoped history. [Scope and availability](product-identity.md#vigil) |
| BBK | [Standalone player](../code/bbk.md) with local Classic games and BBK Studio replay. |
| Intel | Web workspace for Bulletin, Focus Brief, Actor Dossier and Topology |
| Atlas | Collects headlines and hands off durable classification and derivative work |
| Brain | Serves retained actors, brief details, Related articles and topology through a private service. |
| Native Jobs and Logs | Reads server-enforced workstation activity; eligible actions require separate permissions and current proof |
| Tools, Models and Profile | Backend services/configuration resources; native exposes OSINT Tools cards and Model Assignments, with no separate Profile page |

A native **container** is the protected `~/.fleetworks` settings directory in the operating system account home. Normal startup creates no child workspace. Historical owned child folders and journals remain preserved, while an **operator workspace** independently holds deployment data. A **workstation** is the stable backend identity for authenticated scope and protected installation marker; optional mutable IP metadata does not define it. A **Connect ID** is that opaque workstation ID and selects an existing registration without granting authority. A **deployment** owns shared resources; immutable job origin records the workstation and original registration that requested work. Legacy origins may retain child metadata for read-only history. See [connections](../code/native-connections.md) and [identity ownership](../code/native-workspaces.md).

A **Job** is the operator-visible durable root unit of work tracked in Jobs & Logs; a **Task** is a schedulable unit inside a job, and an **Attempt** is one leased execution epoch of a task. **Stop** is the single operator action for active running work: for checkpoint-capable Actor Seed jobs (`stop_pauses`), Stop closes the active attempt and parks the job in the **Paused** state while keeping its committed cursor and single `actor_catalog` slot; for non-checkpointed jobs, Stop terminally cancels the job tree. **Resume** re-queues a paused job from its pinned dataset and checkpoint under an explicit persisted `resume_queued` marker (independent of display `phase` text) until a worker claims the next attempt or **Cancel** releases the slot. If that resumed attempt fails, the job settles **Failed** and its cursor is marked failed with its committed counts kept, so health reports a failed seed rather than a pause and **Retry** resumes from the cursor. The startup recovery sweep applies the same repair to a Failed job an older build left with a paused cursor.

An **upstream job** produces data another job consumes; the server records it on the consumer (Actor Seed is the upstream of its actor-index job), and Jobs & Logs rows carry it beside the server-derived priority class (`upstream`, `downstream` or `interactive`). [Jobs persistence](../code/jobs-persistence.md#upstream-jobs-and-priority-class)

## Dataset and Vigil evidence

A **source revision** identifies the dataset version a run read. A **finding** is an observed, estimated or inferred output with a specific method and coverage. A **publication** is the backend's verified, job-bound output for that revision. **Save place** records navigation. See [Dataset Intelligence](../code/dataset-analysis.md) for reconstruction and source references.

A Vigil **observation** records what an eligible source saw. A **warning** records a review rule firing. A **policy decision** records the eligible next check selected for the recorded context. **Reviewed** records a separate operator action. Opening a collection or a warning leaves activation and review status alone. [Scope and availability](product-identity.md#vigil)

## Inbox Assistant

The **Assistant** switch in **Settings → Computer** controls Embedded Assistant inference. The card reports the model-pack and worker startup state. [Assistant chat contract](../code/assistant-chat-contract.md#inbox-qa-v2)

- **Saved Thread**: A durable conversation container exposed in the **Chat threads** UI (`General` or an explicitly opened job/readiness source thread) backed by `inbox_qa_thread` and `inbox_qa_thread_turn`, surviving companion restarts for the same authorized registration (up to 16 threads and 16 settled exchanges per thread).
- **Live Exchange**: A short-lived active or recently settled turn tracked in `inbox_qa_exchange` and `inbox_qa_latest` (up to 16 turns per registration for 15 minutes), owning event-cursor replay, reusable focus, pending choices and verified Next selections.
- **Thinking Trace** (`QaThinkingTrace`): The companion-verified planning summary emitted during the Thinking pass (with its monotonic inference duration and token usage), committed at the transition to Writing and inspectable via the timed brain control.
- **Draft** (`provisional_reply`): The bounded accumulated provisional answer streamed during Writing (`Draft · unverified`, without citations) and cleared once the canonical terminal turn and its verified findings publish or seal.

## Model roles

A role selects a provider and model with ordered fallbacks in the backend's `config.toml`. Provider accounts live in its private `auth.json`; native settings and preserved legacy folders do not copy them. Current network readers use explicit current-format configuration and saved keys. The shared provider executor owns route resolution and pacing. Live Atlas category admission uses the separate pinned Rust-BERT service. Optional Natural training produces a separate candidate and does not retrain Rust-BERT. [Providers](providers.md)

[![Model roles](../../diagrams/model-roles.svg)](../../diagrams/model-roles.html)

## OSINT providers

Atlas collection and the retained context tools use configured provider accounts. Daily Atlas and storage-backed NewsAPI slots are shared through the datastore. [Provider admission](providers.md#atlas-news-provider-admission)

## Intel brief jobs and historical reports

A Focus Brief retrieves the full article and extracts Claims, then joins both for claim-specific Inferences. Local actor-mention sentences become candidates; Classifier selects support, context and counterevidence; Synthesis analyzes each claim with its actors and selected original sentences (up to three concurrent analysis requests). Repeated conclusions, including paraphrases, are deduplicated before Links. Claims, Inferences and Links publish separately as each stage completes, through the same index outbox. Article-link leads enter as tentative Related memories with verification gaps. Later failures preserve earlier published results. The web brief and Jobs client expose durable stage progress and publication or index status. Actors appear above Claims; Claim and Inference records open topology from their exact publication identities. Related reflects retained ingest associations requiring at least two distinct shared entity mentions.

Historical `intel_report_job` attempts, sections and provenance remain readable as historical records. Focus Brief publishes through the current job chain.

Brain retains actor, claim and source associations with their original provenance. Name grouping preserves individual identities, and direct actor associations remain independent of Related eligibility.

## Brain Memory Topology and Scope Analysis

Brain topology is a seed-scoped read projection, defaulting to two hops (1..3)
and all retained origins, with optional current-cycle scope. Brain claim/actor
graphs and Intel Focus Brief claim/actor records supply exact typed identities.
Selecting a record changes inspection; recentering changes the seed and saves
history. Retained-source entries remain truthful when canonical indexing is absent.

- **Presentation nodes**: Actor, explicit ActorGroup, Claim, Inference, derived Topic, Article and Source. A Topic groups recorded topic/category attributes and is not a canonical Brain memory kind. Actor name groups do not assert shared identity; inference premises do not assert world truth.
- **Edges**: Link/Related payloads use typed `EndpointRef::Source`, `EndpointRef::Article` and `EndpointRef::Memory` destinations. Snapshot edges carry stable IDs, endpoint node keys and qualified direction (`concerns`, `mentioned_in`, `source`, `supports`, `premise`, `possible context`). Derived mentions/topics retain their own recorded receipts.
- **Scope Worker**: Explicit candidate evaluation runs on dedicated worker pool `POOL_BRAIN_SCOPE` (`brain_scope`). It uses a lightweight Store and separately persists validated inference memory/metadata and Links; it does not use atomic brief publication. Retained-source projections cannot become canonical premises through browsing.

## Persistence

- Distributed uses an [operator-selected network SurrealDB endpoint](../code/fleetworks.md#launch-the-compose-stack). Embedded owns its private in-process SurrealDB state. Desktop folders do not partition backend identity or resources.
- Memory, provenance, graph edges and vector indexes live behind the [storage boundary](../code/storage.md).
- Current storage modules define schema bootstrap and recall behavior.

[![Persistence stack](../../diagrams/persistence.svg)](../../diagrams/persistence.html)

Current schema authority: [storage bootstrap and module schemas](../code/storage.md).

## Graph

The [code route](../code/index.md) maps modules and contracts. Follow [tags](../tags.md) and scoped source searches for relationships; the [wiki refresh workflow](../maintenance.md) keeps navigation current.

## NLP artifacts and selections

An acquisition artifact preserves retrieved Markdown. A derived prose artifact has its own hash and coordinates. Complete annotations are cached candidates, not validated identities or claims. A selection records exact source ranges and selected/omitted sentence IDs; it does not prove the model read omitted evidence. See [local preprocessing](nlp-preprocessing.md).

## Source claim, inference and insight lifecycle

A **claim** records what a source asserts, including uncertainty, allegation, denial, attribution and time. It does not assert that Fleetworks independently established the proposition. An **inference** is a new conclusion justified by assessed claims and original evidence, with premise IDs, limitations and rationale. **Fidelity** measures faithful extraction; **relation** describes supports/contradicts/insufficient evidence; neither is a retrieval score or probability.

An **insight snapshot** is immutable original evidence, entity bindings, stage coverage, premise assessments and memory revisions for one owner generation. The owner head can be active, pending, previous, insufficient_evidence or blocked. Pending work keeps previous history visible. Valid-empty assessed output differs from failure. Historic fact/inference/context labels remain legacy records and are not automatically promoted. Source-local candidate IDs prevent homonyms from being merged solely by normalized name.

## Related article leads

Atlas pins the Rust-BERT classifier for each new collection cycle and schedules native metadata work after admission. Related article pairs represent exact compatible shared headline/description mentions with a category-qualified seed. They supply no corroboration or assessed graph edge; Intel Links remain evidence-grounded propositions. Publisher-based Initial confidence is a source prior, independent from evidence confidence. See [Atlas classification and Related articles](atlas-classification-and-related-articles.md).

Actor spelling normalization removes terminal English possessives and collapses whitespace while retaining original mention spans. After [catalog seeding](../code/actor-catalog.md), names and strong aliases resolve only to unambiguous static actor IDs. Historical source-scoped records remain provisional until a reset/reseed. Background identity maintenance repairs historical spelling variants locally and uses contextual Entity Resolver decisions for broader aliases; cross-source redirects require an explicit `same` assessment. Related article overlap remains independent of actor identity.
