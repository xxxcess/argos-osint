#!/usr/bin/env python3
"""Build and open Fleetworks and its Embedded companion on macOS."""

import argparse
from contextlib import contextmanager, nullcontext
import ctypes
import fcntl
import json
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode
from zipfile import BadZipFile, ZipFile

sys.dont_write_bytecode = True
from fleetworks_preview_profile import default_quick_start_profile

SCRIPT_CHECKOUT = Path(__file__).resolve().parents[1]


def git_path(directory, option):
    value = subprocess.check_output(
        ["git", "-C", str(directory), "rev-parse", option],
        text=True, timeout=15,
    ).strip()
    return (directory / value).resolve()


def source_checkouts():
    parser = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    parser.add_argument("--source-dir", type=Path)
    selection, _ = parser.parse_known_args()
    try:
        common_dir = git_path(SCRIPT_CHECKOUT, "--git-common-dir")
        repository = common_dir.parent
        checkout = selection.source_dir.expanduser().resolve() if selection.source_dir else SCRIPT_CHECKOUT
        if git_path(checkout, "--show-toplevel") != checkout:
            parser.error("Select the root of a Fleetworks checkout")
        if git_path(checkout, "--git-common-dir") != common_dir:
            parser.error("--source-dir must be a worktree of this Fleetworks repository")
    except (OSError, subprocess.SubprocessError) as error:
        parser.error(f"could not select the Fleetworks checkout: {error}")
    if not all((checkout / "scripts" / helper).is_file()
               for helper in ("fleetworks_candidate.py", "fleetworks_qa_pack.py")):
        parser.error("The checkout is missing the Fleetworks packaging helpers")
    return checkout, repository


ROOT, REPOSITORY = source_checkouts()
sys.path.insert(0, str(ROOT / "scripts"))
import fleetworks_candidate as native
import fleetworks_qa_pack as qa

REPO = "xxxcess/argos-osint"
NIGHTLY = "nightly"
BUILD_SOURCE_REF = "refs/fleetworks/quick-start/source"
DEFAULT_PROFILE = default_quick_start_profile(REPOSITORY)
APP_ARTIFACT_FAMILIES = {
    "debug": ("Fleetworks-macOS-Desktop-App-debug",),
    "release": ("Fleetworks-macOS-Desktop-App-release", "Fleetworks-macOS-Desktop-App"),
}
COMPANION = "Contents/MacOS/argos-api-host"
DESKTOP = "Contents/MacOS/fleetworks-desktop"
SOURCE_WORKFLOW = "Fleetworks quick start (source)"
DESKTOP_WORKFLOW = "Fleetworks quick start (hosted companion)"
MANIFEST_LIMIT = 1024**2
QUICK_START_REQUEST_LIMIT = 16 * 1024
QUICK_START_POLL_SECONDS = 0.2
BUILD_TERMINATION_GRACE_SECONDS = 5
MANUAL_EMBEDDED_START_SECONDS = 120
INBOX_PACK_FAMILY = "Fleetworks-Inbox-QA-Pack"
INBOX_SYNC_CANDIDATES_PER_SEARCH = 4
NON_APP_DIRECTORIES = (".agents/", ".opencode/", ".planning/", "docs/")
CI_ROUTING_INPUTS = {
    ".gitignore",
    "README.md",
    "apps/fleetworks-desktop/README.md",
    "deploy/inbox-qa.md",
    ".github/scripts/fleetworks_ci.py",
    ".github/scripts/test_fleetworks_ci.py",
    ".github/workflows/fleetworks.yml",
    ".github/workflows/fleetworks-inbox-qa-smoke.yml",
    ".github/workflows/fleetworks-native-linux-route.yml",
    "scripts/fleetworks_network_smoke.py",
    "scripts/fleetworks_preview_profile.py",
    "scripts/fleetworks_qa_ipc_observer.py",
    "scripts/fleetworks_qa_linux_gui.py",
    "scripts/fleetworks_qa_smoke.py",
    "scripts/fleetworks_quick_start.py",
    "scripts/fleetworks_reset_local_data.py",
    "scripts/fleetworks_workstation_bench.py",
    "scripts/test_fleetworks_network_smoke.py",
    "scripts/test_fleetworks_qa_linux_gui.py",
    "scripts/test_fleetworks_quick_start.py",
    "scripts/test_fleetworks_workstation_bench.py",
}
QUIT_APP = r"""
use framework "AppKit"
on run arguments
    set targetPid to item 1 of arguments as integer
    set targetApp to current application's NSRunningApplication's runningApplicationWithProcessIdentifier:targetPid
    if targetApp is missing value then return
    set targetBundle to targetApp's bundleURL()
    if targetBundle is missing value then error "The process is no longer the selected Fleetworks app"
    if (targetBundle's |path|() as text) is not item 2 of arguments then
        error "The process is no longer the selected Fleetworks app"
    end if
    if not (targetApp's terminate() as boolean) then error "Fleetworks did not accept the quit request"
end run
"""


def require(condition, message):
    if not condition:
        raise ValueError(message)


def command(*args, quiet=False):
    stderr = subprocess.DEVNULL if quiet else None
    return subprocess.check_output(args, cwd=ROOT, text=True, timeout=60, stderr=stderr).strip()


def gh_json(endpoint):
    return json.loads(command("gh", "api", f"repos/{REPO}/{endpoint}"))


def pull_request_number(value):
    if not re.fullmatch(r"[1-9][0-9]{0,9}", value):
        raise argparse.ArgumentTypeError("Enter a positive PR number")
    return int(value)


def commit_sha(value):
    if not re.fullmatch(r"[0-9a-fA-F]{7,40}", value):
        raise argparse.ArgumentTypeError("Enter a Git commit SHA (7–40 hex digits)")
    return value.lower()


