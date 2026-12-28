"""Test the Seattle screen with its side channels removed."""

from pathlib import Path
import argparse
import numpy as np
import pandas as pd
from resource_tables import sources, sample, Allocator


def main(args):
    model = Allocator.load(args.model)
    _, rain, block, _ = next(s for s in sources() if s[0] == "seattle_25mm")
    constant = np.full(len(rain), 0.5)
    rows = []
    for seed in range(74100, 74124):
        for arm in ("protected", "shared", "stratified"):
            # Constant covariates make all weather-dependent scores equal.
            # This leaves only observed neighbors, support and block evidence.
            samples = list(sample(rain, block, (constant, constant), arm, seed, model))
            goal = int((rain >= 25).sum())
            for row in samples:
                rows.append(
                    dict(
                        seed=seed,
                        arm=arm,
                        budget=row["pct"],
                        hits=row["hits"],
                        recall=row["hits"] / goal,
                        probes=row["probes"],
                    )
                )
    df = pd.DataFrame(rows)
    df.to_csv(args.out, index=False)
    print(df.groupby(["budget", "arm"]).recall.mean().unstack())


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--model", type=Path, required=True)
    p.add_argument("--out", type=Path, default=Path("cost.csv"))
    main(p.parse_args())
