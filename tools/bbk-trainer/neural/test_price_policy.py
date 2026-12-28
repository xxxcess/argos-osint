import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from price_stop import BUDGETS, Policy, Public
from price_run import persist, stop, train, public


def path():
    return [
        dict(
            pct=p,
            capacity=100,
            hits=min(p, 40),
            goal=40,
            errors=0,
            targets_read=p,
            cpu_ns=p * 10000,
            obs_bytes=8 * p,
            payload=b"x" * 100,
        )
        for p in BUDGETS
    ]


class PriceTests(unittest.TestCase):
    def setUp(self):
        self.seq = path()
        self.model = Policy.fit(
            "table",
            [([public(x) for x in self.seq], [x["hits"] / 40 for x in self.seq])],
        )

    def test_prefix_only(self):
        def causal():
            yield self.seq[0]
            raise AssertionError("future read")

        self.assertEqual(stop(causal(), "learned", self.model, 1000)[0], 0)

    def test_prices(self):
        results = [
            stop(self.seq, "learned", self.model, v)[0] for v in (0, 0.2, 1, 3, 10)
        ]
        self.assertEqual(results, sorted(results, reverse=True))
        self.assertGreater(results[0], results[-1])
        with self.assertRaises(ValueError):
            self.model.choose([public(self.seq[0])], -1)
        with self.assertRaises(ValueError):
            self.model.bid([public(self.seq[1])])

    def test_price_components(self):
        row = public(self.seq[0])
        base = self.model.cost(row)
        from dataclasses import replace

        for k in ["cpu_ns", "obs_bytes", "retained"]:
            self.assertGreater(
                self.model.cost(replace(row, **{k: getattr(row, k) * 2})), base
            )
        self.assertEqual(
            self.model.dump(), Policy(**json.loads(self.model.dump())).dump()
        )

    def test_exclude_both_seattle_variants(self):
        paths = {
            (d, "real", 0, "protected"): self.seq
            for d in ["seattle_proxy", "seattle_blind", "weekly_co2"]
        }
        _, seen = train(paths, "seattle_proxy")
        self.assertEqual(seen, ["weekly_co2"])

    def test_alarm_observability(self):
        row = self.seq[0]
        self.assertEqual(public(row), public(dict(row, hits=0, errors=1, goal=999)))

    def test_retained_bytes(self):
        with TemporaryDirectory() as d:
            dest = Path(d) / "snap"
            for size in [18000, 184]:
                _, _, logical, blocks = persist(dest, b"1" * size)
                self.assertEqual(logical, size)
                self.assertEqual(dest.stat().st_size, size)
