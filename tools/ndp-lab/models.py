"""NDP / LNDP growing neural cloud models and diagnostics.

Pure Python 3.12 stdlib only. Terminology and relation kinds align with
`crates/argos-osint-core/src/graph_policy.rs` at a compact micro-lab scale.

Literature references:
- Najarro, Sudhakaran & Risi (2023), arXiv:2307.08197 (NDP: Diff/Gen/Edge models).
- Nisioti, Plantec, Montero, Pedersen & Risi (2024), arXiv:2405.08510
  (intrinsic lineage state + lateral inhibition for neuronal diversity).
- Plantec, Pedersen, Montero, Nisioti & Risi (ALife 2024), arXiv:2406.09787
  (LNDP: activity/feedback-gated structural plasticity + spontaneous activity).
"""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
import math
import random
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

# Reference bounds from crates/argos-osint-core/src/graph_policy.rs
GRAPH_POLICY_MAX_NODES = 256
GRAPH_POLICY_MAX_EDGES = 1024
RELATIONS: Tuple[str, ...] = (
    "Adjacent",
    "Contains",
    "Recorded",
    "Candidate",
    "LastSeen",
    "Supports",
)
NUM_RELATIONS = len(RELATIONS)

# Fleetworks 5 primitive hubs (protected seed graph)
PRIMITIVES: Tuple[str, ...] = (
    "Perception",
    "Memory",
    "Association",
    "Prediction",
    "Attention",
)
NUM_PRIMITIVES = len(PRIMITIVES)

# Compact micro-lab caps (same structural contract, smaller CPU budget)
INPUT_DIM = 6
INPUT_NODES: Tuple[int, ...] = tuple(range(INPUT_DIM))
PRIMITIVE_NODES: Tuple[int, ...] = tuple(range(INPUT_DIM, INPUT_DIM + NUM_PRIMITIVES))
OUTPUT_NODE = INPUT_DIM + NUM_PRIMITIVES
SEED_NODES = OUTPUT_NODE + 1  # 12 protected nodes: 6 inputs + 5 primitives + 1 output
LAB_MAX_NODES = 24
LAB_MAX_EDGES = 96
MESSAGE_HOPS = 2  # Mirrors Encoder::layers: [MessageLayer; 2]
LOGIT_SCALE = 2.0

DEV_STATE_DIM = 3
LINEAGE_DIM = 2


def _sigmoid(x: float) -> float:
    if x >= 35.0:
        return 1.0
    if x <= -35.0:
        return 0.0
    return 1.0 / (1.0 + math.exp(-x))


def _clamp(x: float, lo: float, hi: float) -> float:
    if x < lo:
        return lo
    if x > hi:
        return hi
    return x


def _infer_relation(src: int, dst: int) -> int:
    """Assign a graph_policy.rs Relation id from endpoint roles."""
    if dst == OUTPUT_NODE:
        return 1  # Contains
    if src < INPUT_DIM:
        return 2 if dst % 2 == 0 else 4  # Recorded / LastSeen
    if src in PRIMITIVE_NODES and dst in PRIMITIVE_NODES:
        return 0 if abs(src - dst) <= 1 else 3  # Adjacent / Candidate
    if dst >= SEED_NODES:
        return 3  # Candidate
    return 5  # Supports


def _seed_edges() -> List[Tuple[int, int, int]]:
    """Minimal protected seed topology (12 nodes, 31 edges)."""
    edges: List[Tuple[int, int, int]] = []
    # Inputs -> Perception(6), Memory(7), Association(8)
    for inp in INPUT_NODES:
        for hub in (6, 7, 8):
            edges.append((inp, hub, _infer_relation(inp, hub)))
    # Lower hubs -> Prediction(9), Attention(10)
    for src in (6, 7, 8):
        for dst in (9, 10):
            edges.append((src, dst, _infer_relation(src, dst)))
    # Lateral feedback between Prediction and Attention
    edges.append((9, 10, 0))  # Adjacent
    edges.append((10, 9, 0))  # Adjacent
    # All 5 primitive hubs -> Output(11)
    for hub in PRIMITIVE_NODES:
        edges.append((hub, OUTPUT_NODE, 1))  # Contains
    return edges


def _large_edges() -> List[Tuple[int, int, int]]:
    """Equal-max-capacity fixed graph (24 nodes, 79 edges <= LAB_MAX_EDGES).

    Every pair of inputs feeds a dedicated interneuron (12 interneurons) so
    FixedLarge has full nonlinear interaction capacity without dynamic growth.
    """
    edges = _seed_edges()
    pairs = (
        (0, 1),
        (2, 3),
        (4, 5),
        (0, 2),
        (1, 3),
        (2, 4),
        (3, 5),
        (0, 4),
        (1, 5),
        (0, 3),
        (1, 4),
        (2, 5),
    )
    for idx, (a, b) in enumerate(pairs):
        node = SEED_NODES + idx
        hub = 6 + (idx % 3)
        edges.append((a, node, 2))  # Recorded
        edges.append((b, node, 4))  # LastSeen
        edges.append((hub, node, 3))  # Candidate
        edges.append((node, OUTPUT_NODE, 1))  # Contains
    assert len(edges) <= LAB_MAX_EDGES
    return edges


def _mlp_param_count(in_dim: int, hidden: int, out_dim: int) -> int:
    return (in_dim * hidden + hidden) + (hidden * out_dim + out_dim)


def _eval_mlp(
    params: Sequence[float],
    offset: int,
    x: Sequence[float],
    hidden: int,
    out_dim: int,
) -> Tuple[List[float], int]:
    """Evaluate a 1-hidden-layer tanh MLP from a flat parameter slice."""
    in_dim = len(x)
    pos = offset
    h = [0.0] * hidden
    for j in range(hidden):
        acc = params[pos + in_dim]
        for i in range(in_dim):
            acc += params[pos + i] * x[i]
        h[j] = math.tanh(acc)
        pos += in_dim + 1
    out = [0.0] * out_dim
    for k in range(out_dim):
        acc = params[pos + hidden]
        for j in range(hidden):
            acc += params[pos + j] * h[j]
        out[k] = math.tanh(acc)
        pos += hidden + 1
    return out, pos


def _eval_linear(
    params: Sequence[float], offset: int, x: Sequence[float], out_dim: int
) -> Tuple[List[float], int]:
    in_dim = len(x)
    pos = offset
    out = [0.0] * out_dim
    for k in range(out_dim):
        acc = params[pos + in_dim]
        for i in range(in_dim):
            acc += params[pos + i] * x[i]
        out[k] = math.tanh(acc)
        pos += in_dim + 1
    return out, pos


def _node_role_features(idx: int) -> List[float]:
    if idx < INPUT_DIM:
        return [1.0, (idx / max(1, INPUT_DIM - 1)) * 2.0 - 1.0, 0.0]
    if idx == OUTPUT_NODE:
        return [-1.0, 0.0, 1.0]
    return [0.0, 0.25, 0.0]


def _canonical_json(obj: Any) -> str:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"))


def _state_digest(snap: Dict[str, Any]) -> str:
    return hashlib.sha256(_canonical_json(snap).encode("utf-8")).hexdigest()


