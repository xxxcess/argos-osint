#!/usr/bin/env python3
"""Train and serve the experimental, observation-only BBK policy variants."""

import argparse
import json
import random
import sys
import time
from collections import defaultdict
from pathlib import Path

import torch
from torch import nn
from torch.nn import functional as F

from features import (
    BOARD_CHANNELS,
    MAX_ENTITIES,
    NODE_FEATURES,
    Frame,
    Relation,
    build_frame,
)


VARIANTS = ("cnn-gnn", "cnn-gnn-gru", "cnn-gnn-tcn", "cnn-gnn-gru-tcn")
CHECKPOINT_VERSION = 1
WIDTH = 32
SPATIAL_CHANNELS = 24
UNITS_PER_BATCH = 8
STEPS_PER_CHUNK = 8
TCN_HISTORY = 6
ROLLOUT_TEMPERATURE = 1.25


class MessageLayer(nn.Module):
    def __init__(self):
        super().__init__()
        self.relation_scale = nn.Parameter(torch.ones(len(Relation) - 1, WIDTH))
        self.combine = nn.Linear(2 * WIDTH, WIDTH)
        self.normalize = nn.LayerNorm(WIDTH)

    def forward(self, nodes, adjacency):
        by_relation = adjacency @ nodes.unsqueeze(1)
        incoming = (by_relation * self.relation_scale[None, :, None, :]).sum(dim=1)
        update = self.combine(torch.cat((nodes, incoming), dim=-1))
        return self.normalize(nodes + F.silu(update))


class TemporalCNN(nn.Module):
    """Two left-padded convolutions with a seven-observation receptive field."""

    def __init__(self):
        super().__init__()
        self.local = nn.Conv1d(WIDTH, WIDTH, kernel_size=3)
        self.dilated = nn.Conv1d(WIDTH, WIDTH, kernel_size=3, dilation=2)

    def forward(self, sequence, state):
        history = torch.cat((state, sequence), dim=1) if state is not None else sequence
        channels = history.transpose(1, 2)
        local = F.silu(self.local(F.pad(channels, (2, 0))))
        context = self.dilated(F.pad(local, (4, 0))).transpose(1, 2)
        return context[:, -sequence.size(1):], history[:, -TCN_HISTORY:]


class FusedTemporal(nn.Module):
    """Independent recurrent and windowed histories of the same observation stream."""

    def __init__(self):
        super().__init__()
        self.gru = nn.GRU(WIDTH, WIDTH, batch_first=True)
        self.tcn = TemporalCNN()

    def forward(self, sequence, state):
        recurrent_state, window = state if state is not None else (None, None)
        recurrent, recurrent_state = self.gru(sequence, recurrent_state)
        recent, window = self.tcn(sequence, window)
        return torch.cat((recurrent, recent), dim=-1), (recurrent_state, window)


class Policy(nn.Module):
    def __init__(self, variant):
        super().__init__()
        self.spatial = nn.Sequential(
            nn.Conv2d(BOARD_CHANNELS, 16, kernel_size=3, padding=1),
            nn.SiLU(),
            nn.Conv2d(16, SPATIAL_CHANNELS, kernel_size=3, padding=1),
            nn.SiLU(),
        )
        self.node_input = nn.Linear(NODE_FEATURES + SPATIAL_CHANNELS, WIDTH)
        self.graph = nn.ModuleList([MessageLayer(), MessageLayer()])
        self.scorer = nn.Sequential(nn.Linear(3 * WIDTH, WIDTH), nn.SiLU(), nn.Linear(WIDTH, 1))
        self.register_buffer("edge_types", torch.arange(1, len(Relation)), persistent=False)
        self.temporal = {
            "cnn-gnn": lambda: None,
            "cnn-gnn-gru": lambda: nn.GRU(WIDTH, WIDTH, batch_first=True),
            "cnn-gnn-tcn": TemporalCNN,
            "cnn-gnn-gru-tcn": FusedTemporal,
        }[variant]()
        if isinstance(self.temporal, FusedTemporal):
            self.temporal_query = nn.Sequential(nn.Linear(2 * WIDTH, WIDTH), nn.SiLU())
        elif self.temporal is not None:
            self.temporal_query = nn.Linear(WIDTH, WIDTH)

    def forward(self, frame, steps, state=None):
        # Encode each board independently. Tile embeddings attach to nodes by cell.
        tiles = self.spatial(frame.board.float()).flatten(2).transpose(1, 2)
        tile_features = tiles.gather(1, frame.cells.unsqueeze(-1).expand(-1, -1, SPATIAL_CHANNELS))
        nodes = F.silu(self.node_input(torch.cat((frame.nodes, tile_features), dim=-1)))
        edges = frame.relations[:, None] == self.edge_types[None, :, None, None]
        # Average neighbors of each type. No action slot or teacher score is an input.
        adjacency = edges.float() / edges.sum(dim=-1, keepdim=True).clamp_min(1)
        for layer in self.graph:
            nodes = layer(nodes, adjacency)
        candidates = nodes[:, MAX_ENTITIES:]
        actor = nodes[:, 0]
        actor_by_action = actor.unsqueeze(1).expand_as(candidates)
        decision = torch.cat((actor_by_action, candidates, actor_by_action * candidates), dim=-1)
        logits = self.scorer(decision).squeeze(-1)

        if self.temporal is not None:
            context, state = self.temporal(actor.reshape(-1, steps, WIDTH), state)
            query = self.temporal_query(context.flatten(0, 1)).unsqueeze(1)
            logits = logits + (query * candidates).sum(dim=-1) / WIDTH**0.5

        return logits.masked_fill(~frame.legal, -1e9), state


