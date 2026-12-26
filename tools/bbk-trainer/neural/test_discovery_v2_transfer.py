"""Dependency-light tests for transfer panel isolation, budget and receipts."""

from dataclasses import replace
import json
from pathlib import Path
import tempfile
import unittest

from discovery_v2_transfer import (
    CASE_COUNT, MAX_PROBES, Candidate, Panel, WORKSTATION_LENSES, WORKSTATION_VARIANTS,
    baseline_pick, bundle_panel, candidate_location, evaluate_domain, load_workstation,
    make_observation, make_panels, paired, run_panel, subgroup_metrics, summarize,
)


def workstation_case(variant, seed, eligible, labels, split="held_out"):
    nodes = [[0.2] * 12 for _ in range(9)]
    return {"split": split, "version": 1, "fixture_id": f"{variant}-{seed}",
            "family": "change", "variant": variant,
            "allowed_lenses": list(WORKSTATION_LENSES), "expected_lenses": list(labels),
            "verified_lenses": list(labels),
            "observations": [{"rows": 70, "nodes": nodes,
                              "candidate_sets": [{"lens": lens, "eligible": lens in eligible}
                                                 for lens in WORKSTATION_LENSES]}]}


class ProbeSpy:
    """Recording stub, never substitutes for the actual model in the experiment."""
    def __init__(self):
        self.rows = []
        self.resets = 0

    def reset(self):
        self.resets += 1

    def pick(self, row):
        self.rows.append(row)
        forbidden = {"teacher", "truth", "targets", "expected_lenses", "verified_lenses", "scenario", "desired_action"}
        def walk(value):
            if isinstance(value, dict):
                assert not forbidden.intersection(value)
                for item in value.values():
                    walk(item)
            elif isinstance(value, list):
                for item in value:
                    walk(item)
        walk(row)
        return 0


