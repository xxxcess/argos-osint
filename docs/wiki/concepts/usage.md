# Use Fleetworks

[Concepts](index.md) · [Quick start](../../../README.md#quick-start) · [Service guide](../code/fleetworks.md)

[![Provision, connect and register a workstation](../../diagrams/native-connections.svg)](../../diagrams/native-connections.html)

For **Embedded**, select a workstation folder from the startup chooser to start the companion. From an offline workstation with a selected folder, use **Connect → Start Embedded**. For **Distributed**, enter the gateway URL in Setup Gateway and share the request ID and code with the operator. Approved access can be saved to macOS Keychain or Linux Secret Service. Linux also offers explicit session-only access where the secret store is unavailable or locked. Explicit operator/headless clients retain token-file mode. [Pairing/recovery](../code/native-connections.md#pairing-and-keychain-agreed-target) · [Verification](https://github.com/xxxcess/argos-osint/blob/15577471cf1e6d0472e918b96ff6868f4834fccf/.planning/2026-11-12-native-pairing-implementation/acceptance.md)

The opaque workstation Connect ID also selects the browser’s separately authorized session. IP is optional metadata. Native launch starts no services or child folders.

## Intel

Intel Web opens at `/connect`. **Bulletin** browses retained articles; **Focus Brief** shows source/actors/claims/inferences/Related leads; **Topology** exposes provenance with an accessible list twin. A Connect ID is not a credential. Native can close while the browser and durable work continue. [Web contract](../code/intel-web.md)

## Native destinations

[![Five destinations and the selected view](../../diagrams/native-workstation-layout.svg)](../../diagrams/native-workstation-layout.html)

| Surface | Use it for | Contract |
| --- | --- | --- |
| Workstation Status | Select the Home avatar for Health, activity, Apps, and setup. Use **Seed actors** to open catalog maintenance when available. | [Workstation activity](../code/fleetworks.md#follow-workstation-activity) |
| Data | Browse collections, search the actor catalog, read dossiers, and open Dataset Studio on Embedded. | [Actor discovery](../code/actor-search.md) · [Dataset Intelligence](../code/dataset-analysis.md) |
| Vault and Roles | Inspect available credential configuration and supported model assignments. | [Keys and choices](../code/native-connections.md#configuration-and-model-choices) · [Providers](providers.md) |
| Tools | Inspect service and provider cards and open supported tool surfaces. | [Control allowlist](../code/native-design-system.md) |
| Jobs | Review workstation-scoped work, safe summaries, and available job actions. | [Activity and privacy](../code/native-connections.md#durable-requests-and-activity) |

<a id="atlas"></a><a id="brain"></a><a id="jobs-and-logs"></a><a id="profile"></a>

## Data and Dataset Studio

With Embedded connected, choose **Data → Ingest CSV** to add a supported source. Open an ingested dataset to see its profile, available products, and completed runs. Review a finding in its chart or table, then inspect the method, scoped rows, and source revision in Evidence. Reopen a saved publication from its source or job. Use **Save place** to retain the selected stage and finding. The evidence path works with Assistant inference off. [Dataset Intelligence](../code/dataset-analysis.md)

## Vigil security awareness

On a supporting revision, open **Vigil** from **Workstation Status → Apps**. Inspect the source coverage and select **Start Vigil** when you want to observe the selected folder and other permitted sources. Open retained findings through **Data → Collections** and investigation controls through **Tools**. Collection requires a separate start action. Stopping the companion or losing a valid registration stops collection, and restart requires a fresh opt-in. [Vigil scope and availability](product-identity.md#vigil)

## State and recovery

Acceptance means queued, not completed. Unknown outcomes retain the original request/body/context for read-only recovery. Membership/private eligibility precede activity; there is no global fallback. Blank key fields preserve values; explicit Clear removes only its slot. Closing a view stops reads, never jobs.

The protected installation retains settings, credential references and unresolved journals. Existing child folders are historical and remain intact; backend deployment files/stores have separate ownership. [Identity](../code/native-workspaces.md) · [Storage](../code/storage.md)

Venture, terminal clients and legacy `argos` are [retired](../../archive/cli-retirement.md). Their records are historical, not startup instructions.
