<a id="watch"></a>

# Fleetworks Vigil

[Desktop](fleetworks.md) · [Storage](storage.md) · [Policy training and evaluation](../../../tools/watch-trainer/README.md)

**Local security awareness.** Stay aware of what changes.

Vigil is the product name; `watch` remains the implementation identifier.

Start the Embedded companion and register the workstation. Open **Applications → Vigil** in Venture, review coverage, then choose **Start Vigil** and confirm. Opening the app or viewing Studio data never turns collection on. The registered native client uses [private IPC](../../../crates/argos-osint-api/src/watch_dispatch.rs). Reading requires workstation activity access. Starting, stopping, reviewing warnings and changing provider access require backend maintenance permission. Collection ends when stopped, the companion shuts down, or the registration fails revalidation. Restarting requires a new opt-in.

Use **Workstation → Studio** for authorized observation data. Investigation, replay and monitoring controls belong to the separate Vigil window. Changing scope requires a new confirmation.

## Standalone window

The standalone [Vigil executable](../../../apps/fleetworks-vigil/src/main.rs) opens within the native suite. Use its **Current**, **Files**, **Network**, **Vigil Studio**, and **Tools** tabs and the **Settings** cog in the upper right. From Venture, open Vigil in the same registered Embedded workspace. The [Venture broker](../../../apps/fleetworks-desktop/src/watch/bridge.rs) checks the local account and installed executable before forwarding typed requests. **Open Workstation** leads to setup from the recovery screen. A registered window can retry the connection or refresh expired status. Connecting or opening a record never starts observation.

**Current** shows the monitoring state, retained activity, and source coverage. **Start Vigil** uses the broad Files and Network permissions selected in Venture settings. When the companion advertises the source catalog, review the individual sources and confirm the selection for the session. Closing Vigil drops the observation stream and requests a stop. Lost connections have a five-second lease bound, checked again before persistence. A connection failure clears the window's evidence. Reopening requires a new confirmation. Provider requests require the Venture preference and a separate one-time confirmation.

**Files** shows retained file activity and review status. **Network** shows hourly sent and received counters for one selected interface. The chart uses binary units for legibility and the hour details retain the exact byte totals. Choose a time range or use the table to inspect a sampled interval and any retained source samples. A sampled interval can report zero bytes. An interval with no samples has no measured value. Linux and macOS coverage limits apply to retained evidence as well as live activity.

Under **Vigil Studio**, choose **Investigate** on a record. **Evidence graph** links earlier observations to the recorded decision. **Replay** separates the ranked inputs, recorded policy, result, and receipt status. **Recheck retained evidence** keeps the new result separate from the original. **View in Studio** sends the observation ID to Venture, which checks access before opening it.

### Visual discovery in Vigil Studio

Visual discovery prioritizes complementary summaries over the **retained, authorized** selection, using the same [selector](../../../crates/fleetworks-contracts/src/visual_discovery.rs) as Dataset Studio. Source/time activity, recorded destination counts and coverage summaries describe retained observations only. A time bucket without retained evidence is not a measurement of zero network activity; absent or unknown attribution is not inferred. Interface counters cannot be assigned to processes or linked to file activity. Inspect the original authorized decision and receipts for detail. This presentation layer never starts observation, changes scope, executes a check or requests a provider lookup.

