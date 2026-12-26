"""Pure Python contracts for the synthetic two-lab environment."""
from dataclasses import fields, replace
import math
import unittest

from labs_scenarios import (
    Candidate, DOMAINS, FAMILIES, FEATURE_DIM, FEATURE_NAMES, POLICIES,
    STOP, WAIT, generate_scenarios,
)


class ScenarioTests(unittest.TestCase):
    def test_schedule_is_deterministic_split_independent_and_balanced(self):
        for domain in DOMAINS:
            train = generate_scenarios(domain, "train", per_family=8, seed=43)
            held = generate_scenarios(domain, "heldout", per_family=8, seed=43)
            self.assertEqual(train, generate_scenarios(domain, "train", 8, 43))
            self.assertEqual(len(train), 8 * len(FAMILIES[domain]))
            self.assertEqual(len(held), len(train))
            self.assertEqual(len(set(s.scenario_id for s in train + held)),
                             len(train) + len(held))
            self.assertTrue(all(a._items != b._items for a, b in zip(train, held)))
            self.assertEqual({s.family for s in train}, set(FAMILIES[domain]))
            self.assertTrue(all(4 <= s.budget <= 6 and 8 <= len(s._items) <= 10
                                for s in train + held))
        self.assertEqual(FEATURE_DIM, 16)
        self.assertEqual(len(set(FEATURE_NAMES)), FEATURE_DIM)

    def test_observation_contains_only_public_fields_and_feedback(self):
        self.assertEqual({f.name for f in fields(Candidate)},
                         {"action_id", "features", "group", "cost", "kind"})
        for domain in DOMAINS:
            for case in generate_scenarios(domain, "heldout", per_family=4):
                # Changing private labels must not change observations at all.
                toggled = replace(case, _items=tuple(replace(item, target=not item.target)
                                                     for item in case._items))
                a, b = case.new_episode(), toggled.new_episode()
                self.assertEqual(a.observe(), b.observe())
                with self.assertRaises(ValueError):
                    a.oracle_action()
                with self.assertRaises(ValueError):
                    a.metrics()
                chosen = next(c.action_id for c in a.observe() if 0 <= c.action_id < WAIT)
                r1, r2 = a.step(chosen), b.step(chosen)
                self.assertNotEqual(r1.hit, r2.hit)
                self.assertEqual(a.turn, b.turn)
                # Only confirmed result feedback can now differ. All other
                # cues/clock/list membership remain identical.
                for x, y in zip(a.observe(), b.observe()):
                    self.assertEqual(x.action_id, y.action_id)
                    self.assertEqual(x.features[:9], y.features[:9])
                    self.assertEqual(x.features[11:], y.features[11:])

    def test_legal_actions_budgets_and_control_replay(self):
        for domain in DOMAINS:
            for case in generate_scenarios(domain, "heldout", per_family=12):
                a, b = case.new_episode(), case.new_episode()
                while not a.done:
                    public = a.observe()
                    self.assertEqual(public, b.observe())
                    self.assertEqual(len(set(c.action_id for c in public)), len(public))
                    self.assertGreaterEqual(len(public), 1)
                    self.assertLessEqual(len(public), 12)
                    self.assertIn(STOP, [c.action_id for c in public])
                    for c in public:
                        self.assertEqual(len(c.features), FEATURE_DIM)
                        self.assertTrue(all(math.isfinite(v) and 0 <= v <= 1
                                            for v in c.features))
                        self.assertEqual(c.cost, 0 if c.action_id == STOP else 1)
                        self.assertEqual(c.group >= 0, 0 <= c.action_id < WAIT)
                        self.assertTrue(-1 <= c.action_id <= 10)
                    for policy in POLICIES:
                        self.assertIn(a.control_action(policy), [c.action_id for c in public])
                    action = a.control_action("adaptive")
                    self.assertEqual(a.step(action), b.step(action))
                self.assertEqual(a.metrics(), b.metrics())
                result = a.metrics()
                self.assertLessEqual(result["hits"], result["feasible_targets"])
                self.assertLessEqual(result["feasible_targets"], result["target_total"])
                self.assertLessEqual(result["actions"], case.budget)
                self.assertEqual(result["probes"] + result["waits"], result["actions"])
                self.assertEqual(result["hits"] + result["false_probes"], result["probes"])
                self.assertEqual(result["work"], result["actions"])
                self.assertEqual(a.observe(), ())
                with self.assertRaises(ValueError):
                    a.step(STOP)

    def test_wait_exposes_buffered_summary_not_hidden_truth(self):
        for case in generate_scenarios("infil", "heldout", per_family=12):
            a = case.new_episode()
            initial = {c.action_id for c in a.observe()}
            self.assertIn(WAIT, initial)
            self.assertLess(len(initial - {WAIT, STOP}), len(case._items))
            delayed = [item for item in case._items if item.arrival > 0]
            for item in delayed:
                self.assertNotIn(item.action_id, initial)
            invalid = delayed[0].action_id
            with self.assertRaises(ValueError):
                a.step(invalid)
            self.assertEqual(a.actions, 0)
            previous = initial - {STOP, WAIT}
            while not a.done and WAIT in [c.action_id for c in a.observe()]:
                result = a.step(WAIT)
                self.assertFalse(result.hit)
                self.assertEqual(result.work, 1)
                current = {c.action_id for c in a.observe()} - {STOP, WAIT}
                if not a.done:
                    self.assertTrue(previous.issubset(current))
                    self.assertEqual(current, {i.action_id for i in case._items
                                               if i.arrival <= a.turn})
                previous = current
            if not a.done:
                a.step(STOP)
            self.assertEqual(a.metrics()["probes"], 0)
            if case.family == "delayed":
                self.assertTrue(any(i.target and 2 <= i.arrival < case.budget
                                    for i in case._items))

    def test_training_oracle_can_wait_for_late_hits_and_stop_nulls(self):
        observed_wait = False
        for domain in DOMAINS:
            for case in generate_scenarios(domain, "train", per_family=16, seed=83):
                a = case.new_episode()
                if case.family == "null":
                    self.assertEqual(a.oracle_action(), STOP)
                while not a.done:
                    action = a.oracle_action()
                    if action == WAIT:
                        observed_wait = True
                    a.step(action)
                result = a.metrics()
                self.assertEqual(result["hits"], result["feasible_targets"])
                self.assertFalse(result["false_stop"])
                self.assertEqual(result["false_probes"], 0)
                if case.family == "null":
                    self.assertTrue(result["correct_null"])
                    self.assertTrue(result["null_no_probe"])
        self.assertTrue(observed_wait)

    def test_repeated_or_invalid_probes_are_rejected(self):
        a = generate_scenarios("kingdoms", "heldout", per_family=1)[0].new_episode()
        self.assertNotIn(WAIT, [c.action_id for c in a.observe()])
        with self.assertRaises(ValueError):
            a.step(WAIT)
        chosen = a.control_action()
        a.step(chosen)
        with self.assertRaises(ValueError):
            a.step(chosen)
        self.assertEqual(a.actions, 1)
        a.step(STOP)
        self.assertEqual(a.metrics()["actions"], 1)


if __name__ == "__main__":
    unittest.main()
