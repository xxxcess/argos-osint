# Set up Embedded Inbox Assistant

Inbox Assistant starts off. In an Embedded workstation, turn on **Assistant** in **Settings → Computer**. Open Inbox from the toolbar bell and use its Assistant composer. Sending becomes available when the generator is ready. The composer shows the reason whenever sending is unavailable, and completed responses show the measured context usage.

GPT-2 Small runs Thinking and Writing on one resident worker. In **Settings → Computer**, the **Assistant** switch controls inference and displays startup status. Existing Decision preferences are accepted for compatibility.

Workstation Status keeps its deterministic warnings and diagnostic checks available during startup and when inference is off.

## Verified offline packs

New macOS and Linux x86_64 packages with Embedded carry the verified platform worker, runtime libraries and GPT-2 Small checkpoint. The companion verifies the included files and uses the packaged default even if the profile still has a compatible GPT-2 Small pack installed. The **Assistant** switch in **Settings → Computer** controls inference.

For packages built from source, Quick Start retrieves the pack with a matching Embedded smoke receipt for the selected revision and platform. A desktop-only Quick Start refresh carries the verified hosted companion and its worker together. [Mac Quick Start](../apps/fleetworks-desktop/README.md#macos-quick-start)

Profile installation remains available for older apps without bundled support and for model upgrades. Use the offline pack and digest record for the app’s architecture. Obtain the digests from the trusted release or the exact CI artifact used for verification. The importer verifies the archive, manifest, native architecture, worker, libraries, and pinned model assets.

```sh
python3 scripts/fleetworks_qa_pack.py install \
  --target "$TARGET" --archive "$QA_ARCHIVE" \
  --archive-sha256 "$QA_ARCHIVE_SHA256" --manifest-sha256 "$QA_MANIFEST_SHA256" \
  --output "$PRIVATE_PACK_PARENT/$PACK_VERSION" --state-dir "$EMBEDDED_STATE_DIR"
```

Use the Embedded companion’s state directory for the selected installation. The pack parent and the private state directory must belong to the current user. To replace a pack, turn the Assistant Off, import into a new version directory, then enable it.

The default pack contains the verified worker, runtime libraries and GPT-2 Small. A compatible worker negotiates both passes. Update an older pack when the companion reports it is incompatible. Retained Automatic and FLAN preferences select GPT-2 Small, and an explicit GPT-2 Medium preference requires its verified pack. The companion runs one offline worker. The [news classifier](../docs/wiki/code/classifier.md) uses its own model and configuration.

Thinking and Writing each start with a 512-token input target. A compatible worker can expand each pass to the selected checkpoint's verified capacity after reserving output positions. The current 1,024-position checkpoints fit up to 928 Thinking input tokens and 896 Writing input tokens. The Thinking record fits 64 tokens ordinarily and up to 96 when expanded. Writing includes the accepted record and has up to 128 output positions, 60 words and 1,024 bytes. The context meter shows the fitted input window and token use for the pass on screen.

The Embedded companion requests GPT-2 Thinking and Writing with `FLEETWORKS_QA_TWO_PASS=1`. The worker confirms two-pass support in its Ready response before the composer enables Send. Replace packs that predate this capability with a verified pack for the current release and architecture. [Protocol and tokenizer limits](../docs/wiki/code/assistant-chat-contract.md#models-and-lifecycle)

## Host requirements

The worker requires Linux Landlock ABI 3 or newer, or macOS Seatbelt. The companion starts it with read access to the verified pack, selected model assets, and system loader. Workstation Settings and Inbox show whether the pack is missing or invalid, the sandbox is unavailable, or the worker has insufficient resources or cannot start.

At startup, the companion reserves 1 GiB of available memory for the workstation and its other workloads. The resident-memory limits are 2,048 MiB for GPT-2 Small and 4,608 MiB for GPT-2 Medium. If available memory cannot accommodate the chosen worker and the reserve, the Inbox composer reports insufficient resources. Model asset downloads also leave a 512 MiB reserve on the private profile filesystem. The fixture and operator ceiling `FLEETWORKS_QA_MEMORY_MIB` accepts 512 to 6144 MiB. The worker runs at reduced priority with one CPU thread by default. `FLEETWORKS_QA_CPU_THREADS` accepts 1 to 4.

With normal macOS memory pressure, Assistant admission counts free, file-backed and purgeable pages as RAM headroom. Under elevated pressure or if the kernel sample is unavailable, it uses the conservative system estimate.

The offline package smoke uses a 2,048 MiB ceiling and verifies Small without network access, including generated greetings and time-range clarification. The Linux pack job exercises Base separately. Turning inference off cancels active work, unloads workers, and leaves the preferences and Inbox notifications available.

## Local operational context

General Chat gives short, current answers about the workstation observations available across Inbox surfaces. It covers readiness, scoped jobs, notifications, and CPU, memory, and disk pressure. General excludes job logs. Notification answers preserve the priority and counts supplied by the desktop.

The question mark with the `goto thread` tooltip opens a fresh conversation for the selected source on guided companions and asks a question once Assistant is ready. The transcript shows only the Assistant response for that turn. From job details the shortcut asks about progress. From a job or readiness notification it asks what happened with the selected job or check. **Chat threads** in the transcript header opens saved conversations for review and follow-up. Each General question starts with current authorized observations. Guided General chats offer up to two starter questions based on available observations. Selecting a starter or Next question submits it directly. Older companions retain the editable General composer. Source-thread Next links initiate a fresh read of the same job or check. “How far along is it?” in a job thread cites the job's lifecycle state and recorded counts, with a whole percentage when the total is known. A job explanation can cite up to two short excerpts from its newest authorized log entries. The worker limits the extra prompt content to half the active input window. Use **Open Job Logs** on the notification to inspect the selected job’s scoped log view. [Contextual questions](../docs/wiki/code/assistant-chat-contract.md#jobs-and-inbox-triage)

The Embedded companion writes allowlisted observations to `context/workstation-context.sqlite3` under the selected `--state-dir`. Ordinary authorized readiness and job reads can contribute while Brain is off. The journal adds no polling, and entries reflect observed changes. Assistant history can be incomplete due to retention, collection gaps or resource visibility changes.

Keep the journal and its sidecars inside the owner-only Embedded state directory. The companion checks its deployment identity and protects it with the existing state lock. Turning Brain off stops execution and clears conversations, choices and response plans. The separate observation journal follows its seven-day and 10,000-event retention policy. Distributed deployments keep their existing notification path. [Storage and coverage](../docs/wiki/code/storage.md#embedded-workstation-observation-journal)

## Workstation question benchmark

Run the headless workstation benchmark through a packaged Embedded companion with private state, home and temporary directories. The benchmark checks the bundle target and companion SHA-256 against the app manifest before launch. It checks the GPT-2 Small default, then enables Assistant inference. Use the pack directory and manifest SHA-256 from a verified installation or artifact receipt. Match the app revision, platform and pack to your intended measurement.

```sh
mkdir -p .agent-scratch
python3 -B scripts/fleetworks_workstation_bench.py \
  --app "$FLEETWORKS_APP" --pack-dir "$QA_PACK_DIR" \
  --manifest-sha256 "$QA_MANIFEST_SHA256" > .agent-scratch/workstation-bench.json
```

Use `--inference-profile profile.json` to override token budgets for an isolated run. The JSON accepts `thinking_input_target`, `thinking_input_max`, `writing_input_target`, `writing_input_max`, `trace_target` and `trace_max`. Omitted properties use the shipped defaults. The benchmark validates the profile before launch. Use the same revision, pack, host, questions and warmup count for each comparison. Change one setting at a time after the packaged default flow passes CI.

The questions cover workstation readiness, resource usage, job counts, corrections and greetings. The benchmark completes one synthetic Actor Seed and pauses another after a partial checkpoint through registered IPC. It checks alternate progress phrasings against each job's committed counters and percentage. After restarting the companion, it verifies that the saved thread still cites the selected job and its pause log. A timeout in either companion shutdown preserves the completed question report and fails the run. A timeout before restart leaves the restart check unexecuted. A bare follow-up must cite just the fresh observation. An explicit comparison must cite the previous reading separately. The run submits more than 16 sequential questions to catch an idle admission limit.

Before seeding, the benchmark asks three broad readiness questions. Each answer must cite both the ready Gateway and the Actor catalog blocker. Separate checks cover requests for a blocker, a single readiness fact, and resource usage.

The JSON records both passes' actual token counts and timing, first-answer and completion p95, the resolved token budgets, submitted questions and starters, citations, correction outcomes and unsupported claims. Post-admission latency includes execution and IPC polling. On Linux the report also records peak resident worker memory observed from the kernel. Inspect failed cases by question, returned state, citations and admission versus generation timing.

The packaged smoke also exercises an attached notification after a synthetic Actor Seed commits progress. A test worker using the real checkpoint holds its first Thinking reply until the evidence expires. The report checks that the expired turn stays sealed and the same worker stays ready. Two subsequent questions in the same job thread check the reply and its findings against freshly read progress and verify that saved history preserves each pair. General uses current health, scoped job state, and host pressure for a workstation overview. The smoke checks the absence of job logs in General and verifies both suggested reads from a source shortcut. The test uses a disposable workstation and checks the worker's executable and process ancestry before releasing the reply. The Linux smoke reopens saved conversations after a companion restart and checks General's independent turns. The Linux debug workstation benchmark runs independently once the app and pack have passed artifact verification.

Use `--warmup-turns` for unmeasured greetings and `--iterations` to repeat the measured cases with a new isolated registration each time. A completed run reports case failures in JSON. Use `--fail-on-error` to also exit nonzero on a fact, route, or reply-style check failure. Launch, setup, and transport errors always exit nonzero.

For the Assistant readiness latency comparison, use the same benchmark version, hardware and CPU configuration on each target. Freeze the baseline and candidate packages and their respective packs. Run the baseline, then the candidate, five times on each target. Start a fresh benchmark process for every run with `--warmup-turns 1 --iterations 1 --fail-on-error`. Save each JSON report separately and record the collection order and thread configuration in the run log. The reports contain the configured memory limit. The comparator checks thread limits when the reports include them. It cannot verify collection order or physical hardware identity from the report files.

```sh
python3 -B scripts/fleetworks_qa_latency.py \
  --pair baseline-1.json candidate-1.json \
  --pair baseline-2.json candidate-2.json \
  --pair baseline-3.json candidate-3.json \
  --pair baseline-4.json candidate-4.json \
  --pair baseline-5.json candidate-5.json
```

The comparator requires at least 100 measured cases per side and matching workloads, warmups and token budgets. It pools the cases on each side, recomputes both p95 values, and exits 1 if either candidate p95 exceeds 110% of its baseline. Exit 2 indicates invalid or incomparable reports. The result includes the original SHA-256 of each report in the supplied pair order. `python3 -B scripts/fleetworks_qa_latency.py baseline.json candidate.json` runs a development-only comparison. Collect visible response and cancellation evidence separately from the headless IPC timings.

For visual review, use exact-revision Rune PNGs and accessibility trees from CI. Check that turns from job and notification shortcuts show only the Assistant response. Inspect attachment previews, General and source threads, the transcript footer, Thinking and Writing meters, trace navigation, Sources, history, Stop and retry at both capture sizes. The scripted thread captures open a saved job, activate **Sources**, collapse to its title strip and reopen the conversation. The Linux packaged window smoke opens Guided General with the verified bundled worker, submits a suggested question and checks its cited Actor catalog record. A separate compatibility window uses the older settings shape against the same packaged companion to verify editable text, live citations, Stop, the Thinking and Writing meters, and draft restoration after reopening. The headless report establishes model behavior. The Rune artifacts establish rendered state and fixture interactions. Record any separate installed-app testing by platform and operator. [Native verification](../docs/wiki/code/native-verification.md)

[Assistant contract](../docs/wiki/code/assistant-chat-contract.md) · [Hosted verification](../docs/wiki/code/ci.md)

### Selected evidence checks

On a published mixed run, select a bounded finding and ask “Which rows were checked?”
Compare the examined and eligible counts and example IDs with that finding’s
receipt. Repeat with a streamed finding. Change the dataset revision and reopen
the first conversation after a restart. The earlier answer must cite the original
job and retain the original counts. A new question must resolve the same authorized
finding or report it unavailable.

For an inferred link ask “Do these records identify the same person?” Check that
the answer distinguishes shared values from identity confirmation. For a Vigil
observation with a recorded gap, check the time, exact observation ID and gap
warning. Expire the observation and verify submission is unavailable. These
manual scenarios supplement the automated workstation benchmark.
