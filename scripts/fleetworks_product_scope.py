#!/usr/bin/env python3
"""Run from the trusted scripts-only base archive against the event checkout."""

import argparse
import json
import os
import subprocess

from fleetworks_verify import PRODUCT_PREFIXES, affected_products, checkout_head, git_paths, valid_sha


def select(base, head, event):
    if valid_sha(base) and valid_sha(head):
        separator = "..." if event == "pull_request" else ".."
        try:
            paths = git_paths("diff", "--name-only", "--no-renames", "-z", f"{base}{separator}{head}", "--")
            return sorted(affected_products(paths))
        except (OSError, subprocess.CalledProcessError):
            pass
    return sorted(PRODUCT_PREFIXES)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--head", required=True)
    parser.add_argument("--base", required=True)
    args = parser.parse_args()
    print(json.dumps(select(args.base, checkout_head(args.head), os.getenv("GITHUB_EVENT_NAME"))))