def _forward_two_hop(
    n_nodes: int,
    sources: Sequence[int],
    targets: Sequence[int],
    weights: Sequence[float],
    relations: Sequence[int],
    biases: Sequence[float],
    rel_scales: Sequence[float],
    own_scale: float,
    features: Sequence[float],
    step: int = 0,
    spont_amp: float = 0.0,
) -> Tuple[float, List[float], List[float], List[float], List[float]]:
    """Fast 2-hop relation-scaled message passing + readout mirroring graph_policy.rs.

    Uses variance-preserving 1/sqrt(deg) normalization so scalar hubs remain
    well-conditioned as fan-in varies between 3 and 15+ edges.
    """
    tanh = math.tanh
    sqrt = math.sqrt
    h0 = [0.0] * n_nodes
    for i in range(INPUT_DIM):
        h0[i] = features[i]
    if spont_amp > 0.0:
        sin = math.sin
        for i in range(INPUT_DIM, n_nodes):
            if i != OUTPUT_NODE:
                h0[i] = spont_amp * sin(step * 0.7 + i * 1.6180339)

    deg = [0] * n_nodes
    msg1 = [0.0] * n_nodes
    n_edges = len(sources)
    eff_w = [0.0] * n_edges
    for e in range(n_edges):
        w = weights[e] * rel_scales[relations[e]]
        eff_w[e] = w
        t = targets[e]
        deg[t] += 1
        if t != OUTPUT_NODE:
            msg1[t] += w * h0[sources[e]]

    deg_inv = [1.0 / sqrt(d) if d > 0 else 1.0 for d in deg]

    h1 = [0.0] * n_nodes
    for i in range(INPUT_DIM):
        h1[i] = features[i]
    for i in range(INPUT_DIM, n_nodes):
        if i != OUTPUT_NODE:
            h1[i] = tanh(biases[i] + own_scale * h0[i] + msg1[i] * deg_inv[i])

    # Hop 2 across hidden nodes (activates Prediction(9), Attention(10), interneurons).
    msg2 = [0.0] * n_nodes
    for e in range(n_edges):
        t = targets[e]
        if t != OUTPUT_NODE and t >= INPUT_DIM:
            msg2[t] += eff_w[e] * h1[sources[e]]

    h2 = [0.0] * n_nodes
    for i in range(INPUT_DIM):
        h2[i] = features[i]
    for i in range(INPUT_DIM, n_nodes):
        if i != OUTPUT_NODE:
            h2[i] = tanh(biases[i] + own_scale * h1[i] + msg2[i] * deg_inv[i])

    # Linear readout head over encoded hop-2 hidden states.
    msg_out = 0.0
    for e in range(n_edges):
        if targets[e] == OUTPUT_NODE:
            msg_out += eff_w[e] * h2[sources[e]]
    logit = biases[OUTPUT_NODE] + msg_out * deg_inv[OUTPUT_NODE]
    prob = _sigmoid(LOGIT_SCALE * logit)
    return prob, h0, h1, h2, deg_inv


def _forward_with_hidden(
    n_nodes: int,
    sources: Sequence[int],
    targets: Sequence[int],
    weights: Sequence[float],
    relations: Sequence[int],
    biases: Sequence[float],
    rel_scales: Sequence[float],
    own_scale: float,
    features: Sequence[float],
    step: int = 0,
    spont_amp: float = 0.0,
) -> Tuple[float, List[float]]:
    """Return (probability, final hidden activations for nodes 6..10 and 12..)."""
    prob, _h0, _h1, h2, _deg_inv = _forward_two_hop(
        n_nodes=n_nodes,
        sources=sources,
        targets=targets,
        weights=weights,
        relations=relations,
        biases=biases,
        rel_scales=rel_scales,
        own_scale=own_scale,
        features=features,
        step=step,
        spont_amp=spont_amp,
    )
    hidden = [h2[i] for i in PRIMITIVE_NODES] + [h2[i] for i in range(SEED_NODES, n_nodes)]
    return prob, hidden


class BaseGraphModel:
    """Common interface across all 5 architectures and ablations."""

    arch_name: str = "Base"
    supports_online_plasticity: bool = False

    def __init__(self, genome: Sequence[float]) -> None:
        self.genome = list(float(v) for v in genome)
        self.n_nodes = SEED_NODES
        self.sources: List[int] = []
        self.targets: List[int] = []
        self.weights: List[float] = []
        self.relations: List[int] = []
        self.biases: List[float] = []
        self.rel_scales: List[float] = [1.0] * NUM_RELATIONS
        self.own_scale: float = 0.25
        self.spont_amp: float = 0.0
        self.ages: List[int] = []
        self.cooldowns: List[int] = []
        self.lineages: List[List[float]] = []
        self.step_count: int = 0
        self.peak_nodes: int = SEED_NODES
        self.pruned_nodes_total: int = 0
        self.pruned_edges_total: int = 0
        self.grown_nodes_total: int = 0
        self.grown_edges_total: int = 0
        self.edge_evals_total: int = 0
        self.lateral_blocks_total: int = 0
        self._initial_snapshot: Dict[str, Any] = {}

    def _capture_initial(self) -> None:
        self._initial_snapshot = self.snapshot()

    def _assert_budgets(self) -> None:
        if self.n_nodes > LAB_MAX_NODES:
            raise AssertionError(f"n_nodes {self.n_nodes} > LAB_MAX_NODES {LAB_MAX_NODES}")
        if len(self.sources) > LAB_MAX_EDGES:
            raise AssertionError(
                f"n_edges {len(self.sources)} > LAB_MAX_EDGES {LAB_MAX_EDGES}"
            )
        for s, t in zip(self.sources, self.targets):
            if not (0 <= s < self.n_nodes and 0 <= t < self.n_nodes):
                raise AssertionError(f"Invalid edge ({s} -> {t}) for n_nodes={self.n_nodes}")

    def snapshot(self) -> Dict[str, Any]:
        return {
            "arch": self.arch_name,
            "n_nodes": self.n_nodes,
            "sources": list(self.sources),
            "targets": list(self.targets),
            "weights": [float(w) for w in self.weights],
            "relations": list(self.relations),
            "biases": [float(b) for b in self.biases],
            "rel_scales": [float(r) for r in self.rel_scales],
            "own_scale": float(self.own_scale),
            "ages": list(self.ages),
            "cooldowns": list(self.cooldowns),
            "lineages": [[float(x) for x in z] for z in self.lineages],
            "step_count": int(self.step_count),
            "peak_nodes": int(self.peak_nodes),
            "pruned_nodes_total": int(self.pruned_nodes_total),
            "pruned_edges_total": int(self.pruned_edges_total),
            "grown_nodes_total": int(self.grown_nodes_total),
            "grown_edges_total": int(self.grown_edges_total),
            "edge_evals_total": int(self.edge_evals_total),
        }

    def digest(self) -> str:
        return _state_digest(self.snapshot())

    def reset(self) -> None:
        snap = self._initial_snapshot
        self.n_nodes = int(snap["n_nodes"])
        self.sources = list(snap["sources"])
        self.targets = list(snap["targets"])
        self.weights = list(snap["weights"])
        self.relations = list(snap["relations"])
        self.biases = list(snap["biases"])
        self.rel_scales = list(snap["rel_scales"])
        self.own_scale = float(snap["own_scale"])
        self.ages = list(snap["ages"])
        self.cooldowns = list(snap["cooldowns"])
        self.lineages = [list(z) for z in snap["lineages"]]
        self.step_count = int(snap["step_count"])
        self.peak_nodes = int(snap["peak_nodes"])
        self.pruned_nodes_total = int(snap["pruned_nodes_total"])
        self.pruned_edges_total = int(snap["pruned_edges_total"])
        self.grown_nodes_total = int(snap["grown_nodes_total"])
        self.grown_edges_total = int(snap["grown_edges_total"])
        self.edge_evals_total = int(snap["edge_evals_total"])

    @property
    def active_edges(self) -> int:
        return len(self.sources)

    @property
    def genome_params(self) -> int:
        return len(self.genome)

    @property
    def phenotype_effective_params(self) -> int:
        # Active edges + active non-input biases + 6 relation scales + own_scale.
        return len(self.sources) + (self.n_nodes - INPUT_DIM) + NUM_RELATIONS + 1

    def predict(self, features: Sequence[float]) -> float:
        prob, _h0, _h1, _h2, _deg_inv = _forward_two_hop(
            n_nodes=self.n_nodes,
            sources=self.sources,
            targets=self.targets,
            weights=self.weights,
            relations=self.relations,
            biases=self.biases,
            rel_scales=self.rel_scales,
            own_scale=self.own_scale,
            features=features,
            step=self.step_count,
            spont_amp=self.spont_amp,
        )
        self.edge_evals_total += MESSAGE_HOPS * len(self.sources)
        self.step_count += 1
        return prob

    def observe_and_adapt(self, features: Sequence[float], label: int) -> float:
        """Prequential step: predict first, then adapt only if online-plastic."""
        return self.predict(features)

    def hidden_response(self, features: Sequence[float]) -> List[float]:
        _prob, hidden = _forward_with_hidden(
            n_nodes=self.n_nodes,
            sources=self.sources,
            targets=self.targets,
            weights=self.weights,
            relations=self.relations,
            biases=self.biases,
            rel_scales=self.rel_scales,
            own_scale=self.own_scale,
            features=features,
            step=self.step_count,
            spont_amp=0.0,
        )
        return hidden

    def plasticity_factor(self, node_idx: int) -> float:
        return 0.0


