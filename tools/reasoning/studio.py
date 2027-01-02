"""Offline paired Dataset Studio replay using the bundled sampled v1 checkpoint.

Run as a script. K1 is the packaged proposal limit. K3 is a separate sensitivity
check. Both use the Rust planner, scorer and verifier. This isolates sampled
selection before any Embedded fallback. No app settings or user data are read.
"""

import argparse
import json
import math
import random
import sys
from collections import Counter, defaultdict
from dataclasses import replace
from datetime import date
from functools import lru_cache
from hashlib import sha256
from pathlib import Path

from engine import ARMS, choose

TOOLS = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(TOOLS / "dataset-scenarios"), str(TOOLS / "dataset-evaluation")]
import compare_sampled as real
import encode_policy as policy
import sealed_panel_report as panel
import truth


@lru_cache(maxsize=16)
def sample_indices(count):
    # Same one-based row IDs and smallest 64-bit hashes as Rust JointSample.
    def rank(i):
        return sha256(str(i + 1).encode()).digest()[:8]

    return sorted(range(count), key=rank)[:256]


def priority(proposal, sample):
    """Score only sampled, public row support. Never consult downstream labels."""
    indices = panel.parse_candidate_roles(proposal, range(len(sample[0])))
    if indices is None:
        return 0.0
    if proposal["lens"] == "entity_link_review":
        a, b = indices
        pairs = Counter((r[a], r[b]) for r in sample if r[a] and r[b])
        repeated = [(x, y) for (x, y), count in pairs.items() if count > 1]
        # Avoid promoting a single repeated constant or an ambiguous many-to-many join.
        if len(repeated) < 2:
            return 0.0
        consistency = min(len(set(col)) for col in zip(*pairs)) / len(pairs)
        return consistency * min(1.0, len(repeated) / 4)

    day, group, measure = indices
    weeks = defaultdict(Counter)
    for row in sample:
        if not row[group]:
            continue
        try:
            week = (date.fromisoformat(row[day][:10]).toordinal() - 1) // 7
            if math.isfinite(float(row[measure])):
                weeks[week][row[group]] += 1
        except ValueError:
            continue
    # Support across adjacent weeks in the same group. Long spans without
    # substantial overlap should not score like dense two-period comparisons.
    overlap = max(
        (
            sum((counts & weeks.get(w + 1, Counter())).values())
            for w, counts in weeks.items()
        ),
        default=0,
    )
    return 2 * overlap / len(sample)


def decisions(proposals, rows, cutoff):
    """The trainer censors rejected logits. Tie these with abstention, ordered first.

    A factual signal can override a sampled abstention in the research arms.
    Never propose a rejected plan or one that could not be scored.
    """
    allowed = [
        p
        for p in proposals
        if p["admitted"] and p["stage"] in ("above_cutoff", "below_cutoff")
    ]
    if not allowed:
        return dict.fromkeys(ARMS), 0, 0, None
    sample = [rows[i] for i in sample_indices(len(rows))]
    scores = [cutoff] + [
        p["score"] if p["score"] is not None else cutoff for p in allowed
    ]
    facts = [0.5] + [priority(p, sample) for p in allowed]
    fields = [set(p["fields"]) for p in allowed]
    edges = [
        (i, j)
        for i, left in enumerate(fields, 1)
        for j, right in enumerate(fields, 1)
        if i != j and left & right
    ]
    ids = [None] + [p["candidate_id"] for p in allowed]
    chosen = {arm: ids[choose(arm, scores, facts, edges)] for arm in ARMS}
    no_edges = ids[choose("hybrid", scores, facts, [])] if edges else chosen["hybrid"]
    return chosen, len(allowed), len(edges), no_edges


def run_batch(trainer, cases, cutoff):
    tables = [table for table, _, _ in cases]
    audited = panel._replay(
        trainer,
        real.BUNDLED,
        [json.dumps(t, separators=(",", ":")) for t in tables],
        [t["id"] for t in tables],
    )
    for (table, scenario, name), result in zip(cases, audited, strict=True):
        # Whitelist only information available before verification.
        keys = (
            "candidate_id",
            "fields",
            "lens",
            "stage",
            "score",
            "admitted",
            "primary",
        )
        visible = [{k: p[k] for k in keys} for p in result["candidates"]]
        picked = {}
        for budget, key in [("k1", "primary"), ("k3", "expanded")]:
            candidates = [p for p in visible if p["primary"] or budget == "k3"]
            picked[budget] = decisions(candidates, table["rows"], cutoff)
            baseline = (result[key] or {}).get("candidate_id")
            if picked[budget][0]["current"] != baseline:
                raise ValueError(
                    f"Rust baseline mismatch on table {table['id']}, {budget}"
                )
        # All choices now frozen. Only here use the labels and verifier output.
        expected = {}
        if scenario is not None:
            roles = {r: h for r, _, h in scenario.fields}
            facts = truth.answer(scenario, table["rows"])
            expected = {
                lens: policy.expected_roles(lens, roles, facts)
                for lens in policy.LENSES
            }
        by_id = {p["candidate_id"]: p for p in result["candidates"]}
        for budget, (selected, count, edges, no_edges) in picked.items():
            outcomes = {}
            for arm, cid in selected.items():
                if cid is None:
                    outcomes[arm] = "abstained"
                    continue
                p = by_id[cid]
                if not p["verified"]:
                    outcomes[arm] = "failed_verification"
                elif name.startswith("real/"):
                    outcomes[arm] = "verified_ungraded"
                elif (
                    expected.get(p["lens"]) is not None
                    and panel.parse_candidate_roles(p, table["fields"])
                    == expected[p["lens"]]
                ):
                    outcomes[arm] = "useful"
                else:
                    outcomes[arm] = "wrong_task"
            yield {
                "panel": name,
                "budget": budget,
                "id": table["id"],
                "rows": len(table["rows"]),
                "opportunity": any(expected.values()) if scenario else None,
                "candidates": count,
                "edges": edges,
                "selections": selected,
                "outcomes": outcomes,
                "hybrid_without_edges": no_edges,
            }


