#!/usr/bin/env python3
"""Create a minimal native product package and inventory from a pinned checkout.

The hosted preview never receives release credentials. A separate protected
macOS build must sign and notarize release artifacts before TUF promotion.
"""

import argparse
import base64
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
import time
import zipfile

import fleetworks_candidate as candidate
from fleetworks_platform import DARWIN_NATIVE_TARGETS, NATIVE_TARGETS, detect, resolve_native_target
from fleetworks_verify import PRODUCT_MODEL_ASSETS, valid_sha

PRODUCTS = candidate.PRODUCT_BINARIES
RESOURCES = candidate.ROOT / "apps/fleetworks-desktop/resources"
BUNDLE_IDS = {"venture": "dev.fleetworks.desktop", "vigil": "com.fleetworks.vigil", "bbk": "com.fleetworks.bbk"}
REQUIREMENTS = "libc6 (>= 2.39), libgcc-s1, libdbus-1-3, libxkbcommon-x11-0, libwayland-client0, libx11-6, libvulkan1"


def verify_dependencies(product, listing):
    crates = candidate._parse_cargo_tree_crates(listing)
    forbidden = {"argos-osint-core", "argos-api-host", "argos-osint-api", "surrealdb",
                 "rocksdb", "bbk-trainer", "fleetworks-assistant-bert"}
    if product != "venture":
        forbidden.add(PRODUCTS["venture"])
    if product == "bbk":
        forbidden.update({"fleetworks-workstation", "fleetworks-contracts", "fleetworks-jobs"})
    if product == "vigil":
        forbidden.update({"fleetworks-bbk-engine", "fleetworks-bbk"})
    if PRODUCTS[product] not in crates or forbidden & crates:
        raise ValueError(f"Invalid {product} dependency graph: {sorted(forbidden & crates)}")


def bundle_files(bundle):
    """Validate every member even if a consumer needs only part of the payload."""
    for path in sorted(bundle.rglob("*")):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError("Unsupported bundle member")
        if path.is_file():
            yield path.relative_to(bundle).as_posix(), path


def inventory(bundle, product, version):
    files = {}
    for name, path in bundle_files(bundle):
        info = path.stat()
        files[name] = {
            "owner": product, "version": version, "bytes": info.st_size,
            "mode": oct(info.st_mode & 0o777), "sha256": candidate.sha256(path),
        }
    return files


