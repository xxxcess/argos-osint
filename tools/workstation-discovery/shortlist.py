"""Frozen pursuit rerankers for the Workstation-Lab three-field shortlist.

Fitting never touches the new tables. Every arm preserves all original options.
For usage, source hashes and interpretation see README.md.
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import json
import statistics
import subprocess
import time
from collections import Counter, defaultdict
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from threadpoolctl import threadpool_limits

import real_panel as panel
from projection import View

ROOT = Path(__file__).resolve().parent / "shortlist_results"
SEEDS = (42, 137, 941)
ARMS = ("cached", "single", "mean", "unanimous", "selective")
PROTOCOL = "a6ffd7c11b85df959f3f60cb3b46575487452ea613078f46130572d7f8b62c89"
MANIFEST = "b136a5d96ea47294edca4b030904c810c71983642d294b391f34b8004dfb42fc"


def order(recurring, scores, method):
    """Return a permutation. Ties preserve original priority."""
    if method not in ARMS:
        raise ValueError(method)
    ids = list(range(len(recurring)))
    if len(ids) < 2 or method == "cached":
        return ids
    scores = np.asarray(scores, dtype=float)
    if scores.shape != (1 if method == "single" else len(SEEDS), len(ids)):
        raise ValueError("Unexpected score shape")
    if not np.isfinite(scores).all():
        return ids

    def ranked(v):
        return sorted(ids, key=lambda j: (recurring[j], v[j]), reverse=True)

    if method in ("mean", "single"):
        return ranked(scores.mean(axis=0))
    votes = Counter()
    for v in scores:
        first = ranked(v)[0]
        if first and (method == "unanimous" or v[first] - v[0] >= 0.10 - 1e-12):
            votes[first] += 1
    required = 3 if method == "unanimous" else 2
    for winner, count in votes.items():
        if count >= required:
            return [winner, *(i for i in ids if i != winner)]
    return ids


@dataclass
class Reranker:
    """Train once and call predict(header, rows) on a single 60–80-row window."""

    views: list
    y: np.ndarray

    @classmethod
    def fit(cls, train):
        features, y = [], []
        for spec, _, _, header, body in train:
            if spec.get("split") != "train":
                raise ValueError("Only historical training sources may be fitted")
            truth = panel.lab.oracle(spec, header, body)["mix"]
            p = panel.pool(header, body, True)
            features.extend(p.features)
            y.extend(k in truth for k in p.keys)
        if len(y) != 505 or sum(y) != 226:
            raise ValueError("Expected the unchanged historical training panel")
        x = np.asarray(features, float)
        return cls(
            [View("pursuit", seed).fit(x) for seed in SEEDS], np.asarray(y, float)
        )

    def predict(self, header, rows, method="cached"):
        """Compute and reorder the cached three choices. No answers are inputs."""
        return self.batch([(header, rows)], method)[0]

    def rerank(self, pool, choices, method="cached"):
        """Reorder an existing shortlist against a feature-bearing real_panel.Pool."""
        return self._score([(pool, choices)], method)[0]

    def batch(self, windows, method, audit=None):
        prepared = []
        for header, body in windows:
            p = panel.pool(header, body, method != "cached")
            prepared.append((p, panel.choose(p)))
        return self._score(prepared, method, audit)

    def _score(self, prepared, method, audit=None):
        if method not in ARMS:
            raise ValueError(method)
        flat, spans = [], []
        for p, choices in prepared:
            if len(choices) > 3 or len(set(choices)) != len(choices):
                raise ValueError("Expected at most three distinct candidate triples")
            ids = [p.keys.index(c) for c in choices]
            start = len(flat)
            if len(ids) > 1 and method != "cached":
                flat.extend(p.features[i] for i in ids)
            spans.append((start, len(flat), [p.recurring[i] for i in ids]))
        scores = None
        if flat:
            q = np.asarray(flat, dtype=float)
            views = self.views[:1] if method == "single" else self.views
            scores = np.vstack(
                [
                    panel.readout((v.coords, v.groups), v.transform(q), self.y)
                    for v in views
                ]
            )
        output = []
        for (_, choices), (start, stop, rec) in zip(prepared, spans, strict=True):
            votes = scores[:, start:stop] if start < stop else []
            perm = order(rec, votes, method)
            ordered = [choices[i] for i in perm]
            if set(ordered) != set(choices) or len(ordered) != len(choices):
                raise AssertionError("Shortlist changed")
            if rec and rec[0] and not rec[perm[0]]:
                raise AssertionError("Recurring priority lost")
            output.append(ordered)
            if audit is not None:
                audit.append(
                    {
                        "recurring": rec,
                        "scores": np.asarray(votes).tolist(),
                        "permutation": perm,
                    }
                )
        return output


def row_digest(row):
    return panel.digest(
        json.dumps(row, ensure_ascii=False, separators=(",", ":")).encode()
    )


def manifest():
    spec = (ROOT / "fresh_sources.json").read_bytes()
    if (
        panel.digest(spec) != MANIFEST
        or panel.digest((ROOT / "protocol.md").read_bytes()) != PROTOCOL
    ):
        raise ValueError("The study design has changed")
    return json.loads(spec)


def normalize(spec, header, rows):
    """Apply the predeclared date conversion and deterministic date sampling."""
    mode = spec["normalize"]
    data = defaultdict(list)
    h = header + ["date"] if mode == "ymd" else header
    date_ix = h.index(spec["roles"]["date"][0])
    for row in rows:
        raw_hash = row_digest(row)
        if mode == "ex_apple" and row[h.index("Symbol")] == "AAPL":
            continue
        if mode == "ymd":
            day = dt.date(*(int(row[h.index(k)]) for k in ("year", "month", "day")))
            row = [*row, day.isoformat()]
        elif mode == "iso_week":
            year, week = row[date_ix].split(" W")
            day = dt.date.fromisocalendar(int(year), int(week), 1)
        elif mode == "mdy":
            day = dt.datetime.strptime(row[date_ix].split()[0], "%m/%d/%Y").date()
        else:
            day = dt.date.fromisoformat(row[date_ix])
        row[date_ix] = day.isoformat()
        data[day].append((raw_hash, row))
    limit = 12 if mode == "iso_week" else 4
    chosen = [v for day in sorted(data) for _, v in sorted(data[day])[:limit]][:1600]
    if not all(field in h for fields in spec["roles"].values() for field in fields):
        raise ValueError("Unknown requested field")
    return h, chosen


def fresh_windows(cache, old_cache, historical, fetch):
    old_specs = json.loads((panel.BASE / "sources.json").read_text())
    used_urls = {s["url"] for s in old_specs}
    used_names = {s["name"] for s in old_specs}
    used_files = {panel.digest((old_cache / name).read_bytes()) for name in used_names}
    used_rows = {
        row_digest(r[1:] if h[0] == "rownames" else r)
        for _, _, _, h, rows in historical
        for r in rows
    }
    checks, blocks = [], []
    for spec in manifest():
        name = spec["name"]
        file = cache / name
        if fetch and not file.exists():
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
        checksum = panel.digest(file.read_bytes())
        if checksum != spec["sha256"]:
            raise ValueError("Raw hash mismatch for " + name)
        if checksum in used_files or spec["url"] in used_urls or name in used_names:
            raise ValueError("Source overlap for " + name)
        used_names.add(name)
        used_files.add(checksum)
        used_urls.add(spec["url"])
        with file.open(encoding="utf-8-sig", newline="") as fh:
            reader = csv.reader(fh)
            h, rows = normalize(spec, next(reader), reader)
        windows = [rows[i : i + 80] for i in range(0, len(rows) - 59, 80)]
        tokens = {
            row_digest(r[1:] if h[0] == "rownames" else r)
            for block in windows
            for r in block
        }
        if used_rows.intersection(tokens):
            raise ValueError("Exact row overlap for " + name)
        used_rows.update(tokens)
        blocks.extend((spec, name, 80 * i, h, b) for i, b in enumerate(windows))
        checks.append(
            {
                "source": name,
                "hash": checksum,
                "rows": sum(map(len, windows)),
                "blocks": len(windows),
                "exact_row_overlap": 0,
                "normalized_sha256": row_digest([h, windows]),
            }
        )
    return blocks, checks


def summarize(rows, method, source=None):
    sel = [r for r in rows if source is None or r["source"] == source]
    prior = [r for r in sel if r["arm"] == "cached"]
    arm = [r for r in sel if r["arm"] == method]
    gains = losses = moved = 0
    for prev, now in zip(prior, arm, strict=True):
        if (prev["hit"], prev["valid"], prev["shown"]) != (
            now["hit"],
            now["valid"],
            now["shown"],
        ):
            raise AssertionError("Shortlist quality changed")
        gains += now["first"] > prev["first"]
        losses += now["first"] < prev["first"]
        moved += json.loads(now["choices"])[:1] != json.loads(prev["choices"])[:1]
    return dict(
        arm=method, **panel.summary(arm), gains=gains, losses=losses, moved=moved
    )


def evaluate(model, blocks, label, repeats, out):
    windows = [(h, r) for _, _, _, h, r in blocks]
    output, evidence = {}, []
    for method in ARMS:
        audit = []
        output[method] = model.batch(windows, method, audit)
        for (_, source, block, _, _), receipt in zip(blocks, audit, strict=True):
            evidence.append(dict(source=source, block=block, method=method, **receipt))
        if label == "historical" and method == "cached":
            panel.check_prior(blocks, output[method])
        if not all(
            set(a) == set(b)
            for a, b in zip(output["cached"], output[method], strict=True)
        ):
            raise AssertionError("List membership changed")
    timings = []
    for j in range(repeats):
        offset = (j * 2) % len(ARMS)
        for method in ARMS[offset:] + ARMS[:offset]:
            t0 = time.process_time_ns()
            pred, wall = panel.timed(lambda method=method: model.batch(windows, method))
            cpu = (time.process_time_ns() - t0) / 1e6
            if pred != output[method]:
                raise AssertionError("Unstable predictions")
            timings.append(
                {
                    "arm": method,
                    "repeat": j,
                    "cpu_ms": round(cpu, 3),
                    "wall_ms": round(wall, 3),
                }
            )
    # No test labels are consulted until this point.
    rows = panel.score(blocks, output)
    total, by_source = [], []
    for method in ARMS:
        metrics = summarize(rows, method)
        for key in ("wall_ms", "cpu_ms"):
            med = statistics.median(t[key] for t in timings if t["arm"] == method)
            metrics[key + "_per_block"] = round(med / len(blocks), 5)
        total.append(metrics)
        for s in sorted({r["source"] for r in rows}):
            by_source.append(dict(source=s, **summarize(rows, method, s)))
    for part, data in [
        ("totals", total),
        ("by_source", by_source),
        ("decisions", rows),
        ("timings", timings),
    ]:
        panel.dump(out / f"{label}_{part}.csv", data)
    (out / f"{label}_audit.jsonl").write_text(
        "".join(json.dumps(r) + "\n" for r in evidence)
    )
    print(label, json.dumps(total), flush=True)


def main(args):
    args.out.mkdir(exist_ok=True, parents=True)
    old = list(panel.windows(args.old_cache, args.fetch))
    train = [b for b in old if b[0]["split"] == "train"]
    test = [b for b in old if b[0]["split"] == "test"]
    fresh, checks = fresh_windows(args.fresh_cache, args.old_cache, old, args.fetch)
    panel.dump(args.out / "independence.csv", checks)
    model, fit_ms = panel.timed(lambda: Reranker.fit(train))
    print("Fitted", len(train), "windows in", fit_ms, "ms", flush=True)
    run = {
        "seeds": SEEDS,
        "protocol": PROTOCOL,
        "sources": MANIFEST,
        "fit_ms": fit_ms,
        "train_candidates": len(model.y),
        "train_positive": int(model.y.sum()),
        "train_blocks": len(train),
        "repeat_count": args.repeats,
    }
    (args.out / "run.json").write_text(json.dumps(run, indent=2) + "\n")
    evaluate(model, fresh, "fresh", args.repeats, args.out)
    evaluate(model, test, "historical", args.repeats, args.out)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("old_cache", type=Path)
    cli.add_argument("fresh_cache", type=Path)
    cli.add_argument("--fetch", action="store_true")
    cli.add_argument("--out", type=Path, default=ROOT)
    cli.add_argument("--repeats", type=int, default=3)
    options = cli.parse_args()
    if options.repeats < 3:
        cli.error("Use at least three timing passes")
    with threadpool_limits(limits=1):
        main(options)
