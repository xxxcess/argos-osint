"""Offline Fleetworks Vigil action replay. Only synthetic trainer events enter the scorers."""

import hashlib
import json
import random
import statistics
import sys
from collections import Counter
from pathlib import Path
from time import perf_counter_ns

import numpy as np
from engine import ARMS, choose

TRAINER = Path(__file__).resolve().parents[1] / "watch-trainer"
sys.path.insert(0, str(TRAINER))
from challenge import panel
from network import forward
from scenarios import (
    ACTIONS,
    FEATURES,
    SPLITS,
    eligible,
    encode,
    episode,
    record,
    retained_rows,
)
from summary import HISTORY_BYTES, LINK_WINDOW_MS, BoundedPastSummary
from train import MODEL, WAIT, predict, serialized

STRESS_SEED = 70962217
SIZES = (1, 2, 5, 10)
CASES = 256
VARIANTS = (*ARMS, "hybrid_flat")


def chronology(index, multiplier):
    """Nested distractor sets at fixed focus and signal ages, one owner per episode."""
    rng = random.Random(STRESS_SEED + index)
    now = 1_805_000_000_000 + rng.randrange(86_400_000)
    host = f"source-{index}.invalid"
    age = (600_000, 600_001, -1, 59_999)[index % 4]
    history = [record("file", "incoming", now - age, host=host, sha256="1" * 64)]
    for i in range(32 * multiplier - 1):
        name = f"archive-{i}.invalid"
        at = now - rng.randint(1, 599_998)
        if rng.random() < 0.15:
            history.append(record("file", "other", at, host=name, sha256="2" * 64))
        else:
            history.append(record("request", "sync", at, host=name, app="Fleetworks"))
    history.sort(key=lambda event: event["at_ms"])
    history.append(record("request", "sync", now, host=host, app="Fleetworks"))
    for i, event in enumerate(history, 1):
        event["id"] = i
    return {
        "observations": history,
        "desired": ("link_host" if index % 4 in (0, 3) else "destination",),
    }


def causal_cues(events, history, extended):
    focus = events[-1]
    if extended:
        # This extra store is a separate ablation. No cross-episode memory.
        summary = BoundedPastSummary.from_history(events)
        _, meta = summary.features_for(focus)
        return meta["has_matching_host_link"], meta["has_same_job_retry"]
    same_host = [
        event for event in history if focus["host"] and event["host"] == focus["host"]
    ]
    other = {"request": "file", "file": "request"}.get(focus["kind"])
    link = any(
        event["kind"] == other and focus["at_ms"] - event["at_ms"] <= LINK_WINDOW_MS
        for event in same_host
    )
    retry = any(
        event["kind"] == focus["kind"] == "request"
        and event["subject"] == focus["subject"]
        and event.get("job_id") == focus.get("job_id")
        for event in same_host
    )
    return link, retry


def evidence(events, extended):
    """Heuristic support for read-only checks. A host match cannot prove a transfer."""
    focus = events[-1]
    history = [event for _, _, event in retained_rows(events)]
    link, retry = causal_cues(events, history, extended)
    kind = focus["kind"]
    gaps = any(
        event["kind"] == "gap" and event["subject"] == focus["subject"]
        for event in history
    )
    priority = {"wait": 0.45}
    routes = []
    if kind in ("file", "request"):
        seen = any(
            event["kind"] == "file"
            and (
                event["subject"] == focus["subject"]
                or (focus["sha256"] and event["sha256"] == focus["sha256"])
            )
            for event in history
        )
        priority.update(
            file_history=0.85 * seen,
            link_host=float(link),
            review_job=0.9 * (retry or not focus["host"]),
            destination=0.6 if not (link or retry) else 0.0,
        )
        # Route generic destination evidence toward more specific checks.
        for action, cue in (("link_host", link), ("review_job", retry)):
            routes.append((action, "destination") if cue else ("destination", action))
        if link and retry:
            routes.append(("link_host", "review_job"))
    elif kind == "socket":
        apps = [
            event["app"]
            for event in history
            if event["kind"] == kind and focus["ip"] and event["ip"] == focus["ip"]
        ]
        changed = not focus["app"] or (bool(apps) and focus["app"] not in apps)
        priority.update(applications=float(changed), destination=0.7 * (not apps))
        if changed:
            routes.append(("applications", "destination"))
    elif kind == "interface" and focus["duration_ms"] and not gaps:
        rates = [
            event["sent"] / event["duration_ms"]
            for event in history
            if event["kind"] == kind
            and event["subject"] == focus["subject"]
            and event["duration_ms"]
        ]
        if len(rates) >= 3:
            rate = focus["sent"] / focus["duration_ms"]
            priority["baseline"] = float(rate > 4 * statistics.median(rates))
            routes.append(("baseline", "applications"))
    return priority, routes


def replay(events, logits, allowed, incumbent, extended, timings):
    labels = [name for name, valid in zip(ACTIONS, allowed, strict=True) if valid]
    start = perf_counter_ns()
    priority, routes = evidence(events, extended)
    fact_time = perf_counter_ns() - start
    choice = {}
    for arm in VARIANTS:
        start = perf_counter_ns()
        # Freeze the calibrated WAIT decision for the neural rank-only comparison.
        # Pure algorithm arms make their own deferral decision.
        names = labels
        if arm in ("current", "repeat", "hybrid", "hybrid_flat"):
            names = (
                ["wait"] if incumbent == WAIT else [a for a in labels if a != "wait"]
            )
        scores = [logits[ACTIONS.index(a)] for a in names]
        facts = [priority.get(a, 0.0) for a in names]
        edges = [
            (names.index(a), names.index(b))
            for a, b in routes
            if a in names and b in names
        ]
        # Hold fixed the 55/45 logit and fact blend, removing only cross-node edges.
        if arm == "hybrid_flat":
            idx = choose("hybrid", scores, facts, [])
        else:
            idx = choose(arm, scores, facts, edges)
        choice[arm] = names[idx]
        cost = perf_counter_ns() - start
        timings[arm].append((cost + (0 if arm == "current" else fact_time)) / 1000)
    if choice["current"] != ACTIONS[incumbent]:
        raise AssertionError("Vigil checkpoint prediction drift")
    return choice


