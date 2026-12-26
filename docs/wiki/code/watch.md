<a id="watch"></a>

# Fleetworks Vigil

[Desktop](fleetworks.md) · [Storage](storage.md) · [Policy training and evaluation](../../../tools/watch-trainer/README.md)

**Local security awareness.** Stay aware of what changes.

Vigil is the product name; `watch` remains the implementation identifier.

Start the Embedded companion and register the workstation. Open **Applications → Vigil** in Venture, review coverage, then choose **Start Vigil** and confirm. Opening the app or viewing Studio data never turns collection on. The registered native client uses [private IPC](../../../crates/argos-osint-api/src/watch_dispatch.rs). Reading requires workstation activity access. Starting, stopping, reviewing warnings and changing provider access require backend maintenance permission. Collection ends when stopped, the companion shuts down, or the registration fails revalidation. Restarting requires a new opt-in.

Use **Workstation → Studio** for authorized observation data. Investigation, replay and monitoring controls belong to the separate Vigil window. Changing scope requires a new confirmation.

## Standalone window

The standalone [Vigil executable](../../../apps/fleetworks-vigil/src/main.rs) opens within the native suite. Use its **Current**, **Files**, **Network**, **Vigil Studio**, and **Tools** tabs and the **Settings** cog in the upper right. From Venture, open Vigil in the same registered Embedded workspace. The [Venture broker](../../../apps/fleetworks-desktop/src/watch/bridge.rs) checks the local account and installed executable before forwarding typed requests. **Open Workstation** leads to setup from the recovery screen. A registered window can retry the connection or refresh expired status. Connecting or opening a record never starts observation.

**Current** shows the monitoring state, retained activity, source counts, and recent observations. **Start Vigil** shows the scopes selected in Venture settings. Confirm the selected Files or Network cards to start. The [runtime](../../../crates/fleetworks-vigil-runtime/src/watch.rs) creates a job subscription only when network observation is enabled. The registered service owns collection and retained records. Closing Vigil drops the observation stream and requests a stop. Lost connections have a five-second lease bound, checked again before persistence. A connection failure clears the window's evidence. Reopening requires a new confirmation. Provider requests require the Venture preference and a separate one-time confirmation.

**Files** shows retained file activity and review status. **Network** shows hourly sent and received counters for one selected interface. The chart uses binary units for legibility and the hour details retain the exact byte totals. Choose a time range or use the table to inspect a sampled interval and any retained source samples. A sampled interval can report zero bytes. An interval with no samples has no measured value. Linux and macOS coverage limits apply to retained evidence as well as live activity.

Under **Vigil Studio**, choose **Investigate** on a record. **Evidence graph** links earlier observations to the recorded decision. **Replay** separates the ranked inputs, recorded policy, result, and receipt status. **Recheck retained evidence** keeps the new result separate from the original. **View in Studio** sends the observation ID to Venture, which checks access before opening it.

### Visual discovery in Vigil Studio

Visual discovery prioritizes complementary summaries over the **retained, authorized** selection, using the same [selector](../../../crates/fleetworks-contracts/src/visual_discovery.rs) as Dataset Studio. Source/time activity, recorded destination counts and coverage summaries describe retained observations only. A time bucket without retained evidence is not a measurement of zero network activity; absent or unknown attribution is not inferred. Interface counters cannot be assigned to processes or linked to file activity. Inspect the original authorized decision and receipts for detail. This presentation layer never starts observation, changes scope, executes a check or requests a provider lookup.

## Investigating a warning

Inspect the original observation ID and time in Vigil. Review the rule and recorded check before marking the warning reviewed. A registered send records an attempt. Its outcome may be unknown. Earlier evidence may have expired. **Back to finding** restores the selected warning.

## Scope and gaps

The [sampler](../../../crates/argos-osint-core/src/watch.rs) runs every five seconds while enabled. Polling can miss brief events. A sweep or a large-file hash can span multiple ticks.

