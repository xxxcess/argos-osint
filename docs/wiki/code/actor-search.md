# Actor discovery search

[Code route](index.md) · [Actor catalog](actor-catalog.md) · [Storage](storage.md) · [Classifier](classifier.md)

`@tag:brain-memory` · `@tag:discovery-services`

Actor discovery uses a private Linux Tantivy service behind the authenticated
gateway. SurrealDB actor, alias, lifecycle and dossier records remain authoritative.
The shared backend corpus is independent of native workstation identity and preserved legacy folders. The
desktop receives canonical actor IDs and bounded gateway projections; it receives
no index origin, write token, filesystem path or engine document address.

[![Source intent, private projection and canonical discovery](../../diagrams/actor-search.svg)](../../diagrams/actor-search.html)

On native **Data**, select **Actors**. Its **Search actors** field queries actor names, aliases, and descriptions in the actor index. Browsing the catalog reads shared, active canonical actors in ID order through `GET /api/v1/actors/browse`. Both HTTP and Embedded IPC use the backend read permission. Browse results are available before the search index is built. The API accepts up to 25 projections per page. The forward scan starts after the supplied cursor and applies eligibility before the page limit. One additional eligible row establishes whether to return a continuation.

Native requests ten records on opening the list and uses the returned cursor to load ten more when the reader scrolls to the end. **Load more** offers the same continuation when the whole page fits on screen. The list retains up to 480 actors. Return to the search field to narrow a larger catalog.

**Refresh records** reloads the catalog from the first page. If that read fails, the last loaded records stay visible while the reader retries. **Analyze** opens the Actors dataset in Dataset Studio, where **Refresh dataset** looks up the current source revision. When the workstation reports a paused or running seed, both views flag that the records may be incomplete and link to Jobs.

## Actors Studio

The coverage view describes only the catalog page set or search hits currently
loaded. The charts count records by type and by listed country. A record can
contribute to several countries, and missing values appear as unavailable. The
ID and name counts help spot duplicate names. Refresh failures leave the last
records visible with a warning. Clear the query to return to browsing. On a
narrow window, expand **Coverage** or open a dossier directly under its record.

| View | How to read it |
| --- | --- |
| Dossier | Use the canonical ID returned by the gateway. Origin, operating countries, aliases and source fields come from the selected dossier. A catalog projection may contain fewer fields. |
| Connections | The map shows up to six recorded associations at a time. Select a node or use **List** to inspect the linked record ID, available revision, relationship ID and recording time. A claim is an assertion, a brief records a mention, and the dashed inference line identifies a possible implication. These are first-degree records only. |
| Timeline | Recording times sort newest first by instant. Missing and malformed timestamps appear separately. Switch from a connection to the timeline to retain the selected relationship. |
| Compare | Compare two loaded projections by ID. The first alternative favors a matching name. Neither shared names nor search ranking resolve identity. |
| Brief | Review the unpublished summary and source records within the loaded dossier. Gaps and server truncation stay visible. The preview cannot start a conversation. Use **Analyze** for the dataset workflow and open Assistant from a published product. |

The tabs operate locally on authorized gateway responses. Changing the query or
receiving a new dossier clears the prior evidence and comparison selections.

## Ownership and entry points

| Source | Responsibility |
| --- | --- |
| [search-index](../../../services/search-index/README.md) | Exact Tantivy 0.27.0 dependency, private transport, owned directory lock, one writer/merge budget, readers, commit payload and generation recovery |
| [Private index protocol](../../../crates/fleetworks-contracts/src/actor_index.rs) | Source/generation/revision/checksum/lease DTOs, bounds and resource policy; no engine dependency |
| [Gateway discovery contract](../../../crates/fleetworks-contracts/src/search.rs) | Bounded query, canonical hit and explicit index-state DTOs; separate selected dossier route |
| [Transactional outbox](../../../crates/argos-osint-core/src/storage/actor_search_outbox.rs) | Source intent, projection revisions, coordinator lease, exact pending body, visible acknowledgement and causal indexing children |
| [Shadow rebuild](../../../crates/argos-osint-core/src/storage/actor_search_rebuild.rs) | Durable canonical keyset scan, delta catch-up, recovery, barrier and serving-generation receipt |
| [Index worker](../../../services/api-host/src/actor_index_worker.rs) | One pooled private client/coordinator, persisted retries, heartbeat and lifecycle commands |
| [Gateway filter](../../../crates/argos-osint-api/src/actor_search.rs) | Private search call and current canonical eligibility/revision/projection checks before labels are returned |
| [Workstation readiness](../../../crates/argos-osint-api/src/workstation.rs) | Actual source and service observations without seeding or repairing on read |

