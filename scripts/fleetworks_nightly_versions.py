"""Independent Nightly product source and native build identities.

Package SemVer remains the updater's only ordering and compatibility identity.
Product identity tracks owned runtime sources, not a promise of new features.
Build identity tracks the target and verified component input fingerprints.
"""
import hashlib
import json
import os
import posixpath
import re
import subprocess

from fleetworks_nightly_inputs import ROOT, fingerprints

PRODUCTS = ("venture", "workstation", "bbk", "vigil")
COMPONENTS = {
    "venture": ("venture",),
    "workstation": ("venture", "embedded", "assistant"),
    "bbk": ("bbk",),
    "vigil": ("vigil",),
}
DESKTOP = "apps/fleetworks-desktop/src/"
VENTURE = (
    "venture", "launch", "app", "lib", "main", "startup", "startup_checks",
    "platform", "platform_trash", "workspace_navigation", "workspaces",
)
OWNED = {
    "venture": ("crates/fleetworks-updater/src/",),
    "workstation": (
        "crates/fleetworks-workstation/src/", "crates/argos-osint-api/src/",
        "crates/argos-osint-core/src/", "crates/fleetworks-jobs/src/",
        "services/api-host/src/", "services/search-index/src/",
        "tools/assistant-bert/src/", "datasets/native-defaults.json",
        "datasets/argos_actors.csv",
    ),
    "bbk": ("apps/fleetworks-bbk/src/", "crates/fleetworks-bbk-engine/src/",
            "crates/fleetworks-bbk-contracts/src/"),
    "vigil": ("apps/fleetworks-vigil/src/", "crates/fleetworks-vigil-runtime/src/"),
}


def identity(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def owners(path):
    # Shared dependencies (e.g. UI, IPC, contracts), lockfiles, build scripts,
    # tests and packaging affect build fingerprints without claiming a feature edit.
    if ("/tests/" in path or "/test/" in path or path.endswith(("_tests.rs", "_test.rs"))
            or posixpath.basename(path) in ("tests.rs", "test.rs")):
        return ()
    if path.startswith(DESKTOP):
        name = path[len(DESKTOP):].split("/")[0].removesuffix(".rs")
        return ("venture",) if name in VENTURE else ("workstation",)
    return tuple(product for product, prefixes in OWNED.items() if path.startswith(prefixes))


def product_versions(revision, *, root=ROOT):
    def git(*args):
        return subprocess.check_output(["git", "--no-replace-objects", *args], cwd=root)
    baseline = git("show", revision + ":version.txt").decode().strip()
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", baseline):
        raise ValueError("Invalid source version")
    rows = {product: [] for product in PRODUCTS}
    for item in git("ls-tree", "-rz", "--full-tree", revision + "^{commit}").split(b"\0"):
        if item:
            meta, path = item.split(b"\t", 1)
            name = path.decode("utf-8")
            for product in owners(name):
                rows[product].append((name, meta.decode("ascii")))
    if not all(rows.values()):
        raise ValueError("Missing owned product sources")
    return {product: f"{baseline}+product.{identity(['product-v1', product, sorted(items)])}"
            for product, items in rows.items()}


def manifest(target, version, revision, *, plan=None, root=ROOT):
    if not re.fullmatch(r"[a-f0-9]{40}", revision) or not re.fullmatch(
            rf"[0-9]+\.[0-9]+\.[0-9]+-nightly\.[1-9][0-9]*\.g{revision}", version):
        raise ValueError("Expected exact Nightly identity")
    keys = fingerprints(revision, target, root=root)
    products = product_versions(revision, root=root)
    current = {"source": revision, "run_id": os.environ.get("GITHUB_RUN_ID"),
               "run_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]) if os.environ.get("GITHUB_RUN_ATTEMPT") else None}
    if plan is not None and (plan["target"] != target or plan["keys"] != keys
                             or plan["producer"] != current):
        raise ValueError("Mismatched version input plan")
    result = {}
    for product, names in COMPONENTS.items():
        components = {}
        for name in names:
            producer = plan["sources"][name] if plan is not None and name != "venture" else current
            if producer is None:
                raise ValueError("Missing verified component producer")
            components[name] = {"fingerprint": keys[name], **producer}
        result[product] = {
            "product_version": products[product],
            "build_version": "b1." + identity(["build-v1", product, target,
                                               {n: keys[n] for n in names}]),
            "installer_version": version,
            "components": components,
        }
    return {"format": 1, "revision": revision, "target": target,
            "installer_version": version, "products": result}


def encode(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode()


def embed(bundle, target, value, products):
    """Write package-local provenance before signing and inventory hashing."""
    from fleetworks_platform import DARWIN_NATIVE_TARGETS
    location = bundle / ("Contents/Resources" if target in DARWIN_NATIVE_TARGETS
                         else "share/fleetworks")
    location.mkdir(parents=True, exist_ok=True)
    selected = {**value, "products": {product: value["products"][product] for product in products}}
    path = location / "versions.json"
    path.write_bytes(encode(selected))
    path.chmod(0o644)
    return path
