# Standalone application preview

[Venture](fleetworks.md) keeps the desktop executable, settings and workstation connection. The historical terminal client remains retired. The suite is a development preview. A passing preview does not authorize publication.

## Venture Nightly

[Download Venture](https://xxxcess.github.io/noziro/) for first install or recovery. The Nightly bootstrap includes exact-revision BBK and Vigil archives. Use **Home → My apps** or **Home → Downloads** to review and install available packages. Downloads shows separate entries for the Venture/Workstation core, BBK, Vigil and the matching runtime components. A Nightly build with approved trust can install and update either standalone product from its signed catalog, independently of the other product. The core path stages a verified candidate for review. Use the matching bootstrap for core upgrades while the core update, restart and recovery handoff remains incomplete.

**Check for updates** also compares the installed Nightly build with the public installer for the current platform. When the site offers a newer bootstrap, **Download preview installer** opens its platform download for manual installation. Signed package downloads continue through the existing update controls.

The full Nightly build includes Embedded, the target-specific Assistant worker and GPT-2 Small, the pinned actor catalog, and Dense and Vigil model resources. The adjacent `fleetworks-manifest.json` pins the bundled pack files so Embedded can resolve Assistant from the installed application. A registered Embedded workspace remains necessary for Vigil collection. Apple has not notarized ordinary Nightly preview builds. Consult the platform instructions and checksums under **Download details**.

## Workstation and app records

The Venture product rail gives direct access to **Home**, **Workstation**, **BBK** and **Vigil**. The header centers the active Home or Workstation tabs and uses the same Settings cog as the standalone apps. Home’s primary action opens Workstation by default and reflects the selected or running standalone application when applicable. **My apps** shows the package covers. **Open Studio** on a product detail opens its authorized Workstation collection. In Vigil, **View in Studio** resolves a specific retained observation in the same registered workspace. The standalone BBK and Vigil windows keep their game, monitoring or replay content and the Settings cog. Venture centers **Inbox**, **Search** and the backend control in the right rail. Search jumps to permitted Workstation views and records. Inbox opens a shared panel with notifications, Assistant, and an icon-only Services tab. The panel moves the main content left when docked at wider widths and opens as an overlay at compact widths. Venture keeps package notices in Inbox and uses Workstation authority for notifications, Assistant and service health.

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
python3 scripts/agent_cargo.py test --locked -p fleetworks-updater signed_nightly -- --ignored
```

## Trust and recovery

Venture can select an existing user-owned parent directory before optional applications are installed. It creates a new private Fleetworks subdirectory and leaves workspace history in place. Close optional apps, remove installed software and cancel partial downloads before changing location.

The default build channel is stable. Development previews require opt-in and an embedded dev root. Nightly builds stay isolated. Supply the approved public root for that channel under `crates/fleetworks-updater/trust` before building. On macOS pin `FLEETWORKS_TEAM_ID` at compile time. Missing Nightly trust blocks remote activation and rollback. An exact-head package bundled with the bootstrap retains its verified offline installation path.

The protected release owner verifies source revision, platform receipts and the full inventory digest. The offline signer in `scripts/fleetworks_sign.py` consumes the approved inventory and independent private role keys. Store keys outside source control and CI. Carry each consecutive root rotation forward. Retain a rollback target only with explicit approval and prior signed targets metadata. Publish immutable packages before the signed metadata and keep the combined format-2 channel intact. The Noziro mirror revalidates the feed separately.

Pause keeps partial bytes by signed digest. Cancel discards partial downloads. Replacement needs the exclusive running lock across workspaces. The updater stages beside the current release, validates size, paths and digest, and runs the non-mutating health check before switching. Repair uses authorized package bytes. A rollback needs the previous package to remain signed and compatible with the storage high-water mark. For remote Nightly standalone releases, the launcher independently validates the stored signed target and platform inventory against its pinned root before offline launch. Uninstall removes managed software and preserves data.

## Optional Embedded and Assistant installation

In a minimal Venture release, open **Home → Downloads → Review packs**. Confirm both downloads to add local analytics and the Assistant model. This does not start Embedded, enable collection or submit a request. Restart Venture and choose **Start Embedded Backend** when ready. A workstation that already has a bundled companion keeps using that companion. The standalone player needs neither download.

The [pack installer](../../../crates/fleetworks-updater/src/packs.rs) checks the signed channel inventory against Venture’s exact build and target, then validates the companion, model and dataset files in a new private directory. A single receipt switches future launches after both archives pass. A failed staging attempt leaves the previous receipt intact. Keep the old directory while a previous companion may still be running. Use the [release procedure](../../../scripts/PRODUCTS.md) for approval and signing.

On Linux the desktop uses a static space backdrop when no GPU render device is visible or the selected Vulkan driver list contains only recognized software renderers. This avoids continuous background rendering. Reduced Motion still takes precedence.

## Qualification still required

Validate the full workstation, authorization revocation, offline play, migration recovery and native shortcuts on clean Linux x86_64, Apple silicon and Intel Mac hosts. Record platform signing and first-launch evidence, package inventories, resource measurements, five comparable cold and warm builds, and independently verified downloads before enabling a public release. See [native verification](native-verification.md).

## Optional installation reporting

Only pair with a receiver you trust. On the private release dashboard, choose Installations and create a device code. Confirm the HTTPS receiver origin. Close Venture. Pipe the code to the installed desktop executable using the command shown there. The command accepts the receiver origin through `--pair-dashboard` and reads the one-use code from standard input. Do not put the code in shell history. Pairing sends an initial report and stores a separate write-only secret in macOS Keychain or Linux Secret Service. If saving fails, revoke that registration before retrying.

Reopen Venture normally. While the primary launcher is running, it checks for changes every minute and sends unchanged status about every ten minutes. Network failures retry on a later check. The receiver learns the target, core version shared by Venture and Workstation, and active BBK and Vigil states and versions. It can also observe ordinary network metadata. Reports do not establish that an application can start. Staged downloads do not count as installed. Gateway and developer tooling launches do not start a reporter.

Revoke a device from the dashboard to reject future uploads. Run the same executable with `--unpair-dashboard` to stop local reporting and remove its credential. Restart after pairing again. No dashboard configuration is required for installing, updating or launching applications.
