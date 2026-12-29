"""Observe real BBK root choices without changing the worker wire protocol."""

import io
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import torch

import predictive_worker
import runner
from test_policy import decision


def wire(rows):
    return io.StringIO("".join(json.dumps(row) + "\n" for row in rows))


class WorkerTelemetry(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def serve(self, rows, *, live=False, sample_seed=None, enabled=True, variant="cnn-gnn"):
        args = SimpleNamespace(variant=variant, checkpoint=None, live=live, sample_seed=sample_seed)
        publisher = Mock()
        publisher.enabled.return_value = enabled
        replies = io.StringIO()
        with torch.random.fork_rng(devices=[]):
            torch.manual_seed(173)
            policy = runner.Policy(variant)
            with (
                patch.object(runner, "cloud_telemetry", publisher),
                patch.object(runner, "load_checkpoint", return_value=policy),
                patch.object(sys, "stdin", wire(rows)),
                patch.object(sys, "stdout", replies),
            ):
                runner.serve(args)
        return replies.getvalue(), publisher.board.call_args_list

    def test_sampling_preserves_exact_replies_and_records_only_legal_scores(self):
        rows = [decision(2 + i % 3, turn=i) for i in range(20)]
        control, silent = self.serve(rows, sample_seed=415, enabled=False)
        actual, calls = self.serve(rows, sample_seed=415)
        self.assertEqual(control, actual)
        self.assertEqual(silent, [])
        self.assertEqual(len(calls), len(rows))
        sampled_alternative = False
        for call, line in zip(calls, actual.splitlines(), strict=True):
            row, logits, selected = call.args
            self.assertEqual(len(logits), len(row["actions"]))
            self.assertEqual(selected, json.loads(line)["selected"])
            self.assertEqual(call.kwargs["basis"], "Exploration")
            self.assertEqual(call.kwargs["greedy"], logits.index(max(logits)))
            sampled_alternative |= selected != call.kwargs["greedy"]
        self.assertTrue(sampled_alternative)

    def test_live_publication_requires_a_matching_commit(self):
        first = dict(decision(2), revision=1)
        next_row = dict(decision(3), revision=2)
        commit = {"event": "commit", "game": 0, "revision": 2}
        reset = {"event": "reset", "game": 0}
        rows = [first, commit, reset, dict(commit, revision=1), next_row, commit, commit]
        actual, calls = self.serve(rows, live=True, variant=runner.COMBINED_VARIANT)
        control, _ = self.serve(rows, live=True, enabled=False, variant=runner.COMBINED_VARIANT)
        self.assertEqual(actual, control)
        self.assertEqual(len(calls), 1)
        row, logits, selected = calls[0].args
        self.assertEqual(row["actions"], [{"kind": "end_turn"}, {"kind": "move"}])
        self.assertEqual(row["observation"], {"board": {"mode": "control"}})
        self.assertEqual(selected, logits.index(max(logits)))
        self.assertEqual(selected, json.loads(actual.splitlines()[5])["selected"])

    def test_forced_and_singleton_actions_have_no_competition(self):
        row = decision(2)
        singleton = dict(row, actions=row["actions"][:1])
        for variant in ("cnn-gnn", runner.COMBINED_VARIANT):
            replies, calls = self.serve([singleton, dict(row, forced=True), row], variant=variant)
            self.assertEqual(len(calls), 1)
            self.assertEqual(calls[0].kwargs["basis"], "Neural")
            self.assertEqual(calls[0].args[-1], json.loads(replies.splitlines()[-1])["selected"])

    def test_real_publisher_projects_only_the_legal_pair(self):
        policy = runner.Policy("cnn-gnn")
        row = decision(2)
        publisher = runner.cloud_telemetry
        replies = io.StringIO()
        args = SimpleNamespace(variant="cnn-gnn", checkpoint=None, live=False, sample_seed=None)
        with (
            patch.object(publisher, "enabled", return_value=True),
            patch.object(publisher, "_emit") as emit,
            patch.object(runner, "load_checkpoint", return_value=policy),
            patch.object(sys, "stdin", wire([row])),
            patch.object(sys, "stdout", replies),
        ):
            runner.serve(args)
        emit.assert_called_once()
        mode, options, before, after, initial, winner, _ = emit.call_args.args
        self.assertEqual(mode, "Control")
        self.assertEqual(options[winner], ("EndTurn", "Move")[json.loads(replies.getvalue())["selected"]])
        self.assertEqual(set(options), {"EndTurn", "Move"})
        self.assertEqual((before, initial), (None, None))
        self.assertEqual(len(after), 2)
        self.assertGreaterEqual(*after)

    def test_pack_build_and_discovery_verify_the_bundled_publisher(self):
        import discovery_v2_moe as discovery
        import workstation_pack as pack

        def fake_fit(trainer, path, seed, *, fit_seed, encoder=None):
            path.write_bytes(b"fixture")
            return None, {"head": "hybrid" if encoder else "legacy"}

        with (
            tempfile.TemporaryDirectory() as directory,
            patch.object(pack, "fit", side_effect=fake_fit),
            patch.object(pack, "verify_encoder"),
            patch.object(pack, "smoke"),
        ):
            output = Path(directory)
            destination = output / discovery.PACK_RELATIVE
            (output / "imitated.pt").write_bytes(b"fixture")
            pack.build_pack(None, output, destination, "test-revision", seeds=(42,))
            _, _, info = discovery.verify_pack(output, "test-revision")
            publisher = destination / "cloud_telemetry.py"
            self.assertEqual(info["worker_sha256"][publisher.name], discovery.sha256(publisher))
            publisher.write_text("changed", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "telemetry digest mismatch"):
                discovery.verify_pack(output, "test-revision")

    def test_predictive_worker_records_the_reranked_root_once(self):
        root = decision(2)
        root["actions"][0].update(kind="move", cell={"x": 1, "y": 2})
        root["lookahead"] = [
            {"root_index": i, "request": decision(x), "productive": [1] if i else []}
            for i, x in enumerate((1, 3))
        ]
        policy = Mock(head="hybrid")
        scores = torch.tensor([[0.2, 0.1]])
        policy.side_effect = [(scores, None), (torch.zeros_like(scores), None),
                              (torch.tensor([[-2., 2.]]), None)]
        responses = io.StringIO()
        checkpoint = Path(runner.__file__).with_name("unused.pt")
        publisher = Mock()
        publisher.enabled.return_value = True
        with (
            patch.object(sys, "path", sys.path.copy()),
            patch.object(sys, "stdin", wire([root])),
            patch.object(sys, "stdout", responses),
            patch.object(runner, "load_checkpoint", return_value=policy),
            patch.object(runner, "configure_torch"),
            patch.object(predictive_worker, "cloud_telemetry", publisher),
        ):
            predictive_worker.serve(checkpoint, runner.COMBINED_VARIANT)
        reply = json.loads(responses.getvalue())
        self.assertEqual((reply["greedy"], reply["selected"], reply["evaluated_branches"]), (0, 1, 2))
        root.pop("lookahead")
        publisher.board.assert_called_once_with(root, scores[0].tolist(), 1, greedy=0, basis="Search")


if __name__ == "__main__":
    unittest.main()
