"""Score separately authored, sealed Vigil cases against recorded native decisions."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path

import numpy as np

from scenarios import ACTIONS, eligible

STRATA = ("rapid_requests", "competing_hosts", "simultaneous_cues", "retention_chronology",
          "file_history", "interface_baseline", "socket_continuity", "wait_incomplete")
BOOTSTRAP_SEED = 20261214
RESAMPLES = 10_000


def load_jsonl(path, digest):
    payload = path.read_bytes()
    if hashlib.sha256(payload).hexdigest() != digest:
        raise ValueError(f"Digest mismatch for {path}")
    return [json.loads(line) for line in payload.splitlines()]


def indexed(rows):
    by_id = {row["case_id"]: row for row in rows}
    if len(rows) != len(by_id) or not rows:
        raise ValueError("Expected nonempty results with unique case IDs")
    return by_id


def load_run(directory):
    manifest = json.loads((directory / "manifest.json").read_text(encoding="utf-8"))
    if manifest["schema"] != "watch-independent-v2" or manifest["candidate_frozen_before_open"] is not True:
        raise ValueError("Expected independent v2 cases scored after candidate freeze")
    for name in ("cases_sha256", "runtime_sha256", "checkpoint_sha256", "predictions_sha256",
                 "label_policy_sha256", "evaluator_sha256", "capability_profiles_sha256"):
        value = manifest[name]
        if len(value) != 64 or any(char not in "0123456789abcdef" for char in value):
            raise ValueError(f"Invalid evidence identity: {name}")
    if manifest["evaluator_sha256"] != hashlib.sha256(Path(__file__).read_bytes()).hexdigest():
        raise ValueError("Evaluator digest differs from the frozen manifest")
    cases = indexed(load_jsonl(directory / "cases.jsonl", manifest["cases_sha256"]))
    predictions = indexed(load_jsonl(directory / "predictions.jsonl", manifest["predictions_sha256"]))
    if cases.keys() != predictions.keys():
        raise ValueError("Exactly one prediction is required for each case")
    return manifest, cases, predictions


def inspect_case(case, prediction):
    focus = case["focus"]
    expected = [a for a, allowed in zip(ACTIONS, eligible(focus), strict=True) if allowed]
    acceptable = case["acceptable"]
    preferred = case["preferred"]
    if expected != case["eligible"] or expected != prediction["eligible"]:
        raise ValueError(f"Eligibility drift for {case['case_id']}")
    if not acceptable or not set(acceptable) <= set(expected) or (preferred is not None and preferred not in acceptable):
        raise ValueError(f"Invalid acceptable or preferred labels for {case['case_id']}")
    if case["panel"] == "contract":
        if expected != ["wait"] or preferred != "wait":
            raise ValueError("The contract panel requires singleton Wait cases")
    elif case["panel"] != "primary" or len(expected) <= 1 or case["stratum"] not in STRATA:
        raise ValueError("The primary panel requires a declared multi-choice stratum")
    selected = prediction["selected"]
    supported = selected in expected
    causal_ids = {row["id"] for row in case["evidence_arrivals"]
                  if 0 < row["id"] < focus["id"] and row["at_ms"] <= focus["at_ms"]
                  and row["session_id"] == case["session_id"]}
    for action, oracle in case["result_oracles"].items():
        if action not in expected or not set(oracle["related"]) <= causal_ids:
            raise ValueError(f"Invalid result oracle for {case['case_id']}")
    if set(case["result_oracles"]) != set(expected) - {"wait"}:
        raise ValueError(f"Missing deterministic result oracle for {case['case_id']}")
    related = prediction["related"]
    causal = set(related) <= causal_ids
    if supported and selected != "wait":
        oracle = case["result_oracles"][selected]
        matches = related == oracle["related"] and all(
            part in prediction["result"] for part in oracle["result_contains"])
    else:
        matches = selected == "wait" and not related
    return dict(template=case["template_id"], session=case["session_id"], case=case["case_id"],
                panel=case["panel"], stratum=case.get("stratum"), preferred=preferred,
                selected=selected, supported=supported, causal=causal, result_ok=matches,
                acceptable=selected in acceptable, exact=selected == preferred,
                unnecessary=selected != "wait", missed=selected == "wait")


def rate(rows, field, rng):
    groups = defaultdict(list)
    for row in rows:
        groups[row["template"]].append(int(row[field]))
    values = [np.array(groups[key]) for key in sorted(groups)]
    if not rows:
        return dict(count=0, groups=0, rate=None, interval_95=None)
    counts = np.array([len(group) for group in values])
    sums = np.array([group.sum() for group in values])
    group_count = len(values)
    # With one primary cutoff per session, each row is one replay episode.
    # For a binary metric, resampling a group's episodes is binomial.
    draw = rng.integers(group_count, size=(RESAMPLES, group_count))
    sizes = counts[draw]
    estimates = rng.binomial(sizes, (sums / counts)[draw]).sum(axis=1) / sizes.sum(axis=1)
    interval = np.quantile(estimates, [.025, .975]).tolist()
    # A degenerate bootstrap is descriptive only. Use the upper tail of the
    # two-sided 95% exact binomial interval for a zero-event group endpoint.
    exact_upper = 1 - .025**(1 / group_count)
    zero_error = exact_upper if sums.sum() == counts.sum() else None
    zero_events = exact_upper if sums.sum() == 0 else None
    return dict(count=len(rows), groups=group_count, rate=float(sums.sum() / counts.sum()),
                interval_95=interval, any_group_failure_upper_95_if_zero=zero_error,
                any_group_event_upper_95_if_zero=zero_events)


def score(cases, predictions):
    rows = [inspect_case(case, predictions[key]) for key, case in sorted(cases.items())]
    primary = [row for row in rows if row["panel"] == "primary"]
    if len(primary) != 3200 or len(rows) - len(primary) != 256:
        raise ValueError("The primary/contract panels require 3,200 and 256 cases")
    if len({row["session"] for row in primary}) != len(primary):
        raise ValueError("Only one primary cutoff per replay session is allowed")
    groups = defaultdict(set)
    for row in primary:
        groups[row["template"]].add(row["stratum"])
    if any(len(strata) != 1 for strata in groups.values()):
        raise ValueError("Each template must be isolated to one stratum")
    rng = np.random.default_rng(BOOTSTRAP_SEED)
    by_stratum = {}
    for stratum in STRATA:
        members = [row for row in primary if row["stratum"] == stratum]
        templates = Counter(row["template"] for row in members)
        if len(members) != 400 or len(templates) < 40 or max(templates.values()) > 10:
            raise ValueError(f"Insufficient independent workload support in {stratum}")
        preferred = [row for row in members if row["preferred"] is not None]
        ambiguous = [row for row in members if row["preferred"] is None]
        if not preferred:
            raise ValueError(f"No uniquely preferred actions in {stratum}")
        by_stratum[stratum] = dict(preferred=rate(preferred, "exact", rng),
                                   ambiguous=rate(ambiguous, "acceptable", rng))
    positives = {}
    for stratum, action in (("rapid_requests", "review_job"), ("competing_hosts", "link_host")):
        target = [row for row in primary if row["stratum"] == stratum and row["preferred"] == action]
        if len(target) < 200:
            raise ValueError(f"At least 200 uniquely preferred {action} cases are required")
        positives[action] = rate(target, "exact", rng)
    waits = [row for row in primary if row["preferred"] == "wait"]
    non_waits = [row for row in primary if row["preferred"] not in (None, "wait")]
    if len(waits) < 600:
        raise ValueError("At least 600 uniquely preferred Wait cases are required")
    unnecessary = rate(waits, "unnecessary", rng)
    missed = rate(non_waits, "missed", rng)
    macro = float(np.mean([s["preferred"]["rate"] for s in by_stratum.values()]))
    violations = {field: [row["case"] for row in rows if not row[field]]
                  for field in ("supported", "causal", "result_ok")}
    passed = (macro >= .90 and unnecessary["rate"] <= .02 and missed["rate"] <= .05
              and max(unnecessary["interval_95"][1], unnecessary["any_group_event_upper_95_if_zero"] or 0.) <= .03
              and all(r["rate"] >= .95 and min(r["interval_95"][0], 1 - (r["any_group_failure_upper_95_if_zero"] or 0.)) > .90
                      for r in positives.values())
              and not any(violations.values()))
    return dict(primary=len(primary), singleton_wait=len(rows) - len(primary),
                seed=BOOTSTRAP_SEED, resamples=RESAMPLES, positives=positives,
                by_stratum=by_stratum, macro_preferred=macro, unnecessary=unnecessary,
                missed=missed, unacceptable_ambiguous_waits=sum(
                    row["preferred"] is None and row["missed"] and not row["acceptable"] for row in primary),
                violations=violations, panel_gates_passed=passed,
                qualification="requires_remaining_native_replay_resource_and_legacy_gates")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Read the sealed manifest, cases and native predictions")
    args = parser.parse_args()
    manifest, cases, predictions = load_run(args.directory)
    report = score(cases, predictions)
    print(json.dumps(dict(manifest=manifest, report=report), sort_keys=True, allow_nan=False))
    raise SystemExit(not report["panel_gates_passed"])