| Source | Evidence and limits |
| --- | --- |
| Workstation files | Incremental traversal of the selected root, up to 4,096 tracked revisions. Excludes symlinks, multiply linked files, hidden paths and selected sensitive and internal names. Computes SHA-256 in slices and extracts at most one URL host from the first 64 KiB. No file bodies are stored. Includes an exact EICAR test digest and executable mismatch checks. |
| Network | Device interface byte and packet deltas by interface and network context, including traffic outside Fleetworks. Overlapping tunnel and physical counters can count the same bytes. A context tag is an approximation. No packet payloads or TLS inspection. |
| Linux TCP | Bounded snapshots of visible established connections for the current user. Attribution can be missing. macOS reports unavailable socket coverage. Interface bytes cannot be assigned to an application. |
| Registered tool requests | Send attempts through the instrumented durable executor. Retains the host, tool, job reference and time. No URL path, query, bodies or credentials. Other network clients are outside this source. |

Review rules run independently of the policy, including ten requests to the same host in a minute and an outbound sample of at least 8 MiB exceeding six times the prior rate after one minute of coverage. Each new sampler starts a fresh interface baseline. Previous sessions remain available for review. A cold baseline, missing visibility or a provider miss leaves uncertainty. Vigil observes and reports activity for operator review.

## Retention and decisions

The workstation owns up to 8,192 recent observations and 256 warnings. The running context holds up to 2,048 earlier observations. The native snapshot returns up to 512 records including up to 128 warnings, plus up to 2,048 hourly records within the 28-day window. Paths, destination identifiers and hashes can be sensitive. Protect the workstation store accordingly.

Manual checks reconstruct the recorded number of earlier observations from the registered workstation’s event history. The original decision stays unchanged. A warning can outlive its supporting observations. In that case, the result reports partial or unavailable history. Older decisions without a recorded window use a partial recheck where possible. A traffic comparison requires a known baseline boundary.

A small bundled Deep Sets and GRU model ranks eligible local checks over at most 32 preceding arrivals and the current event. The policy and deterministic checks use evidence at or before the focus event's timestamp and before its arrival ID. The backend records the selected action, alternatives, model version, result and related IDs. When a request observation records a trusted job reference, the request check links earlier attempts from that job and reports attempts whose job identity is unknown separately. Requests without a job reference can still be reviewed by tool and destination.

New decision records include a versioned inference receipt with the feature schema, loaded checkpoint digest when available, arrival cutoff, eligible-action mask, and counts for retained observations, omissions and captured gaps in the model window. When the scorer runs, the receipt records its leading action, score, confidence and margin. It distinguishes a policy choice to wait, an uncertain ranking, missing policy weights and a Wait-only action set. Older records reopen without an inference receipt. Synthetic evaluation measures agreement with a preferred next check. Rapid retries and competing-host cases remain weak in the frozen policy. See the [evaluation report](../../../tools/watch-trainer/evaluation.json).

## Optional providers

The session starts offline. With updates enabled, an explicit refresh downloads public [Spamhaus DROP](https://www.spamhaus.org/blocklists/do-not-route-or-peer/) IP ranges for local matching. The provider sees the connection, without a list of observed addresses. With reviewed lookups enabled, a separate confirmation sends one full SHA-256 to [CIRCL hashlookup](https://www.circl.lu/services/hashlookup/). This can disclose which file you have. The result indicates catalog presence only. Neither provider receives file contents. The learned policy cannot trigger either operation. Use each service under its applicable terms.

### Vigil Studio review

Atlas joins only recorded identifiers. Pulse compares retained activity by
source over ten-minute windows. Synthesis retains the original record links.
Frontier admits a maximum of six requested checks per review, drawn from up
to 32 filtered arrivals. Review opens the record. A separate action requests
the existing read-only check. Stopping the review leaves monitoring intact.
New inference receipts include the event and arrival cutoffs, permitted
actions, retained support and work allowance. Shadow inference requires an
explicit session choice and a [verified experimental pack](../../../tools/adaptive/README.md).
It cannot change the GRU decision, rule checks, warnings or collection.
