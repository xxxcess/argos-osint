"""Reproducible offline experiment runner for the Fleetworks NDP/LNDP lab.

Usage:
    python3 tools/ndp-lab/run_experiments.py
    python3 tools/ndp-lab/run_experiments.py --seeds 0 1 2 3 4 --json-only
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
import statistics
import sys
import time
from typing import Any, Callable, Dict, List, Sequence, Tuple

# Ensure direct script execution finds sibling modules without package install.
_HERE = Path(__file__).resolve().parent
if str(_HERE) not in sys.path:
    sys.path.insert(0, str(_HERE))

from models import (  # noqa: E402
    BaseGraphModel,
    FixedLarge,
    FixedSmall,
    LAB_MAX_EDGES,
    LAB_MAX_NODES,
    LNDPAdaptive,
    NDPDiversity,
    NDPPlain,
    compute_neuronal_diversity,
    parameter_report,
    train_es,
    verify_reset_determinism,
)
from tasks import (  # noqa: E402
    Episode,
    Sample,
    generate_csv_episodes,
    generate_diversity_probes,
    generate_vigil_shift_stream,
    generate_vigil_train,
)

CORE_ARCHS: Tuple[str, ...] = (
    "FixedSmall",
    "FixedLarge",
    "NDPPlain",
    "NDPDiversity",
    "LNDPAdaptive",
)

ABLATION_ARCHS_VIGIL: Tuple[str, ...] = (
    "FixedLarge_plastic",
    "LNDP_no_growth",
    "LNDP_no_decay",
)

ABLATION_ARCHS_CSV: Tuple[str, ...] = (
    "FixedLarge_plastic",
    "LNDP_no_growth",
)


def _bce_fitness(probs: Sequence[float], labels: Sequence[int]) -> float:
    """Negative binary cross-entropy (smooth fitness for ES)."""
    total = 0.0
    for p, y in zip(probs, labels):
        pc = min(1.0 - 1e-6, max(1e-6, p))
        total += y * math.log(pc) + (1 - y) * math.log(1.0 - pc)
    return total / max(1, len(labels))


def _acc(preds: Sequence[float], labels: Sequence[int]) -> float:
    if not labels:
        return 0.0
    hits = sum(1 for p, y in zip(preds, labels) if (1 if p >= 0.5 else 0) == y)
    return hits / len(labels)


def _recovery_steps(
    correct: Sequence[int], window: int = 10, target: float = 0.75
) -> int | None:
    """First step offset after shift where sliding-window accuracy >= target."""
    if len(correct) < window:
        return None
    for end in range(window, len(correct) + 1):
        if sum(correct[end - window : end]) / window >= target:
            return end
    return None


def _build_model(name: str, genome: Sequence[float]) -> BaseGraphModel:
    if name == "FixedSmall":
        return FixedSmall(genome)
    if name == "FixedLarge":
        return FixedLarge(genome, online_plasticity=False)
    if name == "FixedLarge_plastic":
        return FixedLarge(genome, online_plasticity=True, lr_online=0.35, plasticity_lambda=0.01)
    if name == "NDPPlain":
        return NDPPlain(genome)
    if name == "NDPDiversity":
        return NDPDiversity(genome)
    if name == "LNDPAdaptive":
        return LNDPAdaptive(genome)
    if name == "LNDP_no_growth":
        return LNDPAdaptive(genome, allow_growth=False, allow_pruning=False)
    if name == "LNDP_no_decay":
        return LNDPAdaptive(genome, use_decay=False)
    raise ValueError(f"Unknown architecture: {name}")


def _genome_size(name: str) -> int:
    if name == "FixedSmall":
        return FixedSmall.genome_size()
    if name in ("FixedLarge", "FixedLarge_plastic"):
        return FixedLarge.genome_size()
    if name == "NDPPlain":
        return NDPPlain.genome_size()
    if name == "NDPDiversity":
        return NDPDiversity.genome_size()
    if name in ("LNDPAdaptive", "LNDP_no_growth", "LNDP_no_decay"):
        return LNDPAdaptive.genome_size()
    raise ValueError(f"Unknown architecture: {name}")


def _eval_samples(
    model: BaseGraphModel, samples: Sequence[Sample], online: bool
) -> Tuple[List[float], List[int]]:
    probs: List[float] = []
    labels: List[int] = []
    for s in samples:
        p = model.observe_and_adapt(s.features, s.label) if online else model.predict(s.features)
        probs.append(p)
        labels.append(s.label)
    return probs, labels


def _run_vigil_seed(
    seed: int,
    arch: str,
    generations: int,
    half_pop: int,
    regime_len: int,
) -> Tuple[Dict[str, Any], BaseGraphModel]:
    train_data = generate_vigil_train(seed=1000 + seed * 17, n_samples=48)
    online = arch in ("LNDPAdaptive", "LNDP_no_growth", "LNDP_no_decay", "FixedLarge_plastic")

    def fitness_fn(genome: Sequence[float]) -> float:
        m = _build_model(arch, genome)
        probs, labels = _eval_samples(m, train_data, online=online)
        return _bce_fitness(probs, labels)

    g_size = _genome_size(arch)
    es = train_es(
        seed=2000 + seed * 31 + hash_arch(arch),
        genome_size=g_size,
        fitness_fn=fitness_fn,
        generations=generations,
        half_pop=half_pop,
        sigma=0.35,
        lr=0.65,
        init_scale=0.6,
    )

    # Evaluate on held-out A -> B -> C streaming session.
    stream = generate_vigil_shift_stream(seed=5000 + seed * 13, regime_len=regime_len)
    model = _build_model(arch, es.best_genome)
    probs: List[float] = []
    labels: List[int] = []
    node_counts: List[int] = []
    for s in stream.samples:
        p = model.observe_and_adapt(s.features, s.label) if online else model.predict(s.features)
        probs.append(p)
        labels.append(s.label)
        node_counts.append(model.n_nodes)

    correct = [1 if (1 if p >= 0.5 else 0) == y else 0 for p, y in zip(probs, labels)]
    tail = min(30, regime_len)
    a_slice = slice(0, regime_len)
    b_slice = slice(regime_len, 2 * regime_len)
    c_slice = slice(2 * regime_len, 3 * regime_len)
    pre_acc = sum(correct[a_slice]) / regime_len
    post_b_acc = sum(correct[b_slice]) / regime_len
    post_c_acc = sum(correct[c_slice]) / regime_len
    post_b_tail = sum(correct[2 * regime_len - tail : 2 * regime_len]) / tail
    post_c_tail = sum(correct[3 * regime_len - tail : 3 * regime_len]) / tail
    post_acc = (sum(correct[b_slice]) + sum(correct[c_slice])) / (2 * regime_len)
    overall_acc = sum(correct) / len(correct)

    rec_b = _recovery_steps(correct[b_slice], window=10, target=0.75)
    rec_c = _recovery_steps(correct[c_slice], window=10, target=0.75)

    metrics: Dict[str, Any] = {
        "seed": seed,
        "arch": arch,
        "pre_acc": pre_acc,
        "post_b_acc": post_b_acc,
        "post_b_tail_acc": post_b_tail,
        "post_c_acc": post_c_acc,
        "post_c_tail_acc": post_c_tail,
        "post_acc": post_acc,
        "overall_acc": overall_acc,
        "recovery_b_steps": rec_b,
        "recovery_c_steps": rec_c,
        "mean_nodes": sum(node_counts) / len(node_counts),
        "peak_nodes": model.peak_nodes,
        "final_nodes": model.n_nodes,
        "final_edges": model.active_edges,
        "grown_nodes": model.grown_nodes_total,
        "pruned_nodes": model.pruned_nodes_total,
        "grown_edges": model.grown_edges_total,
        "pruned_edges": model.pruned_edges_total,
        "ops_per_step": model.edge_evals_total / len(stream.samples),
        "train_bce": es.best_fitness,
    }
    return metrics, model


def _run_csv_seed(
    seed: int,
    arch: str,
    generations: int,
    half_pop: int,
    n_test_per_kind: int = 6,
    episode_len: int = 50,
) -> Dict[str, Any]:
    train_eps = generate_csv_episodes(
        seed=3000 + seed * 19, n_easy=2, n_complex=2, episode_len=16
    )
    online = arch in ("LNDPAdaptive", "LNDP_no_growth", "FixedLarge_plastic")

    def fitness_fn(genome: Sequence[float]) -> float:
        total_fit = 0.0
        if not online:
            # Build static topology once per genome across episodes.
            m = _build_model(arch, genome)
            for ep in train_eps:
                probs, labels = _eval_samples(m, ep.samples, online=False)
                total_fit += _bce_fitness(probs, labels)
            return total_fit / len(train_eps)
        for ep in train_eps:
            m = _build_model(arch, genome)
            probs, labels = _eval_samples(m, ep.samples, online=True)
            total_fit += _bce_fitness(probs, labels)
        return total_fit / len(train_eps)

    g_size = _genome_size(arch)
    es = train_es(
        seed=4000 + seed * 37 + hash_arch(arch),
        genome_size=g_size,
        fitness_fn=fitness_fn,
        generations=generations,
        half_pop=half_pop,
        sigma=0.35,
        lr=0.65,
        init_scale=0.6,
    )

    test_eps = generate_csv_episodes(
        seed=7000 + seed * 23,
        n_easy=n_test_per_kind,
        n_complex=n_test_per_kind,
        episode_len=episode_len,
    )
    easy_accs: List[float] = []
    complex_accs: List[float] = []
    easy_nodes: List[float] = []
    complex_nodes: List[float] = []
    easy_ops: List[float] = []
    complex_ops: List[float] = []
    peak_nodes = 0
    pruned_nodes = 0

    static_model = None if online else _build_model(arch, es.best_genome)
    for ep in test_eps:
        m = _build_model(arch, es.best_genome) if online else static_model
        assert m is not None
        evals_before = m.edge_evals_total
        probs: List[float] = []
        labels: List[int] = []
        nodes_trace: List[int] = []
        for s in ep.samples:
            p = m.observe_and_adapt(s.features, s.label) if online else m.predict(s.features)
            probs.append(p)
            labels.append(s.label)
            nodes_trace.append(m.n_nodes)
        acc = _acc(probs, labels)
        mean_n = sum(nodes_trace) / len(nodes_trace)
        ops = (m.edge_evals_total - evals_before) / len(ep.samples)
        peak_nodes = max(peak_nodes, m.peak_nodes)
        pruned_nodes += m.pruned_nodes_total
        if ep.complexity == "easy":
            easy_accs.append(acc)
            easy_nodes.append(mean_n)
            easy_ops.append(ops)
        else:
            complex_accs.append(acc)
            complex_nodes.append(mean_n)
            complex_ops.append(ops)

    mean_easy = sum(easy_accs) / len(easy_accs)
    mean_complex = sum(complex_accs) / len(complex_accs)
    return {
        "seed": seed,
        "arch": arch,
        "easy_acc": mean_easy,
        "complex_acc": mean_complex,
        "overall_acc": 0.5 * (mean_easy + mean_complex),
        "easy_nodes": sum(easy_nodes) / len(easy_nodes),
        "complex_nodes": sum(complex_nodes) / len(complex_nodes),
        "peak_nodes": peak_nodes,
        "easy_ops": sum(easy_ops) / len(easy_ops),
        "complex_ops": sum(complex_ops) / len(complex_ops),
        "pruned_nodes": pruned_nodes,
    }


def hash_arch(name: str) -> int:
    """Deterministic cross-run architecture offset (avoids Python randomized hash())."""
    return sum((idx + 1) * ord(ch) for idx, ch in enumerate(name))


def _mean_std(vals: Sequence[float]) -> Tuple[float, float]:
    if not vals:
        return 0.0, 0.0
    if len(vals) == 1:
        return float(vals[0]), 0.0
    return float(statistics.fmean(vals)), float(statistics.stdev(vals))


def _aggregate_vigil(rows: Sequence[Dict[str, Any]], archs: Sequence[str]) -> List[Dict[str, Any]]:
    out: List[Dict[str, Any]] = []
    for arch in archs:
        sub = [r for r in rows if r["arch"] == arch]
        rec_b = [r["recovery_b_steps"] for r in sub if r["recovery_b_steps"] is not None]
        rec_c = [r["recovery_c_steps"] for r in sub if r["recovery_c_steps"] is not None]
        entry: Dict[str, Any] = {
            "arch": arch,
            "n_seeds": len(sub),
        }
        for key in (
            "pre_acc",
            "post_b_acc",
            "post_b_tail_acc",
            "post_c_acc",
            "post_c_tail_acc",
            "post_acc",
            "overall_acc",
            "mean_nodes",
            "peak_nodes",
            "pruned_nodes",
            "pruned_edges",
            "ops_per_step",
        ):
            m, sd = _mean_std([float(r[key]) for r in sub])
            entry[f"{key}_mean"] = round(m, 4)
            entry[f"{key}_std"] = round(sd, 4)
        entry["recovery_b_mean"] = round(statistics.fmean(rec_b), 2) if rec_b else None
        entry["recovery_b_hits"] = f"{len(rec_b)}/{len(sub)}"
        entry["recovery_c_mean"] = round(statistics.fmean(rec_c), 2) if rec_c else None
        entry["recovery_c_hits"] = f"{len(rec_c)}/{len(sub)}"
        out.append(entry)
    return out


def _aggregate_csv(rows: Sequence[Dict[str, Any]], archs: Sequence[str]) -> List[Dict[str, Any]]:
    out: List[Dict[str, Any]] = []
    for arch in archs:
        sub = [r for r in rows if r["arch"] == arch]
        entry: Dict[str, Any] = {"arch": arch, "n_seeds": len(sub)}
        for key in (
            "easy_acc",
            "complex_acc",
            "overall_acc",
            "easy_nodes",
            "complex_nodes",
            "peak_nodes",
            "easy_ops",
            "complex_ops",
            "pruned_nodes",
        ):
            m, sd = _mean_std([float(r[key]) for r in sub])
            entry[f"{key}_mean"] = round(m, 4)
            entry[f"{key}_std"] = round(sd, 4)
        out.append(entry)
    return out


def _fmt_ms(mean: float, std: float, digits: int = 3) -> str:
    return f"{mean:.{digits}f} ± {std:.{digits}f}"


def format_markdown(results: Dict[str, Any]) -> str:
    lines: List[str] = []
    meta = results["meta"]
    lines.append(
        f"Seeds: {meta['seeds']} | LAB_MAX_NODES={meta['lab_max_nodes']} "
        f"| LAB_MAX_EDGES={meta['lab_max_edges']} | Runtime: {meta['runtime_sec']:.2f}s"
    )
    lines.append("")
    lines.append("### 1. Vigil Regime Shift (`vigil_shift`, A -> B -> C)")
    lines.append("")
    lines.append(
        "| Arch | Pre-drift (A) | Post-drift (B/C) | B Tail / C Tail | Overall | Recov B | Recov C | Mean/Peak N | Pruned N/E | Ops/Step |"
    )
    lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for row in results["vigil_shift"]["core"] + results["vigil_shift"]["ablations"]:
        rb = f"{row['recovery_b_mean']:.1f} ({row['recovery_b_hits']})" if row["recovery_b_mean"] is not None else f"— ({row['recovery_b_hits']})"
        rc = f"{row['recovery_c_mean']:.1f} ({row['recovery_c_hits']})" if row["recovery_c_mean"] is not None else f"— ({row['recovery_c_hits']})"
        lines.append(
            f"| `{row['arch']}` | {_fmt_ms(row['pre_acc_mean'], row['pre_acc_std'])} "
            f"| {_fmt_ms(row['post_acc_mean'], row['post_acc_std'])} "
            f"| {row['post_b_tail_acc_mean']:.3f} / {row['post_c_tail_acc_mean']:.3f} "
            f"| {_fmt_ms(row['overall_acc_mean'], row['overall_acc_std'])} "
            f"| {rb} | {rc} "
            f"| {row['mean_nodes_mean']:.1f} / {row['peak_nodes_mean']:.1f} "
            f"| {row['pruned_nodes_mean']:.1f} / {row['pruned_edges_mean']:.1f} "
            f"| {row['ops_per_step_mean']:.1f} |"
        )
    lines.append("")
    lines.append("### 2. Variable-Complexity CSV Discovery (`csv_complexity`)")
    lines.append("")
    lines.append(
        "| Arch | Easy Acc | Complex Acc | Overall Acc | Easy Nodes | Complex Nodes | Peak Nodes | Easy Ops | Complex Ops |"
    )
    lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for row in results["csv_complexity"]["core"] + results["csv_complexity"]["ablations"]:
        lines.append(
            f"| `{row['arch']}` | {_fmt_ms(row['easy_acc_mean'], row['easy_acc_std'])} "
            f"| {_fmt_ms(row['complex_acc_mean'], row['complex_acc_std'])} "
            f"| {_fmt_ms(row['overall_acc_mean'], row['overall_acc_std'])} "
            f"| {row['easy_nodes_mean']:.2f} | {row['complex_nodes_mean']:.2f} "
            f"| {row['peak_nodes_mean']:.1f} | {row['easy_ops_mean']:.1f} | {row['complex_ops_mean']:.1f} |"
        )
    lines.append("")
    lines.append("### 3. Structural Diagnostics (`diagnostics`)")
    lines.append("")
    lines.append(
        "| Arch | Hidden Nodes | k-NN Cosine Dist | k-NN Euclid Dist | Genome Params | Phenotype Params | Ratio (Phen/Gen) | Reset Exact? |"
    )
    lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | :---: |")
    for row in results["diagnostics"]["by_arch"]:
        rd = row["reset_check"]
        ok = "YES" if (rd["exact_reset"] and rd["exact_replay"]) else "NO"
        lines.append(
            f"| `{row['arch']}` | {row['hidden_nodes_mean']:.1f} "
            f"| {_fmt_ms(row['knn_cosine_mean'], row['knn_cosine_std'])} "
            f"| {_fmt_ms(row['knn_euclid_mean'], row['knn_euclid_std'])} "
            f"| {row['genome_params']} "
            f"| {row['phenotype_params_mean']:.1f} "
            f"| {row['compression_ratio_mean']:.2f}x "
            f"| {ok} (mutated={rd['state_mutated']}) |"
        )
    return "\n".join(lines)


def run_suite(
    seeds: Sequence[int] = (0, 1, 2, 3, 4),
    generations: int = 14,
    half_pop: int = 6,
    regime_len: int = 80,
) -> Dict[str, Any]:
    t0 = time.perf_counter()
    probes = generate_diversity_probes(seed=2027, n_probes=32)
    reset_stream = generate_vigil_shift_stream(seed=9001, regime_len=24)
    reset_traj = [(s.features, s.label) for s in reset_stream.samples]

    vigil_rows: List[Dict[str, Any]] = []
    trained_vigil_models: Dict[str, List[BaseGraphModel]] = {a: [] for a in CORE_ARCHS}

    for arch in CORE_ARCHS + ABLATION_ARCHS_VIGIL:
        for s in seeds:
            metrics, model = _run_vigil_seed(
                seed=s,
                arch=arch,
                generations=generations,
                half_pop=half_pop,
                regime_len=regime_len,
            )
            vigil_rows.append(metrics)
            if arch in trained_vigil_models:
                trained_vigil_models[arch].append(model)

    csv_rows: List[Dict[str, Any]] = []
    for arch in CORE_ARCHS + ABLATION_ARCHS_CSV:
        for s in seeds:
            csv_rows.append(
                _run_csv_seed(
                    seed=s,
                    arch=arch,
                    generations=generations,
                    half_pop=half_pop,
                    n_test_per_kind=6,
                    episode_len=50,
                )
            )

    diag_rows: List[Dict[str, Any]] = []
    for arch in CORE_ARCHS:
        models = trained_vigil_models[arch]
        div_list = [compute_neuronal_diversity(m, probes, k=3) for m in models]
        param_list = [parameter_report(m) for m in models]
        reset_check = verify_reset_determinism(models[0], reset_traj)
        cos_m, cos_s = _mean_std([d["mean_knn_cosine"] for d in div_list])
        euc_m, euc_s = _mean_std([d["mean_knn_euclidean"] for d in div_list])
        hid_m, _ = _mean_std([float(d["n_hidden"]) for d in div_list])
        ph_m, _ = _mean_std([float(p["phenotype_effective_params"]) for p in param_list])
        cr_m, _ = _mean_std([float(p["compression_ratio"]) for p in param_list])
        diag_rows.append(
            {
                "arch": arch,
                "hidden_nodes_mean": round(hid_m, 2),
                "knn_cosine_mean": round(cos_m, 4),
                "knn_cosine_std": round(cos_s, 4),
                "knn_euclid_mean": round(euc_m, 4),
                "knn_euclid_std": round(euc_s, 4),
                "genome_params": param_list[0]["genome_params"],
                "phenotype_params_mean": round(ph_m, 2),
                "compression_ratio_mean": round(cr_m, 3),
                "reset_check": reset_check,
            }
        )

    elapsed = time.perf_counter() - t0
    return {
        "meta": {
            "seeds": list(seeds),
            "generations": generations,
            "half_pop": half_pop,
            "regime_len": regime_len,
            "lab_max_nodes": LAB_MAX_NODES,
            "lab_max_edges": LAB_MAX_EDGES,
            "runtime_sec": round(elapsed, 3),
        },
        "vigil_shift": {
            "core": _aggregate_vigil(vigil_rows, CORE_ARCHS),
            "ablations": _aggregate_vigil(vigil_rows, ABLATION_ARCHS_VIGIL),
            "per_seed": vigil_rows,
        },
        "csv_complexity": {
            "core": _aggregate_csv(csv_rows, CORE_ARCHS),
            "ablations": _aggregate_csv(csv_rows, ABLATION_ARCHS_CSV),
            "per_seed": csv_rows,
        },
        "diagnostics": {
            "by_arch": diag_rows,
        },
    }


def main() -> None:
    parser = argparse.ArgumentParser(description="Run Fleetworks NDP/LNDP research lab.")
    parser.add_argument("--seeds", type=int, nargs="+", default=[0, 1, 2, 3, 4])
    parser.add_argument("--generations", type=int, default=10)
    parser.add_argument("--half-pop", type=int, default=4)
    parser.add_argument("--regime-len", type=int, default=80)
    parser.add_argument("--json-only", action="store_true")
    args = parser.parse_args()

    results = run_suite(
        seeds=args.seeds,
        generations=args.generations,
        half_pop=args.half_pop,
        regime_len=args.regime_len,
    )
    compact = {
        "meta": results["meta"],
        "vigil_shift": {
            "core": results["vigil_shift"]["core"],
            "ablations": results["vigil_shift"]["ablations"],
        },
        "csv_complexity": {
            "core": results["csv_complexity"]["core"],
            "ablations": results["csv_complexity"]["ablations"],
        },
        "diagnostics": results["diagnostics"],
    }
    if args.json_only:
        print(json.dumps(compact, indent=2))
        return
    print(format_markdown(results))
    print("\n### JSON Summary\n")
    print(json.dumps(compact, indent=2))


if __name__ == "__main__":
    main()
