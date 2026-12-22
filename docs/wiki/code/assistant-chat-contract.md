# Assistant chat contract

The typed wire contract for the native contextual Assistant lives in [`chat.rs`](../../../crates/fleetworks-contracts/src/chat.rs). V1 serves one endpoint, `POST turns`, over HTTP and over local IPC (`IpcOperation::ChatTurnSubmit`, `chat_turn_submit`). It checks the caller and the request and answers `{"status":"ok"}` (`ChatTurnAck`). It stores nothing, starts no job, and never writes an assistant reply. The backend advertises `chat` as `supported`, and the native composer clears its draft on send. On a failure the text comes back if nothing new was typed. The HTTP and IPC parity test checks the ok reply and a 400 for empty input on both transports. The view parts are described in [native-design-system.md](native-design-system.md#assistant-conversation-parts).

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

The [V2 wire contract](../../../crates/fleetworks-contracts/src/chat/qa.rs) uses the Embedded companion's inherited Unix socket. Distributed retains authorized notices. **Settings → Computer → Assistant & Runtime** controls Embedded inference and shows startup or recovery details. Today and Host Pulse keep deterministic diagnostics reachable. Open contextual Assistant through a supported source action. General offers supported starters, and the free-form composer requires an admitted exact source. Direct evidence stays available independent of inference.

The **Assistant** tab in Venture opens the shared conversation dock beside the current screen. Workstation docks reflow Today, setup, and Studio on wider windows. On compact windows, the dock is a drawer. **Computer settings** opens recovery details while preserving the selected conversation and draft. A failed worker disables sending until it is ready.

The inspector pins the attached source identity and current selection. **Ask Assistant** on an inline published Studio result opens the conversation dock beside that result. **Review product** closes the dock and returns focus to the result. A mark change within one finding retains its admitted conversation and draft, and replies keep their original context. Changing source, revision, owner, registration or authority retires the old visible binding. Each accepted callback must match the current authority and selection. Send is available with nonempty content and admitted source and thread.

### Prompt flow

[![Native Inbox prompt flow from the composer to the Embedded companion and back](../../diagrams/inbox-prompt-flow.svg)](../../diagrams/inbox-prompt-flow.html)

1. The Rune composer sends the question, a request ID, the registered request context, the selected thread scope, and an optional source reference. The companion authorizes the request and rechecks the current registration. Evidence, resolved focus and eligible conversation history come from the backend. A request-ID replay returns the original authorized turn. [Native Inbox](../../../apps/fleetworks-desktop/src/inbox_qa.rs) · [Embedded transport](native-connections.md#backend-types-and-parity)
2. Every new reply requires a ready generator. During admission, the local NLP worker has up to 100 ms to extract terms, subjects, verbs, entities, references, corrections, negation and time hints. The resolver combines those signals with an authorized attachment or verified prior focus to choose a supported intent before reading evidence and starting Thinking. NLP Off, unsupported language, saturation or timeout use bounded fallback routing. The original question stays available for generation. [NLP service](../../../crates/argos-osint-core/src/nlp/mod.rs) · [Conversation resolution](../../../crates/argos-osint-api/src/inbox_qa/conversation.rs)
3. Admission freezes facts for the resolved subject. Current readiness, host metrics and job reads keep their current authorization and freshness requirements. In Embedded, the Assistant and toolbar use the same companion sampler for CPU, memory, and storage volume readings. Supported historical subjects may cite the Embedded observation journal, provided the caller can still read the resource. A historical citation keeps its original time and coverage, while admission records a separate retrieval time. A readiness range ending at the question's reference instant can also include a separately retrieved fresh reading. A running-jobs list includes the scoped count and up to two names the registration can read. [Evidence lookup](../../../crates/argos-osint-api/src/inbox_qa.rs) · [Observation journal](storage.md#embedded-workstation-observation-journal)
4. The leased executor presents **Queued** during admission and starts **Thinking** on the resident GPT-2 worker. An idle executor publishes and claims a queued turn on each 250 ms pass, so queueing spends little of the evidence freshness window. The companion supplies eligible facts, the resolved focus, and any authorized earlier exchange needed to interpret the current question. GPT-2 emits a constrained planning summary. The companion verifies its required source references, wording and token bounds against the frozen evidence. It commits the summary and its monotonic inference duration with the transition to **Writing**. [Planner](../../../crates/argos-osint-api/src/inbox_qa/decision.rs) · [Executor](../../../services/api-host/src/inbox_qa_service.rs)
5. A new request on the same worker writes the answer using the accepted summary once, the latest question and the selected authorized evidence. Both passes fit whole observations using the model tokenizer. The companion verifies the reply against the authorized sources and time range before publication. A worker must negotiate both passes to serve a new turn. [Worker contract](../../../crates/fleetworks-contracts/src/qa_worker.rs) · [Decoder](../../../tools/assistant-bert/src/dialogue.rs)
6. The Inbox reconciles the latest turn by event cursor. Provisional text is labeled **Draft · unverified** until a terminal reply replaces it. The timed brain control opens the accepted summary while Writing continues. **Back to transcript** returns to the same exchange. **Sources** opens the findings for the selected reply with their observation times. **Back to reply** returns to the reply. Stop seals the current turn and preserves committed findings. [Native transcript](../../../apps/fleetworks-desktop/src/inbox_qa.rs) · [Turn store](../../../crates/argos-osint-core/src/storage/inbox_qa.rs)

### Conversation and retention

**General Chat** answers from the current workstation context visible across Inbox surfaces. It uses short statements about readiness, scoped job activity, visible notifications, and host CPU, memory, and disk usage with their relative pressure. General excludes operational logs and starts each question with a fresh scope. The legacy unthreaded path can answer general knowledge and mixed questions. For questions about visible Inbox notifications, the desktop supplies priority-ordered groups, severity and counts. The worker decodes the supplied values and the companion verifies them against the submitted summary. The summary comes from the desktop and carries no backend citation.

An attachment for an ordinary question appears in the initial transcript preview on threaded companions and in the composer on legacy unthreaded companions. A paperclip labels the source, and the × control removes it before sending. The attachment applies to one submission and stays on retries of that request. An explicit source thread limits every answer to the attached job or readiness check. On the legacy unthreaded path, an unrelated general question can still resolve independently of an attachment. For a workstation question, an explicit selection or correction takes precedence over retained focus. A follow-up can reuse its authorized subject, accepted intent, time interval and constraints for a new evidence read. “What about now?” cites the fresh observation alone. “Compare with the previous reading” can add an older observation of the same authorized source as a separately timestamped citation. If a pronoun could refer to several subjects, Assistant asks for a choice and can apply the answer on the next turn. Calendar phrases such as “since yesterday” use the Embedded workstation's local timezone. An ambiguous date can prompt a request for a specific interval. Pending choices survive cancelled and failed attempts until a verified reply supersedes them.

In a published dataset job thread, **What did this analysis find?** reads the selected workstation’s completed publication and verification receipt. **What drove the change?** reports the weekly comparison and separates within-group change from a change in group shares. **Show the breakdown** uses the saved subgroup comparison when available, with the leading subgroup’s contribution and its own source examples. The first subgroup is the first group after the aggregate row in the evidence table. Contributions describe observed differences. Their operational cause remains unknown.

**Are these links confirmed?** reports agreements and differences in the top candidate pair while leaving identity unresolved. **Is there target leakage?** checks for a published feature that was dated after the prediction cutoff. Absence of this finding cannot establish that every feature was available in time. **How many rows were checked?** reports verification coverage separately from eligible rows. Publication questions omit the job log tail. Fixed wording, numeric summaries and bounded source IDs keep raw labels, cells and field names out of the model context. Verified Next questions stay on the same job. [Evidence selection](../../../crates/argos-osint-api/src/inbox_qa/analysis_evidence.rs)

A diagnostic answer keeps verified job failure reasons separate from search-readiness evidence. “And now?” rechecks a uniquely correlated authorized job. An explicit comparison or a verified comparison route can request its earlier observation. Search can be unavailable with an unconfirmed cause. An uncorrelated background indexing observation remains a readiness or journal finding.

A verified reply can offer two **Next** links. In a source thread, the links keep the exact attached ID and submit a fresh read of that source. The companion verifies the originating reply, exact prompt, thread and access before admitting it. Guided General Chat submits a selected Next link directly. An empty guided General transcript offers up to two starter questions based on authorized workstation observations. An elevated or critical resource reading can offer a question about the resource under the most pressure. The native General screen submits only supported starter and Next actions across capability versions. Unverified replies and requests to suppress suggestions omit the Next row.

**Chat threads** at the upper left opens saved conversations for review and follow-up. The thread title sits beside it. In the active thread header, a source thread displays `name: ID` (the name and the job or readiness check ID), while the **Chat threads** list displays the short name. **Collapse transcript** at the far right hides the conversation and composer. The bottom strip offers a **Threads** shortcut with the saved source thread count and an **Expand transcript** chevron. When General is the only thread, the shortcut reads **General Chat** and reopens that conversation. Expanding restores the current view and draft. Each General question starts independently with current authorized workstation context available to the intent router. An explicit comparison in a source thread can reuse an eligible observation of that same source. The list and transcript survive a companion restart for the same authorized registration. The companion saves up to 16 threads and the newest 16 settled exchanges in each. It rechecks access to the source and citations when returning a saved transcript. An authorization failure while loading the thread list or General history clears the cached transcript and requires fresh settings before restoring access. [Thread scope and API](../../../crates/fleetworks-contracts/src/chat/qa_threads.rs)

The thread list uses a leading right arrow for the current conversation. The X at the end of a saved source thread reveals `delete`. Confirming removes that conversation and its saved replies from the current registration. If its turn is active, the conversation remains available until it settles. General remains the default. [Saved thread storage](../../../crates/argos-osint-core/src/storage/inbox_qa/threads.rs)

**Previous exchange** and **Next exchange** sit below the scrolling transcript and browse completed turns in the current thread. An arrow hides at its corresponding end. A new submission returns the transcript to the current turn. Messages show the workstation's local time when available. The response stopwatch appears at the upper right of the reply, on the same row as its timestamp. **Sources** is the first control at the bottom left when the reply has findings. **Used previous exchange** indicates that a retained subject, choice or exchange informed the reply.

General assembles a current snapshot within the caller's workstation permissions. A workstation overview can cite overall check results, active job state, and host CPU, memory and disk usage. Host pressure uses the same thresholds as the toolbar, with elevated pressure starting at 85% and critical pressure at 95%. The intent router selects relevant observations and the worker fits whole facts in its input window. Each reply keeps its observation times. For authorized log details, open the relevant job's source thread or its Jobs log view.

The live turn store keeps up to 16 turns per registration for 15 minutes. Reusable focus, pending choices, plans, replay and verified Next selections follow this shorter window and the credential, registration, access epoch and history-generation fences. Recall can use up to two eligible completed exchanges from that window. Earlier companion releases keep their rolling registration history. Turning inference off cancels active work and clears the saved threads, transcripts and live turns. Observations in the separate journal expire independently. [Turn store](../../../crates/argos-osint-core/src/storage/inbox_qa.rs)

### Example workstation questions

| What you want to know | Ask |
| --- | --- |
| Active or queued jobs | “What jobs are running?” for a list, “Any jobs running?” for a count, or “How busy is the job queue?” |
| Retries and recent failures | “Any jobs waiting to retry?” or “Any failed jobs in the last 24 hours?” |
| CPU, memory, and disk | “What is the current resource consumption in workstation?” or “How much RAM is the API host using?” |
| Service readiness | “Any blockers on this workstation?” or “What are the current unresolved status checks about?” |
| Actor catalog and index | “Does the catalog need seeding?” or “Is the actor index ready for use?” |
| An attached job’s current state | “What is the current status of this job?” |
| An attached job’s progress | “How far along is it?” |
| Logs for an attached job | “Any errors or warnings for this job?” |
| An attached readiness check | “Why is this readiness check in its current state?” |
| Inbox notifications | “What are my most important notifications?” |

### Jobs and Inbox triage

In Inbox, **View status** on a readiness notification opens the current check. **Open Job Logs** on a job notification opens the selected job and its log view in **Jobs**. Navigation uses the ordinary destination authorization.

Venture and Workstation show the same authorized workstation notification groups. The Venture dock also lists local application update notices and links to **Downloads**. Searching or marking a notice read leaves the current destination in place. Explicit actions on workstation notices open the authorized Workstation destination.

The native Inbox retains notifications for jobs it observes running or failing. They return when the same registered workstation reconnects to that backend. Select the **X** in a notification’s action area to delete that saved notification permanently.

The `goto thread` question mark opens and expands the conversation for the selected source. Once Assistant is ready, it automatically submits one question based on where the shortcut was selected. The transcript centers the Assistant response for shortcut turns, including when you reopen the thread. A verified opening answer offers two source-specific Next questions. Questions you enter in the composer appear with their replies.

| Shortcut location | Question |
| --- | --- |
| Job details | “How far along is it?” |
| Job notification | “What happened with this job?” |
| Readiness notification | “What happened with this readiness check?” |

On guided companions, each explicit shortcut opens a fresh thread for the selected source. Use **Chat threads** to reopen a saved conversation. Older threaded companions share one thread for a job notification and its detail screen. Job names use up to four words. Each new status or progress question reads the scoped job's current lifecycle state and verified counters. When a job has a verified positive total, the answer includes its completed count, total, and whole percentage rounded down. A paused Actor Seed keeps the committed checkpoint from the Stop action. A seed worker that records a failure retains its latest committed counts. Actor Reindex progress measures acknowledged scan rows against the canonical actor records counted at the start of the scan. The scan can reach 100% while the job is still catching up or promoting the index. Log and diagnostic questions can use up to two short excerpts from the newest authorized log entries for that job, with their recorded event times. This reads at most one page of 16 entries with a one-second deadline. The worker fits the excerpts and their prompt overhead within half the available input window. Job status remains available when log retrieval cannot supply the excerpts. A readiness notice uses a fresh observation, with registration status supplied by the caller’s verified registration. Earlier replies retain the findings that supported them.

**Workstation data expired** and **Verified answer unavailable** offer **Retry** in the lower-right corner of the response when Brain is ready and the question's scope is known. One press resubmits the same question in the selected conversation after 500 milliseconds. If the new reply also needs recovery, the second and final attempt waits one second. Each attempt starts a fresh authorized observation and preserves the composer draft. A reply, a different failure, or leaving the response before the next attempt ends recovery. After two failed attempts, the response shows **Retry limit reached**.

### Vigil observation admission

The workstation Assistant neither opens nor lists Vigil observation threads. In standalone [Vigil](watch.md), choose **View in Studio** for an authorized observation. Viewing leaves collection, external lookups and review state under their existing explicit controls.

The companion API still accepts an exact retained observation under the versioned R3 capability. It revalidates the owner's registration and permission before and after resolving bounded evidence. The owner and observation ID identify the retained thread. An interval aggregate cannot identify a thread.

An exact published finding retains its established deterministic thread; guided Job and Readiness launches keep fresh instances.

### Models and lifecycle

GPT-2 Small is the default Embedded Assistant checkpoint. It loads its weights once and remains resident across both passes and subsequent turns. A retained GPT-2 Medium preference can select the compatible larger pack. Older Automatic and FLAN preferences select GPT-2 Small for Inbox turns. The independent generator, classifier and NLP paths have their own callers and models. [Pack deployment](../../../deploy/inbox-qa.md)

| Pass | Ordinary input target | Maximum input | Output |
| --- | ---: | ---: | ---: |
| Thinking | 512 | 928 on the current checkpoints | 64 trace tokens ordinarily, up to 96 for a fuller record |
| Writing | 512 | 896 on the current checkpoints | Up to 128 positions, 60 words and 1,024 bytes |

Each pass derives its maximum from the verified checkpoint's input capacity after reserving its output positions. The worker counts framing, the question, the plan, and eligible context with the active tokenizer. Short turns use the ordinary target. An attached source can use the expanded window for whole authorized observations and bounded log excerpts. Legacy two-pass packs retain their negotiated limits. The brain control shows Thinking time in seconds at the center of the footer. The context meter at the right shows Thinking input use and its fitted window while the trace is open. Returning to the transcript restores Writing usage.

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
| `qa_threads`, `qa_thread_history` | Registered Native backend or workstation activity read, with current grants for returned sources |
| `qa_open_thread` | Registered Native interactive submit and the selected source’s read grant |
| `qa_delete_thread` | Registered Native interactive submit, the source thread’s current revision, and its source read grant |
| `qa_cancel` | Registered Native interactive submit |

Settings can include the current provision, verification, model load, or activation stage. An unavailable reason is a fixed code such as `pack_missing`, `pack_invalid`, `sandbox_unsupported`, `worker_start_failed`, `insufficient_resources`, or `model_provision_failed`. The notification feed remains available during setup and inference changes.

The optional `stage` travels with the latest turn and its ordered events for cursor-gap recovery. A turn's `provisional_reply` carries its bounded accumulated draft. A `provisional_delta` is ordered with the other events and has no citations. The canonical terminal turn and its verified findings replace the draft. Terminal transitions clear provisional text, including previously retained draft event text. A recovered turn with a partly published reply is sealed before it can append a second draft. Each active registration can submit one turn at a time. Per-placement worker and lease limits keep the pending work bounded. [V2 wire contract](../../../crates/fleetworks-contracts/src/chat/qa.rs)
