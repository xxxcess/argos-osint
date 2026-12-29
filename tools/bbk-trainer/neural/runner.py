#!/usr/bin/env python3
"""Train and serve the experimental, observation-only BBK policy variants."""

import argparse
import json
import random
import sys
import time
from collections import OrderedDict, defaultdict
from dataclasses import dataclass, field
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


# Legacy workstation packs copy the runner without the trainer publisher.
# Do not search the system environment for a replacement in those packs.
if Path(__file__).with_name("cloud_telemetry.py").is_file():
    import cloud_telemetry
else:
    cloud_telemetry = None


COMBINED_VARIANT = "cnn-gnn-gru-tcn"
VARIANTS = ("cnn-gnn", "cnn-gnn-gru", "cnn-gnn-tcn", COMBINED_VARIANT)
CHECKPOINT_VERSION = 1
WIDTH = 32
VALUE_FEATURES = 2 * WIDTH
SPATIAL_CHANNELS = 24
UNITS_PER_BATCH = 8
STEPS_PER_CHUNK = 8
TCN_HISTORY = 6
ROLLOUT_TEMPERATURE = 1.25
MAX_LIVE_GAMES = 8
MAX_LIVE_UNITS = 6  # V4 permits up to three units on each team.

TemporalState = torch.Tensor | tuple[torch.Tensor, torch.Tensor]


def experimental_scorer(head):
    # Existing Embedded packs bundle the legacy worker and feature adapter.
    from decision_head import DecisionHead

    return DecisionHead(head)


@dataclass
class LiveGame:
    memory: dict[str, TemporalState] = field(default_factory=dict)
    pending: tuple[int, str, TemporalState | None] | None = None
    committed_revision: int | None = None
    pending_choice: tuple[dict, list[float], int] | None = None

    def commit(self, revision):
        if self.pending is None or self.pending[0] != revision:
            return False
        _, unit, state = self.pending
        if state is not None:
            self.memory[unit] = state
        self.pending = None
        self.committed_revision = revision
        # A rejected, superseded or reset proposal never becomes a played action.
        choice, self.pending_choice = self.pending_choice, None
        if choice is not None and cloud_telemetry is not None and cloud_telemetry.enabled():
            row, logits, selected = choice
            cloud_telemetry.board(row, logits, selected, greedy=selected)
        return True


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

    def forward(self, sequence, state, *, reset_gru=False):
        recurrent_state, window = state if state is not None else (None, None)
        if reset_gru:
            # The ablation retains the GRU's current-observation transform and the
            # same TCN history. Treat every step as a separate one-step GRU input.
            current, _ = self.gru(sequence.reshape(-1, 1, WIDTH))
            recurrent = current.reshape_as(sequence)
            recurrent_state = recurrent[:, -1].unsqueeze(0)
        else:
            recurrent, recurrent_state = self.gru(sequence, recurrent_state)
        recent, window = self.tcn(sequence, window)
        return torch.cat((recurrent, recent), dim=-1), (recurrent_state, window)


