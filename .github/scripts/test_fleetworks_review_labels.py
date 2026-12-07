"""Contracts for associating native review labels with trusted artifact records."""

from dataclasses import replace
from datetime import datetime, timezone
import unittest
from unittest.mock import patch

import fleetworks_review_labels as labels


HEAD = "a" * 40
PREVIOUS_HEAD = "b" * 40
REPOSITORY = "owner/fleetworks"
NOW = datetime(2026, 12, 7, tzinfo=timezone.utc)
REVIEW = labels.Review(118, 24, 4, 4, "review", HEAD)


def run(**overrides):
    return {
        "id": 10, "event": "pull_request", "run_attempt": 2,
        "head_sha": HEAD, "head_branch": REVIEW.branch, "head_repository": {"id": 4},
        "repository": {"id": 4}, "conclusion": "failure",
        "pull_requests": [{
            "number": REVIEW.number, "id": REVIEW.id,
            "head": {"ref": REVIEW.branch, "repo": {"id": 4}, "sha": HEAD},
            "base": {"ref": "nightly", "repo": {"id": 4}, "sha": PREVIOUS_HEAD},
        }],
        **overrides,
    }


def artifact(label, *, attempt=1, producer=None, **overrides):
    producer = producer or run()
    prefix, target = labels.PLATFORMS[label]
    if target:
        prefix += f"-{target}"
    return {
        "id": 500 + attempt, "name": f"{prefix}-{HEAD}-{producer['id']}.{attempt}",
        "digest": "sha256:" + "c" * 64, "size_in_bytes": 1024, "expired": False,
        "expires_at": "2026-12-21T00:00:00Z",
        "workflow_run": {
            "id": producer["id"], "head_sha": producer["head_sha"],
            "head_branch": producer["head_branch"], "head_repository_id": 4, "repository_id": 4,
        },
        **overrides,
    }


def upload(label, *, attempt=1, conclusion="success", upload_conclusion="success", depot=False):
    if label == "linux":
        step, name = tuple(labels.LINUX_UPLOADS.items())[int(depot)]
    else:
        step = labels.MAC_UPLOAD
        name = f"Mac app / {labels.PLATFORMS[label][1]} / Native app and real-view fixtures"
    return {
        "name": f"GSD Nightly: UI / {name}", "run_attempt": attempt, "conclusion": conclusion,
        "steps": [{"name": step, "conclusion": upload_conclusion}],
    }


class ReviewArtifactsTests(unittest.TestCase):
    def available(self, artifacts, jobs, *, producer=None):
        producer = producer or run()
        with (
            patch.object(labels, "review_runs", return_value=[producer]),
            patch.object(labels, "records", side_effect=[artifacts, jobs]),
        ):
            return labels.review_artifacts(REPOSITORY, REVIEW, NOW)

    def test_each_platform_uses_its_own_producer_attempt(self):
        linux = artifact("linux")
        intel = artifact("macos(Intel)")
        apple = artifact("macos(Apple)", attempt=2)
        self.assertEqual(self.available(
            [linux, intel, apple],
            [upload("linux", depot=True), upload("macos(Intel)"), upload("macos(Apple)")],
        ), {"linux": linux, "macos(Intel)": intel})
        self.assertEqual(self.available(
            [linux, intel, apple],
            [upload("linux", depot=True), upload("macos(Intel)"), upload("macos(Apple)", attempt=2)],
        ), {"linux": linux, "macos(Intel)": intel, "macos(Apple)": apple})

    def test_successful_upload_followed_by_linux_verification_failure_is_excluded(self):
        package = artifact("linux")
        self.assertEqual(self.available([package], [upload("linux", conclusion="failure")]), {})
        self.assertEqual(self.available([package], [upload("linux", upload_conclusion="skipped")]), {})
        self.assertEqual(self.available([package], [upload("linux")]), {"linux": package})

    def test_retained_previous_attempt_counts_when_retry_fails(self):
        previous = artifact("macos(Intel)")
        latest = artifact("macos(Intel)", attempt=2)
        self.assertEqual(self.available(
            [previous, latest], [upload("macos(Intel)"), upload("macos(Intel)", attempt=2, conclusion="failure")],
        ), {"macos(Intel)": previous})

    def test_rejects_stale_head_wrong_pr_and_non_review_events(self):
        wrong_pr = run()["pull_requests"][0] | {"id": 99}
        for producer in (
            run(head_sha=PREVIOUS_HEAD), run(pull_requests=[wrong_pr]), run(event="push"),
            run(head_repository={"id": 13}),
        ):
            with self.subTest(producer=producer):
                self.assertEqual(self.available([artifact("linux")], [upload("linux")], producer=producer), {})

    def test_rejects_expired_wrong_receipt_and_non_application_artifacts(self):
        primary = artifact("macos(Apple)")
        for rejected in (
            primary | {"expired": True},
            primary | {"expires_at": "2026-12-06T00:00:00Z"},
            primary | {"digest": None},
            primary | {"size_in_bytes": 0},
            primary | {"name": primary["name"].replace("App-debug", "Verification")},
            primary | {"name": primary["name"].replace(HEAD, PREVIOUS_HEAD)},
            primary | {"workflow_run": primary["workflow_run"] | {"id": 11}},
            artifact("linux", attempt=3),
        ):
            with self.subTest(rejected=rejected):
                self.assertIsNone(labels.platform_artifact(rejected, run(), REVIEW, NOW))

    def test_cross_branch_preview_requires_an_exact_successful_pr_pin(self):
        producer = run(
            event="workflow_dispatch", head_sha=PREVIOUS_HEAD, head_branch="launcher", pull_requests=[],
            display_title=labels.PREVIEW_TITLE.format(number=REVIEW.number),
        )
        package = artifact("macos(Apple)", attempt=2, producer=producer)
        linux = artifact("linux", attempt=2, producer=producer)
        producer_jobs = [upload("macos(Apple)", attempt=2), upload("linux", attempt=2)]
        self.assertEqual(self.available([package], producer_jobs, producer=producer), {})
        pin = {
            "name": "Verify the early Mac source", "run_attempt": 1,
            "steps": [{"name": labels.PREVIEW_PIN.format(number=REVIEW.number, head=HEAD), "conclusion": "success"}],
        }
        self.assertEqual(self.available([package, linux], [pin, *producer_jobs], producer=producer),
                         {"macos(Apple)": package})

    def test_same_branch_dispatch_uses_current_head_and_source_repository(self):
        producer = run(event="workflow_dispatch", pull_requests=[])
        package = artifact("macos(Apple)", producer=producer)
        self.assertEqual(self.available([package], [upload("macos(Apple)")], producer=producer),
                         {"macos(Apple)": package})


