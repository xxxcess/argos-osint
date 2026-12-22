# Fleetworks product workspace

[Product identity](../wiki/concepts/product-identity.md) · [Native control allowlist](../wiki/code/native-design-system.md) · [Glass Canvas theme](matte-canvas/theme.md) · [Native verification](../wiki/code/native-verification.md)

Revision 3 defines the native workspace target for macOS and Linux. Each route opens with one primary takeaway, visual and next action. Focus or hover reveals context. Explicit selection reveals evidence or an authorized action. Fresh analytical results open with the Inspector closed; opening one needs no investigation case.

## Navigation and reveal

| Destination | First view and next action | Available detail |
| --- | --- | --- |
| Today | A suggested next action, one mark per applicable health check, a count of current ready checks, scoped queue counts and up to three attention items. | Up to three resumable items, collapsed recent activity, and exact health and resource telemetry in Host Pulse. |
| Inbox | Loaded counts distinguish attention, active and reviewed queues. The source chart and its selectable legend filter loaded items across Studio, Jobs and workstation notices. Today and Inbox exclude BBK session data and Vigil observations. | Focus expands a row and exposes its available review, notice-read, inspect or Assistant action. |
| Studio | Start with an authorized dataset, actor, BBK session source or Vigil observation. Findings and Sources beside one result canvas. Show source/revision/run, takeaway and material limits. | Supported Chart, Graph, Timeline and Table views share the exact selection. Open Method & receipts or the shared Inspector. Cases show source availability first and preserve ownership. |
| Venture | Open Workstation or a selected standalone app from Home. My apps exposes Workstation, BBK and Vigil covers. Downloads shows package state and runtime components. | Inspect package versions, release notes and available maintenance. Play and replay stay in BBK. Scope approval, monitoring and investigation stay in Vigil. Workstation Studio displays the authorized source collections. |
| Library | Datasets, Actors and Collections. | Dataset revisions and ingest receipts, authoritative actor dossier and maintenance, ordered authorized collection members. |
| System | Tools, Roles and Vault use a shared resource navigation row. Jobs retains its own Workstation destination. | Loaded job status and progress, scoped logs, configured inference roles, tool configuration and guarded keys. |
| Assistant | Contextual actions on supported sources. | The shared source-scoped conversation opens from an admitted source. |
| Settings | Secondary native window with General and Workstation tabs. General keeps display preferences collapsed. | Workstation resource and Assistant settings, bounded diagnostics and an attached pairing draft. |

The centered product rail opens Home, Workstation, BBK and Vigil. The header identifies the product and opens Settings. Workstation’s in-display controls handle folder selection and deliberate start/stop. The right dock contains Inbox, Assistant and Host Pulse. The shell omits the account circle. Cmd/Ctrl+K opens the command palette and leaves the current destination in view. Cmd+Option+I on macOS or Ctrl+Alt+I on Linux toggles the Inspector where available.

## Scope and continuity

- Revalidate a selected target by authority, registration, source and revision before private detail appears. Preserve same-scope position, drafts and focus through normal navigation and return. Clear privileged presentation state when authority changes.
- Keep notice unread, human review, verification and publication separate. Deduplicate review by exact source and update it after backend acknowledgement. Cases keep their ordered references, including safe expired or unavailable states.
- A timeline distinguishes an exact observation from an aggregate interval. It keeps per-stream sequence and actual timestamps and gaps. A bounded graph preserves the meanings of recorded, shared and candidate relationships. Source limits, unavailable measures and stale reads remain visible.
- Attach Assistant only to supported authorized sources. Evidence remains available independently of inference. Reopen a matching finding conversation and display its source, revision and run throughout. Vigil observations open in Studio only. Preserve general starters, explicit source actions and existing work confirmation.

## Measured layouts

Use a rail and at most two working panes by default. Measure available result width after chrome, padding and dividers. Keep the result at least 440 logical pixels and prefer 520 or more where it fits. On request, add a 280–360 logical pixel Inspector, collapsing the Findings & Sources navigator first if necessary. At 640×480, keep the product rail and use an explicit drawer for context, or show one focused evidence pane with a named Back control, pinned source and reachable composer. Keep selection and focus through resize, wrap critical text and contain table scrolling.

Use production controls and approved colors. Keyboard focus reaches the same actions as pointer input. Reduced Motion removes pane transitions and Reduced Transparency preserves geometry with opaque surfaces.

## Design and evidence

The R3 handoff refers to wide and compact concepts, a progressive storyboard and earlier shell explorations. They illustrate the design using sample readings. Historical Rune captures show the pre-revamp production views with synthetic state and are retained as historical evidence. Record verification with exact-revision production views and separately identify installed-app, capability and platform evidence. [Historical CI artifact](https://github.com/xxxcess/argos-osint/actions/runs/49205662277/artifacts/16716155643)
