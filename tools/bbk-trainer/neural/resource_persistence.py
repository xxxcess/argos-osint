"""Follow-up on independent Infil cases. The candidate changes ordering only."""

import argparse, csv
from pathlib import Path
import numpy as np
import torch
from resource_labs import Allocator, b, c, cases, evaluate, assert_disjoint


class PersistentScreen:
    """Priority bonus, not a revised probability or a confirmed drift event."""

    def __init__(self, base):
        self.base = base

    def score(self, x):
        raw = self.base.score(x)
        signal, deviation, _, breadth, _, persistence, quality, _ = np.asarray(x).T
        # Allow smooth persistent changes with broad support to compete
        # against the most conspicuous single-window event.
        strength = np.minimum(persistence, breadth) * np.sqrt(deviation * quality)
        return raw + 0.70 * strength * (1 - signal)


def run(args):
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    back = b.load_checkpoint(args.base, b.COMBINED_VARIANT).eval().requires_grad_(False)
    model = Allocator.fit(cases("train", 811031, 64))
    r = args.rep
    seed = 311000 + 100 * r
    tr = [s for s in cases("train", seed, 16) if s.domain == "infil"]
    if args.rank:
        weights, info = torch.load(args.rank, map_location="cpu", weights_only=True)
        if info["seed"] != seed:
            raise ValueError("rank seed mismatch")
        rank = c.CalibratedSetAdapter(use_backbone=True).eval()
        rank.load_state_dict(weights)
    else:
        traces = c.training_trajectories(tr, b.observation_frame, back, seed=seed)
        rank, _ = c.fit_rank(traces, c.SPECS["moe"], seed)
    output = []
    for name, idx, shift in [
        ("check", 812100 + 2 * r, False),
        ("fresh", 932200 + 2 * r, False),
        ("shift", 932201 + 2 * r, True),
    ]:
        pool = [
            s for s in cases("heldout", idx, 10, shifted=shift) if s.domain == "infil"
        ]
        assert_disjoint(tr, pool)
        arms = {"shared": model}
        if name != "check":
            arms.update(persistent=PersistentScreen(model), round_robin=None)
        for arm, allocator in arms.items():
            # No policy changes a local action or knows another clock.
            for row in evaluate(pool, allocator, rank, back, seed):
                output.append(dict(rep=r, panel=name, arm=arm, **row))
    with open(args.out / f"persistence{r}.csv", "w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(output[0]))
        writer.writeheader()
        writer.writerows(output)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--base", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument(
        "--rank",
        type=Path,
        help="Optional trusted (weights, fit info) Infil ranker from the identical fit seed",
    )
    p.add_argument("--rep", type=int, required=True)
    run(p.parse_args())
