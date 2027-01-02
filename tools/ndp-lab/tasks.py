"""Fleetworks-inspired synthetic benchmarks for the NDP/LNDP research lab.

Pure Python 3.12 stdlib only. All data is synthetic and deterministic per seed.
No native collectors, user files, packet payloads, or production telemetry.
"""

from __future__ import annotations

from dataclasses import dataclass
import math
import random
from typing import List, Sequence, Tuple

INPUT_DIM = 6
VIGIL_FEATURES: Tuple[str, ...] = (
    "file_burst",
    "file_entropy_delta",
    "socket_rate",
    "socket_fanout",
    "request_burst",
    "request_error_rate",
)
CSV_FEATURES: Tuple[str, ...] = tuple(f"f{i}" for i in range(INPUT_DIM))


@dataclass(frozen=True)
class Sample:
    """One synthetic observation with normalized features and binary target."""

    features: Tuple[float, ...]
    label: int
    regime: str


@dataclass(frozen=True)
class Episode:
    """Ordered sequence of observations for one streaming episode."""

    name: str
    complexity: str
    samples: Tuple[Sample, ...]


def _clip(value: float, limit: float = 1.5) -> float:
    return max(-limit, min(limit, value))


def _vigil_label(x: Sequence[float], regime: str) -> float:
    """Underlying decision margin for each Vigil drift regime.

    - Regime A: linear cross-domain file + socket + request co-burst.
    - Regime B: shifted nonlinear socket_fanout * request_error_rate interaction
      (file/socket burst becomes a benign distractor).
    - Regime C: shifted mixed rule combining inverted file burst with
      file_entropy_delta * socket_rate interaction.
    """
    file_burst, file_entropy, socket_rate, socket_fanout, req_burst, req_err = x
    if regime == "A":
        return file_burst + socket_rate + 0.6 * req_burst - 0.1
    if regime == "B":
        return socket_fanout * req_err - 0.04
    if regime == "C":
        return -file_burst + 1.2 * (file_entropy * socket_rate) - 0.05
    raise ValueError(f"Unknown Vigil regime: {regime}")


def _sample_vigil_point(
    rng: random.Random, regime: str, label_noise: float
) -> Sample:
    raw = [rng.uniform(-1.0, 1.0) for _ in range(INPUT_DIM)]
    margin = _vigil_label(raw, regime)
    label = 1 if margin > 0.0 else 0
    if label_noise > 0.0 and rng.random() < label_noise:
        label = 1 - label
    noisy = tuple(_clip(v + rng.gauss(0.0, 0.05)) for v in raw)
    return Sample(features=noisy, label=label, regime=regime)


def generate_vigil_train(
    seed: int, n_samples: int = 72, label_noise: float = 0.03
) -> Tuple[Sample, ...]:
    """Generate pre-drift Regime A training observations."""
    rng = random.Random(seed)
    return tuple(
        _sample_vigil_point(rng, "A", label_noise=label_noise)
        for _ in range(n_samples)
    )


def generate_vigil_shift_stream(
    seed: int,
    regime_len: int = 80,
    regimes: Tuple[str, ...] = ("A", "B", "C"),
    label_noise: float = 0.04,
) -> Episode:
    """Generate a non-stationary streaming Vigil session (A -> B -> C)."""
    rng = random.Random(seed)
    samples: List[Sample] = []
    for regime in regimes:
        for _ in range(regime_len):
            samples.append(_sample_vigil_point(rng, regime, label_noise=label_noise))
    return Episode(
        name=f"vigil_shift_s{seed}",
        complexity="shift",
        samples=tuple(samples),
    )


def _csv_easy_sample(rng: random.Random, label_noise: float) -> Sample:
    """1-factor linear CSV task: f0 dominates, f2..f5 are low-variance distractors."""
    f0 = rng.uniform(-1.0, 1.0)
    f1 = rng.uniform(-1.0, 1.0)
    distractors = [rng.uniform(-0.35, 0.35) for _ in range(INPUT_DIM - 2)]
    raw = [f0, f1, *distractors]
    margin = f0 + 0.25 * f1
    label = 1 if margin > 0.0 else 0
    if label_noise > 0.0 and rng.random() < label_noise:
        label = 1 - label
    noisy = tuple(_clip(v + rng.gauss(0.0, 0.04)) for v in raw)
    return Sample(features=noisy, label=label, regime="easy")


def _csv_complex_sample(rng: random.Random, label_noise: float) -> Sample:
    """Multi-subgroup XOR-like interaction CSV task across all 6 columns."""
    raw = [rng.uniform(-1.0, 1.0) for _ in range(INPUT_DIM)]
    f0, f1, f2, f3, f4, f5 = raw
    # Three coupled pairwise interaction terms mimic multi-subgroup rules.
    margin = (f2 * f3) + (f4 * f5) - 0.55 * (f0 * f1)
    label = 1 if margin > 0.0 else 0
    if label_noise > 0.0 and rng.random() < label_noise:
        label = 1 - label
    noisy = tuple(_clip(v + rng.gauss(0.0, 0.04)) for v in raw)
    return Sample(features=noisy, label=label, regime="complex")


def generate_csv_episodes(
    seed: int,
    n_easy: int,
    n_complex: int,
    episode_len: int = 50,
    label_noise: float = 0.03,
) -> Tuple[Episode, ...]:
    """Generate deterministic mixed easy/complex CSV discovery episodes."""
    rng = random.Random(seed)
    episodes: List[Episode] = []
    for idx in range(n_easy):
        samples = tuple(
            _csv_easy_sample(rng, label_noise=label_noise)
            for _ in range(episode_len)
        )
        episodes.append(Episode(name=f"easy_{idx}", complexity="easy", samples=samples))
    for idx in range(n_complex):
        samples = tuple(
            _csv_complex_sample(rng, label_noise=label_noise)
            for _ in range(episode_len)
        )
        episodes.append(
            Episode(name=f"complex_{idx}", complexity="complex", samples=samples)
        )
    return tuple(episodes)


def generate_diversity_probes(
    seed: int = 2027, n_probes: int = 32
) -> Tuple[Tuple[float, ...], ...]:
    """Fixed deterministic probe observations covering [-1, 1]^6."""
    rng = random.Random(seed)
    probes: List[Tuple[float, ...]] = []
    # Half structured corners/axes, half uniform draws for coverage.
    for i in range(n_probes // 2):
        angle = (2.0 * math.pi * i) / max(1, n_probes // 2)
        vec = tuple(
            math.sin(angle * (j + 1) + 0.5 * j) for j in range(INPUT_DIM)
        )
        probes.append(vec)
    while len(probes) < n_probes:
        probes.append(tuple(rng.uniform(-1.0, 1.0) for _ in range(INPUT_DIM)))
    return tuple(probes)
