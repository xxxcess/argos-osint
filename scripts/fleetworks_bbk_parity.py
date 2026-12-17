#!/usr/bin/env python3
"""Compare a pinned BBK MoE worker with a float64 reference on synthetic decisions."""

import argparse
from collections import Counter, OrderedDict
from contextlib import redirect_stdout
import importlib.util
import io
import json
import math
from pathlib import Path
import pickle
import platform
import subprocess
import sys
import tempfile
from unittest.mock import patch

import torch
from torch.nn import functional as F

from fleetworks_bbk_pack import CHECKPOINT, WORKER_VARIANT, hex_argument, require
from fleetworks_bbk_pack import sha256_bytes, verified_pack


ATOL = 1e-5
RTOL = 1e-5
ACTION_SLOTS = 12
VERSION = 1
MASK_VALUE = -1e9
MAX_CASES = 64
MAX_ACTIVE_GAMES = 8
MAX_WIRE_BYTES = 64 * 1024
REQUIRED_FIELDS = {"event", "game", "observation", "actions"}
OPTIONAL_FIELDS = {"actor_route_steps", "forced"}


def read_cases(path, digest):
    with path.open("rb") as file:
        data = file.read(MAX_CASES * MAX_WIRE_BYTES + 1)
    require(len(data) <= MAX_CASES * MAX_WIRE_BYTES, "BBK replay exceeds the input budget")
    require(sha256_bytes(data) == digest, "BBK replay SHA-256 mismatch")
    lines = data.splitlines()
    require(0 < len(lines) <= MAX_CASES, "Expected 1 to 64 synthetic BBK decisions")
    cases = []
    for revision, line in enumerate(lines, 1):
        require(len(line) < MAX_WIRE_BYTES, f"Case {revision}: BBK wire row is too large")
        case = json.loads(line)
        require(isinstance(case, dict) and REQUIRED_FIELDS <= case.keys()
                and case.keys() <= REQUIRED_FIELDS | OPTIONAL_FIELDS
                and case["event"] == "decision",
                f"Case {revision}: expected an observation-only decision")
        require(isinstance(case["actions"], list) and 1 <= len(case["actions"]) <= ACTION_SLOTS,
                f"Case {revision}: invalid action shortlist")
        require(type(case["game"]) is int and 0 <= case["game"] < 2**32,
                f"Case {revision}: invalid game identifier")
        cases.append({**case, "revision": revision})
    return cases


def affine(x, weights, name):
    return x @ weights[name + ".weight"].T + weights[name + ".bias"]


def silu(x):
    return x * x.sigmoid()


def multilayer(x, weights, name):
    for layer in (0, 2):
        x = silu(affine(x, weights, f"{name}.{layer}"))
    return affine(x, weights, name + ".4").squeeze(-1)


def reference(weights, frame, previous):
    """Evaluate the checkpoint's hybrid architecture without production model methods."""
    board, features, cells, relations, _ = (tensor[0] for tensor in frame)
    tiles = board.to(torch.float64)
    for layer in ("spatial.0", "spatial.2"):
        tiles = silu(F.conv2d(tiles, weights[layer + ".weight"],
                             weights[layer + ".bias"], padding=1))
    node_input = torch.cat((features, tiles.flatten(1).T[cells]), dim=-1)
    nodes = silu(affine(node_input, weights, "node_input"))
    for layer in ("graph.0", "graph.1"):
        incoming = torch.zeros_like(nodes)
        for relation, scale in enumerate(weights[layer + ".relation_scale"], 1):
            neighbors = (relations == relation).to(torch.float64)
            average = neighbors @ nodes / neighbors.sum(1, keepdim=True).clamp_min(1)
            incoming += average * scale
        combined = torch.cat((nodes, incoming), dim=-1)
        residual = nodes + silu(affine(combined, weights, layer + ".combine"))
        variance, mean = torch.var_mean(residual, dim=1, correction=0, keepdim=True)
        nodes = (residual - mean) / (variance + 1e-5).sqrt()
        nodes = nodes * weights[layer + ".normalize.weight"] + weights[layer + ".normalize.bias"]

    actor, candidates = nodes[0], nodes[-ACTION_SLOTS:]
    hidden, history = previous if previous is not None else (torch.zeros_like(actor), ())
    x = actor @ weights["temporal.gru.weight_ih_l0"].T + weights["temporal.gru.bias_ih_l0"]
    h = hidden @ weights["temporal.gru.weight_hh_l0"].T + weights["temporal.gru.bias_hh_l0"]
    xr, xz, xn = x.chunk(3)
    hr, hz, hn = h.chunk(3)
    update = (xz + hz).sigmoid()
    hidden = update * hidden + (1 - update) * (xn + (xr + hr).sigmoid() * hn).tanh()
    history = (*history, actor)
    recent = torch.stack(history, dim=1)
    for name, padding, dilation in (("local", 2, 1), ("dilated", 4, 2)):
        layer = "temporal.tcn." + name
        recent = F.conv1d(F.pad(recent, (padding, 0)), weights[layer + ".weight"],
                          weights[layer + ".bias"], dilation=dilation)
        if name == "local":
            recent = silu(recent)
    query = silu(affine(torch.cat((hidden, recent[:, -1])), weights, "temporal_query.0"))

    actor_features = (actor + query).expand_as(candidates)
    decision = torch.cat((actor_features, candidates, actor_features * candidates), dim=-1)
    scores = multilayer(decision, weights, "scorer.shared")
    router = affine(torch.cat((actor, query)), weights, "scorer.router").tolist()
    routes = sorted(range(len(router)), key=router.__getitem__, reverse=True)[:2]
    scaled = [math.exp(router[index] - router[routes[0]]) for index in routes]
    route_weights = [weight / sum(scaled) for weight in scaled]
    for index, weight in zip(routes, route_weights):
        scores += weight * multilayer(decision, weights, f"scorer.experts.{index}")
    scores += (candidates @ query) / math.sqrt(actor.numel())
    return scores, (hidden, history[-6:]), routes, route_weights


