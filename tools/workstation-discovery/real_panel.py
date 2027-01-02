"""Retrospective field-selection test on Workstation-Lab's pinned 29 CSVs.

This evaluates the earlier Python research baseline. It is separate from the
current bundled Studio lens-ranking benchmark. See README.md.
"""

from __future__ import annotations

import csv
import hashlib
import json
import math
import subprocess
import time
from dataclasses import dataclass
from itertools import islice, product
from pathlib import Path

import numpy as np
from scipy.spatial.distance import cdist

from real import profile as lab

BASE = Path(__file__).resolve().parent / "real"
WEIGHTS = json.loads((BASE / "model.json").read_text())
FROZEN = "e3862ca5d8b21c9cf836700a371a75d951c41369ce378fc8bc16c859add0be9d"


def digest(b):
    return hashlib.sha256(b).hexdigest()


def windows(cache: Path, fetch=False):
    for spec in json.loads((BASE / "sources.json").read_text()):
        file = cache / spec["name"]
        if not file.exists() and fetch:
            cache.mkdir(exist_ok=True, parents=True)
            subprocess.run(
                [
                    "curl",
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--max-time",
                    "90",
                    "--retry",
                    "2",
                    "-o",
                    str(file),
                    spec["url"],
                ],
                check=True,
            )
        initial = spec["panel"] == "initial"
        extra = spec["panel"] == "extra"
        if not initial and digest(file.read_bytes()) != spec["sha256"]:
            raise ValueError("Original file hash mismatch on " + spec["name"])
        encoding = "latin1" if spec["name"] == "saferparks.csv" else "utf-8-sig"
        with file.open(encoding=encoding, newline="") as fh:
            rows = csv.reader(fh)
            if initial:
                data = list(islice((r for r in rows if r), 1601))
                hsh = digest(
                    json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode()
                )
                if hsh != spec["header_and_sample_sha256"]:
                    raise ValueError("Sample hash mismatch on " + spec["name"])
                header, *body = data
            else:
                header = next(rows)
                body = list(rows if extra else islice(rows, 1600))
        if not all(k in header for roles in spec["roles"].values() for k in roles):
            raise ValueError("Invalid rubric for " + spec["name"])
        if spec["name"] == "taxis.csv":
            for row in body:
                row[:2] = [v[:10] for v in row[:2]]
        for i in range(0, len(body) - 59, 80):
            key = spec["name"][:-4] if extra else spec["name"]
            yield spec, key, i // 80 if initial else i, header, body[i : i + 80]


@dataclass
class Pool:
    keys: list
    recurring: list
    features: list


def pool(header, rows, features):
    """Reproduce search.py's cached ranking, exposing its full ordered pool."""
    dates, groups, measures = lab.eligible(lab.profile(header, rows), True)
    if not dates or not groups or not measures:
        return Pool([], [], [])

    def role(c, k):
        z = sum(a * b for a, b in zip(WEIGHTS[k], [1.0, *c.features()], strict=True))
        return -math.log1p(math.exp(-z))

    gs = {g.key: role(g, "group") for g in groups}
    ms = {m.key: role(m, "measure") for m in measures}
    vectors = (
        {c.key: c.features() for c in dates + groups + measures} if features else {}
    )
    masks = {
        m.key: None if m.num == len(m.values) else bytes(x is not None for x in m.nums)
        for m in measures
    }
    checks = {}
    found = []
    for d, m, g in product(dates, measures, groups):
        key = d.key, g.key, m.key
        if len(set(key)) != 3:
            continue
        ck = (d.key, g.key, masks[m.key])
        if ck not in checks:
            checks[ck] = lab.support(d, g, m)
        if checks[ck] is None:
            continue
        rec, joint = checks[ck]
        pri = gs[g.key] + ms[m.key]
        rank = (rec, pri, m.support[:2], joint, g.dist <= 6)
        # The input features use observed column profiles and joint support only.
        # Never include the source, target, field name, position or prior rank.
        v = (
            [*vectors[d.key], *vectors[g.key], *vectors[m.key], rec, joint / 20]
            if features
            else []
        )
        found.append((rank, key, v))
    found.sort(key=lambda item: item[0], reverse=True)
    return Pool([x[1] for x in found], [x[0][0] for x in found], [x[2] for x in found])


def choose(p, scores=None):
    """Same support preference and three-role novelty rule for every arm."""
    order = list(range(len(p.keys)))
    if scores is not None:
        order.sort(key=lambda i: (p.recurring[i], scores[i]), reverse=True)
    out = []
    while order and len(out) < 3:

        def novelty(i):
            return sum(all(p.keys[j][k] != p.keys[i][k] for j in out) for k in range(3))

        ix = max(order, key=novelty) if out else order[0]
        out.append(ix)
        order.remove(ix)
    return [p.keys[i] for i in out]


def readout(ref, query, target):
    """15 nearest training candidates, with a deterministic tie rule.

    Give a known cluster's training success rate one quarter of the vote. Noise and unknown clusters get no adjustment.
    """
    z, groups = ref
    q, g = query
    d = cdist(q, z, metric="sqeuclidean")
    ix = np.argsort(d, axis=1, kind="stable")[:, :15]
    value = target[ix].mean(axis=1)
    for group in np.unique(groups):
        if group >= 0:
            value[g == group] = (
                0.75 * value[g == group] + 0.25 * target[groups == group].mean()
            )
    return value


def timed(fn):
    t = time.perf_counter_ns()
    value = fn()
    return value, (time.perf_counter_ns() - t) / 1e6


def dump(path, rows):
    with path.open("w", newline="") as fh:
        writer = csv.DictWriter(fh, fieldnames=rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)


def score(blocks, choices):
    answers = []
    for i, (spec, source, block, h, r) in enumerate(blocks):
        truth = lab.oracle(spec, h, r)["mix"]
        reachable = bool(truth.intersection(pool(h, r, False).keys))
        for name, output in choices.items():
            pred = output[i]
            first = bool(pred and pred[0] in truth)
            valid = sum(t in truth for t in pred)
            answers.append(
                {
                    "arm": name,
                    "source": source,
                    "block": block,
                    "rows": len(r),
                    "eligible": int(bool(truth)),
                    "reachable": int(reachable),
                    "offered": int(bool(pred)),
                    "first": int(first),
                    "correct": int(first or not (truth or pred)),
                    "hit": int(valid > 0),
                    "valid": valid,
                    "shown": len(pred),
                    "choices": json.dumps(pred),
                    "accepted": json.dumps(sorted(truth)),
                }
            )
    return answers


def summary(rows):
    counts = {
        k: sum(r[k] for r in rows)
        for k in [
            "rows",
            "eligible",
            "reachable",
            "offered",
            "first",
            "correct",
            "hit",
            "valid",
            "shown",
        ]
    }

    def ratio(k, den):
        return round(counts[k] / counts[den], 6) if counts[den] else ""

    return dict(
        blocks=len(rows),
        **counts,
        top1_accuracy=round(counts["correct"] / len(rows), 6),
        top1_precision=ratio("first", "offered"),
        list_precision=ratio("valid", "shown"),
        top1_hit=ratio("first", "eligible"),
        top3_hit=ratio("hit", "eligible"),
    )


def check_prior(test, output):
    records = [(s, i, o) for (_, s, i, _, _), o in zip(test, output, strict=True)]
    if digest(json.dumps(sorted(records), separators=(",", ":")).encode()) != FROZEN:
        raise AssertionError("Prior Workstation-Lab three-role list parity failed")
