# Standalone application preview

[Venture](fleetworks.md) keeps the desktop executable, settings and workstation connection. The historical terminal client remains retired. The suite is a development preview. A passing preview does not authorize publication.

## Venture Nightly

[Download Venture](https://xxxcess.github.io/noziro/) for first install or recovery. The Nightly bootstrap includes BBK and Vigil. Venture checks the exact revision, platform, archive digest and executable digest before opening either app. Use **Home → My apps** to install them. **Home → Downloads** shows the core and its matching runtime components. On builds with approved Nightly trust, the Downloads queue checks the signed catalog and can stage verified update candidates. Use the matching bootstrap for core upgrades until the installed update handoff passes platform qualification.

The full Nightly build includes Embedded, the target-specific Assistant worker and GPT-2 Small, the pinned actor catalog, and Dense and Vigil model resources. A registered Embedded workspace remains necessary for Vigil collection. Apple has not notarized these preview builds. Consult the platform instructions and checksums under **Download details**.

## Workstation and app records

The product rail gives direct access to **Home**, **Workstation**, **BBK** and **Vigil**. Workstation groups **Today**, **Data**, **Actors**, **Jobs** and **System**. Its context area holds Inbox, Assistant and readiness. Open **Data** for Studio’s authorized BBK session data and Vigil observations. In Vigil, choose **View in Studio** to inspect a retained observation in Workstation. Use the standalone BBK and Vigil windows for game controls, scoped monitoring and replay.

## Local development

Build the three native packages together for local development. In a debug build only, the launcher can discover the two fixed sibling binaries. Release builds require installed versions. No installation is required to run a locally built BBK binary.

```sh
python3 scripts/agent_cargo.py build --locked -p fleetworks-desktop -p fleetworks-bbk -p fleetworks-vigil
target/agents/debug/fleetworks-bbk
```

The offline profile is named `default`. A registered profile hashes deployment ID, a zero byte and workstation ID. Data lives below the local data directory in `Fleetworks/<product>/<profile>`. Preferences live in the corresponding configuration directory. Only Venture writes them. Changing workspace changes the data visible to a process. An offline shortcut cannot select evidence from a registered profile.

Launch messages carry references and an opaque request ID. A private socket authenticates same-user peers. The receiver checks protocol, product, workspace, age, action and record syntax. The listener acknowledges a request only after the native event loop accepts it. The application still has to check the record and its permissions. BBK Resume requires a playable Classic head with both local perspectives. Review always opens a recorded view. Vigil requires the registered owner and a live lease. Disconnecting from that owner ends collection. See [Vigil](watch.md) for the scope and [BBK](bbk.md) for the migration controls.

## Verify the updater without publishing

Use a temporary Python environment with `scripts/requirements-products.txt` on Linux. The test process uses an isolated home, ephemeral keys, a local TUF repository, a partial ZIP and a synthetic health executable. No signing key should be provided.

```sh
python3 scripts/agent_cargo.py test --locked -p fleetworks-launch -p fleetworks-updater
python3 scripts/agent_cargo.py test --locked -p fleetworks-updater signed_lifecycle -- --ignored
```

## Trust and recovery

Venture can select an existing user-owned parent directory before optional applications are installed. It creates a new private Fleetworks subdirectory and leaves workspace history in place. Close optional apps, remove installed software and cancel partial downloads before changing location.

The default build channel is stable. Development previews require opt-in and an embedded dev root. Nightly builds stay isolated. Use a separate build with `FLEETWORKS_CHANNEL=dev` or `nightly` for testing. Supply the approved public root for that channel under `crates/fleetworks-updater/trust` before building. On macOS pin `FLEETWORKS_TEAM_ID` at compile time. Missing trust blocks new installation, updates and rollback. Existing verified executables remain usable offline.

The protected release owner verifies source revision, platform receipts and the full inventory digest. The offline signer in `scripts/fleetworks_sign.py` consumes the approved inventory and independent private role keys. Store keys outside source control and CI. Carry each consecutive root rotation forward. Retain a rollback target only with explicit approval and prior signed targets metadata. Publish immutable packages before the signed metadata and keep the combined format-2 channel intact. The Noziro mirror revalidates the feed separately.

Pause keeps partial bytes by signed digest. Cancel discards partial downloads. Replacement needs the exclusive running lock across workspaces. The updater stages beside the current release, validates size, paths and digest, and runs the non-mutating health check before switching. Repair uses an authenticated download. A rollback needs the previous package to remain signed and compatible with the storage high-water mark. Uninstall removes managed software and preserves data. Never replace newer records with backups.

## Optional Embedded and Assistant installation

In a minimal Venture release, open **Home → Downloads → Review packs**. Confirm both downloads to add local analytics and the Assistant model. This does not start Embedded, enable collection or submit a request. Restart Venture and choose **Start Embedded Backend** when ready. A workstation that already has a bundled companion keeps using that companion. The standalone player needs neither download.

The [pack installer](../../../crates/fleetworks-updater/src/packs.rs) checks the signed channel inventory against Venture’s exact build and target, then validates the companion, model and dataset files in a new private directory. A single receipt switches future launches after both archives pass. A failed staging attempt leaves the previous receipt intact. Keep the old directory while a previous companion may still be running. Use the [release procedure](../../../scripts/PRODUCTS.md) for approval and signing.

On Linux the desktop uses a static space backdrop when no GPU render device is visible or the selected Vulkan driver list contains only recognized software renderers. This avoids continuous background rendering. Reduced Motion still takes precedence.

## Qualification still required

Validate the full workstation, authorization revocation, offline play, migration recovery and native shortcuts on clean Linux x86_64, Apple silicon and Intel Mac hosts. Record platform signing and first-launch evidence, package inventories, resource measurements, five comparable cold and warm builds, and independently verified downloads before enabling a public release. See [native verification](native-verification.md).
