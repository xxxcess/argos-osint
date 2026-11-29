# Assistant chat contract

The typed wire contract for the native contextual Assistant lives in [`chat.rs`](../../../crates/fleetworks-contracts/src/chat.rs). V1 serves one endpoint, `POST turns`, over HTTP and over local IPC (`IpcOperation::ChatTurnSubmit`, `chat_turn_submit`). It checks the caller and the request and answers `{"status":"ok"}` (`ChatTurnAck`). It stores nothing, starts no job, and never writes an assistant reply. The backend advertises `chat` as `supported`, and the native composer clears its draft on send. On a failure the text comes back if nothing new was typed. The HTTP and IPC parity test checks the ok reply and a 400 for empty input on both transports. The view parts are described in [native-design-system.md](native-design-system.md#assistant-conversation-parts-chat_uirs).

## Routes

| Method | Path | Needs |
| --- | --- | --- |
| POST | `/api/v1/workstation/chat/turns` | Native credential, `SubmitInteractive` and a registration. **Served**: answers ok. |
| GET | `/api/v1/workstation/chat/threads` | `ReadWorkstationActivity` and a registration. Not served yet. |
| GET | `/api/v1/workstation/chat/messages` | `ReadWorkstationActivity` and a registration. Not served yet. |
| GET | `/api/v1/workstation/chat/events` | `ReadWorkstationActivity` and a registration. Not served yet. |

The server rechecks every permission. Advertising `chat` says what the backend implements, not what a caller may do.

## Capability

`Capabilities.chat` is absent when the backend does not implement chat. When present it carries a `version` and an `availability` of `supported`, `unsupported` or `unavailable`. These are kept apart from permissions and configuration so a client can say why sending is off. `ChatCapabilities::can_send` is true only for an exact version match that is `supported`.

## Turn

A turn request carries a durable `request_id`, the registered `context`, an optional `thread_id` with `expected_thread_revision`, a typed `source` (`actor`, `job`, `cycle` or `readiness` plus an ID) and the operator's `input`.

- The caller never sends evidence. The server resolves evidence for the source from its own authorized data. A request with an unknown field, including an `evidence` field, is rejected.
- A revision needs a thread ID.
- Input is at most 4 KiB, not empty, and holds no control character other than a newline or tab.
- The request's registration and context revisions must match the caller's current registration, or the reply is 409.
- The turn source must be a job, cycle or readiness check. The native app does not send from a plain page.
- V1 replies with `ChatTurnAck` only. `ChatTurnReceipt` (request, thread, turn, message and job IDs, revision, state, `reused`) is typed for the later durable version.

## Reads

| Read | Bounds |
| --- | --- |
| Messages | At most 50 per page. A page is at most 256 KiB. |
| Events | At most 100 per page. A read waits at most 4 seconds. Events are ordered by `sequence` and resume from `after`. |
| Final answer | At most 32 KiB. |
| Sources on a message | At most 16. Each is a kind, an ID and a short label, never evidence text. |

Turn states are `queued`, `running`, `retrying`, `final` and `failed`. V1 is a status, then one final answer. There is no partial text, no tool execution and no automatic publication.

## Inbox QA V2

The [V2 wire contract](../../../crates/fleetworks-contracts/src/chat/qa.rs) is available through the Embedded companion's inherited Unix socket. Distributed retains Inbox notifications. For Embedded, the **Brain** card under **Settings → Connection → Compute** shows Assistant startup progress and problems with its files. Open the Assistant composer from the toolbar bell. Workstation Status keeps deterministic diagnostics accessible independently. The Inbox prompts the operator to enable inference when it is off. The composer requires a ready generator. The transcript starts empty. Assistant reply text appears when a submitted question reaches the generator.

### Prompt flow

[![Native Inbox prompt flow from the composer to the Embedded companion and back](../../diagrams/inbox-prompt-flow.svg)](../../diagrams/inbox-prompt-flow.html)

1. The Rune composer sends the question, a request ID, the registered request context, and an optional source reference. The companion authorizes the request and rechecks the current registration. Evidence, resolved focus and conversation history come from the backend. A request-ID replay returns the original authorized turn. [Native Inbox](../../../apps/fleetworks-desktop/src/inbox_qa.rs) · [Embedded transport](native-connections.md#backend-types-and-parity)
2. Every new reply requires a ready generator. During admission, the local NLP worker has up to 100 ms to extract terms, subjects, verbs, entities, references, corrections, negation and time hints. The resolver combines those signals with an authorized attachment or verified prior focus to choose a supported intent before reading evidence and starting Thinking. NLP Off, unsupported language, saturation or timeout use bounded fallback routing. The original question stays available for generation. [NLP service](../../../crates/argos-osint-core/src/nlp/mod.rs) · [Conversation resolution](../../../crates/argos-osint-api/src/inbox_qa/conversation.rs)
3. Admission freezes facts for the resolved subject. Current readiness, host metrics and job reads keep their current authorization and freshness requirements. In Embedded, the Assistant and toolbar use the same companion sampler for CPU, memory, and storage volume readings. Supported historical subjects may cite the Embedded observation journal, provided the caller can still read the resource. A historical citation keeps its original time and coverage, while admission records a separate retrieval time. A readiness range ending at the question's reference instant can also include a separately retrieved fresh reading. A running-jobs list includes the scoped count and up to two names the registration can read. [Evidence lookup](../../../crates/argos-osint-api/src/inbox_qa.rs) · [Observation journal](storage.md#embedded-workstation-observation-journal)
4. The leased executor presents **Queued** during admission and starts **Thinking** on the resident GPT-2 worker. The companion supplies eligible facts, the resolved focus, and any authorized earlier exchange needed to interpret the current question. GPT-2 emits a constrained planning summary. The companion verifies its required source references, wording and token bounds against the frozen evidence. It commits the summary and its monotonic inference duration with the transition to **Writing**. [Planner](../../../crates/argos-osint-api/src/inbox_qa/decision.rs) · [Executor](../../../services/api-host/src/inbox_qa_service.rs)
5. A new request on the same worker writes the answer using the accepted summary once, the latest question and the selected authorized evidence. Both passes fit whole observations using the model tokenizer. The companion verifies the reply against the authorized sources and time range before publication. A worker must negotiate both passes to serve a new turn. [Worker contract](../../../crates/fleetworks-contracts/src/qa_worker.rs) · [Decoder](../../../tools/assistant-bert/src/dialogue.rs)
6. The Inbox reconciles the latest turn by event cursor. Provisional text is labeled **Draft · unverified** until a terminal reply replaces it. The timed brain control opens the accepted summary while Writing continues. **Back to transcript** returns to the same exchange. **Sources** opens the exact cited values with their original times. **Back to reply** returns to the reply. Stop seals the current turn and preserves committed citations. [Native transcript](../../../apps/fleetworks-desktop/src/inbox_qa.rs) · [Turn store](../../../crates/argos-osint-core/src/storage/inbox_qa.rs)

### Conversation and retention

Assistant answers general questions using the selected local model's knowledge. A question with a distinct workstation request and a general question can return a generated explanation alongside exact workstation observations the current registration may read. The model generates the general clause separately. The app displays the original local facts and their sources. For questions about visible Inbox notifications, the desktop supplies priority-ordered groups, severity and counts. The worker decodes the supplied values and the companion verifies them against the submitted summary. The summary comes from the desktop and carries no backend citation.

An attached source appears as a paperclip tag with its name or type. Use the tag’s × control to remove it before sending an ordinary question. The attachment applies to one submission and stays on retries of that request. A standalone general question stays on the general answer path even if a client attaches a source. For a workstation question, an explicit selection or correction takes precedence over retained focus. A follow-up can reuse its authorized subject, accepted intent, time interval and constraints for a new evidence read. “What about now?” cites the fresh observation alone. “Compare with the previous reading” can add an older observation of the same authorized source as a separately timestamped citation. If a pronoun could refer to several subjects, Assistant asks for a choice and can apply the answer on the next turn. Calendar phrases such as “since yesterday” use the Embedded workstation's local timezone. An ambiguous date can prompt a request for a specific interval. Pending choices survive cancelled and failed attempts until a verified reply supersedes them.

A diagnostic answer keeps verified job failure reasons separate from search-readiness evidence. “And now?” rechecks a uniquely correlated authorized job. An explicit comparison or a verified comparison route can request its earlier observation. Search can be unavailable with an unconfirmed cause. An uncorrelated background indexing observation remains a readiness or journal finding.

A verified reply can offer two **Next** links with distinct supported reads, such as a readiness refresh and a comparison of the same authorized indexing job. With a scoped journal and no correlated job, a history question can be the second link. Activating either submits the displayed prompt as a new turn while preserving the draft and attachment. The companion verifies the originating reply, exact prompt, subject and access before admitting a new turn. Suppressed suggestions, unverified replies and a single eligible route omit the row.

On companions advertising `inbox-qa-history-v1`, **Previous exchange** and **Next exchange** browse completed turns. An arrow hides at its corresponding end. A new submission returns the transcript to the current turn. Messages show the workstation's local time when available. The stopwatch shows elapsed response time at the bottom left of the transcript. A pinned meter at the top of the transcript shows the observed generator context usage. **Used previous exchange** indicates that a retained subject, choice or exchange informed the reply.

Focus, pending choices and accepted plans follow the turn store's 15-minute expiry and credential, registration, access epoch and history-generation fences. Each registration has a rolling window of up to 16 turns. Accepting a new turn at that limit removes the oldest settled turn. An in-window request replay returns the original turn, and a registration with active work must settle or stop it before sending again. Reusable focus or choices are published with verified terminal replies. Recall can use up to two completed exchanges with a stored generator reply and valid usage, subject to the same scope and exclusions. For “What was your last answer?” the model evaluates the latest retained reply as the approved answer. Turning inference off cancels active work and clears retained conversations and plans. Observations in the separate journal expire independently. [Turn store](../../../crates/argos-osint-core/src/storage/inbox_qa.rs)

### Example workstation questions

| What you want to know | Ask |
| --- | --- |
| Active or queued jobs | “What jobs are running?” for a list, “Any jobs running?” for a count, or “How busy is the job queue?” |
| Retries and recent failures | “Any jobs waiting to retry?” or “Any failed jobs in the last 24 hours?” |
| CPU, memory, and disk | “What is the current resource consumption in workstation?” or “How much RAM is the API host using?” |
| Service readiness | “Any blockers on this workstation?” or “What are the current unresolved status checks about?” |
| Actor catalog and index | “Does the catalog need seeding?” or “Is the actor index ready for use?” |
| A selected job or cycle | “How's this job doing?” or “Has this cycle finished?” |
| Logs for a selected job or cycle | “Any errors or warnings for this job?” |
| Active backend | “Which backend am I connected to?” |
| A fresh reading of the last supported subject | “And now?” |
| A new reading compared with the prior observation | “Compare with the previous reading.” |
| Current progress of an attached job | “How far along is it?” |
| Recorded index activity | “What happened to the index since yesterday?” Local coverage determines which observations are available. |
| Checks mentioned in the previous reply | After “Status check?”, ask “Which ones are unresolved?” or “What are the 7 failed ones?” The reply uses the counts from the earlier summary to identify the group and checks its current state. |
| The previous exchange | “What was your last answer?” or “Recap the last exchange.” |
| General knowledge | “What is the capital of Japan?” |
| Standalone arithmetic | “What is 5 * 5?” Thinking records the exact equation and Writing uses its result. |
| Workstation observation with an explanation | “What is the current memory usage, and what is RAM?” |
| Inbox notifications | “What are my most important notifications?” |

### Jobs and Inbox triage

In Inbox, **View status** on a readiness notification opens the current check. **Open Job Logs** on a job notification opens the selected job and its log view in **Jobs & Logs**. Navigation uses the ordinary destination authorization.

The native Inbox retains notifications for jobs it observes running or failing. They return when the same registered workstation reconnects to that backend. Select the **X** in a notification’s action area to delete that saved notification permanently.

**Explain in Assistant** on a job or notification opens Inbox, focuses an empty composer, and shows the attached source in the transcript area. Sending a question uses that source and returns to the conversation. Status and progress questions use the scoped job's current lifecycle state and verified counters. Log and diagnostic questions can use up to two short excerpts from the newest authorized log entries for that job. This reads at most one page of 16 entries with a one-second deadline. The worker fits the excerpts and their prompt overhead within half its negotiated input window. Job status remains available when a tail read times out, authorized records are absent, or the worker cannot use the excerpts. For supported failed maintenance jobs, diagnostic answers can include allowlisted reasons such as the worker lease recovery limit. Standalone greetings skip the job lookup. A readiness notice uses a fresh observation, with registration status supplied by the caller’s verified registration.

After an attached question's evidence expires, **Retry question** becomes available when Brain is Ready and the composer is empty. It restores the question and attachment. The next Send authorizes a fresh request and reads the selected source again.

### Models and lifecycle

GPT-2 Small is the default Embedded Assistant checkpoint. It loads its weights once and remains resident across both passes and subsequent turns. A retained GPT-2 Medium preference can select the compatible larger pack. Older Automatic and FLAN preferences select GPT-2 Small for Inbox turns. The independent generator, classifier and NLP paths have their own callers and models. [Pack deployment](../../../deploy/inbox-qa.md)

| Pass | Ordinary input target | Maximum input | Output |
| --- | ---: | ---: | ---: |
| Thinking | 512 | 800 | 64 trace tokens ordinarily, up to 96 for a fuller record |
| Writing | 512 | 800 | Up to 128 positions, 60 words and 1,024 bytes |

The worker counts each serialized input, including framing, with the active tokenizer. Each pass can expand independently when required content needs more room. The accepted trace occupies only its actual space in Writing. At the example caps, 64 of 512 input tokens is 12.5% and 96 of 800 is 12%. Both inference requests fit GPT-2's 1,024 positions. The centered meter shows Thinking input use and its fitted window while the trace is open. Returning to the transcript restores Writing usage. The brain control shows only Thinking inference time. The footer stopwatch shows total turn time.

Turning Brain off reaps the resident worker and clears retained turns. A model change fences active output and keeps completed exchanges under their existing history lifetime. Legacy Decision settings still decode and have no effect on startup or a running worker. Missing, incompatible and resource-constrained packs expose the corresponding startup state. An expired live observation produces insufficient context. The companion checks the same lease, authorization and deadline for plan acceptance and reply publication. It can drain and discard a late Thinking or Writing response within the separate worker execution limit, then reuse the healthy worker for the next turn. [Worker handshake](../../../crates/fleetworks-contracts/src/qa_worker.rs) · [Turn transport](../../../crates/fleetworks-contracts/src/chat/qa.rs)

For private worker protocol changes, compile the contracts crate and both standalone worker binaries. The listener and model process include the shared protocol source under their own module roots. Use the worker-pack CI lane to check those imports before relying on packaged inference. [Standalone manifest](../../../tools/assistant-bert/Cargo.toml) · [Worker-pack CI](../../../.github/workflows/fleetworks-inbox-qa-pack.yml)

### Operations

| Private operation | Permission |
| --- | --- |
| `qa_settings` | Registered Native backend read |
| `qa_settings_update` | Registered Native `manage_inbox_qa`, current setting revision |
| `qa_turn_submit` | Registered Native interactive submit and the evidence source’s read grant |
| `qa_related_activity` | Registered Native backend read for readiness or workstation activity read for a job |
| `qa_latest`, `qa_events`, `qa_history` | Registered Native workstation activity read |
| `qa_cancel` | Registered Native interactive submit |

Settings can include the current provision, verification, model load, or activation stage. An unavailable reason is a fixed code such as `pack_missing`, `pack_invalid`, `sandbox_unsupported`, `worker_start_failed`, `insufficient_resources`, or `model_provision_failed`. The notification feed remains available during setup and inference changes.

The optional `stage` travels with the latest turn and its ordered events for cursor-gap recovery. A turn's `provisional_reply` carries its bounded accumulated draft. A `provisional_delta` is ordered with the other events and has no citations. The canonical terminal turn and its verified findings replace the draft. Terminal transitions clear provisional text, including previously retained draft event text. A recovered turn with a partly published reply is sealed before it can append a second draft. Each active registration can submit one turn at a time. Per-placement worker and lease limits keep the pending work bounded. [V2 wire contract](../../../crates/fleetworks-contracts/src/chat/qa.rs)
