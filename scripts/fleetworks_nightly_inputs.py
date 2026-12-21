"""Fingerprint the committed inputs of each native Nightly component.

Run from a trusted revision with Python 3.11+. Inspect other revisions as data,
without checking them out or executing their build scripts. A matching key
identifies compatible inputs only. The caller still authenticates the producer,
target, receipt and artifact bytes before allowing any reuse.
"""

import hashlib
import json
from pathlib import Path
import posixpath
import re
import subprocess

from fleetworks_platform import NATIVE_TARGETS

ROOT = Path(__file__).resolve().parents[1]
PACKAGES = {
    "bbk": "apps/fleetworks-bbk",
    "vigil": "apps/fleetworks-vigil",
    "embedded": "services/api-host",
    "assistant": "tools/assistant-bert",
    "venture": "apps/fleetworks-desktop",
}
COMMON = (
    "rust-toolchain.toml", "version.txt", ".gitattributes", ".cargo/",
    "scripts/agent_cargo.py",
    "scripts/fleetworks_nightly_inputs.py", "scripts/fleetworks_platform.py",
)
NATIVE = (
    ".github/workflows/venture-nightly-compile.yml",
    "Cargo.toml", "Cargo.lock", "patches/", "scripts/fleetworks_nightly_component.py",
    "scripts/fleetworks_candidate.py", "scripts/fleetworks_products.py",
    "scripts/fleetworks_verify.py",
)
APP_RESOURCES = ("apps/fleetworks-desktop/resources/",)
ASSISTANT = (
    ".github/workflows/fleetworks-inbox-qa-pack.yml", "scripts/fleetworks_qa_ci.py",
    "scripts/fleetworks_qa_pack.py", "tools/atlas-bert/scripts/verify_linux.py",
    "crates/fleetworks-contracts/src/qa_", "services/api-host/src/qa_embedded_macos.",
)
DESKTOP = (
    ".github/workflows/venture-nightly-build.yml", ".github/workflows/venture-nightly.yml",
    "assets/brand/", "datasets/native-defaults.json", "datasets/argos_actors.csv",
    "scripts/fleetworks_linux_installer.py", "scripts/fleetworks_nightly_suite.py",
    "scripts/fleetworks_nightly_update.py", "scripts/fleetworks_qa_pack.py",
)


def _directory(base, path):
    directory = posixpath.normpath(posixpath.join(base, path))
    if directory in (".", "..") or directory.startswith(("../", "/")) or "\\" in directory:
        raise ValueError("Nightly dependencies must stay within the Git tree")
    return directory


def _dependencies(manifest, directory, workspace):
    # Include optional and platform-specific edges conservatively. Release
    # binaries never use dev dependencies. Resolve inherited paths at the root.
    for section in [manifest, *manifest.get("target", {}).values()]:
        for table in ("dependencies", "build-dependencies", "build_dependencies"):
            for name, spec in section.get(table, {}).items():
                base = directory
                if isinstance(spec, dict) and spec.get("workspace"):
                    spec = workspace[name]
                    base = ""
                if isinstance(spec, dict) and "path" in spec:
                    yield _directory(base, spec["path"])


def fingerprints(revision, target, *, root=ROOT):
    """Return one SHA-256 key per component, independent of the CI host or run."""
    import tomllib

    if not re.fullmatch("[a-f0-9]{40}", revision) or target not in NATIVE_TARGETS:
        raise ValueError("Expected a full commit and supported native target")

    def git(*args):
        return subprocess.check_output(["git", "--no-replace-objects", *args], cwd=root)

    entries = {}
    for item in git("ls-tree", "-rz", "--full-tree", revision + "^{commit}").split(b"\0"):
        if item:
            meta, path = item.split(b"\t", 1)
            entries[path.decode("utf-8")] = meta.decode("ascii")
    for name in ("Cargo.toml", "Cargo.lock", "version.txt", "rust-toolchain.toml",
                 "tools/assistant-bert/Cargo.lock"):
        if name not in entries:
            raise ValueError(f"Missing build input {name}")

    manifests = {}

    def read(directory):
        name = posixpath.join(directory, "Cargo.toml")
        if name not in entries:
            raise ValueError(f"Missing local manifest {name}")
        if name not in manifests:
            oid = entries[name].split()[-1]
            manifests[name] = tomllib.loads(git("cat-file", "blob", oid).decode("utf-8"))
        return manifests[name]

    workspace = read("").get("workspace", {}).get("dependencies", {})
    result = {}
    for product, entry in PACKAGES.items():
        # The Assistant is a separate locked workspace with its own Torch
        # wheel, model digests, worker sources and native host checks.
        assistant = product == "assistant"
        extra = COMMON + (ASSISTANT if assistant else NATIVE)
        if product in ("bbk", "vigil", "venture"):
            extra += APP_RESOURCES
        if product == "venture":
            extra += DESKTOP
        local = set()
        pending = [entry]
        shared = read(entry).get("workspace", {}).get("dependencies", {}) if assistant else workspace
        while pending:
            directory = pending.pop()
            if directory not in local:
                local.add(directory)
                pending.extend(_dependencies(read(directory), directory, shared))

        prefixes = extra + tuple(d + "/" for d in local)
        inputs = []
        for path, meta in entries.items():
            if path.startswith(prefixes):
                # A symlink can import bytes from outside this input set.
                if not meta.startswith(("100644 blob ", "100755 blob ")):
                    raise ValueError(f"Unsupported build input {path}")
                inputs.append((path, meta))
        # Git records name, file mode and blob ID even for deleted, renamed,
        # binary and LFS-backed resources. Never include the enclosing commit,
        # timestamps, absolute paths or execution-host environment in the key.
        identity = ["venture-inputs-v1", product, target, "nightly", "--locked", "--release",
                    "default-features", sorted(inputs)]
        payload = json.dumps(identity, separators=(",", ":")).encode("ascii")
        result[product] = hashlib.sha256(payload).hexdigest()
    return result
