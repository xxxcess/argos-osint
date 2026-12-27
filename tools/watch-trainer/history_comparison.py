"""Compare open Vigil history representations without running a policy."""

import hashlib
import json
import platform
import sys
from collections import Counter, deque

from challenge import SEED, case as public_case
from scenarios import retained_rows, record
from summary import BoundedPastSummary, LINK_WINDOW_MS, RETENTION_WINDOW_MS, HISTORY_BYTES, retained_bytes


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
    summary = BoundedPastSummary(scope_id=owner, epoch=epoch, budget_bytes=budget_bytes)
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
        while fifo and retained_bytes(fifo) > budget_bytes:
            fifo.popleft()
        peaks["matched_fifo"] = max(peaks["matched_fifo"], retained_bytes(fifo))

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

def dense_saturation_report():
    """Stress the retained byte budget at all 48 keys × 16 points, with long keys."""
    scenarios = []
    for width in (32, 512, 5000):
        state = BoundedPastSummary()
        peak = retained_bytes(state)
        for cycle in range(16):
            rows = [record("file", "path", cycle * 100 + i,
                           id=cycle * 48 + i + 1, host=f"file-{i}-" + "x" * width)
                    for i in range(16)]
            rows.extend(record("request", f"tool-{i}-" + "t" * width,
                               cycle * 100 + 16 + i, id=cycle * 48 + i + 17,
                               host=f"host-{i}-" + "h" * width, job_id=f"job-{i}-" + "j" * width)
                        for i in range(32))
            for row in rows:
                state.observe(row)
                peak = max(peak, retained_bytes(state))
        scenarios.append(dict(key_width=width, observations=16*48, peak_retained_bytes=peak,
                              retained_file_keys=len(state.file_hosts), retained_job_keys=len(state.job_hosts),
                              evicted_keys=state.evicted_keys))
        if peak > HISTORY_BYTES:
            raise ValueError("saturated summary exceeded byte budget")
        if width == 32 and (len(state.file_hosts)!=16 or len(state.job_hosts)!=32 or state.evicted_keys):
            raise ValueError("summary lost keys on normal-width saturation")
    return dict(schema="vigil-dense-history-v1", native_qualified=False,
                budget_bytes=HISTORY_BYTES, scenarios=scenarios)

if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--five-seeds", action="store_true",
                        help="compare five public chronology panels, starting with the frozen seed")
    parser.add_argument("--dense", action="store_true", help="report saturated retained history bytes")
    args = parser.parse_args()
    if args.dense and args.five_seeds:
        parser.error("choose one workload")
    result = (dense_saturation_report() if args.dense else
              [report(SEED + offset) for offset in range(5)] if args.five_seeds else report())
    print(json.dumps(result, indent=2, sort_keys=True, allow_nan=False))
