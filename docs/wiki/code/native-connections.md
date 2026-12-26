# Native connections and registered context

[Client](../../../apps/fleetworks-desktop/README.md) · [Protected identity](native-workspaces.md) · [Control/design guide](native-design-system.md) · [Verification](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

[![Native pairing and authenticated reconnect](../../diagrams/native-connections.svg)](../../diagrams/native-connections.html)

## Cold-launch startup

The full-screen **Open your workstation** chooser displays folders beneath the Fleetworks mark. Select **Default folder** for `~/.fleetworks/local-backend/embedded` or select a saved folder by its name and path. Choose **Start Embedded** to check access and launch the bundled companion over private IPC. **Connect to Distributed** is also available in the chooser. **Continue offline** opens **Today** without selecting a folder. Open **Workstation → Choose folder** to return to setup. [Quiet Orbit](../../design/matte-canvas/motion.md) · [Pairing and Keychain](#pairing-and-keychain-agreed-target)

If macOS reports a new device number for an existing APFS settings directory, select **Retry folder access** to keep the installation and reopen its saved folders. Then select the folder you want to open. [Protected settings boundary](native-workspaces.md#protected-settings-boundary)

Use **Add folder** to pick a directory or enter its full path. Use a private directory owned by the current user or enter a new folder name under an existing parent. Fleetworks creates new state folders with `0700` permissions and checks the directory again each time it starts Embedded. The connection catalog remembers the folder after **Save folder**. Select its tile to start the companion. Each folder holds its own Embedded data. Registration uses the protected installation identity.

Select a folder to start the companion and open setup immediately. Live connection, registration, and health checklists appear beneath the static logo. Dots mark the current stage. A completed connection or registration slide advances after at most one second. A connection or registration failure exposes its available recovery action immediately. **Back** returns focus to the selected folder tile. Reduced Motion swaps the checklists directly.

The final checklist offers **Enter Workstation** immediately while observations continue. Use **Today** for a scoped readiness summary and **Host Pulse** for detailed health and telemetry. Open **Library → Actors** to seed an empty catalog. **Settings → Workstation** owns backend connection. **Settings → Computer** shows Embedded Assistant, resource limits and optional packs.

The **Workstation backend** control in Venture’s centered right rail shows connection state. Hover over it or activate it with the keyboard or pointer to see its actions. Choose a folder, explicitly start Embedded or confirm **Stop Embedded**. Closing the chooser or cancelling the stop keeps the active session. **Connect to Distributed** leads to **Settings → Workstation → Pair Distributed…**. Opening, editing or cancelling the draft keeps the active connection. A confirmed switch away from a running companion uses the existing shutdown handoff.

A launch with `--api-origin` or `--api-token-file` bypasses the chooser. The `backend-choice` fixture renders the same grid with synthetic data.

The **Actor catalog** action opens **Actors**. For an empty catalog, choose **Seed actors** in the application header on a registered workstation with maintenance permission. Use the bundled catalog or select a local CSV using a path on Linux or the native picker where available. Validation shows the row count before you confirm **Seed actors**. The **Actor search** row can start an index build once the catalog is ready. Open active work from its check or from **Jobs**.

The app locates the bundled actor catalog from `share/fleetworks/resources/datasets/` on Linux or `Contents/Resources/datasets/` on macOS. The dataset manifest records the source revision and checksum. [Bundled dataset manifest](../../../datasets/native-defaults.json)

The optional `native-github-dataset` build feature exposes the GitHub URL source. Its dedicated download client uses configured HTTPS proxies and validates redirect destinations.

On startup, the Embedded companion warms its bundled Compromise NLP engine when built with NLP support. That check measures the bundled engine. Atlas and Focus Brief depend on their own advertised services. The Atlas BERT inference check reflects the backend's configured and observed model. Operators manage Atlas models through the backend. The base Embedded connection remains available when an optional engine is unavailable. [Atlas classifier](classifier.md)

News cycles run through the Distributed Atlas backend. In the desktop app, use **Vault** for tool-provider keys, **Today** for reported classifier readiness, and **Jobs** for cycle jobs associated with the workstation. [Atlas deployment](../../../deploy/atlas-dispatch.md)

If readiness expires while you review a validated CSV, the app keeps the dataset and review visible. Use **Refresh checks** in the review and confirm explicitly once the operation is available for the same registration and configuration revision. Changes to the backend context or configuration require a new review.

Embedded seeding uses the companion’s memory and disk guard. A resource interruption can retry the same job from its committed rows after revalidating the pinned CSV. The catalog becomes ready after the complete seed receipt, and index readiness requires a separate reader observation. During an initial Embedded seed, the empty search index can defer writes while the durable outbox has headroom. The catch-up writer merges up to four small segments at a time, and the worker waits for the pressure guard to clear before preparing another batch. The durable cursor advances after matching reader receipts. Embedded deletes a bounded set of already acknowledged events during later maintenance turns.

## Backend types and parity

| Backend type | Setup and ownership |
| --- | --- |
| **Embedded** | Choose a workstation folder and explicitly start the bundled companion. The app uses a private Unix socket. Select **Workstation → Stop Embedded** and confirm to shut down the companion. |
| **Distributed** | Pair with the exact operator-managed gateway origin using the pairing sheet. Distributed uses HTTP(S), including a local Compose gateway. The operator owns the service lifecycle, deployment credentials and persistent stores. |

Both types use the shared native contract for registered identity, readiness, actor CSV seeding and search, and scoped jobs and logs. Equivalent operations use the same permission, revision, acceptance and recovery rules. Availability comes from the selected backend's capabilities and readiness. Embedded startup readiness reflects its bundled engine probes. Distributed readiness reflects its configured service probes and worker owners. Atlas collection uses the Distributed Atlas overlay’s worker, private NLP and Rust-BERT runtime. Intel Web uses a Distributed relay credential and its own session boundary. The app fences requests and clears state when the backend context changes. Existing saved profiles keep the `local` and `remote` transport identifiers. Embedded uses the `local://` profile origin and the `local-ipc` companion role. The desktop gives the verified companion one endpoint of an unnamed Unix socket pair. The handshake negotiates protocol 2, framed control messages, and a window of four raw dataset chunks up to 256 KiB each. The companion acknowledges the cumulative bytes received and handles control requests while uploads are in flight. The socket is inherited by the child process and has no listener address. The companion restores close-on-exec before it starts helpers, bounds control frames and queued work, and uses a private single-writer state directory. Distributed uses the saved HTTP(S) origin.

**Health** follows the connected backend. Embedded checks the IPC gateway, datastore, workstation registration, bundled language service, actor catalog and serving search index. Distributed also reports its standalone Jobs, Brain, Control and Classifier service checks and the verified Atlas BERT inference state. A Distributed service check shows Unknown when a configured or verified observation is missing. Embedded marks those standalone checks as inapplicable so they stay outside the checklist.

Open **Settings → Workstation → Diagnostics** to see connection mode, health, transport and the current registration and deployment identifiers. Distributed shows its gateway origin. Embedded shows its private state directory, advertised capabilities and operational warnings.

The [HTTP/IPC parity test](../../../services/api-host/tests/http_ipc_parity.rs) uses a real HTTP gateway and the Embedded companion with disposable storage. It verifies shared actor maintenance behavior and records transport-specific authority and shutdown behavior. Distributed Compose and installed GUI evidence are tracked as separate journeys. The [Linux CI guide](ci.md#nightly-gsd-order) describes how parity and visual evidence follow the integration push.

### Distributed Vigil summary pilot design

The proposal reserves `vigil-correlation-summary-v1` for a separately reviewed Distributed capability. The current gateway has no summary endpoint or advertised pilot capability. Dataset Intelligence and Vigil collection continue to require the registered Embedded companion and its private IPC. Local sampling, deterministic rules, alert review and evidence access continue when the paired gateway is unavailable. [Capability discovery](../../../crates/fleetworks-contracts/src/capabilities.rs) · [Pairing API](#pairing-api)

The workstation would keep an Embedded collection session and open a separate, bounded request to a preselected paired gateway. Opening the request review leaves the active Embedded session and its source selection in place. This requires a dedicated connection path because switching the active backend follows the existing Embedded shutdown handoff. The pilot would reuse the paired Native credential stored under the gateway's exact origin in the platform keyring, or an explicitly recovered session-only credential. The Distributed registration and its authority proof belong to the remote gateway. The Embedded registration and raw evidence remain local.

#### Request, result and consent

| Boundary | Proposed V1 contract |
| --- | --- |
| Admission | Require operator enablement, a dedicated permission on the paired Native credential, current Distributed registration and a supported capability advertised by the authenticated origin. Resolve tenant and workstation from the same server-side proof used for native registration. Pin deployment, registration, configuration and access epochs at admission and revalidate them before work and response. |
| Review | Show the gateway origin, exact field names and values, bucket coverage, schema and retention terms. Each confirmation authorizes one exact window for one request. A changed origin, payload, source profile or authority requires a fresh preview and confirmation. Monitor start, pairing, reconnect and viewing retained results grant no transfer consent. |
| Request envelope | Carry a fresh random request ID, the feature-schema and model IDs, a request-local profile token, and a window with up to 24 five-second buckets. Use bounded relative offsets and request-local references. The server derives authority from the authenticated connection and registration. |
| Summary fields | Use only an allowlist of normalized, clipped integers for aggregate file revision and removal counts, interface byte and packet rates, and baseline support counts. Include source presence and attribution-availability masks, a bounded omission count, and a relative cutoff. Keep paths, bodies, hashes, interfaces, host and app identifiers, raw wall-clock times, credentials, actual observation IDs and URLs on the workstation. Reject unknown fields, inconsistent masks, unsupported versions, out-of-range values and windows outside the agreed length. |
| Result envelope | The authenticated, pinned-origin response echoes request ID, schema, model, profile token and cutoff. Return a bounded candidate class, calibrated score when qualified, coverage and request-local references. The local client accepts the exact response once, checks the pinned context/epoch again, and discards any late, stale or out-of-window values. The local verifier resolves the candidate against retained local evidence. Missing attribution or temporal support leaves the relationship unresolved. |
| Proposed resource cap | One in-flight request per registration, up to four user-confirmed requests per minute per registration, a deployment-wide tenant quota, a 32 KiB request, an 8 KiB response and a two-second end-to-end deadline. Existing HTTP client origin pinning and redirect/proxy restrictions apply. Use bounded backoff on explicit retry and deduplicate the exact request body under tenant, registration, epoch and request ID. |
| Lifecycle | Keep the payload and output in bounded memory for execution. Keep only a scoped short-lived deduplication receipt for at most five minutes, plus sanitized operational counts and status codes. On cancellation, opt-out, source change or authority loss, stop handling the request, clear local pending state, and ignore any later callback. On revocation or deletion, fence current proof and remove any remaining pilot payload, result and deduplication state. Timeout, interruption and unavailable status leave local review available. |

The gateway would expose no collector control through the pilot. A response may propose an association. Local evidence verification owns alerts. Client and service diagnostics record limit and rejection outcomes without feature values, identifiers from the evidence window or request bodies.

#### Independent qualification

Confirm the request and response schema, credential purpose, least-privilege grant, registration isolation, tenant fencing and origin binding with disposable paired registrations. Exercise unsupported capabilities, malformed and oversized frames, replay, duplicates, expiry, cancellation, revoked registrations, reset, auth changes during processing, foreign-tenant requests and responses, and stale source epochs. Verify that Embedded capture continues through a network outage and that a late or unauthorized result cannot affect local alerts. Measure the added latency, bandwidth and local CPU cost on supported platforms with exact revisions and simulated or independently authorized fixtures. Compare against the same local workload, including partitions and retries. Production telemetry is excluded from CI. Operator review and these gates precede availability.

Population priors require a separate capability and explicit contribution consent. A proposed floor is at least 50 independently eligible devices per coarse OS, source, role and context cohort, subject to review for diversity, inference risk and data utility. Bound any device's contribution, validate compatible schema and coverage, keep contributions separate across tenants, reject duplicate or anomalous contributions, and suppress small, unstable or overlapping cohort releases. Use fixed cohorts and scheduled releases. Test exposure to differencing across successive releases and approve a disclosure budget before enabling queries. Review the threat model and validate resistance to poisoning before setting the operational threshold. Publication includes only aggregate priors, support band, age and provenance. Document and test the final retention window, deletion of pending contributions, exclusion and recomputation after revocation, access controls and drift review before enabling contributions. Cold-start and insufficient-cohort states continue to use local uncertainty.

## Embedded resource settings

Open **Settings → Computer** with Embedded selected. Choose 40%, 60%, or 80% independently for CPU, memory, and disk. A companion with resource admission reads the saved settings from its private state directory while it runs. Computer shows **Applying at next checkpoint** while existing grants exceed the new allowance. Earlier companions read the settings at their next start. The Distributed operator manages capacity on the server.

On installations with optional workstation packs, **Review packs** in Settings opens the Embedded and Assistant section in Venture Downloads. Reviewing packs does not start the transfer or the Embedded backend.

| Setting | What the companion budgets |
| --- | --- |
| CPU | A share of logical CPU capacity, expressed in millicores after the shared control reserve. |
| Memory | A share of allocatable headroom above the shared services and index writer reserve. Active job requests include their private working memory. |
| Disk | A share of free bytes on the Embedded state volume. Bulk write paths check free space and protect a reserve of at least 256 MiB. |

Bulk admission reserves the three resources together from one allowance. Independent jobs can run together when their requested resources fit. Job details show a job's current request, grant and any reported wait reason. Running work retains its grant until it reaches a safe boundary. These cooperative limits are separate from the operating system's process limits.

The companion keeps each generation's capacity reference stable between changes. It checks again when a reading was unavailable. The existing index writer starts with a bounded thread count and memory buffer. Model inference uses its own runtime admission. [Seed and index limits](actor-search.md#shared-bounds-and-pressure)

<a id="inbox-and-assistant-dock"></a>

## Inbox, notices and Assistant

The toolbar notification bell represents unread notices. Inbox is the full-page triage queue with source filters, authorized review actions and retained notice history. Notice read operations and source review are distinct. Job and readiness handoffs revalidate the same registered target before showing details. Notifications retain bounded fixed wording and clear when authority changes.

Open **Ask Assistant** from an eligible source. The context pane pins the attachment and keeps its evidence available independently of inference. The draft stays with the admitted context. Authority changes retire the old visible binding. Enter sends eligible source questions, Shift+Enter adds a line, and a composing input method keeps Enter. [Assistant triage](assistant-chat-contract.md#jobs-and-inbox-triage)

## Command panel

Cmd/Ctrl+K opens the bounded palette from main destinations. Search matches authorized records and typed actions. Arrow keys move, Enter activates a result after revalidation, and Escape restores the invoker and selected route. Commands that can start work open the existing review or confirmation first.

<a id="pairing-and-keychain-agreed-target"></a>

## Pairing and Keychain

**Distributed flow:** Gateway URL → operator approval once → macOS Keychain or Linux D-Bus Secret Service (or explicit session-only recovery) → authenticated reconnect. [Verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md) records actual checks; injected secret-store tests do not establish live Keychain/Secret Service or installed-app passes.

| Step | Behavior |
| --- | --- |
| Enter URL | Pin one validated origin: remote HTTPS or loopback HTTP. A draft shows **Not requested** until **Request pairing**. Explicit connection may reuse a known pairing/access reference for the selected origin. An explicit URL restores only its own known reference. |
| Start / approve | Persist the exact request ID and pairing polling secret before HTTP (written to macOS Keychain, Linux Secret Service, or held in process memory in session-only mode). The app displays request ID/code; an independently authenticated Operator approves it within the ten-minute challenge window. IDs/codes/installation markers alone grant no API access. |
| Save / connect | Authenticate the issued scoped Native credential, check compatibility, then save its secret in Keychain/Secret Service (or memory in session-only mode) before reporting connected. Register/reuse the protected installation. Settings retain only origin/deployment/credential references (`system_keyring` or `session_only` storage mode) and recovery state. |
| Reconnect | Read the exact installation/origin keyring item (`system_keyring`) or live session memory, authenticate and verify the saved deployment. Never scan other items or fall back silently to files or unauthenticated access. Unlock the platform keyring and retry when supported. Explicit session-only recovery is available for `KeychainDenied`, `KeychainUnavailable` and `SessionEnded` on both native platforms. |
| Recover | Lost HTTP outcomes and failed secret-store promotion retain the exact ID/secret/issuance intent. Retry replays that request; denied/expired/revoked access requires explicit Pair again. Keychain/Secret Service locked/denied/unavailable and network failures remain separate actionable states. |
| Stop / resume | Change gateway URL or leave setup to cancel/fence client callbacks. Focus belongs to the Settings window while the sheet is open. Unrelated focus loss pauses pending transport. Returning to the active sheet resumes the matching retained request. Local cancellation does not revoke server access or cancel accepted jobs. |

### Pairing API

All routes are POST. `PairingClient` exposes only start/poll; protected APIs retain authenticated `Client` behavior. The pairing and authenticated HTTP clients disable redirects and environment proxies and bound bodies and timeouts. Polling/access secrets never enter URLs, UI state, Debug or diagnostics.

| Route | Authority / result |
| --- | --- |
| `/api/v1/pairing/start` | Public bounded challenge request: request ID, installation marker, 256-bit polling secret; returns pairing ID/code/expiry/poll interval |
| `/api/v1/pairing/poll` | Exact pairing ID + polling secret; returns pending, denied, expired or approved. Approved contains scoped access; replay returns the same issuance, not a new credential |
| `/api/v1/admin/pairing/approve`, `/deny` | Operator-purpose credential with ReadBackend, RegisterWorkstation and ManageConfiguration; exact pairing ID/code. The server derives Native scope/epoch/grants |
| `/api/v1/admin/pairing/revoke` | Current Operator authority and credential ID; fences paired authority/admission and related registered/browser proof without rewriting accepted origins |

### Operator approval and revocation

Use the app's displayed request ID/code and a separately provisioned private **Operator** token file:

```sh
python3 scripts/fleetworks_pairing.py \
  --origin https://gateway.example.test \
  --operator-token-file /absolute/private/operator-token \
  approve --pairing-id "<displayed-id>" --approval-code "<displayed-code>"
```

Use `deny` with the same ID/code, or `revoke --credential-id <paired-id>`. The helper pins the origin, refuses redirects/proxies, bounds input/output and never prints bearer bytes. Native/WebRelay credentials cannot approve pairing. [Deployment credentials](../../../deploy/README.md#credentials)

An isolated macOS native review can use `python3 deploy/native_review.py up --approval-handoff --name <review>` to open a local operator prompt when Setup Gateway starts a pairing request. The prompt shows the origin, pairing ID and code so the operator can compare them with the native screen and explicitly click **Approve**; the native client never receives the Operator credential. The handoff is limited to the selected loopback review and expires within one hour. Existing Keychain access reconnects without a fresh approval. Standard launches and production approval continue through the separate Operator command above. [Review setup](../../../deploy/README.md#isolated-native-backend-review)

The [synthetic local pairing screen](https://github.com/xxxcess/argos-osint/pull/67#issuecomment-6880990486) records the waiting layout and retry control in the PR; the accompanying [CI artifact](https://github.com/xxxcess/argos-osint/actions/runs/43617239215) includes wide and compact PNG/tree evidence. These fixture images use a fake code and do not establish a live Keychain result.

Approval → authenticated readiness/capabilities → Keychain → connection. A gateway failure after approval preserves the pending request: correct backend configuration and choose **Retry**. HTTP 503 means setup is unavailable; it does not mean pairing is unsupported. [Deployment troubleshooting](../../../deploy/README.md#troubleshooting)

Revocation, changed issuer policy/scope/access epoch and reset invalidate paired authority. Local Keychain deletion alone is not server revocation. Existing static Native, WebRelay and headless credentials remain supported independently.

## Explicit operator/headless file mode

Normal GUI setup needs no token file. Explicit `--api-origin <origin> --api-token-file <private-file>` preserves the file-based launch override; it does not populate Keychain. Optional `--provision-gateway-credential` stores only the protected file-catalog binding and exits without GUI/network startup; it is not a prerequisite for normal pairing. Existing files are never silently adopted, migrated or deleted. [Commands](../../../apps/fleetworks-desktop/README.md#build-and-provision)

## Authority and registration

| Boundary | Contract |
| --- | --- |
| Credentials | Native, WebRelay, InternalService and Operator purposes have explicit permissions. Connect IDs and caller-supplied headers grant no authority. |
| Distributed credentials | Operator-approved, origin-bound credentials use the operating system keyring or explicit Linux session-only mode. Explicit file-based launch keeps its own exact-origin binding. |
| Identity | Connect/activity contract 2: opaque workstation ID = Connect ID; authenticated scope + protected installation marker determine identity. Optional IP never merges installations. New requests contain no workspace fields. |
| Transport | Distributed pins the HTTP origin and disables environment proxy/redirect forwarding. Embedded negotiates a bounded IPC session with its companion. Both revalidate current proof, permissions and revisions at admission and reads. |
| Invalidation | Gateway/access changes fence old clients, reads, caches and confirmations. Missing registration or optional services disables only dependent actions; permitted shared reads remain usable. |
| Retirement | Fence admission and sessions; drain associated jobs and uncertain effects, then retire the workstation. Retained v1 folders keep their protection; accepted causal work may finish while retiring. |

Schema 10 adds pairing and credential records. Coordinate bootstrap and compatible readers/writers using the existing deployment selection; preserve scope, installation/workstation identity, registration mappings, unresolved requests and immutable origins. The earlier workstation-v2 migration fences legacy registrations/sessions and requires fresh proof for those migrated entries; pairing does not replace retained static/headless credentials. [Registry migration](../../diagrams/connect-registry.html)

## Browser handoff

[![Central browser authority gate](../../diagrams/intel-connect-gate.svg)](../../diagrams/intel-connect-gate.html)

| Boundary | Contract |
| --- | --- |
| Connect | Enter an existing opaque workstation ID. Separately provisioned WebRelay resolves it; the browser cannot register guessed IDs. |
| Session | Host-only HttpOnly SameSite=Strict `fleetworks_connect_v2`; HTTPS adds Secure. Old workspace cookies require fresh Connect. Allowlist public fields and require Connect ID = workstation ID. |
| Cache/cursors | `workstation-v2` namespace includes deployment, workstation, registration and authority revisions/epochs; IP is not identity. Old workspace contexts/narrowing/cursors fail explicitly. |
| Protected access | Central server guard precedes page/RSC/prefetch, REST/export and live data. Host/Origin/ingress and expected context revisions fence forged requests/stale-tab mutations. |
| Lifecycle | Switch/expiry/denial clears Query/live state; logout revokes server proof. Bounded live rechecks include deployment/workstation/registration/revisions/epochs and close stale streams. Native may close independently. |

## Durable requests and activity

[![Immutable origin before scoped projections](../../diagrams/brief-job-context.svg)](../../diagrams/brief-job-context.html)

- Admission captures immutable creator context transactionally; reuse adds a genuine requester association. Causal jobs retain their accepted origin/lifecycle fence. Version-aware readers preserve historical child metadata without allowing new child admission.
- Membership precedes rows, totals, facets, paging, private details, results, logs, exports, streams and mutations. Shared status does not grant private access; unknown/system/unregistered work has no all-backend fallback.
- Uncertain delivery retains original operation/request ID, exact body/context and original registration. `GET /api/v1/workstation/requests/detail` resolves it read-only using `original_registration_id`. Unknown stays unresolved; navigation/reconnection never creates a replacement POST.

## Bounded operational logs

`@tag:jobs-persistence`

Jobs SQLite owns bounded operational summaries. Membership and private eligibility apply before querying that owner, including counts, facets, and cursors. The native selected-job view pauses finite log updates when hidden or unfocused.

Richer backend APIs retain independent permissions. Opaque cursors bind proof/scope/snapshot, expire and require restart after invalidation. Follow/export stay bounded; partial exports and unavailable counts remain explicit.

The selected native view offers **Stop** for authorized running jobs. Stop on a checkpoint-capable Actor Seed parks the job and keeps committed progress. A paused Actor Seed offers **Resume** from that checkpoint and **Cancel** to release the seed slot. Authorized queued jobs also offer **Cancel**. **Delete** permanently removes the selected completed, failed, or cancelled job and its stored logs after confirmation and settlement of dependent work. The backend checks private job ownership and state. Distributed credentials grant `stop_job`, `resume_job`, `cancel_job`, and `delete_job` separately alongside `read_workstation_activity`.

**Layout.** Jobs are grouped under **Running**, **Queued**, **Paused**, **Failed**, and **Completed**, followed by **Other** when needed. Jobs stay newest first within each group. Select a job to slide into its details and authorized operational logs. **Back to jobs** returns to the list and restores focus to the selected row when it is still loaded. Reduced Motion swaps the views directly.

## Readiness and maintenance

A bundled or selected local CSV gets a column check on the workstation, then transfers bounded bytes through an authenticated Distributed upload or framed Embedded IPC. Changing the source clears the previous validation. The app stages the same bytes it validated and displays the validated row count before the operator confirms actor seeding. The local source path stays on the workstation. Each backend accepts one Actor Seed at a time. A queued, running, or paused seed disables submission until it settles or is cancelled. Index build requires completed seeding with actors present. For a failed Actor seed, select **Retry job** in Jobs, then use the **Confirm retry** check icon to resume the original task from its saved checkpoint. The index children for already committed batches retain their progress. Historical Natural job results keep their original engine, candidate and activation metadata. Readiness and optional host metrics keep missing and stale observations distinct from success. [Maintenance figure](../../diagrams/workstation-readiness.html) · [Dataset workflow](../../../deploy/README.md#configured-native-maintenance-inputs)

Embedded writes an incoming CSV to one private staging file. It counts and hashes bytes as they arrive, validates the CSV from that file, and publishes the validated bytes under the dataset identity without copying their contents. The upload ticket binds the staged data to the registered owner. A failed validation or an interrupted upload clears its partial file.

The Embedded backend records the SHA-256 of each successfully seeded actor CSV in its local database. Submitting the same content again reuses the completed work, even after a restart or under a new filename. A healthy search index is reused when its serving generation and checkpoint cover the current catalog. An incomplete catalog or an index that needs recovery can still be repaired.

Cycles use bounded workstation summaries and revision/idempotency-bound association tombstones. Delete preserves shared evidence/audit and does not cancel a cycle. Accepted receipts mean queued, not completed.

## Configuration and model choices

| Edit | Contract |
| --- | --- |
| Models | `/api/v1/models/defaults` advertises canonical roles and `configured_routes` choices, not exhaustive remote discovery. Select the actual provider/account/model tuple. Effort/variant share one supported provider/model setting. |
| Provider key | Preserve hidden account fields and unchanged secrets. Permissions/revisions still apply; conflicts retain pending edits. |
| Tool slots | Independent optional patches: omitted/null preserves; empty explicitly clears; nonempty replaces. Native blank fields preserve; Clear actions are explicit. Saved bytes are never returned. |

## Source and verification

[Contracts/SDK](../../../crates/fleetworks-contracts/src/) · [Native effects](../../../apps/fleetworks-desktop/src/) · [Protected settings](../../../crates/fleetworks-workstation/src/native/) · [Registry](../../../crates/argos-osint-core/src/storage/connect_registry.rs) · [Job context](../../../crates/argos-osint-core/src/storage/job_context.rs) · [Gateway boundary](../../../crates/argos-osint-api/src/context_boundary.rs)

The [acceptance tracker](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md) separates implementation, actual focused/gate results, inspected Runtime evidence, hosted platforms and installed-app checks. A source audit or generated image is not runtime approval.
