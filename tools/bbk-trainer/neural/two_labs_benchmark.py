#!/usr/bin/env python3
"""Research-only joint Kingdoms/Infil policy benchmark using the actual BBK MoE.

The two trainable MoE arms share a frozen, freshly packaged CNN/GNN/GRU/TCN
encoder and start with identical packaged head tensors. Only the public input
representation differs. These are simulated analytical probes, not the native
product's decision ABI, live telemetry or security verdicts. Never install the
candidate checkpoints.
"""
import cloud_telemetry
import argparse
import hashlib
import json
import math
from pathlib import Path
import random
import statistics
import time

import torch
from torch import nn

from features import (BOARD_SIZE, MAX_ACTIONS, MAX_ENTITIES, NODE_FEATURES,
                      Frame, Features, NodeKind, Relation, build_frame, cell_index)
from runner import COMBINED_VARIANT, load_checkpoint, save_checkpoint
from labs_scenarios import (DOMAINS, FEATURE_NAMES, FEATURE_DIM, STOP, WAIT,
                            generate_scenarios)
from two_labs_adapters import fit_calibrated_adapter, pick_adapter_action

TRAIN_SEED = 643891
TEST_SEED = 971563
FIT_SEED = 20261225
TRAIN_PER_FAMILY = 20
TEST_PER_FAMILY = 24
EPOCHS = 5
BATCH = 8
LEARNING_RATE = 0.001
POLICIES = ("original_moe", "generic_trained_moe", "semantic_trained_moe",
            "semantic_reset_memory", "calibrated_set_moe",
            "calibrated_set_moe_reset", "set_attention_mlp", "semantic_mlp",
            "random", "systematic", "domain_cues", "adaptive")


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def position(action_id):
    if action_id == STOP:
        return (0, 0)
    if action_id == WAIT:
        return (0, 3)
    if not 0 <= action_id <= 9:
        raise ValueError("unexpected probe ID")
    return (2 + 3 * (action_id % 4), 2 + 3 * (action_id // 4))


def observation_frame(candidates, history, semantic):
    """Generic: geometry + observed history; semantic: add public cues/links.

    This is an explicit research adapter to the model's existing tensor
    shapes, not a claim that the native BBK game features mean the same thing.
    """
    if not 1 <= len(candidates) <= MAX_ACTIONS:
        raise ValueError("outside packaged shortlist bounds")
    if len({c.action_id for c in candidates}) != len(candidates):
        raise ValueError("duplicate legal candidate")
    cursor = next((position(a) for a, _ in reversed(history) if a not in (STOP, WAIT)), (0, 0))
    checked = [position(a) for a, _ in history if a not in (STOP, WAIT)]
    hits = [position(a) for a, hit in history if hit]
    actor = {
        "id": 1, "team": "P1", "kind": "knight", "cell": list(cursor),
        "alive": True, "health": 10, "shield": 0, "ap": 5, "free_steps": 0,
        "attacks": 0, "fright": "none", "field": {},
    }
    moves = []
    for c in candidates:
        x, y = position(c.action_id)
        special = c.action_id in (STOP, WAIT)
        moves.append({"kind": "end_turn" if c.action_id == STOP else
                      "field_off" if c.action_id == WAIT else "move",
                      "cell": {"x": x, "y": y}, "ap_cost": int(not special),
                      "route_steps": abs(x-cursor[0]) + abs(y-cursor[1])})
    board = {"mode": "discovery", "hour": 12, "sight_radius": 0,
             "completed_turns": len(history), "scores": [len(hits), 0],
             "visible_cells": [list(position(c.action_id)) for c in candidates],
             "known_cells": [list(p) for p in set(checked + [cursor])],
             "control_zone": [list(p) for p in hits], "structures": [],
             "last_seen": [], "last_seen_bombs": []}
    row = {"observation": {"ruleset": 4, "unit": actor, "units": [actor],
                           "board": board, "bombs": []}, "actions": moves}
    frame = build_frame(row)
    if not semantic:
        return frame
    # Keep identity/action-type/geometry fields; assign the 16 public cues to
    # continuous node attributes. Use normalized semantic cue planes at probe
    # cells so the packaged CNN receives local evidence. No label is copied.
    if FEATURE_DIM != 16 or NODE_FEATURES < 34:
        raise ValueError("research adapter feature contract changed")
    planes = frame.board.float()
    nodes, cells, relations = frame.nodes, frame.cells, frame.relations
    groups = {}
    for i, c in enumerate(candidates):
        f = torch.tensor(c.features, dtype=torch.float32)
        if f.shape != (FEATURE_DIM,) or not torch.isfinite(f).all() or (f < 0).any() or (f > 1).any():
            raise ValueError("invalid public features")
        slot = MAX_ENTITIES + i
        nodes[slot, 18:34] = f
        x, y = position(c.action_id)
        planes[:, y, x] = f[:12]
        if c.action_id not in (STOP, WAIT):
            if not 0 <= c.group < 4:
                raise ValueError("invalid public group")
            groups.setdefault(c.group, []).append(i)
    # Explicit group nodes communicate observed cross-partition / cross-event
    # evidence to the actor and its linked candidate actions.
    for group, indices in groups.items():
        g = 2 + group
        xy = position(candidates[indices[0]].action_id)
        cells[g] = cell_index(xy)
        nodes[g] = torch.tensor(Features(xy, NodeKind.OBSERVED_UNIT).encode(cursor))
        nodes[g, 18:34] = torch.tensor([candidates[i].features for i in indices]).mean(0)
        relations[0, g] = Relation.OBSERVED
        relations[g, 0] = Relation.ACTOR
        for i in indices:
            relations[MAX_ENTITIES+i, g] = Relation.TARGET
            relations[g, MAX_ENTITIES+i] = Relation.NEARBY
    return Frame(planes, nodes, cells, relations, frame.legal)


def raw_frame(candidates):
    x = torch.zeros(MAX_ACTIONS, FEATURE_DIM)
    x[:len(candidates)] = torch.tensor([c.features for c in candidates])
    return x


def demonstrations(scenarios):
    """Same teacher trajectories for all trainable arms; some random probes
    expose off-teacher observations. Teacher called only on the train split."""
    rows = []
    rng = random.Random(FIT_SEED)
    for scenario in scenarios:
        episode = scenario.new_episode()
        history, seq = [], []
        while not episode.done:
            candidates = episode.observe()
            legal = [c.action_id for c in candidates]
            teacher = episode.oracle_action()
            if teacher not in legal:
                raise ValueError("teacher outside public action shortlist")
            seq.append((observation_frame(candidates, history, False),
                        observation_frame(candidates, history, True),
                        raw_frame(candidates), legal.index(teacher)))
            choices = [a for a in legal if a != STOP]
            chosen = rng.choice(choices) if choices and rng.random() < 0.35 else teacher
            result = episode.step(chosen)
            history.append((chosen, result.hit))
        if seq:
            rows.append(seq)
    return rows


def batch_rows(group, mode):
    steps = max(map(len, group))
    if mode == 2:
        pad = torch.zeros(MAX_ACTIONS, FEATURE_DIM)
    else:
        template = group[0][0][mode]
        pad = Frame(*(torch.zeros_like(x) for x in template))
    rows = [sample[mode] if sample is not None else pad
            for seq in group for sample in seq + [None] * (steps-len(seq))]
    labels = torch.tensor([sample[3] if sample is not None else -1
                           for seq in group for sample in seq + [None] * (steps-len(seq))])
    legal = torch.stack([sample[0].legal if sample is not None else torch.zeros(MAX_ACTIONS, dtype=torch.bool)
                         for seq in group for sample in seq + [None] * (steps-len(seq))])
    packed = torch.stack(rows) if mode == 2 else Frame(*(torch.stack(col) for col in zip(*rows)))
    return packed, steps, labels, legal


def pass_training(model, demos, mode, optimizer=None, seed=FIT_SEED):
    order = list(range(len(demos)))
    random.Random(seed).shuffle(order)
    correct = count = updates = 0
    loss_total = 0.
    for start in range(0, len(order), BATCH):
        batch, steps, labels, legal = batch_rows([demos[i] for i in order[start:start+BATCH]], mode)
        with torch.set_grad_enabled(optimizer is not None):
            if mode == 2:
                logits = model(batch).squeeze(-1).masked_fill(~legal, -1e9)
            else:
                logits, _ = model(batch, steps)
            keep = labels >= 0
            expected, scored = labels[keep], logits[keep]
            loss = nn.functional.cross_entropy(scored, expected)
            if optimizer is not None:
                optimizer.zero_grad(set_to_none=True)
                loss.backward()
                nn.utils.clip_grad_norm_(model.parameters(), 1.)
                optimizer.step()
                updates += 1
        count += expected.numel()
        correct += (scored.argmax(1) == expected).sum().item()
        loss_total += loss.item() * expected.numel()
    return {"decisions": count, "agreement": correct/count,
            "loss": loss_total/count, "optimizer_steps": updates}


def fit(model, demos, mode):
    before = pass_training(model, demos, mode)
    optimizer = torch.optim.AdamW([p for p in model.parameters() if p.requires_grad], lr=LEARNING_RATE)
    start = time.monotonic()
    epochs = [pass_training(model, demos, mode, optimizer, FIT_SEED + epoch)
              for epoch in range(EPOCHS)]
    return {"before": before, "after": pass_training(model, demos, mode),
            "optimizer_steps": sum(e["optimizer_steps"] for e in epochs),
            "epochs": epochs, "seconds": time.monotonic()-start,
            "trainable_parameters": sum(p.numel() for p in model.parameters() if p.requires_grad)}


def model_pick(policy, model, candidates, history, state, backbone=None, *, scores_out=None):
    if policy in ("calibrated_set_moe", "calibrated_set_moe_reset", "set_attention_mlp"):
        active_backbone = backbone if policy.startswith("calibrated_set_moe") else None
        return pick_adapter_action(
            model, candidates, history, state, observation_frame, active_backbone,
            reset_memory=(policy == "calibrated_set_moe_reset"), scores_out=scores_out,
        )
    with torch.inference_mode():
        if policy == "semantic_mlp":
            score = model(raw_frame(candidates)).squeeze(-1)
        else:
            semantic = policy.startswith("semantic")
            frame = observation_frame(candidates, history, semantic)
            batched = Frame(*(x.unsqueeze(0) for x in frame))
            score, state = model(batched, 1, None if policy == "semantic_reset_memory" else state)
            score = score[0]
        legal_score = score[:len(candidates)]
        if not torch.isfinite(legal_score).all():
            raise ValueError("nonfinite policy score")
        if scores_out is not None:
            scores_out.update(zip((c.action_id for c in candidates), legal_score.tolist(), strict=True))
        return candidates[int(legal_score.argmax())].action_id, state


def evaluate(scenario, policy, model=None, backbone=None):
    episode = scenario.new_episode()
    history, state, latency, decisions = [], None, [], []
    rng = random.Random(f"{TEST_SEED}/{scenario.scenario_id}")
    while not episode.done:
        candidates = episode.observe()
        measured = {} if cloud_telemetry.enabled() else None
        start = time.process_time_ns()
        if model is not None:
            chosen, state = model_pick(policy, model, candidates, history, state, backbone=backbone,
                                       scores_out=measured)
        elif policy == "random":
            useful = [c.action_id for c in candidates if c.action_id != STOP]
            chosen = rng.choice(useful or [STOP])
        else:
            chosen = episode.control_action(policy)
        latency.append((time.process_time_ns() - start)/1e6)
        if chosen not in [c.action_id for c in candidates]:
            raise ValueError("invalid policy decision")
        if measured is not None:
            basis = "Neural" if model is not None else "Exploration" if policy == "random" else "Objective"
            if model is None and policy in ("domain_cues", "adaptive"):
                measured.update((c.action_id, episode._cue_score(c, policy == "adaptive"))
                                for c in candidates if 0 <= c.action_id < WAIT)
                if chosen in (WAIT, STOP) and measured:
                    basis = "Threshold"
        result = episode.step(chosen)
        if measured is not None:
            cloud_telemetry.lab(scenario.domain, candidates, chosen, measured, basis=basis)
        history.append((chosen, result.hit))
        decisions.append({"action": chosen, "hit": bool(result.hit)})
    return {**episode.metrics(), "scenario_id": scenario.scenario_id, "family": scenario.family,
            "decisions": decisions, "decision_cpu_ms": latency}


def ratio(num, den):
    return num/den if den else None


def p95(values):
    return sorted(values)[math.ceil(.95*len(values))-1] if values else None


def summary(rows):
    hits = sum(r["hits"] for r in rows)
    targets = sum(r["target_total"] for r in rows)
    feasible = sum(r["feasible_targets"] for r in rows)
    probes = sum(r["probes"] for r in rows)
    null = [r for r in rows if not r["target_total"]]
    hit_times = [r["first_hit_action"] for r in rows if r["first_hit_action"] is not None]
    return {"episodes": len(rows), "targets": targets, "hits": hits, "recall": ratio(hits, targets),
            "feasible_targets": feasible, "feasible_recall": ratio(hits, feasible),
            "actions": sum(r["actions"] for r in rows), "probes": probes,
            "false_probes": sum(r["false_probes"] for r in rows), "hits_per_probe": ratio(hits, probes),
            "waits": sum(r["waits"] for r in rows), "work": sum(r["work"] for r in rows),
            "hits_per_work": ratio(hits, sum(r["work"] for r in rows)),
            "stopped": sum(r["stopped"] for r in rows), "false_stops": sum(r["false_stop"] for r in rows),
            "null_episodes": len(null), "correct_null": sum(r["correct_null"] for r in null),
            "null_no_probe": sum(r["null_no_probe"] for r in null),
            "mean_null_probes": ratio(sum(r["probes"] for r in null), len(null)),
            "first_hit_median_action": statistics.median(hit_times) if hit_times else None,
            "p95_cpu_ms": p95([v for row in rows for v in row["decision_cpu_ms"]])}


def paired(candidate, baseline):
    if [r["scenario_id"] for r in candidate] != [r["scenario_id"] for r in baseline]:
        raise ValueError("nonpaired evaluation")
    delta = [a["hits"]-b["hits"] for a,b in zip(candidate, baseline)]
    rng = random.Random(TEST_SEED)
    # Paired episode bootstrap, descriptive within this synthetic suite.
    estimates = sorted(sum(rng.choices(delta, k=len(delta)))/len(delta) for _ in range(2000))
    return {"wins": sum(d>0 for d in delta), "ties": sum(d==0 for d in delta),
            "losses": sum(d<0 for d in delta), "mean_hit_gain": statistics.mean(delta),
            "bootstrap_95_mean_hit_gain": [estimates[50], estimates[1949]]}


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--checkpoint", type=Path, required=True)
    p.add_argument("--source", required=True)
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    if len(args.source) != 40 or any(c not in "0123456789abcdef" for c in args.source):
        raise ValueError("expected full source revision")
    args.output.mkdir(parents=True, exist_ok=True)
    torch.set_num_threads(1)
    torch.manual_seed(FIT_SEED)
    torch.use_deterministic_algorithms(True)
    digest = sha256(args.checkpoint)
    original = load_checkpoint(args.checkpoint, COMBINED_VARIANT).eval().requires_grad_(False)
    if original.head != "hybrid":
        raise ValueError("expected packaged hybrid MoE")
    data = {d: {split: generate_scenarios(d, split, per_family=n, seed=seed)
                for split, n, seed in (("train", TRAIN_PER_FAMILY, TRAIN_SEED),
                                      ("heldout", TEST_PER_FAMILY, TEST_SEED))}
            for d in DOMAINS}
    for d in DOMAINS:
        if {s.scenario_id for s in data[d]["train"]} & {s.scenario_id for s in data[d]["heldout"]}:
            raise ValueError("train/test overlap")
    demos = demonstrations([s for d in DOMAINS for s in data[d]["train"]])
    model_map = {"original_moe": original}
    training = {}
    for name, mode in (("generic_trained_moe", 0), ("semantic_trained_moe", 1)):
        candidate = load_checkpoint(args.checkpoint, COMBINED_VARIANT).eval().requires_grad_(False)
        candidate.scorer.requires_grad_(True)
        training[name] = fit(candidate, demos, mode)
        for key, value in original.state_dict().items():
            if not key.startswith("scorer.") and not torch.equal(value, candidate.state_dict()[key]):
                raise ValueError("frozen encoder changed")
        path = args.output / f"two-labs-{name}.pt"
        save_checkpoint(candidate, path, COMBINED_VARIANT)
        training[name]["checkpoint_sha256"] = sha256(path)
        training[name]["initial_checkpoint_sha256"] = digest
        training[name]["encoder_unchanged"] = True
        model_map[name] = candidate
    torch.manual_seed(FIT_SEED)
    mlp = nn.Sequential(nn.Linear(FEATURE_DIM, 32), nn.SiLU(), nn.Linear(32, 1)).eval()
    training["semantic_mlp"] = fit(mlp, demos, 2)
    mlp_path = args.output / "two-labs-semantic-mlp.pt"
    torch.save(mlp.state_dict(), mlp_path)
    training["semantic_mlp"]["checkpoint_sha256"] = sha256(mlp_path)
    model_map["semantic_mlp"] = mlp
    model_map["semantic_reset_memory"] = model_map["semantic_trained_moe"]

    train_by_domain = {d: data[d]["train"] for d in DOMAINS}
    original_snapshot = {k: v.clone() for k, v in original.state_dict().items()}
    for name, use_backbone in (("calibrated_set_moe", True), ("set_attention_mlp", False)):
        adapter, info = fit_calibrated_adapter(
            train_by_domain, observation_frame, original, seed=FIT_SEED, use_backbone=use_backbone
        )
        for key, value in original_snapshot.items():
            if not torch.equal(value, original.state_dict()[key]):
                raise ValueError("frozen BBK MoE backbone changed during adapter fit")
        adapter_path = args.output / f"two-labs-{name}.pt"
        torch.save(adapter.state_dict(), adapter_path)
        info["checkpoint_sha256"] = sha256(adapter_path)
        if use_backbone:
            info["initial_checkpoint_sha256"] = digest
            info["encoder_unchanged"] = True
        training[name] = info
        model_map[name] = adapter
    model_map["calibrated_set_moe_reset"] = model_map["calibrated_set_moe"]

    domains, raw = {}, {}
    for d in DOMAINS:
        heldout = data[d]["heldout"]
        results = {name: [evaluate(s, name, model_map.get(name), backbone=original) for s in heldout]
                   for name in POLICIES}
        raw[d] = results
        families = sorted({s.family for s in heldout})
        domains[d] = {"train_episodes": len(data[d]["train"]), "heldout_episodes": len(heldout),
                      "overall": {name: summary(rows) for name, rows in results.items()},
                      "families": {family: {name: summary([r for r in rows if r["family"] == family])
                                            for name, rows in results.items()} for family in families},
                      "paired_semantic": {name: paired(results["semantic_trained_moe"], rows)
                                          for name, rows in results.items() if name != "semantic_trained_moe"},
                      "paired_calibrated_set_moe": {name: paired(results["calibrated_set_moe"], rows)
                                                    for name, rows in results.items() if name != "calibrated_set_moe"},
                      "paired_by_family": {family: {name: paired(
                          [r for r in results["semantic_trained_moe"] if r["family"] == family],
                          [r for r in rows if r["family"] == family])
                          for name, rows in results.items() if name != "semantic_trained_moe"} for family in families}}
    if sha256(args.checkpoint) != digest:
        raise ValueError("package checkpoint changed")
    report = {"source_sha": args.source, "initial_checkpoint_sha256": digest,
              "variant": COMBINED_VARIANT, "head": original.head, "torch": str(torch.__version__),
              "training_seed": TRAIN_SEED, "heldout_seed": TEST_SEED, "fit_seed": FIT_SEED,
              "train_per_family": TRAIN_PER_FAMILY, "heldout_per_family": TEST_PER_FAMILY,
              "epochs": EPOCHS, "feature_names": list(FEATURE_NAMES), "training": training,
              "domains": domains, "scope": "synthetic research only; not production or real telemetry",
              "records": raw}
    path = args.output / "two-labs-benchmark.json"
    path.write_text(json.dumps(report, indent=2, allow_nan=False)+"\n")
    receipt = {k:v for k,v in report.items() if k != "records"}
    receipt["domains"] = {domain: {k:v for k,v in results.items() if k not in ("families", "paired_by_family")}
                          for domain, results in domains.items()}
    receipt["report_sha256"] = sha256(path)
    print("BBK_TWO_LABS_RECEIPT " + json.dumps(receipt, separators=(",", ":"), allow_nan=False))
    # Separate architecture and STOP/WAIT effects on fresh and shifted cases.
    from two_labs_controlled import run_controlled
    run_controlled(args, original, model_map["semantic_trained_moe"], observation_frame,
                   summary, paired, evaluate, digest)


if __name__ == "__main__":
    main()