def _apply_online_local_update(
    model: BaseGraphModel,
    features: Sequence[float],
    label: int,
    lr_online: float,
    plasticity_lambda: float,
    weight_decay: float = 0.002,
    use_decay: bool = True,
) -> Tuple[float, float, List[float], List[float], List[float]]:
    """Run forward pass and apply local 2-hop feedback-gated delta update.

    Returns (pred_prob, err, h0, h2, delta_z2).
    """
    prob, h0, h1, h2, deg_inv = _forward_two_hop(
        n_nodes=model.n_nodes,
        sources=model.sources,
        targets=model.targets,
        weights=model.weights,
        relations=model.relations,
        biases=model.biases,
        rel_scales=model.rel_scales,
        own_scale=model.own_scale,
        features=features,
        step=model.step_count,
        spont_amp=model.spont_amp,
    )
    model.edge_evals_total += MESSAGE_HOPS * len(model.sources)
    err = float(label) - prob
    d_out = err * LOGIT_SCALE

    n_nodes = model.n_nodes
    n_edges = len(model.sources)
    sources = model.sources
    targets = model.targets
    weights = model.weights
    relations = model.relations
    rel_scales = model.rel_scales
    ages = model.ages
    own = model.own_scale

    # Readout -> hop 2 hidden sensitivities.
    inv_out = deg_inv[OUTPUT_NODE]
    delta_h2 = [0.0] * n_nodes
    for e in range(n_edges):
        if targets[e] == OUTPUT_NODE:
            s = sources[e]
            r = rel_scales[relations[e]]
            delta_h2[s] += d_out * weights[e] * r * inv_out

    delta_z2 = [0.0] * n_nodes
    for i in range(INPUT_DIM, n_nodes):
        if i != OUTPUT_NODE:
            delta_z2[i] = delta_h2[i] * (1.0 - h2[i] * h2[i])

    # Hop 2 -> hop 1 hidden sensitivities.
    delta_h1 = [own * delta_z2[i] for i in range(n_nodes)]
    for e in range(n_edges):
        t = targets[e]
        if t != OUTPUT_NODE and t >= INPUT_DIM:
            s = sources[e]
            r = rel_scales[relations[e]]
            delta_h1[s] += delta_z2[t] * weights[e] * r * deg_inv[t]

    delta_z1 = [0.0] * n_nodes
    for i in range(INPUT_DIM, n_nodes):
        if i != OUTPUT_NODE:
            delta_z1[i] = delta_h1[i] * (1.0 - h1[i] * h1[i])

    exp = math.exp
    pf_nodes = [
        1.0
        if (not use_decay or i < INPUT_DIM)
        else (
            max(0.45, exp(-0.15 * plasticity_lambda * ages[i]))
            if i == OUTPUT_NODE
            else exp(-plasticity_lambda * ages[i])
        )
        for i in range(n_nodes)
    ]
    # Update edge weights using local pre/post activity across both hops + age decay.
    for e in range(n_edges):
        s = sources[e]
        t = targets[e]
        r = rel_scales[relations[e]]
        if t == OUTPUT_NODE:
            grad = d_out * r * h2[s] * inv_out
        else:
            grad = (delta_z2[t] * h1[s] + delta_z1[t] * h0[s]) * r * deg_inv[t]
        new_w = weights[e] + (lr_online * pf_nodes[t]) * grad - weight_decay * weights[e]
        weights[e] = _clamp(new_w, -4.0, 4.0)

    # Update node biases with the same plasticity decay schedule.
    model.biases[OUTPUT_NODE] = _clamp(
        model.biases[OUTPUT_NODE] + (lr_online * pf_nodes[OUTPUT_NODE]) * d_out, -3.5, 3.5
    )
    for i in range(INPUT_DIM, n_nodes):
        if i == OUTPUT_NODE:
            continue
        model.biases[i] = _clamp(
            model.biases[i] + (lr_online * pf_nodes[i]) * (delta_z2[i] + delta_z1[i]), -3.0, 3.0
        )

    model.step_count += 1
    return prob, err, h0, h2, delta_z2


class FixedSmall(BaseGraphModel):
    """Compact fixed graph policy: 6 inputs -> 5 primitive hubs -> readout."""

    arch_name = "FixedSmall"
    _EDGES: Tuple[Tuple[int, int, int], ...] = tuple(_seed_edges())

    @classmethod
    def genome_size(cls) -> int:
        return len(cls._EDGES) + (SEED_NODES - INPUT_DIM) + NUM_RELATIONS + 1

    def __init__(self, genome: Sequence[float]) -> None:
        super().__init__(genome)
        assert len(genome) == self.genome_size()
        n_e = len(self._EDGES)
        self.n_nodes = SEED_NODES
        self.sources = [e[0] for e in self._EDGES]
        self.targets = [e[1] for e in self._EDGES]
        self.relations = [e[2] for e in self._EDGES]
        self.weights = [_clamp(v, -4.0, 4.0) for v in genome[:n_e]]
        pos = n_e
        self.biases = [0.0] * INPUT_DIM + [
            _clamp(v, -3.0, 3.0) for v in genome[pos : pos + (SEED_NODES - INPUT_DIM)]
        ]
        pos += SEED_NODES - INPUT_DIM
        self.rel_scales = [
            0.25 + 1.75 * _sigmoid(v) for v in genome[pos : pos + NUM_RELATIONS]
        ]
        pos += NUM_RELATIONS
        self.own_scale = _clamp(genome[pos], -1.0, 1.0)
        self.ages = [0] * self.n_nodes
        self.cooldowns = [0] * self.n_nodes
        self.lineages = [[0.0] * LINEAGE_DIM for _ in range(self.n_nodes)]
        self.peak_nodes = self.n_nodes
        self._assert_budgets()
        self._capture_initial()


