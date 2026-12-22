"""Contract tests for selective Venture workflow jobs, including cross-run provenance."""

import hashlib
import io
import json
import unittest
from unittest.mock import patch
import zipfile

import fleetworks_nightly_plan as plan

TARGET = "x86_64-unknown-linux-gnu"
KEYS = {p: str(i) * 64 for i, p in enumerate((*plan.PARTS, "venture"))}


def run(number=1):
    return {"id": 100 + number, "run_attempt": 1, "run_number": number,
            "repository": {"full_name": plan.REPO}, "head_repository": {"full_name": plan.REPO},
            "head_branch": "nightly", "event": "push", "workflow_id": 9, "path": plan.WORKFLOW,
            "head_sha": str(number) * 40, "status": "completed", "conclusion": "success"}


def select(prior=None, number=1, **changes):
    return plan.select(TARGET, plan.origin(run(number)), {**KEYS, **changes}, prior)


def artifact(part, owner):
    return {"id": 700, "name": plan.name(part, TARGET, plan.origin(owner)), "expired": False,
            "workflow_run": owner, "digest": "sha256:" + "1" * 64}


class Selection(unittest.TestCase):
    def test_first_run_then_no_op(self):
        base = select()
        self.assertEqual(base["products"], ["venture", "bbk", "vigil"])
        self.assertEqual(plan.output(base)["matrix"], ["bbk", "vigil", "embedded"])
        same = select(base, 2)
        self.assertFalse(plan.output(same)["changed"])
        self.assertEqual(same["builds"], [])
        self.assertEqual(same["sources"], base["sources"])

    def test_scoped_edits(self):
        for component, products, builds in [
            ("bbk", ["bbk"], ["bbk"]), ("vigil", ["vigil"], ["vigil"]),
            ("venture", ["venture"], []), ("embedded", ["venture"], ["embedded"]),
            ("assistant", ["venture"], ["assistant"]),
        ]:
            with self.subTest(component=component):
                result = select(select(), 2, **{component: "d" * 64})
                self.assertEqual(result["builds"], builds)
                self.assertEqual(result["products"], products)
                self.assertEqual(plan.output(result)["core"], products == ["venture"])
                self.assertEqual(plan.output(result)["assistant"], component == "assistant")

    def test_shared_engine_and_expired_input(self):
        base = select()
        base["sources"]["vigil"] = None
        app = select(base, 2, bbk="b" * 64)
        self.assertEqual(app["builds"], ["bbk"])
        both = select(base, 2, bbk="b" * 64, embedded="d" * 64)
        self.assertEqual(both["builds"], ["bbk", "vigil", "embedded"])
        self.assertEqual(both["products"], ["venture", "bbk"])

    def test_shared_baseline_is_all_or_none(self):
        with patch.object(plan, "baseline", return_value=run()) as baseline, \
                patch.object(plan, "previous", return_value=select()) as previous:
            self.assertEqual(set(plan.pin_baseline(5)), set(plan.TARGETS))
            baseline.assert_called_once_with(5)
            self.assertTrue(all(c.kwargs["pinned"] == run() for c in previous.call_args_list))
            previous.side_effect = [select(), None, select()]
            self.assertEqual(plan.pin_baseline(5), {})
            previous.side_effect = [select(), select(select(), 2, bbk="b" * 64), select()]
            with self.assertRaisesRegex(ValueError, "Inconsistent"):
                plan.pin_baseline(5)

    def test_metadata_is_shared_only_within_one_platform_snapshot(self):
        old, last = run(), run(2)
        indices, components = [], []
        for target in plan.TARGETS:
            for part in ("index", *plan.PARTS):
                owner = last if part == "index" else old
                row = artifact(part, owner)
                row["name"] = plan.name(part, target, plan.origin(owner))
                (indices if part == "index" else components).append(row)
        responses = {
            "runs/102/artifacts?per_page=100": {"artifacts": indices},
            "runs/101": old,
            "runs/101/artifacts?per_page=100": {"artifacts": components},
        }
        with patch.object(plan, "baseline", return_value=last), \
                patch.object(plan, "api", side_effect=lambda path: json.dumps(responses[path])) as fetch, \
                patch.object(plan, "read_index", side_effect=lambda *_: select(select(), 2)) as read:
            first = plan.pin_baseline(3)
            self.assertEqual(fetch.call_count, len(responses))
            self.assertEqual(read.call_count, len(plan.TARGETS))
            components[0]["expired"] = True
            second = plan.pin_baseline(3)
            self.assertEqual(fetch.call_count, 2 * len(responses))
            for i, target in enumerate(plan.TARGETS):
                self.assertEqual(first[target]["sources"]["bbk"], plan.origin(old))
                self.assertEqual(second[target]["sources"]["bbk"], plan.origin(old) if i else None)

    def test_preserve_original_release_when_bootstrap_replaces_an_expired_binary(self):
        prior = select(select(), 2, bbk="b" * 64)
        prior["sources"]["bbk"] = None
        next_run = select(prior, 3, bbk="b" * 64, venture="a" * 64)
        self.assertEqual(next_run["builds"], ["bbk"])
        self.assertEqual(next_run["sources"]["bbk"]["source"], run(3)["head_sha"])
        self.assertEqual(next_run["products"], ["venture"])
        self.assertEqual(next_run["revisions"], {"bbk": run(2)["head_sha"],
                                               "vigil": run(1)["head_sha"],
                                               "venture": run(3)["head_sha"]})

    def test_retry_uses_exact_component_attempts(self):
        plan_data = select()
        current = dict(plan.origin(run()), run_attempt=2)
        existing = {plan.name(p, TARGET, current if p == "embedded" else plan.origin(run()))
                    for p in plan.PARTS}
        with patch.object(plan, "artifacts", return_value=existing):
            rebound = plan.resolve_attempt(plan_data, current)
            self.assertEqual(rebound["producer"], current)
            self.assertEqual(rebound["sources"]["embedded"], current)
            self.assertEqual(rebound["sources"]["bbk"], plan.origin(run()))
            existing.clear()
            with self.assertRaisesRegex(ValueError, "Missing retried"):
                plan.resolve_attempt(plan_data, current)
            with self.assertRaisesRegex(ValueError, "producer"):
                plan.resolve_attempt(plan_data, dict(current, run_id="4444"))

    def test_bootstrap_only_keeps_existing_distribution_until_signed_updates(self):
        base = select()
        for part in ["bbk", "vigil", "embedded", "assistant", "venture"]:
            keys = {**KEYS, part: "b" * 64}
            result = plan.select(TARGET, plan.origin(run(2)), keys, base, bootstrap_only=True)
            self.assertEqual(result["products"], list(plan.PRODUCTS))
            self.assertEqual(result["builds"], [part] if part != "venture" else [])
            self.assertEqual(set(result["revisions"].values()), {run(2)["head_sha"]})
        unchanged = plan.select(TARGET, plan.origin(run(2)), KEYS, base, bootstrap_only=True)
        self.assertFalse(unchanged["products"])

    def test_trust_only_completed_earlier_pushes(self):
        self.assertTrue(plan.trusted(run(), 2))
        self.assertFalse(plan.trusted(run(), 1))
        for field, value in [("event", "pull_request"), ("head_branch", "main"),
                             ("head_repository", {"full_name": "elsewhere/fork"}),
                             ("conclusion", "failure"), ("status", "in_progress"),
                             ("path", "other.yml"), ("head_sha", "199ba2a")]:
            self.assertFalse(plan.trusted({**run(), field: value}, 2))

    def test_index_digest_and_identity(self):
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, "w") as index:
            index.writestr("index.json", json.dumps(select()))
        data = archive.getvalue()
        receipt = dict(artifact("index", run()), size_in_bytes=len(data),
                       digest="sha256:" + hashlib.sha256(data).hexdigest())
        with patch.object(plan, "api", return_value=data):
            self.assertEqual(plan.read_index(receipt, TARGET, run()), select())
            with self.assertRaisesRegex(ValueError, "identity"):
                plan.read_index(receipt, TARGET, run(2))
            with self.assertRaisesRegex(ValueError, "digest"):
                plan.read_index(dict(receipt, digest="sha256:" + "2" * 64), TARGET, run())

    def test_carried_source_revalidated_for_every_product(self):
        old, last = run(), run(2)
        rows = [artifact(p, old) for p in plan.PARTS]
        rows[0]["expired"] = True
        index = select(select(), 2)

        def api(path):
            if path.startswith("workflows/"):
                return json.dumps({"workflow_runs": [old, last, dict(run(3), event="pull_request")]})
            if path == "runs/101":
                return json.dumps(old)
            if path == "runs/101/artifacts?per_page=100":
                return json.dumps({"artifacts": rows})
            self.assertEqual(path, "runs/102/artifacts?per_page=100")
            return json.dumps({"artifacts": [artifact("index", last)]})

        with patch.object(plan, "api", api), patch.object(plan, "read_index", return_value=index):
            prior = plan.previous(TARGET, 4)
            self.assertIsNone(prior["sources"]["bbk"])
            self.assertEqual(prior["sources"]["embedded"], plan.origin(old))
            prior["sources"]["embedded"] = {**plan.origin(old), "run_attempt": 2}
            with self.assertRaisesRegex(ValueError, "attempt"):
                plan.previous(TARGET, 4)
            old["event"] = "pull_request"
            with self.assertRaisesRegex(ValueError, "Untrusted"):
                plan.previous(TARGET, 4)


if __name__ == "__main__":
    unittest.main()