class TransferTests(unittest.TestCase):
    def panel(self):
        cells = (candidate_location(0, 0), candidate_location(0, 1),
                 candidate_location(1, 0), candidate_location(2, 1),
                 candidate_location(3, 0))
        return Panel("workstation", "p", tuple(Candidate(cell, "check", 0.5, 50) for cell in cells),
                     frozenset((cells[1], cells[-1])), 0, {cell: "all" for cell in cells}, 4)

    def test_independent_labels_never_change_initial_policy_observation(self):
        panel = self.panel()
        changed = replace(panel, targets=frozenset(c.cell for c in panel.candidates))
        first, second = ProbeSpy(), ProbeSpy()
        run_panel(panel, "original_moe", 1, first)
        run_panel(changed, "original_moe", 1, second)
        self.assertEqual(first.rows[0], second.rows[0])
        self.assertNotEqual(first.rows[1]["observation"]["board"]["control_zone"],
                            second.rows[1]["observation"]["board"]["control_zone"])
        for spy in (first, second):
            self.assertEqual(spy.resets, 1)
            for row in spy.rows:
                board = row["observation"]["board"]
                self.assertLessEqual(set(map(tuple, board["control_zone"])), set(map(tuple, board["known_cells"])))
                self.assertEqual(board["scores"][0], len(board["control_zone"]))
                self.assertLessEqual(len(row["actions"]), 12)

    def test_budget_and_candidate_legality(self):
        panel = self.panel()
        spy = ProbeSpy()
        result = run_panel(panel, "adapted_moe", 1, spy)
        self.assertEqual(result["actions"], MAX_PROBES)
        self.assertEqual(result["hits"], 1)
        self.assertEqual(result["hit_curve"], [0, 1, 1, 1])
        self.assertEqual(result["work_proxy"], 200)
        self.assertEqual(len({tuple(d["cell"]) for d in result["decisions"]}), MAX_PROBES)
        self.assertEqual(summarize([result])["recall_feasible"], 0.5)
        self.assertEqual(subgroup_metrics([panel], [result])["source_group"]["all"]["available_targets"], 2)
        spy.pick = lambda row: len(row["actions"])
        with self.assertRaisesRegex(ValueError, "nonfeasible"):
            run_panel(panel, "adapted_moe", 1, spy)

    def test_no_target_oracle_early_stop(self):
        panel = self.panel()
        changed = replace(panel, targets=frozenset((panel.candidates[0].cell,)))
        result = run_panel(changed, "systematic_sweep", 1)
        self.assertEqual(result["first_hit_action"], 1)
        self.assertEqual(result["actions"], MAX_PROBES)
        self.assertEqual(result["hits"], 1)

    def test_empty_feasible_panel_and_zero_denominators(self):
        panel = Panel("vigil", "empty", (), frozenset(), 0, {}, 4)
        result = run_panel(panel, "systematic_sweep", 1)
        summary = summarize([result])
        self.assertEqual(summary["actions"], 0)
        self.assertIsNone(summary["recall_feasible"])
        self.assertIsNone(summary["decision_cpu_ms_p95"])
        self.assertEqual(summary["zero_target_panels"], 1)

    def test_exact_held_out_filter_and_independent_source_schema(self):
        rows = [workstation_case(variant, seed, WORKSTATION_LENSES, ())
                for seed in range(1000, 1012) for variant in WORKSTATION_VARIANTS]
        self.assertEqual(len(rows), CASE_COUNT)
        rows.append(workstation_case("matched-weeks", 0, WORKSTATION_LENSES, (), "train"))
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / "input.jsonl"
            file.write_text("\n".join(json.dumps(row) for row in rows) + "\n", encoding="utf-8")
            selected = load_workstation(file)
            self.assertEqual(len(selected), CASE_COUNT)
            panels = make_panels("workstation", selected)
            self.assertEqual(len(panels), CASE_COUNT // 4)
            self.assertTrue(all(len(panel.candidates) == 12 for panel in panels))
            rows[0]["verified_lenses"] = [WORKSTATION_LENSES[0]]
            file.write_text("\n".join(json.dumps(row) for row in rows) + "\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "production checks"):
                load_workstation(file)
        with self.assertRaisesRegex(ValueError, "training fixture"):
            bundle_panel("workstation", 0, rows[-1:])

    def test_inaccessible_labels_never_enter_candidate_set(self):
        row = workstation_case("matched-weeks", 1000, WORKSTATION_LENSES[1:], WORKSTATION_LENSES[:1])
        panel = bundle_panel("workstation", 0, [row])
        self.assertEqual(panel.inaccessible_targets, 1)
        self.assertEqual(len(panel.candidates), 2)
        self.assertFalse(panel.targets)
        result = run_panel(panel, "adaptive_frontier", 1)
        self.assertEqual(summarize([result])["recall_all"], 0)
        self.assertIsNone(summarize([result])["recall_feasible"])

    def test_adaptive_controls_and_paired_summary(self):
        panel = self.panel()
        row, legal = make_observation(panel.candidates, set(), set(), (0, 0), 1)
        self.assertEqual(baseline_pick("systematic_sweep", row, legal), 0)
        self.assertEqual(baseline_pick("adaptive_frontier", row, legal), 0)
        # Receipt-producing domain aggregator is tested with a recorder only;
        # the CLI requires real hybrid MoE checkpoints and provenance.
        report = evaluate_domain("workstation", [panel], {"original_moe": ProbeSpy(), "adapted_moe": ProbeSpy()})
        self.assertEqual(report["matched_adapted_vs_original"]["equal_hit_panels"], 1)
        self.assertEqual(report["metrics"]["domain_cues"]["actions"], MAX_PROBES)
        result = run_panel(panel, "systematic_sweep", 1)
        with self.assertRaisesRegex(ValueError, "unmatched"):
            paired([result], [dict(result, panel_id="different")])


if __name__ == "__main__":
    unittest.main()