class Policy(nn.Module):
    def __init__(self, variant, head=None):
        super().__init__()
        if head is not None and variant != COMBINED_VARIANT:
            raise ValueError("experimental heads require the combined temporal encoder")
        self.head = head
        self.spatial = nn.Sequential(
            nn.Conv2d(BOARD_CHANNELS, 16, kernel_size=3, padding=1),
            nn.SiLU(),
            nn.Conv2d(16, SPATIAL_CHANNELS, kernel_size=3, padding=1),
            nn.SiLU(),
        )
        self.node_input = nn.Linear(NODE_FEATURES + SPATIAL_CHANNELS, WIDTH)
        self.graph = nn.ModuleList([MessageLayer(), MessageLayer()])
        self.scorer = (
            nn.Sequential(nn.Linear(3 * WIDTH, WIDTH), nn.SiLU(), nn.Linear(WIDTH, 1))
            if head is None
            else experimental_scorer(head)
        )
        self.register_buffer("edge_types", torch.arange(1, len(Relation)), persistent=False)
        self.temporal = {
            "cnn-gnn": lambda: None,
            "cnn-gnn-gru": lambda: nn.GRU(WIDTH, WIDTH, batch_first=True),
            "cnn-gnn-tcn": TemporalCNN,
            COMBINED_VARIANT: FusedTemporal,
        }[variant]()
        if isinstance(self.temporal, FusedTemporal):
            self.temporal_query = nn.Sequential(nn.Linear(2 * WIDTH, WIDTH), nn.SiLU())
        elif self.temporal is not None:
            self.temporal_query = nn.Linear(WIDTH, WIDTH)

    def forward(self, frame, steps, state=None, *, reset_gru=False, with_value_features=False):
        nodes = self.encode_frame(frame)
        return self.score_encoded(frame, nodes, steps, state, reset_gru=reset_gru,
                                  with_value_features=with_value_features)

    def encode_frame(self, frame):
        """Share immutable spatial features within one decision and encoder revision."""
        # Encode each board independently. Tile embeddings attach to nodes by cell.
        tiles = self.spatial(frame.board.float()).flatten(2).transpose(1, 2)
        tile_features = tiles.gather(1, frame.cells.unsqueeze(-1).expand(-1, -1, SPATIAL_CHANNELS))
        nodes = F.silu(self.node_input(torch.cat((frame.nodes, tile_features), dim=-1)))
        return nodes

    def score_encoded(self, frame, nodes, steps, state=None, *, reset_gru=False, with_value_features=False):
        """Each exit starts at the incoming history. Commit only the chosen exit's state."""
        edges = frame.relations[:, None] == self.edge_types[None, :, None, None]
        # Average neighbors of each type. No action slot or teacher score is an input.
        adjacency = edges.float() / edges.sum(dim=-1, keepdim=True).clamp_min(1)
        for layer in self.graph:
            nodes = layer(nodes, adjacency)
        candidates = nodes[:, MAX_ENTITIES:]
        actor = nodes[:, 0]
        query = None
        if self.temporal is not None:
            sequence = actor.reshape(-1, steps, WIDTH)
            if reset_gru:
                context, state = self.temporal(sequence, state, reset_gru=True)
            else:
                context, state = self.temporal(sequence, state)
            query = self.temporal_query(context.flatten(0, 1))

        # The experimental scorers all see the same history-conditioned inputs.
        scorer_actor = actor if self.head is None else actor + query
        actor_by_action = scorer_actor.unsqueeze(1).expand_as(candidates)
        decision = torch.cat((actor_by_action, candidates, actor_by_action * candidates), dim=-1)
        if self.head is None:
            logits = self.scorer(decision).squeeze(-1)
        else:
            logits = self.scorer(decision, torch.cat((actor, query), dim=-1))
        if query is not None:
            logits = logits + (query.unsqueeze(1) * candidates).sum(dim=-1) / WIDTH**0.5

        logits = logits.masked_fill(~frame.legal, -1e9)
        if with_value_features:
            projected_context = query if query is not None else torch.zeros_like(actor)
            return logits, state, torch.cat((actor, projected_context), dim=-1)
        return logits, state


def decision_rows(source, events=("decision",)):
    for line in source:
        row = json.loads(line)
        if row["event"] not in events:
            raise ValueError("unexpected BBK worker event")
        yield row


def unit_key(row):
    # These IDs select private state slots. The model receives no numeric unit IDs.
    return row["game"], row["observation"]["unit"]["id"]


def live_uint(row, field_name, bits):
    value = row[field_name]
    if type(value) is not int or not 0 <= value < 1 << bits:
        raise ValueError(f"live BBK {field_name} must be an unsigned {bits}-bit integer")
    return value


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


def sequence_logits(policy, frames, groups, *, with_value_features=False):
    """Replay one batch of unit histories at a time with bounded backpropagation."""
    output_options = {"with_value_features": True} if with_value_features else {}
    for group in groups:
        temporal_state = None
        for start in range(0, max(map(len, group)), STEPS_PER_CHUNK):
            chunk = [unit[start:start + STEPS_PER_CHUNK] for unit in group]
            steps = max(map(len, chunk))
            indices = torch.tensor([row + [0] * (steps - len(row)) for row in chunk]).flatten()
            sample = Frame(*(field.index_select(0, indices) for field in frames))
            logits, next_state, *features = policy(sample, steps, temporal_state, **output_options)
            # Carry context into the next chunk, truncating backpropagation here.
            if isinstance(next_state, tuple):
                temporal_state = tuple(part.detach() for part in next_state)
            elif next_state is not None:
                temporal_state = next_state.detach()
            yield indices, logits, *features


