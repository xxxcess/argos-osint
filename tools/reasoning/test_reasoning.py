"""Run with python3 -B -m unittest discover -s tools/reasoning."""

import random
import sys
import unittest
from dataclasses import replace
from unittest.mock import patch

from engine import ARMS, reason


class ReasoningTests(unittest.TestCase):
    def test_two_hops_and_evidence_boundary(self):
        data = ([0] * 4, [0, 0.1, 0, 1], [(0, 2), (2, 3)])
        for arm in ("native", "written", "hybrid"):
            self.assertEqual(reason(arm, *data, depth=1, count=2).selected, 1)
            self.assertEqual(reason(arm, *data, depth=2, count=2).selected, 0)
        trace = reason("written", *data, depth=2, count=2, trace=True).trace
        self.assertEqual(len(trace), 2)
        self.assertEqual(trace[0][0], 0)
        self.assertAlmostEqual(trace[1][0], 0.35**2)

    def test_native_parity(self):
        rng = random.Random(57216)
        for n in range(1, 35):
            scores = [rng.random() for _ in range(n)]
            edges = [(rng.randrange(n), rng.randrange(n)) for _ in range(n * 3)]
            for depth in (1, 3, 10):
                left = reason("native", scores, scores, edges, depth)
                right = reason("written", scores, scores, reversed(edges), depth)
                self.assertEqual(left, right)

    def test_invalid(self):
        for bad in ([], [float("inf")], [float("nan")]):
            with self.assertRaises(ValueError):
                reason("current", bad, bad, [])
        for edges in ([(0, -1)], [(1, 0)], [(0, 0.5)]):
            with self.assertRaises(ValueError):
                reason("hybrid", [0], [0], edges)
        for options in ({"depth": 0}, {"depth": 65}, {"count": 0}, {"count": 2}):
            with self.assertRaises(ValueError):
                reason("hybrid", [0], [0], [], **options)

    def test_ties(self):
        for arm in ARMS:
            self.assertEqual(reason(arm, [8, 8], [0, 0], [(0, 1)]).selected, 0)

    # The two original trainers both import a top-level module named scenarios.
    @patch.dict(sys.modules)
    def test_vigil_cutoffs(self):
        sys.modules.pop("scenarios", None)
        import vigil as v

        for age, idx, ok in (
            (-1, 1, False),
            (0, 1, True),
            (1, 2, False),
            (1, 3, False),
            (600000, 1, True),
            (600001, 1, False),
            (3600001, 1, False),
        ):
            prior = v.record("file", "f", 10_000_000 - age, host="h.invalid", id=idx)
            focus = v.record("request", "sync", 10_000_000, host="h.invalid", id=2)
            for extra in (True, False):
                facts, _ = v.evidence([prior, focus], extra)
                self.assertEqual(bool(facts["link_host"]), ok)

    @patch.dict(sys.modules)
    def test_studio_verified_is_never_input(self):
        sys.modules.pop("scenarios", None)
        import studio as st

        rows = [[str(i // 3)] * 2 for i in range(257)]
        link = {
            "candidate_id": "a",
            "fields": [0, 1],
            "admitted": True,
            "lens": "entity_link_review",
            "stage": "below_cutoff",
            "primary": True,
            "score": None,
        }
        choices = st.decisions([link], rows, 1.0)
        self.assertIsNone(choices[0]["current"])
        self.assertEqual(choices[0]["hybrid"], "a")
        for verified in (True, False):
            self.assertEqual(
                choices, st.decisions([{**link, "verified": verified}], rows, 1.0)
            )
        self.assertEqual(
            st.decisions([{**link, "admitted": False}], rows, 1.0)[0],
            dict.fromkeys(ARMS),
        )

    def test_hidden_labels(self):
        from labs import labs, routing

        for domain in labs.DOMAINS:
            for scenario in labs.generate_scenarios(domain, "heldout", per_family=3):
                flipped = replace(
                    scenario,
                    _items=tuple(
                        replace(item, target=not item.target)
                        for item in scenario._items
                    ),
                )
                left, right = scenario.new_episode(), flipped.new_episode()
                self.assertEqual(left.observe(), right.observe())
                self.assertEqual(
                    routing(left.observe(), left._cue_score, support=True),
                    routing(right.observe(), right._cue_score, support=True),
                )

    def test_bbk_hazard_and_invisible_cell(self):
        from bbk_worker import graph

        actor = {"cell": [1, 1], "team": "P1", "alive": True}
        board = {
            "mode": "classic",
            "known_cells": [[1, 1], [1, 2], [2, 1]],
            "visible_cells": [[1, 2], [2, 1]],
            "structures": [],
        }
        row = {
            "observation": {
                "board": board,
                "unit": actor,
                "units": [actor],
                "bombs": [{"cell": [1, 2]}],
            },
            "actions": [
                {"kind": "move", "cell": {"x": x, "y": y}, "route_steps": 1}
                for x, y in ((1, 2), (2, 1))
            ],
        }
        scores, facts, edges = graph(row, [0, 0])
        self.assertEqual(len(scores), 2)
        self.assertEqual(edges, [])
        self.assertLess(facts[0], facts[1])
