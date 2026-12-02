# Native workstation design

[Native client](../../../apps/fleetworks-desktop/README.md) · [Connections](native-connections.md) · [Identity](native-workspaces.md) · [UX verification status](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-13-native-immersive-ux/acceptance.md) · [Pairing verification](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

Rune macOS and Linux x86_64 client (`apps/fleetworks-desktop`). One selected destination; backend boundaries remain governed by the connection/runtime contracts. Intel Web shares paint/branding (`@tag:look-and-feel`) and workstation Connect while keeping its navigation and topology/list behavior.

**Approved target · 2026-11-20:** [Glass Canvas theme](../../design/matte-canvas/theme.md) and [interaction/state contract](../../design/matte-canvas/interaction-state.md). Deep-space `#060709` backdrop, symbol-only crescent + molten-core branding, layered smoked/frosted glass across shell chrome, primary cards, controls and floating overlays with crisp static liquid-metal rim highlights (and opaque reduced-transparency fallbacks), warm molten-gold/cool-cyan accents, fractured crescent-moon textures on committing/brand surfaces, and the calm reference desktop layout (slim rail, an empty toolbar title area, compact top-right telemetry/bell strip, hairline-grouped glass settings, floating inbox card stack). Source implementation, fixture evidence, and live review are tracked separately.

[![Native shell and selected destination](../../diagrams/native-workstation-layout.svg)](../../diagrams/native-workstation-layout.html)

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
| Review the interaction in context | Inspect the production Rune view at compact and wide sizes, then replay the keyboard, scroll, and state transitions affected by the change. Review the exact Linux package and fixture captures as they appear. Run second-pass platform checks when first-pass CI is green. |

This workflow adapts the upstream skill’s principles for hierarchy, restrained motion, and context-aware feedback to Rune and the approved Fleetworks visual language. [Native App Designer reference](https://github.com/curiositech/some_claude_skills/blob/main/.claude/skills/native-app-designer/SKILL.md)

## Complete native control allowlist

Ordinary selection, progression, dismissal, confirmation and recovery belong to each listed control. The user-requested Workstation Settings dialog groups existing workstation and configuration routes; it adds no backend administration authority.

| Surface | Allowed controls and content |
| --- | --- |
| Shell | Native window controls, sidebar collapse, and an empty toolbar title area. On wide layouts Data, Vault, Roles, Tools, and Jobs align to the left edge of the workspace header. Host CPU, memory, disk, and Inbox sit on the right of the same row. The metric display compresses as space tightens and keeps all three readings in its accessible label. Compact layouts use the left rail for destinations and keep metrics and Inbox in the toolbar. Where the connected shell has room for a collapsible sidebar but lacks top tabs, collapsing the sidebar reveals the compact destination rail and keeps **Show sidebar** available. The Home avatar opens Workstation Status. When disconnected, the rail offers Home, **Workstation Setup**, and **Settings**. Tools and Jobs show their resource scope, including when workstation activity requires registration. |
| Workstation chooser | The full-screen view puts a centered, scrollable avatar grid beneath the Fleetworks mark. **Default folder** and saved folder tiles show their names and paths and open Embedded setup. **Add folder** opens a path field and native directory picker. On reentry, **Back to Workstation** sits centered below the tiles in the same scrollable list and returns to the current session. On first launch, **Continue offline** stays in the footer and opens Workstation Status without selecting a folder. |
| Embedded startup | The connection, registration, and health slides list checks beneath a fixed setup mark. Completed connection and registration slides advance within one second. The final slide centers **Enter Workstation** below its checklist and offers it immediately while observations continue. Reduced Motion swaps stages directly. |
| Workstation Settings | Centered `workstation-settings` dialog with a title-bar Close control, bounded scrolling, and labeled icons in the section rail. **General** shows the app name, version and Backend details. **Computer** shows Embedded Assistant inference and the saved CPU, memory and disk shares. |
| Distributed setup | The Status cloud action opens a dialog over Workstation Status. The `stage_stepper` moves from **Origin URL** through **Workstation Pair** to **Gateway Ready**. Operator approval and system keyring access lead to authenticated checks and registration. Waiting request and code, Retry, Pair again, Change gateway URL, and `setup-advanced-toggle` (the **Status checks** switch) reflect the current stage. **Open Workstation** closes the dialog after registration. |
| Workstation Status, via Home / default landing | **Enter Workstation** opens Workstation Status from the Embedded startup health checks. **Health** shows the checks applicable to the connected backend. The Actor catalog and Actor search rows offer icons to seed the catalog, build the index, or open active work when current permissions and preflight permit. The fixed bottom-left **Workstation** avatar stays above the scrolling checks. It expands rightward with a right-pointing chevron, then round **Connect** and **Choose folder** avatars. **Add folder** is available inside the full chooser. The **Health** status dot matches the Connect avatar’s cumulative status. Both are green when all applicable checks are ready and blue while checks are in progress. Warnings and failures take precedence. Connect expands upward while Workstation stays open. It shows cloud Connect at the top, **Seed actors** when the catalog needs data, and the Embedded power avatar. A small upward chevron appears between Connect and the power avatar when expanded. The power control opens the folder chooser to start Embedded. To stop it, the confirmation offers **Cancel** and a red **Stop Embedded** action. Tab reaches the available actions. Escape closes the innermost open group and restores focus to its trigger. Expanded groups use borderless glass backgrounds and opaque Reduced Transparency surfaces. |
| Actor maintenance | The Actor maintenance route uses a `SegmentedControl` for Seed Actors and Search Index. The seed action accepts the bundled dataset or a local CSV. Show the source and validated row count before confirmation. Completed seeding with actors present enables index build. Eligible submit and confirm controls use the target matte-rock material. Pending states use the restrained loading treatment. |
| Data | The centered **Search actors** field uses half the content width and queries the actor index. The **Actors** avatar opens the catalog, which requests ten records at a time. Scroll near the end of the catalog or select **Load more** to continue. **Back to Data** restores focus and scroll position. Selecting an actor opens its dossier in place. **Seed DB** from Status opens the modal CSV wizard here. Select and validate a source, review the source and row count, then explicitly confirm **Seed actors**. |
| Tools | A centered search filters the tool avatar grid by name, category, and description. Each avatar shows the full tool name and a bounded description preview. |
| Vault | A centered search filters provider key avatars. Selecting an authorized avatar opens the `tool-api-key` dialog with masked primary and fallback inputs and explicit switches to clear each slot. |
| Roles | The role avatar grid opens an assignment editor with provider, model, and reasoning variant pickers and ordered fallbacks. Back returns focus to the role avatar. |
| Jobs | The bounded list groups jobs by status under Running, Queued, Paused, Failed, Completed, and Other. Selecting a row slides into its details and operational logs. Authorized job actions sit in the upper-right corner, with shared Connect button geometry and texture in context colors. **Stop** applies to running jobs, **Cancel** to queued or paused work, and **Resume** to a paused Actor Seed. Actor Seed Stop keeps its checkpoint. **Delete** confirms permanent removal of an eligible completed, failed, or cancelled job and its logs, then returns to the list. Live updates follow active jobs. For an eligible failed Actor seed, **Retry job** opens its checkpoint confirmation. Cancel or Escape restores focus to the original control. The **Explain in Assistant** action is also on eligible job notifications in the Inbox. Cursor continuation and refresh preserve scope and bounded requests. [Interaction states](../../design/matte-canvas/interaction-state.md) |

**Health** opens expanded on Workstation Status and collapses when every applicable check becomes ready, including Assistant when enabled. Select **Health** to inspect the checks again. Setup Gateway keeps the **Status checks** summary with counts of observed outcomes and starts collapsed. The expanded table uses Service, Status and Action columns at each supported width. Each row has a service name, a state tag and a labeled icon button. The icon opens the available next action or toggles the check details. Maintenance actions use the existing preflight and confirmation flows. Failures and blockers appear before checks in progress and successful checks. Open a row for explanations, timestamps, reason codes, and secondary actions. An unsynced glyph exposes the observation age or refresh failure to assistive technology. Unverified observations do not count as passed. Row identity and open disclosures survive refresh.

**Settings → General → Backend** shows the connection mode, health, transport, registration and deployment identifiers, and the Distributed origin or Embedded private state directory. Embedded also shows the companion’s advertised capabilities and operational warnings. When enabled, the Assistant check uses the same status as startup, Status, and Inbox. On Status, the cloud avatar opens guided Distributed gateway setup. Its panels use a faint tint over the native canvas and keep opaque panels in Reduced Transparency.

The brand avatar is the Home control above the connected operations and Settings footer. When disconnected, use Home to open Status and choose **Workstation Setup**. The hidden operations still route to Workstation Status through `navigate()` and `⌘1–6`. Render the selected destination behind the Settings dialog. The Inbox owns its QA transcript and composer. Open it as a right-side dock when there is room for both the Inbox and the workspace. The compact modal keeps Close, Escape, and backdrop dismissal available. [Inbox placement](../../design/matte-canvas/interaction-state.md#inbox-placement)

Excluded: separate Test/Disconnect, saved-profile CRUD, separate folder management and Trash controls, classifier activation, account creation/deletion/base-URL forms, configuration import/export, manual tool Run/input/results, and job/log cancel/filter/follow/copy/export toolbars. Backend APIs may retain these independent capabilities for authorized callers.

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

Setup puts the current pairing step and its recovery action first in compact windows. The Gateway access card keeps the destination URL with the selectable approval code and pairing request. Changing the URL restores focus to the input and invalidates prior callbacks. Registration and readiness follow successful authentication. Focus loss pauses the pairing transport.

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
| Glass canvas surfaces | Build shell chrome (rail & top bar), primary cards, Settings containers, controls, and floating overlays (Inbox/Notifications popover stack, Command palette, Context menus, Modals) as layered smoked/frosted dark glass (`backdrop_blur` + crisp `1px` hairline border + static liquid-metal specular top rim). Fall back cleanly to opaque `#0B0F14`/`#121820`/`#19212B` with crisp `#647587` borders under reduced transparency (`ViewPreferences::matte()` / `FLEETWORKS_OPAQUE_MATERIALS`). |
| Essential controls | Preserve functional `#647587` borders; 2px `#72E9FF` focus plus 2px canvas gap, independent of glass blur or rim highlights. |
| Crescent textures & actions | Fractured crescent-moon obsidian texture (`fleetworks-rock-tile`) with crisp liquid-metal top bevel on semantic submit/confirm/create/delete/Connect actions and restrained brand/hero accents. Routine navigation, filters, search, dropdowns and read retries use clean translucent smoked glass. |
| Motion | Static liquid-metal edges at rest (no resting animation wake loop or fixed-pixel pointer-lighting loop); The brand mark stays still. Only distant particles vary at rest, on the paint clock. Pending unresolved regions use the low-alpha translated band over a steady base. Text/live values never blink, pulse or roll on refresh. |
| Color | Crisp semantic and chart hues paired with labels/icons. Preserve severity, evidence and category meanings; unknown is never fabricated zero. |
| Layout | Calm desktop shell rhythm: slim smoked-glass left rail with soft rounded molten-gold/metallic active pill, an empty toolbar title area, compact top-right host-telemetry & bell-badge strip, hairline-grouped glass Settings/content panes, floating frosted-glass Inbox card stack, and responsive grids/tables down to `640×480`. |

### Existing implementation to adapt

The audited [`theme.rs`](../../../apps/fleetworks-desktop/src/theme.rs) still contains warm ivory/gold tokens; [`material.rs`](../../../apps/fleetworks-desktop/src/material.rs) implements reflective `MetalFinish` variants, `luminous_card`, `interactive_tile`, `apply_liquid_metal`, `configure_kit`, `skeleton_block` and `compact_toolbar`. `ActionButton` and status/metric/skeleton helpers live in [`ui_components.rs`](../../../apps/fleetworks-desktop/src/ui_components.rs). Reuse these shared ownership points; their names are not exceptions to the target.

Baseline `app.rs` updates `State::pointer_offset` and `shadow_offset` using a fixed `1180×780` reference. Material layers include specular/pointer glow, cursor shadows, hover sheen, spring/press effects and `LoopSpec::slide` loading bands. These are source facts to replace or remove in implementation, not recipes to reproduce. Do not retain a fixed-pixel pointer-lighting system under the new theme.

`MetalFinish::{GoldCta,Gunmetal,CrimsonDanger,ObsidianPill}` does not express submit/read/navigation semantics; explicit role metadata for eligible texture is proposed new work. Never texture every `ActionButton`. The sidebar header shows the approved symbol alone (`orbit::static_mark`, the Quiet Orbit still pose with the crescent and warm core) with no wordmark; its accessible name and the window name stay "Fleetworks". The old diamond `BRAND_MARK` icon is removed. The symbol is visible in both wide and compact rails. Other custom 16×16 Rune destination/action glyphs retain their roles.

Reuse [`Accessibility::for_view` and `ViewPreferences::matte()`](../../../apps/fleetworks-desktop/src/accessibility.rs). The target is opaque by default; reduced transparency keeps its readable content and hit bounds, reduced motion makes loading/static states immediate, and high-contrast needs override decorative masks/textures. Existing [`appearance_tests.rs`](../../../apps/fleetworks-desktop/src/appearance_tests.rs) is a baseline validation integration point, not evidence that the new recipes already pass.

### Implemented on the overhaul branch

Source status, not visual or runtime approval. Items below not listed here remain target work in this section.

| Area | Implemented in code | Still target work |
| --- | --- | --- |
| Tokens | [`theme.rs`](../../../apps/fleetworks-desktop/src/theme.rs) carries the exact [theme.md](../../design/matte-canvas/theme.md) values; web `colors` and `intelColors` mirror them and `palette-contrast.test.ts` checks the pair. | Disabled-text role in web, extra chart series. |
| Materials | `GlassSurface` sets the tint and static rim for chrome, grouped panels, routine controls, the Assistant composer and overlays. Repeated cards use translucent paint within the surrounding layer. Web `Panel` and `Frame` use the shared glass attributes and CSS material recipes. Opaque preferences keep functional borders and the same bounds. | Renderer support determines where same-window backdrop blur is available. |
| Action texture | `MetalFinish::{Fractured, FracturedConfirm, FracturedDanger}` (cyan Submit/Create/Connect, mint Confirm, rose Delete) paint the committed crescent-rock tile (`assets/brand/rock/`, loaded by `rock.rs`; see [theme](../../design/matte-canvas/theme.md#the-committed-crescent-tile-implemented)) as a clipped child layer over the action's tinted glass fill. The default texture opacity is 0.12 and disabled opacity is 0.04. | Rune applies pressed shading to the button fill. |
| Loading | `skeleton_block` and busy buttons use the steady `#27313B` base and one `#A9C8D9` band (alpha 0.06, 20 % width) on a 1.6 s cycle; web `Skeleton` no longer pulses. | Pause when hidden or unfocused. |
| Startup | [`orbit.rs`](../../../apps/fleetworks-desktop/src/orbit.rs) draws the still core from the approved sphere photograph and a faceted obsidian crescent. [`startup.rs`](../../../apps/fleetworks-desktop/src/startup.rs) presents the folder picker immediately and advances setup with the mark already in place at each stage. [Native materials](../../design/matte-canvas/motion.md#native-materials) | Derived RGBA layers. |
| Jobs | Continuous cursor loading: a one-pixel end sentinel (`on_visible`) loads the next segment when it comes on screen, with the **Load more**/**Retry** control kept as the accessible fallback (Jobs are bounded to 64 pages and 500 rows. Pages append without duplicates, and a failed tail pauses automatic loading until Retry). `jobs_near_end` triggers cursor continuation. Readiness keeps same-scope checks as stale after a failed refresh. Logs follow and older reads keep a resolved status. Followed rows that arrive while the reader is scrolled off the newest rows (the top of the table) keep their scroll position and raise a quiet **N new log lines** marker with a **Jump to newest** button above the table; the count clears on reaching the newest rows, on the button, and on a scope or backend switch, and a refresh or a repeated row never counts (`LogState::set_away`, `jump_to_newest`, `note_arrivals`). The marker row is always reserved (empty at zero) so the table never shifts. The away signal comes from the newest row's own text cell reporting its drawn position against the table top; there is no extra column or hidden element. Brain search shows the same actor-results skeleton through debounce (`Load::Pending`) and the first fetch (`Load::Loading`); the "Debouncing catalog lookup" strip is gone. The top bar keeps the connection pill and shows request activity in a reserved slot. | Virtualization with eviction. |

## Layout, transitions and progressive disclosure

| Concern | Audited baseline and retained boundary | Approved target / implementation work |
| --- | --- | --- |
| Window and chrome | Initial 1440×860, minimum 640×480, sidebar range 176–340 with 188 default, Home and Settings in the rail. | Preserve native window controls and destinations. Group grids use the available workspace width. |
| Compact layout | Toolbar titles shorten below 520pt content width; Brain retains the same inline disclosures and scroll owner at compact and wide widths; `safe_log_table` adapts below 320/500px; Settings has bounded scrolling. | Preserve order, selection, focus and scroll owners. Collapse groups without forcing horizontal page scrolling or shrinking text. |
| Transitions | Existing destination/dossier entry uses offset plus opacity, omitted for reduced motion. | No replay on polling, live updates or retained refresh. Follow the state companion for stable content and explicit navigation transitions. |
| Telemetry and loading | `async_status_strip`, `metric_ring_tile`, `RollingText`, `ProgressCircle` and `Progress` supply current state presentation. | Keep labels and retained values stable; localize unresolved skeletons; static numeral updates replace rolling refresh effects. Genuine reported progress stays distinct from indeterminate loading. |
| Pagination | Native Jobs loads continuously through the list’s cursor continuation. Logs keep their existing follow and **Load older summaries** reads. | Use the approved continuation/recovery contract in [interaction-state.md](../../design/matte-canvas/interaction-state.md); preserve finite bounds, cursor identity and request deduplication. Page scrolls keep the top visible row in place through `scroll_anchor` (Rune `overflow-anchor`). Not implemented: eviction of off-screen segments. |
| Navigation gating | Workstation Status/Settings remain available; disconnected setup hides `Page::ALL`; `navigate()` and `⌘1–6` guard hidden destinations. | Unchanged. Paint/grid adoption cannot expose unauthorized operations. |
| Progressive disclosure | Existing stage steppers, segmented controls, switches, collapsibles and allowed dialogs retain their responsibilities and keys. | Group/readability changes add no controls, mutation or backend authority. |
| Keyboard and states | Existing selection and local loading/empty/unsupported/denied/stale/failed/uncertain states remain distinct. | Crisp independent focus, source-order traversal and preference parity; unknown metrics stay unavailable, never invented zero. |

## Required evidence

Inspect production Rune Runtime PNGs, trees and input traces for affected surfaces at desktop and `640×480` minimum sizes. Include glass, opaque and reduced-motion states. Check material boundaries, text and keyboard focus, rock-textured actions, the brand mark, retained live content and finite cursor continuation. Record visual inspection, unit tests, installed GUI and accessibility, backend integration, and hosted platform results separately. [Verification workflow](native-verification.md) · [UX overhaul verification](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-13-native-immersive-ux/acceptance.md) · [Pairing acceptance baseline](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

### Opaque materials preference

The native glass recipes use 10 pt same-window blur for shell chrome and the Assistant composer, 12 pt for primary panels, and 16 pt for floating overlays. Routine controls and repeated panels use translucent fills. Glass has a static upper reflection. macOS Reduce Transparency and `FLEETWORKS_OPAQUE_MATERIALS` set to `1`, `true`, `yes` or `on` select opaque surfaces with crisp borders and the same bounds. Where Rune cannot sample the backdrop, it draws the tint alone. The command panel traps focus and responds to Escape and outside presses.

### Assistant conversation parts (`chat_ui.rs`)

The **Assistant** card in **Settings → Computer** shows the inference switch, startup stage, and any problems with Assistant files. The switch requires permission to manage the connected Embedded backend.

The Assistant pane has the parts for a conversation but no way to fill one yet. `Assistant::messages` stays empty, sending stays gated, and the dock stays off by default. Nothing in `chat_ui.rs` touches a network, transport or provider. The wire contract is in [assistant-chat-contract.md](assistant-chat-contract.md).

| Part | Behavior |
| --- | --- |
| Message bubble | Operator messages sit right on an accent tint. Assistant messages sit left on a raised surface. Each has an accessible label such as "Assistant message". |
| Turn state chip | **Queued**, **Working**, **Retrying, attempt N** and **Failed: reason** are shown as they are. A final answer has no chip. There is no partial or fake streaming text. |
| Sources | A short list of `kind: label` lines under an answer. Only the label is shown, never raw evidence text. |
| History | The newest 50 messages scroll and stick to the bottom. A note says how many older messages are not shown. With no messages, the plain status line shows instead. |
| Authority change | A new connection authority clears the messages with the draft and the pin. |

The Inbox opens in place beside the workspace when both fit. The compact modal uses the full height on small windows. When a larger window requires the modal, the floating glass panel sits below the shell controls with 12-point right and bottom margins. The Close Inbox button sits beside the tabs. Close and Escape dismiss either presentation and restore focus. A backdrop press also dismisses the modal. Notifications have a separate scroll area with the newest groups first. Expanded groups show the newest notifications first. The transcript and notifications share the available height while expanded. Collapsing gives the remaining space to notifications.

The thread button and title sit at the top left of the transcript. A chevron at the far right collapses it to a slim strip. The left shortcut shows a source thread count or **General Chat**. The far-right chevron reopens the previous view. A leading right arrow identifies the current thread in the list. The trailing X on a source thread reveals its `delete` confirmation. The question and reply center vertically when they fit and scroll when they overflow. A submitted turn shows a draft, verified reply, or status. The response timer sits at the upper right inside the reply bubble, on the same row as the timestamp. **Sources** leads the bottom row on the left when the reply has findings. The brain control shows Thinking time in seconds at the center. The context meter sits at the far right and switches to Thinking usage when the trace opens. **Back to transcript** restores Writing usage, the exchange and its scroll position, and focus on the brain control. **Back to reply** closes the findings and returns focus to **Sources**. Verified **Next** links wrap beneath the reply and preserve the unsent draft. Transitions follow the reduced-motion preference.

### Component catalog (fixtures)

Scenes `catalog` and `catalog-opaque` draw production components together: the seven control finishes (`gold`, `gunmetal`, `danger`, `pill`, `fractured`, `fractured-confirm`, `fractured-danger`) in default, busy, disabled and with-status states, every status tone, selected and unselected tiles, an opaque reading panel and a section header. The catalog has no route and no menu entry; only a fixture scene turns it on (`State::fixture_show_catalog`). Hover, focus and pressed need input and are covered by scripted scenes. The web side has a state matrix over the production Button in `packages/ui/__tests__/component-catalog.test.tsx`.
