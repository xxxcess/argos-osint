"""Exploratory cross-fit of a single choice at entry on paired lab rollouts."""
import argparse
from collections import Counter
import gzip
import json
from pathlib import Path
from time import thread_time_ns

import numpy as np

import labs

ARMS = ("parallel", "disconnected", "nearest")


def survey(public):
    """No outcomes, panel tags, mode names, scenario IDs or unreleased probes."""
    x, legal, adj, _ = labs.frame(public, None)
    cues = x[:labs.WAIT, :8][legal[:labs.WAIT]]
    if not len(cues):
        return np.array([1., *np.zeros(19)])
    degree = adj.sum(1)
    return np.r_[1., len(cues)/labs.WAIT, degree.mean()/labs.WAIT,
                 degree.max()/labs.WAIT, cues.mean(0), cues.std(0)]


def fit(rows):
    x = np.stack([r["x"] for r in rows]).astype(float)
    y = np.array([[r["arms"][a]["utility"] for a in ARMS] for r in rows])
    penalty = np.eye(x.shape[1])*2
    penalty[0, 0] = 0
    return np.linalg.solve(x.T@x+penalty, x.T@(y-y[:, :1]))


def first_choice(public, coef):
    return ARMS[int(np.argmax(survey(public)@coef))]


def main(folder):
    with gzip.open(folder/"episodes.jsonl.gz", "rt") as f:
        rows = [json.loads(line) for line in f]
    cases = {s.scenario_id: s for seed in labs.SEEDS for n in (1000, 1100)
             for s in labs.cases("heldout", seed+n, 48, shifted=n == 1100)}
    if len(rows) != len(cases) or {r["scenario"] for r in rows} != cases.keys():
        raise ValueError("incomplete schedule")
    for r in rows:
        s = cases[r["scenario"]]
        r["domain"] = s.domain
        r["public"] = tuple(s.new_episode().observe())
        r["x"] = survey(r["public"])
        r["ceiling"] = max(r["arms"][a]["utility"] for a in ARMS)
        r["choice"] = {}
    report = {}
    for domain in labs.DOMAINS:
        target = [r for r in rows if r["domain"] == domain]
        fits = {}
        for seed in labs.SEEDS:
            for name in ("opening", "transferred"):
                train = [r for r in rows if r["seed"] != seed and
                         (r["domain"] == domain) == (name == "opening")]
                coef = fit(train)
                fits[f"{name}_{seed}"] = dict(n=len(train), coef=coef.tolist())
                for r in target:
                    if r["seed"] == seed:
                        start = thread_time_ns()
                        a = first_choice(r["public"], coef)
                        added = (thread_time_ns()-start)/1e6
                        r["choice"][name] = a
                        original = r["arms"][a]
                        r["arms"][name] = dict(original,
                            latency=[original["latency"][0]+added, *original["latency"][1:]],
                            overhead=added)
        results = {"fits": fits}
        for panel in ("all", "fresh", "degraded"):
            group = [r for r in target if panel == "all" or r["panel"].endswith(panel)]
            measures = {}
            for a in (*ARMS, "learned", "opening", "transferred"):
                records = [r["arms"][a] for r in group]
                measures[a] = labs.summarize(records)
                if a in ("opening", "transferred"):
                    measures[a].update(choices=Counter(r["choice"][a] for r in group),
                                       overhead_ms=np.mean([v["overhead"] for v in records]))
            results[panel] = dict(metrics=measures, hindsight=np.mean([r["ceiling"] for r in group]),
                                  contrasts=sum(len({r["arms"][a]["utility"] for a in ARMS})>1
                                                for r in group))
        report[domain] = results
    (folder/"opening.json").write_text(json.dumps(report, indent=2, allow_nan=False)+"\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    main(parser.parse_args().folder)