The public discovery request is
`GET /api/v1/actors/search?mode=discovery&query=…&limit=…`.
It has a nonempty plain-text query, at most 256 UTF-8 bytes, 16 query tokens and 25
results. Exact names, exact aliases, name/alias terms, bounded prefixes and
description are separate retrieval tiers. Unicode analysis preserves names
without English stemming/stopword deletion; canonical ID breaks ties. Scores rank
retrieval and do not establish identity confidence or evidence of involvement.

The gateway bulk-reads current canonical candidates and excludes missing,
ineligible, changed-revision or changed-projection hits before returning labels,
snippets or countries. A changed candidate marks the bounded response stale or
truncated. Selecting a result separately reads
`GET /api/v1/actors/detail?id=…` from authoritative storage. Deterministic name,
alias-ambiguity and ingestion binding functions retain their own domain contracts.
Discovery failure has an explicit index state and reason; it does not switch to
another search engine or present an unbuilt index as a successful no-match.

## Source transaction to visible acknowledgement

Seed chunks commit actors, aliases, memory/graph records, progress and projection
intent in the same source transaction. Rollback leaves no projection event.
Canonical writer hooks cover alias/name updates, redirects and actor visibility,
including direct typed Actor memory writes. Reconciliation also arranges missing
work when an existing pinned seed is retried. Discovery projections come from
bounded canonical database snapshots, never directly from uploaded CSV bytes.

The search projection retains the canonical actor ID and name. Optional aliases
are selected from the first 64 indexed rows in stable name order
within the index's 256-byte value, 32-alias, word and prefix budgets;
oversized or excess aliases remain in SurrealDB and
are available through canonical actor details. Optional descriptions whose
tokens exceed the search analyzer bound are omitted from the index. Optional
country facets retain the first 32 distinct values in stable sorted order;
all countries remain in canonical actor metadata. These
projection limits keep one unusual catalog record from blocking later actors
during a durable rebuild.

Each actor head has a monotonic revision. Events have contiguous source sequence
numbers; ineligible or missing canonical actors produce revisioned tombstones.
The service rejects an older projection revision and an equal revision with a
different checksum. Tombstone fences are retained; automatic reclamation is
unavailable.

One deployment/index-resource lease elects the coordinator across replicas. It
persists the exact pending batch before HTTP delivery. Retries preserve its body,
batch ID and content checksum; a newer legitimate lease can change only the
coordinator epoch without changing that content identity. Source changes during an
uncertain delivery become later work, not a replacement for its saved body.

The receiving service validates the entire batch, applies it with the owned
writer, commits documents and checkpoint/revision/replay metadata together, then
explicitly reloads and publishes the matching immutable reader. Only a receipt
whose checksum, generation, epoch and committed/visible checkpoint match the
persisted pending batch advances the database serving cursor. Lost replies replay
the same work. This is at-least-once delivery across two stores; there is no
cross-service atomic or exactly-once claim. The service retains 64 recent batch
identities and rejects an expired replay rather than guessing progress.

Actual attributed setup creates a durable causal indexing child under its real
parent Job. Its committed source range remains pending until serving visibility
covers it; a partial source import stays labeled partial. System calls without a
genuine parent remain unattributed. Native maintenance additionally carries an
opaque [SeedExecution](../../../crates/argos-osint-core/src/storage/actor_seed_execution.rs)
from the actual task claim. Initial ownership, pressure renewals, chunks and
completion recheck current owner/epoch/live lease/cancellation under the parent
job guard alongside the existing source seed lease. Client origin fields do not
construct this execution identity.

Reader acknowledgement settles the durable index cause and advances the catalog cursor even after automatic Jobs retention expires its history. A retained Jobs row receives progress and completion under the parent guard. An expired row stays absent. Manual Delete still waits for the active indexing child to settle.

