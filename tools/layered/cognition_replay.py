"""Reconstitute the displayed sessions and verify every selected action."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from cognition_state import PHASES, PANELS, family, prepare, step
from compare import decide


def replay(core, task, folder, cache, prior):
    seed = core.FIT_SEEDS[0]
    ref = json.loads((folder/f"{task}-{seed}.json").read_text())
    code = json.loads((folder/f"code-{task}-{seed}.json").read_text())
    actor, cut, *_ = prepare(core, task, seed, cache, prior)
    assert ref["fingerprint"] == core.fingerprint(actor.p)
    clips = code["examples"]["clips"]
    env = core.make(task, PANELS[0], 1024, True)
    x, mask = env.reset()
    old = None
    for j in range(env.horizon):
        _, old, early, _, a = step(actor, x, mask, old, cut)
        plain = decide(early, mask, cut)
        x, mask, *_ = env.step(a)
        for clip in clips:
            if j >= len(clip["steps"]):
                continue
            s, row = clip["session"], clip["steps"][j]
            assert row["tick"] == j and row["action"] == a[s]
            assert row["changed"] == (plain[s] != a[s])
            row.update(early=int(plain[s]), preliminary=PHASES[task][family(actor.vigil, plain[s])],
                       operation=env.action_names[a[s]])
            if not actor.vigil and 5 <= a[s] < 10:
                row["verified"] = bool(env.verified[s, a[s]-5])
            assert env.done[s] == (j == len(clip["steps"])-1)
    return clips


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folder", type=Path)
    p.add_argument("--cache", type=Path)
    p.add_argument("--prior", type=Path)
    args = p.parse_args()
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    data = {task: replay(core, task, args.folder, args.cache, args.prior) for task in PHASES}
    (args.folder/"replay.json").write_text(json.dumps(data, allow_nan=False)+"\n")
