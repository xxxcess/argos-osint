"""Export compact Studio heads, optionally refitting and checking frozen masks.

Run with --complete-fixtures and --sampled-fixtures from bbk-trainer's
dataset-fixtures and sampled-fixtures commands for qualification. Release
staging needs only the pinned teachers. No third-party packages required.
"""
import argparse
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
from struct import pack, unpack

MODELS = Path(__file__).resolve().parents[2] / "services/api-host/models"
LENSES = ("change_investigation", "entity_link_review", "model_readiness")
# Preserve order so the native f32 reduction is unchanged when pruned terms are zero.
COMPLETE = ("f88b80297b0d1fb41a40770449dc476325cd63319410a4d63668c96019d82c5c",
            [0, 2, 4, 5, 10, 11, 13, 15])
SAMPLED = ("4ef2fcc386bc130a578033e278dd3d5b235c82f5cc2039cb92e8e98a4aa04a35",
           [1, 3, 5, 15])


def contributions(model, item):
    def relu(layer, inputs):
        dense = model[layer]
        return [max(0.0, sum(a*b for a, b in zip(row, inputs, strict=True)) + bias)
                for row, bias in zip(dense["weights"], dense["bias"], strict=True)]

    fields = item.get("fields", item)
    head = []
    for key in ("columns", "pairs"):
        values = [relu(key, row) for row in fields[key]]
        head.extend([sum(xs)/len(xs) for xs in zip(*values)] if values else [0.0]*16)
    head.extend(item.get("context", []))
    head.extend(fields["lens"] == lens for lens in LENSES[:2 if "context" in item else 3])
    return [a*b for a, b in zip(relu("hidden", head), model["scorer"]["weights"][0], strict=True)]


def qualify(path, teacher, keep):
    # Select the smallest support with zero per-unit teacher contribution
    # loss on train. Never select units from the held-out partition.
    active = set()
    counts = {"train": 0, "held_out": 0}
    with path.open() as stream:
        for line in stream:
            case = json.loads(line)
            split = case["split"]
            if split not in counts:
                continue
            items = ([v["input"] for v in case["examples"]] if "examples" in case else
                     [v for obs in case["observations"] for v in obs["candidate_sets"] if v["eligible"]])
            for item in items:
                terms = contributions(teacher, item)
                counts[split] += 1
                if split == "train":
                    active.update(i for i, x in enumerate(terms) if x != 0)
                elif any(x != 0 for i, x in enumerate(terms) if i not in keep):
                    raise ValueError(f"{path}: nonzero held-out contribution discarded")
    if sorted(active) != keep or not all(counts.values()):
        raise ValueError(f"{path}: frozen mask or fixture coverage mismatch")
    print(path, sha256(path.read_bytes()).hexdigest(), counts, "held-out logits preserved")


def compact(number):
    # Nine significant digits suffice to round-trip a native binary32.
    return float(format(unpack("f", pack("f", number))[0], ".9g"))


def export(name, frozen, fixtures, output):
    filename = f"analysis-{name}.json"
    source = MODELS / filename
    digest, keep = frozen
    raw = source.read_bytes()
    if sha256(raw).hexdigest() != digest:
        raise ValueError(f"{source}: changed teacher, refit and requalify first")
    teacher = json.loads(raw)
    if fixtures:
        qualify(fixtures, teacher, keep)
    model = deepcopy(teacher)
    model["distilled_from"] = digest
    for field in ("weights", "bias"):
        model["hidden"][field] = [teacher["hidden"][field][i] for i in keep]
    model["scorer"]["weights"] = [[teacher["scorer"]["weights"][0][i] for i in keep]]
    for key in ("columns", "pairs", "hidden", "scorer"):
        dense = model[key]
        dense["weights"] = [list(map(compact, row)) for row in dense["weights"]]
        dense["bias"] = list(map(compact, dense["bias"]))
    data = (json.dumps(model, separators=(",", ":"), allow_nan=False) + "\n").encode()
    output.mkdir(parents=True, exist_ok=True)
    target = output / filename
    if target.resolve() == source.resolve():
        raise ValueError("do not overwrite the research teacher")
    target.write_bytes(data)
    print(target, sha256(data).hexdigest(), len(raw), "->", len(data), "bytes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=MODELS / "students")
    parser.add_argument("--complete-fixtures", type=Path)
    parser.add_argument("--sampled-fixtures", type=Path)
    args = parser.parse_args()
    export("deep-sets", COMPLETE, args.complete_fixtures, args.output_dir)
    export("sampled", SAMPLED, args.sampled_fixtures, args.output_dir)
