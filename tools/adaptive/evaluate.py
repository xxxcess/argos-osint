"""Paired, cost-matched offline replay. No ground truth enters scoring."""
from collections import defaultdict
from math import exp, log2
from random import Random
from statistics import fmean

from panels import BUDGET


def control(panels, mode):
    for panel in panels:
        for check in panel.checks:
            n, missing, cue, past, cost, link, time, coverage = check.inputs
            score = {"cue": cue + past - missing,
                     "adaptive": (cue + n + past + coverage - missing) / cost,
                     "sweep": -cost}[mode]
            yield [score, -1., -1., link, time, missing, coverage]


def should_defer(scores, margin, observations):
    """A single candidate cannot terminate work on unrelated legal probes.

    A negative margin selects the full-budget comparator. No hidden outcome
    or subsequent arrival is available to this decision.
    """
    # A recorded contrast or prior matching event deserves verification even
    # when a model trained on different source families strongly prefers STOP.
    if len(observations) != len(scores):
        raise ValueError("missing candidate support")
    return (margin >= 0 and bool(scores)
            and all(x[2] == 0 and x[3] == 0 for x in observations)
            and all(rank < -margin and max(stop, wait) > margin
                    for rank, stop, wait, *_ in scores))


def replay(panel, scores, *, margin=None, per_work=False):
    checks = panel.checks
    total = sum(c.useful for c in checks)
    def priority(i):
        value = scores[i][0]
        if not per_work:
            return value
        # Keep the original logit for the independent stopping decision.
        return 1. / (1. + exp(max(-80., min(80., -value)))) / checks[i].work

    todo = sorted(range(len(checks)), key=priority, reverse=True)
    work = hits = first = 0
    stop = wait = False
    for position, index in enumerate(todo):
        check = checks[index]
        if work + check.work > BUDGET:
            continue
        if margin is None:
            defer = scores[index][2] > 0 or scores[index][1] > 0
            waiting = scores[index][2] > 0
        else:
            remaining = [i for i in todo[position:]
                         if checks[i].work <= BUDGET - work]
            defer = should_defer([scores[i] for i in remaining], margin,
                                 [checks[i].inputs for i in remaining])
            waiting = any(scores[i][2] > margin for i in remaining)
        if defer:
            wait = waiting
            stop = not wait
            break
        work += check.work
        if check.useful:
            hits += 1
            first = first or work
    # A proxy two-slot recipe ranking task on identical verified pools.
    # A recipe appears once and cannot survive without a supporting check.
    relevance = {}
    candidates = {}
    for check, score in zip(checks, scores, strict=True):
        for j, valid in enumerate(check.recipes):
            if valid:
                relevance[j] = relevance.get(j, 0) + 1
                candidates[j] = max(candidates.get(j, -float("inf")), score[j + 3])
    selected = sorted(candidates, key=candidates.get, reverse=True)[:2]
    ideal = sorted(relevance.values(), reverse=True)[:2]
    gain = sum(relevance[k] / log2(i + 2) for i, k in enumerate(selected))
    best = sum(v / log2(i + 2) for i, v in enumerate(ideal))
    return dict(hits=hits, work=work, hits_per_budget=hits / BUDGET,
                recall=hits / total if total else None,
                first_useful_work=first or None, stop=stop, wait=wait,
                false_stop=stop and hits < total, false_wait=wait and hits < total, empty=not checks,
                coverage=work > 0, recipe_slots=len(selected),
                recipe_ndcg=gain / best if best else None, recipe_regret=best - gain)


def summarize(rows):
    result = {"episodes": len(rows)}
    for key in rows[0]:
        values = [r[key] for r in rows if r[key] is not None]
        result[key] = fmean(values) if values else None
    result["hits_per_work"] = result["hits"] / result["work"] if result["work"] else None
    return result


def evaluate(panels, scores, *, margin=None, per_work=False):
    scores = iter(scores)
    rows = [replay(panel, [next(scores) for _ in panel.checks], margin=margin, per_work=per_work) for panel in panels]
    if next(scores, None) is not None:
        raise ValueError("score count differs from legal candidate count")
    return rows


def families(panels, rows):
    groups = defaultdict(list)
    for panel, row in zip(panels, rows, strict=True):
        groups[panel.family].append(row)
    return {name: summarize(group) for name, group in groups.items()}


def paired(left, right, repeats=1000):
    # Resample entire episodes rather than checks, preserving paired schedules.
    rng = Random(951)
    differences = [a["hits_per_budget"] - b["hits_per_budget"]
                   for a, b in zip(left, right, strict=True)]
    samples = sorted(fmean(rng.choices(differences, k=len(differences))) for _ in range(repeats))
    return {"delta_hits_per_budget": fmean(differences),
            "ci95": [samples[int(repeats * .025)], samples[int(repeats * .975)]]}

def calibrate_margin(panels, scores, *, per_work=False):
    """Minimize work without a premature STOP or WAIT on calibration cases."""
    for margin in (0., .5, 1., 2., 3., 4., 6., 8.):
        rows = evaluate(panels, scores, margin=margin, per_work=per_work)
        if not any(row["false_stop"] or row["false_wait"] for row in rows):
            return margin
    return -1.
