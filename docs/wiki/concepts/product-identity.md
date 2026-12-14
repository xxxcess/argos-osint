# Fleetworks — Applied AI for Data and Security Intelligence

[Concepts](index.md) · [Code map](../code/index.md) · [Set up Fleetworks](../code/fleetworks.md)

Fleetworks is a local-first AI intelligence workstation for exploring data, connecting evidence, and investigating security-relevant activity.

Applied AI and AI systems engineering describe the field. Data intelligence and agentic analytics describe how Fleetworks helps users investigate data. Security analytics and investigation are Vigil's specialization. Start with a bundled Embedded companion for a private workstation or connect to an independently operated Distributed gateway for its supported services. Configured OSINT and model providers can receive requests according to their own scope and credentials. [Backend ownership](../code/native-connections.md#backend-types-and-parity) · [Providers](providers.md)

## Work areas

- **Data and Dataset Studio** turn supported sources into findings with method, coverage, and source references. Data manages imports and collections. Studio is the workspace for reviewing a selected dataset or investigation. [Dataset Intelligence](../code/dataset-analysis.md)
- **OSINT and investigative analysis** use sourced relationships, actor dossiers and configured provider tools. Native Data gives access to the actor catalog. [Fleetworks usage](usage.md) · [Architecture](../code/architecture.md)
- **Fleetworks Vigil** provides local security awareness. Review what the device observed, which findings need attention, and where coverage is limited. [Vigil](#vigil)
- **BBK** is a playable game and a controlled policy research and evaluation environment. BBK Studio provides retained session replay, while the Laboratory supports offline experiments. [BBK](../code/bbk.md)

## Vigil

**Fleetworks Vigil**

Local security awareness

Stay aware of what changes.

Use **Vigil** in launcher, collection, tools, and navigation labels. The app uses the restrained eye from `icons::OBSERVE` and calm, concrete status language for coverage, ongoing observation, and findings requiring review. The Fleetworks mark identifies the workstation.

Vigil is the product name; `watch` remains the implementation identifier. Stable code, IPC and storage names identify the original records.

Vigil is implemented in [PR #132](https://github.com/xxxcess/argos-osint/pull/132), whose pinned source and operational guide use the previous name. Builds of this Nightly revision omit the feature. On a supporting revision, open the app from **Workstation Status → Apps**, review the selected scope, and start it explicitly. **Data → Collections** opens authorized retained observations and **Tools** opens its investigation controls. History access and monitoring activation are independent. [Pinned Vigil operating guide](https://github.com/xxxcess/argos-osint/blob/02cec585a8381a3289385867ef93568835b2f492/docs/wiki/code/watch.md)

## Capabilities and evidence

Consult a release's source commit and package inventory for packaged availability. Use a named evaluation task and workload when describing quality. [Release inventory](../code/versioning.md#release-automation) · [Native verification](../code/native-verification.md)

| Capability | Execution mode | Source availability | Evidence and limits |
| --- | --- | --- | --- |
| Dataset Intelligence | Registered native Embedded IPC | Nightly `5f58296` | The companion profiles, computes, verifies, and publishes results for a pinned revision. The planning sample and each computation have separate coverage. Multi-lens journeys require operator-started continuations. [Dataset contract](../code/dataset-analysis.md) |
| Evidence-bound Assistant | Registered native Embedded IPC with inference enabled and a matching worker and model | Nightly `5f58296` | The companion checks allowed evidence and renders a verified turn; the model explains that evidence. Check the package and its inference receipt separately. [Assistant contract](../code/assistant-chat-contract.md) · [Offline packs](../../../deploy/inbox-qa.md#verified-offline-packs) |
| Actor discovery and OSINT tools | Registered native API; tool availability depends on the backend and configured provider | Nightly `5f58296` | Actor matches and relationships retain provenance and ambiguity. External requests use the configured account and permitted scope. [Actor catalog](../code/actor-catalog.md) · [Provider roles](providers.md) |
| Vigil | Registered native Embedded private IPC; separate explicit provider operations | Implemented at PR #132 head `02cec58` | Mandatory local rules warn independently. A bundled policy ranks eligible local read-only checks or Wait. Synthetic agreement measures that choice. File, interface, Linux TCP and registered send-attempt coverage each have limits. [Pinned operating guide](https://github.com/xxxcess/argos-osint/blob/02cec585a8381a3289385867ef93568835b2f492/docs/wiki/code/watch.md) |
| BBK | Native Embedded IPC; trainer runs offline | Nightly `5f58296` | Live play and Studio replay use the stored ruleset and permitted perspective. Trainer results apply to their named BBK exercise. [BBK](../code/bbk.md) |

A learned policy can select bounded eligible work. The relevant deterministic tool owns computation, source checks and publication. The Assistant explains permitted evidence and its limits. Dataset selectors, the Vigil policy, BBK rules and experiments, and configured language models have separate inputs, outputs and activation contracts. The [graph-policy prototype](../../../crates/argos-osint-core/src/graph_policy.rs) is a separate research surface. Keep source implementation, merge, packaged availability, installed behavior and model qualification independently traceable.

[Workstation design direction](../../design/product-workspace.md) · [Product readiness and evaluation](product-readiness.md)