def pass_sequences(policy, frames, labels, groups, optimizer=None):
    count, correct, updates, accumulated_loss = 0, 0, 0, 0.0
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
                updates += 1
            count += expected.numel()
            correct += (scored.argmax(dim=1) == expected).sum().item()
            accumulated_loss += loss.item() * expected.numel()
    return {
        "decisions": count,
        "optimizer_steps": updates,
        "teacher_agreement": correct / count,
        "mean_loss": accumulated_loss / count,
    }


def save_checkpoint(policy, path, variant):
    path.parent.mkdir(parents=True, exist_ok=True)
    checkpoint = {
        "version": CHECKPOINT_VERSION,
        "variant": variant,
        "state": policy.state_dict(),
    }
    if policy.head is not None:
        checkpoint["head"] = policy.head
    torch.save(checkpoint, path)


def load_checkpoint(path, variant):
    checkpoint = torch.load(path, map_location="cpu", weights_only=True)
    if checkpoint["version"] != CHECKPOINT_VERSION or checkpoint["variant"] != variant:
        raise ValueError("checkpoint version or policy variant does not match this worker")
    policy = Policy(variant, head=checkpoint.get("head"))
    policy.load_state_dict(checkpoint["state"])
    return policy


def training_policy(variant, head, initialize):
    if head is None:
        return Policy(variant)
    policy = load_checkpoint(initialize, variant)
    if policy.head is not None:
        raise ValueError("initialize experimental heads from a legacy shared encoder checkpoint")
    policy.requires_grad_(False)
    policy.head = head
    policy.scorer = experimental_scorer(head)
    return policy


def train(args):
    torch.manual_seed(args.seed)
    frames, labels, sequences = load_training(args.data)
    policy = training_policy(args.variant, args.head, args.initialize)
    training_start = time.monotonic()
    rng = random.Random(args.seed)
    trainable = [parameter for parameter in policy.parameters() if parameter.requires_grad]
    optimizer = torch.optim.AdamW(trainable, lr=0.002)
    exposures, optimizer_steps = 0, 0
    for epoch in range(1, args.epochs + 1):
        stats = pass_sequences(policy, frames, labels, batches(sequences, rng), optimizer)
        exposures += stats["decisions"]
        optimizer_steps += stats["optimizer_steps"]
        print(f"{args.variant} epoch {epoch}/{args.epochs} loss {stats['mean_loss']:.4f}", file=sys.stderr)
    training_seconds = time.monotonic() - training_start
    policy.eval()
    with torch.inference_mode():
        stats = pass_sequences(policy, frames, labels, batches(sequences, rng))
    save_checkpoint(policy, args.checkpoint, args.variant)
    print(json.dumps({
        "variant": args.variant,
        "head": policy.head or "legacy",
        "seed": args.seed,
        "epochs": args.epochs,
        "training_games": len({game for game, _ in sequences}),
        "training_records": labels.numel() - 1,
        "training_decisions": stats["decisions"],
        "training_exposures": exposures,
        "optimizer_steps": optimizer_steps,
        "training_teacher_agreement": stats["teacher_agreement"],
        "training_mean_loss": stats["mean_loss"],
        "training_seconds": training_seconds,
        "parameters": sum(parameter.numel() for parameter in policy.parameters()),
        "head_parameters": sum(parameter.numel() for parameter in policy.scorer.parameters()),
        "trainable_parameters": sum(parameter.numel() for parameter in trainable),
        "torch": str(torch.__version__),
    }, allow_nan=False))