def compare(actual, expected, label):
    require(len(actual) == len(expected)
            and all(math.isfinite(a) and math.isfinite(b)
                    and abs(a - b) <= ATOL + RTOL * abs(b) for a, b in zip(actual, expected)),
            f"{label}: values differ at atol={ATOL:g}, rtol={RTOL:g}")
    return max(abs(a - b) for a, b in zip(actual, expected))


def expected_wire(cases, observations):
    yield {"ready": True, "variant": WORKER_VARIANT, "version": VERSION}
    for observation in observations:
        yield {"selected": observation["selected"]}
        yield {"committed": True}
    for _ in dict.fromkeys(case["game"] for case in cases):
        yield {"reset": True}


def wire_requests(cases):
    for case in cases:
        yield case
        yield {"event": "commit", "game": case["game"], "revision": case["revision"]}
    for game in dict.fromkeys(case["game"] for case in cases):
        yield {"event": "reset", "game": game}


def instrumented_replay(root, command, wire, cases, weights):
    # Load the pinned worker in isolation and observe intermediates without altering its replies.
    spec = importlib.util.spec_from_file_location("pinned_bbk_runner", root / "runner.py")
    runner = importlib.util.module_from_spec(spec)
    observed, histories, routes = [], OrderedDict(), []
    result = io.StringIO()
    original_path = sys.path.copy()

    def capture(_policy, inputs, output):
        require(len(observed) < len(cases), "BBK worker scored an unexpected decision")
        case = cases[len(observed)]
        count = len(case["actions"])
        frame = inputs[0]
        logits = output[0][0].tolist()
        mask = [slot < count for slot in range(ACTION_SLOTS)]
        label = f"Case {case['revision']}"
        require(frame.legal[0].tolist() == mask, f"{label}: action mask differs")
        require(len(logits) == ACTION_SLOTS
                and logits[count:] == [MASK_VALUE] * (ACTION_SLOTS - count),
                f"{label}: masked scores differ")
        game, key = case["game"], case["observation"]["unit"]["id"]
        if game not in histories and len(histories) == MAX_ACTIVE_GAMES:
            histories.popitem(last=False)
        history = histories.setdefault(game, {})
        histories.move_to_end(game)
        previous = history.get(key)
        scores, history[key], selected_routes, expected_weights = reference(weights, frame, previous)
        require(len(routes) == 1 and routes[0][0] == selected_routes,
                f"{label}: selected experts differ")
        score_delta = compare(logits[:count], scores[:count].tolist(), label + " action scores")
        route_delta = compare(routes.pop()[1], expected_weights, label + " expert weights")
        observed.append({
            "revision": case["revision"],
            "mode": case["observation"]["board"]["mode"],
            "committed_history": previous is not None,
            "legal_mask": mask,
            "selected": max(range(count), key=lambda index: scores[index].item()),
            "experts": selected_routes,
            "max_score_error": score_delta,
            "max_expert_weight_error": route_delta,
        })

    def instrument(policy):
        require(policy.head == "hybrid", "Packaged worker did not route to the hybrid MoE")
        routing = policy.scorer.routing

        def capture_routes(context):
            indices, weights = routing(context)
            routes.append((indices[0].tolist(), weights[0].tolist()))
            return indices, weights

        policy.scorer.routing = capture_routes
        policy.register_forward_hook(capture)
        return policy

    try:
        sys.path.insert(0, str(root))
        with patch.dict(sys.modules, {"pinned_bbk_runner": runner}):
            spec.loader.exec_module(runner)
            load = runner.load_checkpoint
            def load_with_probe(*args):
                return instrument(load(*args))

            with (
                patch.object(runner, "load_checkpoint", side_effect=load_with_probe),
                patch.object(sys, "argv", command),
                patch.object(sys, "stdin", io.StringIO(wire)),
                redirect_stdout(result),
            ):
                runner.main()
    finally:
        sys.path[:] = original_path
    require(len(observed) == len(cases), "BBK worker did not score every synthetic decision")
    return observed, result.getvalue()


