"""Entrypoint embedded in the Linux Venture per-user zipapp installer."""

from contextlib import contextmanager, nullcontext
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import sys
import tempfile
import zipfile

BINARY = "bin/fleetworks-desktop"
ICON = "share/icons/hicolor/scalable/apps/fleetworks-desktop.svg"
SHORTCUT = "share/applications/fleetworks-desktop.desktop"


RESOURCES = "share/fleetworks/resources/"
NATIVE_MANIFEST = "share/fleetworks/fleetworks-manifest.json"
PACK = RESOURCES + "inbox-qa-pack/"
WORKERS = {PACK + "bin/fleetworks-assistant-bert" + suffix for suffix in ("", "-listener")}
HOST = "bin/argos-api-host"
LINUX_TARGET = "x86_64-unknown-linux-gnu"
VERSION = r"[0-9][0-9a-zA-Z.+-]{0,159}"
VERSION_LINE = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-(nightly|dev)\.([1-9][0-9]*)\.g[0-9a-f]{40})?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
)


def workstation_files(files):
    required = {NATIVE_MANIFEST, PACK + "bin/fleetworks-assistant-bert", HOST,
                          PACK + "manifest.json", RESOURCES + "datasets/native-defaults.json",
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


def _receipt(archive):
    receipt = json.loads(archive.read("inventory.json"))
    files = receipt["files"]
    expected = {BINARY, ICON, SHORTCUT}
    if receipt["target"] != LINUX_TARGET:
        raise ValueError("Venture installer target does not match Linux x86_64.")
    if receipt.get("profile") == "nightly-suite":
        revision, version = receipt["revision"], receipt["version"]
        if (not re.fullmatch(r"[0-9a-f]{40}", revision)
                or not re.fullmatch(rf"[0-9]+\.[0-9]+\.[0-9]+-nightly\.[1-9][0-9]*\.g{revision}", version)):
            raise ValueError("Invalid Nightly installer identity.")
        expected.update(f"share/fleetworks/catalog/{product}-{version}-{receipt['target']}.zip"
                        for product in ("bbk", "vigil"))
        expected.update(workstation_files(files))
        if "versions_sha256" in receipt:
            expected.add("share/fleetworks/versions.json")
        members = archive.namelist()
        if len(members) != len(expected) + 2 or set(members) != expected | {"__main__.py", "inventory.json"}:
            raise ValueError("Unexpected Nightly archive members.")
    if set(files) != expected or receipt["product"] != "venture":
        raise ValueError("Unexpected Venture installer contents.")
    return receipt


def unpack(archive, stage):
    receipt = _receipt(archive)
    _stage_files(archive, stage, receipt, reinstall=False)
    return receipt


def _stage_files(archive, stage, receipt, *, reinstall):
    # On reinstall we still verify every incoming byte and the full installed
    # tree. Only the shortcut is consumed from the temporary directory.
    files = receipt["files"]
    needed = files[SHORTCUT]["bytes"] if reinstall else sum(row["bytes"] for row in files.values())
    if needed > shutil.disk_usage(stage).free:
        raise OSError("Free up disk space to install Venture.")
    for name, row in files.items():
        info = archive.getinfo(name)
        if info.file_size != row["bytes"]:
            raise ValueError("Incorrect file size.")
        path = stage / name
        write = not reinstall or name == SHORTCUT
        if write:
            path.parent.mkdir(parents=True, exist_ok=True)
        digest = hashlib.sha256()
        with archive.open(info) as source, (path.open("xb") if write else nullcontext()) as destination:
            for block in iter(lambda: source.read(256 * 1024), b""):
                digest.update(block)
                if destination is not None:
                    destination.write(block)
        if digest.hexdigest() != row["sha256"]:
            raise ValueError("Venture installer is damaged. Download it again.")
        if not write:
            continue
        if name.startswith(PACK):
            path.chmod(0o700 if name in WORKERS else 0o600)
        else:
            path.chmod(0o755 if name in (BINARY, HOST) else 0o644)


def file_digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(256 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def private(metadata):
    return metadata.st_uid == os.getuid() and metadata.st_mode & 0o022 == 0


def matches_installed(root, name, row):
    path = root / name
    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return False
    return (stat.S_ISREG(metadata.st_mode) and private(metadata)
            and path.resolve() == root.resolve() / name and metadata.st_size == row["bytes"]
            and oct(stat.S_IMODE(metadata.st_mode)) == row["mode"]
            and file_digest(path) == row["sha256"])


@contextmanager
def exclusive_lock(path, busy_message):
    descriptor = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    with os.fdopen(descriptor, "r+b") as handle:
        metadata = os.fstat(handle.fileno())
        if not stat.S_ISREG(metadata.st_mode) or not private(metadata) or metadata.st_nlink != 1:
            raise OSError("Venture installation lock must be a private file.")
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise OSError(busy_message) from error
        yield


def version_order(version):
    match = VERSION_LINE.fullmatch(version)
    if match is None:
        raise OSError("Unsupported installed or incoming Venture version. Use its supported installer.")
    major, minor, patch, channel, sequence = match.groups()
    return channel or "stable", (int(major), int(minor), int(patch), int(sequence or 0))


def validate_activation(root, version, digest):
    """Keep the bootstrap installer confined to its own legacy selector."""
    registry = root / "registry.json"
    if registry.exists() or registry.is_symlink():
        raise OSError("Venture is managed by the application updater.")
    try:
        selected = (root / "current").readlink()
    except FileNotFoundError:
        return
    except OSError as error:
        raise OSError("Another installation owns the Venture selector.") from error
    version_digest = selected.name.rsplit("-", 1)
    if (selected.parent != Path(".") or len(version_digest) != 2
            or not re.fullmatch(VERSION, version_digest[0])
            or not re.fullmatch(r"[0-9a-f]{16}", version_digest[1])):
        raise OSError("Another installation owns the Venture selector.")
    installed_version, installed_digest = version_digest
    release = root / selected
    entry = release / BINARY
    try:
        release_metadata = release.lstat()
        entry_metadata = entry.lstat()
    except FileNotFoundError as error:
        raise OSError("The active Venture release is incomplete. Preserve it for recovery.") from error
    if (not stat.S_ISDIR(release_metadata.st_mode) or not private(release_metadata)
            or not stat.S_ISREG(entry_metadata.st_mode) or not private(entry_metadata)
            or entry.resolve() != root.resolve() / selected / BINARY):
        raise OSError("Another installation owns the active Venture release.")
    if installed_version == version:
        if installed_digest != digest[:16]:
            raise OSError("Different bytes for the installed Venture version.")
        return
    installed_channel, installed_order = version_order(installed_version)
    incoming_channel, incoming_order = version_order(version)
    if installed_channel != incoming_channel:
        raise OSError("Use the Venture installer for your installed release channel.")
    if incoming_order <= installed_order:
        raise OSError("Venture installer would downgrade or replace the installed release.")
    if not file_digest(entry).startswith(installed_digest):
        raise OSError("The active Venture binary is damaged. Preserve it for recovery.")


def validate_shortcut(shortcut, current):
    try:
        metadata = shortcut.lstat()
    except FileNotFoundError:
        return
    if not stat.S_ISREG(metadata.st_mode) or not private(metadata):
        raise OSError("Another installation owns the Venture shortcut.")
    commands = [line for line in shortcut.read_text().splitlines() if line.startswith("Exec=")]
    if commands != [f'Exec="{current / BINARY}"']:
        raise OSError("Another installation owns the Venture shortcut.")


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
    if root.is_symlink() or not private(root.stat()):
        raise OSError("Application directory must be private to your account.")
    current = root / "current"
    desktop = apps / Path(SHORTCUT).name
    with (exclusive_lock(root / "install.lock", "Another Venture installation is running."),
          zipfile.ZipFile(source) as archive):
        with tempfile.TemporaryDirectory(dir=root) as temp:
            stage = Path(temp) / "payload"
            stage.mkdir()
            receipt = _receipt(archive)
            version = receipt["version"]
            if not re.fullmatch(VERSION, version):
                raise ValueError("Incorrect Venture version.")
            digest = receipt["files"][BINARY]["sha256"]
            if not re.fullmatch(r"[0-9a-f]{64}", digest):
                raise ValueError("Invalid Venture binary digest.")
            destination = root / f"{version}-{digest[:16]}"
            reinstall = destination.exists() or destination.is_symlink()
            _stage_files(archive, stage, receipt, reinstall=reinstall)
            shortcut = (stage / SHORTCUT).read_text().replace(
                "Exec=fleetworks-desktop", f'Exec="{current / BINARY}"'
            ).replace("Icon=fleetworks-desktop", f"Icon={current / ICON}")
            # Venture's native instance holds a shared lock while its window is running.
            # Take the same lock exclusively only while committing the selector.
            with exclusive_lock(root / "running.lock", "Close Venture before changing its installation."):
                validate_activation(root, version, digest)
                validate_shortcut(desktop, current)
                if destination.exists() or destination.is_symlink():
                    metadata = destination.lstat()
                    if (not stat.S_ISDIR(metadata.st_mode) or not private(metadata) or any(
                            not matches_installed(destination, name, row)
                            for name, row in receipt["files"].items()
                    )):
                        raise OSError("An existing installation is damaged. Preserve it for recovery.")
                elif reinstall:
                    raise OSError("Existing installation disappeared. Retry the installation.")
                else:
                    stage.rename(destination)
                link = Path(temp) / "activate"
                link.symlink_to(destination.name)
                handle = tempfile.NamedTemporaryFile(dir=apps, mode="w", delete=False)
                temporary = Path(handle.name)
                try:
                    with handle:
                        handle.write(shortcut)
                    temporary.replace(desktop)
                    link.replace(current)
                finally:
                    temporary.unlink(missing_ok=True)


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