def open_nightly_pull_requests():
    try:
        listings = command(
            "gh", "api", "--paginate", f"repos/{REPO}/pulls?state=open&base={NIGHTLY}&per_page=100",
            "--jq", ".[] | {number,title}",
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise ValueError("Could not list open Nightly PRs. Check GitHub CLI access with gh auth status") from error
    return [json.loads(line) for line in listings.splitlines()]


def prompt_source():
    while True:
        try:
            value = input("Build source [nightly] (Enter, 'pr' for the list, PR number, or commit SHA): ").strip()
        except EOFError:
            return NIGHTLY
        if not value or value.lower() == NIGHTLY:
            return NIGHTLY
        if value.lower() == "pr":
            pulls = open_nightly_pull_requests()
            if not pulls:
                print("There are no open PRs targeting nightly.")
                continue
            numbers = {pull["number"] for pull in pulls}
            for pull in pulls:
                title = "".join(char if char.isprintable() else " " for char in pull["title"])
                print(f'  #{pull["number"]}  {title}')
            while True:
                try:
                    value = input("Enter an open PR number, or press Enter for nightly: ").strip()
                except EOFError:
                    return NIGHTLY
                if not value:
                    return NIGHTLY
                try:
                    number = pull_request_number(value.removeprefix("#"))
                except argparse.ArgumentTypeError:
                    number = None
                if number in numbers:
                    return f"#{number}"
                print("Select a PR number from the list.")
        try:
            return f'#{pull_request_number(value.removeprefix("#"))}'
        except argparse.ArgumentTypeError:
            pass
        try:
            return commit_sha(value)
        except argparse.ArgumentTypeError as error:
            print(error)


def git_at(checkout, *args, env=None):
    return subprocess.check_output(["git", "-C", str(checkout), *args],
                                   text=True, timeout=180, env=env).strip()


def fetch_build_revision(shared, ref, *, remote="origin"):
    git_at(shared, "fetch", "--no-tags", "--no-write-fetch-head",
           remote, f"+{ref}:{BUILD_SOURCE_REF}")
    return git_at(shared, "rev-parse", "--verify", f"{BUILD_SOURCE_REF}^{{commit}}")


def is_upstream_branch(branch):
    return (branch["repo"] or {}).get("full_name", "").lower() == REPO.lower()


def has_open_nightly_parent(branch):
    owner, _ = REPO.split("/", 1)
    query = urlencode({"state": "open", "base": NIGHTLY, "head": f"{owner}:{branch}"})
    return any(
        parent["state"] == "open"
        and parent["base"]["ref"] == NIGHTLY and is_upstream_branch(parent["base"])
        and parent["head"]["ref"] == branch and is_upstream_branch(parent["head"])
        for parent in gh_json(f"pulls?{query}")
    )


def build_revision(shared, source):
    if source == NIGHTLY:
        return fetch_build_revision(shared, f"refs/heads/{NIGHTLY}")
    if source.startswith("#"):
        number = pull_request_number(source[1:])
        pull = gh_json(f"pulls/{number}")
        require(pull["number"] == number and pull["state"] == "open" and is_upstream_branch(pull["base"]),
                f"PR #{number} must be open and target a branch in {REPO}")
        base = pull["base"]["ref"]
        require(base == NIGHTLY or has_open_nightly_parent(base),
                f"PR #{number} must target {REPO}:{NIGHTLY} or the head branch of an open PR targeting {NIGHTLY}")
        expected = pull["head"]["sha"]
        require(re.fullmatch(r"[0-9a-f]{40}", expected), f"PR #{number} has no valid head commit")
        revision = fetch_build_revision(shared, f"refs/pull/{number}/head", remote=f"https://github.com/{REPO}.git")
        require(revision == expected, f"PR #{number} changed while fetching. Run Quick Start again")
        return revision
    sha = commit_sha(source)
    try:
        return git_at(shared, "rev-parse", "--verify", "--quiet", f"{sha}^{{commit}}")
    except subprocess.CalledProcessError:
        require(len(sha) == 40, "Commit abbreviation is unknown or ambiguous. Supply the full SHA")
        try:
            revision = fetch_build_revision(shared, sha)
        except subprocess.CalledProcessError as fetch_error:
            raise ValueError(f"Commit {sha} is unavailable from origin") from fetch_error
        require(revision == sha, "The fetched commit did not match the requested SHA")
        return revision


def remove_missing_build_worktree(shared, checkout):
    worktrees = git_path(shared, "--git-common-dir") / "worktrees"
    registered = []
    # The back-pointer identifies the exact path even when another worktree has
    # the same basename. Git 2.30 has no NUL-delimited worktree listing.
    for gitdir in worktrees.glob("*/gitdir"):
        if not gitdir.is_file():
            continue
        target = Path(os.fsdecode(gitdir.read_bytes().removesuffix(b"\n")))
        if not target.is_absolute():
            target = (gitdir.parent / target).resolve()
        if target == checkout / ".git":
            registered.append(gitdir.parent)
    if not registered:
        return
    require(len(registered) == 1, "Multiple Git worktrees are registered at the Quick Start path")
    admin = registered[0]
    require(not os.path.lexists(admin / "locked"), "The missing Quick Start worktree is locked")
    require(git_at(shared, "--git-dir", str(admin), "rev-parse", "--abbrev-ref", "HEAD") == "HEAD",
            "The missing Quick Start worktree is attached to a branch")
    index = admin / "index"
    require(index.is_file() and not index.is_symlink() and not os.path.lexists(admin / "index.lock"),
            "The missing Quick Start worktree needs an intact saved Git index")
    try:
        git_at(shared, "--git-dir", str(admin), "diff-index", "--cached", "--quiet", "--no-ext-diff",
               "--ignore-submodules=none", "HEAD", "--", env={**os.environ, "GIT_INDEX_FILE": str(index)})
    except subprocess.CalledProcessError as error:
        if error.returncode == 1:
            raise ValueError("The missing Quick Start worktree has staged changes") from error
        raise ValueError("Could not verify the missing Quick Start worktree's saved Git index") from error
    require(not os.path.lexists(checkout) and checkout.resolve() == checkout,
            "The Quick Start worktree path changed while recovering its registration")
    git_at(shared, "worktree", "remove", "--", str(checkout))


def checkout_build_source(shared, source):
    revision = build_revision(shared, source)
    require(re.fullmatch(r"[0-9a-f]{40}", revision), "Build source must resolve to an exact Git commit")
    checkout = shared / ".agent-scratch" / "worktrees" / "quick-start-source"
    require(not checkout.is_symlink() and checkout.resolve() == checkout,
            "The Quick Start worktree must have a regular path inside this repository")
    if checkout.exists():
        require(git_path(checkout, "--show-toplevel") == checkout
                and git_path(checkout, "--git-common-dir") == git_path(shared, "--git-common-dir")
                and git_at(checkout, "rev-parse", "--abbrev-ref", "HEAD") == "HEAD",
                "The Quick Start worktree must be a detached worktree of this repository")
        require_clean_build_source(checkout)
        if git_at(checkout, "rev-parse", "HEAD") != revision:
            git_at(checkout, "switch", "--detach", revision)
    else:
        checkout.parent.mkdir(parents=True, exist_ok=True)
        remove_missing_build_worktree(shared, checkout)
        git_at(shared, "worktree", "add", "--detach", str(checkout), revision)
    require_clean_build_source(checkout)
    print(f"Building {source} at {revision} in {checkout}", flush=True)
    return checkout


def require_clean_build_source(checkout):
    require(not git_at(checkout, "status", "--porcelain", "--untracked-files=normal"),
            "The Quick Start worktree has local changes. Use --source-dir to build those changes")


def build_inputs_match(revision, *, local_desktop=False, checkout_revision=None):
    require(re.fullmatch(r"[0-9a-f]{40}", revision), "A full source revision is required")
    if checkout_revision is None:
        paths = command("git", "diff", "--name-only", "--no-renames", revision, "--", quiet=True).splitlines()
        paths += command("git", "ls-files", "--others", "--exclude-standard").splitlines()
    else:
        require(re.fullmatch(r"[0-9a-f]{40}", checkout_revision), "A full checkout revision is required")
        paths = command("git", "diff", "--name-only", "--no-renames", revision, checkout_revision, "--",
                        quiet=True).splitlines()
    if local_desktop:
        paths = [path for path in paths if not path.startswith("apps/fleetworks-desktop/")]
    return all(path.startswith(NON_APP_DIRECTORIES) or path in CI_ROUTING_INPUTS for path in paths)


def artifact_metadata(identity, target, families, *, require_success=True):
    require(identity > 0, "An Actions artifact ID must be a positive integer")
    artifact = gh_json(f"actions/artifacts/{identity}")
    require(artifact["id"] == identity and not artifact["expired"],
            "The selected Actions artifact is unavailable or expired")
    run_info = artifact["workflow_run"]
    run = gh_json(f"actions/runs/{run_info['id']}")
    require(run_info["head_repository_id"] == run_info["repository_id"]
            and run["path"] == ".github/workflows/fleetworks.yml"
            and run["id"] == run_info["id"] and run["status"] == "completed"
            and run["head_sha"] == run_info["head_sha"],
            "Select an artifact from a completed Fleetworks run in the upstream repository")
    require(not require_success or run["conclusion"] == "success",
            "Select an artifact from a successful Fleetworks run in the upstream repository")
    family_pattern = "|".join(re.escape(family) for family in families)
    suffix = f"-{target}-{run['head_sha']}-{run['id']}."
    match = re.fullmatch(f"(?:{family_pattern})" + re.escape(suffix) + r"([1-9][0-9]*)", artifact["name"])
    require(match is not None and int(match[1]) <= run["run_attempt"],
            "The artifact does not match the current Mac architecture and Fleetworks run")
    require(re.fullmatch(r"sha256:[0-9a-f]{64}", artifact.get("digest") or ""),
            "GitHub did not provide the artifact SHA-256")
    return artifact, run, match[1]


@contextmanager
def download_artifact(artifact, destination, limit):
    require(0 < artifact["size_in_bytes"] <= limit, "The Actions artifact exceeds its size limit")
    reserve_space(destination, artifact["size_in_bytes"])
    archive = destination / "actions.zip"
    try:
        with archive.open("xb") as output:
            subprocess.run(["gh", "api", f"repos/{REPO}/actions/artifacts/{artifact['id']}/zip"],
                           cwd=ROOT, stdout=output, check=True, timeout=300)
        require(archive.stat().st_size == artifact["size_in_bytes"]
                and native.sha256(archive) == artifact["digest"].removeprefix("sha256:"),
                "The downloaded Actions artifact did not match GitHub's SHA-256")
        with ZipFile(archive) as zipped:
            yield zipped
    finally:
        archive.unlink(missing_ok=True)


def reserve_space(directory, size):
    require(shutil.disk_usage(directory).free >= size + 256 * 1024**2,
            "There is insufficient free space for this step and the 256 MiB disk reserve")


def read_json_member(zipped, filename, limit=MANIFEST_LIMIT):
    require(zipped.getinfo(filename).file_size <= limit, f"{filename} exceeds its size limit")
    return json.loads(zipped.read(filename))


def copy_member(zipped, name, destination, limit):
    entry = zipped.getinfo(name)
    require(0 < entry.file_size <= limit and not entry.is_dir(), f"Invalid archive file {name}")
    reserve_space(destination.parent, entry.file_size)
    try:
        with zipped.open(entry) as source, destination.open("xb") as output:
            shutil.copyfileobj(source, output, length=1024**2)
    except BaseException:
        destination.unlink(missing_ok=True)
        raise


def check_bundle(app, manifest, target, *, profile=None, checkout_pin=True):
    require(app.is_dir() and not app.is_symlink(), "A regular macOS app bundle is required")
    rune_revision = manifest.get("rune_revision", "")
    require(manifest["format"] in native.SUPPORTED_NATIVE_FORMATS
            and manifest["target"] == target and manifest["profile"] in APP_ARTIFACT_FAMILIES
            and (profile is None or manifest["profile"] == profile)
            and re.fullmatch(r"[0-9a-f]{40}", rune_revision),
            "The app does not match the host target and selected build profile")
    if checkout_pin:
        require(rune_revision == native.locked_rune_revision(),
                "The app does not match the workspace Rune pin")
    require(manifest.get("companion", {}).get("relative_path") == COMPANION,
            "A full app bundle with the Embedded companion is required")
    embedded = app / "Contents" / "Resources" / "fleetworks-manifest.json"
    require(read_receipt(embedded) == manifest,
            "The app's embedded manifest does not match its receipt")
    hashes = manifest["files"]
    require({DESKTOP, COMPANION, "Contents/Info.plist"}.issubset(hashes), "The app file list is incomplete")
    require(manifest["companion"]["sha256"] == hashes[COMPANION],
            "The Embedded companion digest does not match its receipt")
    require(all(os.access(app / binary, os.X_OK) for binary in (DESKTOP, COMPANION)),
            "The desktop and companion must be executable")
    files = set()
    for path in app.rglob("*"):
        require(not path.is_symlink() and (path.is_dir() or path.is_file()),
                "The app bundle contains an unexpected file type")
        if path.is_file():
            files.add(path.relative_to(app).as_posix())
    require(files == set(hashes) | {embedded.relative_to(app).as_posix()},
            "The app contains files outside its manifest")
    sizes = {}
    for name in hashes:
        relative = PurePosixPath(name)
        require(not relative.is_absolute() and ".." not in relative.parts, "Unsafe app file path")
        path = app.joinpath(*relative.parts)
        require(path.is_file() and not path.is_symlink() and path.resolve().is_relative_to(app),
                f"The app file {name} does not match its manifest")
        sizes[name] = path.stat().st_size
    require("actor_catalog" in manifest["default_datasets"]["datasets"], "The app is missing its bundled actor catalog")
    native._verify_bundled_datasets(manifest, "Contents/Resources", sizes)
    pack = native._verified_inbox_pack_metadata(manifest, target, sizes)
    # Cached and staged apps need the same worker and model checks as archives.
    # Reuse verified component hashes so the model is read from disk only once.
    verified = {}
    if pack is not None:
        root = pack["relative_path"]
        data = qa.verify_directory(app / root, target, pack["manifest_sha256"])
        require(qa.model_for_pack(data) == native.INBOX_PACK_MODEL,
                "The app does not contain the pinned Assistant model")
        verified = {f"{root}/{name}": digest for name, digest in data["files"].items()}
        verified[f"{root}/{qa.MANIFEST}"] = pack["manifest_sha256"]
    for name, digest in hashes.items():
        actual = verified[name] if name in verified else native.sha256(app / name)
        require(actual == digest, f"The app file {name} does not match its manifest")


def read_receipt(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_uid == os.getuid()
            and path.stat().st_size <= MANIFEST_LIMIT,
            f"A bounded app receipt owned by the current user is required at {path}")
    with path.open("rb") as source:
        data = source.read(MANIFEST_LIMIT + 1)
    require(len(data) <= MANIFEST_LIMIT, "App receipt exceeds its size limit")
    value = json.loads(data)
    require(isinstance(value, dict), "Invalid app receipt")
    return value


def require_private_quick_start_file(handle):
    metadata = os.fstat(handle.fileno())
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_uid == os.getuid()
            and stat.S_IMODE(metadata.st_mode) == 0o600 and metadata.st_nlink == 1,
            "Quick Start coordination requires private regular files")