def replay(pack, source, pack_digest, cases_path, cases_digest):
    require(torch.version.cuda is None and torch.version.hip is None, "Expected CPU PyTorch")
    verified = verified_pack(pack, source, pack_digest)
    require(verified.manifest["checkpoint_version"] == VERSION, "Unsupported BBK checkpoint version")
    cases = read_cases(cases_path, cases_digest)
    wire = "".join(json.dumps(event, allow_nan=False) + "\n" for event in wire_requests(cases))
    raw = torch.load(io.BytesIO(verified.files[CHECKPOINT]), map_location="cpu", weights_only=True)
    require((raw["version"], raw["variant"], raw.get("head")) == (VERSION, WORKER_VARIANT, "hybrid"),
            "Expected the pinned hybrid BBK MoE checkpoint")
    require(all(isinstance(value, torch.Tensor) and value.dtype == torch.float32
                and value.isfinite().all().item() for value in raw["state"].values()),
            "BBK checkpoint must contain finite float32 weights")
    weights = {name: value.to(torch.float64) for name, value in raw["state"].items()}
    with tempfile.TemporaryDirectory(prefix="bbk-parity-") as temporary:
        root = Path(temporary)
        for name, data in verified.files.items():
            (root / name).write_bytes(data)
        command = [str(root / "runner.py"), "serve", "--live", "--variant", WORKER_VARIANT,
                   "--checkpoint", str(root / CHECKPOINT)]
        clean = subprocess.run([sys.executable, "-E", "-s", "-B", *command], input=wire,
                               text=True, capture_output=True, cwd=root, check=True, timeout=60)
        observed, traced = instrumented_replay(root, command, wire, cases, weights)
    expected = [json.dumps(reply, sort_keys=True) for reply in expected_wire(cases, observed)]
    for name, output in (("packaged", clean.stdout), ("instrumented", traced)):
        actual = [json.dumps(json.loads(line), sort_keys=True) for line in output.splitlines()]
        require(actual == expected,
                f"{name} BBK worker handshake, selections, commit or reset diverged")
    return {
        "check": "bbk_moe_worker_parity",
        "source": source,
        "pack_sums_sha256": pack_digest,
        "runner_sha256": sha256_bytes(verified.files["runner.py"]),
        "checkpoint_sha256": sha256_bytes(verified.files[CHECKPOINT]),
        "cases_sha256": cases_digest,
        "host": {"system": platform.system(), "machine": platform.machine()},
        "python_version": platform.python_version(),
        "torch_version": str(torch.__version__),
        "atol": ATOL,
        "rtol": RTOL,
        "cases_per_mode": dict(Counter(item["mode"] for item in observed)),
        "cases": observed,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack", required=True, type=Path, help="Unpacked BBK model archive")
    parser.add_argument("--source", required=True, type=hex_argument(40), help="Trusted archive source revision")
    parser.add_argument("--pack-sums-sha256", required=True, type=hex_argument(64))
    parser.add_argument("--cases", required=True, type=Path, help="Synthetic observation-only decision JSONL")
    parser.add_argument("--cases-sha256", required=True, type=hex_argument(64))
    args = parser.parse_args()
    try:
        result = replay(args.pack, args.source, args.pack_sums_sha256, args.cases, args.cases_sha256)
    except (OSError, ValueError, TypeError, KeyError, EOFError, RuntimeError,
            pickle.UnpicklingError, subprocess.SubprocessError) as error:
        print(f"BBK parity failed: {error}", file=sys.stderr)
        return 1
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
