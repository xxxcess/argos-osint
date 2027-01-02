"""Offline invariants. No dataset or network access required."""
import unittest

from entity_panel import FEATURE_NAMES, SOURCES, evidence, record


class PairEvidence(unittest.TestCase):
    def test_excludes_class(self):
        fields = SOURCES["Fodors-Zagats"][2]
        base = "COL name VAL Cafe COL addr VAL Main COL city VAL DC COL type VAL cafe"
        self.assertEqual(record(base + " COL class VAL 1", fields),
                         record(base + " COL class VAL 2", fields))

    def test_missing_values(self):
        empty = ((), (), ())
        self.assertEqual(evidence(empty, empty), [0.0] * len(FEATURE_NAMES))

    def test_numeric_conflict_and_symmetry(self):
        a = (("model", "111"), ("same",), ())
        b = (("model", "222"), ("same",), ())
        x = evidence(a, b)
        self.assertEqual(x, evidence(b, a))
        self.assertEqual(x[FEATURE_NAMES.index("conflicting_digits")], 1.0)
        self.assertEqual(x[FEATURE_NAMES.index("exact_title")], 0.0)
        self.assertTrue(all(0.0 <= v <= 1.0 for v in x))
