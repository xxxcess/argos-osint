"""Offline contracts for scoped PR and release verification routing."""

import re
import subprocess
import sys
import tempfile
import textwrap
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
        self.assertEqual(ci.review_providers("review", True, False, "depot", "auto"),
                         ("depot", "depot", "depot"))
        self.assertEqual(ci.review_providers("review", True, False, "", "auto"),
                         ("buildx", "depot", "depot"))

    def test_review_provider_and_image_builder_override_independently(self):
        self.assertEqual(ci.review_providers("review", True, False, "", "auto", "depot", "buildx"),
                         ("buildx", "buildx", "depot"))
        self.assertEqual(ci.review_providers("review", True, False, "", "auto", "github", "depot"),
                         ("buildx", "depot", "github"))
        self.assertEqual(ci.review_providers("review", True, False, "", "buildx", "github", "depot"),
                         ("buildx", "buildx", "github"))

    def test_standard_and_non_nightly_follow_the_repository_provider(self):
        for stage, nightly, fork in (("standard", True, False), ("review", False, False)):
            with self.subTest(stage=stage, nightly=nightly, fork=fork):
                self.assertEqual(ci.review_providers(stage, nightly, fork, "depot", "auto"),
                                 ("depot", "depot", "depot"))
        self.assertEqual(ci.review_providers("review", True, True, "depot", "auto"),
                         ("depot", "depot", "github"))

    def test_invalid_review_configuration_names_the_failed_variable(self):
        with self.assertRaisesRegex(ValueError, "FLEETWORKS_REVIEW_PROVIDER"):
            ci.review_providers("review", True, False, "", "auto", review_provider="other")
        with self.assertRaisesRegex(ValueError, "FLEETWORKS_REVIEW_IMAGE_BUILDER"):
            ci.review_providers("review", True, False, "", "", review_builder="other")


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