class FixedLarge(BaseGraphModel):
    """Equal-max-capacity fixed baseline (24 nodes, 79 edges, zero growth).

    Can optionally enable online local plasticity as a clearly separated ablation
    (`FixedLarge_plastic`) to isolate growth from online weight updates.
    """

    arch_name = "FixedLarge"
    _EDGES: Tuple[Tuple[int, int, int], ...] = tuple(_large_edges())

    @classmethod
    def genome_size(cls) -> int:
        return len(cls._EDGES) + (LAB_MAX_NODES - INPUT_DIM) + NUM_RELATIONS + 1

    def __init__(
        self,
        genome: Sequence[float],
        online_plasticity: bool = False,
        lr_online: float = 0.25,
        plasticity_lambda: float = 0.015,
    ) -> None:
        super().__init__(genome)
        assert len(genome) == self.genome_size()
        self.supports_online_plasticity = online_plasticity
        self.arch_name = "FixedLarge_plastic" if online_plasticity else "FixedLarge"
        self.lr_online = lr_online
        self.plasticity_lambda = plasticity_lambda
        n_e = len(self._EDGES)
        self.n_nodes = LAB_MAX_NODES
        self.sources = [e[0] for e in self._EDGES]
        self.targets = [e[1] for e in self._EDGES]
        self.relations = [e[2] for e in self._EDGES]
        self.weights = [_clamp(v, -4.0, 4.0) for v in genome[:n_e]]
        pos = n_e
        self.biases = [0.0] * INPUT_DIM + [
            _clamp(v, -3.0, 3.0) for v in genome[pos : pos + (LAB_MAX_NODES - INPUT_DIM)]
        ]
        pos += LAB_MAX_NODES - INPUT_DIM
        self.rel_scales = [
            0.25 + 1.75 * _sigmoid(v) for v in genome[pos : pos + NUM_RELATIONS]
        ]
        pos += NUM_RELATIONS
        self.own_scale = _clamp(genome[pos], -1.0, 1.0)
        self.ages = [0] * self.n_nodes
        self.cooldowns = [0] * self.n_nodes
        self.lineages = [[0.0] * LINEAGE_DIM for _ in range(self.n_nodes)]
        self.peak_nodes = self.n_nodes
        self._assert_budgets()
        self._capture_initial()

    def plasticity_factor(self, node_idx: int) -> float:
        if not self.supports_online_plasticity:
            return 0.0
        return math.exp(-self.plasticity_lambda * self.ages[node_idx])

    def observe_and_adapt(self, features: Sequence[float], label: int) -> float:
        if not self.supports_online_plasticity:
            return self.predict(features)
        prob, _err, _h0, _h1, _dz = _apply_online_local_update(
            model=self,
            features=features,
            label=label,
            lr_online=self.lr_online,
            plasticity_lambda=self.plasticity_lambda,
            use_decay=True,
        )
        for i in range(INPUT_DIM, self.n_nodes):
            self.ages[i] += 1
        return prob