When the cause opens, the indexing child records its producer as `upstream_job`, and its Jobs row reads `priority_class: downstream` while the seed reads `upstream`. Both fields are server-owned metadata in Embedded and Distributed. Neither drives scheduling. The [upstream priority](#shared-bounds-and-pressure) rule reads the same open cause directly. See [upstream jobs and priority class](jobs-persistence.md#upstream-jobs-and-priority-class).

## Rebuild and recovery

An authorized registered maintenance request to
`POST /api/v1/search/actors/reindex` creates or associates with a durable shared
Reindex Job. Its consumer is enabled only with the configured real index pump.
Status, query and readiness reads do not start work. Workstation Status, Inbox,
and the shared **Status checks** table label automatic catch-up as background
indexing. The Jobs rail badge follows the registered workstation’s active
tracked jobs, including a
queued, running or retrying actor reindex, while another destination is open.
In Workstation Status, the **Actor search** row’s **Build actor index** icon
opens a confirmation dialog when the backend admits the action. `Escape` cancels
and restores focus to the icon. Before issuing the HTTP POST, the native client
persists the pending `reindex_actors` request ID and `original_registration_id`
so uncertain delivery or network drops reconcile read-only via
`GET /api/v1/workstation/requests/detail`, clearing the durable journal on
terminal HTTP 4xx errors (`BadRequest`/`Unauthorized`/`Forbidden`/`NotFound`/
`Conflict`/`UnprocessableEntity`). When the correlated Jobs row transitions into
a terminal state (`Completed`, `Failed`, or `Canceled`), the native client
automatically refreshes `/api/v1/workstation/readiness` without polling timers.
The failed job's **Retry job** control has its own permission, ownership and state
checks; a new readiness action can resume the retained shadow rebuild without
weakening those checks.

The coordinator keeps a separate scan cursor, exact pending shadow batch and
visible delta checkpoint. It scans canonical keys in bounded pages and gives
delta catch-up a turn after three scan pages. Ongoing source writes remain in the
outbox. The active writer closes before the shadow writer opens, sharing the
same writer/merge budget; queries continue against the last verified reader.

At the start of a shadow scan, the coordinator counts the canonical `brain_actor`
keys in its scan range and saves the expected total with the rebuild. The count
includes actors retained from earlier seeds. Existing scans without that field
measure the remaining keys once and add the acknowledged rows. Logs and Assistant
threads report the percentage of rows scanned while that total supports it. If
the catalog grows past the expected count, the next verified scan end supplies
the actual total. The job continues through catch-up and promotion after the
scan reaches 100%.

After scan and delta catch-up, an explicit complete barrier must be committed and
visible in the replacement. Promotion atomically publishes a synced manifest
switch; the database serving cursor and causal completion advance only after its
matching receipt. Source changes after that barrier become ordinary live work.
An explicit rebuild may supersede a permanently rejected live body, retaining
that exact body and source events until promotion. If the old reader is ahead
after an uncertain commit, that checkpoint must match the saved body's exact
through-checkpoint; unknown remote work is rejected.

Corruption, incompatible metadata, wrong source identity and writer contention
remain visible. An explicit repair requires intact owned manifest evidence,
physical checksum and current source/epoch fencing. It preserves failed bytes,
resets the shadow scan, and permits at most three repair restarts per rebuild
before correction is required. Active-storage failure can require service restart
before explicit recovery. An empty repaired baseline reports not-built until a
verified replacement is serving.

The service retains up to 64 inactive generations plus one active and at most one
shadow. Separate private explicit retirement names the inactive generation and
expected serving generation/checksum/epoch. It refuses active/pending generations,
unsafe file layouts and stale evidence; its journal reconciles interrupted
cleanup. There is no arbitrary path endpoint, recursive blind deletion or
automatic generation/tombstone GC. Configuration reset and retained legacy workspace
retirement paths preserve this shared corpus and index.

## Shared bounds and pressure

The validated [ActorIndexLimits](../../../crates/fleetworks-contracts/src/actor_index.rs)
policy applies to one backend resource. The following defaults apply to Distributed.
Embedded derives its writer, RSS, and disk limits from [Resources in native Settings](native-connections.md#embedded-resource-settings) at companion startup. Embedded headroom has a 64 MiB floor and the RSS resume line sits at least 16 MiB below the pause line. After a degraded start-up memory reading, Embedded measures again while running and raises the RSS pause/resume lines once memory reads normal. The writer budget keeps its start-up size. Distributed limits do not change.

| Control | Current starting policy |
| --- | --- |
| Batch payload | At most 500 mutations / 2 MiB, whichever first; canonical source pages additionally cap at 128 actors |
| Delivery | One write in flight; at most two persisted batch bodies, including retained live recovery evidence during a rebuild |
| Start rate | At least 500 ms spacing, persisted across replicas/restarts; no catch-up burst |
| Partial tail | Default one-second flush or source scan end when capacity permits |
| Query capacity | Separate four-search default; blocking work and permits survive uncertain HTTP timeouts |
| Writer | Default 64 MiB budget, one writer thread and one merge thread shared with shadow work |
| Index RSS | Pause/resume at 384/320 MiB by default |
| Free disk | Pause/resume at 256/512 MiB free by default |
| Source backlog | Pause/resume bulk production at 500,000/250,000 unacknowledged events |
| Upstream priority | While an open seed cause exists and the index is not `source_complete`, an observation with RSS above the resume line or free disk below its resume line records `pressure_reason=upstream_priority`. A missing RSS or disk reading is never tight: it keeps `resource_measurement_unavailable`, which admission honors. Delivery then takes no new page, finishes a prepared batch and keeps serving queries. A full backlog lifts the floor so the index can drain |
| Upstream admission hold | After a restart, while the actor seed has an open checkpoint and its attempt is queued to run or running but has not yet taken the source lease, the coordinator records the same `pressure_reason=upstream_priority` for at most two minutes (`UPSTREAM_ADMISSION_GRACE`). Initial catch-up defers new pages and keeps any prepared page pending for replay. A full backlog can still drain. Search queries are never held. The hold ends when the seed takes the source lease or fails, and the window never renews for an attempt that stays in admission, so a seed that is never admitted cannot hold the index longer |

The index yields to its upstream seed through one control flag in
`actor_search_control`, read by the shared delivery code in Embedded and
Distributed alike. The coordinator stamps `upstream_priority_since` on the first
throttled observation and clears it when the process drops below the resume
lines. The seed never waits on `upstream_priority`: bulk admission ignores it
and the backlog bound still applies. The co-located seed check fails with
`worker_memory_pressure` or `worker_workspace_disk_pressure` only when the
throttle has lasted one index cooldown (60 s by default) and the same resource
is still tight, so neither side waits on the other for longer than that.
The admission hold uses the same flag: the coordinator process opens the window the first time it sees the seed in admission, in Embedded and in a Distributed index worker alike, and logs `actor_index_catch_up_held` once. The check runs only while initial catch-up is incomplete (`!source_complete`). If the seed state cannot be read, the hold is off and the worker logs `actor_index_hold_check_failed` once, so the pressure sample is still published. Tests: `resumed_seed_is_admitted_before_the_first_index_page_in_both_runtimes` and `index_catch_up_starts_when_the_admission_window_ends_in_both_runtimes` in [`http_ipc_parity.rs`](../../../services/api-host/tests/http_ipc_parity.rs).
Schema v15 added `upstream_priority_since`; bootstrap backfills `''` on an existing v14 control row, and a runtime session refuses the store until that bootstrap runs. Test: [v14 upgrade](../../../crates/argos-osint-core/tests/storage_actor_search_rebuild.rs).
A stale sample never fails the seed. On Linux glibc builds the Embedded index
meter already returns free allocator pages whenever RSS is above the resume
line, which is the floor's trigger, so the floor adds no second release path. Tests:
[floor and cooldown](../../../crates/argos-osint-core/tests/storage_actor_search_rebuild.rs),
[Embedded and Distributed delivery policy](../../../services/api-host/tests/http_ipc_parity.rs).

Linux RSS and free disk are actual OS observations. Query/commit EWMA, high/low
hysteresis and cooldown probes protect the serving reader. Unknown measurements
fail closed; stale service observations pause bulk source work. Retry-After is
persisted without shortening a valid server delay to the local backoff cap.
Transient failures back off and cool down; authentication, identity, schema or
oversize conflicts preserve intent for correction.

Embedded sizes the writer from memory headroom and CPU worker capacity, within
the existing two-writer-thread and 256 MiB bounds. The source seed keeps one
ordered transaction stream so canonical rows, index events, and checkpoint
progress commit together. Raising the presets can reduce pressure pauses and
let independent validation and index workers do more work. Transaction ordering,
index start pacing, merge bounds, and foreground query latency still govern throughput.

[NativeWorker local pressure](../../../services/api-host/src/native_bulk_pressure.rs)
also gates bulk admission using its own RSS and workspace free disk. Its
[bounded actor parser](../../../crates/argos-osint-core/src/actor_catalog_bounded.rs)
limits raw records to 64 KiB, headers to 64 fields, rows to 100,000, retained
actors/IDs/metadata to at most 32 MiB (less with limited memory headroom), and
name/alias expansion before transaction construction. Cancellation/resource probes
run during parsing. A validated upload can still fail an explicit worker budget;
the retained input is dropped before source writes. Admission sizes the retained
budget from live headroom as a quarter of the distance to the RSS pause line. When
that shrunk budget, not the 32 MiB default, is what the catalog exceeds, the
attempt fails as `setup_worker_parser_headroom` worker pressure and is retried
like the other pressure codes, with backoff up to 5 minutes and a 30-minute
starvation limit ([failure codes](actor-catalog.md#seed-failure-codes)). Later pressure cancels and
awaits owned work, retaining honest committed partial source/index intent.

Tools has an independent bounded execution lane. Seed and Natural training share
one process bulk slot; the relay continues while an operation waits. Database
resource fences remain authoritative across replicas. These controls describe
implemented limits, not measured production capacity or latency guarantees.

## Readiness and verification boundaries

`Database seeded` requires the authoritative seed receipt. `Actor search ready`
also requires matching deployment/source/generation, complete scan/source state,
zero observed lag and reader-visible acknowledgement with no pause/recovery
condition. A successful status health probe can coexist with not-built, indexing,
stale or degraded search. Service failure preserves successful source import and
the last verified reader where available.

Neither state establishes NLP/model readiness. Optional Natural training does
not install or validate the Linux Rust-BERT worker/checkpoint used by fresh Atlas
cycles. Model availability, pinned inference and artifact activation have their
own [classifier contracts](classifier.md).

The recorded pre-parser checkpoint passed 13 search cases on the host Mac: nine
real temporary-disk/generation/recovery cases, two HTTP/pacing cases and two
controlled pressure cases. Eight focused required-server Core fixtures passed:
four [outbox](../../../crates/argos-osint-core/tests/storage_actor_search_outbox.rs)
and four [rebuild](../../../crates/argos-osint-core/tests/storage_actor_search_rebuild.rs)
cases. Core fixtures exercise actual isolated registration/admission/storage and
model the authenticated service receipt boundary separately from real Tantivy
disk tests. These counts do not establish a Linux source-to-visible journey.

The later bounded-parser/local-worker-pressure/exact-task-fence increment has
separate tests, including
[seed execution](../../../crates/argos-osint-core/tests/storage_actor_seed_execution.rs);
its evidence must be recorded after actual execution. The
[acceptance tracker](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-11-rune-macos-cutover/acceptance.md)
owns current pass/fail/skip results. Use the existing required storage harness,
matching shared debug graph and one build owner through
[testing/cache guidance](contributing.md#build-cache-hygiene).

Pending system evidence includes actual isolated Linux database → outbox → index
→ gateway/dossier delivery and restart/rebuild recovery, injected reload/disk-full
failures, concurrent queries under ingestion, measured idle/loaded latency,
throughput, RSS/disk/lag, and native AMD64 plus ARM64 runs. Proposed commands,
source review, fixture policies and native screenshots do not satisfy those
gates. Deployment starts from the
[isolated backend recipe](../../../deploy/README.md#isolated-native-backend-review);
the desktop never starts or stops those services.