def decision_rows(source):
    for line in source:
        row = json.loads(line)
        if row["event"] != "decision":
            raise ValueError("expected a BBK decision event")
        yield row


def unit_key(row):
    # These IDs select private state slots. The model receives no numeric unit IDs.
    return row["game"], row["observation"]["unit"]["id"]


def load_training(path):
    sequences = defaultdict(list)
    frames, labels = [], []
    with path.open(encoding="utf-8") as source:
        for index, row in enumerate(decision_rows(source)):
            teacher = row["teacher"]
            if not 0 <= teacher < len(row["actions"]):
                raise ValueError("teacher index is outside the legal action shortlist")
            frames.append(build_frame(row))
            informative = len(row["actions"]) > 1 and not row.get("forced", False)
            labels.append(teacher if informative else -1)
            # Index zero is a padding observation. Its label is always excluded.
            sequences[unit_key(row)].append(index + 1)
    if not any(label >= 0 for label in labels):
        raise ValueError("training needs at least one choice among legal actions")
    packed = Frame(*(torch.stack((torch.zeros_like(items[0]), *items)) for items in zip(*frames)))
    return packed, torch.tensor([-1, *labels]), sequences


def batches(sequences, rng):
    # Batches of comparable length keep padding minimal. Each unit's chronology
    # stays intact through every epoch, independent of the shuffled batch order.
    ordered = sorted(sequences.values(), key=len)
    groups = [ordered[index:index + UNITS_PER_BATCH] for index in range(0, len(ordered), UNITS_PER_BATCH)]
    rng.shuffle(groups)
    return groups


def sequence_logits(policy, frames, groups):
    """Replay one batch of unit histories at a time with bounded backpropagation."""
    for group in groups:
        temporal_state = None
        for start in range(0, max(map(len, group)), STEPS_PER_CHUNK):
            chunk = [unit[start:start + STEPS_PER_CHUNK] for unit in group]
            steps = max(map(len, chunk))
            indices = torch.tensor([row + [0] * (steps - len(row)) for row in chunk]).flatten()
            sample = Frame(*(field.index_select(0, indices) for field in frames))
            logits, next_state = policy(sample, steps, temporal_state)
            # Carry context into the next chunk, truncating backpropagation here.
            if isinstance(next_state, tuple):
                temporal_state = tuple(part.detach() for part in next_state)
            elif next_state is not None:
                temporal_state = next_state.detach()
            yield indices, logits


def pass_sequences(policy, frames, labels, groups, optimizer=None):
    count, correct, accumulated_loss = 0, 0, 0.0
    for indices, logits in sequence_logits(policy, frames, groups):
        teacher = labels.index_select(0, indices)
        keep = teacher >= 0
        if keep.any():
            scored, expected = logits[keep], teacher[keep]
            loss = F.cross_entropy(scored, expected)
            if optimizer is not None:
                optimizer.zero_grad(set_to_none=True)
                loss.backward()
                nn.utils.clip_grad_norm_(policy.parameters(), 1.0)
                optimizer.step()
            count += expected.numel()
            correct += (scored.argmax(dim=1) == expected).sum().item()
            accumulated_loss += loss.item() * expected.numel()
    return {"decisions": count, "teacher_agreement": correct / count, "mean_loss": accumulated_loss / count}


