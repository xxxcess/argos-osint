"""Offline recognition tests. Run in this directory with the trainer dependencies."""
import datetime as dt
import json
from pathlib import Path
import unittest
from unittest.mock import patch

import numpy as np

import entity_panel
import panel
import streams
import train


class StreamTests(unittest.TestCase):
    def test_disjoint_manifest(self):
        manifest = json.loads(Path(__file__).with_name("sources.json").read_text())
        files = {key: [s + ".csv" for s in src] for key, src in streams.PARTITIONS.items()}
        self.assertEqual(set(files), {"train", "tune", "test"})
        for src, (split, shards, _) in entity_panel.SOURCES.items():
            files[split].extend(f"er-{src}-{s}.txt" for s in shards)
        names = [name for values in files.values() for name in values]
        self.assertCountEqual(names, list(manifest))
        self.assertEqual(len({manifest[n]["sha256"] for n in names}), len(names))

    def test_latest_calendar_weeks_only(self):
        sunday, monday = "2023-12-31", "2024-01-01"
        self.assertEqual(streams.week(monday), streams.week(sunday) + 1)
        rows = [(monday, "a", 10), (sunday, "b", 2),
                (monday, "b", 11), (sunday, "a", 4)] * 2
        # A full comparison can still be sensitive to dropping one day.
        self.assertEqual(streams.week_audit(*zip(*rows)), (True, True, False))
        rows.insert(0, ("2024-01-15", "", 3))
        self.assertEqual(streams.week_audit(*zip(*rows)), (False, False, False))

    def test_distinguish_mix_recurrence_and_stability(self):
        days = ["2024-01-01", "2024-01-02", "2024-01-08", "2024-01-09"] * 2
        amounts = [1, 1, 2, 2] * 2
        self.assertEqual(streams.week_audit(days, list("aabbccdd"), amounts), (True, False, True))
        recurring = list("aaaabbbb")
        self.assertEqual(streams.week_audit(days, recurring, amounts), (True, True, True))
        amounts[2] = -100
        self.assertEqual(streams.week_audit(days, recurring, amounts), (True, True, False))

    def test_chronological_split_coverage(self):
        dates = list(range(40))
        labels = ["a", "b"] * 20
        self.assertTrue(streams.label_audit(dates, labels))
        for cut in (24, 32):
            tied = dates.copy()
            tied[cut] = tied[cut - 1]
            self.assertFalse(streams.label_audit(tied, labels))
        self.assertFalse(streams.label_audit(dates, labels[:32] + ["a"] * 7 + ["b"]))

    def test_future_changes_outcome_without_changing_features(self):
        dates = [str(dt.date(2026, 1, 1) + dt.timedelta(days=i)) for i in range(40)]
        labels = ["a", "b"] * 20

        def utility(values):
            window = ("sample", "0", dates, [], values, labels)
            with patch.object(streams, "windows", return_value=[window]), \
                    patch.object(entity_panel, "examples", return_value=[]):
                return next(r for r in panel.cases(None, "train") if r[0] == "utility")

        good = utility([0, 1] * 20)
        self.assertTrue(good[4])
        for cut in (24, 32):
            values = [0, 1] * 20
            values[cut:cut + 8] = [1, 0] * 4
            bad = utility(values)
            self.assertFalse(bad[4])
            self.assertEqual(good[3], bad[3])

    def test_plateau_retains_best_per_task(self):
        rows = (None, None, np.array([[-1.], [1.]]), np.array([False, True]))
        tune = dict.fromkeys(train.LEARNED, rows)
        fitting = {task: i for i, task in enumerate(train.LEARNED)}

        def model(task_index, step):
            # The final improvement is on step 5. Later proposals regress.
            winner = [0, 1, 5][task_index]
            return dict(round=step, weights=[1. if step == winner else -1.],
                        interactions=False, threshold=0., bias=0.)

        with patch.object(train, "student", side_effect=model):
            heads, steps = train.optimize(fitting, tune)
        self.assertEqual([heads[t]["round"] for t in train.LEARNED], [0, 1, 5])
        self.assertEqual([step["below_one_point"] for step in steps[-3:]], [0, 1, 2])
        self.assertEqual(steps[-1]["best_macro"], 1.)
        self.assertEqual(len(steps), 8)
