"""Synthetic review panels. Only bounded, observable evidence enters the policy."""
from collections import Counter, defaultdict
from dataclasses import dataclass, replace
from importlib.util import module_from_spec, spec_from_file_location
from itertools import combinations
from pathlib import Path
from statistics import fmean
import sys

TOOLS = Path(__file__).resolve().parents[1]


def generator(folder):
    # Both generators are called scenarios.py. Keep their module identities distinct.
    spec = spec_from_file_location(folder.replace("-", "_"), TOOLS / folder / "scenarios.py")
    module = module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


tables = generator("dataset-scenarios")
watch = generator("watch-trainer")
FEATURES = ["support", "missing", "contrast", "history", "cost", "relationship",
            "temporal", "coverage"]
OUTPUTS = ["rank", "stop", "wait", "atlas", "pulse", "frontier", "synthesis"]
BUDGET = 4


@dataclass(frozen=True)
class Check:
    inputs: tuple
    useful: bool
    wait: bool = False

    @property
    def work(self):
        return round(self.inputs[4] * BUDGET)

    @property
    def recipes(self):
        # Proxy relevance on already verified results. No chart is published here.
        atlas, pulse = self.inputs[5:7]
        return (bool(self.useful and atlas), bool(self.useful and pulse),
                not self.useful, self.useful)


@dataclass(frozen=True)
class Panel:
    key: str
    family: str
    checks: tuple


def features(n, missing, contrast, history, work, link, temporal, coverage):
    return (min(1., n / 16), missing, contrast, min(1., history / 8),
            work / BUDGET, float(link), float(temporal), coverage)


def measure(records, left, right, mode):
    pairs = [(r[left], r[right]) for r in records if r[left] != "" and r[right] != ""]
    n = len(pairs)
    if not n:
        return 0, 0., 0
    if mode == "pair":
        counts = Counter(pairs)
        return n, (n - len(counts)) / n, sum(v >= 2 for v in counts.values())
    groups = defaultdict(list)
    for key, value in pairs:
        groups[key].append(float(value))
    # Require independent support on each side of a contrast.
    if mode == "time":
        ordered = sorted(pairs)
        pivot = ordered[n // 2][0]
        sides = [[float(v) for k, v in pairs if (k < pivot) == before]
                 for before in (False, True)]
    else:
        sides = list(groups.values())
    means = [fmean(g) for g in sides if len(g) >= 2]
    if len(means) < 2:
        return n, 0., len(means)
    high, low = max(means), min(means)
    return n, (high - low) / max(abs(high) + abs(low), 1.), len(means)


def comparisons(kinds):
    identifiers = [i for i, kind in enumerate(kinds) if kind == "identifier"]
    pairs = [(i, j, "pair") for i, j in combinations(identifiers, 2)]
    for i, key in enumerate(kinds):
        if key in ("date", "timestamp", "category", "boolean", "nullable_category"):
            for j, kind in enumerate(kinds):
                if kind in ("decimal", "integer", "derived_decimal", "binary"):
                    pairs.append((i, j, "time" if key in ("date", "timestamp") else "group"))
    return pairs[:12]


def table_checks(kinds, rows):
    sample = rows[:16]
    for left, right, mode in comparisons(kinds):
        n, contrast, _ = measure(sample, left, right, mode)
        if not n:
            continue
        observed = features(n, 1 - n / len(sample), contrast, 0,
                            1 + (mode == "pair") + (len(rows) > 256),
                            mode != "time", mode == "time", len(sample) / len(rows))
        # Recompute against every row, independently of sample support or planted intent.
        support, effect, groups = measure(rows, left, right, mode)
        yield Check(observed, support >= 8 and groups >= 2 and effect >= .10)


def synthetic_checks(source):
    # Choose the bounded probes on the original schema. Dropping fields
    # unused by the first twelve cannot change their order. Keep all core
    # fields because derived values depend on the original measure.
    probes = comparisons([kind for _, kind, _ in source.fields])
    if not probes:
        return ()
    needed = {i for left, right, _ in probes for i in (left, right)}
    fields = tuple(field for i, field in enumerate(source.fields)
                   if i in needed or field[0] in tables.TYPES)
    rows = list(replace(source, fields=fields).rows())
    return tuple(table_checks([kind for _, kind, _ in fields], rows))


def workstation(limit):
    for index in range(limit):
        source = tables.scenario(index)
        checks = synthetic_checks(source)
        split = "holdout" if source.split == "test" else source.split
        yield split, Panel(f"{source.domain}/{index}", source.family, checks)


def past(events):
    focus = events[-1]
    return [r for r in events[:-1] if r["id"] < focus["id"]
            and 0 <= focus["at_ms"] - r["at_ms"] <= 3_600_000][-32:]


def retained_checks(events):
    """Read-only corroboration probes. A shared key does not imply a transfer."""
    focus = events[-1]
    history = past(events)
    gap = any(r["kind"] == "gap" for r in history)
    for action, legal in zip(watch.ACTIONS, watch.eligible(focus)):
        if not legal or action == "wait":
            continue
        link = action in ("link_host", "file_history", "destination", "applications")
        key = {"link_host": "host", "file_history": "sha256",
               "destination": "host" if focus.get("host") else "ip",
               "applications": "ip"}.get(action, "subject")
        if not focus.get(key):
            continue
        related = [r for r in history if r.get(key) == focus[key]]
        same = [r for r in related if r["kind"] == focus["kind"]]
        cue = len(related) / max(1, len(history))
        if action == "baseline":
            rates = [r["sent"] / r["duration_ms"] for r in same if r["duration_ms"] > 0]
            if not rates or not focus["duration_ms"] or gap:
                continue
            rate = focus["sent"] / focus["duration_ms"]
            baseline = fmean(rates)
            cue = abs(rate - baseline) / max(rate + baseline, 1.)
            verified = len(rates) >= 3 and rate > baseline * 4
        elif action == "link_host":
            verified = any({r["kind"], focus["kind"]} == {"file", "request"}
                           and focus["at_ms"] - r["at_ms"] <= 600_000 for r in related)
        elif action == "applications":
            verified = bool(focus.get("app")) and any(
                r.get("app") and r["app"] != focus["app"] for r in same)
        elif action == "review_job":
            verified = any(focus.get("host") and r.get("host") == focus["host"]
                           and focus["at_ms"] - r["at_ms"] <= 15_000 for r in same)
        else:
            verified = bool(same)
        observed = features(len(history) + 1, float(gap), cue, len(same),
                            1 + link, link, not link, len(history) / (len(history) + 1))
        yield Check(observed, verified, gap or not history)


def vigil(limit):
    for split in ("train", "calibration", "holdout"):
        for index in range(min(limit, watch.SPLITS[split][1])):
            source = watch.episode(split, index)
            checks = tuple(retained_checks(source["observations"]))
            yield split, Panel(f"{source['source']}/{index}", source["scenario"], checks)
