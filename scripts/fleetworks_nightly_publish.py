"""Publish a self-contained Venture preview separately from stable metadata."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

REPO = "xxxcess/argos-osint"
TARGETS = {
    "aarch64-apple-darwin": "dmg",
    "x86_64-apple-darwin": "dmg",
    "x86_64-unknown-linux-gnu": "run",
}


def version(base, number, source):
    if not (re.fullmatch(r"\d+\.\d+\.\d+", base)
            and re.fullmatch("[1-9][0-9]*", number)
            and re.fullmatch("[a-f0-9]{40}", source)):
        raise ValueError("Invalid build identity")
    major, minor, patch = base.split(".")
    return f"{major}.{minor}.{int(patch) + 1}-nightly.{number}.g{source}"


def inventory(root, value, source):
    packages, files = [], []
    for target, suffix in TARGETS.items():
        name = f"Venture-{value}-{target}.{suffix}"
        path = root / f"venture-installer-{target}" / name
        if not path.is_file() or path.is_symlink() or not path.stat().st_size:
            raise ValueError(f"Missing {name}")
        with path.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        packages.append(dict(target=target, name=name, bytes=path.stat().st_size, sha256=digest))
        files.append(path)
    return dict(format=1, channel="nightly", version=value, revision=source, packages=packages), files


def publish(root, value, source):
    if (os.environ.get("GITHUB_REPOSITORY") != REPO or os.environ.get("GITHUB_EVENT_NAME") != "push"
            or os.environ.get("GITHUB_REF") != "refs/heads/nightly" or os.environ.get("GITHUB_SHA") != source
            or subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip() != source):
        raise ValueError("Expected a verified Nightly branch build")
    data, files = inventory(root, value, source)
    catalog = root / "suite.json"
    catalog.write_text(json.dumps(data, indent=2) + "\n")
    tag = "venture-suite-v" + value
    notes = """Open Venture → Applications to install BBK and Fleetworks Vigil from the bundled archives.
BBK works offline. Vigil needs a registered Embedded workstation to collect activity.
This preview does not include Embedded or Assistant. Keep your existing workstation for those services.

macOS: open the DMG and copy the app to Applications. Apple has not notarized this preview.
Linux x86_64: run the downloaded installer with python3. The graphical installer requires Tk.
Use suite.json to check the SHA-256 digest of the selected download.
"""
    cli = ["gh", "release"]
    subprocess.run([*cli, "create", tag, "--repo", REPO, "--target", source, "--draft", "--prerelease",
                    "--title", "Venture Nightly " + os.environ["GITHUB_RUN_NUMBER"],
                    "--notes", notes, *files, catalog], check=True)
    # The CLI's formatted assets may omit digests. Read the Releases API directly.
    api = subprocess.check_output(
        [*cli, "view", tag, "--repo", REPO, "--json", "apiUrl", "--jq", ".apiUrl"],
        text=True).strip()
    if not re.fullmatch(rf"https://api.github.com/repos/{REPO}/releases/[0-9]+", api):
        raise ValueError("Unexpected release API URL")
    draft = json.loads(subprocess.check_output(["gh", "api", api]))
    expected = {p["name"]: "sha256:" + p["sha256"] for p in data["packages"]}
    expected[catalog.name] = "sha256:" + hashlib.sha256(catalog.read_bytes()).hexdigest()
    if (not draft["draft"] or not draft["prerelease"] or draft["target_commitish"] != source
            or draft["tag_name"] != tag or len(draft["assets"]) != len(expected)
            or {a["name"]: a.get("digest") for a in draft["assets"]} != expected):
        raise ValueError("Draft identity or uploaded bytes differ")
    subprocess.run(["gh", "api", "--silent", "-X", "PATCH", api, "-F", "draft=false",
                    "-F", "prerelease=true", "-f", "make_latest=false"], check=True)


if __name__ == "__main__":
    sha = os.environ["SOURCE"]
    build = version(Path("version.txt").read_text().strip(), os.environ["GITHUB_RUN_NUMBER"], sha)
    if sys.argv[1] == "version":
        print(build)
    else:
        publish(Path(sys.argv[1]), build, sha)
