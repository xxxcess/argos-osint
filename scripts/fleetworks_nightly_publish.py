"""Verify Nightly update candidates and publish one platform's bootstrap installer."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

REPO = "xxxcess/argos-osint"
TARGETS = {
    "aarch64-apple-darwin": "dmg",
    "x86_64-apple-darwin": "dmg",
    "x86_64-unknown-linux-gnu": "run",
}


def version(base, number, source):
    if not (re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", base)
            and re.fullmatch("[1-9][0-9]*", number)
            and re.fullmatch("[a-f0-9]{40}", source)):
        raise ValueError("Invalid build identity")
    major, minor, patch = base.split(".")
    return f"{major}.{minor}.{int(patch) + 1}-nightly.{number}.g{source}"


def inventory(root, value, source, target):
    if (target not in TARGETS or not re.fullmatch("[a-f0-9]{40}", source)
            or not re.fullmatch(rf"[0-9]+\.[0-9]+\.[0-9]+-nightly\.[1-9][0-9]*\.g{source}", value)):
        raise ValueError("Invalid target or Nightly version")
    path = root / f"Venture-{value}-{target}.{TARGETS[target]}"
    if root.is_symlink() or not path.is_file() or path.is_symlink() or not path.stat().st_size:
        raise ValueError(f"Missing {path.name}")
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(block)
    package = dict(target=target, name=path.name, bytes=path.stat().st_size, sha256=digest.hexdigest())
    return dict(format=1, channel="nightly", version=value, revision=source, packages=[package]), path


VERSION_COMPONENTS = {
    "venture": {"venture"},
    "workstation": {"venture", "embedded", "assistant"},
    "bbk": {"bbk"},
    "vigil": {"vigil"},
}


def unique_pairs(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            raise ValueError("Duplicate version metadata key")
        value[key] = item
    return value


def versions_asset(root, value, source, target, digest):
    path = root / "versions.json"
    if (not isinstance(digest, str) or not re.fullmatch("[a-f0-9]{64}", digest)
            or path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 65536):
        raise ValueError("Missing or invalid version metadata")
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != digest:
        raise ValueError("Version metadata differs from the selected build")
    data = json.loads(raw, object_pairs_hook=unique_pairs)
    if (not isinstance(data, dict) or set(data) != {"format", "target", "revision", "installer_version", "products"}
            or type(data["format"]) is not int or data["format"] != 1 or data["target"] != target
            or data["revision"] != source or data["installer_version"] != value
            or not isinstance(data["products"], dict) or set(data["products"]) != set(VERSION_COMPONENTS)):
        raise ValueError("Version metadata does not match the Nightly build")
    for product, row in data["products"].items():
        if (not isinstance(row, dict)
                or set(row) != {"product_version", "build_version", "installer_version", "components"}
                or not isinstance(row["product_version"], str)
                or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+\+product\.[a-f0-9]{64}", row["product_version"])
                or not isinstance(row["build_version"], str)
                or not re.fullmatch(r"b1\.[a-f0-9]{64}", row["build_version"])
                or row["installer_version"] != value or not isinstance(row["components"], dict)
                or set(row["components"]) != VERSION_COMPONENTS[product]):
            raise ValueError("Invalid product version metadata")
        for item in row["components"].values():
            if (not isinstance(item, dict)
                    or set(item) != {"fingerprint", "source", "run_id", "run_attempt"}
                    or not isinstance(item["fingerprint"], str)
                    or not re.fullmatch("[a-f0-9]{64}", item["fingerprint"])
                    or not isinstance(item["source"], str)
                    or not re.fullmatch("[a-f0-9]{40}", item["source"])
                    or (item["run_id"] is None) != (item["run_attempt"] is None)
                    or (item["run_id"] is not None and (not isinstance(item["run_id"], str)
                        or not re.fullmatch("[1-9][0-9]*", item["run_id"])
                        or type(item["run_attempt"]) is not int or item["run_attempt"] < 1))):
                raise ValueError("Invalid component provenance")
    return path


def inspect(root, value, source, target):
    data, path = inventory(root, value, source, target)
    item = data["packages"][0]
    receipt = json.loads((root / f"nightly-{target}.json").read_bytes())
    if (receipt["profile"] != "nightly-suite" or receipt["channel"] != "nightly"
            or receipt["version"] != value or receipt["revision"] != source or receipt["target"] != target
            or receipt["packages"] != {path.name: {"bytes": item["bytes"], "sha256": item["sha256"]}}):
        raise ValueError("Installer differs from the native build receipt")
    versions_digest = receipt.get("versions_sha256")
    metadata = versions_asset(root, value, source, target, versions_digest)
    print(f"path={path}\nsha256={item['sha256']}\nversions={metadata}\nversions_sha256={versions_digest}")


def inspect_updates(root, value, source, target):
    import fleetworks_nightly_update as update

    _, digest = update.verify_candidate(root, target, value, source, exact=True)
    print(f"path={root}\nsha256={digest}")


def lookup(tag):
    # gh release view also finds unpublished drafts owned by this repository.
    result = subprocess.run(["gh", "release", "view", tag, "--repo", REPO, "--json", "apiUrl", "--jq", ".apiUrl"],
                            capture_output=True, text=True)
    if result.returncode:
        if "release not found" in result.stderr.lower():
            return None
        raise ValueError("Cannot establish existing release identity")
    url = result.stdout.strip()
    if not re.fullmatch(rf"https://api.github.com/repos/{REPO}/releases/[0-9]+", url):
        raise ValueError("Unexpected release API URL")
    return url


def verify_tag(tag, source, *, optional):
    ref = subprocess.run(["gh", "api", f"repos/{REPO}/git/ref/tags/{tag}"], text=True, capture_output=True)
    if ref.returncode:
        if optional and "HTTP 404" in ref.stderr:
            return
        raise ValueError("Cannot establish release tag identity")
    obj = json.loads(ref.stdout)["object"]
    if obj["type"] != "commit" or obj["sha"] != source:
        raise ValueError("Tag points to a different revision")


def check_release(url, tag, source, expected):
    info = json.loads(subprocess.check_output(["gh", "api", url]))
    if (info["tag_name"] != tag or info["target_commitish"] != source or not info["prerelease"]
            or type(info["draft"]) is not bool):
        raise ValueError("Release does not match the Nightly build")
    missing = expected.copy()
    for asset in info["assets"]:
        if (asset.get("state") != "uploaded"
                or missing.pop(asset["name"], None) != (asset["size"], asset.get("digest"))):
            raise ValueError("Unexpected asset or mismatched release bytes")
    if missing and not info["draft"]:
        raise ValueError("Incomplete published release")
    return info["draft"], missing


def verify_published_updates(root, approved_review):
    """Confirm all immutable update assets are published before catalog promotion."""
    import fleetworks_nightly_update as update

    packages = {item["signature"]: item for item in update.approved_rows(root, approved_review)}
    plan, digest = update.checked_json(root / update.REVIEW)
    if digest != approved_review:
        raise ValueError("Nightly update plan changed")
    version, source = plan["version"], plan["revision"]
    tags = []
    for target, receipt in sorted(plan["receipts"].items()):
        tag = update.release_tag(target, version)
        name = update.receipt_name(target)
        expected = {name: ((root / name).stat().st_size, "sha256:" + receipt)}
        for product in update.PRODUCTS:
            name = update.archive_name(product, target, version)
            item = packages[name]
            expected[name] = (item["bytes"], "sha256:" + item["sha256"])
        url = lookup(tag)
        if url is None or check_release(url, tag, source, expected) != (False, {}):
            raise ValueError(f"Missing or incomplete public Nightly update release for {target}")
        verify_tag(tag, source, optional=False)
        tags.append(tag)
    return tags


def publish(root, value, source, target, digest, versions_digest):
    if (os.environ.get("GITHUB_REPOSITORY") != REPO or os.environ.get("GITHUB_EVENT_NAME") != "push"
            or os.environ.get("GITHUB_REF") != "refs/heads/nightly" or os.environ.get("GITHUB_SHA") != source
            or subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip() != source
            or value != version(Path("version.txt").read_text().strip(), os.environ["GITHUB_RUN_NUMBER"], source)):
        raise ValueError("Expected a verified Nightly branch build")
    data, path = inventory(root, value, source, target)
    metadata = versions_asset(root, value, source, target, versions_digest)
    if set(root.iterdir()) != {path, metadata} or data["packages"][0]["sha256"] != digest:
        raise ValueError("Downloaded installer differs from the selected build")

    tag = f"venture-platform-{target}-v{value}"
    raw = (json.dumps(data, indent=2) + "\n").encode()
    expected = {path.name: (path.stat().st_size, "sha256:" + digest),
                "suite.json": (len(raw), "sha256:" + hashlib.sha256(raw).hexdigest()),
                metadata.name: (metadata.stat().st_size, "sha256:" + versions_digest)}
    verify_tag(tag, source, optional=True)
    url = lookup(tag)
    if url is None:
        install = ("Open the DMG and copy Venture to Applications. Apple has not notarized this preview."
                   if path.suffix == ".dmg" else
                   "Run the downloaded installer with python3. The graphical installer requires Tk.")
        notes = f"""{install}

