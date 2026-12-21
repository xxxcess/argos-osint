"""Offline fixtures for the Fleetworks exact-revision scope planner."""

import hashlib
import io
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import fleetworks_verify
from fleetworks_verify import ALL_IMAGES, ALL_SCOPES, BACKEND_IMAGES, RUST_IMAGES, component_plan, path_images, path_scopes, select_scopes

PLANNER = Path(__file__).with_name("fleetworks_verify.py").resolve()


class PathScopesTests(unittest.TestCase):
    def test_explicit_native_is_mac_and_local_backend_and_backend_excludes_web_and_clients(self):
        self.assertEqual(component_plan("native", ALL_SCOPES, ALL_IMAGES), ({"desktop", "local_backend"}, set()))
        scopes, images = component_plan("backend", set(), set())
        self.assertFalse(scopes & {"desktop", "web", "web_dev"})
        self.assertEqual(images, set(BACKEND_IMAGES))
        self.assertEqual(component_plan("all", set(), set()), (set(ALL_SCOPES), set(ALL_IMAGES)))

    def test_bbk_engine_and_wire_contract_follow_their_consumers(self):
        engine = "crates/fleetworks-bbk-engine/src/rules.rs"
        wire = "crates/fleetworks-bbk-contracts/src/lib.rs"
        self.assertEqual(path_images(engine), {"runtime"})
        self.assertEqual(path_scopes(engine), path_scopes("crates/argos-osint-core/src/lib.rs"))
        self.assertEqual(path_images(wire), RUST_IMAGES)
        self.assertEqual(path_scopes(wire), path_scopes("crates/fleetworks-contracts/src/bbk.rs"))

    def test_vigil_runtime_runs_storage_and_policy_checks(self):
        runtime = "crates/fleetworks-vigil-runtime/src/watch/model.rs"
        self.assertEqual(fleetworks_verify.affected_products([runtime]), {"vigil"})
        self.assertIn("storage", path_scopes(runtime))
        self.assertIn("storage", path_scopes("crates/argos-osint-core/src/watch.rs"))

    def test_scope_selection_by_path(self):
        cases = {
            "README.md": set(),
            "CHANGELOG.md": set(),
            "docs/wiki/code/ci.md": set(),
            "docs/diagrams/stack.svg": set(),
            ".planning/example/task_plan.md": set(),
            ".planning/2026-12-15-fleetworks-readiness/development-results.json": set(),
            ".planning/2026-12-15-fleetworks-readiness/gates.json": set(),
            ".planning/2026-12-15-fleetworks-readiness/ledger.json": set(),
            ".planning/2026-12-15-fleetworks-readiness/test_study.py": set(),
            ".planning/2026-12-15-fleetworks-readiness/study.py": set(ALL_SCOPES),
            ".planning/example/build-input.json": set(ALL_SCOPES),
            "apps/fleetworks-desktop/src/views/brain.rs": {"desktop", "local_backend"},
            "apps/fleetworks-desktop/resources/Info.plist": {"desktop", "local_backend"},
            "scripts/fleetworks_native_verify.py": {"desktop"},
            "scripts/test_fleetworks_native_verify.py": set(),
            "scripts/fleetworks_candidate.py": {"desktop", "local_backend"},
            "scripts/test_fleetworks_candidate.py": set(),
            "scripts/fleetworks_local_backend_smoke.py": {"local_backend"},
            "scripts/test_fleetworks_local_backend_smoke.py": set(),
            ".github/workflows/fleetworks-native.yml": {"desktop", "local_backend"},
            ".github/workflows/fleetworks-native-linux.yml": {"desktop", "local_backend"},
            "apps/web-desktop/server.mjs": {"web", "web_dev", "compose", "images"},
            "apps/web-desktop/app/page.tsx": {"web", "images"},
            "apps/web-desktop/app/api/v1/route.ts": {"web", "web_dev", "compose", "images"},
            "tests/web/intel.spec.ts": {"web"},
            "apps/web-desktop/__tests__/live-transport.test.tsx": {"web"},
            "packages/ui/__tests__/Label.test.tsx": {"web"},
            "playwright.config.ts": {"web", "web_dev"},
            "vitest.config.ts": {"web"},
            "vitest.test-support.tsx": {"web"},
            "deploy/Dockerfile": {"server", "compose", "images"},
            "deploy/docker-bake.hcl": {"server", "compose", "images"},
            "deploy/Dockerfile.dockerignore": {"server", "compose", "images"},
            "deploy/compose.yml": {"web", "web_dev", "compose"},
            "deploy/compose.dev.yml": {"web", "web_dev", "compose"},
            "deploy/compose.native-review.yml": {"server", "compose"},
            "deploy/start-search-index.sh": {"server", "compose", "images"},
            "deploy/compose.atlas.yml": {"server", "compose", "bert"},
            "crates/argos-osint-core/src/storage/bootstrap.rs": {"server", "storage", "queue", "local_backend", "images"},
            "crates/argos-osint-core/src/actor_catalog_bounded.rs": {"server", "storage", "queue", "local_backend", "images"},
            "crates/argos-osint-core/src/actor_catalog.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/main.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/actor_seed.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/atlas_worker.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/search-index/src/schema.rs": {"server", "local_backend", "images"},
            "services/search-index/src/query.rs": {"server", "local_backend", "images"},
            "services/search-index/tests/index_contract.rs": {"server", "local_backend", "images"},
            "crates/argos-osint-api/src/lib.rs": {"server", "storage", "queue", "local_backend", "images"},
            "crates/argos-osint-api/tests/api_contract.rs": {"server", "storage", "queue", "local_backend"},
            "crates/argos-osint-core/tests/storage_provider_account.rs": {"server", "storage", "queue", "local_backend"},
            "crates/argos-osint-core/tests/storage_classifier_activation.rs": {"server", "storage", "queue", "local_backend", "bert"},
            "crates/fleetworks-jobs/tests/reliability/process_loss.rs": {"server", "storage", "queue", "local_backend"},
            "services/api-host/tests/local_ipc_binary.rs": {"server", "storage", "queue", "local_backend"},
            "services/api-host/tests/fixtures/dataset-studio/delivery_events.csv.gz": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/inbox_qa_service.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/qa_worker.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/qa_model_assets.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/workstation_context.rs": {"server", "storage", "queue", "local_backend", "images"},
            "services/api-host/src/local_ipc.rs": {"server", "storage", "queue", "local_backend", "images"},
            "crates/fleetworks-jobs/src/queue.rs": {"server", "storage", "queue", "local_backend", "images"},
            "crates/fleetworks-broker/src/lib.rs": {"server", "queue", "images"},
            "scripts/fleetworks_atlas_smoke.py": {"server", "queue"},
            "services/api-host/src/classifier_service.rs": {"server", "queue", "bert", "local_backend", "images"},
            "crates/argos-osint-core/src/classifier/model.rs": {"server", "queue", "bert", "local_backend", "images"},
            "tools/atlas-bert/src/main.rs": {"bert"},
            "scripts/fixtures/atlas_bert": {"bert", "server", "queue", "web", "web_dev"},
            ".github/workflows/atlas-bert.yml": {"bert"},
            "Cargo.lock": {"desktop", "local_backend", "server", "storage", "compose", "queue", "images"},
            "pnpm-lock.yaml": {"web", "web_dev", "compose", "images"},
            "crates/fleetworks-contracts/src/lib.rs": {"desktop", "local_backend", "server", "storage", "compose", "queue", "images"},
            "crates/fleetworks-workstation/src/native/mod.rs": {"desktop", "local_backend"},
            "crates/fleetworks-workspace/src/native/mod.rs": {"desktop", "local_backend"},
            "packages/api-client/src/index.ts": {"web", "images"},
            "scripts/surrealdb-release.json": {"server", "storage", "queue"},
            ".github/workflows/fleetworks.yml": set(ALL_SCOPES),
            ".github/workflows/embedded.yml": set(ALL_SCOPES),
            "scripts/fleetworks_verify.py": set(ALL_SCOPES),
            "scripts/test_fleetworks_verify.py": set(),
            "scripts/fleetworks_release.py": set(ALL_SCOPES),
            "scripts/test_fleetworks_release.py": set(),
            "scripts/fleetworks_config_reset.py": set(),
            "scripts/test_fleetworks_config_reset.py": set(),
            ".github/scripts/test_release_images.py": set(),
            "tools/bbk-trainer/neural/test_bbk_readiness.py": set(),
            "tools/dataset-evaluation/test_audit_splits.py": set(),
            "tools/dataset-scenarios/test_generate.py": set(),
            "tools/watch-trainer/test_train_watch.py": set(),
            "deploy/test_native_review.py": {"server", "compose"},
            "scripts/test_unrecognized_runner.py": set(ALL_SCOPES),
            "new/unknown/build input": set(ALL_SCOPES),
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                self.assertEqual(path_scopes(path), expected)

    def test_images_are_backend_and_optional_web_only(self):
        self.assertEqual(ALL_IMAGES, {"runtime", "surrealdb", "search-index", "web"})
        self.assertNotIn("native", ALL_SCOPES)
        self.assertEqual(path_images("apps/web-desktop/app/page.tsx"), {"web"})
        self.assertEqual(path_images("deploy/Dockerfile"), ALL_IMAGES)
        self.assertEqual(path_images("README.md"), set())
        self.assertEqual(path_images("apps/fleetworks-desktop/src/views/brain.rs"), set())
        self.assertEqual(path_images("packages/ui/__tests__/Label.test.tsx"), set())
        self.assertEqual(path_images("apps/web-desktop/__tests__/live-transport.test.tsx"), set())
        self.assertEqual(path_images("tests/web/intel.spec.ts"), set())

    def test_search_and_backend_inputs_select_only_affected_linux_images(self):
        for path in ("services/search-index/src/engine.rs", "services/search-index/src/schema.rs", "services/search-index/tests/index_contract.rs", "deploy/check-search.sh", "deploy/start-search-index.sh"):
            with self.subTest(path=path):
                self.assertEqual(path_images(path), {"search-index"})
        self.assertEqual(path_images("services/api-host/src/actor_index_worker.rs"), {"runtime"})
        self.assertEqual(path_images("crates/argos-osint-core/src/storage/actor_search_outbox.rs"), {"runtime"})
        self.assertEqual(path_images("deploy/check-api.sh"), {"runtime"})
        self.assertEqual(path_images("deploy/start-surreal.sh"), {"surrealdb"})
        self.assertEqual(path_images("Cargo.lock"), set(RUST_IMAGES))
        self.assertEqual(path_images("crates/fleetworks-contracts/src/actor_index.rs"), set(RUST_IMAGES))
        for crate in ("fleetworks-workstation", "fleetworks-workspace"):
            self.assertEqual(path_images(f"crates/{crate}/src/native/mod.rs"), set())
        self.assertEqual(path_images("deploy/Dockerfile.dockerignore"), ALL_IMAGES)
        self.assertEqual(component_plan("backend", set(), set())[1], {"runtime", "surrealdb", "search-index"})


REPOSITORY = PLANNER.parents[1]
# Embedded-only targets that the embedded lane does not name, each with the place that runs it.
EMBEDDED_LANE_EXCUSES = {
    "http_ipc_parity": ".github/workflows/fleetworks-native.yml",
    "dataset_studio": ".github/workflows/fleetworks-native-linux.yml",
    "classifier_cycle_benchmark": "#[ignore]",
    "storage_atlas_derivative_benchmark": "#[ignore]",
}


class EmbeddedTargetTests(unittest.TestCase):
    """A target gated on the embedded feature must run on pull requests."""

    @staticmethod
    def embedded_only_targets():
        for path in sorted((*REPOSITORY.glob("crates/*/tests/*.rs"), *REPOSITORY.glob("services/*/tests/*.rs"))):
            gate = next((line for line in path.read_text(encoding="utf-8").splitlines()
                         if line.startswith("#![cfg(")), "")
            if 'feature = "embedded"' in gate and not gate.startswith("#![cfg(any("):
                yield path.stem

    @unittest.skipUnless((REPOSITORY / ".github/workflows/embedded.yml").is_file(), "needs a full checkout")
    def test_every_embedded_only_target_runs_in_the_embedded_lane_or_is_excused(self):
        lane = (REPOSITORY / ".github/workflows/embedded.yml").read_text(encoding="utf-8")
        named = set(re.findall(r"--test (\w+)", lane))
        targets = set(self.embedded_only_targets())
        self.assertIn("api_contract", targets)
        self.assertEqual(sorted(targets - named - set(EMBEDDED_LANE_EXCUSES)), [])
        for target, place in EMBEDDED_LANE_EXCUSES.items():
            with self.subTest(target=target):
                self.assertIn(target, targets)
                self.assertNotIn(target, named)
                if place.startswith(".github/"):
                    self.assertIn(f"--test {target}", (REPOSITORY / place).read_text(encoding="utf-8"))

    @unittest.skipUnless((REPOSITORY / "crates").is_dir(), "needs a full checkout")
    def test_the_embedded_lane_names_only_targets_that_exist(self):
        lane = (REPOSITORY / ".github/workflows/embedded.yml").read_text(encoding="utf-8")
        existing = {path.stem for path in REPOSITORY.glob("*/*/tests/*.rs")}
        self.assertEqual(sorted(set(re.findall(r"--test (\w+)", lane)) - existing), [])


class GitScopeTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repo = Path(temporary.name)
        self.git("init", "-q", "--object-format=sha1", "-b", "fixture")
        self.start = self.commit("README.md")
        self.output = self.repo / "scope-output"

    def git(self, *args):
        return subprocess.check_output(
            [
                "git", "-c", "user.email=fixture@example.invalid", "-c", "user.name=Scope Fixture",
                "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args,
            ],
            cwd=self.repo,
            text=True,
        ).strip()

    def commit(self, *paths):
        for path in paths:
            file = self.repo / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(path + "\n", encoding="utf-8")
        self.git("add", "--", *paths)
        self.git("commit", "-qm", "fixture")
        return self.git("rev-parse", "HEAD")

    def plan(self, base, event="push", head=None, mode="plan", json_output=None):
        self.output.unlink(missing_ok=True)
        command = [
            sys.executable, str(PLANNER), mode, "--event", event, "--base", base,
            "--github-output", str(self.output),
        ]
        if head is not None:
            command += ["--head", head]
        if json_output is not None:
            command += ["--json-output", str(json_output)]
        return subprocess.run(command, cwd=self.repo, capture_output=True, text=True, check=False)

    def assert_scopes(self, run, expected, *, full=False, images=()):
        self.assertEqual(run.returncode, 0, run.stderr)
        expected_outputs = {
            name: str(name in expected).lower() for name in ALL_SCOPES
        }
        expected_outputs["full"] = str(full).lower()
        expected_outputs["image_targets"] = ",".join(sorted(images))
        expected_outputs["image_arch_json"] = json.dumps(["amd64", "arm64"])
        actual_outputs = dict(
            line.split("=", 1) for line in self.output.read_text(encoding="utf-8").splitlines()
        )
        self.assertEqual(actual_outputs, expected_outputs)

    def test_measurements_only_skip_unrelated_builds(self):
        kit = ".planning/2026-12-15-fleetworks-readiness"
        reports = self.commit(f"{kit}/scheduler-comparison.json", f"{kit}/queued-admission-samples.json",
                              f"{kit}/source-open-results.json")
        self.assert_scopes(self.plan(self.start, head=reports, event="pull_request"), set())
        mixed = self.commit("packages/ui/src/Copy.tsx")
        self.assert_scopes(self.plan(self.start, head=mixed, event="pull_request"),
                           {"web", "images"}, images={"web"})
        for other in (f"{kit}/new-samples.json", "scripts/source-open-results.json", f"{kit}/source-open-results.py"):
            self.assertEqual(path_scopes(other), ALL_SCOPES, other)

    def test_release_plan_binds_exact_revision_and_component_scope(self):
        head = self.commit("packages/ui/src/Copy.tsx")
        output = self.repo / "scope.json"
        self.assert_scopes(self.plan(self.start, head=head, json_output=output),
                           {"web", "images"}, images={"web"})
        actual = json.loads(output.read_text())
        self.assertEqual(actual, {
            "format": 1, "head": head, "event": "push", "base": self.start,
            "scopes": ["images", "web"], "image_targets": ["web"],
            "image_arches": ["amd64", "arm64"], "full": False,
            "components": "auto", "reason": None,
        })

    def test_union_includes_each_changed_path_with_spaces(self):
        head = self.commit("services/api-host/src/job list.rs", "deploy/start.sh")
        uncommitted = self.repo / "unknown.txt"
        uncommitted.write_text("Ignore working tree changes\n", encoding="utf-8")
        self.git("add", str(uncommitted))
        self.assert_scopes(
            self.plan(self.start, head=head),
            {"server", "queue", "local_backend", "compose", "images"},
            images={"runtime"},
        )

    def test_test_only_diff_keeps_backend_lanes_without_production_images(self):
        head = self.commit("services/api-host/tests/local_ipc_binary.rs",
                           ".planning/2026-12-15-fleetworks-readiness/ledger.json",
                           "scripts/test_fleetworks_qa_smoke.py")
        scopes = {"server", "storage", "queue", "local_backend"}
        self.assert_scopes(self.plan(self.start, head=head, event="pull_request"), scopes)
        mixed = self.commit("services/api-host/src/local_ipc.rs")
        self.assert_scopes(self.plan(self.start, head=mixed, event="pull_request"),
                           scopes | {"images"}, images={"runtime"})

    def test_pr_uses_merge_base_and_push_compares_both_revisions(self):
        base = self.commit("services/api-host/src/old.rs")
        self.git("checkout", "-qb", "review", self.start)
        head = self.commit("docs/review.md")
        self.assert_scopes(self.plan(base, event="pull_request", head=head), set())
        self.assert_scopes(self.plan(base, event="push", head=head), {"server", "queue", "local_backend", "images"}, images={"runtime"})

    def test_rename_selects_both_paths(self):
        base = self.commit("services/api-host/jobs.rs")
        (self.repo / "deploy").mkdir()
        self.git("mv", "services/api-host/jobs.rs", "deploy/jobs.rs")
        self.git("commit", "-qm", "rename fixture")
        self.assert_scopes(self.plan(base), {"server", "queue", "local_backend", "compose", "images"}, images={"runtime"})

    def test_unavailable_comparison_selects_all_scopes(self):
        for base in ("", "0" * 40, "1" * 40, "HEAD^"):
            with self.subTest(base=base):
                self.assert_scopes(self.plan(base), ALL_SCOPES, images=ALL_IMAGES)
        self.assert_scopes(self.plan(self.start, event="workflow_dispatch"), ALL_SCOPES, images=ALL_IMAGES)
        self.assert_scopes(self.plan(self.start, event="schedule"), ALL_SCOPES, images=ALL_IMAGES)

    def test_unknown_committed_build_input_selects_checks_and_all_images(self):
        head = self.commit("new-engine/Cargo.toml")
        self.assert_scopes(self.plan(self.start, head=head), ALL_SCOPES, images=ALL_IMAGES)

    def test_pr_and_full_produce_distinct_hosted_plans(self):
        head = self.commit("apps/web-desktop/app/page.tsx")
        self.assert_scopes(self.plan(self.start, head=head, mode="pr"), {"web", "images"}, images={"web"})
        self.assert_scopes(self.plan(self.start, head=head, mode="full"), ALL_SCOPES, full=True, images=ALL_IMAGES)

    def test_workflow_edit_selects_full_matrix(self):
        head = self.commit(".github/workflows/fleetworks.yml", ".github/workflows/embedded.yml")
        plan = self.plan(self.start, head=head)
        self.assert_scopes(plan, set(ALL_SCOPES), images=ALL_IMAGES)

    def test_planner_edit_selects_full_matrix(self):
        head = self.commit("scripts/fleetworks_verify.py")
        plan = self.plan(self.start, head=head)
        self.assert_scopes(plan, set(ALL_SCOPES), images=ALL_IMAGES)

    def test_search_schema_selects_its_image_without_native_or_web_actions(self):
        head = self.commit("services/search-index/src/schema.rs", "services/search-index/tests/index_contract.rs")
        self.assert_scopes(self.plan(self.start, head=head), {"server", "local_backend", "images"}, images={"search-index"})

    def test_local_selection_adds_worktree_changes(self):
        file = self.repo / "apps/fleetworks-desktop/src/jobs.rs"
        file.parent.mkdir(parents=True)
        file.write_text("local changes\n", encoding="utf-8")
        current = Path.cwd()
        try:
            os.chdir(self.repo)
            self.assertEqual(select_scopes("push", self.start, self.start), (set(), None))
            self.assertEqual(select_scopes("push", self.start, self.start, worktree=True), ({"desktop", "local_backend"}, None))
        finally:
            os.chdir(current)

    def test_timing_preserves_failed_exit_and_records_revision(self):
        run = subprocess.run(
            [sys.executable, str(PLANNER), "timed", "--phase", "fixture", "--", sys.executable, "-c", "raise SystemExit(3)"],
            cwd=self.repo,
            capture_output=True,
            text=True,
            env={**os.environ, "RUNNER_TEMP": str(self.repo), "FLEETWORKS_HEAD": self.start},
        )
        self.assertEqual(run.returncode, 3, run.stderr)
        timing = json.loads((self.repo / "fleetworks-timings.jsonl").read_text(encoding="utf-8"))
        self.assertEqual((timing["revision"], timing["phase"], timing["exit"]), (self.start, "fixture", 3))
        self.assertGreaterEqual(timing["seconds"], 0)

    def test_dispatch_pins_explicit_ref_and_revision(self):
        bin_dir = self.repo / "bin"
        bin_dir.mkdir()
        gh = bin_dir / "gh"
        gh.write_text("#!/bin/sh\nprintf '%s\\n' \"$@\"\n", encoding="utf-8")
        gh.chmod(0o755)
        command = [sys.executable, str(PLANNER), "dispatch", "pr", "--ref", "fixture"]
        env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}"}
        run = subprocess.run([*command, "--base", self.start], cwd=self.repo, capture_output=True, text=True, env=env)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(
            run.stdout.splitlines()[1:],
            ["workflow", "run", "fleetworks.yml", "--ref=fixture", "-f", "mode=pr", "-f", f"head={self.start}", "-f", f"base={self.start}"],
        )
        run = subprocess.run(command, cwd=self.repo, capture_output=True, text=True, env=env)
        self.assertEqual(run.returncode, 1)
        self.assertEqual(run.stdout, "")

    def test_checkout_mismatch_fails_without_outputs(self):
        self.commit("docs/other.md")
        run = self.plan(self.start, head=self.start)
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("Checkout does not match the requested head", run.stderr)
        self.assertFalse(self.output.exists())

    def test_run_local_schedules_desktop_checks_on_linux_x86_64_but_not_aarch64(self):
        expected_clippy = [
            sys.executable, "scripts/agent_cargo.py", "clippy", "--locked",
            *fleetworks_verify.DESKTOP_PACKAGES, "--all-targets", "--", "-D", "warnings",
        ]
        expected_test = [
            sys.executable, "scripts/agent_cargo.py", "test", "--locked",
            *fleetworks_verify.DESKTOP_PACKAGES, "--", "--test-threads=1",
        ]
        for system, machine in (("Linux", "x86_64"), ("Darwin", "arm64")):
            with self.subTest(system=system, machine=machine):
                ran = []
                with mock.patch("fleetworks_verify.platform.system", return_value=system), \
                     mock.patch("fleetworks_verify.platform.machine", return_value=machine), \
                     mock.patch("fleetworks_verify.run", side_effect=lambda cmd, **_kw: ran.append(cmd) or 0), \
                     mock.patch("sys.stdout", io.StringIO()):
                    self.assertEqual(fleetworks_verify.run_local({"desktop"}), 0)
                self.assertIn(expected_clippy, ran)
                self.assertIn(expected_test, ran)
                self.assertLess(ran.index(expected_clippy), ran.index(expected_test))

        ran = []
        with mock.patch("fleetworks_verify.platform.system", return_value="Linux"), \
             mock.patch("fleetworks_verify.platform.machine", return_value="aarch64"), \
             mock.patch("fleetworks_verify.run", side_effect=lambda cmd, **_kw: ran.append(cmd) or 0), \
             mock.patch("sys.stdout", io.StringIO()) as out:
            self.assertEqual(fleetworks_verify.run_local({"desktop"}), 0)
        self.assertFalse(any("agent_cargo.py" in " ".join(cmd) for cmd in ran))
        self.assertIn("macOS and Linux x86_64", out.getvalue())