class NativeBuildSchedulingTests(unittest.TestCase):
    def job(self, workflow, job_id):
        directory = Path(__file__).resolve().parents[1] / "workflows"
        jobs = (directory / workflow).read_text().partition("\njobs:\n")[2]
        body = re.search(rf"(?ms)^  {job_id}:\n(.*?)(?=^  [\w-]+:\n|\Z)", jobs)
        self.assertIsNotNone(body, f"{workflow} has no {job_id} job")
        return body[1]

    def test_review_upload_wraps_the_existing_archive_without_recompressing(self):
        job = self.job("ui-visual-review.yml", "review")
        upload = job.split("- name: Retain selected visual-reference archive", 1)[1].split("- name:", 1)[0]
        self.assertIn("compression-level: 0", upload)
        self.assertIn("if-no-files-found: error", upload)
        self.assertIn("path: ${{ runner.temp }}/Fleetworks-ui-review-${{ inputs.head }}.zip", upload)
        self.assertIn('gh release upload "$RELEASE_TAG" "$RUNNER_TEMP/Fleetworks-ui-review-$REVIEW_HEAD.zip"', job)

    def test_scoped_x86_reserves_the_csv_smoke_window_after_backend_checks(self):
        job = self.job("embedded.yml", "embedded")
        budget = job.split("    steps:", 1)[0]
        self.assertIn("matrix.platform.os == 'ubuntu-24.04-arm' && !inputs.scoped && 150 ||", budget)
        self.assertIn("matrix.platform.os == 'ubuntu-24.04' && !inputs.scoped &&", budget)
        self.assertIn("""!contains(fromJSON('["smoke","benchmark-1gib"]'), inputs.csv-import-profile) && 120 ||""", budget)
        self.assertIn("matrix.platform.os == 'ubuntu-24.04' && inputs.scoped && 105 || 90", budget)
        self.assertIn("Verify affected embedded backend\n        timeout-minutes: 90", job)
        smoke = job.split("- name: Verify CSV import and report timings")[1]
        self.assertIn("inputs.scoped && runner.os == 'Linux' && runner.arch == 'X64'", smoke)
        self.assertIn("inputs.csv-import-profile) && 85 || 12", smoke)

    def test_review_classification_keeps_dispatch_and_push_ancestors_successful(self):
        stack = self.job("fleetworks.yml", "scope")
        self.assertIn("(github.event.action != 'edited' || github.event.changes.base.ref.from)", stack)
        self.assertNotIn("needs: stack", stack)
        self.assertIn('"$GITHUB_EVENT_NAME" != pull_request', stack)
        self.assertIn("echo 'target=standard'", stack)
        self.assertIn("echo 'target=stacked'", stack)
        self.assertLess(stack.index("id: parent"), stack.index("uses: actions/checkout"))
        for step in stack.split("      - ")[2:]:
            if "uses: actions/" in step or "id: plan" in step or "id: verification" in step:
                self.assertIn("if: steps.parent.outputs.target == 'standard' || steps.parent.outputs.target == 'stacked'", step)

    def test_review_target_shell_handles_parent_lookup_and_errors(self):
        scope = self.job("fleetworks.yml", "scope")
        script = textwrap.dedent(scope.split("id: parent", 1)[1].split("run: |", 1)[1].split("      - uses:", 1)[0])
        for event, base, same_repo, parent, expected in (
            ("push", "", "false", "error", "standard"),
            ("workflow_dispatch", "", "false", "error", "standard"),
            ("pull_request", "nightly", "false", "error", "standard"),
            ("pull_request", "feature", "true", "abc", "stacked"),
            ("pull_request", "feature", "true", "abc123", "unsupported"),
            ("pull_request", "feature", "false", "error", "unsupported"),
            ("pull_request", "feature", "true", "error", None),
        ):
            with self.subTest(event=event, base=base, parent=parent), tempfile.TemporaryDirectory() as tmp:
                output = Path(tmp) / "output"
                result = subprocess.run(
                    ["bash", "-c", 'gh() { [[ "$PARENT" != error ]] || return 1; echo "$PARENT"; }\n' + script],
                    env={"GITHUB_EVENT_NAME": event, "GITHUB_REF": "refs/heads/dev",
                         "GITHUB_BASE_REF": base, "SAME_REPO": same_repo,
                         "BASE_SHA": "abc", "PARENT": parent, "GITHUB_REPOSITORY": "org/repo",
                         "GITHUB_REPOSITORY_OWNER": "org", "RUNNER_TEMP": tmp, "GITHUB_OUTPUT": str(output)},
                    check=False,
                )
                if expected is None:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(output.exists())
                else:
                    self.assertEqual(result.returncode, 0)
                    self.assertEqual(output.read_text().strip(), f"target={expected}")

    def test_latest_nightly_replaces_older_push_and_rejects_stale_checkout(self):
        workflow = (Path(__file__).resolve().parents[1] / "workflows/fleetworks.yml").read_text()
        concurrency = workflow.split("\nconcurrency:", 1)[1].split("\nenv:", 1)[0]
        self.assertIn("github.event.pull_request.number || github.ref", concurrency)
        self.assertIn("github.event_name != 'push' ||", concurrency)
        self.assertIn("(github.ref == 'refs/heads/nightly' && github.run_attempt == 1)", concurrency)
        scope = self.job("fleetworks.yml", "scope")
        script = textwrap.dedent(scope.split("id: parent", 1)[1].split("run: |", 1)[1].split("      - uses:", 1)[0])
        for tip in ("a" * 40, "b" * 40, "", "error"):
            with self.subTest(tip=tip), tempfile.TemporaryDirectory() as tmp:
                output = Path(tmp) / "output"
                result = subprocess.run(
                    ["bash", "-c", 'gh() { [[ "$TIP" != error ]] || return 1; echo "$TIP"; }\n' + script],
                    env={"GITHUB_EVENT_NAME": "push", "GITHUB_REF": "refs/heads/nightly",
                         "GITHUB_REPOSITORY": "org/repo", "FLEETWORKS_HEAD": "a" * 40,
                         "GITHUB_OUTPUT": str(output), "TIP": tip}, capture_output=True,
                )
                self.assertEqual(result.returncode == 0, tip == "a" * 40)
                self.assertEqual(output.exists(), tip == "a" * 40)

    def test_metadata_edit_neither_replaces_active_review_nor_reports_required_check(self):
        workflow = (Path(__file__).resolve().parents[1] / "workflows" / "fleetworks.yml").read_text()
        self.assertIn("types: [opened, synchronize, reopened, ready_for_review, edited]", workflow)
        self.assertRegex(
            workflow,
            r"github\.event\.action == 'edited' && !github\.event\.changes\.base\.ref\.from &&\s+"
            r"format\('fleetworks-metadata-edit-\{0\}', github\.run_id\)",
        )
        required = self.job("fleetworks.yml", "source_checks")
        self.assertRegex(
            required,
            r"\(github\.event\.action != 'edited' \|\| github\.event\.changes\.base\.ref\.from\) &&\s+"
            r"'Fleetworks required'",
        )

    def test_required_gate_executes_result_validation_without_another_runner(self):
        job = self.job("fleetworks.yml", "source_checks")
        script = textwrap.dedent(job.split("Require success for every selected scope", 1)[1].split("run: |", 1)[1])
        env = {key: "false" for key in re.findall(r"^          (\w+_SELECTED):", job, re.M)}
        env.update({key: "skipped" for key in re.findall(r"^          (\w+_RESULT):", job, re.M)})
        env.update(FLEETWORKS_HEAD="abc", SCOPE_RESULT="success", REVIEW_IMAGES_AFFECTED="false",
                   REVIEW_IMAGE_SKIP_REASON="", SERVER_SELECTED="true", SERVER_RESULT="success",
                   STORAGE_SELECTED="true", EMBEDDED_RESULT="success", WEB_SELECTED="true", WEB_RESULT="success")
        with tempfile.TemporaryDirectory() as tmp:
            env["GITHUB_STEP_SUMMARY"] = str(Path(tmp) / "summary")
            def run(**changes):
                return subprocess.run(["bash", "-c", script], env={**env, **changes},
                                      capture_output=True, text=True, check=False)
            for native in ("CORE_LINUX", "UI_LINUX", "BERT", "PRODUCTS"):
                selected = {native + "_SELECTED": "true"}
                for result in ("success", "failure", "cancelled", "skipped", ""):
                    with self.subTest(lane=native, result=result):
                        actual = run(**selected, **{native + "_RESULT": result})
                        self.assertEqual(actual.returncode == 0, result == "success")
            good = run()
            self.assertEqual(good.returncode, 0, good.stderr + good.stdout)
            for lane in ("SCOPE_RESULT", "SERVER_RESULT", "EMBEDDED_RESULT", "WEB_RESULT"):
                for bad in ("failure", "cancelled", "skipped", ""):
                    with self.subTest(lane=lane, bad=bad):
                        self.assertNotEqual(run(**{lane: bad}).returncode, 0)
            self.assertNotEqual(run(SERVER_SELECTED="false", SERVER_RESULT="skipped").returncode, 0)
            self.assertNotEqual(run(REVIEW_IMAGES_AFFECTED="true").returncode, 0)

    def test_cache_writes_and_superseded_reviews(self):
        workflows = Path(__file__).resolve().parents[1] / "workflows"
        for name in ("embedded", "gsd-nightly-core", "bbk-neural", "dataset-scenarios",
                     "bbk-curriculum", "bbk-policy"):
            text = (workflows / f"{name}.yml").read_text()
            caches = text.split("uses: Swatinem/rust-cache@")[1:]
            self.assertTrue(caches, name)
            for block in caches:
                settings = block.split("\n      - ", 1)[0]
                if name in ("embedded", "gsd-nightly-core"):
                    self.assertIn("save-if: ${{ github.event_name == 'push' }}", settings)
                else:
                    direct = """github.event_name != 'pull_request' || contains(fromJSON('["nightly","dev","main"]'), github.base_ref)"""
                    if name == "bbk-curriculum":
                        direct = f"matrix.suite == 'classic-control' && ({direct})"
                    self.assertIn("save-if: ${{ " + direct + " }}", settings)
        neural = (workflows / "bbk-neural.yml").read_text()
        self.assertIn("cancel-in-progress: ${{ github.event_name == 'pull_request' }}", neural)

    def test_stacked_pr_checks_parent_without_dispatch(self):
        stack = self.job("fleetworks.yml", "scope")
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", stack)
        self.assertIn('-f state=all', stack)
        self.assertIn('grep -Fxq "$BASE_SHA"', stack)
        workflow = (Path(__file__).resolve().parents[1] / "workflows" / "fleetworks.yml").read_text()
        self.assertNotIn("dispatch_stacked:", workflow)
        self.assertNotIn("inputs.stage == 'second'", workflow)
        self.assertIn("github.event_name == 'pull_request' && 'review'", workflow)

    def test_review_keeps_scoped_csv_and_full_arm_embedded_in_parallel(self):
        for job_id in ("embedded", "embedded_depot"):
            with self.subTest(job=job_id):
                job = self.job("fleetworks.yml", job_id)
                self.assertIn("include: ${{ fromJson(needs.scope.outputs.backend_matrix) }}", job)
                self.assertIn("fail-fast: false", job)
                self.assertIn("arch: ${{ matrix.arch }}", job)
                self.assertIn("scoped: ${{ github.event_name == 'pull_request' && matrix.arch == 'amd64' }}", job)
        # Calls for the two architectures must not displace one another.
        embedded = Path(__file__).resolve().parents[1] / "workflows/embedded.yml"
        self.assertRegex(embedded.read_text(), r"(?m)^  group: embedded-.*inputs.arch")

    def test_selected_platform_builds_can_start_together_after_scope(self):
        for job_id in ("core_linux", "ui_linux", "embedded", "server", "bert", "embedded_depot", "server_depot", "bert_depot", "web", "web_depot"):
            with self.subTest(job=job_id):
                job = self.job("fleetworks.yml", job_id)
                self.assertRegex(job, r"(?m)^    needs: scope$")
                track = "UI" if job_id in ("ui_linux", "web", "web_depot") else "Core"
                self.assertIn(f'name: "GSD Nightly: {track}', job)
                self.assertEqual(set(re.findall(r"\bneeds\.(\w+)\.", job)), {"scope"})
        mac = self.job("fleetworks.yml", "gsd_ui_macos")
        self.assertIn("needs: scope", mac)
        self.assertIn("github.event_name != 'pull_request'", mac)
        self.assertIn("needs.scope.outputs.desktop_macos == 'true'", mac)
        self.assertIn("expected-head: ${{ needs.scope.outputs.head }}", mac)
        gate = self.job("fleetworks.yml", "source_checks")
        for lane in ("server", "embedded", "bert", "web"):
            self.assertIn(f"{lane.upper()}_RESULT: ${{{{ needs.scope.outputs.review_runner == 'depot' && "
                          f"needs.{lane}_depot.result || needs.{lane}.result }}}}", gate)
        for lane in ("core_linux", "ui_linux"):
            self.assertIn(f"{lane.upper()}_RESULT: ${{{{ needs.{lane}.result }}}}", gate)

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

    def test_scope_passes_same_repository_nightly_to_policy(self):
        scope = self.job("fleetworks.yml", "scope")
        self.assertNotIn("EARLY_MACOS", scope)
        self.assertIn("github.event.pull_request.base.ref == 'nightly' &&", scope)
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", scope)
        self.assertNotIn("steps.promotion", scope)
        self.assertIn("REVIEW_PROVIDER:", scope)
        self.assertIn("REVIEW_IMAGE_BUILDER:", scope)

    def test_mac_artifacts_still_gate_packaged_qa_and_required_checks(self):
        mac_qa = self.job("fleetworks.yml", "inbox_qa_embedded_macos")
        self.assertIn("needs: [scope, gsd_ui_macos]", mac_qa)
        linux_qa = self.job("fleetworks.yml", "inbox_qa_embedded_linux")
        self.assertIn("needs: [scope, core_linux, ui_linux]", linux_qa)
        source = self.job("fleetworks.yml", "source_checks")
        self.assertIn("inbox_qa_embedded_linux", source)
        self.assertNotRegex(source, r"\b(reuse_macos|gsd_ui_macos|inbox_qa_embedded_macos)\b")
        required = self.job("fleetworks.yml", "source_checks")
        self.assertIn("'Fleetworks required'", required)
        self.assertIn("needs: [scope, core_linux, ui_linux, embedded, server, bert, embedded_depot, server_depot, bert_depot, web, web_depot, images_buildx, images_depot, native_embedded_image, inbox_qa_embedded_linux, product_previews]", required)
        self.assertIn("needs.scope.outputs.target != 'unsupported'", required)
        self.assertIn('if [[ "$SCOPE_RESULT" != success ]]', required)
        self.assertIn("true:success|false:skipped", required)
        self.assertIn('exit "$failed"', required)
        self.assertIn("name: Require scoped checks at ${{ github.event.pull_request.base.sha }}", required)
        mac_checks = self.job("fleetworks.yml", "macos_checks")
        self.assertIn("needs: [scope, gsd_ui_macos, inbox_qa_embedded_macos]", mac_checks)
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


