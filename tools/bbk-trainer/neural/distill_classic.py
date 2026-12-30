"""Distil Classic V4 observation-only teacher logits into an embedded MLP.

Supply the trusted MoE .pt, training JSONL and held-out JSONL, in that order.
Teacher labels in JSONL are for reporting only. Never train on candidate order.
"""
import argparse
import gzip
import hashlib
import json
from pathlib import Path

import torch
from torch import nn

from features import ACTION_KINDS, UNIT_KINDS, Frame, build_frame
from runner import COMBINED_VARIANT, Policy, decision_rows, load_checkpoint, unit_key


def features(row, action):
    view = row["observation"]
    actor = view["unit"]
    x, y = action["cell"]["x"], action["cell"]["y"]
    dx, dy = x - actor["cell"][0], y - actor["cell"][1]
    route = action["route_steps"]
    start = row["actor_route_steps"]
    gain = 0 if route is None or start is None else max(-1, min(1, start - route))
    enemies = [u for u in view["units"] if u["alive"] and u["team"] != actor["team"]]
    target = next((u for u in enemies if u["cell"] == [x, y]), {})
    return [*(action["kind"] == k for k in ACTION_KINDS),
            *(actor["kind"] == k for k in UNIT_KINDS),
            dx, dy, gain, route is not None, (route or 0) / 14,
            actor["ap"] / 5, actor["health"] / 5,
            any(b["cell"] == [x, y] for b in view["bombs"]),
            target.get("health", 0) / 5, target.get("shield", 0) / 5,
            bool(enemies), actor["free_steps"] > 0]


@torch.no_grad()
def examples(model, path):
    states = {}
    batches = []
    with path.open() as src:
        for row in decision_rows(src):
            if row["observation"]["board"]["mode"] != "classic":
                continue
            ref = row.pop("teacher")
            key = unit_key(row)
            frame = Frame(*(t[None] for t in build_frame(row)))
            logits, states[key] = model(frame, 1, states.get(key))
            if len(row["actions"]) <= 1 or row.get("forced"):
                continue
            x = [features(row, a) for a in row["actions"]]
            batches.append((x, logits[0, :len(x)].tolist(), ref))
    return batches


def tensors(batches):
    xs, ys, labels = zip(*batches)
    pad = nn.utils.rnn.pad_sequence
    return (pad([torch.tensor(x) for x in xs], batch_first=True),
            pad([torch.tensor(y) for y in ys], batch_first=True, padding_value=-torch.inf),
            torch.tensor(labels))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", nargs="?", type=Path)
    parser.add_argument("train", nargs="?", type=Path)
    parser.add_argument("heldout", nargs="?", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--replay", type=Path, help="Fit from frozen teacher responses")
    parser.add_argument("--export", type=Path, help="Write compressed responses for release")
    parser.add_argument("--verify", action="store_true", help="Compare to the committed student")
    args = parser.parse_args()
    torch.set_num_threads(1)
    torch.manual_seed(4401)
    sources = [args.train, args.heldout, args.checkpoint]
    if args.replay:
        if any(sources) or args.export:
            parser.error("--replay replaces the checkpoint and both scenarios")
        payload = json.loads(gzip.decompress(args.replay.read_bytes()))
    else:
        if not all(sources) or args.train.read_bytes() == args.heldout.read_bytes():
            parser.error("supply checkpoint and separate training and held-out scenarios")
        if any(d and d.resolve() == path.resolve() for d in (args.export, args.output)
               for path in sources):
            parser.error("cannot overwrite the teacher or data")
        teacher = load_checkpoint(args.checkpoint, COMBINED_VARIANT).eval()
        payload = dict(version=1, teacher_sha256=hashlib.sha256(args.checkpoint.read_bytes()).hexdigest(),
                       train=examples(teacher, args.train), heldout=examples(teacher, args.heldout))
        if args.export:
            raw = json.dumps(payload, separators=(",", ":"), allow_nan=False).encode()
            args.export.write_bytes(gzip.compress(raw, mtime=0))
    if payload["version"] != 1:
        parser.error("unsupported Classic replay")
    # Match v1's seeded initialization sequence without loading teacher weights.
    torch.manual_seed(4401)
    Policy(COMBINED_VARIANT, head="hybrid")
    x, z, _ = tensors(payload["train"])
    student = nn.Sequential(nn.Linear(x.size(-1), 24), nn.ReLU(), nn.Linear(24, 1))
    opt = torch.optim.AdamW(student.parameters(), lr=.024)
    targets = .7 * (z / 2).softmax(-1) + .3 * nn.functional.one_hot(z.argmax(-1), z.size(-1))
    for _ in range(480):
        logits = student(x).squeeze(-1).masked_fill(~z.isfinite(), -1e9)
        loss = nn.functional.cross_entropy(logits, targets)
        opt.zero_grad()
        loss.backward()
        opt.step()
    weights = {k: v.detach().tolist() for k, v in student.state_dict().items()}
    model = dict(version=1, teacher_sha256=payload["teacher_sha256"],
                 hidden=weights["0.weight"], bias=weights["0.bias"],
                 output=weights["2.weight"][0], intercept=weights["2.bias"][0])
    test, truth, labels = tensors(payload["heldout"])
    with torch.no_grad():
        pred = student(test).squeeze(-1).masked_fill(~truth.isfinite(), -torch.inf).argmax(-1)
        full = truth.argmax(-1)
    print(json.dumps(dict(train=len(x), heldout=len(test), agreement=int((pred == full).sum()),
                          student_hits=int((pred == labels).sum()), full_hits=int((full == labels).sum()),
                          teacher_sha256=model["teacher_sha256"])))
    if args.verify:
        shipped = json.loads(args.output.read_text())
        if shipped["version"] != 1 or shipped["teacher_sha256"] != payload["teacher_sha256"]:
            parser.error("student and response corpus refer to different teachers")
        student.load_state_dict({"0.weight": torch.tensor(shipped["hidden"]),
                                 "0.bias": torch.tensor(shipped["bias"]),
                                 "2.weight": torch.tensor([shipped["output"]]),
                                 "2.bias": torch.tensor([shipped["intercept"]])})
        with torch.no_grad():
            saved = student(test).squeeze(-1).masked_fill(~truth.isfinite(), -torch.inf).argmax(-1)
        # Compare decisions, since Torch CPU kernels vary between CI and research hosts.
        print(json.dumps(dict(shipped_hits=int((saved == labels).sum()),
                              shipped_agreement=int((saved == full).sum()),
                              refit_matches=int((saved == pred).sum()))))
        if len(test) < 667 or len(x) < 1186 or not all(torch.isfinite(p).all() for p in student.parameters()):
            parser.error("incomplete Classic replay or non-finite weights")
        if (saved == pred).float().mean() < .98 or any(
                (choice == full).float().mean() < .94 or (choice == labels).float().mean() < .94
                for choice in (pred, saved)):
            parser.error("Classic student failed the held-out decision gate")
        return
    args.output.write_text(json.dumps(model, separators=(",", ":"), allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
