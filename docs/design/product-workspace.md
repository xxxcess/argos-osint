# Fleetworks product workspace

[Product identity](../wiki/concepts/product-identity.md) · [Glass Canvas theme](matte-canvas/theme.md) · [Product readiness](../wiki/concepts/product-readiness.md)

The revision 3 design uses Overview for Home, the Investigation desk for findings and evidence, and Activity journal patterns for history. This page records the design target. Read the [native guide](../wiki/code/fleetworks.md) for available controls and [native verification](../wiki/code/native-verification.md) for the evidence required to confirm behavior.

## Reference alternatives

| Concept | Hierarchy | Decision |
| --- | --- | --- |
| A · Overview | Labeled navigation, compact Health, Active work and Needs attention, visible launchers, then Activity | Use as the Home pattern. Preserve selection and position when returning from work. |
| B · Investigation desk | Focused finding plus a side inspector and deeper context | Use a flexible finding canvas with Evidence or Assistant beside it. A permanent work list and multiple session tabs are deferred. |
| C · Activity journal | Time-ordered events, filters, and an event inspector | Reuse ordering, grouping, filters and review links in Activity and Inbox. |

The concepts are generated designs with example values. The revision 3 handoff ZIP places them in `references/ui/` and records their hashes in `references/manifest.json`. Historical Rune captures at PR #132 commit `02cec585a8381a3289385867ef93568835b2f492` show Workstation, Dataset Studio and Vigil under its former name at 1280×800 and 640×480. They render production views with synthetic state. The handoff ZIP preserves the four capture bytes in `references/ci/` and identifies their original members and hashes. [CI capture provenance](https://github.com/xxxcess/argos-osint/actions/runs/49205662277/artifacts/16716155643)

## Proposed navigation

- **Launch and Home.** Offer folder choice, storage scope and deliberate Embedded start, with a Distributed route. Keep Health, Active work, Needs attention, Apps and Activity in reading order. Condense healthy checks and retain visible warnings and recovery actions.
- **Inbox.** Group by originating record and time. Show Review product, Ask Assistant, Fix import or Investigate when the target is authorized and current. Retain unread counts independent of filters and Vigil review.
- **Investigation.** Keep the source, revision and selected finding visible. Present the takeaway, method, period, units, chart and table, scanned and eligible row counts, supporting records, and limits. Inspect details in a side pane at wide widths and a named return route on compact windows. Assistant follows the selected permitted evidence and uses actual backend phases. Direct evidence stays available when inference is disabled. [Dataset Intelligence](../wiki/code/dataset-analysis.md)
- **Reopen.** Resolve the publication by authorized workstation, source revision, run and finding. Display saved status after backend acknowledgement. Save place governs navigation. Keep a newer revision an explicit choice.
- **Vigil.** Keep observation state, coverage and review distinct. Require opt-in and preserve Stop. Show observation time and warning time. Link the finding to permitted history and label missing evidence and unknown send outcomes. Mark reviewed is a separate authorized operation. [Vigil scope and availability](../wiki/concepts/product-identity.md#vigil)
- **BBK Studio.** Keep the read-only board beside the selected turn, clock, and available recent positions. Use the authorized replay perspective and show gaps when an intermediate position is unknown. Keep the existing session, game, and Laboratory routes. [BBK](../wiki/code/bbk.md)

Use existing production controls and icons. Maintain the established palette, settings for motion and transparency, and active selection while activity arrives. Keep Jobs, Brain, administrative tools, and connection settings reachable. Restore selection, scroll and keyboard focus after a validated return to the same authorized scope.

At 1280×800, target a 280–360 px evidence side panel and allow extra width for readable Assistant text. At 640×480, use a focused view with a named return control and reachable composer. Test Tab and Shift+Tab, visible focus, activation, Escape and focus restoration. Review partial coverage, access denial, failure and retry, stale evidence and completed publication using [native verification](../wiki/code/native-verification.md).