class _DevelopmentalNDP(BaseGraphModel):
    """Shared developmental loop for NDPPlain (2023) and NDPDiversity (2024)."""

    use_diversity_mechanisms: bool = False
    dev_steps: int = 5
    cooldown_period: int = 2
    _DIFF_IN = DEV_STATE_DIM * 2
    _GEN_IN = DEV_STATE_DIM * 2
    _EDGE_HIDDEN = 4

    @classmethod
    def _edge_in(cls) -> int:
        base = DEV_STATE_DIM * 2 + 1  # src_s, dst_s, rel_norm
        return base + (LINEAGE_DIM * 2 if cls.use_diversity_mechanisms else 0)

    @classmethod
    def genome_size(cls) -> int:
        diff = _mlp_param_count(cls._DIFF_IN, 3, DEV_STATE_DIM)
        gen = cls._GEN_IN + 1
        edge = _mlp_param_count(cls._edge_in(), cls._EDGE_HIDDEN, 1)
        extra = LINEAGE_DIM if cls.use_diversity_mechanisms else 0
        return diff + gen + edge + NUM_RELATIONS + 2 + extra  # own_scale, rep_bias

    def __init__(self, genome: Sequence[float]) -> None:
        super().__init__(genome)
        assert len(genome) == self.genome_size()
        diff_sz = _mlp_param_count(self._DIFF_IN, 3, DEV_STATE_DIM)
        gen_sz = self._GEN_IN + 1
        edge_sz = _mlp_param_count(self._edge_in(), self._EDGE_HIDDEN, 1)
        pos = 0
        diff_params = genome[pos : pos + diff_sz]
        pos += diff_sz
        gen_params = genome[pos : pos + gen_sz]
        pos += gen_sz
        edge_params = genome[pos : pos + edge_sz]
        pos += edge_sz
        self.rel_scales = [
            0.25 + 1.75 * _sigmoid(v) for v in genome[pos : pos + NUM_RELATIONS]
        ]
        pos += NUM_RELATIONS
        self.own_scale = _clamp(genome[pos], -1.0, 1.0)
        pos += 1
        rep_thresh = 0.05 + 0.5 * _sigmoid(genome[pos])
        pos += 1
        split_vec = [0.0] * LINEAGE_DIM
        if self.use_diversity_mechanisms:
            split_vec = [math.tanh(genome[pos + k]) * 0.9 for k in range(LINEAGE_DIM)]
            pos += LINEAGE_DIM

        # Seed graph (12 protected nodes, 31 edges).
        seed_e = _seed_edges()
        self.n_nodes = SEED_NODES
        self.sources = [e[0] for e in seed_e]
        self.targets = [e[1] for e in seed_e]
        self.relations = [e[2] for e in seed_e]
        self.cooldowns = [0] * self.n_nodes

        states = [_node_role_features(i) for i in range(self.n_nodes)]
        if self.use_diversity_mechanisms:
            # Distinct intrinsic lineage coordinates across the 5 primitive hubs.
            self.lineages = []
            for i in range(self.n_nodes):
                if i in PRIMITIVE_NODES:
                    angle = 2.0 * math.pi * (i - INPUT_DIM) / NUM_PRIMITIVES
                    self.lineages.append([0.6 * math.cos(angle), 0.6 * math.sin(angle)])
                else:
                    self.lineages.append([0.0] * LINEAGE_DIM)
        else:
            self.lineages = [[0.0] * LINEAGE_DIM for _ in range(self.n_nodes)]

        # Run static pre-task developmental program (DiffModel -> GenModel).
        for _step in range(self.dev_steps):
            # 1) DiffModel message passing
            nbr_sum = [[0.0] * DEV_STATE_DIM for _ in range(self.n_nodes)]
            nbr_cnt = [0] * self.n_nodes
            for s, t in zip(self.sources, self.targets):
                for d in range(DEV_STATE_DIM):
                    nbr_sum[t][d] += states[s][d]
                nbr_cnt[t] += 1
            next_states = [list(st) for st in states]
            for i in range(INPUT_DIM, self.n_nodes):
                if i == OUTPUT_NODE:
                    continue
                cnt = float(nbr_cnt[i] if nbr_cnt[i] > 0 else 1)
                mean_nbr = [nbr_sum[i][d] / cnt for d in range(DEV_STATE_DIM)]
                updated, _ = _eval_mlp(
                    diff_params, 0, states[i] + mean_nbr, 3, DEV_STATE_DIM
                )
                next_states[i] = updated
            states = next_states

            # 2) GenModel node replication
            if self.use_diversity_mechanisms:
                for i in range(self.n_nodes):
                    if self.cooldowns[i] > 0:
                        self.cooldowns[i] -= 1

            candidates = list(range(INPUT_DIM, self.n_nodes))
            adj: Dict[int, List[int]] = {i: [] for i in range(self.n_nodes)}
            preds: Dict[int, List[int]] = {i: [] for i in range(self.n_nodes)}
            succs: Dict[int, List[int]] = {i: [] for i in range(self.n_nodes)}
            for s, t in zip(self.sources, self.targets):
                adj[s].append(t)
                adj[t].append(s)
                preds[t].append(s)
                succs[s].append(t)

            edge_set = set(zip(self.sources, self.targets))
            for i in candidates:
                if i == OUTPUT_NODE:
                    continue
                if self.n_nodes >= LAB_MAX_NODES:
                    break
                if len(self.sources) + 4 > LAB_MAX_EDGES:
                    break
                if self.use_diversity_mechanisms and self.cooldowns[i] > 0:
                    self.lateral_blocks_total += 1
                    continue
                p_list = preds.get(i, [])
                if p_list:
                    mean_nbr = [
                        sum(states[p][d] for p in p_list) / len(p_list)
                        for d in range(DEV_STATE_DIM)
                    ]
                else:
                    mean_nbr = [0.0] * DEV_STATE_DIM
                rep_val, _ = _eval_linear(gen_params, 0, states[i] + mean_nbr, 1)
                if rep_val[0] > rep_thresh:
                    child = self.n_nodes
                    self.n_nodes += 1
                    self.grown_nodes_total += 1
                    states.append(list(states[i]))
                    if self.use_diversity_mechanisms:
                        parent_z = self.lineages[i]
                        child_z = [
                            math.tanh(parent_z[k] + split_vec[k])
                            for k in range(LINEAGE_DIM)
                        ]
                        self.lineages[i] = [
                            math.tanh(parent_z[k] - 0.5 * split_vec[k])
                            for k in range(LINEAGE_DIM)
                        ]
                        self.lineages.append(child_z)
                        self.cooldowns.append(self.cooldown_period)
                        self.cooldowns[i] = self.cooldown_period
                        for nbr in adj.get(i, ()):
                            if nbr < len(self.cooldowns):
                                self.cooldowns[nbr] = max(
                                    self.cooldowns[nbr], self.cooldown_period
                                )
                    else:
                        self.lineages.append([0.0] * LINEAGE_DIM)
                        self.cooldowns.append(0)

                    # Rewire up to 3 incoming predecessors and 1 outgoing edge.
                    in_sources = p_list[:3]
                    if not in_sources:
                        in_sources = [i % INPUT_DIM]
                    for src in in_sources:
                        if len(self.sources) >= LAB_MAX_EDGES:
                            break
                        if (src, child) not in edge_set:
                            self.sources.append(src)
                            self.targets.append(child)
                            self.relations.append(_infer_relation(src, child))
                            edge_set.add((src, child))
                            self.grown_edges_total += 1
                    out_dst = OUTPUT_NODE
                    if len(self.sources) < LAB_MAX_EDGES and (child, out_dst) not in edge_set:
                        self.sources.append(child)
                        self.targets.append(out_dst)
                        self.relations.append(_infer_relation(child, out_dst))
                        edge_set.add((child, out_dst))
                        self.grown_edges_total += 1

        # 3) EdgeModel computes static phenotype weights & biases.
        self.weights = []
        for s, t, rel in zip(self.sources, self.targets, self.relations):
            rel_norm = (rel / max(1, NUM_RELATIONS - 1)) * 2.0 - 1.0
            inp = states[s] + states[t] + [rel_norm]
            if self.use_diversity_mechanisms:
                inp = inp + self.lineages[s] + self.lineages[t]
            w_out, _ = _eval_mlp(edge_params, 0, inp, self._EDGE_HIDDEN, 1)
            self.weights.append(2.5 * w_out[0])

        self.biases = [0.0] * self.n_nodes
        for i in range(INPUT_DIM, self.n_nodes):
            # Compact bias derived from developed node state (0 extra params).
            b_val = 0.5 * (states[i][0] - states[i][1])
            if self.use_diversity_mechanisms:
                b_val += 0.3 * self.lineages[i][0]
            self.biases[i] = _clamp(b_val, -2.0, 2.0)
        self.ages = [0] * self.n_nodes
        self.peak_nodes = self.n_nodes
        self._assert_budgets()
        self._capture_initial()


class NDPPlain(_DevelopmentalNDP):
    """Najarro, Sudhakaran & Risi (2023) static NDP without diversity controls."""

    arch_name = "NDPPlain"
    use_diversity_mechanisms = False


class NDPDiversity(_DevelopmentalNDP):
    """Nisioti et al. (2024) NDP with intrinsic lineage state + lateral inhibition."""

    arch_name = "NDPDiversity"
    use_diversity_mechanisms = True


