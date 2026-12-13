"""Analytical answer keys computed from the emitted fields, never model inputs."""
from collections import Counter
from datetime import date
from scenarios import TYPES


def answer(s, rows):
    indices = {role: i for i, (role, _, _) in enumerate(s.fields) if role in TYPES}
    family = s.family
    counts, sums = Counter(), Counter()
    first = last = maximum = None
    metric = None
    signature = {}
    total = 0
    for row in rows:
        total += 1
        if len(row) != len(s.fields):
            raise ValueError("ragged scenario")
        def get(role):
            return row[indices[role]]

        if family in ("within", "mix", "flat", "gap", "sparse", "hybrid"):
            week = (date.fromisoformat(get("time")) - s.epoch).days // 7
            group = get("group")
            counts[week, group] += 1
            sums[week, group] += float(get("value"))
            if family == "hybrid":
                key = (get("entity"), get("code"))
                signature[key] = signature.get(key, 0) + 1
        elif family == "trend":
            point = (get("stamp"), float(get("value")))
            first = point if first is None else min(first, point)
            last = point if last is None else max(last, point)
        elif family == "cycle":
            weekday = date.fromisoformat(get("time")).weekday()
            if signature.setdefault(weekday, int(get("count"))) != int(get("count")):
                raise ValueError("weekly pattern broken")
        elif family == "spike":
            point = (float(get("value")), get("key"))
            maximum = point if maximum is None else max(maximum, point)
        elif family == "missing":
            counts[get("group")] += get("value") == ""
        elif family == "duplicate":
            counts[get("key")] += 1
        elif family in ("paired", "conflict", "network"):
            other = get("partner" if family == "network" else "code")
            counts[get("entity"), other] += 1
        elif family == "hierarchy":
            counts["roots" if get("parent") == "" else "edges"] += 1
        elif family in ("leakage", "clean"):
            counts["disagreements"] += (get("flag") == "true") != bool(int(get("target")))
        elif family == "future":
            counts["after_cutoff"] += get("later") > get("time")
        elif family == "correlation":
            x, y = int(get("count")), float(get("value"))
            if y != 3 * x + .25:
                raise ValueError("affine relationship broken")
            metric = {"slope": 3, "intercept": .25}
        elif family == "segments":
            counts[get("group")] += 1
            sums[get("group")] += int(get("count"))
        else:
            raise ValueError(family)
    if total != s.size:
        raise ValueError("row count mismatch")
    if family in ("within", "mix", "flat", "gap", "sparse", "hybrid"):
        weeks = sorted({w for w, _ in counts})
        result = {"week_distance": weeks[-1] - weeks[0], "periods": []}
        for w in weeks:
            groups = {g: {"n": n, "mean": sums[k, g] / n}
                      for (k, g), n in sorted(counts.items()) if k == w}
            n = sum(x["n"] for x in groups.values())
            result["periods"].append({"n": n, "groups": groups,
                                      "mean": sum(sums[w, g] for g in groups) / n})
        if family == "hybrid":
            result["repeated_pairs"] = sum(v > 1 for v in signature.values())
        return result
    if family == "cycle":
        return {"weekday_values": [signature[i] for i in range(7)]}
    if family == "trend":
        return {"first": first[1], "last": last[1], "increasing": last[1] > first[1]}
    if family == "spike":
        return {"maximum": maximum[0], "record": maximum[1]}
    if family == "duplicate":
        return {"repeated_keys": sum(v > 1 for v in counts.values())}
    if family == "paired":
        return {"repeated_pairs": sum(v > 1 for v in counts.values())}
    if family == "conflict":
        distinct = Counter(e for e, _ in counts)
        return {"conflicting_entities": sum(v > 1 for v in distinct.values())}
    if family == "network":
        return {"distinct_edges": len(counts), "partners": len({p for _, p in counts})}
    if family == "segments":
        return {"means": {g: sums[g] / n for g, n in counts.items()}}
    return metric or dict(counts)
