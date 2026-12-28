"""Discrete signals, associative readout and sparse experience-dependent updating."""
import argparse
import json
from pathlib import Path
import sys

import numpy as np

from cognition_state import PANELS, PHASES, collect, prepare


def encode(x, breaks):
    return (x[:, None, :] > breaks[None, :, :]).sum(axis=1)


def counts(digits, labels, levels):
    # Six sparse connections are strengthened for the recorded operation.
    result = np.zeros((digits.shape[1], levels, 3))
    for j in range(len(result)):
        np.add.at(result[j], (digits[:, j], labels), 1.)
    return result


def read(digits, strengths):
    # Class-conditional cue frequencies, uniform prior. Scores are not calibrated.
    smoothed = strengths+1.
    weights = np.log(smoothed/smoothed.sum(1, keepdims=True))
    scores = weights[np.arange(len(weights)), digits].sum(1)
    power = np.exp(scores-scores.max(1, keepdims=True))
    return power/power.sum(1, keepdims=True)


def grade(y, decision):
    matrix = np.bincount(3*y+decision, minlength=9).reshape(3, 3)
    return dict(macro_f1=np.mean(2*np.diag(matrix)/np.maximum(
        1, matrix.sum(0)+matrix.sum(1))), accuracy=np.trace(matrix)/matrix.sum(),
        confusion=matrix.tolist())


def measure(train, test, levels):
    boundaries = np.quantile(train["cues"], np.arange(1, levels)/levels, axis=0)
    a, b = (encode(r["cues"], boundaries) for r in (train, test))
    strengths = counts(a, train["phase"], levels)
    now = read(b, strengths)
    scores = grade(test["phase"], now.argmax(1))
    ids = train["next"] >= 0
    next_w = counts(a[ids], train["next"][ids], levels)
    ix = test["next"] >= 0
    future = grade(test["next"][ix], read(b[ix], next_w).argmax(1))
    return dict(phase=scores, future=future, boundaries=boundaries.tolist(),
                strengths=strengths.tolist(), prediction=next_w.tolist())


def adapt(train, test):
    # Quantile breakpoints come from an independent 256-session prefix.
    bins = np.quantile(train["cues"][train["session"] < 256], np.arange(1, 8)/8, axis=0)
    a, b = (encode(r["cues"], bins) for r in (train, test))
    history = np.zeros((6, 8, 3))
    scores, prior = {}, 0
    for n in (16, 64, 256, 1024, 1792):
        ix = (train["session"] >= 256+prior) & (train["session"] < 256+n)
        history += counts(a[ix], train["phase"][ix], 8)
        scores[n] = grade(test["phase"], read(b, history).argmax(1))
        prior = n
    return scores


def main(args):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"rl-pilot"))
    import train_rl as core
    for seed in core.FIT_SEEDS:
        for task in PHASES:
            actor, cut, forecast, train = prepare(core, task, seed, args.cache, args.prior)
            panels = [collect(core, task, actor, cut, forecast, s, 1024, True) for s in PANELS]
            test = {k: np.concatenate([b[k] for b in panels]) for k in panels[0]}
            signatures = {str(d): measure(train, test, d) for d in (2, 3, 5, 8, 16)}
            result = dict(task=task, seed=seed, signatures=signatures, experience=adapt(train, test))
            if seed == core.FIT_SEEDS[0]:
                ref = json.loads((args.folder/f"{task}-{seed}.json").read_text())
                if core.fingerprint(actor.p) != ref["fingerprint"]:
                    raise ValueError("inconsistent backbone")
                result["examples"] = ref["examples"]
                code = signatures["8"]
                for example in result["examples"]["clips"]:
                    for step in example["steps"]:
                        cue = np.array(step["signals"][:6])[None, :]
                        digits = encode(cue, np.array(code["boundaries"]))
                        step["digits"] = digits[0].tolist()
                        step["intensity"] = read(digits, np.array(code["strengths"]))[0].tolist()
                        step["anticipation"] = read(digits, np.array(code["prediction"]))[0].tolist()
            (args.folder/f"code-{task}-{seed}.json").write_text(json.dumps(result, allow_nan=False)+"\n")
            print(task, seed, flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folder", type=Path)
    p.add_argument("--cache", type=Path)
    p.add_argument("--prior", type=Path)
    main(p.parse_args())
