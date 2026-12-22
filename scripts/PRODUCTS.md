# Native product packages

The combined format-2 desktop stays available during cutover. Product previews are separate CI artifacts. Each preview runs the selected consumer tests on Linux x86_64, Intel Mac and Apple silicon and uploads the archive, native scenes, dependency listing and per-file inventory. The passwordless Linux installer is a Python zipapp with a Tk dialog. It requires Python 3 and Tk, Linux x86_64, glibc 2.39 and the runtime libraries listed in the package receipt. A user may need to allow execution in the file manager. System Venture installations use the Debian package manager.

## Self-contained Venture Nightly

The `venture-nightly.yml` workflow selects one successful upstream push as the reference for all three platforms. It compares the source tree of each product, including its local Cargo dependencies, toolchain and packaging inputs. Each platform can compile BBK, Vigil, Embedded and the Assistant pack concurrently. The component caches are separate. If the saved inputs match, packaging verifies the original run, target, source SHA, attempt and artifact digest before reusing the binary. An expired artifact is rebuilt when needed. A mismatched receipt fails verification.

The first run seeds component artifacts. Subsequent runs skip the native build if no relevant input changed. For the self-contained installer each changed build still packages both offline apps and the matching Workstation runtime together. Venture embeds the catalog and verifies the ZIPs and entry points against it. A temporary probe tests installation, damage detection, repair and removal before packaging. The probe is excluded from the installer.

Only a push to the protected `nightly` branch can publish. Each read-only native build passes one artifact ID and its installer SHA-256 to its own `Publish / <target>` job. A slow or failed build does not delay the other platforms. Pull requests can build installers but cannot publish them.

Each successful platform receives its own prerelease at `venture-platform-<target>-v<version>`. All targets use the parent run number and full commit SHA. The two assets are the installer and a format-1 `suite.json` with one package. The publisher verifies the source, upload sizes and SHA-256 digests before and after publication. Retry the failed publisher to complete a partial draft from the matching original build. A retry accepts identical published bytes and refuses replacements. Noziro evaluates each platform independently. Stable release aliases and remote update metadata stay unchanged. No Developer ID or notarization credentials are used.

The native build also writes a separate update-candidate artifact with three ZIPs and an exact-head receipt. The Venture ZIP contains the shared Workstation core and its matched Embedded and Assistant payload. BBK and Vigil have independent ZIPs. The standalone bootstrap installer and its existing Noziro release links use the original artifact.

The shared core and the full bootstrap carry the native `fleetworks-manifest.json` alongside the runtime resources. Build it before signing and package inventory generation. Embedded finds the Assistant pack through that manifest on Linux and in the app resources on macOS. A release check should start Embedded from the installed artifact and exercise the bundled Assistant through private IPC. A successful preview of the combined Desktop artifact exercises a different package layout.

Use `fleetworks_nightly_update.py` to assemble the offline inventory from independently reviewed platform receipts. The approval input pins the engineering revision, all three platform receipt digests, and the Apple Developer ID team. The offline signer checks both `--approved-digest` and `--approved-nightly-update-digest` against the approved inventory and review record. Standard Nightly Mac candidates use ad hoc signatures. The approved update inputs require independently verified Developer ID signing and notarization receipts for the matching team.

The update inventory names immutable assets on `venture-update-platform-<target>-v<version>`. Protected publication must establish those exact assets before changing the signed catalog. Keep the approved Nightly root in both the product and distribution trust stores. Qualify installed-to-installed activation and recovery on each target before offering in-app installation of the shared core. A verified download in Venture represents a staged candidate.

## Build and review

For a clean release build, use the checked-out engineering revision on each native host. Use the selected product name `venture`, `bbk` or `vigil` and the matching SemVer from the approved channel release plan. A preview omits `--release-version` and cannot enter the public payload. Write outputs to a fresh directory outside the checkout.

```sh
python3 scripts/fleetworks_products.py --head "$SHA" --product "$PRODUCT" \
  --release-version "$VERSION" --output "$ARTIFACTS"
```

On macOS configure a Developer ID Application identity in the signing keychain. Set `DEVELOPER_ID_APPLICATION`, `FLEETWORKS_TEAM_ID` and the keychain profile name `NOTARY_PROFILE` on the protected build host. The release path signs the executable and then its container with hardened runtime and timestamps. It submits the app to Apple, staples and validates it, and repeats notarization for the Venture DMG. Preserve the original `dev.fleetworks.desktop` identity and verify Keychain upgrade access on a real host.

