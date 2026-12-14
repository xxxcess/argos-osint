<a id="watch"></a>

# Fleetworks Vigil

[Desktop](fleetworks.md) · [Storage](storage.md) · [Policy training and evaluation](../../../tools/watch-trainer/README.md)

**Local security awareness.** Stay aware of what changes.

Vigil is the product name; `watch` remains the implementation identifier.

Start the Embedded companion and register the workstation. Open **Vigil** from the app launcher, review coverage, then choose **Start Vigil** and confirm. Opening the app or the collection never turns collection on. The registered native client uses [private IPC](../../../crates/argos-osint-api/src/watch_dispatch.rs). Reading requires workstation activity access. Starting, stopping, reviewing warnings and changing provider access require backend maintenance permission. Collection ends when stopped, the companion shuts down, or the registration fails revalidation. Restarting requires a new opt-in.

## Investigating a warning

1. Review the warnings, files and network observations in Vigil. An alert asks for review. A file may have changed again since an observation.
2. Inspect the selected record and the results of the local check. Use the graph to explore related observations. A host mentioned in a file and requested by a tool shows a correlation. It cannot establish that the file ran.
3. Use **Vigil tools** to compare prior evidence. The original decision is preserved. A replay can use less evidence once older records expire.
4. Open the **Vigil** collection under **Data** to review history, hourly interface activity and decisions. Marking a warning reviewed preserves the record until eviction.

## Scope and gaps

The [sampler](../../../crates/argos-osint-core/src/watch.rs) runs every five seconds while enabled. Polling can miss brief events. A sweep or a large-file hash can span multiple ticks.

| Source | Evidence and limits |
| --- | --- |
| Workstation files | Incremental traversal of the selected root, up to 4,096 tracked revisions. Excludes symlinks, multiply linked files, hidden paths and selected sensitive and internal names. Computes SHA-256 in slices and extracts at most one URL host from the first 64 KiB. No file bodies are stored. Includes an exact EICAR test digest and executable mismatch checks. |
| Network | Device interface byte and packet deltas by interface and network context, including traffic outside Fleetworks. Overlapping tunnel and physical counters can count the same bytes. A context tag is an approximation. No packet payloads or TLS inspection. |
| Linux TCP | Bounded snapshots of visible established connections for the current user. Attribution can be missing. macOS reports unavailable socket coverage. Interface bytes cannot be assigned to an application. |
| Registered tool requests | Send attempts through the instrumented durable executor. Retains the host, tool, job reference and time. No URL path, query, bodies or credentials. Other network clients are outside this source. |

Review rules run independently of the policy, including ten requests to the same host in a minute and an outbound sample of at least 8 MiB exceeding six times the prior rate after one minute of coverage. A cold baseline, missing visibility or a provider miss leaves uncertainty. Vigil observes and reports activity for operator review.

## Retention and decisions

The workstation owns up to 8,192 recent observations and 256 warnings. The running context holds up to 2,048 earlier observations. The native snapshot returns up to 512 records including up to 128 warnings, plus up to 2,048 hourly records within the 28-day window. Paths, destination identifiers and hashes can be sensitive. Protect the workstation store accordingly.

A small bundled Deep Sets and GRU model ranks eligible local checks over at most 32 preceding records and the current event. Only records available at the time can inform a decision. The backend records the selected action, alternatives, model version, result and related IDs. Synthetic evaluation measures agreement with a preferred next check. Rapid retries and concurrent jobs remain weak cases. No real device data is used for training. See the [evaluation report](../../../tools/watch-trainer/evaluation.json).

## Optional providers

The session starts offline. With updates enabled, an explicit refresh downloads public [Spamhaus DROP](https://www.spamhaus.org/blocklists/do-not-route-or-peer/) IP ranges for local matching. The provider sees the connection, without a list of observed addresses. With reviewed lookups enabled, a separate confirmation sends one full SHA-256 to [CIRCL hashlookup](https://www.circl.lu/services/hashlookup/). This can disclose which file you have. The result indicates catalog presence only. Neither provider receives file contents. The learned policy cannot trigger either operation. Use each service under its applicable terms.
