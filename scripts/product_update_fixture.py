"""Create a temporary offline Linux updater fixture with disposable keys."""
import hashlib
import json
import sys
from pathlib import Path
from zipfile import ZipFile

from test_fleetworks_sign import SigningTests, pack_fixture
from fleetworks_sign import prepare, pack_targets


def fixture(base, release):
    version = f"1.0.{release}"
    root = base / "stable.root.json"
    if not root.exists():
        helper = SigningTests()
        helper.base = base
        helper.make_root(root, 1)
    packages = []
    for system, arch in (("linux", "x86_64"), ("macos", "x86_64"), ("macos", "aarch64")):
        suffix = "unknown-linux-gnu" if system == "linux" else "apple-darwin"
        name = f"bbk-{version}-{arch}-{suffix}.zip"
        status = 1 if release == 3 else 0
        binary = f"#!/bin/sh\n# {version}\nexit {status}\n".encode()
        with ZipFile(base / name, "w") as archive:
            archive.writestr("bin/fleetworks-bbk", binary)
            if system == "linux":
                archive.writestr("share/applications/fleetworks-bbk.desktop",
                                 "[Desktop Entry]\nType=Application\nName=BBK\nExec=fleetworks-bbk\n"
                                 "Icon=fleetworks-bbk\nTerminal=false\nCategories=Game;\n")
                archive.writestr("share/icons/hicolor/scalable/apps/fleetworks-bbk.svg", "<svg/>")
            expanded = sum(item.file_size for item in archive.infolist())
        data = (base / name).read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        upstream = "https://github.com/xxxcess/argos-osint/releases/"
        packages.append(dict(product="bbk", version=version, channel="stable", revision="a"*40,
                             os=system, arch=arch, format="zip", signature=name, bytes=len(data),
                             sha256=digest, unpacked_bytes=expanded, staging_bytes=expanded,
                             minimum_os="glibc 2.17" if system == "linux" else "14.0",
                             launcher_min="1.0.0", launcher_max="1.1.0",
                             protocol_min=1, protocol_max=1, schema=1, dependencies=[], rollout="active",
                             url=upstream+f"download/v{version}/{name}", notes=upstream+f"tag/v{version}"))
        if system == "linux":
            (base / "partial").mkdir(mode=0o700, exist_ok=True)
            (base / "partial" / digest).write_bytes(data[:8])
    inventory = json.dumps(dict(format=3, packages=packages)).encode()
    (base / "products.json").write_bytes(inventory)
    output = base / f"release-{release}"
    prior = base / "release-1/metadata/targets.json" if release == 2 else None
    retain = ["bbk-1.0.1-x86_64-unknown-linux-gnu.zip"] if prior else []
    extra = {}
    if release == 1:
        folders = pack_fixture(base, version, "a" * 40)
        approved, _ = pack_targets("stable", folders)
        for folder in folders:
            for archive in folder.glob("*.zip"):
                (base / archive.name).write_bytes(archive.read_bytes())
        extra = dict(pack_dirs=folders, approved_packs_digest=hashlib.sha256(approved).hexdigest())
    prepare("stable", base, hashlib.sha256(inventory).hexdigest(), base, release, output,
            trust=base, previous=prior, retain=retain, **extra)
    current = base / "repo"
    current.unlink(missing_ok=True)
    current.symlink_to(output, target_is_directory=True)


if __name__ == "__main__":
    fixture(Path(sys.argv[1]), int(sys.argv[2]))
