"""Offline contracts for first-pass and second-pass verification routing."""

import re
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

    def test_nightly_defaults_to_depot_for_linux_compute_and_images(self):
        self.assertEqual(ci.review_providers("first", True, False, "depot", "auto"),
                         ("depot", "depot", "depot"))
        self.assertEqual(ci.review_providers("second", True, False, "", "auto"),
                         ("buildx", "depot", "depot"))

    def test_review_passes_and_image_builders_override_independently(self):
        variables = {
            "first_provider": "depot", "first_builder": "buildx",
            "second_provider": "github", "second_builder": "depot",
        }
        self.assertEqual(ci.review_providers("first", True, False, "", "auto", **variables),
                         ("buildx", "buildx", "depot"))
        self.assertEqual(ci.review_providers("second", True, False, "", "auto", **variables),
                         ("buildx", "depot", "github"))
        self.assertEqual(ci.review_providers("second", True, False, "", "buildx", **variables),
                         ("buildx", "buildx", "github"))

    def test_standard_and_non_nightly_follow_the_repository_provider(self):
        for stage, nightly, fork in (("standard", True, False), ("second", False, False)):
            with self.subTest(stage=stage, nightly=nightly, fork=fork):
                self.assertEqual(ci.review_providers(stage, nightly, fork, "depot", "auto"),
                                 ("depot", "depot", "depot"))
        self.assertEqual(ci.review_providers("first", True, True, "depot", "auto"),
                         ("depot", "depot", "github"))

    def test_invalid_pass_configuration_names_the_failed_variable(self):
        with self.assertRaisesRegex(ValueError, "FLEETWORKS_FIRST_PASS_PROVIDER"):
            ci.review_providers("first", True, False, "", "auto", first_provider="other")
        with self.assertRaisesRegex(ValueError, "FLEETWORKS_SECOND_PASS_IMAGE_BUILDER"):
            ci.review_providers("second", True, False, "", "", second_builder="other")


class MacOSPreviewTests(unittest.TestCase):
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


def success(name):
    return {"name": name, "status": "completed", "conclusion": "success"}


def package_job(target, *, upload="success"):
    package = success(f"GSD Nightly: UI / Mac app / {target} / Native app and real-view fixtures")
    step = success("Retain the verified debug app for pull-request review")
    package["steps"] = [dict(step, conclusion=upload)]
    return package


class FirstPassMacEvidenceTests(unittest.TestCase):
    def test_both_verified_packages_on_the_promoted_run_allow_reuse(self):
        jobs = [package_job(target) for target in ci.MACOS_RUNNERS]
        self.assertTrue(ci.macos_verified(jobs, 42, qa_required=False))

    def test_affected_inbox_requires_offline_smoke_on_both_architectures(self):
        jobs = [package_job(target) for target in ci.MACOS_RUNNERS]
        smoke_jobs = [
            success(f"Inbox QA Embedded / {target} / Packaged Embedded inference offline")
            for target in ci.MACOS_RUNNERS
        ]
        self.assertFalse(ci.macos_verified(jobs + smoke_jobs[:1], 42, qa_required=True))
        self.assertTrue(ci.macos_verified(jobs + smoke_jobs, 42, qa_required=True))

    def test_old_or_incomplete_first_pass_keeps_mac_builds_in_the_second_pass(self):
        intel = package_job("x86_64-apple-darwin")
        cases = (
            [],
            [intel],
            [intel, package_job("aarch64-apple-darwin", upload="skipped")],
            [intel, dict(package_job("aarch64-apple-darwin"), conclusion="skipped")],
        )
        for jobs in cases:
            with self.subTest(jobs=jobs):
                self.assertFalse(ci.macos_verified(jobs, 42, qa_required=False))

    def test_failed_or_cancelled_early_mac_checks_fail_reuse(self):
        package = package_job("aarch64-apple-darwin")
        pack = success(
            "GSD Nightly: UI / Mac app / x86_64-apple-darwin / Verified Assistant pack / Native macOS CPU worker"
        )
        smoke = success("Inbox QA Embedded / x86_64-apple-darwin / Packaged Embedded inference offline")
        for job, conclusion in ((package, "failure"), (pack, "cancelled"), (smoke, "timed_out")):
            with self.subTest(job=job["name"]), self.assertRaisesRegex(ValueError, "Early Mac verification failed"):
                ci.macos_verified([dict(job, conclusion=conclusion)], 42, qa_required=True)

    def test_duplicate_exact_package_evidence_is_rejected(self):
        package = package_job("aarch64-apple-darwin")
        with self.assertRaisesRegex(ValueError, "ambiguous Mac verification evidence"):
            ci.macos_verified([package, package], 42, qa_required=False)


