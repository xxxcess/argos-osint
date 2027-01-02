# Native workstation design

[Native client](../../../apps/fleetworks-desktop/README.md) · [Connections](native-connections.md) · [Identity](native-workspaces.md) · [UX verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-13-native-immersive-ux/acceptance.md) · [Pairing verification](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

Rune macOS and Linux x86_64 client (`apps/fleetworks-desktop`). One selected destination; backend boundaries remain governed by the connection/runtime contracts. Intel Web shares paint/branding (`@tag:look-and-feel`) and workstation Connect while keeping its navigation and topology/list behavior.

**Approved native target · 2026-12-14.** [Product workspace](../../design/product-workspace.md) governs navigation and reveal. [Glass Canvas](../../design/matte-canvas/theme.md) governs shared color and materials. [Interaction state](../../design/matte-canvas/interaction-state.md) governs loading, refresh, cursor continuation and focus. The R3 target and its verification status are recorded independently.

## Historical runtime reference · November 2026

These [inspected Rune Runtime captures](https://github.com/xxxcess/argos-osint/pull/67#issuecomment-6879191295) come from the passing [macOS ARM CI job](https://github.com/xxxcess/argos-osint/actions/runs/43606326381) at `fddb8405`. They show synthetic UI states; the installed native app has a separate review phase.

| Wide workstation shell | Workstation Settings |
| --- | --- |
| [![Wide workstation shell](https://github.com/user-attachments/assets/4da95468-dd85-41e7-8e8d-ed8705f3b6ba)](https://github.com/user-attachments/assets/4da95468-dd85-41e7-8e8d-ed8705f3b6ba) | [![Workstation Settings dialog](https://github.com/user-attachments/assets/a72e60ce-ed34-40c7-8b31-0347d176afdc)](https://github.com/user-attachments/assets/a72e60ce-ed34-40c7-8b31-0347d176afdc) |
| Readiness checks | Compact paged jobs |
| [![Workstation readiness checks](https://github.com/user-attachments/assets/9137e43a-6853-4ab3-b310-aae4423d34de)](https://github.com/user-attachments/assets/9137e43a-6853-4ab3-b310-aae4423d34de) | [![Compact jobs page at 640 by 480](https://github.com/user-attachments/assets/5c63db9d-d177-4d04-b42f-0cd436510d87)](https://github.com/user-attachments/assets/5c63db9d-d177-4d04-b42f-0cd436510d87) |

The [compact Settings capture](https://github.com/user-attachments/assets/cd303831-684c-44bb-a4e4-1accf037b421) records the modal at the `640×480` minimum window size.

## Authority and references

Explicit user decisions govern. This page owns the maintained native control/design boundary; [migration/authority](native-connections.md) owns active wire semantics. The [Glass Canvas guide](../../design/matte-canvas/theme.md) is the canonical current paint/composition target, and its [four baseline mockups](../../design/matte-canvas/theme.md#approved-composition-references) establish information hierarchy. [Interaction/state](../../design/matte-canvas/interaction-state.md) owns loading, retained updates and cursor continuation. The [supplied structural handoff](../../design/native-workstation-handoff/argos_workstation_identity_implementation_spec.md) and [original rationale](../../design/native-workstation-handoff/argos_native_design_system_guide.md) preserve their dated audit; their earlier two-step setup, control exclusions and old recipes do not override these maintained contracts.

Source baseline: `nightly` commit `00b700afd77ddac6cba2e2bd7ae91ab3802b7197`, tree `5051474185a8eb14b38e607480bb24c65352fff0`. Pointer lighting, reflective finishes, rolling values and explicit page buttons described below are baseline facts, not approved target guidance. Historical CI captures above do not verify the new target.

Normal setup implements [pairing and macOS Keychain](native-connections.md#pairing-and-keychain-agreed-target). Explicit operator/headless file mode stays independent. Runtime/backend/live Keychain evidence remains separately tracked.

## Designing a native interaction

Fleetworks Desktop is an operator workstation. A screen should make the current scope, the state of the work, and the next action clear. Use the [Rune skill](../../../.opencode/skills/fleetworks-rune-verify/SKILL.md) when turning these decisions into a production view and review evidence.

| Decision | Fleetworks practice |
| --- | --- |
| Choose a composition | Use rows for scanning and selecting, tables for comparison, and grouped panels for facts or controls that support one decision. Search keeps the result list and opens the selected dossier in place. Jobs opens a standalone view with the selected job and its operational log table. |
| Establish hierarchy | Use consistent alignment, type weight, and spacing from the shared components. Give the primary task the widest and most prominent area, then fold ancillary information into disclosure. Keep textual labels for significant state changes. |
| Use motion to explain a change | Provide immediate press and focus feedback. Use a short Rune transition when a disclosure changes position or depth. Keep telemetry and list updates steady, and reserve motion for the region changing state. Follow the timing and preferences in the [motion contract](../../design/matte-canvas/motion.md). |
| Preserve keyboard and pointer intent | Use native controls and name them for their action. Inspect order, focus contrast, visible hit bounds, Escape, focus return, and held-key behavior. At compact widths keep the same reading order and one scroll owner per task. |
| Plan the complete state flow | Sketch initial loading, settled results or empty state, refresh, stale or failed reads, and recovery. Keep resolved same-scope content visible while refreshing. Mark unavailable features from capability evidence and preserve explicit confirmation for backend work. |
| Review the interaction in context | Inspect the production Rune view at compact and wide sizes, then replay the keyboard, scroll, and state transitions affected by the change. Review Linux and Mac packages and fixture captures from the branch push. Review Web checks from the same scoped PR run. |

This workflow adapts the upstream skill’s principles for hierarchy, restrained motion, and context-aware feedback to Rune and the approved Fleetworks visual language. [Native App Designer reference](https://github.com/curiositech/some_claude_skills/blob/main/.claude/skills/native-app-designer/SKILL.md)

### Activity and Patterns

The centered right rail in Home and Workstation keeps a single 40-point Activity miniature below Search. The rail keeps a compact key under the miniature. The expanded trace shows the full primitive names and separately labels the operation colors. The five primitive colors identify Perception, Memory, Association, Prediction and Attention. Signal colors identify operations. The miniature reserves space for each active source and returns to idle after 12 seconds without work. A separate dot indicates [confirmed Vigil monitoring](watch.md) from the local window bridge or an active Studio status poll. Opening the trace closes an open Inbox drawer, sizes itself around any open Inbox/Assistant dock, and leaves the miniature live. Select an event, then a named role or arrow to find other events using that role or connection from the same source. **Reset view** clears transient visualization state and immediately repaints while keeping authorized history. Closing the trace clears its selection but keeps authorized history.

[Patterns](dataset-analysis.md#discover-patterns) is the evidence surface in CSV profiles, published Studio results and Vigil Studio. The labeled color key accompanies Orbit, Trail, expanded evidence and pinned comparisons. Group labels, evidence links, prior steps and chart marks share one session. The center expands the linked evidence. A pinned pair puts two labeled source nodes around a common chart or above it at compact widths. Window, threshold, overlap and replay actions resolve against the current observations. **Reset cloud** clears guidance, undo history, saved paths, the pinned reference, threshold, overlap groups, expanded evidence and camera state while bumping the session repaint epoch so projected canvases redraw cleanly. Colors denote navigation roles. The geometry illustrates connections. Neither surface represents literal neural activations.

### Venture review patterns

Use a cinematic Home with one primary action and a Workstation, BBK and Vigil shelf in product order. My apps uses covers with live availability, and product details use a launch hero followed by package facts and maintenance. Downloads uses separate rows for the shared Venture/Workstation core, independent app packages and runtime components. Art stays behind Rune controls, with opaque reading surfaces for dense information. Omit the account circle and keep the upper-right header action to Settings.

The Inbox and Assistant dock stays scoped to the current workspace. It reflows wide content and opens from the compact edge at narrow widths. Each launcher, in-app game or monitoring view owns its actions. A Studio handoff opens an existing Workstation collection or resolves an authorized record. Illustrative notice text, progress, chart counts and package versions from a review book are fixture values.

## Shared analytical presentation

Choose the layout for the task. Today summarizes work in progress and items needing attention. Keep ordinary lookup and triage in the Inbox drawer, Jobs list, Datasets catalog and Actors directory. A dossier keeps the selected actor beside its results at wide widths. Use progressive explanation for interpretation, comparison and replay.

The native [presentation module](../../../apps/fleetworks-desktop/src/presentation.rs) shares bounded chapters, visual primitives, comparison validation and evidence controls. Chapters borrow the current authorized items. Each source owns permission checks, revision changes and selection invalidation. Studio field selection opens a coverage chapter. Studio uses only authorized Vigil observations and BBK session data. Assistant explanations stay attached to the answered turn.

In Guided Analysis, show the saved revision and profile totals before asking the analyst to choose a field. Keep field buttons and source map selections in sync. Show populated and missing counts together and omit the percentage when the denominator is unavailable. Keep verification progress separate from completed evidence.

Use one question per lesson. Describe the recorded fields, values and relationships without inferring the dataset topic. Use the translucent lesson panel over the shared background and honor the opaque setting. Keep selection, Back and Next in the same view. On narrow screens, stack the choices in reading order.

New profiles can carry eight-bin histograms for up to four numeric fields and paired counts in an eight-by-eight grid. A dot represents a pair of ranges and its size reflects the row count. Show these lessons only for consistent saved counts. Legacy profiles retain coverage and the source map. Verify shows unread rows separately from calculation exclusions. Products links to the field profile, table and verification when available.

Eligible paired periods or percentages in Studio and product briefs can switch to counts. The derived view preserves original mark order and source references. Period counts cover both periods. An incomplete or inconsistent denominator disables the rate comparison. Chart and table selections resolve evidence through the original finding. No chapter opens an external service or starts analysis.

## Complete native control allowlist

Ordinary selection, reveal, dismissal, confirmation and recovery belong to each listed control. Permissions, backend capabilities and registration govern whether the relevant operation is available. Explain unavailable destinations and keep their setup action reachable. Opening a route leaves operation state unchanged.

| Surface | Allowed controls and content |
| --- | --- |
| Shell | Venture’s centered product rail opens **Home**, **Workstation**, **BBK** and **Vigil**. The header centers the current tabs and opens **Settings**. Workstation tabs are **Today**, **Data**, **Actors**, **Jobs** and **System**. System offers **Tools**, **Roles**, **Vault** and job logs. The centered right rail offers **Inbox**, **Search**, **Activity** and the Workstation backend menu in both Venture views. Standalone BBK and Vigil have one Settings cog and their own product content. |
| Workstation chooser | Scrollable folder choices with names and paths, **Choose folder**, **Start Embedded**, **Connect to Distributed**, **Continue offline** on first launch and **Back to Workstation** on reentry. The switcher reuses folder selection, start, explicit stop confirmation and Distributed setup. Show permitted maintenance only as a contextual action. |
| Startup | Connection, registration and health check stages; **Enter Workstation** during the final checklist; exact status and recovery for failed or stale reads. Reduced Motion swaps stages directly. |
| Today | Computed briefing, optional authorized comparable queue bar or labeled counts, health summary, up to three attention items, active jobs, up to three **Continue working** items and a three-event **Recent activity** preview on wide dashboards with the full feed collapsed. Show authorized readiness actions beside blockers. Details and exact readings are available in Host Pulse. |
| Inbox | Full-page review queue with **Needs attention**, **Active work** and **Reviewed** filters, source filtering and source-specific actions. Retain notice groups, scoped history, paging and unread state. The focused row reveals context and secondary actions. Use **Mark read** for notices and **Mark reviewed** for admitted source work. |
| Commands | A single overlay for up to 24 typed commands, destinations and authorized loaded or bounded records, structured results, keyboard selection and Escape. Work-producing commands open their existing review or confirmation before execution. |
| Studio | Investigation list and selectable findings and linked sources, one active supported Chart/Graph/Timeline/Table canvas, **Method & receipts**, exact finding or evidence selection, case membership controls and a focused evidence dialog. Separately show review, verification and publication states. Preserve provider and project limits and source authorization. |
| Applications | Install, launch or focus BBK and Vigil in separate windows. The [standalone apps](suite.md) own gameplay, monitoring controls and replay. |
| Studio sources | Show permitted BBK and Vigil data with source identity, coverage limits and an explicit handoff for app actions. |
| Inspector and Assistant | Open evidence directly from its mark or record. Keep dialogs focused on one detail. Offer **Ask Assistant** only when a supported record or published finding can open a separate conversation with that exact source. General Assistant offers supported starters. Free-form typing requires an admitted source. |
| Datasets | Search/filter, authorized ingestion or coverage summary, revision and verification, row and import metadata, **Open in Studio**, **Ingest CSV** or **Fix import**, revision history, schema and receipts. |
| Actors | Search and paged browsing, authoritative dossier, supported counts and available evidence. Actor maintenance retains bundled or local CSV validation, seed and index review/confirmation. |
| Collections | Member mix when the authorized denominator is complete, ordered members, source filters and safe unavailable placeholders for revoked or expired members. |
| Jobs | Bounded scoped status list with local name, app and status filters over loaded rows, individual progress and actions, operational logs disclosure, cursor continuation, and existing **View analysis run**, **View findings**, **Ask Assistant**, **Stop**, **Cancel**, **Resume**, **Retry job** and reviewed **Delete** operations. |
| Tools | Search and capability cards, **Configure** disclosure and available bounded diagnostics. |
| Roles | Configured assignment table, provider/model/variant and fallback selectors, **Capabilities & receipts**, and existing permission and conflict behavior. |
| Vault | Keyring status and scope, authorized provider entries, masked input, independent clear controls and guarded destructive actions. |
| Settings | Secondary **General**, **Appearance** and **Workstation** tabs. General has version and bounded diagnostics; Appearance has supported material and motion settings; Workstation has connection, pairing, Embedded resource presets and Assistant controls. Pairing sheet uses Origin, Key Storage and Approval stages. It starts at **Not requested** and commits only on explicit submission. |

Keep **Health** details reachable for applicable checks, exact status, observations and recovery. Unverified observations do not count as passed. Preserve section-local refresh errors, stable list rows and reader scroll position during live updates. Use exact zero for actual zero and explicit missing or stale states for unavailable readings.

Excluded controls remain separate Test/Disconnect, saved-profile CRUD, separate folder management and Trash, classifier activation, account creation/deletion/base-URL forms, configuration import/export, manual tool execution, and job/log copy/export toolbars. Independent backend capabilities remain subject to their own authorization.

## Identity, setup and actions

[![Pairing, Keychain and authenticated reconnect](../../diagrams/native-connections.svg)](../../diagrams/native-connections.html)

| Contract | Required behavior |
| --- | --- |
| Installation | Protected settings initialize without a default child. Existing folders, markers and journals remain intact. |
| Connect | Opaque backend workstation ID; authenticated scope + installation marker establish identity. Optional mutable IP never merges installations or defines identity. |
| Credential | Origin-bound Keychain secrets after operator approval; revocable scoped Native authority. Settings/journals retain only references/recovery. Explicit file mode never becomes a fallback. |
| Authority change | Fence old requests, caches, live responses and pending confirmations. Keep permitted shared reads usable when registration/optional services are unavailable. |
| Mutation | Explicit action + current permission/capability/readiness + context/revision/idempotency fences. Accepted/queued is not completed. Navigation never submits work. |
| Uncertain delivery | Retain original request ID/body/context/registration. Read-only reconciliation never creates replacement work. |

Setup puts the current pairing step and its recovery action first in compact windows. The Gateway access card keeps the destination URL with the selectable approval code and pairing request. Changing the URL restores focus to the input and invalidates prior callbacks. Registration and readiness follow successful authentication. Focus belongs to the sheet-owning window. Transferring focus from the main window to Settings keeps valid pairing work. Closing the sheet, unrelated focus loss, or changing authority fences the affected operation.

## Destination contracts

[![Readiness, configured inputs and durable maintenance](../../diagrams/workstation-readiness.svg)](../../diagrams/workstation-readiness.html)

| Area | Data and effect boundary |
| --- | --- |
| Seed and index | Server-validated actor CSV and exact configuration revision. Missing or stale inputs disable the affected operation. Atlas BERT status reflects the backend's inference observation. |
| Cycles | Bounded cursor-paged `GET /api/v1/atlas/cycles`; `POST /api/v1/atlas/cycles/delete` tombstones this workstation association, preserving shared evidence and durable audit. Deletion is not cancellation. Current summaries supply time/state and optional `article_count`; unreported pipeline counts stay unavailable. |
| Dossier | Canonical actor lookup, debounce/latest-response fences, identity/summary first, then supported claims/links. Missing confidence or summaries stay unavailable; long content scrolls in the inspector. |
| Tool keys | Independent slot patches: omitted/null preserves, explicit empty clears, nonempty replaces. Blank native fields preserve; Clear actions are explicit (`Switch` toggles in `tool-api-key`). Saved bytes are never returned. |
| Models | Server-advertised `configured_routes` catalog, not exhaustive live provider discovery. Provider selection resolves its account/model tuple. Effort and variant address the same supported `provider::model` setting. Preserve hidden fields, unchanged secrets and pending edits on conflict. |
| Activity | Server membership precedes rows, counts, paging, logs/results/streams/actions. Shared status does not imply private access. Historical Natural job details retain their original engine and candidate metadata. Never fall back globally when unregistered; summaries are not provider stdout. |

## Approved glass canvas target

The complete reproducible palette, smoked/frosted glass tiers, liquid-metal rim recipes, crescent texture, action eligibility and loading timing live in [theme.md](../../design/matte-canvas/theme.md). Harmonize both native and web with the Quiet Orbit crescent-and-molten-core brand style.

| Concern | Required target |
| --- | --- |
| Backdrop and branding | Deep-space `#060709`; symbol-only Quiet Orbit mark (fractured obsidian crescent + warm molten core, no orbit triangles, no visible Fleetworks wordmark). Keep OS metadata and necessary accessible naming. |
| Neutral & brand highlights | Cool primary `#D5DCE5`, supporting `#A8B6C5`, muted `#8192A4`; glass base tiers `#0B0F14` / `#121820` / `#19212B` with translucent alpha + blur. Pair static liquid-metal hairline top-rims (`#D5DCE5` `10–24%` alpha / `#4A5262`) and warm molten-gold active accents (`#E5B869` / `#241D12`) with cool cyan (`#24DCE3`) interactive states. |
| Glass canvas surfaces | Build shell chrome (rail & top bar), primary cards, Settings containers, controls, and floating overlays (notification popover, command palette, context menus, modals) as layered smoked/frosted dark glass (`backdrop_blur` + crisp `1px` hairline border + static liquid-metal specular top rim). Fall back cleanly to opaque `#0B0F14`/`#121820`/`#19212B` with crisp `#647587` borders under reduced transparency (`ViewPreferences::matte()` / `FLEETWORKS_OPAQUE_MATERIALS`). |
| Essential controls | Preserve functional `#647587` borders; 2px `#72E9FF` focus plus 2px canvas gap, independent of glass blur or rim highlights. |
| Crescent textures & actions | Fractured crescent-moon obsidian texture (`fleetworks-rock-tile`) with crisp liquid-metal top bevel on semantic submit/confirm/create/delete/Connect actions and restrained brand/hero accents. Routine navigation, filters, search, dropdowns and read retries use clean translucent smoked glass. |
| Motion | Static liquid-metal edges at rest (no resting animation wake loop or fixed-pixel pointer-lighting loop); The brand mark stays still. Only distant particles vary at rest, on the paint clock. Pending unresolved regions use the low-alpha translated band over a steady base. Text/live values never blink, pulse or roll on refresh. |
| Color | Crisp semantic and chart hues paired with labels/icons. Preserve severity, evidence and category meanings; unknown is never fabricated zero. |
| Layout | Venture uses a centered product rail, centered header tabs and a shared right rail for Inbox, Search, Activity and the backend menu. Host Pulse is available from the backend menu or the expanded Workstation Inbox dock. Secondary Settings and the focused Workstation review queue remain available. Use responsive grids and contained tables down to `640×480`. |

### Existing implementation to adapt

The audited [`theme.rs`](../../../crates/fleetworks-ui/src/theme.rs) still contains warm ivory/gold tokens; [`material.rs`](../../../apps/fleetworks-desktop/src/material.rs) implements reflective `MetalFinish` variants, `luminous_card`, `interactive_tile`, `apply_liquid_metal`, `configure_kit`, `skeleton_block` and `compact_toolbar`. `ActionButton` and status/metric/skeleton helpers live in [`ui_components.rs`](../../../apps/fleetworks-desktop/src/ui_components.rs). Reuse these shared ownership points; their names are not exceptions to the target.

Baseline `app.rs` updates `State::pointer_offset` and `shadow_offset` using a fixed `1180×780` reference. Material layers include specular/pointer glow, cursor shadows, hover sheen, spring/press effects and `LoopSpec::slide` loading bands. These are source facts to replace or remove in implementation, not recipes to reproduce. Do not retain a fixed-pixel pointer-lighting system under the new theme.

`MetalFinish::{GoldCta,Gunmetal,CrimsonDanger,ObsidianPill}` does not express submit/read/navigation semantics; explicit role metadata for eligible texture is proposed new work. Never texture every `ActionButton`. The startup view shows the approved symbol (`orbit::static_mark`, the Quiet Orbit still pose with the crescent and warm core) with no wordmark; its accessible name and the window name stay "Fleetworks". The old diamond `BRAND_MARK` icon is removed. Keep the accessible Today action available across layouts. Other custom 16×16 Rune destination/action glyphs retain their roles.

Reuse [`Accessibility::for_view` and `ViewPreferences::matte()`](../../../apps/fleetworks-desktop/src/accessibility.rs). The target is opaque by default; reduced transparency keeps its readable content and hit bounds, reduced motion makes loading/static states immediate, and high-contrast needs override decorative masks/textures. Existing [`appearance_tests.rs`](../../../apps/fleetworks-desktop/src/appearance_tests.rs) is a baseline validation integration point, not evidence that the new recipes already pass.

### Implemented on the overhaul branch

Source status, not visual or runtime approval. Items below not listed here remain target work in this section.

| Area | Implemented in code | Still target work |
| --- | --- | --- |
| Tokens | [`theme.rs`](../../../crates/fleetworks-ui/src/theme.rs) carries the exact [theme.md](../../design/matte-canvas/theme.md) values; web `colors` and `intelColors` mirror them and `palette-contrast.test.ts` checks the pair. | Disabled-text role in web, extra chart series. |
| Materials | `GlassSurface` sets the tint and static rim for chrome, grouped panels, routine controls, the Assistant composer and overlays. Repeated cards use translucent paint within the surrounding layer. Web `Panel` and `Frame` use the shared glass attributes and CSS material recipes. Opaque preferences keep functional borders and the same bounds. | Renderer support determines where same-window backdrop blur is available. |
| Action texture | `MetalFinish::{Fractured, FracturedConfirm, FracturedDanger}` (cyan Submit/Create/Connect, mint Confirm, rose Delete) paint the committed crescent-rock tile (`assets/brand/rock/`, loaded by `rock.rs`; see [theme](../../design/matte-canvas/theme.md#the-committed-crescent-tile-implemented)) as a clipped child layer over the action's tinted glass fill. The default texture opacity is 0.12 and disabled opacity is 0.04. | Rune applies pressed shading to the button fill. |
| Loading | `skeleton_block` and busy buttons use the steady `#27313B` base and one `#A9C8D9` band (alpha 0.06, 20 % width) on a 1.6 s cycle; web `Skeleton` no longer pulses. | Pause when hidden or unfocused. |
| Startup | [`orbit.rs`](../../../apps/fleetworks-desktop/src/orbit.rs) draws the still core from the approved sphere photograph and a faceted obsidian crescent. [`startup.rs`](../../../apps/fleetworks-desktop/src/startup.rs) presents the folder picker immediately and advances setup with the mark already in place at each stage. [Native materials](../../design/matte-canvas/motion.md#native-materials) | Derived RGBA layers. |
| Jobs | Continuous cursor loading: a one-pixel end sentinel (`on_visible`) loads the next segment when it comes on screen, with the **Load more**/**Retry** control kept as the accessible fallback (Jobs are bounded to 64 pages and 500 rows. Pages append without duplicates, and a failed tail pauses automatic loading until Retry). `jobs_near_end` triggers cursor continuation. Readiness keeps same-scope checks as stale after a failed refresh. Logs follow and older reads keep a resolved status. Followed rows that arrive while the reader is scrolled off the newest rows (the top of the table) keep their scroll position and raise a quiet **N new log lines** marker with a **Jump to newest** button above the table; the count clears on reaching the newest rows, on the button, and on a scope or backend switch, and a refresh or a repeated row never counts (`LogState::set_away`, `jump_to_newest`, `note_arrivals`). The marker row is always reserved (empty at zero) so the table never shifts. The away signal comes from the newest row's own text cell reporting its drawn position against the table top; there is no extra column or hidden element. Brain search shows the same actor-results skeleton through debounce (`Load::Pending`) and the first fetch (`Load::Loading`); the "Debouncing catalog lookup" strip is gone. The top bar keeps the connection pill and shows request activity in a reserved slot. | Virtualization with eviction. |

## Layout, transitions and progressive disclosure

Native content panels use 54% tint and the rail and toolbar use 64% tint so the shared backdrop remains slightly visible. Use tint and spacing to group panels and repeated rows. Keep the rail, screen, header and passive status pills free of outlines. Reserve strong edges for focus, input boundaries, selected items and floating controls. Inputs, popovers and dialogs retain stronger fills. Reduced transparency makes these surfaces opaque.

Keep the 1440×860 initial convention and 640×480 minimum. The shared product rail uses 88 logical pixels, narrowing to 68 below 800. Measure the result after accounting for shell chrome, dock, padding and dividers. The Studio source navigator and Inspector collapse independently of the product rail. When result and Inspector cannot both fit, open focused evidence with a named return, pinned source and reachable composer. At narrow widths use the compact context drawer. Restore focus, selection and scroll through resize, disclosure and return.

The first view has one primary visual and a closed Inspector. Hover or focus previews local context; activating an exact entity pins it or applies an explicit filter. Bars use one authorized denominator, marks use stable snapshot-bound identity, timelines keep real sequence and coverage gaps, and drawers keep interpretation-critical qualifiers visible. Keyboard traversal and visible focus cover the same actions as pointer input.

Cmd/Ctrl+1–3 select the Work destinations in order. Cmd/Ctrl+K opens Commands. Cmd+Option+I on macOS and Ctrl+Alt+I on Linux toggle the contextual Inspector. Inbox J/K, Enter and E operate only when the queue owns focus. Keep editable fields, compose events and confirmation dialogs in control of their own inputs.

Reduced Motion uses direct changes; Reduced Transparency keeps the same geometry with opaque material. Maintain one scroll owner per task and contain horizontal scrolling within data tables. Preserve cursor bounds, anchor live updates and localize loading/errors so resolved same-scope content remains usable.

## Required evidence

Inspect production Rune Runtime PNGs, trees and input traces for affected surfaces at desktop and `640×480` minimum sizes. Include glass, opaque and reduced-motion states. Check material boundaries, text and keyboard focus, rock-textured actions, the brand mark, retained live content and finite cursor continuation. Record visual inspection, unit tests, installed GUI and accessibility, backend integration, and hosted platform results separately. [Verification workflow](native-verification.md) · [UX overhaul verification](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-13-native-immersive-ux/acceptance.md) · [Pairing acceptance baseline](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

### Opaque materials preference

The native glass recipes use 10 pt same-window blur for shell chrome and the Assistant composer, 12 pt for primary panels, and 16 pt for floating overlays. Routine controls and repeated panels use translucent fills. Glass has a static upper reflection. macOS Reduce Transparency and `FLEETWORKS_OPAQUE_MATERIALS` set to `1`, `true`, `yes` or `on` select opaque surfaces with crisp borders and the same bounds. Where Rune cannot sample the backdrop, it draws the tint alone. The command panel traps focus and responds to Escape and outside presses.

### Assistant conversation parts

The **Assistant** card in **Settings → Workstation** shows inference availability, supported stage and recovery. Direct evidence remains reachable independent of inference. The [Assistant contract](assistant-chat-contract.md) owns admission, thread identity, capability compatibility and backend phases.

Place the next recorded stage inside the visual walkthrough. For a published exploration, show eligible lenses with purpose and scope on the final slide. Clicking a lens starts analysis. Browsing slides leaves the job unchanged. Return focus to the selected visual after closing evidence. Preserve an admitted finding thread and draft when only a mark changes. Fence old visible content when the finding, observation, revision, owner or authority changes. Keep history and replies bound to their original authorized identity. The General Assistant offers supported starters, and the source-scoped composer enables Send only on an admitted source with nonempty content. Keep queued, thinking, writing, interrupted and failed states, source citations and explicit retry reachable. Render assistance and durable review as separate operations.

### Component catalog (fixtures)

Scenes `catalog` and `catalog-opaque` draw production components together: the seven control finishes (`gold`, `gunmetal`, `danger`, `pill`, `fractured`, `fractured-confirm`, `fractured-danger`) in default, busy, disabled and with-status states, every status tone, selected and unselected tiles, an opaque reading panel and a section header. The catalog has no route and no menu entry; only a fixture scene turns it on (`State::fixture_show_catalog`). Hover, focus and pressed need input and are covered by scripted scenes. The web side has a state matrix over the production Button in `packages/ui/__tests__/component-catalog.test.tsx`.

## Work navigation and Today

Use the Inbox tray and Studio chart for these destinations. Selection uses a
leading mark as well as color. Today uses the [native Work palette](../../design/matte-canvas/theme.md#native-work-destinations)
through `material::primary_action` for the next available task. The static
horizon is decorative and drops out before compact layout. Keep the next
action and health controls reachable without the artwork.
