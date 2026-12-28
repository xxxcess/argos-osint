"""Fresh confirmation of a cheap calibrated Vigil margin gate."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from cognition_gate import Observer
from cognition_state import weights
from compare import decide, evaluate
from reorg_eval import benchmark
from routing import Routed

FRESH = (957701, 957702, 957703)


class Quick(Observer):
    def __init__(self, w, cut, threshold):
        super().__init__("vigil", w, cut, None, None, "ambiguity", threshold)

    def __call__(self, x, mask, state):
        if len(x) != 1:
            return super().__call__(x, mask, state)
        z, h, _, early = self.direct(x, mask, state)
        if mask.sum() > 1:
            self.active += 1
            scores = early[0].tolist()
            scores[0] = float(np.float32(scores[0])+np.float32(self.reference))
            a, b = sorted(scores, reverse=True)[:2]
            level = np.float32(1)/(np.float32(1)+np.float32(a)-np.float32(b))
            if level >= np.float32(self.threshold):
                self.selected += 1
                early += self.refine(z, h)
                early[~mask] = -1e9
        return early, h


def audit(core, w, cut, threshold, seed):
    env = core.make("vigil", seed, 1024, True)
    full = Routed("vigil", w, "always")
    quick = Quick(w, cut, threshold)
    x, mask = env.reset()
    old = None
    missed = extra = different = 0
    for _ in range(env.horizon):
        ref, h = full(x, mask, old)
        alt, other = quick(x, mask, old)
        np.testing.assert_array_equal(h, other)
        a, b = decide(ref, mask, cut), decide(alt, mask, cut)
        diff = (a != b) & (mask.sum(1) > 1)
        different += int(diff.sum())
        missed += int((diff & (b == 0)).sum())
        extra += int((diff & (a == 0)).sum())
        old = h
        x, mask, *_ = env.step(a)
    return dict(seed=seed, different=different, omitted_alerts=missed,
                extra_alerts=extra, **quick.counts())


def main(args):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    for seed in core.FIT_SEEDS:
        ref = json.loads((args.folder/f"gate-vigil-{seed}.json").read_text())
        w = weights(core, "vigil", seed, args.cache, args.prior)
        if ref["fingerprint"] != core.fingerprint(w):
            raise ValueError("inconsistent backbone")
        cut = ref["arms"]["always"]["cutoff"]
        threshold = ref["details"]["ambiguity"]["threshold"]
        actors = {a: Routed("vigil", w, a) for a in ("light", "always", "selective")}
        actors["quick"] = Quick(w, cut, threshold)
        cuts = {a: ref["arms"][a]["cutoff"] if a != "quick" else cut for a in actors}
        timing = benchmark(core, "vigil", actors, cuts, seed)
        rows = {}
        for k, actor in actors.items():
            actor.reset_counts()
            tests = [evaluate(core, "vigil", actor, s, cuts[k]) for s in FRESH]
            rows[k] = dict(panels=tests, cutoff=cuts[k], **timing[k], **actor.counts())
        for i in range(len(FRESH)):
            assert len({r["panels"][i]["cohort"] for r in rows.values()}) == 1
        checks = [audit(core, w, cut, threshold, s) for s in FRESH]
        result = dict(seed=seed, fingerprint=ref["fingerprint"], threshold=threshold,
                      arms=rows, audit=checks)
        (args.folder/f"fast-vigil-{seed}.json").write_text(json.dumps(result, allow_nan=False)+"\n")
        print(seed, sum(a["different"] for a in checks), flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folder", type=Path)
    p.add_argument("--cache", type=Path)
    p.add_argument("--prior", type=Path)
    main(p.parse_args())