@contextmanager
def quick_start_lock_file(path):
    descriptor = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    with os.fdopen(descriptor, "r+b") as handle:
        require_private_quick_start_file(handle)
        yield handle


def try_quick_start_lock(handle):
    try:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    return True


class QuickStartSuperseded(Exception):
    """A newer Quick Start run was selected for the active profile."""


class QuickStartRun:
    def __init__(self, work, mutex, managed, state_path, profile):
        self.work = work
        self.mutex = mutex
        self.managed = managed
        self.state_path = state_path
        self.profile = str(profile)
        self.request = secrets.token_hex(16)

    @contextmanager
    def coordinate(self):
        fcntl.flock(self.mutex, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(self.mutex, fcntl.LOCK_UN)

    def read_state(self):
        try:
            descriptor = os.open(self.state_path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        except FileNotFoundError:
            return None
        with os.fdopen(descriptor, "rb") as handle:
            require_private_quick_start_file(handle)
            data = handle.read(QUICK_START_REQUEST_LIMIT + 1)
        if len(data) > QUICK_START_REQUEST_LIMIT:
            return None
        try:
            state = json.loads(data)
        except (UnicodeDecodeError, ValueError):
            return None
        if (isinstance(state, dict) and state.get("version") == 1
                and state.get("phase") in ("preparing", "publishing")
                and all(isinstance(state.get(key), str) and state[key]
                        for key in ("owner", "latest", "profile"))):
            return state
        return None

    def write_state(self, state):
        with tempfile.NamedTemporaryFile(mode="w", dir=self.state_path.parent, delete=False) as handle:
            temporary = Path(handle.name)
            try:
                json.dump(state, handle)
                handle.close()
                os.replace(temporary, self.state_path)
            finally:
                temporary.unlink(missing_ok=True)

    def acquire(self):
        waiting = False
        while True:
            with self.coordinate():
                state = self.read_state() if waiting else None
                if waiting and (state is None or state["latest"] != self.request):
                    raise QuickStartSuperseded
                if try_quick_start_lock(self.work):
                    require(try_quick_start_lock(self.managed),
                            "Quick Start could not claim its build owner lock")
                    self.write_state({"version": 1, "owner": self.request, "latest": self.request,
                                      "profile": self.profile, "phase": "preparing"})
                    return
                if try_quick_start_lock(self.managed):
                    fcntl.flock(self.managed, fcntl.LOCK_UN)
                    raise ValueError("A Quick Start without restart support is already running for this checkout family")
                if not waiting:
                    state = self.read_state()
                    require(state is not None, "Quick Start is busy and its active request could not be verified")
                    require(state["profile"] == self.profile,
                            "Quick Start is already running for a different profile in this checkout family")
                    state["latest"] = self.request
                    self.write_state(state)
                    waiting = True
                    print("Waiting for the earlier Quick Start to release this checkout family.", flush=True)
            time.sleep(QUICK_START_POLL_SECONDS)

    def current_state(self):
        state = self.read_state()
        require(state is not None and state["owner"] == self.request and state["profile"] == self.profile,
                "Quick Start lost its active build ownership")
        if state["phase"] == "preparing" and state["latest"] != self.request:
            raise QuickStartSuperseded
        return state

    def check_current(self):
        with self.coordinate():
            self.current_state()

    def begin_publication(self):
        with self.coordinate():
            state = self.current_state()
            if state["phase"] == "preparing":
                state["phase"] = "publishing"
                self.write_state(state)

    def build(self, command, *, cwd, env, stdout, timeout=None):
        self.check_current()
        process = subprocess.Popen(command, cwd=cwd, env=env, stdout=stdout, start_new_session=True,
                                   pass_fds=(self.work.fileno(),))
        deadline = None if timeout is None else time.monotonic() + timeout
        try:
            while True:
                self.check_current()
                leader, children = build_group_activity(process.pid)
                if not leader:
                    require(not children, "The build exited while its child processes were still running")
                    status = process.wait()
                    break
                if deadline is not None and time.monotonic() >= deadline:
                    raise subprocess.TimeoutExpired(command, timeout)
                time.sleep(QUICK_START_POLL_SECONDS)
        except BaseException:
            drain_build_group(process)
            raise
        self.check_current()
        return status


def build_group_activity(leader):
    output = subprocess.check_output(["/bin/ps", "-axo", "pid=,pgid=,stat="], text=True, timeout=10)
    members = [pid for pid, group, status in (line.split() for line in output.splitlines() if line.strip())
               if group == str(leader) and not status.startswith("Z")]
    return str(leader) in members, any(pid != str(leader) for pid in members)


def drain_build_group(process):
    def send_signal(value):
        try:
            os.killpg(process.pid, value)
        except ProcessLookupError:
            pass

    # Reserve our child's group ID until the entire group is done.
    if process.returncode is not None:
        return
    deadline = time.monotonic() + BUILD_TERMINATION_GRACE_SECONDS
    sent_term = False
    warned = False
    while True:
        try:
            if not sent_term:
                send_signal(signal.SIGTERM)
                sent_term = True
            if deadline is not None and time.monotonic() >= deadline:
                send_signal(signal.SIGKILL)
                deadline = None
            if not any(build_group_activity(process.pid)):
                break
        except (OSError, ValueError, subprocess.SubprocessError):
            if not warned:
                warned = True
                try:
                    print("Waiting to verify that the canceled build’s processes have exited.",
                          file=sys.stderr, flush=True)
                except (OSError, ValueError):
                    pass
        except KeyboardInterrupt:
            if deadline is not None:
                deadline = 0
        try:
            time.sleep(QUICK_START_POLL_SECONDS)
        except KeyboardInterrupt:
            if deadline is not None:
                deadline = 0
    process.wait()


@contextmanager
def quick_start_lock(shared, profile):
    scratch = shared / ".agent-scratch"
    scratch.mkdir(exist_ok=True)
    metadata = scratch.lstat()
    require(stat.S_ISDIR(metadata.st_mode) and metadata.st_uid == os.getuid()
            and not metadata.st_mode & 0o022,
            "Quick Start needs a scratch directory writable only by its owner")
    with quick_start_lock_file(scratch / "native-quick-start.lock") as work, \
            quick_start_lock_file(scratch / "native-quick-start-request.lock") as mutex, \
            quick_start_lock_file(scratch / "native-quick-start-managed.lock") as managed:
        run = QuickStartRun(work, mutex, managed, scratch / "native-quick-start-request.json", profile)
        try:
            run.acquire()
            yield run
        finally:
            with run.coordinate():
                fcntl.flock(managed, fcntl.LOCK_UN)
                fcntl.flock(work, fcntl.LOCK_UN)


def cargo_environment(shared):
    environment = os.environ.copy()
    environment.pop("ARGOS_EMBED", None)
    environment["CARGO_TARGET_DIR"] = str(shared / "target")
    return environment


def rebuild_desktop(retained_embedded, info, target, output, shared, profile, run):
    require(shutil.disk_usage(output.parent).free >= 3 * 1024**3,
            "The local desktop rebuild needs 3 GiB of free disk for linking; use the hosted desktop")
    revision, dirty = native.repository_identity()
    toolchain = native.validate_toolchain(info)
    build = native.cargo_native_command(target, profile, implicit_host=True)
    with tempfile.TemporaryFile(mode="w+", encoding="utf-8") as output_messages:
        status = run.build(build, cwd=ROOT, env=cargo_environment(shared), stdout=output_messages, timeout=3600)
        require(status == 0, f"The local desktop build failed (exit {status}). See Cargo's diagnostics above.")
        output_messages.seek(0)
        binary = native.cargo_executable(output_messages.read())
    catalog_size = (ROOT / "datasets" / "argos_actors.csv").stat().st_size
    reserve_space(output.parent, binary.stat().st_size + catalog_size
                  + native.MAX_NATIVE_UNPACKED_BYTES + native.MAX_INBOX_PACK_UNPACKED_BYTES)
    native.package_native(
        output, binary, ROOT / "apps" / "fleetworks-desktop" / "resources",
        version=native.artifact_version(), target=target, revision=revision, profile=profile,
        rune_revision=native.locked_rune_revision(), toolchain=toolchain, dirty=dirty,
        cargo_lock_sha256=native.sha256(ROOT / "Cargo.lock"), retained_embedded=retained_embedded,
        workflow=DESKTOP_WORKFLOW,
    )


def build_source(output, revision, shared, profile, run, *, target, inbox_artifact=None):
    reserve_space(output.parent, native.MAX_NATIVE_UNPACKED_BYTES + native.MAX_INBOX_PACK_UNPACKED_BYTES)
    with tempfile.TemporaryDirectory(prefix=".native-source-pack-", dir=output.parent) as temporary:
        pack, evidence = source_inbox_pack(target, revision, Path(temporary), inbox_artifact)
        status = run.build(
            [sys.executable, "-B", str(ROOT / "scripts" / "fleetworks_candidate.py"),
             "build-native", "--target", "host", "--profile", profile,
             "--with-companion", "--inbox-pack-archive", str(pack), "--inbox-pack-digests", str(evidence),
             "--revision", revision, "--workflow", SOURCE_WORKFLOW,
             "--run-id", f"local-{time.time_ns()}", "--run-attempt", "1", "--output", str(output)],
            cwd=ROOT, env=cargo_environment(shared), stdout=subprocess.DEVNULL,
        )
    if status:
        free_mib = shutil.disk_usage(output.parent).free // 1024**2
        raise ValueError(
            f"The {profile} desktop and companion build failed (exit {status}). "
            f"{free_mib:,} MiB remains on the build volume. See the build diagnostics above."
        )


def existing_app(output):
    app = output / native.NATIVE_APP
    receipt = output / native.NATIVE_MANIFEST
    if not output.exists():
        return app, None
    require(output.is_dir() and output.stat().st_uid == os.getuid(),
            "The app output must be a directory owned by the current user")
    if not (app.exists() or app.is_symlink() or receipt.exists() or receipt.is_symlink()):
        require(not any(output.iterdir()), "Choose an empty output directory or an existing Fleetworks bundle")
        return app, None
    return app, read_receipt(receipt)


def compatible_cached_manifest(output, target, profile):
    _, manifest = existing_app(output)
    if (manifest is not None and manifest.get("dirty") is False
            and "inbox_qa_pack" in manifest
            and manifest.get("format") in native.SUPPORTED_NATIVE_FORMATS
            and manifest.get("target") == target and manifest.get("profile") == profile
            and manifest.get("rune_revision") == native.locked_rune_revision()):
        return manifest
    return None


def validate_installed_output(output, app, current, target):
    if current is not None:
        require({path.name for path in output.iterdir()} == {native.NATIVE_APP, native.NATIVE_MANIFEST},
                "The output contains other files. Select a dedicated directory for the new bundle")
        check_bundle(app, current, target, checkout_pin=False)


def ensure_replaceable(output, app, current, target):
    require(bundle_pid(app) is None, "Close this app and its Embedded companion before replacing the bundle")
    validate_installed_output(output, app, current, target)


def exchange_bundles(staged, output):
    """Swap two complete directory trees without exposing an intermediate state."""
    libc = ctypes.CDLL(None, use_errno=True)
    paths = os.fsencode(staged), os.fsencode(output)
    if sys.platform == "darwin":
        # Darwin <stdio.h> RENAME_SWAP. Both directories are on the same volume.
        status = libc.renamex_np(*paths, 0x00000002)
    elif sys.platform == "linux" and hasattr(libc, "renameat2"):
        # Offline Linux validation uses the equivalent AT_FDCWD / RENAME_EXCHANGE.
        status = libc.renameat2(-100, paths[0], -100, paths[1], 2)
    else:
        raise ValueError("This system cannot atomically exchange Quick Start bundles")
    if status != 0:
        error = ctypes.get_errno()
        raise OSError(error, f"Could not atomically exchange Quick Start bundles: {os.strerror(error)}")


def _directory_bytes(directory):
    # Only count regular files. Keep one directory handle open at a time.
    pending = [directory]
    total = 0
    while pending:
        with os.scandir(pending.pop()) as entries:
            for entry in entries:
                info = entry.stat(follow_symlinks=False)
                if stat.S_ISDIR(info.st_mode):
                    pending.append(entry.path)
                elif stat.S_ISREG(info.st_mode):
                    total += info.st_size
    return total


def backup_bundle(output, backup_dir, target):
    """Create a verified atomic backup of an installed bundle without mutating output or profile state."""
    app, current = existing_app(output)
    require(current is not None, "No installed Fleetworks bundle is available to back up")
    validate_installed_output(output, app, current, target)
    backup_dir = Path(backup_dir)
    require(not backup_dir.is_symlink(), "The backup destination cannot be a symlink")
    backup_dir.parent.mkdir(parents=True, exist_ok=True)
    reserve_space(backup_dir.parent, _directory_bytes(output))
    with tempfile.TemporaryDirectory(prefix=".native-backup-", dir=backup_dir.parent) as temp:
        staged = Path(temp) / "backup"
        shutil.copytree(output, staged, symlinks=False)
        staged_app, staged_manifest = existing_app(staged)
        require(staged_manifest == current, "Backup manifest differed from the installed bundle")
        validate_installed_output(staged, staged_app, staged_manifest, target)
        if backup_dir.exists():
            exchange_bundles(staged, backup_dir)
        else:
            os.replace(staged, backup_dir)
    return current


def restore_bundle(backup_dir, output, target, run, *, profile, restart_profile=None, post_publish_check=None):
    """Restore a previously backed-up bundle atomically while keeping the backup intact."""
    backup_dir = Path(backup_dir)
    backup_app, backup_manifest = existing_app(backup_dir)
    require(backup_manifest is not None, "No verified Fleetworks backup is available to restore")
    validate_installed_output(backup_dir, backup_app, backup_manifest, target)
    output.parent.mkdir(parents=True, exist_ok=True)
    reserve_space(output.parent, _directory_bytes(backup_dir))
    app, current = existing_app(output)
    with tempfile.TemporaryDirectory(prefix=".native-restore-", dir=output.parent) as temp:
        staged = Path(temp) / "restore"
        shutil.copytree(backup_dir, staged, symlinks=False)
        return publish_app(
            staged, output, app, current, target, run,
            profile=profile, revision=backup_manifest.get("revision"),
            restart_profile=restart_profile, post_publish_check=post_publish_check,
        )


def publish_app(staged, output, app, current, target, run, *, profile, revision=None, restart_profile=None,
                post_publish_check=None):
    prepared, manifest = existing_app(staged)
    require(manifest is not None and manifest.get("profile") == profile
            and (revision is None or manifest.get("revision") == revision),
            "The replacement Fleetworks bundle does not match the selected build")
    require("inbox_qa_pack" in manifest,
            "The replacement Embedded bundle must include verified Assistant support")
    validate_installed_output(staged, prepared, manifest, target)
    _, installed = existing_app(output)
    require(installed == current, "The output bundle changed while the candidate was prepared")
    validate_installed_output(output, app, current, target)
    run.begin_publication()
    if restart_profile is not None:
        require_no_other_app(app)
        close_app(app, restart_profile)
    require(bundle_pid(app) is None, "Close this app and its Embedded companion before replacing the bundle")
    # Keep the app and receipt together across process termination. The caller's
    # temporary directory owns the old pair after a successful exchange.
    if output.exists():
        staged.chmod(stat.S_IMODE(output.stat().st_mode))
    if current is None:
        os.replace(staged, output)
    else:
        exchange_bundles(staged, output)
    if post_publish_check is not None:
        try:
            post_publish_check(app)
        except BaseException:
            if current is None:
                shutil.rmtree(output, ignore_errors=True)
            else:
                exchange_bundles(staged, output)
                validate_installed_output(output, app, current, target)
            raise
    return app


def prepare_source(target, output, app, current, shared, profile, profile_dir, run, *, inbox_artifact=None):
    revision, _ = native.repository_identity(root=ROOT)
    with tempfile.TemporaryDirectory(prefix=".native-quick-start-", dir=output.parent) as temp:
        staged = Path(temp) / "bundle"
        build_source(staged, revision, shared, profile, run, target=target, inbox_artifact=inbox_artifact)
        native.repository_identity(root=ROOT, revision=revision)
        return publish_app(staged, output, app, current, target, run,
                           profile=profile, revision=revision, restart_profile=profile_dir)


def prepare_artifact(args, info, target, output, app, current, shared, run):
    if args.rebuild_desktop:
        ensure_replaceable(output, app, current, target)
    profile = args.profile
    artifact, workflow_run, attempt = artifact_metadata(args.app_artifact, target, APP_ARTIFACT_FAMILIES[profile])
    require(build_inputs_match(workflow_run["head_sha"], local_desktop=args.rebuild_desktop),
            "The selected artifact's build inputs differ from this checkout. Use a compatible Actions artifact")
    largest_archive = native.MAX_NATIVE_ARCHIVE_BYTES + native.MAX_INBOX_PACK_ARCHIVE_BYTES
    with tempfile.TemporaryDirectory(prefix=".native-quick-start-", dir=output.parent) as temp:
        temporary = Path(temp)
        with download_artifact(artifact, temporary, largest_archive + 1024**2) as outer:
            manifest = read_json_member(outer, native.NATIVE_MANIFEST)
            require(manifest["revision"] == workflow_run["head_sha"] and manifest["run_id"] == str(workflow_run["id"])
                    and manifest["run_attempt"] == attempt and manifest["target"] == target
                    and manifest["profile"] == profile and manifest["dirty"] is False
                    and manifest["rune_revision"] == native.locked_rune_revision()
                    and manifest["dependency_provenance"]["cargo_lock_sha256"] == native.sha256(ROOT / "Cargo.lock")
                    and manifest.get("companion", {}).get("relative_path") == COMPANION
                    and "inbox_qa_pack" in manifest,
                    "The artifact must contain a clean, complete app with Embedded and verified Assistant support")
            name = native.native_archive_name(manifest["version"], target, workflow_run["head_sha"],
                                              workflow_run["id"], attempt)
            require(sorted(outer.namelist()) == sorted([name, name + ".sha256", native.NATIVE_MANIFEST]),
                    "The Actions app artifact contains unexpected files")
            require(0 < outer.getinfo(name).file_size <= largest_archive,
                    "The app archive exceeds the limit for its manifest")
            if not args.rebuild_desktop and current == manifest:
                check_bundle(app, current, target, profile=profile)
                return app
            if not args.rebuild_desktop:
                ensure_replaceable(output, app, current, target)
            archive = temporary / name
            copy_member(outer, name, archive, largest_archive)
            copy_member(outer, name + ".sha256", archive.with_name(name + ".sha256"), 1024)
        staged = temporary / "bundle"
        extracted = temporary / "hosted" if args.rebuild_desktop else staged
        with ZipFile(archive) as inner_zip:
            reserve_space(temporary, sum(entry.file_size for entry in inner_zip.infolist()))
        checksum = archive.with_name(name + ".sha256").read_text().split(maxsplit=1)
        require(checksum and re.fullmatch(r"[0-9a-f]{64}", checksum[0]),
                "The app archive checksum entry is invalid")
        hosted_app, inner = native.extract_native(
            archive, extracted, expected_digest=checksum[0], version=manifest["version"], target=target,
            revision=workflow_run["head_sha"], rune_revision=native.locked_rune_revision(),
            profile=profile, require_clean=True,
        )
        require(inner == manifest and "actor_catalog" in manifest["default_datasets"]["datasets"],
                "The extracted app is missing required manifest data")
        if args.rebuild_desktop:
            rebuild_desktop((hosted_app, inner), info, target, staged, shared, profile, run)
        else:
            (staged / native.NATIVE_MANIFEST).write_text(json.dumps(inner) + "\n")
        return publish_app(staged, output, app, current, target, run, profile=profile,
                           revision=None if args.rebuild_desktop else workflow_run["head_sha"])


def prepare_app(args, info, target, output, shared, profile_dir, run, *, use_cached_app=False):
    app, current = existing_app(output)
    if use_cached_app or args.reuse_bundle:
        require(current is not None and current.get("dirty") is False
                and (use_cached_app or build_inputs_match(current["revision"])),
                "The installed clean bundle does not match this checkout. Run the source quick start to update it")
        check_bundle(app, current, target, profile=args.profile)
        print(f"Using shared bundle at {current['revision']}", flush=True)
        return app
    if args.app_artifact is not None:
        return prepare_artifact(args, info, target, output, app, current, shared, run)
    return prepare_source(target, output, app, current, shared, args.profile, profile_dir, run,
                          inbox_artifact=args.inbox_artifact)


def process_table():
    return [line.split(maxsplit=2) for line in command("ps", "-ww", "-axo", "pid=,ppid=,command=").splitlines()]


def executable_pid(*paths):
    executables = [str(path) for path in paths]
    return next((int(fields[0]) for fields in process_table()
                 if len(fields) == 3 and any(fields[2] == executable or fields[2].startswith(executable + " ")
                                             for executable in executables)), None)


def app_pid(app):
    return executable_pid(app / DESKTOP)


def bundle_pid(app):
    return executable_pid(app / DESKTOP, app / COMPANION)


def embedded_running(app, pid, state):
    prefix = f"{app / COMPANION} --role local-ipc --state-dir {state} --ipc-fd "
    return any(len(fields) == 3 and fields[1] == str(pid) and fields[2].startswith(prefix)
               for fields in process_table())


def wait_for(check, message, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.4)
    raise ValueError(message)


def require_no_other_app(app):
    selected = app_pid(app)
    processes = [line.split(maxsplit=1) for line in command("ps", "-axo", "pid=,comm=").splitlines()
                 if line.strip()]
    require(not any(Path(executable).name == native.NATIVE_BINARY and int(pid) != selected
                    for pid, executable in processes),
            "Close the other Fleetworks app before opening this bundle")


def require_private_profile(profile):
    require(profile.is_dir() and not profile.is_symlink() and profile.stat().st_uid == os.getuid()
            and stat.S_IMODE(profile.stat().st_mode) == 0o700,
            "The isolated profile must be a private directory owned by the current user")


def app_profile_matches(pid, profile):
    invocation = f" {command('ps', 'eww', '-p', str(pid), '-o', 'command=')} "
    return all(f" {key}={profile} " in invocation for key in ("HOME", "CFFIXED_USER_HOME"))


def close_app(app, profile):
    pid = app_pid(app)
    if pid is not None:
        state = profile / ".fleetworks" / "local-backend" / "embedded"
        if executable_pid(app / COMPANION) is not None:
            require(embedded_running(app, pid, state),
                    "The running Embedded companion uses a different profile. Stop it before replacing this bundle")
        else:
            require(app_profile_matches(pid, profile),
                    "The running app uses a different profile. Close it before replacing this bundle")
        print(f"Quitting {app} and waiting for Embedded shutdown", flush=True)
        subprocess.run(["osascript", "-", str(pid), str(app)], input=QUIT_APP, text=True,
                       check=True, timeout=30)
    wait_for(lambda: bundle_pid(app) is None,
             "Fleetworks or its Embedded companion did not quit. The installed bundle is still available")


def open_app(app, profile, *, start_embedded):
    pid = app_pid(app)
    state = profile / ".fleetworks" / "local-backend" / "embedded"
    if pid is not None:
        if not start_embedded:
            require(app_profile_matches(pid, profile), "This app already uses a different profile")
        elif executable_pid(app / COMPANION) is not None:
            require(embedded_running(app, pid, state), "This app already uses a different Embedded profile")
        else:
            close_app(app, profile)
            pid = None
        if pid is not None:
            print(f"Using running app {app}")
            return pid, state
    require_no_other_app(app)
    require(bundle_pid(app) is None, "The previous Embedded companion is still running")
    launch_args = ["--local-backend-bin", str(app / COMPANION)]
    if start_embedded:
        launch_args.append("--start-embedded")
    subprocess.run(["open", "--env", f"CFFIXED_USER_HOME={profile}", "--env", f"HOME={profile}",
                    str(app), "--args", *launch_args],
                   check=True, timeout=30)
    pid = wait_for(lambda: app_pid(app), "Fleetworks did not appear after launching")
    if start_embedded:
        wait_for(lambda: embedded_running(app, pid, state),
                 "The Embedded companion did not start for this profile. Check the Fleetworks startup screen.")
    print(f"Opened {app}")
    return pid, state


def inbox_smoke_receipt(run, target, pack_attempt, temporary):
    family = "Fleetworks-Inbox-QA-Embedded"
    run_id = run["id"]
    revision = run["head_sha"]
    for attempt in range(int(pack_attempt), run["run_attempt"] + 1):
        name = f"{family}-{target}-{revision}-{run_id}.{attempt}"
        result = gh_json(f"actions/runs/{run_id}/artifacts?name={name}")
        matches = [item for item in result["artifacts"] if item["name"] == name and not item["expired"]]
        if not matches:
            continue
        require(len(matches) == 1, "Expected one exact Embedded Inbox smoke artifact for this attempt")
        smoke, smoke_run, smoke_attempt = artifact_metadata(
            matches[0]["id"], target, (family,), require_success=False,
        )
        require(smoke_run["id"] == run_id and smoke_run["head_sha"] == revision and int(smoke_attempt) == attempt,
                "The Embedded Inbox smoke artifact belongs to a different run or attempt")
        with download_artifact(smoke, temporary, MANIFEST_LIMIT) as outer:
            report_name = f"embedded-{target}.json"
            receipt_name = f"pack-digests-{target}.json"
            names = outer.namelist()
            if not {report_name, receipt_name}.issubset(names):
                continue
            require(names.count(report_name) == names.count(receipt_name) == 1,
                    "The Embedded Inbox smoke artifact contains duplicate evidence")
            receipt = read_json_member(outer, receipt_name, 64 * 1024)
            if str(receipt["run_attempt"]) != pack_attempt:
                continue
            report = read_json_member(outer, report_name, 64 * 1024)
            if report.get("generated_dialogue") is not True:
                continue
            evidence_file = temporary / report_name
            evidence_file.write_text(json.dumps(report), encoding="utf-8")
            try:
                subprocess.run([sys.executable, "-B", str(ROOT / ".github/scripts/inbox_qa_smoke_receipt.py"),
                                "--evidence", str(evidence_file), "--target", target, "--head", revision],
                               check=True, timeout=30)
            except subprocess.CalledProcessError:
                continue
            return receipt
    raise ValueError(f"No verified Embedded Inbox smoke receipt is available for the {target} pack in run {run_id}")


def discover_inbox_artifacts(target, revision, *, exact_only=False):
    require(re.fullmatch(r"[0-9a-f]{40}", revision), "A full app source revision is required")
    seen_runs = set()
    seen_artifacts = set()
    searches = ((f"&head_sha={revision}", 6), ("", 16))
    if exact_only:
        searches = searches[:1]
    for exact, limit in searches:
        count = 0
        result = gh_json(f"actions/workflows/fleetworks.yml/runs?status=completed{exact}&per_page={limit}")
        runs = sorted(result["workflow_runs"], key=lambda run: (run["created_at"], run["id"]), reverse=True)
        for run in runs[:limit]:
            if count >= INBOX_SYNC_CANDIDATES_PER_SEARCH:
                break
            run_id, sha = run["id"], run["head_sha"]
            if (run_id in seen_runs or run["status"] != "completed"
                    or run["path"] != ".github/workflows/fleetworks.yml"
                    or (run.get("repository") or {}).get("full_name") != REPO
                    or (run.get("head_repository") or {}).get("full_name") != REPO
                    or exact and sha != revision):
                continue
            seen_runs.add(run_id)
            try:
                if not build_inputs_match(sha, local_desktop=True):
                    continue
            except subprocess.CalledProcessError:
                # The historical SHA might not be present in this checkout.
                continue
            prefix = re.escape(f"{INBOX_PACK_FAMILY}-{target}-{sha}-{run_id}.")
            listed = gh_json(f"actions/runs/{run_id}/artifacts?per_page=100")["artifacts"]
            candidates = []
            for artifact in listed[:100]:
                match = re.fullmatch(prefix + r"([1-9][0-9]*)", artifact["name"])
                if (not artifact["expired"] and artifact["id"] not in seen_artifacts
                        and match and int(match[1]) <= run["run_attempt"]):
                    candidates.append((int(match[1]), artifact["id"]))
            for _, identity in sorted(candidates, reverse=True):
                if identity in seen_artifacts:
                    continue
                seen_artifacts.add(identity)
                count += 1
                yield identity
                if count >= INBOX_SYNC_CANDIDATES_PER_SEARCH:
                    break


def verified_inbox_receipt(run, target, attempt, temporary):
    receipt = inbox_smoke_receipt(run, target, attempt, temporary)
    require(receipt["target"] == target and receipt["source_sha"] == run["head_sha"]
            and str(receipt["run_id"]) == str(run["id"]) and str(receipt["run_attempt"]) == attempt
            and type(receipt["archive_bytes"]) is int and 0 < receipt["archive_bytes"] <= qa.MAX_COMPRESSED
            and qa.is_digest(receipt["archive_sha256"]) and qa.is_digest(receipt["manifest_sha256"]),
            "The Embedded Inbox smoke receipt does not identify the verified pack")
    return receipt


def download_inbox_pack(artifact, receipt, target, temporary):
    name = f"{INBOX_PACK_FAMILY}-{target}.tar.gz"
    archive = temporary / name
    with download_artifact(artifact, temporary, qa.MAX_COMPRESSED + 1024**2) as outer:
        require(sorted(outer.namelist()) == sorted([name, "digests.json"]),
                "The Inbox pack artifact contains unexpected files")
        evidence = read_json_member(outer, "digests.json", 64 * 1024)
        require(evidence == receipt and outer.getinfo(name).file_size == receipt["archive_bytes"],
                "The Inbox pack archive and receipt do not match the verified Embedded smoke")
        copy_member(outer, name, archive, qa.MAX_COMPRESSED)
    return archive


def source_inbox_pack(target, revision, temporary, identity):
    require(build_inputs_match(revision, local_desktop=True),
            "Embedded source changes need a matching verified Assistant pack from CI")
    candidates = (identity,) if identity is not None else discover_inbox_artifacts(target, revision, exact_only=True)
    for candidate in candidates:
        attempt_directory = temporary / str(candidate)
        attempt_directory.mkdir()
        try:
            artifact, run, attempt = artifact_metadata(
                candidate, target, (INBOX_PACK_FAMILY,), require_success=False)
            require(run["head_sha"] == revision, "Source Quick Start needs an exact-revision Assistant pack")
            receipt = verified_inbox_receipt(run, target, attempt, attempt_directory)
            archive = download_inbox_pack(artifact, receipt, target, attempt_directory)
            require(native.sha256(archive) == receipt["archive_sha256"],
                    "The Assistant pack archive checksum differs from the verified smoke receipt")
        except (BadZipFile, KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError):
            if identity is not None:
                raise
            shutil.rmtree(attempt_directory)
            continue
        evidence = attempt_directory / "digests.json"
        evidence.write_text(json.dumps(receipt) + "\n", encoding="utf-8")
        return archive, evidence
    raise ValueError("No exact-revision smoke-verified Assistant pack is available. "
                     "Use a verified complete CI app or refresh only the compatible desktop.")


def inbox_pointer(state):
    pointer = state / "qa-pack.json"
    try:
        info = pointer.lstat()
    except FileNotFoundError:
        return None
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and stat.S_IMODE(info.st_mode) == 0o600 and 0 < info.st_size <= 4096,
            "The existing Inbox pack pointer is not private and bounded")
    config = json.loads(pointer.read_text(), object_pairs_hook=qa.unique_pairs)
    require(isinstance(config, dict) and set(config) == {"root", "manifest_sha256"}
            and isinstance(config["root"], str) and Path(config["root"]).is_absolute()
            and qa.is_digest(config["manifest_sha256"]),
            "The existing Inbox pack pointer is invalid")
    return config


def activate_inbox_pointer(state, pack, digest):
    with tempfile.NamedTemporaryFile("w", dir=state, prefix=".qa-pack-", delete=False) as output:
        staged = Path(output.name)
        try:
            json.dump({"root": str(pack), "manifest_sha256": digest}, output, sort_keys=True)
            output.write("\n")
            output.flush()
            os.fsync(output.fileno())
            os.replace(staged, state / "qa-pack.json")
        finally:
            staged.unlink(missing_ok=True)


def install_inbox(identity, target, profile, state, *, automatic=False, replace_existing=True):
    require(state.is_dir() and state.resolve() == state and state.is_relative_to(profile)
            and state.stat().st_uid == os.getuid() and stat.S_IMODE(state.stat().st_mode) == 0o700,
            "Start Embedded in the isolated profile before installing Inbox support")
    config = inbox_pointer(state)
    artifact, run, attempt = artifact_metadata(identity, target, (INBOX_PACK_FAMILY,), require_success=False)
    require(build_inputs_match(run["head_sha"], local_desktop=True), "The Inbox worker inputs differ from this checkout")
    installed = profile / f"qa-pack-{artifact['id']}"
    with tempfile.TemporaryDirectory(prefix=".inbox-quick-start-", dir=profile) as temp:
        temporary = Path(temp)
        smoke = verified_inbox_receipt(run, target, attempt, temporary)
        digest = smoke["manifest_sha256"]
        if config is not None and config["manifest_sha256"] == digest:
            active = Path(config["root"])
            if active == installed or (automatic and active.is_relative_to(profile) and active.resolve() == active):
                try:
                    qa.verify_directory(active, target, digest)
                except (OSError, ValueError, subprocess.SubprocessError):
                    if active == installed:
                        raise
                else:
                    return False
        require(replace_existing or config is None,
                "Quit Fleetworks before switching the Inbox pack for this profile")
        if installed.exists() or installed.is_symlink():
            qa.verify_directory(installed, target, digest)
            activate_inbox_pointer(state, installed, digest)
            return True
        progress = getattr(qa, "pack_progress", None)
        stage = progress(state, "downloading_pack") if progress else nullcontext()
        with stage:
            archive = download_inbox_pack(artifact, smoke, target, temporary)
        reserve_space(profile, archive.stat().st_size + qa.MAX_UNPACKED)
        qa.install(argparse.Namespace(archive=archive, output=installed, state_dir=state, target=target,
                                     archive_sha256=smoke["archive_sha256"], manifest_sha256=digest))
        return True


def sync_inbox(target, revision, profile, state):
    try:
        for identity in discover_inbox_artifacts(target, revision):
            try:
                changed = install_inbox(identity, target, profile, state, automatic=True)
            except (BadZipFile, KeyError, TypeError, ValueError, subprocess.CalledProcessError):
                continue
            print(f"Offline Inbox pack {'synced' if changed else 'already current'} (Actions artifact {identity}).")
            return True
    except (BadZipFile, KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError):
        pass
    print("No compatible, smoke-verified Inbox pack could be synced. Keeping this profile's current pack.")
    return False


def main():
    global ROOT
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--source-dir", type=Path, help="Use a local worktree and include its uncommitted changes")
    source.add_argument("--nightly", action="store_true", help="Build the latest origin/nightly without prompting")
    source.add_argument("--pr", type=pull_request_number, metavar="NUMBER",
                        help="Build an open PR targeting nightly directly or through one open parent PR")
    source.add_argument("--commit", type=commit_sha, metavar="SHA", help="Build this Git commit without prompting")
    parser.add_argument("--profile", choices=tuple(APP_ARTIFACT_FAMILIES), default="debug",
                        help="Use the debug or optimized release build profile (default: debug)")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--app-artifact", type=int, help="Open this verified macOS app Actions artifact for the selected profile")
    mode.add_argument("--reuse-bundle", action="store_true",
                      help="Open a matching installed clean bundle without building or downloading an app")
    parser.add_argument("--rebuild-desktop", action="store_true",
                        help="Build only the desktop and retain Embedded and Assistant from the verified CI bundle")
    parser.add_argument("--start-embedded", action="store_true",
                        help="Start the Default folder's Embedded companion on launch")
    parser.add_argument("--inbox-artifact", type=int,
                        help="Select a verified source-build Assistant pack or install one for a legacy cached app")
    parser.add_argument("--no-inbox-sync", action="store_true", help="Skip automatic Inbox pack synchronization")
    parser.add_argument("--output", type=Path,
                        help="Managed bundle directory (default: target/native/<platform>/<profile>)")
    parser.add_argument("--profile-dir", type=Path, default=DEFAULT_PROFILE,
                        help="Private profile directory (default: checkout profile under ~/Library/Application Support)")
    args = parser.parse_args()
    if args.rebuild_desktop and args.app_artifact is None:
        parser.error("--rebuild-desktop requires --app-artifact")
    source_build = args.app_artifact is None and not args.reuse_bundle
    profile_pack = None if source_build else args.inbox_artifact
    if not source_build and (args.nightly or args.pr is not None or args.commit):
        parser.error("--nightly, --pr, and --commit require a source build")
    try:
        info = native.detect()
        target = info.native_target
        require(target in native.DARWIN_NATIVE_TARGETS, "This quick start supports Intel and Apple Silicon macOS")
        shared = REPOSITORY
        requested_output = args.output or shared / "target" / "native" / target / args.profile
        require(not requested_output.expanduser().is_symlink(), "The app output cannot be a symlink")
        output = native.native_output(requested_output, target, args.profile)
        require(not args.profile_dir.expanduser().is_symlink(), "The isolated profile cannot be a symlink")
        profile = args.profile_dir.expanduser().resolve()
        home = Path.home().resolve()
        require(profile != home and not profile.is_relative_to(home / ".fleetworks")
                and not profile.is_relative_to(output)
                and not output.is_relative_to(profile),
                "Select a dedicated profile directory outside the app output")
        if profile.exists():
            require_private_profile(profile)
        print(f"Fleetworks {target} ({args.profile}): {output / native.NATIVE_APP}", flush=True)
        print(f"Using workstation profile {profile}", flush=True)
        with quick_start_lock(shared, profile) as run:
            require_no_other_app(output / native.NATIVE_APP)
            if profile.exists():
                require_private_profile(profile)
            use_cached_app = False
            selection = args.commit
            if source_build and args.source_dir is None:
                if args.nightly:
                    selection = NIGHTLY
                elif args.pr is not None:
                    selection = f"#{args.pr}"
                elif selection is None:
                    cached = compatible_cached_manifest(output, target, args.profile)
                    if cached is None:
                        selection = prompt_source()
                    else:
                        checkout_revision = git_at(ROOT, "rev-parse", "--verify", "HEAD^{commit}")
                        try:
                            use_cached_app = build_inputs_match(
                                cached["revision"], checkout_revision=checkout_revision,
                            )
                        except subprocess.CalledProcessError:
                            # A bundle from a previous checkout can cite a commit missing locally.
                            use_cached_app = False
                        if not use_cached_app:
                            selection = checkout_revision
            if (source_build and not use_cached_app) or args.rebuild_desktop:
                print(f"Using Cargo target {shared / 'target'}", flush=True)
            if selection is not None:
                ROOT = checkout_build_source(shared, selection)
            run.check_current()
            output.parent.mkdir(parents=True, exist_ok=True)
            app = prepare_app(args, info, target, output, shared, profile, run, use_cached_app=use_cached_app)
            run.begin_publication()
            profile.mkdir(parents=True, mode=0o700, exist_ok=True)
            require_private_profile(profile)
            state = profile / ".fleetworks" / "local-backend" / "embedded"
            stopped = bundle_pid(app) is None
            manifest = read_receipt(output / native.NATIVE_MANIFEST)
            bundled_inbox = "inbox_qa_pack" in manifest
            require(not bundled_inbox or profile_pack is None,
                    "This app already includes verified Assistant support. Use --inbox-artifact with an unbundled app.")
            automatic = (stopped and args.start_embedded and not bundled_inbox
                         and not args.no_inbox_sync and profile_pack is None)
            prelaunch = stopped and (automatic or profile_pack is not None) and state.is_dir()
            if prelaunch:
                if profile_pack is not None:
                    install_inbox(profile_pack, target, profile, state)
                elif automatic:
                    sync_inbox(target, manifest["revision"], profile, state)
            pid, state = open_app(app, profile, start_embedded=args.start_embedded)
            running = embedded_running(app, pid, state)
            if profile_pack is not None:
                if not prelaunch:
                    if not running and not args.start_embedded:
                        print("Select Default folder and choose Start Embedded in Fleetworks to install the Assistant pack.", flush=True)
                        running = wait_for(
                            lambda: embedded_running(app, pid, state),
                            "The Default folder's Embedded companion did not start. Check the Fleetworks startup screen.",
                            timeout=MANUAL_EMBEDDED_START_SECONDS,
                        )
                    require(running, "The profile's Embedded companion must be running to add Inbox support")
                    install_inbox(profile_pack, target, profile, state, replace_existing=False)
                print("Offline Inbox pack verified. Turn on Assistant in Settings → Computer.")
            elif automatic and not prelaunch and running:
                sync_inbox(target, manifest["revision"], profile, state)
            if running:
                print(f"Embedded companion launched with state in {state}")
                if bundled_inbox:
                    print("Assistant support is included. Turn on Assistant in Settings → Computer.")
            elif stopped:
                print("Select a workstation folder in Fleetworks and choose Start Embedded.")
    except QuickStartSuperseded:
        parser.exit(os.EX_TEMPFAIL, "Quick Start was superseded by a newer request for this profile.\n")
    except KeyboardInterrupt:
        parser.exit(130, "\nQuick Start cancelled.\n")
    except (BadZipFile, KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"fleetworks-quick-start: {error}\n")


if __name__ == "__main__":
    main()
