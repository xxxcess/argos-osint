"""Compare open Vigil history representations without running a policy."""

import hashlib
import json
import platform
import sys
from collections import Counter, deque

from challenge import SEED, case as public_case
from scenarios import retained_rows
from summary import BoundedPastSummary, LINK_WINDOW_MS, RETENTION_WINDOW_MS, _KeyBucket

HISTORY_BYTES = 64 * 1024


def retained_bytes(state):
    """Count the retained Python objects owned or referenced by one history arm."""
    seen = set()

    def size(value):
        identity = id(value)
        if identity in seen:
            return 0
        seen.add(identity)
        total = sys.getsizeof(value)
        if isinstance(value, dict):
            return total + sum(size(key) + size(item) for key, item in value.items())
        if isinstance(value, (list, tuple, deque)):
            return total + sum(size(item) for item in value)
        if isinstance(value, BoundedPastSummary):
            return total + size(vars(value))
        if isinstance(value, _KeyBucket):
            return total + sum(size(getattr(value, field)) for field in value.__slots__)
        return total

    return size(state)


def visible_cues(rows, focus):
    host = (focus.get("host") or "").lower().rstrip(".")
    job = focus.get("job_id")
    opposite = {"request": "file", "file": "request"}.get(focus["kind"])
    links = False
    retries = False
    gaps = 0
    for row in rows:
        age = focus["at_ms"] - row["at_ms"]
        row_host = (row.get("host") or "").lower().rstrip(".")
        links |= bool(host and row_host == host and row["kind"] == opposite and age <= LINK_WINDOW_MS)
        retries |= bool(
            job and host and row_host == host and focus["kind"] == row["kind"] == "request"
            and row["subject"] == focus["subject"] and row.get("job_id") == job
        )
        gaps += row["kind"] == "gap"
    return {"host_link": links, "known_job_retry": retries, "gaps": gaps}


def compare(scoped_events, budget_bytes=HISTORY_BYTES):
    """Evaluate one focus against the same scope, epoch, arrival ID and time cutoffs."""
    (owner, epoch), focus = scoped_events[-1]
    if not owner or not focus["id"]:
        raise ValueError("Vigil comparison requires a bound owner and recorded focus ID")
    arrivals = []
    causal = []
    summary = BoundedPastSummary(scope_id=owner, epoch=epoch)
    fifo = deque()
    peaks = {"summary": retained_bytes(summary), "matched_fifo": retained_bytes(fifo)}
    if max(peaks.values()) > budget_bytes:
        raise ValueError("Vigil byte budget cannot hold empty history state")
    excluded = Counter()
    for scope, row in scoped_events[:-1]:
        if scope != (owner, epoch):
            excluded["scope"] += 1
            continue
        if row["id"] > 0:
            arrivals.append(row)
        if not 0 < row["id"] < focus["id"]:
            excluded["arrival_id"] += 1
            continue
        if not 0 <= focus["at_ms"] - row["at_ms"] <= RETENTION_WINDOW_MS:
            excluded["time"] += 1
            continue
        causal.append(row)
        summary.observe(row)
        peaks["summary"] = max(peaks["summary"], retained_bytes(summary))
        if peaks["summary"] > budget_bytes:
            raise ValueError("Vigil summary exceeded the matched retained-state byte budget")
        fifo.append(row)
        fifo_bytes = retained_bytes(fifo)
        while fifo and fifo_bytes > budget_bytes:
            fifo.popleft()
            fifo_bytes = retained_bytes(fifo)
        peaks["matched_fifo"] = max(peaks["matched_fifo"], fifo_bytes)

    summary.expire(focus["at_ms"])
    _, metadata = summary.features_for(focus)
    current = [row for _, _, row in retained_rows([*arrivals, focus])]
    return {
        "cutoff_id": focus["id"],
        "cutoff_at_ms": focus["at_ms"],
        "excluded": dict(excluded),
        "available_causal_rows": len(causal),
        "available_cues": visible_cues(causal, focus),
        "summary_evicted_keys": metadata["evicted_keys"],
        "arms": {
            "current_window": visible_cues(current, focus),
            "matched_fifo": visible_cues(fifo, focus),
            "summary": {
                "host_link": metadata["has_matching_host_link"],
                "known_job_retry": bool(focus.get("job_id")) and metadata["has_same_job_retry"],
                "gaps": metadata["observed_gaps"],
            },
        },
        "peak_retained_bytes": peaks | {"current_window": retained_bytes(current)},
    }


def report(seed=SEED):
    rows = [public_case("retention_chronology", i, seed=seed) for i in range(400)]
    digest = hashlib.sha256()
    counts = {name: Counter() for name in ("current_window", "matched_fifo", "summary")}
    peaks = Counter()
    available = Counter()
    for index, row in enumerate(rows):
        digest.update(json.dumps(row, sort_keys=True).encode())
        scope = (f"synthetic-workstation-{index}", 1)
        case = compare([(scope, event) for event in row["observations"]])
        expected = case["available_cues"]
        available.update(expected)
        for name, arm in case["arms"].items():
            peaks[name] = max(peaks[name], case["peak_retained_bytes"][name])
            for cue in ("host_link", "known_job_retry"):
                counts[name][f"{cue}_omitted"] += expected[cue] and not arm[cue]
                counts[name][f"{cue}_unexpected"] += arm[cue] and not expected[cue]
            counts[name]["gaps_omitted"] += expected["gaps"] - arm["gaps"]
    if max(peaks.values()) > HISTORY_BYTES:
        raise ValueError("history arm exceeded the common retained byte budget")
    return {
        "gate": "VIG-1",
        "intent": "open_development_only",
        "scope": "synthetic retention chronology",
        "cases": len(rows),
        "seed": seed,
        "panel_sha256": digest.hexdigest(),
        "python": platform.python_implementation() + " " + platform.python_version(),
        "matched_budget_bytes": HISTORY_BYTES,
        "memory_measurement": "retained Python object graph after admission",
        "available_cues": dict(available),
        "arms": {name: dict(counts[name], peak_retained_bytes=peaks[name]) for name in counts},
    }


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--five-seeds", action="store_true",
                        help="compare five public chronology panels, starting with the frozen seed")
    args = parser.parse_args()
    result = [report(SEED + offset) for offset in range(5)] if args.five_seeds else report()
    print(json.dumps(result, indent=2, sort_keys=True, allow_nan=False))
