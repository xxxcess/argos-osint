"""Evaluate VAL-4 locally. Only the aggregate output may leave the evaluator."""

import argparse
import json
from pathlib import Path
import re
import sys

from readiness import require, unique

FAMILIES = ("linux", "macos")
JOURNEYS = ("A", "B")
OUTCOMES = ("reopened", "wrong_result", "not_reopened", "assisted", "abandoned")
TARGETS = {"x86_64-unknown-linux-gnu": "linux", "aarch64-apple-darwin": "macos", "x86_64-apple-darwin": "macos"}


def digest(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) and int(value, 16)


def aggregate(candidate, study):
    """Count one original outcome per journey for each pre-enrolled participant."""
    require(isinstance(candidate, dict), "Expected package inventory")
    revision = candidate["revision"]
    require(re.fullmatch(r"[0-9a-f]{40}", revision) and int(revision, 16), "Invalid revision")
    packages = candidate["packages"]
    if "profile" in candidate:
        require(candidate["profile"] == "release", "Expected release packages")
        packages = {target: entry["sha256"] for target, entry in packages.items()}
    else:
        require(set(candidate) == {"revision", "packages"}, "Expected revision and packages")
    require(set(packages) == set(TARGETS) and all(map(digest, packages.values())),
            "Expected all three candidate package digests")
    require(set(study) == {"revision", "participants"} and study["revision"] == revision,
            "Study must match candidate revision")
    participants = study["participants"]
    require(isinstance(participants, list), "Expected participant list")
    counts = {family: {j: dict.fromkeys(OUTCOMES, 0) for j in JOURNEYS} for family in FAMILIES}
    seen = set()
    for row in participants:
        require(set(row) == {"token", "target", "package_sha256", "A", "B"},
                "Expected one record containing both original outcomes")
        token = row["token"]
        require(isinstance(token, str) and token.strip() and token == token.strip()
                and token not in seen, "Missing or repeated participant token")
        seen.add(token)
        target = row["target"]
        require(target in TARGETS and row["package_sha256"] == packages[target],
                "Unexpected platform or package mismatch")
        for journey in JOURNEYS:
            outcome = row[journey]
            require(outcome in OUTCOMES, "Unknown journey outcome")
            counts[TARGETS[target]][journey][outcome] += 1
    for family in FAMILIES:
        require(sum(counts[family]["A"].values()) == 10, "Expected ten participants per OS family")
    return {
        "gate": "VAL-4", "revision": revision, "packages": packages, "outcomes": counts,
        "threshold_met": all(c["reopened"] >= 9 for family in counts.values() for c in family.values()),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("study", type=Path)
    args = parser.parse_args()
    try:
        candidate, study = (json.loads(path.read_bytes(), object_pairs_hook=unique)
                            for path in (args.candidate, args.study))
        report = aggregate(candidate, study)
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        # Never echo a path, pasted row, token or other private input on failure.
        print("Invalid input. Check enrollment, candidate hashes and both journey outcomes.", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0 if report["threshold_met"] else 1


if __name__ == "__main__":
    sys.exit(main())