class NativeBuildSchedulingTests(unittest.TestCase):
    def job(self, workflow, job_id):
        directory = Path(__file__).resolve().parents[1] / "workflows"
        jobs = (directory / workflow).read_text().partition("\njobs:\n")[2]
        body = re.search(rf"(?ms)^  {job_id}:\n(.*?)(?=^  [\w-]+:\n|\Z)", jobs)
        self.assertIsNotNone(body, f"{workflow} has no {job_id} job")
        return body[1]

    def test_review_classification_keeps_dispatch_and_push_ancestors_successful(self):
        stack = self.job("fleetworks.yml", "stack")
        self.assertNotRegex(stack, r"(?m)^    if:")
        self.assertIn('"$GITHUB_EVENT_NAME" != pull_request', stack)
        self.assertIn("echo 'target=standard'", stack)
        self.assertIn("echo 'target=stacked'", stack)
        self.assertIn("needs.stack.outputs.target != ''", self.job("fleetworks.yml", "scope"))

    def test_stacked_dispatch_is_separate_from_pr_code_and_requires_green_gate(self):
        stack = self.job("fleetworks.yml", "stack")
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", stack)
        self.assertIn('-f state=all', stack)
        self.assertIn('grep -Fxq "$BASE_SHA"', stack)
        dispatch = self.job("fleetworks.yml", "dispatch_stacked")
        self.assertIn("needs.required.result == 'success'", dispatch)
        self.assertIn("needs.stack.outputs.target == 'stacked'", dispatch)
        self.assertIn("github.event.pull_request.draft == false", dispatch)
        self.assertNotIn("actions/checkout", dispatch)
        self.assertIn(".base.sha == env.BASE_SHA", dispatch)
        self.assertIn(".head.sha == env.HEAD_SHA", dispatch)
        self.assertIn("inputs[stage]=second", dispatch)
        self.assertIn("inputs[head]=$HEAD_SHA", dispatch)
        self.assertIn("needs.reuse_macos.result == 'skipped' && inputs.stage != 'second'",
                      self.job("fleetworks.yml", "gsd_ui_macos"))

    def test_selected_platform_builds_can_start_together_after_scope(self):
        for job_id in ("gsd_core", "gsd_ui"):
            with self.subTest(job=job_id):
                job = self.job("fleetworks.yml", job_id)
                self.assertRegex(job, r"(?m)^    needs: scope$")
                self.assertEqual(set(re.findall(r"\bneeds\.(\w+)\.", job)), {"scope"})
        mac = self.job("fleetworks.yml", "gsd_ui_macos")
        self.assertIn("needs: [scope, reuse_macos]", mac)
        self.assertIn("needs.scope.result == 'success'", mac)
        self.assertIn("needs.scope.outputs.desktop_macos == 'true'", mac)
        self.assertIn("expected-head: ${{ needs.scope.outputs.head }}", mac)
        for job_id in ("desktop", "desktop_linux", "web", "web_depot"):
            with self.subTest(ui_job=job_id):
                self.assertNotRegex(self.job("gsd-nightly-ui.yml", job_id), r"(?m)^    needs:")

    def test_selected_mac_review_packaging_reuses_host_graph_and_always_retains_bundle(self):
        job = self.job("fleetworks-native.yml", "package")
        self.assertIn('--target host --profile debug', job)
        self.assertIn("timeout-minutes: 180", job)
        self.assertIn('MACOS_CARGO_TIMEOUT_SECONDS: "10800"', job)
        self.assertEqual(job.count('--cargo-timeout-seconds "$MACOS_CARGO_TIMEOUT_SECONDS"'), 2)
        self.assertIn(
            "name: Retain the verified debug app for pull-request review\n"
            "        if: inputs.release-version == ''",
            job,
        )

    def test_scope_passes_same_repository_nightly_and_promotion_evidence_to_policy(self):
        scope = self.job("fleetworks.yml", "scope")
        early = scope.split("EARLY_MACOS:", 1)[1].split("INBOX_QA_ELIGIBLE:", 1)[0]
        self.assertNotIn("base.ref", early)
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", early)
        for job in ("reuse_macos", "macos_checks"):
            self.assertNotIn("promotion_base_ref", self.job("fleetworks.yml", job))
        self.assertRegex(scope, r"EARLY_MACOS: >-\s+\$\{\{ github.event_name == 'pull_request' &&")
        self.assertIn("github.event.pull_request.base.ref == 'nightly' &&", scope)
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", scope)
        self.assertIn("first_run_id: ${{ steps.promotion.outputs.first_run_id }}", scope)
        self.assertNotIn("FIRST_PASS_MACOS_VERIFIED", scope)
        reuse = self.job("fleetworks.yml", "reuse_macos")
        self.assertRegex(reuse, r"(?m)^    needs: scope$")
        self.assertIn("FIRST_RUN_ID: ${{ needs.scope.outputs.first_run_id }}", reuse)
        self.assertIn("MACOS_QA_REQUIRED: ${{ needs.scope.outputs.inbox_qa }}", reuse)
        self.assertIn('reuse-macos --output "$GITHUB_OUTPUT"', reuse)

    def test_mac_artifacts_still_gate_packaged_qa_and_required_checks(self):
        mac_qa = self.job("fleetworks.yml", "inbox_qa_embedded_macos")
        self.assertIn("needs: [scope, gsd_ui_macos]", mac_qa)
        linux_qa = self.job("fleetworks.yml", "inbox_qa_embedded_linux")
        self.assertIn("needs: [scope, gsd_ui]", linux_qa)
        source = self.job("fleetworks.yml", "source_checks")
        self.assertIn("inbox_qa_embedded_linux", source)
        self.assertNotRegex(source, r"\b(reuse_macos|gsd_ui_macos|inbox_qa_embedded_macos)\b")
        required = self.job("fleetworks.yml", "required")
        self.assertIn("'Fleetworks required'", required)
        self.assertRegex(required, r"(?m)^    needs: source_checks$")
        self.assertIn("name: Require first-pass checks at ${{ github.event.pull_request.base.sha }}", required)
        mac_checks = self.job("fleetworks.yml", "macos_checks")
        self.assertIn("needs: [scope, reuse_macos, gsd_ui_macos, inbox_qa_embedded_macos]", mac_checks)
        prepublish = self.job("fleetworks.yml", "prepublish")
        self.assertRegex(prepublish, r"(?m)^    needs: \[[^\n]*\bsource_checks, macos_checks\b")
        self.assertIn('test "$SOURCE_RESULT" = success', prepublish)
        self.assertIn('test "$MAC_RESULT" = success', prepublish)
        publish = self.job("fleetworks.yml", "publish")
        self.assertRegex(publish, r"(?m)^    needs: \[[^\n]*\bprepublish\b")
        self.assertIn("needs.prepublish.result == 'success'", publish)


