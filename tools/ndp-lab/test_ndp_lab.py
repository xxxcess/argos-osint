"""Unit tests for the Fleetworks NDP/LNDP research lab (stdlib unittest only)."""

from __future__ import annotations

import math
from pathlib import Path
import random
import sys
import unittest

_HERE = Path(__file__).resolve().parent
if str(_HERE) not in sys.path:
    sys.path.insert(0, str(_HERE))

import models  # noqa: E402
import run_experiments  # noqa: E402
import tasks  # noqa: E402


def _rand_genome(size: int, seed: int = 7, scale: float = 0.6) -> list[float]:
    rng = random.Random(seed)
    return [rng.gauss(0.0, scale) for _ in range(size)]


class TestStdlibAndConstants(unittest.TestCase):
    def test_no_third_party_scientific_deps_loaded(self) -> None:
        for forbidden in ("numpy", "torch", "scipy", "sklearn"):
            self.assertNotIn(forbidden, sys.modules)

    def test_graph_policy_alignment_constants(self) -> None:
        self.assertEqual(models.GRAPH_POLICY_MAX_NODES, 256)
        self.assertEqual(models.GRAPH_POLICY_MAX_EDGES, 1024)
        self.assertEqual(len(models.RELATIONS), 6)
        self.assertEqual(
            models.RELATIONS,
            ("Adjacent", "Contains", "Recorded", "Candidate", "LastSeen", "Supports"),
        )
        self.assertEqual(len(models.PRIMITIVES), 5)
        self.assertEqual(
            models.PRIMITIVES,
            ("Perception", "Memory", "Association", "Prediction", "Attention"),
        )
        self.assertEqual(models.SEED_NODES, 12)
        self.assertLessEqual(models.LAB_MAX_NODES, models.GRAPH_POLICY_MAX_NODES)
        self.assertLessEqual(models.LAB_MAX_EDGES, models.GRAPH_POLICY_MAX_EDGES)


class TestBudgetsAndProtectedNodes(unittest.TestCase):
    def test_all_architectures_respect_node_and_edge_caps(self) -> None:
        stream = tasks.generate_vigil_shift_stream(seed=42, regime_len=25)
        for name in run_experiments.CORE_ARCHS:
            genome = _rand_genome(run_experiments._genome_size(name), seed=11, scale=0.8)
            model = run_experiments._build_model(name, genome)
            self.assertLessEqual(model.n_nodes, models.LAB_MAX_NODES, name)
            self.assertLessEqual(model.active_edges, models.LAB_MAX_EDGES, name)
            for s in stream.samples:
                p = model.observe_and_adapt(s.features, s.label)
                self.assertTrue(0.0 <= p <= 1.0 and math.isfinite(p))
                self.assertLessEqual(model.n_nodes, models.LAB_MAX_NODES, name)
                self.assertLessEqual(model.active_edges, models.LAB_MAX_EDGES, name)
                self.assertGreaterEqual(model.n_nodes, models.SEED_NODES, name)

    def test_lndp_never_prunes_protected_nodes_under_extreme_pruning(self) -> None:
        genome = [0.0] * models.LNDPAdaptive.genome_size()
        # Drive grow_err_thresh low and prune_edge_thresh high.
        genome[-4] = -5.0  # low grow threshold
        genome[-3] = -5.0  # low syn threshold
        genome[-2] = 5.0  # high prune threshold
        model = models.LNDPAdaptive(
            genome, cooldown_period=1, edge_patience=1, node_patience=1
        )
        # First excite with high error alternating observations to grow nodes.
        for t in range(40):
            x = (1.0, -1.0, 1.0, -1.0, 1.0, -1.0) if t % 2 == 0 else (-1.0, 1.0, -1.0, 1.0, -1.0, 1.0)
            model.observe_and_adapt(x, t % 2)
            self.assertGreaterEqual(model.n_nodes, models.SEED_NODES)
            self.assertLessEqual(model.n_nodes, models.LAB_MAX_NODES)
            self.assertLessEqual(model.active_edges, models.LAB_MAX_EDGES)
        # Feed constant zero inputs so grown units go dormant and get pruned.
        for _ in range(40):
            model.observe_and_adapt((0.0,) * models.INPUT_DIM, 0)
            self.assertGreaterEqual(model.n_nodes, models.SEED_NODES)
            # Every primitive hub and output remains connected.
            sources_set = set(model.sources)
            targets_set = set(model.targets)
            for hub in models.PRIMITIVE_NODES:
                self.assertIn(hub, sources_set)
            self.assertIn(models.OUTPUT_NODE, targets_set)
        self.assertGreater(model.pruned_edges_total + model.pruned_nodes_total, 0)