def serve(args):
    policy = load_checkpoint(args.checkpoint, args.variant)
    policy.eval()
    sampler = torch.Generator() if args.sample_seed is not None else None
    memory_options = {"reset_gru": True} if getattr(args, "reset_gru", False) else {}
    current_game, memory = None, {}
    live_games = OrderedDict() if args.live else None
    events = ("decision", "commit", "reset") if args.live else ("decision",)
    if args.live:
        print(json.dumps({"ready": True, "variant": args.variant, "version": CHECKPOINT_VERSION}), flush=True)
    with torch.inference_mode():
        for row in decision_rows(sys.stdin, events):
            if "teacher" in row:
                raise ValueError("a simulator evaluation request carried a teacher label")
            if "critic_state" in row:
                raise ValueError("a BBK actor request carried training-only critic state")
            session = None
            if live_games is not None:
                game = live_uint(row, "game", 32)
                if row["event"] == "reset":
                    live_games.pop(game, None)
                    print(json.dumps({"reset": True}), flush=True)
                    continue
                revision = live_uint(row, "revision", 64)
                if row["event"] == "commit":
                    saved = live_games.get(game)
                    committed = saved is not None and saved.commit(revision)
                    if committed:
                        live_games.move_to_end(game)
                    print(json.dumps({"committed": committed}), flush=True)
                    continue
                _, unit = unit_key(row)
                if game not in live_games:
                    if len(live_games) == MAX_LIVE_GAMES:
                        live_games.popitem(last=False)
                    live_games[game] = LiveGame()
                session = live_games[game]
                live_games.move_to_end(game)
                if session.committed_revision is not None and revision <= session.committed_revision:
                    raise ValueError("live BBK observation preceded an already committed revision")
                if unit not in session.memory and len(session.memory) == MAX_LIVE_UNITS:
                    raise ValueError("live BBK game exceeded its unit history budget")
                memory = session.memory
            else:
                game, unit = unit_key(row)
                if game != current_game:
                    current_game = game
                    memory.clear()
                    if sampler is not None:
                        sampler.manual_seed((args.sample_seed + game) % (1 << 64))

            state = None
            # A temporal model still sees an observation with a forced or sole action.
            if len(row["actions"]) == 1 and policy.temporal is None:
                reply = {"selected": 0}
                if sampler is not None:
                    reply["log_probability"] = 0.0
            else:
                sample = Frame(*(field.unsqueeze(0) for field in build_frame(row)))
                logits, state = policy(sample, 1, memory.get(unit), **memory_options)
                if sampler is None:
                    reply = {"selected": logits.argmax(dim=1).item()}
                elif len(row["actions"]) == 1:
                    reply = {"selected": 0, "log_probability": 0.0}
                else:
                    log_probs = F.log_softmax(logits[0] / ROLLOUT_TEMPERATURE, dim=-1)
                    selected = torch.multinomial(log_probs.exp(), 1, generator=sampler).item()
                    reply = {"selected": selected, "log_probability": log_probs[selected].item()}
            pending_choice = None
            if (len(row["actions"]) > 1 and not row.get("forced")
                    and cloud_telemetry is not None and cloud_telemetry.enabled()):
                legal = logits[0, :len(row["actions"])]
                selected = reply["selected"]
                if session is None:
                    cloud_telemetry.board(row, legal.tolist(), selected, greedy=legal.argmax().item(),
                                          basis="Exploration" if sampler is not None else "Neural")
                else:
                    # Hold only action kinds and mode alongside scores until commit.
                    public = {"observation": {"board": {"mode": row["observation"]["board"]["mode"]}},
                              "actions": [{"kind": a["kind"]} for a in row["actions"]]}
                    pending_choice = public, legal.tolist(), selected
            if session is not None:
                # Product observations enter history only after the engine accepts the action.
                session.pending = revision, unit, state
                session.pending_choice = pending_choice
            elif state is not None:
                memory[unit] = state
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
    train_parser.add_argument("--head", metavar="{dense,moe,hybrid}")
    train_parser.add_argument("--initialize", type=Path, help="combined checkpoint supplying the frozen encoder")
    worker_modes = serve_parser.add_mutually_exclusive_group()
    worker_modes.add_argument("--sample-seed", type=int)
    worker_modes.add_argument("--live", action="store_true")
    worker_modes.add_argument(
        "--reset-gru", action="store_true", help="reset the combined policy's GRU at each decision for evaluation",
    )
    args = parser.parse_args()
    if args.command == "train":
        if (args.head is None) != (args.initialize is None):
            train_parser.error("--head and --initialize must be supplied together")
        if args.head is not None:
            from decision_head import HEADS

            if args.variant != COMBINED_VARIANT:
                train_parser.error("--head requires cnn-gnn-gru-tcn")
            if args.head not in HEADS:
                train_parser.error(f"--head must be one of {', '.join(HEADS)}")
    elif args.reset_gru and args.variant != COMBINED_VARIANT:
        serve_parser.error("--reset-gru requires cnn-gnn-gru-tcn")

    configure_torch()
    if args.command == "train":
        train(args)
    else:
        serve(args)


if __name__ == "__main__":
    main()