class LNDPAdaptive(BaseGraphModel):
    """Fleetworks-adapted Lifelong NDP (Plantec et al., ALife 2024).

    Starts from the 12-node protected seed graph (6 inputs + 5 primitives + 1 output)
    and runs local message passing with:
    - spontaneous activity prior,
    - online local feedback-gated plasticity with age decay exp(-lambda * age),
    - activity/residual-error-gated neurogenesis (with lateral inhibition + MAX_NODES),
    - synaptogenesis (within MAX_EDGES),
    - inactivity/low-utility pruning (never pruning protected nodes 0..11),
    - exact deterministic reset() back to the seed graph.
    """

    arch_name = "LNDPAdaptive"
    supports_online_plasticity = True
    _EDGE_HIDDEN = 3
    _META_PARAMS = 6  # lr, lambda, grow_thresh, syn_thresh, prune_thresh, spont_amp

    @classmethod
    def genome_size(cls) -> int:
        # EdgeModel input: [src_norm, dst_norm, rel_norm, z_src(2), z_dst(2)] = 7
        edge = _mlp_param_count(7, cls._EDGE_HIDDEN, 1)
        return edge + NUM_RELATIONS + 1 + LINEAGE_DIM + cls._META_PARAMS

    def __init__(
        self,
        genome: Sequence[float],
        allow_growth: bool = True,
        allow_pruning: bool = True,
        use_decay: bool = True,
        cooldown_period: int = 4,
        edge_patience: int = 12,
        node_patience: int = 16,
        arch_override: Optional[str] = None,
        lambda_override: Optional[float] = None,
    ) -> None:
        super().__init__(genome)
        assert len(genome) == self.genome_size()
        self.allow_growth = allow_growth
        self.allow_pruning = allow_pruning
        self.use_decay = use_decay
        self.cooldown_period = cooldown_period
        self.edge_patience = edge_patience
        self.node_patience = node_patience
        if arch_override:
            self.arch_name = arch_override
        elif not allow_growth:
            self.arch_name = "LNDP_no_growth"
        elif not use_decay:
            self.arch_name = "LNDP_no_decay"

        edge_sz = _mlp_param_count(7, self._EDGE_HIDDEN, 1)
        pos = 0
        self._edge_params = list(genome[pos : pos + edge_sz])
        pos += edge_sz
        self.rel_scales = [
            0.35 + 1.4 * _sigmoid(v) for v in genome[pos : pos + NUM_RELATIONS]
        ]
        pos += NUM_RELATIONS
        self.own_scale = _clamp(genome[pos], -0.8, 0.8)
        pos += 1
        self._split_vec = [
            math.tanh(genome[pos + k]) * 0.85 for k in range(LINEAGE_DIM)
        ]
        pos += LINEAGE_DIM
        meta = genome[pos : pos + self._META_PARAMS]
        self.lr_online = 0.08 + 0.52 * _sigmoid(meta[0])
        self.plasticity_lambda = (
            0.0
            if not use_decay
            else (
                lambda_override
                if lambda_override is not None
                else 0.002 + 0.035 * _sigmoid(meta[1])
            )
        )
        self.grow_err_thresh = 0.22 + 0.40 * _sigmoid(meta[2])
        self.syn_err_thresh = 0.18 + 0.35 * _sigmoid(meta[3])
        self.prune_edge_thresh = 0.005 + 0.045 * _sigmoid(meta[4])
        self.prune_node_thresh = self.prune_edge_thresh * 2.5
        self.spont_amp = 0.08 * _sigmoid(meta[5])

        # Build minimal protected 12-node seed graph.
        seed_e = _seed_edges()
        self.n_nodes = SEED_NODES
        self.sources = [e[0] for e in seed_e]
        self.targets = [e[1] for e in seed_e]
        self.relations = [e[2] for e in seed_e]
        self.lineages = []
        for i in range(self.n_nodes):
            if i in PRIMITIVE_NODES:
                angle = 2.0 * math.pi * (i - INPUT_DIM) / NUM_PRIMITIVES
                self.lineages.append([0.6 * math.cos(angle), 0.6 * math.sin(angle)])
            else:
                self.lineages.append([0.0] * LINEAGE_DIM)
        self.weights = [
            self._edge_init_weight(s, t, r)
            for s, t, r in zip(self.sources, self.targets, self.relations)
        ]
        self.biases = [0.0] * self.n_nodes
        self.ages = [0] * self.n_nodes
        self.cooldowns = [0] * self.n_nodes
        self.err_ema = 0.0
        self.act_ema = [0.0] * self.n_nodes
        self.sens_ema = [0.0] * self.n_nodes
        self.edge_util_ema = [0.2] * len(self.sources)
        self.edge_idle = [0] * len(self.sources)
        self.node_idle = [0] * self.n_nodes
        self.peak_nodes = self.n_nodes
        self._assert_budgets()
        self._capture_initial()

    def _edge_init_weight(self, src: int, dst: int, rel: int) -> float:
        src_norm = (src / max(1, LAB_MAX_NODES - 1)) * 2.0 - 1.0
        dst_norm = (dst / max(1, LAB_MAX_NODES - 1)) * 2.0 - 1.0
        rel_norm = (rel / max(1, NUM_RELATIONS - 1)) * 2.0 - 1.0
        inp = [src_norm, dst_norm, rel_norm] + self.lineages[src] + self.lineages[dst]
        out, _ = _eval_mlp(self._edge_params, 0, inp, self._EDGE_HIDDEN, 1)
        return _clamp(1.6 * out[0], -2.5, 2.5)

    def snapshot(self) -> Dict[str, Any]:
        snap = super().snapshot()
        snap.update(
            {
                "err_ema": float(self.err_ema),
                "act_ema": [float(x) for x in self.act_ema],
                "sens_ema": [float(x) for x in self.sens_ema],
                "edge_util_ema": [float(x) for x in self.edge_util_ema],
                "edge_idle": list(self.edge_idle),
                "node_idle": list(self.node_idle),
                "lateral_blocks_total": int(self.lateral_blocks_total),
            }
        )
        return snap

    def reset(self) -> None:
        super().reset()
        snap = self._initial_snapshot
        self.err_ema = float(snap["err_ema"])
        self.act_ema = list(snap["act_ema"])
        self.sens_ema = list(snap["sens_ema"])
        self.edge_util_ema = list(snap["edge_util_ema"])
        self.edge_idle = list(snap["edge_idle"])
        self.node_idle = list(snap["node_idle"])
        self.lateral_blocks_total = int(snap["lateral_blocks_total"])

    def plasticity_factor(self, node_idx: int) -> float:
        if not self.use_decay:
            return 1.0
        return math.exp(-self.plasticity_lambda * self.ages[node_idx])

    def _edge_exists(self, src: int, dst: int) -> bool:
        for s, t in zip(self.sources, self.targets):
            if s == src and t == dst:
                return True
        return False

    def _maybe_neurogenesis(
        self, h0: Sequence[float], h1: Sequence[float], err: float
    ) -> None:
        if self.err_ema <= self.grow_err_thresh:
            return
        if self.n_nodes >= LAB_MAX_NODES:
            return
        if len(self.sources) + 3 > LAB_MAX_EDGES:
            return

        # Select most active/sensitive eligible parent respecting lateral inhibition.
        best_parent = -1
        best_score = -1.0
        for i in range(INPUT_DIM, self.n_nodes):
            if i == OUTPUT_NODE:
                continue
            if self.cooldowns[i] > 0:
                self.lateral_blocks_total += 1
                continue
            score = self.sens_ema[i] * (0.25 + self.act_ema[i]) + 0.05 * (1.0 - self.plasticity_factor(i))
            if score > best_score:
                best_score = score
                best_parent = i
        if best_parent < 0:
            return

        child = self.n_nodes
        self.n_nodes += 1
        self.grown_nodes_total += 1
        if self.n_nodes > self.peak_nodes:
            self.peak_nodes = self.n_nodes

        parent_z = self.lineages[best_parent]
        child_z = [math.tanh(parent_z[k] + self._split_vec[k]) for k in range(LINEAGE_DIM)]
        self.lineages[best_parent] = [
            math.tanh(parent_z[k] - 0.5 * self._split_vec[k]) for k in range(LINEAGE_DIM)
        ]
        self.lineages.append(child_z)
        self.biases.append(0.0)
        self.ages.append(0)
        self.cooldowns.append(self.cooldown_period)
        self.act_ema.append(0.0)
        self.sens_ema.append(self.sens_ema[best_parent])
        self.node_idle.append(0)

        # Lateral inhibition on parent and direct neighbors.
        self.cooldowns[best_parent] = self.cooldown_period
        for s, t in zip(self.sources, self.targets):
            if s == best_parent and t < len(self.cooldowns):
                self.cooldowns[t] = max(self.cooldowns[t], self.cooldown_period)
            elif t == best_parent and s < len(self.cooldowns):
                self.cooldowns[s] = max(self.cooldowns[s], self.cooldown_period)

        # Connect 2 most informative inputs (by current magnitude) -> child -> Output.
        ranked_inputs = sorted(
            INPUT_NODES, key=lambda idx: abs(h0[idx]), reverse=True
        )[:2]
        for src in ranked_inputs:
            if len(self.sources) >= LAB_MAX_EDGES:
                break
            rel = _infer_relation(src, child)
            w = self._edge_init_weight(src, child, rel) + 0.35 * err * h0[src]
            self.sources.append(src)
            self.targets.append(child)
            self.relations.append(rel)
            self.weights.append(_clamp(w, -3.5, 3.5))
            self.edge_util_ema.append(0.15)
            self.edge_idle.append(0)
            self.grown_edges_total += 1
        if len(self.sources) < LAB_MAX_EDGES:
            rel_out = _infer_relation(child, OUTPUT_NODE)
            w_out = self._edge_init_weight(child, OUTPUT_NODE, rel_out) + 0.45 * err
            self.sources.append(child)
            self.targets.append(OUTPUT_NODE)
            self.relations.append(rel_out)
            self.weights.append(_clamp(w_out, -3.5, 3.5))
            self.edge_util_ema.append(0.15)
            self.edge_idle.append(0)
            self.grown_edges_total += 1

    def _maybe_synaptogenesis(
        self, h0: Sequence[float], delta_z1: Sequence[float], err: float
    ) -> None:
        if self.err_ema <= self.syn_err_thresh or len(self.sources) >= LAB_MAX_EDGES:
            return
        edge_set = set(zip(self.sources, self.targets))
        abs_dz = [abs(v) for v in delta_z1]
        best_pair: Optional[Tuple[int, int]] = None
        best_score = 0.03
        for src in range(self.n_nodes):
            if src == OUTPUT_NODE:
                continue
            a = abs(h0[src])
            if a < 0.15:
                continue
            for dst in range(INPUT_DIM, self.n_nodes):
                if dst == src or dst == OUTPUT_NODE:
                    continue
                if (src, dst) in edge_set:
                    continue
                score = a * abs_dz[dst]
                if score > best_score:
                    best_score = score
                    best_pair = (src, dst)
        if best_pair is not None:
            src, dst = best_pair
            rel = _infer_relation(src, dst)
            w = self._edge_init_weight(src, dst, rel) + 0.25 * err * h0[src]
            self.sources.append(src)
            self.targets.append(dst)
            self.relations.append(rel)
            self.weights.append(_clamp(w, -3.5, 3.5))
            self.edge_util_ema.append(0.12)
            self.edge_idle.append(0)
            self.grown_edges_total += 1

    def _maybe_prune(self) -> None:
        # Count outgoing edges per hub and incoming edges to output to keep connectivity.
        out_deg = [0] * self.n_nodes
        in_deg = [0] * self.n_nodes
        for s, t in zip(self.sources, self.targets):
            out_deg[s] += 1
            in_deg[t] += 1

        keep_edges: List[int] = []
        for e in range(len(self.sources)):
            s = self.sources[e]
            t = self.targets[e]
            critical = (
                (s in PRIMITIVE_NODES and out_deg[s] <= 1)
                or (t == OUTPUT_NODE and in_deg[t] <= 1)
                or (s < INPUT_DIM and out_deg[s] <= 1)
            )
            if not critical and self.edge_idle[e] >= self.edge_patience:
                out_deg[s] -= 1
                in_deg[t] -= 1
                self.pruned_edges_total += 1
            else:
                keep_edges.append(e)

        if len(keep_edges) != len(self.sources):
            self.sources = [self.sources[e] for e in keep_edges]
            self.targets = [self.targets[e] for e in keep_edges]
            self.weights = [self.weights[e] for e in keep_edges]
            self.relations = [self.relations[e] for e in keep_edges]
            self.edge_util_ema = [self.edge_util_ema[e] for e in keep_edges]
            self.edge_idle = [self.edge_idle[e] for e in keep_edges]

        # NEVER prune protected nodes 0..SEED_NODES-1 (inputs, 5 primitives, output).
        has_out = [False] * self.n_nodes
        for s in self.sources:
            has_out[s] = True
        remove_nodes = set()
        for i in range(SEED_NODES, self.n_nodes):
            if self.cooldowns[i] > 0:
                continue
            if (not has_out[i]) or self.node_idle[i] >= self.node_patience:
                remove_nodes.add(i)

        if not remove_nodes:
            return
        remap: Dict[int, int] = {}
        new_idx = 0
        for i in range(self.n_nodes):
            if i not in remove_nodes:
                remap[i] = new_idx
                new_idx += 1
        self.pruned_nodes_total += len(remove_nodes)
        self.n_nodes = new_idx

        surviving_edges: List[int] = []
        for e, (s, t) in enumerate(zip(self.sources, self.targets)):
            if s in remap and t in remap:
                surviving_edges.append(e)
            else:
                self.pruned_edges_total += 1
        self.sources = [remap[self.sources[e]] for e in surviving_edges]
        self.targets = [remap[self.targets[e]] for e in surviving_edges]
        self.weights = [self.weights[e] for e in surviving_edges]
        self.relations = [self.relations[e] for e in surviving_edges]
        self.edge_util_ema = [self.edge_util_ema[e] for e in surviving_edges]
        self.edge_idle = [self.edge_idle[e] for e in surviving_edges]

        keep_nodes = [i for i in range(len(self.biases)) if i not in remove_nodes]
        self.biases = [self.biases[i] for i in keep_nodes]
        self.ages = [self.ages[i] for i in keep_nodes]
        self.cooldowns = [self.cooldowns[i] for i in keep_nodes]
        self.lineages = [self.lineages[i] for i in keep_nodes]
        self.act_ema = [self.act_ema[i] for i in keep_nodes]
        self.sens_ema = [self.sens_ema[i] for i in keep_nodes]
        self.node_idle = [self.node_idle[i] for i in keep_nodes]

    def observe_and_adapt(self, features: Sequence[float], label: int) -> float:
        prob, err, h0, h1, delta_z1 = _apply_online_local_update(
            model=self,
            features=features,
            label=label,
            lr_online=self.lr_online,
            plasticity_lambda=self.plasticity_lambda,
            use_decay=self.use_decay,
        )
        # Update activity/error EMAs, cooldowns, and ages.
        self.err_ema = 0.85 * self.err_ema + 0.15 * abs(err)
        for i in range(self.n_nodes):
            if self.cooldowns[i] > 0:
                self.cooldowns[i] -= 1
            if i >= INPUT_DIM:
                self.ages[i] += 1
                self.act_ema[i] = 0.85 * self.act_ema[i] + 0.15 * abs(h1[i])
                self.sens_ema[i] = 0.85 * self.sens_ema[i] + 0.15 * abs(delta_z1[i])
                if i >= SEED_NODES:
                    if (self.act_ema[i] + self.sens_ema[i]) < self.prune_node_thresh:
                        self.node_idle[i] += 1
                    else:
                        self.node_idle[i] = 0

        for e in range(len(self.sources)):
            s = self.sources[e]
            util = abs(self.weights[e] * (h0[s] if self.targets[e] != OUTPUT_NODE else h1[s]))
            self.edge_util_ema[e] = 0.85 * self.edge_util_ema[e] + 0.15 * util
            if self.edge_util_ema[e] < self.prune_edge_thresh:
                self.edge_idle[e] += 1
            else:
                self.edge_idle[e] = 0

        if self.allow_growth:
            self._maybe_synaptogenesis(h0, delta_z1, err)
            self._maybe_neurogenesis(h0, h1, err)
        if self.allow_pruning:
            self._maybe_prune()
        self._assert_budgets()
        return prob


