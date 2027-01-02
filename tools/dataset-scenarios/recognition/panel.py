"""Fixed, source-disjoint evaluation tasks. Keep raw examples out of checkpoints."""
import hashlib
import itertools
import json
import sys
import time
from urllib.parse import urlsplit
from collections import Counter
from pathlib import Path

import numpy as np

import entity_panel
import streams
from streams import week

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
from export_studio import contributions, LENSES
from fit_change_fallback import features

STUDENT = (ROOT / "services/api-host/models/students/analysis-deep-sets.json").read_bytes()
FALLBACK = json.loads((ROOT / "crates/argos-osint-core/src/analysis/change_fallback.json").read_text())
if hashlib.sha256(STUDENT).hexdigest() != FALLBACK["student"]:
    raise ValueError("Fallback mismatched to student")
MODEL = json.loads(STUDENT)


def prepare(directory, fetch, recording=None):
    observed = time.time_ns() // 1_000_000
    raw = (HERE / "sources.json").read_bytes()
    manifest = json.loads(raw)
    events = []
    if recording:
        if not fetch or any((directory / f).exists() for f in manifest):
            raise ValueError("Record only a fresh --fetch into an empty data directory")
        # The first URL appears in the manifest. A file's download origin
        # must never be treated as a URL observed inside that file.
        first = next(iter(manifest.values()))["url"]
        if first.encode() not in raw[:65536]:
            raise ValueError("Source URL outside the observed prefix")
        events.append(dict(kind="file", subject="sources.json", at_ms=observed,
                           host=urlsplit(first).hostname, sha256=hashlib.sha256(raw).hexdigest()))
    if fetch:
        import urllib.request
        directory.mkdir(parents=True, exist_ok=True)
    for file, source in manifest.items():
        path = directory / file
        if fetch and not path.exists():
            if recording:
                events.append(dict(kind="request", subject=file, at_ms=time.time_ns() // 1_000_000,
                                   host=urlsplit(source["url"]).hostname))
            with urllib.request.urlopen(source["url"], timeout=60) as response:
                data = response.read()
        else:
            data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != source["sha256"]:
            raise ValueError(f"Unexpected data for {file}")
        if not path.exists():
            path.write_bytes(data)
            if recording:
                events.append(dict(kind="file", subject=file, at_ms=time.time_ns() // 1_000_000,
                                   sha256=source["sha256"]))
    if recording:
        with recording.open("x") as output:
            for event in events:
                print(json.dumps(event), file=output)


def numeric(v):
    try:
        return np.isfinite(float(v))
    except ValueError:
        return False


def column(col, role):
    n = len(col)
    counts = Counter(v for v in col if v)
    weeks = sorted(set(map(week, col))) if role == 0 else []
    dated = len(weeks) >= 2 and weeks[-1] - weeks[-2] == 1
    return [sum(counts.values()) / n, sum(map(numeric, col)) / n, int(role == 0),
            len(counts) / n, sum(x for x in counts.values() if 2 <= x <= 24) / n,
            max(counts.values(), default=0) / n, int(dated),
            *[int(role == i) for i in range(5)]]


def pair(a, b):
    n = len(a)
    counts = Counter((x, y) for x, y in zip(a, b) if x and y)
    return [sum(counts.values()) / n, sum(c for (x, y), c in counts.items() if x == y) / n,
            sum(x for x in counts.values() if 2 <= x <= 24) / n,
            max(counts.values(), default=0) / n]


def reference(dates, tags, values, change):
    """#242 conditional score given a proposed triple, before UI routing."""
    fields = [dates, tags, list(map(str, values))]
    roles = (0, 1, 2) if change else (0, 4, -1)
    item = dict(lens=LENSES[0 if change else 2],
                columns=[column(col, r) for col, r in zip(fields, roles)],
                pairs=[pair(a, b) for a, b in itertools.combinations(fields, 2)])
    margin = sum(contributions(MODEL, item)) + MODEL["scorer"]["bias"][0] - MODEL["abstain_logit"]
    second = change and np.dot(features(item, margin), FALLBACK["weights"]) + FALLBACK["bias"] > 0
    return margin > 0, bool(second)


def cases(directory, split):
    for src, key, dates, groups, values, labels in streams.windows(directory, split):
        for index, group in enumerate(groups):
            locator = f"{key}-{index}"
            executable, common, stable = streams.week_audit(dates, group, values)
            neural, fallback = reference(dates, group, values, True)
            weeks = sorted(set(map(week, dates)))
            eligible = (len(weeks) >= 2 and weeks[-1] - weeks[-2] == 1
                        and sum(n >= 2 for k, n in Counter(group).items() if k) >= 2
                        and sum(bool(t) for t in group) >= 0.8 * len(group))
            legacy = eligible and (neural or fallback)
            early = eligible and executable and (neural or (fallback and common))
            x = streams.week_features(dates, group, values)
            yield "common", src, locator, x, common, legacy, early, executable
            if executable:
                yield "stability", src, locator, x, stable, legacy, early, common
        supported = streams.label_audit(dates, labels)
        proposed = reference(dates, labels, values, False)[0] and supported
        x = streams.readiness_features(dates, labels, values)
        # A deterministic check is sufficient for coverage. No learned override.
        yield "coverage", src, key, x, supported, proposed, proposed, supported
        if supported:
            a = len(values) * 3 // 5
            x = streams.readiness_features(dates[:a], labels[:a], values[:a])
            outcome = streams.generalizes(values, labels)
            yield "utility", src, key, x, outcome, proposed, proposed, True

    for src, partition, key, x, match in entity_panel.examples(directory, split):
        if partition == split:
            exact = bool(x[0])
            yield "match", src, key, x, match, exact, exact, x[1] >= .5 and x[8] > 0


def panel(directory, split):
    result = {}
    for task, src, key, features_, y, old, upstream, rule in cases(directory, split):
        rows = result.setdefault(task, [])
        rows.append((src, key, features_, y, old, upstream, rule))
    return {task: tuple(np.asarray(field) for field in zip(*rows)) for task, rows in result.items()}