Vigil Studio opens on **Patterns** with the [shared neighborhood and guidance controls](dataset-analysis.md#discover-patterns). The latest 256 matching arrivals form the window. Coverage gaps are excluded. The volume comparison uses measured interface send rates only. A shared host, app, file or interface is an association within its own identifier domain. The sentence above the cloud compares send rates only for measured samples of the same interface at different times. When a comparison lacks support it describes the available group or shared identifier. A registered send attempt does not establish delivery. Pin a measured reading to compare another from the same interface. A hollow ring marks a retained interface record with no measured rate. It can be inspected but cannot supply a difference or be pinned as a number. The color key stays with the cloud. Step through retained observations on one interface with Earlier and Later. The window reports measured records and their peak rate. A threshold highlights qualifying measurements without changing collection or warning rules. Coverage between samples remains unknown. Choose **Open matching source** for the original decision. Scope changes, expired access or a disconnect discard the session. Guidance only changes local ordering and leaves collection and policy unchanged.

## Investigating a warning

Inspect the original observation ID and time in Vigil. Review the rule and recorded check before marking the warning reviewed. A registered send records an attempt. Its outcome may be unknown. Earlier evidence may have expired. **Back to finding** restores the selected warning.

## Scope and gaps

The [sampler](../../../crates/argos-osint-core/src/watch.rs) runs every five seconds while enabled. The `watch-source-catalog-v1` capability adds an opt-in selection for each source. Changing the selection requires confirmation and starts a fresh sampling context. The catalog distinguishes off, unsupported, starting, observed, partial, denied and interrupted sources. A bounded sweep or file hash can span multiple ticks. An empty partial sweep has unknown activity. The registered service owns collection and retained records.

| Source | Evidence and limits |
| --- | --- |
| File revisions and removals | Metadata-only traversal of the selected private root, up to 4,096 tracked revisions. Retains the relative path, observation time, size and reported revision or removal. Excludes symlinks, multiply linked files, hidden paths and selected sensitive and internal names. An established root that is replaced or loses access requires a fresh session. |
| File hashes | Separate content-read choice under Files. Reads the full eligible revision in bounded slices and retains its SHA-256. Supports the exact EICAR test digest and executable-header checks. |
| Hosts in files | Separate content-read choice under Files. Reads at most the first 64 KiB of an eligible revision and retains up to one HTTP or HTTPS host. |
| Interface traffic | Device byte and packet deltas by interface and network context, including traffic outside Fleetworks. Overlapping tunnel and physical counters can count the same bytes. A context tag is an approximation. There is no application attribution for interface counters. |
| Linux TCP | Established connections visible to the current user, sampled every 15 seconds. Retains the endpoint, count, time and any observed application label. Attribution can be missing. macOS reports this source as unavailable. |
| Registered tool requests | The [runtime](../../../crates/fleetworks-vigil-runtime/src/watch.rs) subscribes to the owner-scoped job feed only for this choice. Retains host, tool, job reference and time from actual send attempts through the instrumented durable executor. Other network clients are outside this source. |

The catalog describes collector availability for Linux x86_64 and Intel and Apple Silicon macOS. DNS activity, process activity logs and URL history have no collector. File bodies, packet payloads, URL paths, query strings and credentials are outside retained evidence. Explicit confirmation through a legacy client still grants its bundled Files and Network choices. The legacy Files choice reads content for hashes and host extraction.

Review rules run independently of the policy, including ten requests to the same host in a minute and an outbound sample of at least 8 MiB exceeding six times the prior rate after one minute of coverage. Each new sampler starts a fresh interface baseline. Previous sessions remain available for review. A cold baseline, missing visibility or a provider miss leaves uncertainty. Vigil observes and reports activity for operator review.

## Statistical behavior and evidence correlation

`watch-intelligence-v1` adds review receipts to explicitly selected source profiles. The file detector compares completed metadata sweeps. The network detector compares valid byte and packet deltas within each interface and network context. A robust local reference band uses preceding comparable samples and pauses admission during deviations. Partial observations, counter resets and missing sources affect coverage. The bounded (per-session) detectors operate independently of the bundled check selector and the rule warnings.

Each comparison records its measurement, prior baseline support, source coverage, session epoch, cutoff and eligible observation IDs. Live frames are released with the sampler. A nonempty committed batch can retain its assessment on the final observation, keeping the original arrival boundary. The companion fences that commit with the current registry authority and checks the lease during the transaction. An empty complete file interval can contribute a measured zero to the live baseline.

**Evidence correlation** shows both domains, the available references and the reason for the recorded resolution. Correlation remains unresolved without comparable coverage or observed shared attribution. Current file metadata has no observed job identity. Timing and matching hosts provide context for review. **Recheck evidence references** reads the original owner-scoped references, checks their type and cutoff, and returns a separate receipt with availability and expiry. Review in Workstation Studio opens the same observation under the current registration.

The statistical comparisons are review aids. Learned classifiers and correlation checkpoints require independent held-out native and platform qualification before activation. The existing rule warnings retain their own review state.

## Retention and decisions

The workstation owns up to 8,192 recent observations and 256 warnings. The running context holds up to 2,048 earlier observations. The native snapshot returns up to 512 records including up to 128 warnings, plus up to 2,048 hourly records within the 28-day window. Paths, destination identifiers and hashes can be sensitive. Protect the workstation store accordingly.

Manual checks reconstruct the recorded number of earlier observations from the registered workstation’s event history. The original decision stays unchanged. A warning can outlive its supporting observations. In that case, the result reports partial or unavailable history. Older decisions without a recorded window use a partial recheck where possible. A traffic comparison requires a known baseline boundary.

A small bundled Deep Sets and GRU model ranks eligible local checks over at most 32 preceding arrivals and the current event. The policy and deterministic checks use evidence at or before the focus event's timestamp and before its arrival ID. The backend records the selected action, alternatives, model version, result and related IDs. When a request observation records a trusted job reference, the request check links earlier attempts from that job and reports attempts whose job identity is unknown separately. Requests without a job reference can still be reviewed by tool and destination.

New decision records include a versioned inference receipt with the feature schema, loaded checkpoint digest when available, arrival cutoff, eligible-action mask, and counts for retained observations, omissions and captured gaps in the model window. When the scorer runs, the receipt records its leading action, score, confidence and margin. New receipts also preserve the runner-up action, its confidence and the confidence assigned to Wait before any cutoff rule applies. It distinguishes a policy choice to wait, an uncertain ranking, missing policy weights and a Wait-only action set. Older records reopen without an inference receipt. Synthetic evaluation measures agreement with a preferred next check. Rapid retries and competing-host cases remain weak in the frozen policy. See the [evaluation report](../../../tools/watch-trainer/evaluation.json).

The Activity miniature below Search in Venture shows recent operations across the workspace. Its green dot means confirmed active Vigil monitoring within six seconds, either from the registered local Vigil window bridge or from an active Workstation Studio status poll (deduplicated against the bridge and expiring cleanly on a bounded wake). A quiet monitoring session keeps the dot without generating artificial events. Closing the connection, stopping or losing access removes it. This display neither starts collection nor renews a lease. During an owned monitoring session the private window bridge can show recent decisions in the active trace. Each update carries at most 16 fresh scored choices in arrival order. The comparison shows the leading actions or, when confidence forced a change, the leader and Wait with the original runner-up named separately. Scores describe the choice of local check. They do not measure threat likelihood. Wait-only and unavailable-policy outcomes appear as activity. Manual rechecks leave the original ranking intact. Older receipts without a runner-up contribute only to activity counts. The cloud receives fixed action labels, scores and counts. Observation content, identifiers and check results stay out of this projection.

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