@dataclass(frozen=True)
class ESResult:
    best_genome: List[float]
    best_fitness: float
    history: List[float]


def train_es(
    seed: int,
    genome_size: int,
    fitness_fn: Callable[[Sequence[float]], float],
    generations: int = 16,
    half_pop: int = 6,
    sigma: float = 0.25,
    lr: float = 0.22,
    init_scale: float = 0.45,
    l2_decay: float = 0.002,
) -> ESResult:
    """Deterministic antithetic Evolution Strategies with elite preservation."""
    rng = random.Random(seed)
    theta = [rng.gauss(0.0, init_scale) for _ in range(genome_size)]
    best_genome = list(theta)
    best_fit = fitness_fn(theta)
    history = [best_fit]

    for gen in range(generations):
        cur_sigma = sigma * (0.94 ** gen)
        cur_lr = lr * (0.95 ** gen)
        noises: List[List[float]] = []
        fits: List[float] = []
        for _ in range(half_pop):
            eps = [rng.gauss(0.0, 1.0) for _ in range(genome_size)]
            plus = [theta[i] + cur_sigma * eps[i] for i in range(genome_size)]
            minus = [theta[i] - cur_sigma * eps[i] for i in range(genome_size)]
            f_plus = fitness_fn(plus)
            f_minus = fitness_fn(minus)
            noises.append(eps)
            fits.append(f_plus - f_minus)
            if f_plus > best_fit:
                best_fit = f_plus
                best_genome = plus
            if f_minus > best_fit:
                best_fit = f_minus
                best_genome = minus

        # Centered / std-normalized antithetic gradient estimate.
        mean_diff = sum(fits) / len(fits)
        var = sum((d - mean_diff) ** 2 for d in fits) / max(1, len(fits))
        denom = math.sqrt(var) if var > 1e-12 else 1.0
        scale = cur_lr / (2.0 * half_pop * max(1e-6, cur_sigma))
        for i in range(genome_size):
            grad = 0.0
            for eps, d in zip(noises, fits):
                grad += (d / denom) * eps[i]
            theta[i] = theta[i] * (1.0 - l2_decay) + scale * grad * cur_sigma
            theta[i] = _clamp(theta[i], -4.5, 4.5)
        history.append(best_fit)

    return ESResult(best_genome=best_genome, best_fitness=best_fit, history=history)