def save_checkpoint(policy, path, variant):
    path.parent.mkdir(parents=True, exist_ok=True)
    torch.save({
        "version": CHECKPOINT_VERSION,
        "variant": variant,
        "state": policy.state_dict(),
    }, path)


def load_checkpoint(path, variant):
    checkpoint = torch.load(path, map_location="cpu", weights_only=True)
    if checkpoint["version"] != CHECKPOINT_VERSION or checkpoint["variant"] != variant:
        raise ValueError("checkpoint version or policy variant does not match this worker")
    policy = Policy(variant)
    policy.load_state_dict(checkpoint["state"])
    return policy


def train(args):
    torch.manual_seed(args.seed)
    frames, labels, sequences = load_training(args.data)
    policy = Policy(args.variant)
    training_start = time.monotonic()
    rng = random.Random(args.seed)
    optimizer = torch.optim.AdamW(policy.parameters(), lr=0.002)
    for epoch in range(1, args.epochs + 1):
        stats = pass_sequences(policy, frames, labels, batches(sequences, rng), optimizer)
        print(f"{args.variant} epoch {epoch}/{args.epochs} loss {stats['mean_loss']:.4f}", file=sys.stderr)
    training_seconds = time.monotonic() - training_start
    policy.eval()
    with torch.inference_mode():
        stats = pass_sequences(policy, frames, labels, batches(sequences, rng))
    save_checkpoint(policy, args.checkpoint, args.variant)
    print(json.dumps({
        "variant": args.variant,
        "seed": args.seed,
        "epochs": args.epochs,
        "training_games": len({game for game, _ in sequences}),
        "training_records": labels.numel() - 1,
        "training_decisions": stats["decisions"],
        "training_teacher_agreement": stats["teacher_agreement"],
        "training_mean_loss": stats["mean_loss"],
        "training_seconds": training_seconds,
        "parameters": sum(parameter.numel() for parameter in policy.parameters()),
        "torch": str(torch.__version__),
    }, allow_nan=False))


def serve(args):
    policy = load_checkpoint(args.checkpoint, args.variant)
    policy.eval()
    sampler = torch.Generator() if args.sample_seed is not None else None
    current_game, memory = None, {}
    with torch.inference_mode():
        for row in decision_rows(sys.stdin):
            if "teacher" in row:
                raise ValueError("a simulator evaluation request carried a teacher label")
            game, unit = unit_key(row)
            if game != current_game:
                current_game = game
                memory.clear()
                if sampler is not None:
                    sampler.manual_seed((args.sample_seed + game) % (1 << 64))
            # A temporal model still sees an observation with a forced or sole action.
            if len(row["actions"]) == 1 and policy.temporal is None:
                reply = {"selected": 0}
                if sampler is not None:
                    reply["log_probability"] = 0.0
            else:
                sample = Frame(*(field.unsqueeze(0) for field in build_frame(row)))
                logits, state = policy(sample, 1, memory.get(unit))
                if state is not None:
                    memory[unit] = state
                if sampler is None:
                    reply = {"selected": logits.argmax(dim=1).item()}
                elif len(row["actions"]) == 1:
                    reply = {"selected": 0, "log_probability": 0.0}
                else:
                    log_probs = F.log_softmax(logits[0] / ROLLOUT_TEMPERATURE, dim=-1)
                    selected = torch.multinomial(log_probs.exp(), 1, generator=sampler).item()
                    reply = {"selected": selected, "log_probability": log_probs[selected].item()}
            print(json.dumps(reply, allow_nan=False), flush=True)


def configure_torch():
    torch.set_num_threads(1)
    torch.set_num_interop_threads(1)
    torch.use_deterministic_algorithms(True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    train_parser = commands.add_parser("train")
    serve_parser = commands.add_parser("serve")
    for command_parser in (train_parser, serve_parser):
        command_parser.add_argument("--variant", required=True, choices=VARIANTS)
        command_parser.add_argument("--checkpoint", required=True, type=Path)
    train_parser.add_argument("--data", required=True, type=Path)
    train_parser.add_argument("--seed", default=42, type=int)
    train_parser.add_argument("--epochs", default=8, type=int, choices=range(1, 51), metavar="[1..50]")
    serve_parser.add_argument("--sample-seed", type=int)
    args = parser.parse_args()

    configure_torch()
    if args.command == "train":
        train(args)
    else:
        serve(args)


if __name__ == "__main__":
    main()
