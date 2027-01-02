"""Extra recurrent controls. Only the first state is committed in a live rollout."""

import argparse
import json
import sys
from pathlib import Path


def lab_control(base):
    import torch
    from labs import LENGTHS, labs, play

    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    checkpoint = base / "labs.semantic.pt"
    model = labs.load_checkpoint(checkpoint, labs.COMBINED_VARIANT).eval()

    def repeat(frame, steps, state):
        _, first = model(frame, steps, state)
        _, second = model(frame, steps, first)
        scores, _ = model(frame, steps, second)
        return scores, first

    result = {"sha256": labs.sha256(checkpoint)}
    for domain in labs.DOMAINS:
        pages = [
            labs.generate_scenarios(
                domain, "heldout", labs.TEST_PER_FAMILY, labs.TEST_SEED + p
            )
            for p in range(max(LENGTHS))
        ]
        rows = []
        for stream in zip(*pages, strict=True):
            state = None
            for p, s in enumerate(stream):
                row, state = play(s, "current", repeat, state)
                rows.append((p, row))
        result[domain] = {
            n: labs.summary([r for p, r in rows if p < n]) for n in LENGTHS
        }
    return result


def vigil_control():
    import numpy as np
    import vigil as v

    artifact = json.loads((v.MODEL / "v1.json").read_text())
    weights = {k: np.array(x) for k, x in artifact["weights"].items()}

    def run(rows):
        events = [r["observations"] for r in rows]
        x = np.stack([v.encode(es) for es in events])
        masks = np.array([v.eligible(es[-1]) for es in events])
        # Reuse the final focus frame twice inside this private GRU rollout.
        scores = v.forward(np.concatenate((x, x[:, -1:], x[:, -1:]), axis=1), weights)[
            0
        ]
        selected = v.predict(scores, masks, artifact["threshold"])
        if not np.all(masks[np.arange(len(rows)), selected]):
            raise AssertionError("unsupported")
        answers = [v.ACTIONS[i] for i in selected]
        return {
            "n": len(rows),
            "correct": sum(
                a in r["desired"] for a, r in zip(answers, rows, strict=True)
            ),
            "wait": answers.count("wait"),
        }

    holdout = [v.episode("holdout", i) for i in range(v.SPLITS["holdout"][1])]
    for r in holdout:
        r["desired"] = (r["desired_action"],)
    return {
        "holdout": run(holdout),
        "challenge": run(v.panel()),
        "history": {
            n: run([v.chronology(i, n) for i in range(v.CASES)]) for n in v.SIZES
        },
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=("labs", "vigil"))
    parser.add_argument("base", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    result = lab_control(args.base) if args.task == "labs" else vigil_control()
    print(json.dumps(result, indent=2, allow_nan=False))
