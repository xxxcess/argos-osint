"""Secondary comparison on fresh scenarios. Disable voluntary STOP for three steps."""

import json
import sys
from pathlib import Path

import torch
from labs import POLICIES, labs, play


def run(checkpoint):
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    model = labs.load_checkpoint(checkpoint, labs.COMBINED_VARIANT).eval()
    result = {"seed": 7123945, "sha256": labs.sha256(checkpoint)}
    for domain in labs.DOMAINS:
        cases = labs.generate_scenarios(domain, "heldout", 48, result["seed"])
        data = {}
        for arm in POLICIES:
            rows = [play(s, arm, model, None, fixed_steps=3)[0] for s in cases]
            if any(r["work"] != 3 for r in rows):
                raise ValueError("incomplete three-step prefix")
            data[arm] = {
                "hits": [r["hits"] for r in rows],
                "work": sum(r["work"] for r in rows),
                "waits": sum(r["waits"] for r in rows),
                "false_probes": sum(r["false_probes"] for r in rows),
            }
        result[domain] = data
    return result


if __name__ == "__main__":
    print(json.dumps(run(Path(sys.argv[1]))))