def stage(bundle, binary, product, target, version, *, release):
    name = candidate.PRODUCT_NAMES[product]
    executable = PRODUCTS[product]
    resources = candidate.ROOT / "apps" / executable / "resources"
    mac = target in DARWIN_NATIVE_TARGETS
    path = bundle / ("Contents/MacOS" if mac else "bin") / executable
    path.parent.mkdir(parents=True)
    candidate._stage_executable(binary, path, target, strip=release)
    if mac:
        info = plistlib.loads((RESOURCES / "Info.plist").read_bytes())
        short, build = candidate.apple_versions(version)
        icon = "Fleetworks.icns" if product == "venture" else f"{executable}.icns"
        info.update(CFBundleName=name, CFBundleDisplayName=name, CFBundleIdentifier=BUNDLE_IDS[product],
                    CFBundleExecutable=executable, CFBundleShortVersionString=short, CFBundleVersion=build,
                    CFBundleIconFile=icon, LSMinimumSystemVersion="14.0")
        (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
        icons = bundle / "Contents/Resources"
        icons.mkdir()
        shutil.copyfile(resources / icon, icons / icon)
    else:
        icons = bundle / "share/icons/hicolor/scalable/apps"
        icons.mkdir(parents=True)
        icon = icons / f"{executable}.svg"
        if product == "venture":
            shutil.copyfile(resources / "fleetworks.svg", icon)
        else:
            # The installed icon path is stable across upgrades and rollbacks.
            png = base64.b64encode((resources / f"{executable}.png").read_bytes()).decode("ascii")
            icon.write_text(
                '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"'
                ' width="256" height="256" viewBox="0 0 256 256">\n'
                f'  <image width="256" height="256" xlink:href="data:image/png;base64,{png}"/>\n'
                '</svg>\n',
                encoding="utf-8",
            )
        entries = bundle / "share/applications"
        entries.mkdir()
        category = "Game;StrategyGame;" if product == "bbk" else "Utility;"
        startup_class = "" if product == "venture" else f"StartupWMClass={executable}\n"
        (entries / f"{executable}.desktop").write_text(
            f"[Desktop Entry]\nType=Application\nName={name}\nExec={executable}\n"
            f"Icon={executable}\nTerminal=false\nCategories={category}\n{startup_class}"
        )
    # Explicit modes keep package permissions independent of the builder's umask.
    bundle.chmod(0o755)
    for member in bundle.rglob("*"):
        member.chmod(0o755 if member.is_dir() or member == path else 0o644)
    return path


def notarize(path, submission, profile):
    result = subprocess.run(["xcrun", "notarytool", "submit", submission, "--keychain-profile", profile,
                             "--wait", "--output-format", "json"], check=True, stdout=subprocess.PIPE)
    if json.loads(result.stdout).get("status") != "Accepted":
        raise ValueError("Apple did not accept this submission")
    for operation in ("staple", "validate"):
        subprocess.run(["xcrun", "stapler", operation, path], check=True)


def sign_app(app, binary, product, identity, team, profile):
    if not re.fullmatch(r"[A-Z0-9]{10}", team) or not identity or not profile:
        raise ValueError("Developer ID, team and notarization profile required")
    for path in (binary, app):
        subprocess.run(["codesign", "--force", "--sign", identity, "--options", "runtime",
                        "--timestamp", path], check=True)
    requirement = (f'anchor apple generic and identifier "{BUNDLE_IDS[product]}" and '
                   f'certificate leaf[subject.OU] = "{team}" and '
                   'certificate leaf[field.1.2.840.113635.100.6.1.13] exists')
    subprocess.run(["codesign", "--verify", "--strict", "-R=" + requirement, app], check=True)
    submission = app.parent / "submission.zip"
    subprocess.run(["ditto", "-c", "-k", "--keepParent", app, submission], check=True)
    notarize(app, submission, profile)
    subprocess.run(["spctl", "--assess", "--type", "execute", app], check=True)


def linux_installers(bundle, output, basename, receipt):
    root = bundle.parent / "debian"
    shutil.copytree(bundle, root / "usr")
    control = root / "DEBIAN"
    control.mkdir()
    root.chmod(0o755)
    control.chmod(0o755)
    version = receipt["version"].replace("-", "~", 1)
    (control / "control").write_text(
        f"Package: fleetworks-venture\nVersion: {version}\nArchitecture: amd64\n"
        f"Depends: {REQUIREMENTS}\nMaintainer: Fleetworks <noreply@github.com>\n"
        "Description: Venture workstation and application library\n"
    )
    (control / "control").chmod(0o644)
    deb = output / (basename + ".deb")
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", root, deb], check=True)
    check = bundle.parent / "extracted"
    subprocess.run(["dpkg-deb", "--extract", deb, check], check=True)
    if inventory(check / "usr", "venture", receipt["version"]) != receipt["files"]:
        raise ValueError("Debian payload changed during packaging")
    installer = output / (basename + ".run")
    linux_run(bundle, installer, receipt)
    return [deb, installer]


def linux_run(bundle, installer, receipt):
    with installer.open("xb") as handle:
        handle.write(b"#!/usr/bin/python3 -I\n")
        with zipfile.ZipFile(handle, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            archive.write(Path(__file__).with_name("fleetworks_linux_installer.py"), "__main__.py")
            archive.writestr("inventory.json", json.dumps(receipt))
            for relative in receipt["files"]:
                archive.write(bundle / relative, relative)
    installer.chmod(0o755)


def create_dmg(contents, image, volume):
    """Retry only transient disk arbitration contention on macOS runners."""
    if image.exists() or image.is_symlink():
        raise FileExistsError(image)
    for attempt in range(3):
        try:
            subprocess.run(["hdiutil", "create", "-volname", volume, "-srcfolder", contents,
                            "-format", "UDZO", image], check=True, stderr=subprocess.PIPE, text=True)
            return
        except subprocess.CalledProcessError as error:
            if attempt == 2 or "Resource busy" not in (error.stderr or ""):
                raise RuntimeError(f"Disk image creation failed: {error.stderr}") from error
            image.unlink(missing_ok=True)
            time.sleep(3 * (attempt + 1))


def package(output, binary, product, target, version, revision, *, release=False):
    candidate.artifact_version(version)
    if not valid_sha(revision) or product not in PRODUCTS or target not in NATIVE_TARGETS:
        raise ValueError("Invalid product source")
    basename = f"{product}-{version}-{target}"
    mac = target in DARWIN_NATIVE_TARGETS
    output.mkdir(parents=True, exist_ok=True)
    if list(output.glob(basename + ".*")):
        raise FileExistsError("Refusing to replace an existing package")
    with tempfile.TemporaryDirectory(dir=output) as temporary:
        bundle = Path(temporary) / candidate.native_bundle_name(target, product=product)
        executable = stage(bundle, binary, product, target, version, release=release)
        libraries = candidate.inspect_native_binary(executable, target)
        if mac and release:
            sign_app(bundle, executable, product, os.environ["DEVELOPER_ID_APPLICATION"],
                     os.environ["FLEETWORKS_TEAM_ID"], os.environ["NOTARY_PROFILE"])
        if product != "venture":
            subprocess.run([executable, "--health-check"], timeout=20, check=True)
        receipt = {
            "format": 1, "revision": revision, "product": product, "version": version,
            "target": target, "libraries": libraries, "profile": "release" if release else "preview",
            "bundle_id": BUNDLE_IDS[product] if mac else None,
            "notarized_team": os.environ["FLEETWORKS_TEAM_ID"] if mac and release else None,
            "models": list(PRODUCT_MODEL_ASSETS[product]), "files": inventory(bundle, product, version),
        }
        if product == "venture" and mac:
            image = output / (basename + ".dmg")
            contents = bundle.parent / "disk"
            contents.mkdir()
            bundle.rename(contents / bundle.name)
            create_dmg(contents, image, "Venture")
            if release:
                subprocess.run(["codesign", "--sign", os.environ["DEVELOPER_ID_APPLICATION"],
                                "--timestamp", image], check=True)
                notarize(image, image, os.environ["NOTARY_PROFILE"])
            subprocess.run(["hdiutil", "verify", image], check=True)
            packages = [image]
        elif product == "venture":
            packages = linux_installers(bundle, output, basename, receipt)
        else:
            archive = output / (basename + ".zip")
            candidate._zip_app(bundle, archive, include_root=mac)
            with zipfile.ZipFile(archive) as check:
                if check.testzip() is not None:
                    raise ValueError("Damaged application archive")
            packages = [archive]
        receipt["packages"] = {path.name: {"bytes": path.stat().st_size, "sha256": candidate.sha256(path)}
                               for path in packages}
        (output / (target + "-" + candidate.native_manifest_name(target, product=product))).write_text(
            json.dumps(receipt, indent=2, sort_keys=True) + "\n"
        )
        return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--head", required=True)
    parser.add_argument("--product", choices=PRODUCTS, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--release-version")
    args = parser.parse_args()
    revision, dirty = candidate.repository_identity(revision=args.head)
    release = args.release_version is not None
    if release and (dirty or os.getenv("GITHUB_EVENT_NAME", "push") != "push"):
        parser.error("Release mode requires clean sources outside PR and preview jobs")
    version = candidate.artifact_version(args.release_version)
    info = detect()
    candidate.validate_toolchain(info)
    target = resolve_native_target(info)
    name = PRODUCTS[args.product]
    listing = subprocess.check_output(["cargo", "tree", "--locked", "--edges", "normal", "--prefix", "none",
                                       "-p", name, "--target", target], text=True)
    verify_dependencies(args.product, listing)
    command = candidate.cargo_native_command(target, "release" if release else "debug", product=args.product,
                                             agent=True, implicit_host=True)
    environment = os.environ.copy()
    if args.product == "venture" and release:
        environment.update(FLEETWORKS_PACK_REVISION=revision, FLEETWORKS_PACK_VERSION=version)
    binary = candidate.cargo_executable(candidate._run_cargo(command, environment=environment,
                                                            timeout=10800), name=name, package=name)
    package(args.output, binary, args.product, target, version, revision, release=release)
    (args.output / "dependencies.txt").write_text(listing)


def product_payload(plan, directory, *, inventory=False):
    """Bind validated bytes to a protected plan and produce the TUF input.

    The release owner pins per-target receipt digests and carries forward
    unchanged products from the last authenticated inventory. Publishing
    these bytes does not authorize clients to install an unsigned package.
    """
    selected = plan.get("products", [])
    if not selected:
        return {}
    if not isinstance(selected, list) or len(set(selected)) != len(selected) or not set(selected) <= PRODUCTS.keys():
        raise ValueError("Unrecognized or duplicate product selection")
    pins = plan.get("product_receipts", {})
    version = candidate.artifact_version(plan["version"])
    previous = plan["previous_products"]
    if previous.get("format") != 3 or any(
        item["channel"] != plan["channel"] or item["product"] not in PRODUCTS for item in previous["packages"]
    ):
        raise ValueError("Invalid previous product inventory")
    retained = [item for item in previous["packages"] if item["product"] not in selected]
    packages = []
    payload = {}
    base = "https://github.com/xxxcess/argos-osint/releases/"
    expected = set()
    for product in sorted(selected, key=lambda name: (name != "venture", name)):
        for target in sorted(NATIVE_TARGETS):
            mac = target in DARWIN_NATIVE_TARGETS
            name = target + "-" + candidate.native_manifest_name(target, product=product)
            expected.add(name)
            # A repair also has previously downloaded release assets under
            # assets/. Compare only the new build inputs against plan pins.
            matches = ([directory / name] if inventory else [
                path for path in directory.rglob(name) if directory / "assets" not in path.parents
            ])
            if (len(matches) != 1 or not matches[0].is_file() or matches[0].is_symlink()
                    or candidate.sha256(matches[0]) != pins.get(name)):
                raise ValueError("Missing or unapproved product receipt " + name)
            receipt = json.loads(matches[0].read_text())
            if (receipt["profile"] != "release" or receipt["revision"] != plan["head"]
                    or receipt["version"] != version or receipt["target"] != target
                    or receipt["product"] != product or receipt["format"] != 1
                    or receipt["models"] != list(PRODUCT_MODEL_ASSETS[product])):
                raise ValueError("Product build provenance differs")
            if mac and (not re.fullmatch(r"[A-Z0-9]{10}", plan.get("team", ""))
                        or receipt["notarized_team"] != plan["team"] or receipt["bundle_id"] != BUNDLE_IDS[product]):
                raise ValueError("Missing macOS signing and notarization evidence")
            payload[name] = matches[0]
            files = receipt["files"]
            binary = ("Contents/MacOS/" if mac else "bin/") + PRODUCTS[product]
            if binary not in files or any(
                item["owner"] != product or item["version"] != version or item["bytes"] < 0
                for item in files.values()
            ):
                raise ValueError("Incorrect installed file ownership")
            unpacked = sum(item["bytes"] for item in files.values())
            formats = ("zip",) if product != "venture" else (("dmg",) if mac else ("deb", "run"))
            names = {f"{product}-{version}-{target}.{extension}" for extension in formats}
            if set(receipt["packages"]) != names:
                raise ValueError("Product target set differs")
            for archive in sorted(names):
                path = matches[0].with_name(archive)
                item = receipt["packages"][archive]
                if (not path.is_file() or path.is_symlink() or path.stat().st_size != item["bytes"]
                        or candidate.sha256(path) != item["sha256"] or min(item["bytes"], unpacked) <= 0):
                    raise ValueError("Product package digest or size differs")
                payload[archive] = path
                packages.append({
                    "product": product, "version": version, "channel": plan["channel"],
                    "os": "macos" if mac else "linux", "arch": target.split("-")[0],
                    "format": path.suffix[1:], "revision": plan["head"],
                    "url": f"{base}download/v{version}/{archive}", "signature": archive,
                    "bytes": item["bytes"], "sha256": item["sha256"],
                    "unpacked_bytes": unpacked, "staging_bytes": unpacked,
                    "minimum_os": "14.0" if mac else "glibc 2.39",
                    "launcher_min": "1.0.0", "launcher_max": "1.9.9",
                    "protocol_min": 1, "protocol_max": 1, "schema": 1,
                    "dependencies": [], "notes": f"{base}tag/v{version}", "rollout": "paused",
                })
    if expected != pins.keys():
        raise ValueError("Unselected receipt in release plan")
    metadata = directory / "products.json"
    if metadata.is_symlink():
        raise ValueError("Linked inventory destination")
    document = {"format": 3, "packages": packages + retained}
    if inventory:
        if json.loads(metadata.read_text()) != document:
            raise ValueError("Published product inventory differs")
    else:
        metadata.write_text(json.dumps(document, sort_keys=True) + "\n")
    payload[metadata.name] = metadata
    return payload


if __name__ == "__main__":
    main()
