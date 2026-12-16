"""Public CLI, independent measurements, and cross-split checks."""
from collections import Counter
import csv
from hashlib import sha256
from io import BytesIO, StringIO
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from generate import emit
from scenarios import scenario
from truth import answer

CLI = Path(__file__).with_name("generate.py")


class ScenarioTests(unittest.TestCase):
    def test_repeated_context_columns_keep_v1_csv_bytes(self):
        # Freeze shuffled columns with multiple copies of the same context type.
        self.assertEqual(emit(scenario(19, rows=71, width=64))["sha256"],
                         "d94f672f00db43ea772925d4cf0b5f90723629f58484916274b10c73820903da")

    def test_signal_and_control_pairs(self):
        def facts(i):
            return emit(scenario(i, rows=80))["expected"]

        first, last = facts(1)["periods"]
        for group in ("G0", "G1"):
            self.assertNotEqual(first["groups"][group]["mean"], last["groups"][group]["mean"])
        first, last = facts(2)["periods"]
        self.assertGreater(last["mean"], first["mean"])
        for group in ("G0", "G1"):
            self.assertEqual(first["groups"][group]["mean"], last["groups"][group]["mean"])
        first, last = facts(3)["periods"]
        self.assertEqual(first, last)
        self.assertEqual(facts(4)["week_distance"], 2)
        self.assertEqual(facts(5)["periods"][1]["n"], 1)
        self.assertEqual(len(set(facts(6)["weekday_values"])), 7)
        self.assertGreater(facts(7)["maximum"], 1000)
        self.assertEqual(facts(8), {"G0": 0, "G1": 20})
        self.assertEqual(facts(9)["repeated_keys"], 40)
        self.assertGreater(facts(10)["repeated_pairs"], 0)
        self.assertGreater(facts(11)["conflicting_entities"], 0)
        self.assertEqual(facts(12), {"distinct_edges": 12, "partners": 3})
        self.assertEqual(facts(13), {"roots": 1, "edges": 79})
        self.assertEqual(facts(14)["disagreements"], 0)
        self.assertEqual(facts(15)["after_cutoff"], 80)
        self.assertEqual(facts(16)["disagreements"], 40)
        self.assertEqual(facts(17), {"slope": 3, "intercept": .25})
        self.assertEqual(len(set(facts(18)["means"].values())), 2)
        self.assertGreater(facts(19)["repeated_pairs"], 0)
        self.assertEqual(facts(19)["week_distance"], 1)

    def test_serialized_csv_matches_answer_across_families(self):
        saw_multiline = False
        for i in range(60):
            s = scenario(i, rows=71)
            stream = BytesIO()
            key = emit(s, stream)
            data = stream.getvalue()
            self.assertEqual(key["sha256"], sha256(data).hexdigest())
            reader = csv.reader(StringIO(data.decode(), newline=""))
            self.assertEqual(next(reader), s.columns)
            self.assertEqual(answer(s, reader), key["expected"])
            saw_multiline |= b"Recheck\nnext week" in data
        self.assertTrue(saw_multiline)

    def test_pair_support_and_ambiguous_fields(self):
        for i in [10, 11, 19, 119, 219]:
            s = scenario(i, rows=257)
            cols = {r: j for j, (r, _, _) in enumerate(s.fields)}
            pairs = Counter((row[cols["entity"]], row[cols["code"]]) for row in s.rows())
            repeated = sum(v >= 2 for v in pairs.values())
            if s.family == "conflict":
                self.assertEqual(repeated, 0)
            else:
                self.assertEqual(emit(s)["expected"]["repeated_pairs"], repeated)

    def test_boundaries_and_streaming(self):
        self.assertEqual(len(scenario(0).columns), 2)
        self.assertEqual(scenario(99999).size, 48000)
        self.assertEqual(len(scenario(99999).columns), 64)
        self.assertEqual(len(next(scenario(1, rows=2_304_166, width=200).rows())), 200)
        self.assertFalse(emit(scenario(17, rows=16, width=65))["studio_width"])
        for opts in (dict(index=-1), dict(index=100000), dict(index=2, rows=15),
                     dict(index=19, width=4), dict(index=2, width=257)):
            with self.assertRaises(ValueError):
                scenario(**opts)

    def test_materialized_splits_replay_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            def run(*args, ok=True):
                result = subprocess.run([sys.executable, "-B", str(CLI), *args],
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode == 0, ok, result.stderr)
            run("corpus", "--stop", "60", "--keep-csv", "--out", root / "all")
            run("corpus", "--stop", "60", "--workers", "1", "--split", "train",
                "--keep-csv", "--out", root / "train")
            self.assertFalse((root / "train/test.jsonl").exists())
            self.assertFalse((root / "train/inputs/calibration").exists())
            self.assertEqual((root / "train/train.jsonl").read_bytes(),
                             (root / "all/train.jsonl").read_bytes())
            domains = {}
            for split in ("train", "calibration", "test"):
                for line in (root / f"all/{split}.jsonl").read_text().splitlines():
                    key = json.loads(line)
                    self.assertEqual(domains.setdefault(key["domain"], split), split)
                    csv_path = root / "all/inputs" / key["file"]
                    self.assertEqual(sha256(csv_path.read_bytes()).hexdigest(), key["sha256"])
            run("one", "0", "--out", root / "solo")
            data = (root / "solo/data.csv").read_bytes()
            self.assertEqual(sha256(data).hexdigest(),
                             json.loads((root / "all/train.jsonl").read_text().splitlines()[0])["sha256"])
            run("one", "1", "--out", root / "solo", ok=False)
            self.assertEqual((root / "solo/data.csv").read_bytes(), data)
            run("corpus", "--stop", "0", "--out", root / "bad", ok=False)
            self.assertFalse((root / "bad").exists())


if __name__ == "__main__":
    unittest.main()
