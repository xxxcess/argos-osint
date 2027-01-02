"""Plug-in worker for the unmodified Rust trainer's greedy wire protocol."""

import argparse
import json
import os
import sys
from pathlib import Path

from engine import ARMS, reason

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bbk-trainer/neural"))
from discovery_v2_moe import validate_observation
from features import BOARD_SIZE, Frame, build_frame, distance
from runner import configure_torch, decision_rows, load_checkpoint, torch, unit_key


def adjacent(p):
    x, y = p
    for a, b in ((x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)):
        if 0 <= a < BOARD_SIZE and 0 <= b < BOARD_SIZE:
            yield a, b


def graph(row, scores):
    """A local reachability graph. Unknown squares are counted, never inspected."""
    view = row["observation"]
    actor, board = view["unit"], view["board"]
    origin = tuple(actor["cell"])
    known = set(map(tuple, board["known_cells"]))
    zone = (
        set(map(tuple, board["control_zone"])) if board["mode"] == "control" else set()
    )
    obstacles = {tuple(p) for s in board["structures"] for p in s}
    hazards = {tuple(b["cell"]) for b in view["bombs"]}
    occupied = {tuple(u["cell"]) for u in view["units"] if u["alive"]}
    enemies = [
        tuple(u["cell"])
        for u in view["units"]
        if u["alive"] and u["team"] != actor["team"]
    ]
    allies = occupied.difference(enemies)
    free = set(map(tuple, board["visible_cells"])) - occupied - hazards - obstacles

    def value(cell):
        if zone:
            return (
                1.0
                if cell in zone
                else 0.55 / (1 + min(distance(cell, z) for z in zone))
            )
        if enemies and board["mode"] == "classic":
            return 0.9 / max(1, min(distance(cell, e) for e in enemies))
        frontier = sum(p not in known and p not in obstacles for p in adjacent(cell))
        return 0.25 * frontier

    facts, edges, moves = [], [], {}
    for i, a in enumerate(row["actions"]):
        p = a["cell"]["x"], a["cell"]["y"]
        kind = a["kind"]
        if kind == "move":
            old, new = row.get("actor_route_steps"), a["route_steps"]
            gain = 0 if None in (old, new) else max(-1, min(1, old - new))
            utility = 0.27 + 0.21 * gain + 0.31 * value(p)
            if p in hazards or (origin in zone and p not in zone):
                utility = -0.5
            else:
                moves[p] = i
        elif kind == "attack":
            utility = 1.0
        elif kind in ("throw_bomb", "plant_bomb"):
            unsafe = any(distance(p, u) <= 1 for u in allies)
            utility = -0.4 if unsafe else (0.96 if kind == "throw_bomb" else 0.5)
        elif kind in ("field_on", "field_off"):
            useful = origin in zone or any(
                distance(origin, x) <= actor.get("field", {}).get("radius", 0)
                for x in enemies
            )
            utility = 0.81 if useful == (kind == "field_on") else -0.2
        else:
            utility = 0.22
        facts.append(utility)
    # Extend each admitted move by at most three visible hops. These nodes
    # cannot become commands. Neutral logits give them no invented preference.
    nodes = moves.copy()
    extended = list(scores)
    neutral = (min(scores) + max(scores)) / 2
    frontier = sorted(moves)
    for _ in range(3):
        added = []
        for p in frontier:
            for q in adjacent(p):
                if q not in free:
                    continue
                if q not in nodes:
                    nodes[q] = len(facts)
                    facts.append(value(q))
                    extended.append(neutral)
                    added.append(q)
                edges.append((nodes[p], nodes[q]))
        frontier = added
    return extended, facts, edges


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("serve", choices=["serve"])
    parser.add_argument("--checkpoint", type=Path, required=True)
    parser.add_argument("--variant", required=True)
    args = parser.parse_args()
    arm = os.environ["REASONING_ARM"]
    if args.checkpoint.name == "opponent.pt":
        arm = "current"
    if arm not in (*ARMS, "flat", "reforward"):
        raise ValueError(arm)
    configure_torch()
    policy = (
        None
        if arm in ("native", "written")
        else load_checkpoint(args.checkpoint, args.variant).eval()
    )
    game, memory = None, {}
    stats = {"decisions": 0, "changes": 0, "rounds": 0, "edges": 0}
    with torch.inference_mode():
        for row in decision_rows(sys.stdin):
            if any(
                k in row
                for k in (
                    "teacher",
                    "critic_state",
                    "hidden_targets",
                    "truth",
                    "target_cells",
                )
            ):
                raise ValueError("private trainer state")
            if os.environ.get("REASONING_V2") == "1":
                validate_observation(row)
            current, unit = unit_key(row)
            if game != current:
                memory.clear()
                game = current
            n = len(row["actions"])
            scores = [0.0] * n
            if policy is not None:
                frame = Frame(*(f.unsqueeze(0) for f in build_frame(row)))
                logits, state = policy(frame, 1, memory.get(unit))
                memory[unit] = state
                scores = logits[0, :n].tolist()
            if arm == "reforward":
                # Re-evaluate privately. Only the first state enters real history.
                for _ in range(2):
                    logits, state = policy(frame, 1, state)
                data = (logits[0, :n].tolist(), scores, [])
                d = reason("current", *data)
            else:
                data = graph(row, scores) if arm != "current" else (scores, scores, [])
                if arm == "flat":
                    data = (*data[:2], [])
                d = reason("hybrid" if arm == "flat" else arm, *data, count=n)
            stats["decisions"] += 1
            stats["rounds"] += d.rounds
            stats["edges"] += len(data[2])
            stats["changes"] += int(
                policy is not None and d.selected != scores.index(max(scores))
            )
            print(json.dumps({"selected": d.selected}), flush=True)
    if "REASONING_STATS" in os.environ and args.checkpoint.name != "opponent.pt":
        Path(os.environ["REASONING_STATS"]).write_text(json.dumps(stats))


if __name__ == "__main__":
    main()
