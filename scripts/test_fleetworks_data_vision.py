"""Regression of the Workstation decision kernels and their evidence contracts."""
import json
from pathlib import Path
import subprocess
import unittest


class DataVisionTests(unittest.TestCase):
    def test_data_vision(self):
        repo = Path(__file__).resolve().parents[1]
        cmd = ["node", "tools/workstation-data-vision/benchmark.cjs"]
        report = json.loads(subprocess.check_output(cmd, cwd=repo, timeout=180))
        self.assertEqual(report["checks"], 16)
        self.assertEqual(report["penguins"]["n"], 342)
        self.assertEqual(len(report["penguins"]["rankings"]), 6)
        self.assertEqual(len(report["results"]), 38)
        for item in report["results"]:
            self.assertEqual(item["tp"] + item["fn"], 84)
            self.assertEqual(item["fp"] + item["tn"], 84)
            self.assertLessEqual(item["located"], item["tp"])
            self.assertGreater(item["peakProcessKiB"], 0)
            if item["method"] in {"spatialCheck", "emm", "temporalCheck"} and not item["stress"]:
                self.assertGreaterEqual(item["tp"], 75, item)
                self.assertLessEqual(item["fp"], 5, item)
            if item["method"] in {"igtd", "deepinsight"} and not item["stress"]:
                self.assertGreaterEqual(item["located"], 75, item)
            print("vision-panel", json.dumps(item, separators=(",", ":")))


if __name__ == "__main__":
    unittest.main()
