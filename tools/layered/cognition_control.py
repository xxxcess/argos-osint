"""Direct readout control. Count where the local actor already names the operation."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from cognition_signatures import grade
from cognition_state import PANELS, PHASES, family, prepare, step
from compare import decide


def collect_local(core, task, actor, cut, seed):
    env = core.make(task, seed, 1024, True)
    x, mask = env.reset()
    old = None
    truth, direct = [], []
    for _ in range(env.horizon):
        use = mask.sum(1) > 1
        _, old, early, _, a = step(actor, x, mask, old, cut)
        truth.append(a[use])
        direct.append(decide(early, mask, cut)[use])
        x, mask, *_ = env.step(a)
    return np.concatenate(truth), np.concatenate(direct)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folder", type=Path)
    p.add_argument("--cache", type=Path)
    p.add_argument("--prior", type=Path)
    args = p.parse_args()
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    for seed in core.FIT_SEEDS:
        for task in PHASES:
            actor, cut, *_ = prepare(core, task, seed, args.cache, args.prior)
            pairs = [collect_local(core, task, actor, cut, s) for s in PANELS]
            a, b = map(np.concatenate, zip(*pairs))
            ref = json.loads((args.folder/f"{task}-{seed}.json").read_text())
            assert ref["n_test"] == len(a) and ref["fingerprint"] == core.fingerprint(actor.p)
            score = grade(family(actor.vigil, a), family(actor.vigil, b))
            report = dict(task=task, seed=seed, phase=score, fingerprint=ref["fingerprint"],
                          decisions=len(a), changed=int((a != b).sum()))
            (args.folder/f"control-{task}-{seed}.json").write_text(json.dumps(report)+"\n")
            print(task, seed, score["macro_f1"], report["changed"], flush=True)