class VerificationSelectionTests(unittest.TestCase):
    def scopes(self, *paths):
        with patch.object(planner, "git_paths", return_value=[*paths, ""]):
            return {"scope": ci.compare(planner, "a" * 40, "b" * 40)}

    def test_inbox_qa_packaged_smoke_waits_for_native_builds(self):
        path = "tools/assistant-bert/src/main.rs"
        plan = self.scopes(path)
        self.assertTrue(ci.inbox_qa_path(path))
        self.assertEqual(plan["scope"]["scopes"], [])
        self.assertFalse(ci.inbox_qa_path("docs/wiki/code/assistant-chat-contract.md"))

        review = ci.verification("review", plan, inbox_qa=True)
        self.assertFalse(review["desktop_macos"])
        self.assertFalse(review["desktop_linux"])
        self.assertFalse(review["inbox_qa"])
        self.assertFalse(review["web"])

    def test_workstation_benchmark_is_deferred_to_standard(self):
        for path in ("scripts/fleetworks_workstation_bench.py", "scripts/test_fleetworks_workstation_bench.py"):
            with self.subTest(path=path):
                self.assertTrue(ci.inbox_qa_path(path))
                plan = self.scopes(path)
                self.assertEqual(plan["scope"]["scopes"], [])
                review = ci.verification("review", plan, inbox_qa=True)
                self.assertFalse(review["desktop_linux"])
                self.assertFalse(review["server"])
                self.assertFalse(review["images"])
                self.assertFalse(review["inbox_qa"])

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

    def test_native_implementation_and_artwork_wait_for_branch_builds(self):
        plan = self.scopes(
            "apps/fleetworks-desktop/src/startup.rs",
            "assets/brand/orbit/fleetworks-core-texture.rgba",
            "docs/design/matte-canvas/mockups/02-setup-gateway.png",
        )
        review = ci.verification("review", plan)
        self.assertFalse(review["desktop_linux"])
        self.assertFalse(review["core_native_linux"])
        self.assertFalse(review["desktop_macos"])
        self.assertFalse(review["server"])
        self.assertFalse(review["images"])
        self.assertFalse(review["web"])
        self.assertFalse(review["inbox_qa"])

    def test_backend_change_preserves_scoped_checks_without_native_parity(self):
        plan = self.scopes("crates/argos-osint-core/src/storage/setup_jobs.rs")
        review = ci.verification("review", plan)
        self.assertFalse(review["desktop_linux"])
        self.assertFalse(review["core_native_linux"])
        self.assertFalse(review["inbox_qa"])
        for selected in ("server", "storage", "queue", "images"):
            self.assertTrue(review[selected], selected)
        self.assertFalse(review["web"])
        self.assertEqual(review["backend_arch"], "both")
        self.assertEqual(review["image_matrix"][0]["targets"], "runtime")
        self.assertEqual(len(review["image_matrix"]), 2)
        self.assertTrue(review["review_images"])
        self.assertEqual(review["review_image_matrix"], [{**row, "dev": False} for row in review["image_matrix"]])
        self.assertFalse(review["full"])
        self.assertFalse(review["desktop_macos"])

    def test_mixed_core_and_ui_paths_retain_backend_and_web(self):
        plan = self.scopes(
            "crates/argos-osint-core/src/storage/setup_jobs.rs",
            "apps/fleetworks-desktop/src/startup.rs",
            "packages/intel/src/views/bulletin/SearchResults.tsx",
        )
        review = ci.verification("review", plan)
        self.assertFalse(review["desktop_linux"])
        self.assertFalse(review["core_native_linux"])
        self.assertTrue(review["server"])
        self.assertTrue(review["web"])
        self.assertFalse(review["desktop_macos"])

    def test_shared_rust_contracts_select_core_and_ui(self):
        plan = self.scopes("crates/fleetworks-contracts/src/lib.rs")
        review = ci.verification("review", plan)
        self.assertFalse(review["desktop_linux"])
        self.assertFalse(review["core_native_linux"])
        self.assertTrue(review["server"])
        self.assertTrue(review["storage"])
        self.assertFalse(review["desktop_macos"])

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
        for stage in ("review", "standard"):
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

    def test_workflow_only_pr_uses_policy_checks_without_native_builds(self):
        review = ci.verification("review", self.scopes(".github/workflows/fleetworks.yml"))
        self.assertFalse(review["desktop_linux"])
        for skipped in ("desktop_macos", "server", "images", "storage", "compose", "web"):
            self.assertFalse(review[skipped], skipped)

    def test_review_defers_native_apps_and_packaged_inbox_checks(self):
        plan = self.scopes("Cargo.lock", "package.json")
        review = ci.verification("review", plan, inbox_qa=True)
        self.assertFalse(review["desktop_linux"])
        self.assertFalse(review["desktop_macos"])
        self.assertFalse(review["inbox_qa"])
        self.assertTrue(review["server"])
        self.assertTrue(review["web"])

    def test_native_release_plan_runs_both_platforms_only_on_standard(self):
        plan = self.scopes("apps/fleetworks-desktop/src/startup.rs")
        plan.update(publish=True, inbox_qa=True)
        for stage in ("review", "standard"):
            selected = ci.verification(stage, plan, inbox_qa=True)
            for lane in ("desktop_linux", "desktop_macos", "inbox_qa"):
                with self.subTest(stage=stage, lane=lane):
                    self.assertEqual(selected[lane], stage == "standard")
            self.assertFalse(selected["core_native_linux"])

    def test_web_only_review_selects_no_unrelated_builds(self):
        plan = self.scopes("package.json", "packages/intel/src/views/bulletin/SearchResults.tsx")
        review = ci.verification("review", plan)
        for skipped in ("desktop_linux", "desktop_macos", "server", "storage"):
            self.assertFalse(review[skipped], skipped)
        self.assertTrue(review["web"])
        self.assertFalse(review["inbox_qa"])
        self.assertEqual({entry["targets"] for entry in review["image_matrix"]}, {"web"})
        self.assertEqual({entry["targets"] for entry in review["review_image_matrix"]}, {"web"})

    def test_web_diff_does_not_hide_compose_smoke_targets(self):
        plan = self.scopes("deploy/compose.yml", "package.json")
        review = ci.verification("review", plan)
        self.assertEqual(review["image_targets"], "web")
        self.assertEqual(
            {(i["arch"], i["targets"], i["compose"]) for i in review["review_image_matrix"]},
            {(arch, "runtime,search-index,surrealdb,web", True) for arch in ("amd64", "arm64")},
        )

    def test_review_runs_both_architectures_and_web_together(self):
        plan = self.scopes("Cargo.lock", "package.json")
        review = ci.verification("review", plan)
        self.assertEqual(review["backend_arch"], "both")
        self.assertEqual([job["arch"] for job in review["backend_matrix"]], ["amd64", "arm64"])
        self.assertEqual([job["arch"] for job in review["image_matrix"]], ["amd64", "arm64"])
        for image in review["image_matrix"]:
            self.assertEqual(image["targets"], "runtime,search-index,web")
            self.assertEqual(image["compose"], review["compose"])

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

    def test_compose_only_checks_use_the_review_builder_on_both_architectures(self):
        plan = self.scopes("deploy/compose.yml")
        review = ci.verification("review", plan)
        self.assertFalse(review["images"])
        self.assertEqual(review["image_targets"], "")
        self.assertTrue(review["review_images"])
        self.assertEqual(review["review_image_matrix"], [{
            "arch": "amd64", "runner": "ubuntu-24.04",
            "targets": "runtime,search-index,surrealdb,web", "compose": True, "dev": False,
        }, {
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

    def test_review_uses_real_three_dot_diff_and_ignores_empty_path(self):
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


if __name__ == "__main__":
    unittest.main()