class SynchronizationTests(unittest.TestCase):
    def test_new_head_skips_a_queued_producer_from_an_older_head(self):
        with (
            patch.object(labels, "pull", return_value=(replace(REVIEW, head=PREVIOUS_HEAD), {"linux"})),
            patch.object(labels, "review_artifacts") as review_artifacts,
            patch.object(labels, "api") as api,
        ):
            self.assertEqual(labels.synchronize(REPOSITORY, REVIEW.number, HEAD, False), (None, {}))
        review_artifacts.assert_not_called()
        api.assert_not_called()

    def test_dry_run_reports_the_packages_without_mutating_labels(self):
        available = {"linux": artifact("linux")}
        with (
            patch.object(labels, "pull", return_value=(REVIEW, {"macos(Apple)"})),
            patch.object(labels, "review_artifacts", return_value=available),
            patch.object(labels, "api") as api,
        ):
            self.assertEqual(labels.synchronize(REPOSITORY, REVIEW.number, HEAD, True), (REVIEW, available))
        api.assert_not_called()

    def test_reconcile_adds_verified_labels_and_deletes_only_stale_managed_labels(self):
        available = {"macos(Apple)": artifact("macos(Apple)")}
        with (
            patch.object(labels, "pull", side_effect=[
                (REVIEW, {"macos(Intel)", "linux"}), (REVIEW, {"macos(Intel)", "linux"}),
                (REVIEW, {"macos(Apple)"}), (REVIEW, {"macos(Apple)"}),
            ]),
            patch.object(labels, "review_artifacts", return_value=available),
            patch.object(labels, "api") as api,
        ):
            self.assertEqual(labels.synchronize(REPOSITORY, REVIEW.number, HEAD, False), (REVIEW, available))
        self.assertEqual(api.call_count, 3)
        api.assert_any_call("repos/owner/fleetworks/issues/118/labels", method="POST",
                            fields=[("labels[]", "macos(Apple)")])
        api.assert_any_call("repos/owner/fleetworks/issues/118/labels/linux", method="DELETE")
        api.assert_any_call("repos/owner/fleetworks/issues/118/labels/macos%28Intel%29", method="DELETE")

    def test_rechecks_availability_when_an_upload_races_stale_label_removal(self):
        available = {"linux": artifact("linux")}
        with (
            patch.object(labels, "pull", side_effect=[
                (REVIEW, {"linux"}), (REVIEW, {"linux"}), (REVIEW, set()), (REVIEW, set()),
                (REVIEW, {"linux"}),
            ]),
            patch.object(labels, "review_artifacts", side_effect=[{}, available]),
            patch.object(labels, "api") as api,
        ):
            self.assertEqual(labels.synchronize(REPOSITORY, REVIEW.number, HEAD, False), (REVIEW, available))
        self.assertEqual(api.call_count, 2)
        api.assert_any_call("repos/owner/fleetworks/issues/118/labels/linux", method="DELETE")
        api.assert_any_call("repos/owner/fleetworks/issues/118/labels", method="POST", fields=[("labels[]", "linux")])


if __name__ == "__main__":
    unittest.main()
