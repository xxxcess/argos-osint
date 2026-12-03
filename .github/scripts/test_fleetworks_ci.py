"""Offline contracts for first-pass and second-pass verification routing."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import fleetworks_ci as ci

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import fleetworks_verify as planner
from depot_native_ci import WORKFLOW as DEPOT_NATIVE_WORKFLOW, render_workflow


class BuildProviderTests(unittest.TestCase):
    def test_github_owns_unset_and_explicit_github_routes(self):
        for provider in ("", "github"):
            for request in ("", "auto"):
                with self.subTest(provider=provider, request=request):
                    self.assertEqual(ci.build_providers(provider, request), ("buildx", "buildx"))

    def test_depot_restores_automatic_builds_and_manual_overrides_stay_scoped(self):
        self.assertEqual(ci.build_providers("depot", "auto"), ("depot", "depot"))
        self.assertEqual(ci.build_providers("github", "depot"), ("buildx", "depot"))
        self.assertEqual(ci.build_providers("depot", "buildx"), ("depot", "buildx"))

    def test_unknown_provider_and_manual_builder_are_errors(self):
        with self.assertRaisesRegex(ValueError, "FLEETWORKS_CI_PROVIDER"):
            ci.build_providers("unknown", "auto")
        with self.assertRaisesRegex(ValueError, "Image builder"):
            ci.build_providers("github", "unknown")


class DepotNativeWorkflowTests(unittest.TestCase):
    def test_release_and_pilot_keep_one_job_with_the_github_pack_source(self):
        source = (Path(__file__).resolve().parents[2] / DEPOT_NATIVE_WORKFLOW).read_text()
        head = "a" * 40
        pair = f"linux-native-pilot-v1-123-2-{head}"
        for phase, version in (("cold", ""), ("warm", ""), ("", "0.3.1")):
            with self.subTest(phase=phase, version=version):
                workflow = render_workflow(source, head, pair if phase else "", phase,
                                           release_version=version, pack_run_id="123", pack_run_attempt=2)
                self.assertEqual(workflow.count("\n  native_linux:\n"), 1)
                self.assertNotIn("\n  inbox_qa_pack:\n", workflow)
                self.assertNotIn("needs.inbox_qa_pack", workflow)
                self.assertNotIn("inputs.", workflow)
                self.assertIn("PACK_RUN_ID: ${{ fromJSON('\"123\"') || github.run_id }}", workflow)
                self.assertIn("PACK_RUN_ATTEMPT: ${{ fromJSON('\"2\"') || github.run_attempt }}", workflow)
                self.assertIn("github-token: ${{ secrets.GITHUB_TOKEN }}", workflow)
                self.assertIn("  actions: read\n", workflow)
                self.assertIn('--inbox-pack-archive "$pack/', workflow)
                self.assertIn('--inbox-pack-digests "$pack/digests.json"', workflow)


class MacOSPreviewTests(unittest.TestCase):
    def test_preview_keeps_exact_platforms_and_can_retry_each_runner(self):
        intel = {"target": "x86_64-apple-darwin", "runner": "macos-15-intel"}
        silicon = {"target": "aarch64-apple-darwin", "runner": "macos-15"}
        self.assertEqual(ci.macos_preview_matrix(""), [intel, silicon])
        self.assertEqual(ci.macos_preview_matrix("both"), [intel, silicon])
        self.assertEqual(ci.macos_preview_matrix(intel["target"]), [intel])
        self.assertEqual(ci.macos_preview_matrix(silicon["target"]), [silicon])
        self.assertEqual(ci.macos_preview_matrix("macos-26"), [{**silicon, "runner": "macos-26"}])
        with self.assertRaisesRegex(ValueError, "supported target"):
            ci.macos_preview_matrix("ubuntu-24.04-arm")

    def test_preview_pins_the_dispatched_branch_when_no_pr_is_given(self):
        head = "a" * 40
        with patch.object(ci, "github_json") as api:
            self.assertEqual(ci.macos_preview("owner/repo", "refs/heads/topic", "", head, head), head)
            api.assert_not_called()
        with self.assertRaisesRegex(ValueError, "candidate branch"):
            ci.macos_preview("owner/repo", "refs/heads/launcher", "", head, "b" * 40)

    def test_preview_accepts_current_nightly_pr_before_its_ci_has_run(self):
        head = "a" * 40
        pr = {"state": "open", "head": {"sha": head, "repo": {"full_name": "owner/repo"}},
              "base": {"ref": "nightly"}}
        with patch.object(ci, "github_json", return_value=pr) as api:
            self.assertEqual(ci.macos_preview("owner/repo", "refs/heads/launcher", "82", head, "b" * 40), head)
            api.assert_called_once_with("repos/owner/repo/pulls/82")

    def test_preview_accepts_the_pr_head_after_merge_and_supplements_still_require_open(self):
        head = "a" * 40
        pr = {
            "state": "closed", "merged": True, "merge_commit_sha": "c" * 40,
            "head": {"sha": head, "repo": {"full_name": "owner/repo"}},
            "base": {"ref": "nightly", "repo": {"full_name": "owner/repo"}, "sha": "d" * 40},
        }
        with patch.object(ci, "github_json", return_value=pr) as api:
            self.assertEqual(ci.macos_preview("owner/repo", "refs/heads/launcher", "82", head, "b" * 40), head)
            api.assert_called_once_with("repos/owner/repo/pulls/82")
            with self.assertRaisesRegex(ValueError, "open same-repository nightly PR"):
                ci.supplemental_base("owner/repo", "refs/heads/launcher", "82", head)

    def test_merged_preview_requires_confirmed_merge_and_matching_pr_identity(self):
        head = "a" * 40
        pr = {
            "state": "closed", "merged": True, "merge_commit_sha": "c" * 40,
            "head": {"sha": head, "repo": {"full_name": "owner/repo"}},
            "base": {"ref": "nightly", "repo": {"full_name": "owner/repo"}},
        }
        for change in (
            {"state": "unknown"},
            {"merged": False},
            {"merged": "true"},
            {"merge_commit_sha": None},
            {"merge_commit_sha": "0" * 40},
            {"merge_commit_sha": "truncated"},
            {"head": {**pr["head"], "sha": "b" * 40}},
            {"head": {**pr["head"], "repo": {"full_name": "fork/repo"}}},
            {"base": {**pr["base"], "ref": "main"}},
            {"base": {**pr["base"], "repo": {"full_name": "other/repo"}}},
        ):
            with self.subTest(change=change), patch.object(ci, "github_json", return_value={**pr, **change}):
                with self.assertRaisesRegex(ValueError, "current head"):
                    ci.macos_preview("owner/repo", "refs/heads/launcher", "82", head, "b" * 40)

    def test_preview_rejects_stale_forked_closed_and_non_nightly_prs(self):
        head = "a" * 40
        for state, current, repo, base in (
            ("open", "b" * 40, "owner/repo", "nightly"),
            ("open", head, "fork/repo", "nightly"),
            ("closed", head, "owner/repo", "nightly"),
            ("open", head, "owner/repo", "main"),
        ):
            pr = {"state": state, "head": {"sha": current, "repo": {"full_name": repo}},
                  "base": {"ref": base}}
            with self.subTest(pr=pr), patch.object(ci, "github_json", return_value=pr):
                with self.assertRaisesRegex(ValueError, "current head"):
                    ci.macos_preview("owner/repo", "refs/heads/launcher", "82", head, "b" * 40)


class SupplementalReviewTests(unittest.TestCase):
    def test_supplemental_source_requires_current_nightly_pr_and_base(self):
        head, base = "a" * 40, "b" * 40
        pr = {"state": "open", "head": {"sha": head, "repo": {"full_name": "owner/repo"}},
              "base": {"ref": "nightly", "sha": base}}
        with patch.object(ci, "github_json", return_value=pr) as api:
            self.assertEqual(ci.supplemental_base("owner/repo", "refs/heads/launcher", "82", head), base)
            api.assert_called_once_with("repos/owner/repo/pulls/82")
            with self.assertRaisesRegex(ValueError, "pull request number"):
                ci.supplemental_base("owner/repo", "refs/heads/launcher", "", head)
            pr["base"]["sha"] = "0" * 40
            with self.assertRaisesRegex(ValueError, "exact nightly base"):
                ci.supplemental_base("owner/repo", "refs/heads/launcher", "82", head)

    def test_amd64_supplement_uses_canonical_first_pass_matrix(self):
        head, base = "a" * 40, "b" * 40
        for paths in (["deploy/compose.yml"], ["services/api-host/src/inbox_qa_service.rs"]):
            with self.subTest(paths=paths), patch.object(planner, "git_paths", return_value=paths):
                scope = ci.compare(planner, base, head)
                expected = ci.verification("first", {"scope": scope})["review_image_matrix"]
                self.assertEqual(ci.amd64_review_images(planner, base, head), expected)
                self.assertEqual([entry["arch"] for entry in expected], ["amd64"])
        with patch.object(planner, "git_paths", return_value=["docs/index.md"]):
            with self.assertRaisesRegex(ValueError, "No first-pass Linux AMD64 image checks"):
                ci.amd64_review_images(planner, base, head)


class VerificationPassTests(unittest.TestCase):
    def scopes(self, *paths):
        with patch.object(planner, "git_paths", return_value=[*paths, ""]):
            return {"scope": ci.compare(planner, "a" * 40, "b" * 40)}

    def test_inbox_qa_uses_native_packages_and_stages_architectures(self):
        path = "tools/assistant-bert/src/main.rs"
        plan = self.scopes(path)
        self.assertTrue(ci.inbox_qa_path(path))
        self.assertEqual(plan["scope"]["scopes"], [])
        self.assertFalse(ci.inbox_qa_path("docs/wiki/code/assistant-chat-contract.md"))

        first = ci.verification("first", plan, inbox_qa=True)
        self.assertTrue(first["desktop_linux"])
        self.assertEqual([entry["target"] for entry in first["inbox_qa_packs"]],
                         ["x86_64-unknown-linux-gnu"])

        second = ci.verification("second", plan, inbox_qa=True)
        self.assertTrue(second["desktop_macos"])
        self.assertFalse(second["desktop_linux"])
        self.assertEqual([entry["target"] for entry in second["inbox_qa_packs"]],
                         ["x86_64-apple-darwin", "aarch64-apple-darwin"])
        self.assertFalse(second["web"])

    def test_workstation_benchmark_uses_existing_inbox_qa_lanes(self):
        for path in ("scripts/fleetworks_workstation_bench.py", "scripts/test_fleetworks_workstation_bench.py"):
            with self.subTest(path=path):
                self.assertTrue(ci.inbox_qa_path(path))
                plan = self.scopes(path)
                self.assertEqual(plan["scope"]["scopes"], [])
                first = ci.verification("first", plan, inbox_qa=True)
                self.assertTrue(first["desktop_linux"])
                self.assertFalse(first["server"])
                self.assertFalse(first["images"])
                self.assertEqual([entry["target"] for entry in first["inbox_qa_packs"]],
                                 ["x86_64-unknown-linux-gnu"])

    def test_inbox_qa_support_modules_trigger_inbox_qa_path(self):
        for path in (
            "crates/fleetworks-contracts/src/qa_calculation.rs",
            "crates/fleetworks-jobs/src/workstation_context.rs",
            "crates/argos-osint-core/src/nlp/conversation.rs",
        ):
            with self.subTest(path=path):
                self.assertTrue(ci.inbox_qa_path(path))

    def test_nightly_native_release_requires_only_its_embedded_packs_without_a_qa_diff(self):
        plan = self.scopes("apps/fleetworks-desktop/src/startup.rs")
        plan["inbox_qa"] = True
        selected = ci.verification("standard", plan)
        self.assertTrue(selected["inbox_qa"])
        self.assertEqual([entry["target"] for entry in selected["inbox_qa_packs"]], [
            "x86_64-unknown-linux-gnu", "x86_64-apple-darwin", "aarch64-apple-darwin",
        ])

    def test_native_implementation_and_artwork_use_only_native_linux_first(self):
        plan = self.scopes(
            "apps/fleetworks-desktop/src/startup.rs",
            "assets/brand/orbit/fleetworks-core-texture.rgba",
            "docs/design/matte-canvas/mockups/02-setup-gateway.png",
        )
        first = ci.verification("first", plan)
        self.assertTrue(first["desktop_linux"])
        self.assertFalse(first["core_native_linux"])
        self.assertFalse(first["desktop_macos"])
        self.assertFalse(first["server"])
        self.assertFalse(first["images"])
        self.assertFalse(first["web"])
        self.assertFalse(first["inbox_qa"])
        self.assertEqual([entry["target"] for entry in first["inbox_qa_packs"]],
                         ["x86_64-unknown-linux-gnu"])
        second = ci.verification("second", plan)
        self.assertTrue(second["desktop_macos"])
        self.assertFalse(second["inbox_qa"])
        self.assertEqual([entry["target"] for entry in second["inbox_qa_packs"]],
                         ["x86_64-apple-darwin", "aarch64-apple-darwin"])

    def test_backend_change_selects_linux_native_parity_and_scoped_checks(self):
        plan = self.scopes("crates/argos-osint-core/src/storage/setup_jobs.rs")
        first = ci.verification("first", plan)
        self.assertTrue(first["desktop_linux"])
        self.assertTrue(first["core_native_linux"])
        self.assertFalse(first["inbox_qa"])
        self.assertEqual([entry["target"] for entry in first["inbox_qa_packs"]],
                         ["x86_64-unknown-linux-gnu"])
        for selected in ("server", "storage", "queue", "images"):
            self.assertTrue(first[selected], selected)
        self.assertFalse(first["web"])
        self.assertEqual(first["backend_arch"], "amd64")
        self.assertEqual(first["image_matrix"][0]["targets"], "runtime")
        self.assertEqual(len(first["image_matrix"]), 1)
        self.assertTrue(first["review_images"])
        self.assertEqual(first["review_image_matrix"], [{**first["image_matrix"][0], "dev": False}])
        self.assertFalse(first["full"])
        second = ci.verification("second", plan)
        self.assertTrue(second["server"])
        self.assertFalse(second["core_native_linux"])
        self.assertFalse(second["desktop_macos"])

    def test_mixed_core_and_ui_paths_build_the_linux_package_once_in_ui(self):
        plan = self.scopes(
            "crates/argos-osint-core/src/storage/setup_jobs.rs",
            "apps/fleetworks-desktop/src/startup.rs",
            "packages/intel/src/views/bulletin/SearchResults.tsx",
        )
        first = ci.verification("first", plan)
        self.assertTrue(first["desktop_linux"])
        self.assertFalse(first["core_native_linux"])
        self.assertTrue(first["server"])
        self.assertFalse(first["web"])
        second = ci.verification("second", plan)
        self.assertFalse(second["desktop_linux"])
        self.assertTrue(second["desktop_macos"])
        self.assertTrue(second["server"])
        self.assertTrue(second["web"])

    def test_shared_rust_contracts_select_core_and_ui(self):
        plan = self.scopes("crates/fleetworks-contracts/src/lib.rs")
        first = ci.verification("first", plan)
        self.assertTrue(first["desktop_linux"])
        self.assertFalse(first["core_native_linux"])
        self.assertTrue(first["server"])
        self.assertTrue(first["storage"])
        self.assertTrue(ci.verification("second", plan)["desktop_macos"])

    def test_broker_selects_its_core_runtime_lanes(self):
        plan = self.scopes("crates/fleetworks-broker/src/lib.rs")
        self.assertEqual(plan["scope"]["scopes"], ["images", "queue", "server"])
        self.assertEqual(plan["scope"]["image_targets"], ["runtime"])

    def test_documentation_only_selects_neither_track(self):
        plan = self.scopes(
            "docs/wiki/code/ci.md",
            "docs/design/matte-canvas/mockup.png",
            "crates/fleetworks-broker/README.md",
        )
        for stage in ("first", "second", "standard"):
            with self.subTest(stage=stage):
                selection = ci.verification(stage, plan)
                for lane in ("core_native_linux", "server", "storage", "bert",
                             "desktop_linux", "desktop_macos", "web", "review_images"):
                    self.assertFalse(selection[lane], lane)

    def test_track_workflow_edits_select_only_their_own_checks(self):
        core = ci.verification("standard", self.scopes(".github/workflows/gsd-nightly-core.yml"))
        ui = ci.verification("standard", self.scopes(".github/workflows/gsd-nightly-ui.yml"))
        for lane in ("core_native_linux", "server", "storage", "bert"):
            self.assertTrue(core[lane], lane)
            self.assertFalse(ui[lane], lane)
        for lane in ("desktop_macos", "web"):
            self.assertFalse(core[lane], lane)
            self.assertTrue(ui[lane], lane)
        self.assertTrue(ui["desktop_linux"])
        self.assertFalse(core["review_images"])
        self.assertFalse(ui["review_images"])

    def test_workflow_only_pr_exercises_native_candidate_instead_of_all_services(self):
        first = ci.verification("first", self.scopes(".github/workflows/fleetworks.yml"))
        self.assertTrue(first["desktop_linux"])
        for skipped in ("desktop_macos", "server", "images", "storage", "compose", "web"):
            self.assertFalse(first[skipped], skipped)

    def test_web_only_first_pass_selects_no_unrelated_builds(self):
        plan = self.scopes("package.json", "packages/intel/src/views/bulletin/SearchResults.tsx")
        first = ci.verification("first", plan)
        for skipped in ("desktop_linux", "desktop_macos", "server", "compose", "images", "web"):
            self.assertFalse(first[skipped], skipped)
        self.assertEqual(first["image_matrix"], [])
        self.assertEqual(first["inbox_qa_packs"], [])
        self.assertFalse(first["review_images"])
        second = ci.verification("second", plan)
        self.assertTrue(second["web"])
        self.assertEqual(second["inbox_qa_packs"], [])
        self.assertEqual({entry["targets"] for entry in second["image_matrix"]}, {"web"})
        self.assertEqual({entry["targets"] for entry in second["review_image_matrix"]}, {"web"})

    def test_second_pass_defers_only_the_remaining_architectures_and_web(self):
        plan = self.scopes("Cargo.lock", "package.json")
        second = ci.verification("second", plan)
        self.assertTrue(second["desktop_macos"])
        self.assertFalse(second["desktop_linux"])
        self.assertTrue(second["web"])
        self.assertEqual(second["backend_arch"], "arm64")
        images = {entry["arch"]: entry for entry in second["image_matrix"]}
        self.assertEqual(images["amd64"]["targets"], "web")
        self.assertFalse(images["amd64"]["compose"])
        self.assertEqual(images["arm64"]["targets"], "runtime,search-index,web")

    def test_standard_verification_keeps_trusted_release_matrix(self):
        plan = self.scopes("Cargo.lock", "package.json")
        plan["publish"] = True
        plan["scope"]["full"] = True
        standard = ci.verification("standard", plan)
        self.assertTrue(standard["desktop_linux"])
        self.assertTrue(standard["desktop_macos"])
        self.assertTrue(standard["web"])
        self.assertTrue(standard["full"])
        self.assertEqual(standard["backend_arch"], "both")
        self.assertEqual(standard["image_targets"], "runtime,search-index,web")
        self.assertFalse(standard["review_images"])
        self.assertEqual(standard["review_image_matrix"], [])
        self.assertTrue(plan["publish"])
        self.assertEqual(plan["scope"]["image_arches"], ["amd64", "arm64"])

    def test_compose_only_checks_use_the_review_builder_on_each_pass(self):
        plan = self.scopes("deploy/compose.yml")
        first = ci.verification("first", plan)
        self.assertFalse(first["images"])
        self.assertEqual(first["image_targets"], "")
        self.assertTrue(first["review_images"])
        self.assertEqual(first["review_image_matrix"], [{
            "arch": "amd64", "runner": "ubuntu-24.04",
            "targets": "runtime,search-index,surrealdb", "compose": True, "dev": False,
        }])
        second = ci.verification("second", plan)
        self.assertEqual(second["review_image_matrix"], [{
            "arch": "arm64", "runner": "ubuntu-24.04-arm",
            "targets": "runtime,search-index,surrealdb,web", "compose": True, "dev": False,
        }])

    def test_compose_only_release_still_checks_both_loaded_images(self):
        plan = self.scopes("deploy/compose.yml")
        plan["publish"] = True
        standard = ci.verification("standard", plan)
        self.assertFalse(standard["images"])
        self.assertEqual(standard["image_targets"], "")
        self.assertTrue(standard["review_images"])
        review = standard["review_image_matrix"]
        self.assertEqual([entry["arch"] for entry in review], ["amd64", "arm64"])
        self.assertEqual({entry["targets"] for entry in review}, {"runtime,search-index,surrealdb,web"})
        self.assertTrue(all(entry["compose"] and not entry["dev"] for entry in review))

    def test_full_review_smokes_dev_only_for_amd64_when_selected(self):
        plan = self.scopes("deploy/compose.yml", "Cargo.lock")
        plan["scope"]["full"] = True
        standard = ci.verification("standard", plan)
        self.assertEqual(standard["image_targets"], "runtime,search-index")
        self.assertTrue(standard["review_images"])
        amd64, arm64 = standard["review_image_matrix"]
        self.assertEqual((amd64["arch"], amd64["targets"], amd64["dev"]), ("amd64", "runtime,search-index,web", True))
        self.assertEqual((arm64["arch"], arm64["targets"], arm64["dev"]), ("arm64", "runtime,search-index", False))

    def test_reviewer_pass_uses_real_three_dot_diff_and_ignores_empty_path(self):
        with tempfile.TemporaryDirectory() as directory:
            def git(*args):
                return subprocess.check_output(["git", *args], text=True, cwd=directory).strip()

            git("init", "--quiet")
            git("config", "user.name", "Fleetworks test")
            git("config", "user.email", "ci@example.invalid")
            git("commit", "--quiet", "--allow-empty", "-m", "base")
            base = git("rev-parse", "HEAD")
            path = "apps/fleetworks-desktop/src/startup.rs"
            record = Path(directory, path)
            record.parent.mkdir(parents=True)
            record.write_text("native fixture", encoding="utf-8")
            git("add", path)
            git("commit", "--quiet", "-m", "change native only")
            head = git("rev-parse", "HEAD")

            def paths(*args):
                return planner.git_paths(*args, cwd=directory)

            with patch.object(ci, "path_selection", wraps=ci.path_selection) as select:
                trusted = SimpleNamespace(
                    git_paths=paths, path_scopes=planner.path_scopes, images_for=planner.images_for,
                )
                result = ci.compare(trusted, base, head)
            self.assertEqual(result["scopes"], ["desktop", "local_backend"])
            self.assertEqual(result["image_targets"], [])
            self.assertEqual(select.call_args_list[-1].args[1], "")


class SecondPassPromotionTests(unittest.TestCase):
    def setUp(self):
        self.repository = "example/fleetworks"
        self.branch = "refs/heads/feature"
        self.head = "a" * 40
        self.base = "b" * 40
        self.pr = {
            "state": "open",
            "head": {"repo": {"full_name": self.repository}, "sha": self.head, "ref": "feature"},
            "base": {"ref": "nightly", "sha": self.base},
        }

    def promotion(self, runs, *, revision=None):
        with patch.object(ci, "github_json", side_effect=[self.pr, {"workflow_runs": runs}]):
            return ci.promote(
                self.repository, self.branch, "7", self.head, revision or self.head, "", "auto",
            )

    def first_run(self, *, number=7, base=None, conclusion="success"):
        return {
            "id": 42,
            "conclusion": conclusion,
            "pull_requests": [{"number": number, "base": {"sha": base or self.base}}],
        }

    def test_exact_open_pr_and_successful_first_pass_allow_promotion(self):
        self.assertEqual(self.promotion([self.first_run()]), (self.base, "nightly", 42))

    def test_stale_branch_head_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "exact branch head"):
            self.promotion([self.first_run()], revision="c" * 40)

    def test_other_pr_or_changed_base_do_not_allow_promotion(self):
        with self.assertRaisesRegex(ValueError, "first pass must succeed"):
            self.promotion([self.first_run(number=8), self.first_run(base="c" * 40)])

    def test_latest_first_pass_failure_cannot_fall_back_to_older_green_run(self):
        with self.assertRaisesRegex(ValueError, "first pass must succeed"):
            self.promotion([self.first_run(conclusion="failure"), self.first_run()])

    def test_closed_pull_request_cannot_be_promoted(self):
        self.pr["state"] = "closed"
        with self.assertRaisesRegex(ValueError, "open same-repository PR branch"):
            self.promotion([self.first_run()])


if __name__ == "__main__":
    unittest.main()