def paired_interval(records):
    """Re-sample complete schema IDs, keeping all sizes grouped."""
    deltas = defaultdict(int)
    for r in records:
        o = r["outcomes"]
        deltas[r["id"]] += (o["hybrid"] == "useful") - (o["current"] == "useful")
    rng = random.Random(1227)
    population = list(deltas.values())
    samples = sorted(
        sum(rng.choices(population, k=len(population))) * 100 / len(records)
        for _ in range(2000)
    )
    return [samples[49], samples[1949]]


def summarize(records):
    result = {}
    for arm in ARMS:
        counts = Counter(r["outcomes"][arm] for r in records)
        result[arm] = {
            "abstained": counts["abstained"],
            "useful": counts["useful"],
            "failed_verification": counts["failed_verification"],
            "wrong_task": counts["wrong_task"],
            "verified_ungraded": counts["verified_ungraded"],
            "changed": sum(
                r["selections"][arm] != r["selections"]["current"] for r in records
            ),
            "gained": sum(
                r["outcomes"][arm] == "useful" and r["outcomes"]["current"] != "useful"
                for r in records
            ),
            "lost": sum(
                r["outcomes"][arm] != "useful" and r["outcomes"]["current"] == "useful"
                for r in records
            ),
        }
    return {
        "cases": len(records),
        "opportunities": sum(bool(r["opportunity"]) for r in records),
        "with_candidates": sum(r["candidates"] > 0 for r in records),
        "with_edges": sum(r["edges"] > 0 for r in records),
        "arms": result,
        "changed_by_edges": sum(
            r["hybrid_without_edges"] != r["selections"]["hybrid"] for r in records
        ),
        "hybrid_minus_current_useful_pp_ci95": (
            paired_interval(records)
            if records[0]["panel"].startswith("synthetic/")
            else None
        ),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--trainer", type=Path, default=Path("target/agents/release/bbk-trainer")
    )
    parser.add_argument(
        "--output", type=Path, default=Path(".agent-scratch/reasoning/studio.json")
    )
    parser.add_argument("--schemas", type=int, default=200)
    args = parser.parse_args()
    if args.schemas <= 0:
        parser.error("positive schema count required")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    checkpoint = json.loads(real.BUNDLED.read_text())
    cutoff = checkpoint["threshold"]
    if (
        checkpoint["schema"] != "profile-bottom-k-v1"
        or checkpoint["sample_rows"] != 256
    ):
        raise ValueError("expected the sampled v1 checkpoint")
    records = []
    for scale in (1, 2, 5, 10):
        for offset in range(0, args.schemas, 10):
            cases = []
            for idx in range(offset, min(offset + 10, args.schemas)):
                # Beyond the existing 0..1999 panel. Same families across sizes.
                case = replace(panel.sealed_scenario(4000 + idx), size=257 * scale)
                table = {
                    "id": case.index,
                    "fields": case.columns,
                    "rows": [list(map(str, row)) for row in case.rows()],
                }
                cases.append((table, case, f"synthetic/{scale}x"))
            records.extend(run_batch(args.trainer, cases, cutoff))
        print(f"Completed {scale}x", flush=True)
    controls = [panel.ineligible_table(i, 0) for i in range(4)]
    records.extend(
        run_batch(
            args.trainer,
            [
                ({k: t[k] for k in ("id", "fields", "rows")}, None, "control")
                for t in controls
            ],
            cutoff,
        )
    )
    tables, excluded = real.snapshots()
    records.extend(
        run_batch(
            args.trainer,
            [(table, None, "real/" + name) for name, table in tables.items()],
            cutoff,
        )
    )
    summary = {}
    for budget in ("k1", "k3"):
        summary[budget] = {}
        for group in (
            "synthetic",
            "synthetic/1x",
            "synthetic/2x",
            "synthetic/5x",
            "synthetic/10x",
            "control",
            "real",
        ):
            selected = [
                r
                for r in records
                if r["budget"] == budget
                and (r["panel"] == group or r["panel"].startswith(group + "/"))
            ]
            summary[budget][group] = summarize(selected)
    receipts = args.output.with_suffix(".jsonl")
    receipts.write_text("".join(json.dumps(r, sort_keys=True) + "\n" for r in records))
    report = {
        "checkpoint_sha256": real.digest(real.BUNDLED),
        "trainer_sha256": real.digest(args.trainer),
        "checkpoint": checkpoint["schema"],
        "cutoff": cutoff,
        "excluded_real_rows": excluded,
        "receipts_sha256": real.digest(receipts),
        "schema_count": args.schemas,
        "scope": "Sampled Change and Link only, before Embedded fallback. K1 default. K3 sensitivity. "
        "Identical 256 row indices. Rules use sampled values. Censored logits tie abstention. "
        "Real tables measure selection and verification only. Sizes reuse the same schemas.",
        "results": summary,
    }
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
    print(json.dumps(summary["k1"]["synthetic"], indent=2))


if __name__ == "__main__":
    main()