def _cosine_distance(a: Sequence[float], b: Sequence[float]) -> float:
    na = math.sqrt(sum(x * x for x in a))
    nb = math.sqrt(sum(y * y for y in b))
    if na < 1e-12 or nb < 1e-12:
        return 1.0 if (na >= 1e-12 or nb >= 1e-12) else 0.0
    dot = sum(x * y for x, y in zip(a, b))
    return _clamp(1.0 - dot / (na * nb), 0.0, 2.0)


def _euclidean_distance(a: Sequence[float], b: Sequence[float]) -> float:
    return math.sqrt(sum((x - y) ** 2 for x, y in zip(a, b)))


def compute_neuronal_diversity(
    model: BaseGraphModel, probes: Sequence[Sequence[float]], k: int = 3
) -> Dict[str, float]:
    """Mean k-NN cosine and Euclidean distance across hidden node response profiles.

    Follows Nisioti et al. (2024), arXiv:2405.08510.
    """
    profiles_by_probe = [model.hidden_response(p) for p in probes]
    if not profiles_by_probe:
        return {"n_hidden": 0, "mean_knn_cosine": 0.0, "mean_knn_euclidean": 0.0}
    n_hidden = len(profiles_by_probe[0])
    if n_hidden <= 1:
        return {"n_hidden": n_hidden, "mean_knn_cosine": 0.0, "mean_knn_euclidean": 0.0}
    k_eff = min(k, n_hidden - 1)
    node_vecs = [
        [profiles_by_probe[p][i] for p in range(len(probes))] for i in range(n_hidden)
    ]
    cos_means: List[float] = []
    euc_means: List[float] = []
    for i in range(n_hidden):
        cdists = sorted(
            _cosine_distance(node_vecs[i], node_vecs[j])
            for j in range(n_hidden)
            if j != i
        )[:k_eff]
        edists = sorted(
            _euclidean_distance(node_vecs[i], node_vecs[j])
            for j in range(n_hidden)
            if j != i
        )[:k_eff]
        cos_means.append(sum(cdists) / k_eff)
        euc_means.append(sum(edists) / k_eff)
    return {
        "n_hidden": n_hidden,
        "mean_knn_cosine": sum(cos_means) / n_hidden,
        "mean_knn_euclidean": sum(euc_means) / n_hidden,
    }


def parameter_report(model: BaseGraphModel) -> Dict[str, Any]:
    g = model.genome_params
    p = model.phenotype_effective_params
    return {
        "arch": model.arch_name,
        "genome_params": g,
        "phenotype_effective_params": p,
        "compression_ratio": p / max(1, g),
        "active_nodes": model.n_nodes,
        "active_edges": model.active_edges,
    }


def verify_reset_determinism(
    model: BaseGraphModel, trajectory: Sequence[Tuple[Sequence[float], int]]
) -> Dict[str, Any]:
    """Run trajectory -> reset() -> assert exact snapshot + replay output equality."""
    model.reset()
    snap_initial = model.snapshot()
    digest_initial = _state_digest(snap_initial)

    outputs_1 = [model.observe_and_adapt(x, y) for x, y in trajectory]
    snap_after_1 = model.snapshot()
    digest_after_1 = _state_digest(snap_after_1)

    model.reset()
    snap_reset = model.snapshot()
    digest_reset = _state_digest(snap_reset)

    outputs_2 = [model.observe_and_adapt(x, y) for x, y in trajectory]
    snap_after_2 = model.snapshot()
    digest_after_2 = _state_digest(snap_after_2)

    exact_reset = snap_reset == snap_initial and digest_reset == digest_initial
    exact_replay = outputs_1 == outputs_2 and snap_after_1 == snap_after_2 and digest_after_1 == digest_after_2
    state_mutated = digest_after_1 != digest_initial
    return {
        "arch": model.arch_name,
        "exact_reset": exact_reset,
        "exact_replay": exact_replay,
        "state_mutated": state_mutated,
        "digest_initial": digest_initial[:16],
        "digest_after_1": digest_after_1[:16],
        "digest_reset": digest_reset[:16],
        "nodes_after": snap_after_1["n_nodes"],
        "edges_after": len(snap_after_1["sources"]),
    }