class ThreeTargetManifestValidationTests(unittest.TestCase):
    REVISION = "a" * 40
    RUNE_REVISION = "b" * 40
    VERSION = "0.2.1"

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    @staticmethod
    def _binary_bytes(target_label):
        spec = fleetworks_verify.PACKAGE_TARGETS[target_label]
        if spec["binary_format"] == "elf":
            header = bytearray(24)
            header[:4] = b"\x7fELF"
            header[4] = 2  # 64-bit
            header[5] = 1  # little-endian
            struct.pack_into("<H", header, 18, spec["machine"])
            return bytes(header) + b"elf-payload"
        header = bytearray(16)
        header[:4] = b"\xcf\xfa\xed\xfe"  # 64-bit little-endian Mach-O
        struct.pack_into("<I", header, 4, spec["machine"])
        return bytes(header) + b"macho-payload"

    def _build_target(self, target_label, *, revision=None, with_bundle=True):
        spec = fleetworks_verify.PACKAGE_TARGETS[target_label]
        revision = revision or self.REVISION
        bundle = self.root / f"bundle-{target_label}"
        files = {}
        permissions = {}

        def write_asset(rel_path, payload, mode=0o644):
            digest = hashlib.sha256(payload).hexdigest()
            files[rel_path] = digest
            permissions[rel_path] = oct(mode)
            if with_bundle:
                dest = bundle / rel_path
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_bytes(payload)
                dest.chmod(mode)
            return digest

        binary = self._binary_bytes(target_label)
        write_asset(spec["desktop"], binary, 0o755)
        companion_sha = write_asset(spec["companion"], binary, 0o755)
        pack_root = spec["inbox_pack"]
        worker_rel = f"{pack_root}/{fleetworks_verify.ASSISTANT_WORKER_REL}"
        write_asset(worker_rel, binary, 0o755)
        pack_manifest_sha = write_asset(f"{pack_root}/manifest.json", b'{"protocol":1}\n', 0o644)

        dense_rel = "models/dense/policy.json"
        vigil_rel = "models/vigil/v1.json"
        bbk_rel = "models/bbk/fleetworks-moe.pt"
        dense_sha = write_asset(dense_rel, b'{"model":"dense"}\n', 0o644)
        vigil_sha = write_asset(vigil_rel, b'{"model":"vigil"}\n', 0o644)
        bbk_sha = write_asset(bbk_rel, b"bbk-weights", 0o644)

        arch = "arm64" if target_label == "macos-aarch64" else "x86_64"
        manifest = {
            "format": "fleetworks-native-2",
            "platform": spec["platform"],
            "target": spec["rust_target"],
            "architecture": arch,
            "version": self.VERSION,
            "revision": revision,
            "rune_revision": self.RUNE_REVISION,
            "dirty": False,
            "companion": {
                "name": "argos-api-host",
                "relative_path": spec["companion"],
                "architecture": arch,
                "sha256": companion_sha,
            },
            "inbox_qa_pack": {
                "relative_path": pack_root,
                "manifest_sha256": pack_manifest_sha,
                "archive_sha256": "c" * 64,
                "model_target": "gpt2-small",
                "worker_architecture": arch,
                "target": spec["rust_target"],
            },
            "model_assets": {
                "dense": {"relative_path": dense_rel, "sha256": dense_sha},
                "vigil": {"relative_path": vigil_rel, "sha256": vigil_sha},
                "bbk": {"relative_path": bbk_rel, "sha256": bbk_sha},
            },
            "files": files,
            "permissions": permissions,
        }
        manifest_path = self.root / f"{target_label}.manifest.json"
        manifest_path.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        return manifest_path, bundle, manifest

    def _build_all_three(self):
        manifests = {}
        bundles = {}
        data = {}
        for target_label in fleetworks_verify.PACKAGE_TARGETS:
            m_path, b_dir, m_data = self._build_target(target_label)
            manifests[target_label] = m_path
            bundles[target_label] = b_dir
            data[target_label] = m_data
        return manifests, bundles, data

    def test_valid_three_target_manifests_and_bundles_pass_api_and_cli(self):
        manifests, bundles, _ = self._build_all_three()
        report = fleetworks_verify.validate_package_manifests(
            list(manifests.values()),
            expected_revision=self.REVISION,
            bundle_dirs=bundles,
        )
        self.assertTrue(report["ok"], report["errors"])
        self.assertEqual(report["revision"], self.REVISION)
        self.assertEqual(set(report["targets"]), {"linux-x86_64", "macos-x86_64", "macos-aarch64"})
        for target_report in report["targets"].values():
            self.assertEqual(set(target_report["models"]), {"dense", "vigil", "bbk", "assistant"})

        out_json = self.root / "report.json"
        cmd = [
            sys.executable, str(PLANNER), "validate-packages",
            "--expected-revision", self.REVISION,
            "--json-output", str(out_json),
        ]
        for target_label, m_path in manifests.items():
            cmd.extend(["--manifest", str(m_path), "--bundle-dir", f"{target_label}={bundles[target_label]}"])
        run = subprocess.run(cmd, capture_output=True, text=True, check=False)
        self.assertEqual(run.returncode, 0, run.stderr + run.stdout)
        cli_report = json.loads(out_json.read_text(encoding="utf-8"))
        self.assertTrue(cli_report["ok"])

    def test_missing_target_or_revision_mismatch_fails(self):
        manifests, _, data = self._build_all_three()
        two_only = fleetworks_verify.validate_package_manifests(
            [manifests["linux-x86_64"], manifests["macos-x86_64"]]
        )
        self.assertFalse(two_only["ok"])
        self.assertTrue(any("Missing required target manifest: macos-aarch64" in e for e in two_only["errors"]))

        data["macos-aarch64"]["revision"] = "d" * 40
        manifests["macos-aarch64"].write_text(json.dumps(data["macos-aarch64"]), encoding="utf-8")
        mismatch = fleetworks_verify.validate_package_manifests(list(manifests.values()))
        self.assertFalse(mismatch["ok"])
        self.assertTrue(any("identical Git revision" in e for e in mismatch["errors"]))

    def test_missing_required_model_asset_is_rejected(self):
        for model_name in ("dense", "vigil", "bbk", "assistant"):
            with self.subTest(model=model_name):
                manifests, _, data = self._build_all_three()
                target_manifest = data["linux-x86_64"]
                if model_name == "assistant":
                    target_manifest.pop("inbox_qa_pack", None)
                else:
                    target_manifest["model_assets"].pop(model_name, None)
                manifests["linux-x86_64"].write_text(json.dumps(target_manifest), encoding="utf-8")
                report = fleetworks_verify.validate_package_manifests(list(manifests.values()))
                self.assertFalse(report["ok"])
                self.assertTrue(any(f"missing required model asset {model_name!r}" in e for e in report["errors"]))

    def test_worker_requires_architecture_metadata_or_matching_binary(self):
        manifests, bundles, data = self._build_all_three()
        for target, manifest in data.items():
            del manifest["inbox_qa_pack"]["worker_architecture"]
            manifests[target].write_text(json.dumps(manifest), encoding="utf-8")
        paths = list(manifests.values())
        with self.assertRaisesRegex(ValueError, "missing assistant worker architecture"):
            fleetworks_verify.validate_package_manifests(paths, strict=True)
        report = fleetworks_verify.validate_package_manifests(paths, bundle_dirs=bundles)
        self.assertTrue(report["ok"], report["errors"])

    def test_model_digest_requires_a_file_in_the_bundle_inventory(self):
        manifests, _, data = self._build_all_three()
        target = "linux-x86_64"
        del data[target]["model_assets"]["dense"]["relative_path"]
        manifests[target].write_text(json.dumps(data[target]), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "unsafe path for model asset 'dense'"):
            fleetworks_verify.validate_package_manifests(list(manifests.values()), strict=True)

    def test_wrong_worker_architecture_fails_manifest_and_on_disk_checks(self):
        manifests, bundles, data = self._build_all_three()
        # Manifest-level wrong worker architecture on macos-aarch64.
        data["macos-aarch64"]["inbox_qa_pack"]["worker_architecture"] = "x86_64"
        manifests["macos-aarch64"].write_text(json.dumps(data["macos-aarch64"]), encoding="utf-8")
        report = fleetworks_verify.validate_package_manifests(list(manifests.values()))
        self.assertFalse(report["ok"])
        self.assertTrue(any("assistant worker architecture" in e for e in report["errors"]))

        # On-disk wrong binary architecture (x86_64 Mach-O worker placed inside macos-aarch64 bundle).
        manifests, bundles, data = self._build_all_three()
        worker_rel = f"{fleetworks_verify.PACKAGE_TARGETS['macos-aarch64']['inbox_pack']}/{fleetworks_verify.ASSISTANT_WORKER_REL}"
        wrong_binary = self._binary_bytes("macos-x86_64")
        worker_path = bundles["macos-aarch64"] / worker_rel
        worker_path.write_bytes(wrong_binary)
        worker_path.chmod(0o755)
        data["macos-aarch64"]["files"][worker_rel] = hashlib.sha256(wrong_binary).hexdigest()
        manifests["macos-aarch64"].write_text(json.dumps(data["macos-aarch64"]), encoding="utf-8")
        disk_report = fleetworks_verify.validate_package_manifests(list(manifests.values()), bundle_dirs=bundles)
        self.assertFalse(disk_report["ok"])
        self.assertTrue(any("architecture mismatch" in e for e in disk_report["errors"]))

    def test_digest_mismatch_and_non_executable_permissions_fail(self):
        manifests, bundles, data = self._build_all_three()
        # Non-executable worker in manifest permissions.
        worker_rel = f"{fleetworks_verify.PACKAGE_TARGETS['linux-x86_64']['inbox_pack']}/{fleetworks_verify.ASSISTANT_WORKER_REL}"
        data["linux-x86_64"]["permissions"][worker_rel] = "0o644"
        manifests["linux-x86_64"].write_text(json.dumps(data["linux-x86_64"]), encoding="utf-8")
        perm_report = fleetworks_verify.validate_package_manifests(list(manifests.values()))
        self.assertFalse(perm_report["ok"])
        self.assertTrue(any("not executable" in e for e in perm_report["errors"]))

        # On-disk non-executable companion + tampered Dense model file.
        manifests, bundles, _ = self._build_all_three()
        (bundles["macos-x86_64"] / "Contents/MacOS/argos-api-host").chmod(0o644)
        (bundles["linux-x86_64"] / "models/dense/policy.json").write_bytes(b"tampered")
        disk_report = fleetworks_verify.validate_package_manifests(list(manifests.values()), bundle_dirs=bundles)
        self.assertFalse(disk_report["ok"])
        self.assertTrue(any("lacks execute permission" in e for e in disk_report["errors"]))
        self.assertTrue(any("on-disk SHA-256 mismatch" in e for e in disk_report["errors"]))


if __name__ == "__main__":
    unittest.main()
