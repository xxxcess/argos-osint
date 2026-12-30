"""Offline checks against the pinned committed artifacts."""

import copy
import unittest

import numpy as np
from threadpoolctl import threadpool_limits

from policy import ARMS, Controller
from policy_bench import grade
from studio import Release, decide, load_panel, metrics


class TestReplay(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.model, cls.train, cls.test = load_panel("complete")
        cls.inputs = (cls.test["items"], cls.test["groups"], len(cls.test["ids"]))

    def test_artifact_probes(self):
        for panel, n in (("complete", 12), ("sampled", 4)):
            model, train, test = load_panel(panel)
            self.assertTrue(set(train["ids"]).isdisjoint(test["ids"]))
            probe = Release(model).parity(model)
            self.assertEqual(n, probe["probes"])
            self.assertLess(probe["max_error"], 2e-6)

    def test_sampled_bypass(self):
        model, _, test = load_panel("sampled")
        for arm in ARMS:
            controller = Controller("sampled", model, None, arm)
            self.assertFalse(controller.experts)
            result = controller.recommend(
                test["items"], test["groups"], len(test["ids"])
            )
            self.assertFalse(result.reviewed.any() or result.withheld.any())
            np.testing.assert_array_equal(result.primary, result.recommendation)
            score = metrics(grade(result, test))
            self.assertEqual((score["useful"], score["abstentions"]), (396, 84))

    def test_review_arms(self):
        outputs = {}
        with threadpool_limits(limits=1):
            for arm in ARMS:
                result = Controller("complete", self.model, self.train, arm).recommend(
                    *self.inputs
                )
                outputs[arm] = result
                np.testing.assert_array_equal(
                    result.primary, outputs["release"].primary
                )
                expected = {
                    "release": (36, 24),
                    "link_only": (36, 12),
                    "readiness": (36, 12),
                    "previous": (48, 12),
                    "guard": (36, 0),
                }.get(arm, (48, 0))
                rows = grade(result, self.test)
                score = metrics(rows)
                self.assertEqual((score["useful"], score["unsupported"]), expected)
                self.assertEqual(
                    sum(r["category"] < 2 and r["cohort"] == "original" for r in rows),
                    108,
                )
                for r in rows:
                    if r["review_only"]:
                        self.assertIsNone(r["primary"])
                        self.assertEqual(r["suggestion"], "change_investigation")
                    if r["withheld"]:
                        self.assertIn(
                            r["primary"], ("entity_link_review", "model_readiness")
                        )
                        self.assertIsNone(r["suggestion"])
        np.testing.assert_array_equal(
            outputs["eager"].recommendation, outputs["selective"].recommendation
        )
        np.testing.assert_array_equal(
            outputs["guard_eligible"].recommendation,
            outputs["selective"].recommendation,
        )

    def test_readiness_fails_closed_without_changing_the_release(self):
        worker = Controller("complete", self.model, None, "guard")
        worker.primary.predict = lambda x: (
            np.array([worker.primary.threshold + 1]),
            None,
        )
        item = next(t for t in self.test["items"] if t["lens"] == "model_readiness")
        for evidence, withheld in [
            (None, True),
            (((12, 12), (4, 4), (7, 1)), True),
            (((12, 12), (4, 4), (6, 2)), False),
        ]:
            candidate = {k: v for k, v in item.items() if k != "support"}
            if evidence is not None:
                candidate["support"] = evidence
            result = worker.recommend([candidate], [0], 1)
            self.assertEqual(result.primary[0], 0)
            self.assertEqual(result.withheld[0], withheld)
            self.assertEqual(result.recommendation[0], -1 if withheld else 0)

    def test_only_old_readiness_errors_change(self):
        with threadpool_limits(limits=1):
            outputs = [
                Controller("complete", self.model, self.train, arm).recommend(
                    *self.inputs
                )
                for arm in ("previous", "selective")
            ]
        old, new = outputs
        changed = np.flatnonzero(old.recommendation != new.recommendation)
        self.assertEqual(len(changed), 12)
        for i in changed:
            self.assertEqual(old.decisions()[i]["suggestion"], "model_readiness")
            self.assertTrue(new.withheld[i])
            self.assertFalse(self.test["truth"][i])
            support = self.test["items"][old.primary[i]]["support"]
            self.assertEqual(support[2][1], 0)
        self.assertEqual(
            sum(d["suggestion"] == "model_readiness" for d in new.decisions()), 12
        )

    def test_empty_tied_and_invalid(self):
        worker = Controller("complete", self.model, None)
        result = worker.recommend([], [], 2)
        self.assertEqual([r["primary"] for r in result.decisions()], [None, None])
        np.testing.assert_array_equal(decide([0.3, 0.3], [1, 1], 2), [-1, 0])
        items = copy.deepcopy(self.test["items"][:1])
        for groups in ([-1], [1], [0.5], []):
            with self.assertRaises(ValueError):
                worker.recommend(items, groups, 1)
        items[0]["eligible"] = False
        with self.assertRaises(ValueError):
            worker.recommend(items, [0], 1)
        items[0]["eligible"] = True
        items[0]["columns"][0][1] = float("nan")
        with self.assertRaises(ValueError):
            worker.recommend(items, [0], 1)

    def test_strict_threshold_and_missing_pairs(self):
        worker = Controller("complete", self.model, None, "guard")
        data = [
            dict(
                next(
                    t for t in self.test["items"] if t["lens"] == "entity_link_review"
                ),
                pairs=[],
            )
        ]
        worker.primary.predict = lambda x: (np.array([worker.primary.threshold]), None)
        self.assertEqual(worker.recommend(data, [0], 1).primary[0], -1)
        worker.primary.predict = lambda x: (
            np.array([worker.primary.threshold + 1]),
            None,
        )
        self.assertTrue(worker.recommend(data, [0], 1).withheld[0])


if __name__ == "__main__":
    unittest.main()