Open Venture to install BBK and Fleetworks Vigil from the bundled archives.
BBK works offline. Vigil needs a registered Embedded workstation to collect activity.
Embedded and the matching Assistant pack are included. Start the companion explicitly from Workstation Settings.
Use suite.json to check the SHA-256 digest of this download.
See versions.json for separate product, build-input and installer versions.
"""
        subprocess.run(["gh", "release", "create", tag, "--repo", REPO, "--target", source, "--draft",
                        "--prerelease", "--title", f"Venture Nightly {os.environ['GITHUB_RUN_NUMBER']} · {target}",
                        "--notes", notes], check=True)
        url = lookup(tag)
        if not url:
            raise ValueError("New draft unavailable")

    draft, missing = check_release(url, tag, source, expected)
    if draft:
        if missing:
            with tempfile.TemporaryDirectory() as tmp:
                catalog = Path(tmp) / "suite.json"
                catalog.write_bytes(raw)
                subprocess.run(["gh", "release", "upload", tag, "--repo", REPO,
                                *[p for p in (catalog, path, metadata) if p.name in missing]], check=True)
            if check_release(url, tag, source, expected) != (True, {}):
                raise ValueError("Incomplete or changed draft")
        verify_tag(tag, source, optional=True)
        subprocess.run(["gh", "api", "--silent", "-X", "PATCH", url, "-F", "draft=false",
                        "-F", "prerelease=true", "-f", "make_latest=false"], check=True)
        if check_release(url, tag, source, expected) != (False, {}):
            raise ValueError("Prerelease publication failed")
    verify_tag(tag, source, optional=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("version", "inspect", "inspect-updates", "publish",
                                            "verify-published-updates"))
    parser.add_argument("directory", nargs="?", type=Path)
    parser.add_argument("--approved-review")
    args = parser.parse_args()
    if args.command == "verify-published-updates":
        if args.directory is None or args.approved_review is None:
            parser.error("Release verification requires a prepared directory and --approved-review")
        for tag in verify_published_updates(args.directory, args.approved_review):
            print(tag)
        raise SystemExit(0)
    if args.approved_review is not None:
        parser.error("--approved-review applies only to verify-published-updates")
    sha = os.environ["SOURCE"]
    build = version(Path("version.txt").read_text().strip(), os.environ["GITHUB_RUN_NUMBER"], sha)
    if args.command == "version":
        print(build)
    elif args.directory is None:
        parser.error("An installer directory is required")
    elif args.command == "inspect":
        inspect(args.directory, build, sha, os.environ["TARGET"])
    elif args.command == "inspect-updates":
        inspect_updates(args.directory, build, sha, os.environ["TARGET"])
    else:
        publish(args.directory, build, sha, os.environ["TARGET"], os.environ["INSTALLER_SHA256"],
                os.environ["VERSIONS_SHA256"])
