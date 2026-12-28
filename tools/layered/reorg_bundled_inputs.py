"""Replay the bundled Studio selector once per table, shared by all policies."""
import argparse
import hashlib
import json
from pathlib import Path
import sys
from time import monotonic

from topology_bundled import TOOLS, fields

TRAIN, TEST, N = 81000, 83000, 800


def collect(trainer):
    sys.path[:0] = [str(TOOLS/"dataset-scenarios"), str(TOOLS/"dataset-evaluation")]
    import compare_sampled as real
    import encode_policy as policy
    import sealed_panel_report as panel
    import truth

    def cohort(start, count):
        output = []
        for offset in range(0, count, 10):
            cases = []
            if start is None:
                tables = real.snapshots()[0]
                if len(tables) != count:
                    raise ValueError("missing public snapshot")
                payload = list(tables.values())
            else:
                payload = []
                for idx in range(start + offset, start + min(count, offset + 10)):
                    case = panel.sealed_scenario(idx)
                    cases.append(case)
                    payload.append(dict(id=idx, fields=case.columns,
                                        rows=[list(map(str, row)) for row in case.rows()]))
            records = panel._replay(trainer, real.BUNDLED, [json.dumps(t) for t in payload],
                                    [t["id"] for t in payload])
            for i, record in enumerate(records):
                table, grades = payload[i], []
                if cases:
                    case = cases[i]
                    roles = {k: v for k, _, v in case.fields}
                    facts = truth.answer(case, table["rows"])
                    expected = {k: policy.expected_roles(k, roles, facts) for k in policy.LENSES}
                admitted = []
                for item in record["candidates"]:
                    if item["score"] is None:
                        continue
                    admitted.append({k: item[k] for k in ("score", "fields", "candidate_id", "primary")})
                    valid = cases and expected[item["lens"]] is not None and (
                        panel.parse_candidate_roles(item, table["fields"]) == expected[item["lens"]])
                    grade = ("failed" if not item["verified"] else "ungraded" if not cases
                             else "hit" if valid else "wrong_roles")
                    grades.append([item["candidate_id"], grade])
                baseline = {}
                for key in ("primary", "expanded"):
                    options = [p for p in admitted if p["primary"] or key == "expanded"]
                    baseline[key] = (record[key] or {}).get("candidate_id")
                    if fields(options, 0)[0] != baseline[key]:
                        raise ValueError("Rust parity mismatch")
                output.append(dict(table=table["id"] if cases else list(tables)[i],
                                   candidates=admitted, grades=grades, base=baseline))
            if offset % 100 == 0:
                print(start, len(output), file=sys.stderr, flush=True)
        if len(output) != count:
            raise ValueError("incomplete audit")
        return output

    started = monotonic()
    return dict(model=real.digest(real.BUNDLED),
                trainer=hashlib.sha256(trainer.read_bytes()).hexdigest(),
                training=cohort(TRAIN, N), synthetic=cohort(TEST, N), public=cohort(None, 7),
                replay_wall_seconds=monotonic()-started)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trainer", type=Path)
    print(json.dumps(collect(parser.parse_args().trainer), allow_nan=False))
