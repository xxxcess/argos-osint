#!/usr/bin/env python3
"""Clear data from the Default Embedded workstation while keeping its settings."""

import argparse
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys

from fleetworks_config_reset import ResetError, directory, identity
from fleetworks_preview_profile import default_quick_start_profile


STATE_PATH = Path(".fleetworks", "local-backend", "embedded")
DATA_DIRECTORIES = ("surreal", "jobs", "search", "context")
BACKEND_LOCK = ".local-backend.lock"
STAGING = ".local-data-reset"
DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


def default_profile():
    checkout = Path(__file__).resolve().parents[1]
    common = subprocess.check_output(
        ["git", "-C", str(checkout), "rev-parse", "--git-common-dir"], text=True, timeout=10,
    ).strip()
    repository = (checkout / common).resolve().parent
    if sys.platform == "darwin":
        return default_quick_start_profile(repository)
    return repository / ".agent-scratch" / "native-quick-start-profile"


def entry_info(parent, name):
    try:
        return os.stat(name, dir_fd=parent, follow_symlinks=False)
    except FileNotFoundError:
        return None


@contextmanager
def backend_lock(state_fd):
    fd = os.open(
        BACKEND_LOCK, os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CREAT,
        0o600, dir_fd=state_fd,
    )
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
            raise ResetError("The Embedded backend lock must be a private regular file.")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise ResetError("The Embedded backend is running. Quit Fleetworks and try again.") from error
        if identity(info) != identity(os.stat(BACKEND_LOCK, dir_fd=state_fd, follow_symlinks=False)):
            raise ResetError("The Embedded backend lock changed during verification.")
        yield
    finally:
        os.close(fd)


def data_directories(state_fd):
    """Check all targets before the first move."""
    state_device = os.fstat(state_fd).st_dev
    result = []
    for name in (*DATA_DIRECTORIES, STAGING):
        info = entry_info(state_fd, name)
        if info is None:
            continue
        if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid()
                or info.st_dev != state_device or info.st_mode & 0o022):
            raise ResetError(f"Expected an owned, real directory at {name}.")
        result.append(name)
    return result


def remove_staging(state_path, state_fd):
    fd = os.open(STAGING, DIRECTORY_FLAGS, dir_fd=state_fd)
    try:
        if set(os.listdir(fd)) - set(DATA_DIRECTORIES):
            raise ResetError(f"Unexpected entries in {STAGING}.")
        staging = state_path / STAGING
        if identity(staging.lstat()) != identity(os.fstat(fd)):
            raise ResetError("The staged reset directory changed during verification.")
        shutil.rmtree(staging)
    finally:
        os.close(fd)


def clear_data(state_path, state_fd):
    if not shutil.rmtree.avoids_symlink_attacks:
        raise ResetError("This Python installation cannot safely remove directory trees.")
    targets = data_directories(state_fd)
    if STAGING in targets:
        # An earlier run may have been interrupted after moving the old stores.
        remove_staging(state_path, state_fd)
        targets.remove(STAGING)
    if not targets:
        return

    os.mkdir(STAGING, 0o700, dir_fd=state_fd)
    staged = os.open(STAGING, DIRECTORY_FLAGS, dir_fd=state_fd)
    moved = []
    try:
        for name in targets:
            os.rename(name, name, src_dir_fd=state_fd, dst_dir_fd=staged)
            moved.append(name)
    except (OSError, KeyboardInterrupt):
        for name in reversed(moved):
            os.rename(name, name, src_dir_fd=staged, dst_dir_fd=state_fd)
        os.rmdir(STAGING, dir_fd=state_fd)
        raise
    finally:
        os.close(staged)

    # The app can initialize all four stores together on its next start.
    remove_staging(state_path, state_fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--profile-dir", type=Path, help="Profile home. Defaults to this repo's Quick Start profile.")
    parser.add_argument("--apply", action="store_true", help="Permanently clear the displayed stores.")
    args = parser.parse_args()
    try:
        profile = args.profile_dir.expanduser().absolute() if args.profile_dir else default_profile()
        state_path = profile / STATE_PATH
        with directory(state_path, private=True) as (state_fd, _):
            print(f"Default Embedded workstation at {state_path}")
            if args.apply:
                with backend_lock(state_fd):
                    clear_data(state_path, state_fd)
                print("Embedded database, jobs, logs, search index, and chat data cleared.")
            else:
                folders = data_directories(state_fd)
                for name in folders:
                    print(f"  {name}/")
                if folders:
                    print("Quit Fleetworks, then run again with --apply to clear these stores.")
                else:
                    print("There is no data to clear.")
    except (OSError, ResetError, subprocess.SubprocessError) as error:
        print(f"fleetworks-reset-local-data: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
