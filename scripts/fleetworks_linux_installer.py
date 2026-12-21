"""Entrypoint embedded in the Linux Venture per-user zipapp installer."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import sys
import tempfile
import zipfile

BINARY = "bin/fleetworks-desktop"
ICON = "share/icons/hicolor/scalable/apps/fleetworks-desktop.svg"
SHORTCUT = "share/applications/fleetworks-desktop.desktop"


RESOURCES = "share/fleetworks/resources/"
PACK = RESOURCES + "inbox-qa-pack/"
WORKERS = {PACK + "bin/fleetworks-assistant-bert" + suffix for suffix in ("", "-listener")}
HOST = "bin/argos-api-host"


def workstation_files(files):
    required = {PACK + "bin/fleetworks-assistant-bert", HOST, PACK + "manifest.json", RESOURCES + "datasets/native-defaults.json",
                          RESOURCES + "datasets/argos_actors.csv", RESOURCES + "models/vigil/v1.json",
                          RESOURCES + "models/dense/analysis-deep-sets.json"}
    required.update(PACK + "model/generator/" + name for name in
                    ("config.json", "merges.txt", "model.safetensors", "vocab.json"))
    required.update(WORKERS.intersection(files))
    if not required.issubset(files):
        raise ValueError("Incomplete workstation payload.")
    for name in files:
        if name.startswith(PACK) and re.fullmatch(
                r"(?:model/(?:config[.]json|vocab[.]txt|rust_model[.]ot)|"
                r"lib/lib[A-Za-z0-9_.+-]+[.]so(?:[.][0-9]+)*|licenses/torch-[A-Za-z0-9_.-]+)",
                name[len(PACK):]):
            required.add(name)
    return required


def unpack(archive, stage):
    receipt = json.loads(archive.read("inventory.json"))
    files = receipt["files"]
    expected = {BINARY, ICON, SHORTCUT}
    if receipt.get("profile") == "nightly-suite":
        revision, version = receipt["revision"], receipt["version"]
        if (receipt["target"] != "x86_64-unknown-linux-gnu"
                or not re.fullmatch(r"[0-9a-f]{40}", revision)
                or not re.fullmatch(rf"[0-9]+\.[0-9]+\.[0-9]+-nightly\.[1-9][0-9]*\.g{revision}", version)):
            raise ValueError("Invalid Nightly installer identity.")
        expected.update(f"share/fleetworks/catalog/{product}-{version}-{receipt['target']}.zip"
                        for product in ("bbk", "vigil"))
        expected.update(workstation_files(files))
        members = archive.namelist()
        if len(members) != len(expected) + 2 or set(members) != expected | {"__main__.py", "inventory.json"}:
            raise ValueError("Unexpected Nightly archive members.")
    if set(files) != expected or receipt["product"] != "venture":
        raise ValueError("Unexpected Venture installer contents.")
    if sum(row["bytes"] for row in files.values()) > shutil.disk_usage(stage).free:
        raise OSError("Free up disk space to install Venture.")
    for name, row in files.items():
        info = archive.getinfo(name)
        if info.file_size != row["bytes"]:
            raise ValueError("Incorrect file size.")
        path = stage / name
        path.parent.mkdir(parents=True, exist_ok=True)
        digest = hashlib.sha256()
        with archive.open(info) as source, path.open("xb") as destination:
            for block in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(block)
                destination.write(block)
        if digest.hexdigest() != row["sha256"]:
            raise ValueError("Venture installer is damaged. Download it again.")
        if name.startswith(PACK):
            path.chmod(0o700 if name in WORKERS else 0o600)
        else:
            path.chmod(0o755 if name in (BINARY, HOST) else 0o644)


def matches_installed(path, row):
    if path.is_symlink() or not path.is_file() or path.stat().st_size != row["bytes"]:
        return False
    if oct(path.stat().st_mode & 0o777) != row["mode"]:
        return False
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest() == row["sha256"]


def install(source, data):
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        raise OSError("Requires Linux x86_64.")
    if os.geteuid() == 0:
        raise OSError("Run this installer as your regular user.")
    if Path("/usr/bin/fleetworks-desktop").exists():
        raise OSError("Use your system package manager to update Venture.")
    if not data.is_absolute() or re.search(r'[\x00-\x1f"\\`$%]', str(data)):
        raise OSError("Unsupported application directory.")
    apps = data / "applications"
    apps.mkdir(parents=True, exist_ok=True)
    root = data / "Fleetworks" / "applications" / "venture"
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    if root.is_symlink() or root.stat().st_uid != os.getuid() or root.stat().st_mode & 0o022:
        raise OSError("Application directory must be private to your account.")
    current = root / "current"
    with (root / "install.lock").open("a") as lock, zipfile.ZipFile(source) as archive:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        with tempfile.TemporaryDirectory(dir=root) as temp:
            stage = Path(temp) / "payload"
            stage.mkdir()
            unpack(archive, stage)
            receipt = json.loads(archive.read("inventory.json"))
            version = receipt["version"]
            if not re.fullmatch(r"[0-9][0-9a-zA-Z.+-]{0,159}", version):
                raise ValueError("Incorrect Venture version.")
            destination = root / (version + "-" + receipt["files"][BINARY]["sha256"][:16])
            shortcut = (stage / SHORTCUT).read_text().replace(
                "Exec=fleetworks-desktop", f'Exec="{current / BINARY}"'
            ).replace("Icon=fleetworks-desktop", f"Icon={current / ICON}")
            if destination.exists():
                if destination.is_symlink() or any(
                    not matches_installed(destination / name, row)
                    for name, row in receipt["files"].items()
                ):
                    raise OSError("An existing installation is damaged. Preserve it for recovery.")
            else:
                stage.rename(destination)
            link = Path(temp) / "activate"
            link.symlink_to(destination.name)
            with tempfile.NamedTemporaryFile(dir=apps, mode="w", delete=False) as handle:
                handle.write(shortcut)
            Path(handle.name).replace(apps / Path(SHORTCUT).name)
            link.replace(current)


def main():
    with zipfile.ZipFile(sys.argv[0]) as archive:
        nightly = json.loads(archive.read("inventory.json")).get("profile") == "nightly-suite"
    if nightly and sys.argv[1:] == ["--install"]:
        install(sys.argv[0], Path(os.environ.get("XDG_DATA_HOME") or (Path.home() / ".local/share")))
        print("Venture Nightly installed. Launch Venture from Applications.")
        return
    import tkinter as tk
    from tkinter import messagebox
    window = tk.Tk()
    try:
        window.withdraw()
        prompt = ("Install Venture Nightly with BBK and Vigil for this account? "
                  "This testing build replaces the active per-user Venture shortcut. "
                  if nightly else "Install Venture for this account? ")
        if not messagebox.askokcancel("Install Venture", prompt + "Existing records and settings will be kept."):
            return
        try:
            data = Path(os.environ.get("XDG_DATA_HOME") or (Path.home() / ".local/share"))
            install(sys.argv[0], data)
        except (ValueError, OSError, KeyError, zipfile.BadZipFile) as error:
            messagebox.showerror("Venture installation failed", str(error))
        else:
            messagebox.showinfo("Venture installed", "Launch Venture from Applications.")
    finally:
        window.destroy()


if __name__ == "__main__":
    main()
