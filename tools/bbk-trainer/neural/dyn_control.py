"""Isolate cadence from learned candidate scoring in the statistical arm."""

from pathlib import Path
import argparse, json, tempfile
import numpy as np
import pandas as pd
from dyn_bbk import Dynamic, Allocator, cases, collect, DOMAINS


class FixedCadence(Dynamic):
    def choose(self, heap, cache):
        # Called every fifth action. Alternate to obtain fixed ten percent.
        self.turn = getattr(self, "turn", 0) + 1
        if self.turn % 2 or cache[heap[0][2]] is None:
            return None
        _, _, pos, probe = max(
            (cache[i][1], -i, k, cache[i][2])
            for k, (_, _, i) in enumerate(heap)
            if cache[i] is not None
        )
        return pos, probe


def run(root, model):
    allocator = Allocator.load(model)
    rows = []
    for rep in range(8):
        saved = json.loads((root / f"bbk{rep}.json").read_text())
        for panel in ("fresh", "shift"):
            pop = cases(
                "heldout",
                812100 + 2 * rep + int(panel == "shift"),
                10,
                shifted=panel == "shift",
            )
            for domain in DOMAINS:
                pool = [s for s in pop if s.domain == domain]
                cfg = json.loads((root / f"reserve-{rep}-{domain}.json").read_text())
                for key in ("w", "bias"):
                    cfg[key] = np.array(cfg[key])
                with tempfile.TemporaryDirectory(dir=root) as tmp:
                    for policy in (FixedCadence, Dynamic):
                        result = collect(
                            pool,
                            allocator,
                            None,
                            None,
                            311000 + 100 * rep,
                            "dynamic",
                            Path(tmp) / "result",
                            policy=policy(**cfg),
                        )
                        (ref,) = [
                            x
                            for x in saved
                            if x["domain"] == domain
                            and x["panel"] == panel
                            and x["arm"] == "dynamic"
                        ]
                        if policy is Dynamic:
                            assert ref["sha256"] == result["sha256"]
                        else:
                            assert result["reserved"] <= result["actions"] // 10
                        assert (
                            result["actions"] == ref["actions"]
                            and result["stored"] == ref["stored"]
                        )
                        metrics = {f: h for f, (h, g) in result.pop("families").items()}
                        result["arm"] = policy.__name__
                        rows.append(
                            dict(
                                domain=domain, panel=panel, rep=rep, **result, **metrics
                            )
                        )
    df = pd.DataFrame(rows)
    df.to_csv(root / "cadence.csv", index=False)
    print(
        df.groupby("arm")[
            [
                "hits",
                "goal",
                "reserved",
                "obs_bytes",
                "cpu_ns",
                "sparse",
                "drift",
                "missingness",
                "delayed",
            ]
        ]
        .sum()
        .to_string()
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("root", type=Path)
    p.add_argument("--model", type=Path, required=True)
    args = p.parse_args()
    run(args.root, args.model)
