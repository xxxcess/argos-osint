<a id="watch"></a>

# Fleetworks Vigil

[Desktop](fleetworks.md) · [Storage](storage.md) · [Policy training and evaluation](../../../tools/watch-trainer/README.md)

**Local security awareness.** Stay aware of what changes.

Vigil is the product name; `watch` remains the implementation identifier.

Start the Embedded companion and register the workstation. Open **Vigil** from the app launcher, review coverage, then choose **Start Vigil** and confirm. Opening the app or the collection never turns collection on. The registered native client uses [private IPC](../../../crates/argos-osint-api/src/watch_dispatch.rs). Reading requires workstation activity access. Starting, stopping, reviewing warnings and changing provider access require backend maintenance permission. Collection ends when stopped, the companion shuts down, or the registration fails revalidation. Restarting requires a new opt-in.

The combined workstation view uses the same scope and retention settings. Confirmation applies only to the scope shown. Leaving that view ends lease renewal. Changing the scope requires a new confirmation. To use provider checks, enable them in Venture settings and approve the individual request.

## Standalone window

The optional [Vigil executable](../../../apps/fleetworks-vigil/src/main.rs) has its own Current, Files, Network, Tools and Studio views. From **Venture → Applications**, open Vigil in the same registered Embedded workspace. The [Venture broker](../../../apps/fleetworks-desktop/src/watch/bridge.rs) checks the local account and installed executable before forwarding typed requests. Direct launches without an active registered connection offer **Retry**. Connecting or opening a record never starts observation.

Choose files, network or both in Venture settings. Review the scope in **Start Vigil** before confirming. The [runtime](../../../crates/fleetworks-vigil-runtime/src/watch.rs) creates a job subscription only when network observation is enabled. The registered service still owns collection and retained records during the migration. Closing Vigil drops the observation stream and requests a stop. Lost connections have a five-second lease bound, checked again before persistence. A connection failure clears the window's evidence. Reopening requires a new confirmation. Provider requests require the Venture preference and a separate one-time confirmation.

Under **Vigil Studio**, select **Patterns**, then **Investigate** a record. **Threat graph** links earlier observations to their original decision. **Replay** shows the receipt when available. **Recheck retained evidence** keeps the new result separate from the original. **Ask Assistant** sends the record reference to Venture for a fresh authorized read. Linux and macOS coverage limits below apply to both windows.

## Investigating a warning in the combined workstation

1. In **Current**, select a timeline mark or inspect an observation. The highlighted mark, selected row and Evidence share the same observation ID and UTC time. **Files**, **Network** and **History** narrow the view. **Tools** includes scope and provider settings. Review the warnings, files and network observations in Vigil. An alert asks for review. A file may have changed again since an observation.
2. Select **Investigate** to inspect the warning rule and the policy-selected local check. Registered sends show the retained attempts, timestamps and available job reference. The job link resolves through the current authorized job view. The records establish attempts and leave their outcomes unknown. The graph shows recorded associations and candidate connections.
3. Select **Open in Vigil Studio** for the selected warning’s retained observations and decision replay. **Back to finding** restores the warning and the invoking control. Earlier linked records can fall outside the retained snapshot. **Mark reviewed** changes the review status while preserving the original observation and decision.
4. Open the **Vigil** collection under **Data** to browse history, hourly interface activity and decisions independently. The app shows observation and warning timestamps separately. A warning from before the current sampler started remains in earlier-session history. A stale snapshot shows retained observations and their timestamps.

Where permitted, **Ask Assistant** attaches the inspected observation. A stale snapshot pauses submission. Changing the selection or losing access to the observation closes that attachment. If the record leaves the visible snapshot, Vigil requests its exact retained ID. An unavailable record stays unavailable until it can be read again. A previously unseen destination alone does not establish malicious activity.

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