class DepotNativeWorkflowTests(unittest.TestCase):
    def test_native_linux_uses_the_pack_from_its_selected_provider(self):
        test = NativeBuildSchedulingTests()
        workflow = "fleetworks-native-linux-route.yml"
        depot_pack = test.job(workflow, "depot_pack")
        self.assertIn("inputs.provider == 'depot'", depot_pack)
        self.assertIn("lane: pack", depot_pack)
        depot = test.job(workflow, "depot")
        self.assertIn("needs: depot_pack", depot)
        self.assertIn("lane: native", depot)
        self.assertIn("release-version: ${{ inputs.release-version }}", depot)
        github = test.job(workflow, "github")
        self.assertIn("needs: inbox_qa_pack", github)
        broker = test.job("fleetworks-depot-review.yml", "verify")
        self.assertIn("needs: prepare", broker)
        self.assertNotIn("native_pack", broker)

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
                profile = "release" if version else "debug"
                self.assertIn(f"""Build, verify and package Linux native (${{{{ fromJSON('"{profile}"') }}}})""", workflow)
                self.assertIn("    timeout-minutes: 90\n", workflow)
                self.assertIn("PACK_RUN_ID: ${{ fromJSON('\"123\"') || github.run_id }}", workflow)
                self.assertIn("PACK_RUN_ATTEMPT: ${{ fromJSON('\"2\"') || github.run_attempt }}", workflow)
                self.assertIn("github-token: ${{ secrets.GITHUB_TOKEN }}", workflow)
                self.assertIn("  actions: read\n", workflow)
                self.assertIn('--inbox-pack-archive "$pack/', workflow)
                self.assertIn('--inbox-pack-digests "$pack/digests.json"', workflow)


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
        self.assertFalse(first["desktop_macos"])
        self.assertTrue(first["inbox_qa"])

        second = ci.verification("second", plan, inbox_qa=True)
        self.assertTrue(second["desktop_macos"])
        self.assertFalse(second["desktop_linux"])
        self.assertTrue(second["inbox_qa"])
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
                self.assertTrue(first["inbox_qa"])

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
        self.assertTrue(selected["desktop_linux"])
        self.assertTrue(selected["desktop_macos"])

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
        second = ci.verification("second", plan)
        self.assertTrue(second["desktop_macos"])
        self.assertFalse(second["inbox_qa"])

    def test_backend_change_selects_linux_native_parity_and_scoped_checks(self):
        plan = self.scopes("crates/argos-osint-core/src/storage/setup_jobs.rs")
        first = ci.verification("first", plan)
        self.assertTrue(first["desktop_linux"])
        self.assertTrue(first["core_native_linux"])
        self.assertFalse(first["inbox_qa"])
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

    def test_same_repository_mac_packages_and_selected_inbox_checks_run_on_first_pass(self):
        plan = self.scopes("Cargo.lock", "package.json")
        first = ci.verification("first", plan, inbox_qa=True, early_macos=True)
        self.assertTrue(first["desktop_linux"])
        self.assertTrue(first["desktop_macos"])
        self.assertTrue(first["inbox_qa"])
        self.assertFalse(first["web"])
        second = ci.verification("second", plan, inbox_qa=True)
        self.assertFalse(second["desktop_linux"])
        self.assertTrue(second["desktop_macos"])
        self.assertTrue(second["inbox_qa"])
        self.assertTrue(second["server"])
        self.assertTrue(second["web"])

    def test_web_only_first_pass_selects_no_unrelated_builds(self):
        plan = self.scopes("package.json", "packages/intel/src/views/bulletin/SearchResults.tsx")
        first = ci.verification("first", plan, early_macos=True)
        for skipped in ("desktop_linux", "desktop_macos", "server", "compose", "images", "web"):
            self.assertFalse(first[skipped], skipped)
        self.assertEqual(first["image_matrix"], [])
        self.assertFalse(first["inbox_qa"])
        self.assertFalse(first["review_images"])
        second = ci.verification("second", plan)
        self.assertTrue(second["web"])
        self.assertFalse(second["inbox_qa"])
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

    def test_intel_web_dispatch_checks_only_the_app_and_its_image(self):
        scopes, images = planner.component_plan("intel-web", planner.ALL_SCOPES, planner.ALL_IMAGES)
        scope = {
            "components": "intel-web", "scopes": scopes, "image_targets": images,
            "full": False, "base": "", "head": "a" * 40,
        }
        with patch.object(ci.Path, "is_file", return_value=True):
            inbox_qa = ci.inbox_qa_affected(scope)
        standard = ci.verification("standard", {"scope": scope, "publish": False}, inbox_qa=inbox_qa)
        self.assertEqual({name for name in planner.ALL_SCOPES if standard[name]}, {"web", "images"})
        self.assertFalse(standard["desktop_linux"])
        self.assertFalse(standard["desktop_macos"])
        self.assertFalse(standard["inbox_qa"])
        self.assertEqual(standard["image_targets"], "web")
        self.assertEqual(
            {(entry["arch"], entry["targets"], entry["compose"], entry["dev"])
             for entry in standard["review_image_matrix"]},
            {("amd64", "web", False, False), ("arm64", "web", False, False)},
        )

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