def summarize(rows, predictions, masks, timings):
    totals = {}
    for arm in VARIANTS:
        counts = Counter(
            {
                "total": 0,
                "exact": 0,
                "missed_actions": 0,
                "wrong_tool": 0,
                "unnecessary_actions": 0,
                "ineligible": 0,
                "abstentions": 0,
                "rescued": 0,
                "regressed": 0,
                "expected_links": 0,
                "recovered_links": 0,
                "unexpected_link_choices": 0,
            }
        )
        for row, choices, mask in zip(rows, predictions, masks, strict=True):
            desired = row["desired"]
            picked = choices[arm]
            success = picked in desired
            required = "wait" not in desired
            baseline = choices["current"] in desired
            counts.update(
                total=1,
                exact=success,
                abstentions=picked == "wait",
                rescued=success and not baseline,
                regressed=baseline and not success,
                missed_actions=required and picked == "wait",
                wrong_tool=required and picked != "wait" and not success,
                unnecessary_actions=not required and picked != "wait",
                ineligible=not mask[ACTIONS.index(picked)],
                expected_links=desired == ("link_host",),
                recovered_links=desired == ("link_host",) and picked == "link_host",
                unexpected_link_choices=picked == "link_host" and not success,
            )
        counts["accuracy"] = counts["exact"] / counts["total"]
        counts["rerank_p95_us"] = round(float(np.percentile(timings[arm], 95)), 2)
        totals[arm] = dict(counts)
    return totals


def evaluate(rows, artifact, extended=False):
    histories = [row["observations"] for row in rows]
    inputs = np.stack([encode(events) for events in histories])
    masks = np.array([eligible(events[-1]) for events in histories])
    weights = {k: np.array(v) for k, v in artifact["weights"].items()}
    logits = forward(inputs, weights)[0]
    expected = predict(logits, masks, artifact["threshold"])
    timings = {arm: [] for arm in VARIANTS}
    choices = [
        replay(events, scores, mask, selected, extended, timings)
        for events, scores, mask, selected in zip(
            histories, logits, masks, expected, strict=True
        )
    ]
    totals = summarize(rows, choices, masks, timings)
    if any(v["ineligible"] for v in totals.values()):
        raise AssertionError("unsupported action")
    if any(c["native"] != c["written"] for c in choices):
        raise AssertionError("written and native selection diverged")
    digest = hashlib.sha256()
    for row in rows:
        digest.update(serialized(row).encode())
    changed = rescued = regressed = 0
    for row, decision in zip(rows, choices, strict=True):
        flat = decision["hybrid_flat"]
        graph = decision["hybrid"]
        changed += flat != graph
        rescued += graph in row["desired"] and flat not in row["desired"]
        regressed += graph not in row["desired"] and flat in row["desired"]
    return {
        "arms": totals,
        "panel_sha256": digest.hexdigest(),
        "edge_effect": {"changed": changed, "rescued": rescued, "regressed": regressed},
        "decisions_sha256": hashlib.sha256(serialized(choices).encode()).hexdigest(),
    }


def run():
    checkpoint = (MODEL / "v1.json").read_bytes()
    digest = hashlib.sha256(checkpoint).hexdigest()
    pin = json.loads((TRAINER / "evaluation.json").read_text())
    artifact = json.loads(checkpoint)
    if (
        digest != pin["model_sha256"]
        or artifact["actions"] != list(ACTIONS)
        or artifact["features"] != list(FEATURES)
    ):
        raise ValueError("Unexpected Vigil checkpoint or schema")
    legacy = [episode("holdout", i) for i in range(SPLITS["holdout"][1])]
    for row in legacy:
        row["desired"] = (row["desired_action"],)
    regression = evaluate(legacy, artifact)
    for key, value in pin["holdout"]["results"]["watch"].items():
        if key != "correct_actions" and regression["arms"]["current"][key] != value:
            raise AssertionError(f"Vigil holdout mismatch for {key}")
    stress = {}
    for multiplier in SIZES:
        rows = [chronology(i, multiplier) for i in range(CASES)]
        stress[f"{multiplier}x"] = {
            "prior_arrivals": 32 * multiplier,
            "same_window": evaluate(rows, artifact),
            "extra_summary": evaluate(rows, artifact, True),
        }
    return {
        "checkpoint_sha256": digest,
        "seed": STRESS_SEED,
        "numpy": np.__version__,
        "status": "synthetic open regression only",
        "threshold": artifact["threshold"],
        "timing": "p95 Python rerank in microseconds, excludes batched GRU and encoding. "
        "Extra summary includes replay reconstruction. No native latency claim.",
        "summary_additional_budget_bytes": HISTORY_BYTES,
        "holdout": regression,
        "challenge": evaluate(panel(), artifact),
        "chronology": stress,
    }


if __name__ == "__main__":
    print(json.dumps(run(), indent=2, sort_keys=True, allow_nan=False))