For the existing offline distribution, run `verify-native` first. Pass its extracted bundle and the authenticated SHA-256 of the matching sidecar manifest to the pack helper. The combined jobs generate the ownership report. The following command also writes independent Embedded and Assistant ZIP candidates.

```sh
python3 scripts/fleetworks_packs.py --bundle "$BUNDLE" --target "$TARGET" \
  --revision "$SHA" --manifest-sha256 "$MANIFEST_SHA256" --output "$NEW_DIR" --archives
```

Each file has one owner. Each split preserves the checked native manifest alongside the Assistant worker. That manifest pins the worker and model files. Venture installs both archives together after separate approval and verifies their shared source, target and version. The optional packs require the same release version and exact revision as the installed Venture binary. The protected build sets these values when building Venture with `--release-version`. Debug builds cannot provision a pack. Keep combined releases available for offline deployment.

## Optional resource approval

Prepare both archives from each of the three verified, clean release bundles. Retain ownership.json beside each pair. Generate a review inventory in a fresh location with the offline signer.

```sh
python3 scripts/fleetworks_sign.py --channel "$CHANNEL" \
  --pack-dir "$LINUX_PACKS" --pack-dir "$INTEL_PACKS" --pack-dir "$ARM_PACKS" \
  --write-pack-inventory packs.json
```

Check the output against all three verified source receipts. Confirm the Developer ID and notarization of Mac executables on native hosts. Publish all six exact ZIPs as immutable assets of the matching engineering release before advertising the signed inventory. Pass the three identical `--pack-dir` options and `--approved-packs-digest` with the independently reviewed SHA-256 to the signing command below. Omitting both options omits pack authorization from the new metadata.

Noziro checks the engineering release identity and each signed target before mirroring packs.json. The large archives stay on engineering Releases. A previous known-good installation can start offline even when new installations are unavailable. Test a damaged second archive and confirm the original active.json remains unchanged before qualification.

## Approval and signing

The release publisher accepts an explicit extension to a trusted push plan. Leave these fields absent for normal combined publication.

| Field | Source |
| --- | --- |
| `products` | List of independently approved products for this release |
| `product_receipts` | Complete map from target-prefixed inventory basenames to reviewed SHA-256 digests |
| `team` | Expected ten-character Apple team ID |
| `previous_products` | Authenticated prior channel inventory, or `{"format":3,"packages":[]}` for initial setup |

Stage each receipt beside the listed archive or installers. Missing targets, altered bytes, preview profiles and unexpected signing teams fail verification. The publisher retains the combined manifest and adds `products.json` with changed products paused. Obtain approval for the exact final channel inventory and rollout state separately. Keep unchanged entries and their original versions. Only package bytes already published at their immutable URLs are eligible.

Use a separate offline signer with Python 3.12 and `scripts/requirements-products.txt`. Review the root out of band. Pin identical public bytes at `crates/fleetworks-updater/trust/<channel>.root.json` and in Noziro. Keep root signing keys offline and separate. The signer needs owner-only PKCS#8 PEM files named `<keyid>.pem` for the targets, snapshot and timestamp thresholds. Keep this directory outside the checkout and deployment tree. Stage all current release bytes, including retained products, beside the approved inventory.

```sh
python3 scripts/fleetworks_sign.py --channel "$CHANNEL" --assets "$STAGED" \
  --approved-digest "$REVIEWED_INVENTORY_SHA256" --keys "$ROLE_DIRECTORY" \
  --version "$NEXT_METADATA_VERSION" --output "$NEW_DIR"
```

Use increasing metadata versions. Supply `--previous-targets` with the prior signed targets role for version checking. Add `--retain` once per explicitly approved rollback ZIP basename if previous binaries should remain eligible. Omit withdrawn targets. Root rotation accepts repeated `--rotation` inputs in consecutive order with old and new threshold signatures. To retain older packages across a targets key rotation, first renew the prior targets metadata under the new authorized keys.

After independent release approval, deploy the fresh directory under `tuf/<channel>/` on engineering Pages. Keep prior versioned metadata and historical roots available. Publish timestamp last and renew before its 24-hour expiry. Follow the Noziro operations guide for mirroring and recovery. CI previews never receive production signing material or promote releases.

### Optional offline pack publication

Set `pack_inventory_sha256` in the trusted push plan to the independently reviewed digest of `packs.json`. Stage this file and its six ZIPs. The publisher checks the channel, version, revision and exact archive bytes again during draft recovery. Omit the field to leave pack publication disabled.
