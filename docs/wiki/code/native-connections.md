# Native connections and registered context

[Client](../../../apps/fleetworks-desktop/README.md) · [Protected identity](native-workspaces.md) · [Control/design guide](native-design-system.md) · [Verification](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

[![Native pairing and authenticated reconnect](../../diagrams/native-connections.svg)](../../diagrams/native-connections.html)

## Cold-launch startup

The full-screen **Choose a workstation folder** grid fades in beneath the Fleetworks mark. Select **Default folder** for `~/.fleetworks/local-backend/embedded` or select a saved folder by its name and path. The chooser uses saved settings for its folder labels. Selecting a folder tile checks access and starts the bundled Embedded companion over a private Unix socket. Choose **Continue offline** on first launch to open Workstation Status without selecting a folder. If you continued offline, use **Workstation → Choose folder** and select a folder to make **Connect** available. When Embedded is selected, the **Inbox** bell and **Open Inbox** command appear once the companion connects and disappear if it disconnects. With Embedded connected, open **Workstation** and select the cloud avatar above **Choose folder** to start operator-managed gateway setup in a dialog over Status. With Distributed selected, open the bottom-right **Connect** avatar to find the cloud. [Quiet Orbit](../../design/matte-canvas/motion.md) · [Pairing and Keychain](#pairing-and-keychain-agreed-target)

If macOS reports a new device number for an existing APFS settings directory, select **Retry folder access** to keep the installation and reopen its saved folders. Then select the folder you want to open. [Protected settings boundary](native-workspaces.md#protected-settings-boundary)

Use **Add folder** to pick a directory or enter its full path. Use a private directory owned by the current user or enter a new folder name under an existing parent. Fleetworks creates new state folders with `0700` permissions and checks the directory again each time it starts Embedded. The connection catalog remembers the folder after **Save folder**. Select its tile to start the companion. Each folder holds its own Embedded data. Registration uses the protected installation identity.

Select a folder to start the companion and open setup immediately. Live connection, registration, and health checklists appear beneath the static logo. Dots mark the current stage. A completed connection or registration slide advances after at most one second. A connection or registration failure exposes its available recovery action immediately. **Back** returns focus to the selected folder tile. Reduced Motion swaps the checklists directly.

The final checklist keeps reading the registered workstation’s health and offers **Enter Workstation** immediately. Checks can continue while the operator reviews the list or opens Workstation Status. Actor seeding and index building are actions on the **Actor catalog** and **Actor search** rows under **Health**. Turn on **Assistant** under **Settings → Computer** to use Embedded inference. Enabled Assistant health follows the current scoped inference observation across setup, Status, Settings, and Inbox.

After startup, the **Workstation** avatar stays fixed at the bottom left of Status while its checks scroll. In Embedded mode, **Choose folder** opens upward, including after **Continue offline** before a folder is selected. The Distributed cloud appears above **Choose folder** only while Embedded is connected. When the catalog needs data, **Seed actors** appears directly below **Choose folder**, above the up chevron. Selecting **Default folder** or a saved folder reveals a separate **Connect** avatar fixed at the bottom right of Status. It stays visible while **Workstation** is collapsed. Open **Connect** for **Stop Embedded** while connected or **Start Embedded** when offline. An up chevron sits between **Connect** and the power action above it.

With Distributed selected, **Workstation** opens **Choose folder** to the right and the cloud action opens above **Connect**. **Connect** shows cumulative workstation health in both layouts. Opening either group closes the other. Escape closes the open group and returns focus to its avatar. **Choose folder** opens the full chooser, where **Add folder** opens the path field and directory picker when folder settings are available.

The cloud avatar opens URL entry and operator pairing in a dialog over Status. Select **Open Workstation** in the dialog after registration. Closing the dialog before submitting a gateway URL keeps the active connection. An explicit switch away from a running Embedded companion uses its shutdown handoff.

The Status power control opens the folder chooser when starting Embedded and asks for confirmation when stopping it. Select **Cancel** or press Escape to keep the companion running. Confirm **Stop Embedded** to request graceful shutdown. **Seed actors** appears when the current catalog needs data and uses the existing CSV wizard. **Workstation Setup** in the disconnected navigation or command panel also opens the chooser. Closing the chooser without a backend selection returns to the current session.

A launch with `--api-origin` or `--api-token-file` bypasses the chooser. The `backend-choice` fixture renders the same grid with synthetic data.

The **Actor catalog** action opens Actor maintenance for a registered workstation with maintenance permission. Use the bundled catalog or select a local CSV using a path on Linux or the native picker where available. Validation shows the row count before you confirm **Seed actors**. The **Actor search** row can start an index build once the catalog is ready. Open active work from its check or from **Jobs**.

The app locates the bundled actor catalog from `share/fleetworks/resources/datasets/` on Linux or `Contents/Resources/datasets/` on macOS. The dataset manifest records the source revision and checksum. [Bundled dataset manifest](../../../datasets/native-defaults.json)

The optional `native-github-dataset` build feature exposes the GitHub URL source. Its dedicated download client uses configured HTTPS proxies and validates redirect destinations.

On startup, the Embedded companion warms its bundled Compromise NLP engine when built with NLP support. That check measures the bundled engine. Atlas and Focus Brief depend on their own advertised services. The Atlas BERT inference check reflects the backend's configured and observed model. Operators manage Atlas models through the backend. The base Embedded connection remains available when an optional engine is unavailable. [Atlas classifier](classifier.md)

News cycles run through the Distributed Atlas backend. In the desktop app, use **Vault** for tool-provider keys, **Workstation Status** for reported classifier readiness, and **Jobs** for cycle jobs associated with the workstation. [Atlas deployment](../../../deploy/atlas-dispatch.md)

If readiness expires while you review a validated CSV, the app keeps the dataset and review visible. Use **Refresh checks** in the review and confirm explicitly once the operation is available for the same registration and configuration revision. Changes to the backend context or configuration require a new review.

Embedded seeding uses the companion’s memory and disk guard. A resource interruption can retry the same job from its committed rows after revalidating the pinned CSV. The catalog becomes ready after the complete seed receipt, and index readiness requires a separate reader observation. During an initial Embedded seed, the empty search index can defer writes while the durable outbox has headroom. The catch-up writer merges up to four small segments at a time, and the worker waits for the pressure guard to clear before preparing another batch. The durable cursor advances after matching reader receipts. Embedded deletes a bounded set of already acknowledged events during later maintenance turns.

## Backend types and parity

| Backend type | Setup and ownership |
| --- | --- |
| **Embedded** | Select a workstation folder to start the bundled companion with a private state directory. The app uses a private Unix socket. Open the bottom-right **Connect** avatar on Status, select **Stop Embedded**, and confirm to shut down the companion. |
| **Distributed** | Select the cloud avatar on Status to open the gateway setup dialog. With Embedded connected, it is above **Choose folder**. With Distributed selected, open **Connect** to find it. **Connect** authenticates to the selected operator-managed gateway over HTTP(S). This type also covers a Compose gateway on the same machine. The operator owns the service lifecycle, deployment credentials and persistent stores. |

Both types use the shared native contract for registered identity, readiness, actor CSV seeding and search, and scoped jobs and logs. Equivalent operations use the same permission, revision, acceptance and recovery rules. Availability comes from the selected backend's capabilities and readiness. Embedded startup readiness reflects its bundled engine probes. Distributed readiness reflects its configured service probes and worker owners. Atlas collection uses the Distributed Atlas overlay’s worker, private NLP and Rust-BERT runtime. Intel Web uses a Distributed relay credential and its own session boundary. The app fences requests and clears state when the backend context changes. Existing saved profiles keep the `local` and `remote` transport identifiers. Embedded uses the `local://` profile origin and the `local-ipc` companion role. The desktop gives the verified companion one endpoint of an unnamed Unix socket pair. The handshake negotiates protocol 2, framed control messages, and a window of four raw dataset chunks up to 256 KiB each. The companion acknowledges the cumulative bytes received and handles control requests while uploads are in flight. The socket is inherited by the child process and has no listener address. The companion restores close-on-exec before it starts helpers, bounds control frames and queued work, and uses a private single-writer state directory. Distributed uses the saved HTTP(S) origin.

**Health** follows the connected backend. Embedded checks the IPC gateway, datastore, workstation registration, bundled language service, actor catalog and serving search index. Distributed also reports its standalone Jobs, Brain, Control and Classifier service checks and the verified Atlas BERT inference state. A Distributed service check shows Unknown when a configured or verified observation is missing. Embedded marks those standalone checks as inapplicable so they stay outside the checklist.

Open **Settings → General → Backend** to see connection mode, health, transport and the current registration and deployment identifiers. Distributed shows its gateway origin. Embedded shows its private state directory, advertised capabilities and operational warnings.

The [HTTP/IPC parity test](../../../services/api-host/tests/http_ipc_parity.rs) uses a real HTTP gateway and the Embedded companion with disposable storage. It verifies shared actor maintenance behavior and records transport-specific authority and shutdown behavior. Distributed Compose and installed GUI evidence are tracked as separate journeys. The [Linux CI guide](ci.md#nightly-gsd-order) describes how parity and visual evidence fit into the first pass.

## Embedded resource settings

Open **Settings → Computer** with Embedded selected. Choose 40%, 60%, or 80% independently for CPU, memory, and disk. Settings belong to the selected Embedded state directory and apply on its next start. One exception covers memory: when the start-up reading was degraded, the companion measures memory again while running (see below). The Distributed operator manages capacity on the server. System accessibility preferences continue to control motion and transparency.

| Setting | What the companion budgets |
| --- | --- |
| CPU | A share of the logical CPU capacity available to the companion, rounded down to whole workers with a minimum of one. The index writer and dataset validation use the allowance up to their own concurrency bounds. |
| Memory | A share of memory available at startup, added to the companion's resident footprint at that point. It sets a resident-memory watermark for seed, indexing, and validation. Available headroom also sizes the index writer and the seed parser. Headroom never drops below 64 MiB (32 MiB index writer plus 32 MiB for bulk steps), capped by host memory, and the watermark keeps a resume gap of at least 16 MiB. The seed waits to start until that headroom covers what its scan needs, [sized from the dataset's row count](actor-catalog.md#seed-admission-sizing). |
| Disk | A share of free bytes on the Embedded state volume at startup. Upload and setup work check available space against the remaining reserve. Embedded keeps at least a 256 MiB reserve. |

These are cooperative budgets for bulk work. The companion checks them at bounded work boundaries, so a transaction may finish before pressure stops more work. While an actor seed is incomplete and the memory or disk line is tight, the search index yields first: it takes no new page and keeps answering queries. A restart measures the current machine and state volume again.

A start-up memory reading is degraded when it shows no available memory, or when macOS reports memory pressure other than normal. Only then does the companion measure memory again every 30 seconds while running. When the reading is normal, it raises the memory watermark once if the new budget is larger, and never lowers it. CPU, disk and the index writer size keep their start-up values until the next start. The 64 MiB floor applies on a starved host even when it is more than the chosen share. The operating system still enforces memory limits then, and may compress, swap or end the companion under pressure. A seed already waiting for admission reads the shared allocation again on every poll, so it starts under the raised watermark without a restart, as the same job with the same CPU and disk limits. Model inference uses its own runtime admission. [Seed and index limits](actor-search.md#shared-bounds-and-pressure)

## Inbox and Assistant dock

The toolbar **Inbox** bell shows the unread count and opens a full-height drawer on the right. The current page, scroll position, and Assistant stay in place behind a dimmed backdrop. Reduced Transparency uses an opaque panel with the same bounds. The bell, Escape, and the backdrop dismiss the drawer. Focus stays in the drawer while it is open and returns to the bell on dismissal. Reduced Motion opens it immediately.

Filter this workstation’s observed notifications by text. Groups collect related job, service, or connection changes and show time headings. The group with the latest notification appears first. Expand a group to read its newest notifications first. The list scrolls independently and uses at most half the drawer height. Opening the drawer leaves items unread. An unread dot disappears after you close an opened item. Use the check icon on a group header to mark that group read. **Open job** goes to a tracked job and **View status** opens the matching readiness details on Workstation Status. Background actor indexing is a readiness update and leaves the Jobs count unchanged. A hairline divides notifications from the Inbox transcript. New notifications and submitted turns enter with a short upward slide. Reduced Motion shows them directly.

When **Assistant** is enabled, an Embedded companion with the Assistant capability shows the **Explain in Assistant** icon in the header of an eligible private job in Jobs. In Inbox, the status and Assistant icons sit beside the notification timestamp. **View status** opens the matching readiness check. **Explain in Assistant** opens Inbox with an empty question field and a preview of the attached job or notification. The generator uses fresh readiness or scoped job activity when the operator sends the question. [Assistant triage](assistant-chat-contract.md#jobs-and-inbox-triage)

The app keeps at most 50 items and clears them when the connection authority changes. Notifications cover visible job completion, readiness transitions, and connection success or failure. Item text uses fixed wording and bounded titles without exposing error text, URLs, or credentials.

The contextual **Assistant** dock is disabled by default (`Assistant::enabled` is false). Active Embedded Assistant functionality lives in [Inbox QA V2](assistant-chat-contract.md#inbox-qa-v2). When enabled, the contextual dock uses 380 pt if the center view keeps at least 640 pt. It otherwise floats over the right edge when the operator asks. Enter sends, Shift+Enter adds a line, and an input method that is composing keeps Enter. The draft stays with its pinned context, and a new connection authority clears both.

## Command panel

Cmd/Ctrl+K opens a fixed list of navigation actions for pages, **Workstation Setup**, **Settings**, **Inbox** and the contextual Assistant when enabled. **Workstation Setup** opens the workstation chooser. Typing filters the list. Arrow keys move, Enter opens the selection, and Escape returns focus to Settings, or to Inbox when the sidebar is collapsed. Actions that could accept work, such as seed or index, only open their page, where the existing review step still applies. While the panel is open it is the only overlay.

<a id="pairing-and-keychain-agreed-target"></a>

## Pairing and Keychain

**Distributed flow:** Gateway URL → operator approval once → macOS Keychain or Linux D-Bus Secret Service (or explicit Linux session-only mode) → authenticated reconnect. [Verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md) records actual checks; injected secret-store tests do not establish live Keychain/Secret Service or installed-app passes.

| Step | Behavior |
| --- | --- |
| Enter URL | Pin one validated origin: remote HTTPS or loopback HTTP. A new installation waits for Connect. Explicit connection may reuse a known pairing/access reference for the selected origin. An explicit URL restores only its own known reference. |
| Start / approve | Persist the exact request ID and pairing polling secret before HTTP (written to macOS Keychain, Linux Secret Service, or held in process memory when Linux session-only mode is active). The app displays request ID/code; an independently authenticated Operator approves it within the ten-minute challenge window. IDs/codes/installation markers alone grant no API access. |
| Save / connect | Authenticate the issued scoped Native credential, check compatibility, then save its secret in Keychain/Secret Service (or memory in Linux session-only mode) before reporting connected. Register/reuse the protected installation. Settings retain only origin/deployment/credential references (`system_keyring` or `session_only` storage mode) and recovery state. |
| Reconnect | Read the exact installation/origin keyring item (`system_keyring`) or live session memory, authenticate and verify the saved deployment. Never scan other items or fall back silently to files or unauthenticated access. Missing/locked Linux Secret Service requires either unlocking it and retrying or explicitly choosing session-only mode. |
| Recover | Lost HTTP outcomes and failed secret-store promotion retain the exact ID/secret/issuance intent. Retry replays that request; denied/expired/revoked access requires explicit Pair again. Keychain/Secret Service locked/denied/unavailable and network failures remain separate actionable states. |
| Stop / resume | Change gateway URL or leave setup to cancel/fence client callbacks. Focus loss pauses pending transport; focus return in setup resumes the retained request. Local cancellation does not revoke server access or cancel accepted jobs. |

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