class TestMechanisms(unittest.TestCase):
    def test_reset_determinism_exact_snapshot_and_replay(self) -> None:
        stream = tasks.generate_vigil_shift_stream(seed=99, regime_len=20)
        traj = [(s.features, s.label) for s in stream.samples]
        for name in run_experiments.CORE_ARCHS:
            genome = _rand_genome(run_experiments._genome_size(name), seed=21, scale=0.7)
            model = run_experiments._build_model(name, genome)
            res = models.verify_reset_determinism(model, traj)
            self.assertTrue(res["exact_reset"], f"{name}: {res}")
            self.assertTrue(res["exact_replay"], f"{name}: {res}")
            self.assertTrue(res["state_mutated"], f"{name}: {res}")

    def test_lndp_growth_synaptogenesis_and_reset_back_to_seed(self) -> None:
        genome = _rand_genome(models.LNDPAdaptive.genome_size(), seed=3, scale=0.4)
        genome[-4] = -4.0  # low grow threshold so neurogenesis triggers
        genome[-3] = -4.0  # low syn threshold so synaptogenesis triggers
        model = models.LNDPAdaptive(genome, cooldown_period=2)
        initial_digest = model.digest()
        self.assertEqual(model.n_nodes, models.SEED_NODES)
        self.assertEqual(model.active_edges, 31)

        stream = tasks.generate_vigil_shift_stream(seed=17, regime_len=30)
        for s in stream.samples:
            model.observe_and_adapt(s.features, s.label)
        self.assertGreater(model.grown_nodes_total, 0)
        self.assertGreater(model.grown_edges_total, 0)
        self.assertGreater(model.peak_nodes, models.SEED_NODES)

        model.reset()
        self.assertEqual(model.n_nodes, models.SEED_NODES)
        self.assertEqual(model.active_edges, 31)
        self.assertEqual(model.grown_nodes_total, 0)
        self.assertEqual(model.pruned_nodes_total, 0)
        self.assertEqual(model.digest(), initial_digest)

    def test_ndp_diversity_lineage_and_lateral_inhibition(self) -> None:
        # Bias GenModel replication bias strongly positive to force growth pressure.
        diff_sz = models._mlp_param_count(models.DEV_STATE_DIM * 2, 3, models.DEV_STATE_DIM)
        gen_bias_idx = diff_sz + (models.DEV_STATE_DIM * 2)

        plain_g = _rand_genome(models.NDPPlain.genome_size(), seed=5, scale=0.5)
        plain_g[gen_bias_idx] = 3.0
        plain_g[-1] = -5.0  # low rep_thresh
        plain = models.NDPPlain(plain_g)
        self.assertTrue(all(z == [0.0, 0.0] for z in plain.lineages))
        self.assertEqual(plain.lateral_blocks_total, 0)

        div_g = _rand_genome(models.NDPDiversity.genome_size(), seed=5, scale=0.5)
        div_g[gen_bias_idx] = 3.0
        div_g[-3] = -5.0  # low rep_thresh (before 2 split_vec params)
        div_g[-2] = 2.0
        div_g[-1] = -2.0
        div = models.NDPDiversity(div_g)
        # Distinct non-zero lineage vectors exist across primitive hubs.
        hub_lineages = [tuple(div.lineages[i]) for i in models.PRIMITIVE_NODES]
        self.assertEqual(len(set(hub_lineages)), len(models.PRIMITIVE_NODES))
        self.assertGreater(div.lateral_blocks_total, 0)

    def test_plasticity_decay_monotonic_and_ablatable(self) -> None:
        genome = [0.0] * models.LNDPAdaptive.genome_size()
        dec = models.LNDPAdaptive(genome, use_decay=True, lambda_override=0.05)
        nodec = models.LNDPAdaptive(genome, use_decay=False)
        node = models.PRIMITIVE_NODES[0]

        dec.ages[node] = 0
        p0 = dec.plasticity_factor(node)
        dec.ages[node] = 20
        p20 = dec.plasticity_factor(node)
        dec.ages[node] = 60
        p60 = dec.plasticity_factor(node)
        self.assertAlmostEqual(p0, 1.0)
        self.assertAlmostEqual(p20, math.exp(-1.0))
        self.assertAlmostEqual(p60, math.exp(-3.0))
        self.assertGreater(p0, p20)
        self.assertGreater(p20, p60)

        nodec.ages[node] = 100
        self.assertAlmostEqual(nodec.plasticity_factor(node), 1.0)