class SecondPassBindingTests(unittest.TestCase):
    def setUp(self):
        self.repository = "example/fleetworks"
        self.branch = "refs/heads/feature"
        self.head = "a" * 40
        self.base = "b" * 40
        self.pr = {
            "state": "open",
            "draft": False,
            "head": {"repo": {"full_name": self.repository}, "sha": self.head, "ref": "feature"},
            "base": {"repo": {"full_name": self.repository}, "ref": "nightly", "sha": self.base},
        }
        self.gate = success("Fleetworks required")
        self.gate["steps"] = [success(f"Require first-pass checks at {self.base}")]

    def promotion(self, runs, *, jobs=None, revision=None):
        job_pages = [{"jobs": [self.gate] if jobs is None else jobs}]
        with patch.object(ci, "github_json", side_effect=[self.pr, [{"workflow_runs": runs}], job_pages]):
            return ci.promote(
                self.repository, self.branch, "7", self.head, revision or self.head, "", "auto",
            )

    def first_run(self, *, number=7, base=None, **updates):
        run = {
            "id": 42,
            "event": "pull_request",
            "head_sha": self.head,
            "status": "completed",
            "conclusion": "success",
            "run_attempt": 1,
            "pull_requests": [{
                "number": number,
                "head": {"sha": "c" * 40},
                "base": {"sha": base or self.base},
            }],
        }
        return dict(run, **updates)

    def reuse(self, *responses):
        with patch.object(ci, "github_json", side_effect=responses), patch.object(ci.time, "sleep"):
            return ci.reuse_macos(self.repository, self.branch, "7", self.head, self.base, "42", False)

    def listed_run(self, run, *, pr=None):
        return [self.pr if pr is None else pr, [{"workflow_runs": [run]}]]

    def test_exact_successful_gate_allows_promotion_while_macos_is_pending_or_failed(self):
        for status, conclusion in (("queued", None), ("in_progress", None), ("completed", "failure")):
            with self.subTest(status=status):
                run = self.first_run(status=status, conclusion=conclusion)
                self.assertEqual(self.promotion([run]), (self.base, "nightly", 42))

    def test_stack_requires_eligible_parent_at_exact_same_repository_base(self):
        self.pr["base"]["ref"] = "codex/parent"
        parent = dict(self.pr["base"])
        with patch.object(ci, "github_json", side_effect=[
            self.pr, [{"state": "open", "head": parent}], [{"workflow_runs": [self.first_run()]}], [{"jobs": [self.gate]}],
        ]) as api:
            self.assertEqual(ci.promote(self.repository, self.branch, "7", self.head, self.head, "", "auto"),
                             (self.base, "codex/parent", 42))
            self.assertIn("state=all", api.call_args_list[1].args)
        for parents in ([], [{"state": "closed", "head": parent, "merged_at": None}],
                        [{"state": "open", "head": dict(parent, sha="d" * 40)}],
                        [{"state": "open", "head": dict(parent, repo=None)}], [{"state": "open", "head": dict(parent, ref="other")}]):
            with self.subTest(parents=parents), patch.object(ci, "github_json", side_effect=[self.pr, parents]):
                with self.assertRaisesRegex(ValueError, "open or merged parent"):
                    ci.review_base(self.repository, self.branch, "7", self.head)

    def test_stale_branch_head_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "exact branch head"):
            self.promotion([self.first_run()], revision="c" * 40)

    def test_other_pr_or_changed_base_do_not_allow_promotion(self):
        with self.assertRaisesRegex(ValueError, "No first-pass run matches"):
            self.promotion([self.first_run(number=8), self.first_run(base="c" * 40)])

    def test_other_head_or_manual_run_does_not_allow_promotion(self):
        with self.assertRaisesRegex(ValueError, "No first-pass run matches"):
            self.promotion([self.first_run(head_sha="c" * 40), self.first_run(event="workflow_dispatch")])

    def test_latest_first_pass_needs_one_completed_successful_required_gate(self):
        for jobs in ([], [self.gate, self.gate], [dict(self.gate, status="in_progress", conclusion=None)],
                     [dict(self.gate, conclusion="failure")], [dict(self.gate, conclusion="skipped")]):
            with self.subTest(jobs=jobs), self.assertRaisesRegex(ValueError, "successful Fleetworks required"):
                self.promotion([self.first_run(), self.first_run(id=41)], jobs=jobs)

    def test_current_pr_metadata_cannot_replace_an_exact_base_witness(self):
        step = self.gate["steps"][0]
        old_step = success(f"Require first-pass checks at {'d' * 40}")
        for steps in ([], [old_step], [step, step], [dict(step, conclusion="skipped")]):
            with self.subTest(steps=steps), self.assertRaisesRegex(ValueError, "does not certify"):
                self.promotion([self.first_run()], jobs=[dict(self.gate, steps=steps)])

    def test_closed_draft_and_fork_pull_requests_cannot_be_promoted(self):
        original = self.pr
        fork = dict(original["head"], repo={"full_name": "other/fleetworks"})
        for pr in (dict(original, state="closed"), dict(original, draft=True), dict(original, head=fork)):
            self.pr = pr
            with self.subTest(pr=pr), self.assertRaisesRegex(ValueError, "open non-draft same-repository PR branch"):
                self.promotion([self.first_run()])

    def test_mac_reuse_revalidates_parent_before_and_after_reading_packages(self):
        self.pr["base"]["ref"] = "codex/parent"
        parents = [{"state": "closed", "merged_at": "2026-12-15T10:17:47Z", "head": self.pr["base"]}]
        complete = self.first_run()
        bound = [self.pr, parents, [{"workflow_runs": [complete]}]]
        jobs = [{"jobs": [self.gate] + [package_job(target) for target in ci.MACOS_RUNNERS]}]
        self.assertTrue(self.reuse(*bound, jobs, *bound))
        with self.assertRaisesRegex(ValueError, "open or merged parent"):
            self.reuse(*bound, jobs, self.pr, [])

    def test_reuse_waits_for_exact_first_run_and_accepts_paginated_mac_evidence(self):
        pending = self.first_run(status="in_progress", conclusion=None)
        complete = self.first_run(run_attempt=2)
        jobs = [{"jobs": [self.gate]}, {"jobs": [package_job(target) for target in ci.MACOS_RUNNERS]}]
        self.assertTrue(self.reuse(*self.listed_run(pending), complete, jobs, *self.listed_run(complete)))

    def test_successful_legacy_first_run_without_mac_evidence_allows_fallback(self):
        complete = self.first_run()
        self.assertFalse(self.reuse(*self.listed_run(complete), [{"jobs": [self.gate]}], *self.listed_run(complete)))

    def test_legacy_first_run_without_base_proof_does_not_allow_fallback(self):
        complete = self.first_run()
        jobs = [{"jobs": [success("Fleetworks required")]}]
        with self.assertRaisesRegex(ValueError, "does not certify"):
            self.reuse(*self.listed_run(complete), jobs, *self.listed_run(complete))

    def test_failed_or_cancelled_first_run_blocks_mac_fallback(self):
        for conclusion in ("failure", "cancelled"):
            complete = self.first_run(conclusion=conclusion)
            with self.subTest(conclusion=conclusion), self.assertRaisesRegex(ValueError, "did not succeed"):
                self.reuse(*self.listed_run(complete), [{"jobs": [self.gate]}], *self.listed_run(complete))

    def test_reuse_rechecks_current_base_and_latest_attempt_before_accepting(self):
        complete = self.first_run()
        jobs = [{"jobs": [self.gate] + [package_job(target) for target in ci.MACOS_RUNNERS]}]
        rebased = dict(self.pr, base=dict(self.pr["base"], sha="c" * 40))
        with self.assertRaisesRegex(ValueError, "current PR base differs"):
            self.reuse(*self.listed_run(complete), jobs, rebased)
        with self.assertRaisesRegex(ValueError, "no longer the latest"):
            self.reuse(*self.listed_run(complete), jobs, *self.listed_run(self.first_run(id=43)))
        with self.assertRaisesRegex(ValueError, "changed while its Mac results"):
            self.reuse(*self.listed_run(complete), jobs, *self.listed_run(self.first_run(run_attempt=2)))

    def test_pending_first_run_wait_is_bounded(self):
        pending = self.first_run(status="queued", conclusion=None)
        with patch.object(ci, "MACOS_REUSE_SECONDS", 0), self.assertRaisesRegex(ValueError, "Timed out"):
            self.reuse(*self.listed_run(pending))

    def test_reuse_retries_reads_of_the_same_pending_run_with_a_bounded_budget(self):
        pending = self.first_run(status="in_progress", conclusion=None)
        complete = self.first_run()
        failed_read = subprocess.CalledProcessError(1, ["gh", "api"])
        self.assertFalse(self.reuse(*self.listed_run(pending), failed_read, complete,
                                    [{"jobs": [self.gate]}], *self.listed_run(complete)))
        with self.assertRaises(subprocess.CalledProcessError):
            self.reuse(*self.listed_run(pending), failed_read, failed_read, failed_read)


if __name__ == "__main__":
    unittest.main()