class TestDiagnosticsAndTasks(unittest.TestCase):
    def test_neuronal_diversity_metric_exact_cases(self) -> None:
        class _StubModel(models.BaseGraphModel):
            def __init__(self, rows: list[list[float]]) -> None:
                super().__init__([0.0])
                self._rows = rows
                self._idx = 0

            def hidden_response(self, features):  # type: ignore[override]
                row = self._rows[self._idx % len(self._rows)]
                self._idx += 1
                return row

        # Identical node activation profiles -> 0 distance.
        ident = _StubModel([[1.0, 1.0, 1.0], [0.5, 0.5, 0.5]])
        d0 = models.compute_neuronal_diversity(ident, [[0.0]] * 2, k=2)
        self.assertAlmostEqual(d0["mean_knn_cosine"], 0.0, places=6)
        self.assertAlmostEqual(d0["mean_knn_euclidean"], 0.0, places=6)

        # Orthogonal node activation profiles -> cosine distance == 1.0.
        ortho = _StubModel([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
        d1 = models.compute_neuronal_diversity(ortho, [[0.0]] * 3, k=2)
        self.assertAlmostEqual(d1["mean_knn_cosine"], 1.0, places=6)
        self.assertAlmostEqual(d1["mean_knn_euclidean"], math.sqrt(2.0), places=6)

    def test_parameter_report_accounts_genome_vs_phenotype(self) -> None:
        g_small = _rand_genome(models.FixedSmall.genome_size(), seed=1)
        g_large = _rand_genome(models.FixedLarge.genome_size(), seed=1)
        g_lndp = _rand_genome(models.LNDPAdaptive.genome_size(), seed=1)
        r_small = models.parameter_report(models.FixedSmall(g_small))
        r_large = models.parameter_report(models.FixedLarge(g_large))
        r_lndp = models.parameter_report(models.LNDPAdaptive(g_lndp))
        self.assertEqual(r_small["genome_params"], r_small["phenotype_effective_params"])
        self.assertEqual(r_large["genome_params"], r_large["phenotype_effective_params"])
        self.assertLess(r_small["genome_params"], r_large["genome_params"])
        self.assertLess(r_lndp["genome_params"], r_large["genome_params"])

    def test_tasks_deterministic_and_well_formed(self) -> None:
        s1 = tasks.generate_vigil_shift_stream(seed=123, regime_len=20)
        s2 = tasks.generate_vigil_shift_stream(seed=123, regime_len=20)
        self.assertEqual(s1, s2)
        self.assertEqual(len(s1.samples), 60)
        self.assertEqual(s1.samples[0].regime, "A")
        self.assertEqual(s1.samples[20].regime, "B")
        self.assertEqual(s1.samples[40].regime, "C")
        for s in s1.samples:
            self.assertEqual(len(s.features), tasks.INPUT_DIM)
            self.assertIn(s.label, (0, 1))
            self.assertTrue(all(math.isfinite(x) for x in s.features))

        c1 = tasks.generate_csv_episodes(seed=77, n_easy=2, n_complex=2, episode_len=10)
        c2 = tasks.generate_csv_episodes(seed=77, n_easy=2, n_complex=2, episode_len=10)
        self.assertEqual(c1, c2)
        self.assertEqual(sum(1 for e in c1 if e.complexity == "easy"), 2)
        self.assertEqual(sum(1 for e in c1 if e.complexity == "complex"), 2)

    def test_end_to_end_runner_smoke(self) -> None:
        res = run_experiments.run_suite(
            seeds=[0], generations=2, half_pop=2, regime_len=20
        )
        self.assertEqual(len(res["vigil_shift"]["core"]), 5)
        self.assertEqual(len(res["csv_complexity"]["core"]), 5)
        self.assertEqual(len(res["diagnostics"]["by_arch"]), 5)
        md = run_experiments.format_markdown(res)
        self.assertIn("FixedSmall", md)
        self.assertIn("LNDPAdaptive", md)
        for diag in res["diagnostics"]["by_arch"]:
            self.assertTrue(diag["reset_check"]["exact_reset"])
            self.assertTrue(diag["reset_check"]["exact_replay"])


if __name__ == "__main__":
    unittest.main()
