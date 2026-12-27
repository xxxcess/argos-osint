"""Exercise Quick Start rebuilds and pack admission with offline fixtures."""

from contextlib import ExitStack, contextmanager, nullcontext, redirect_stderr, redirect_stdout
from io import BytesIO, StringIO
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from textwrap import dedent
import time
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile

import fleetworks_quick_start as launcher


class SourceQuickStartTest(unittest.TestCase):
    def setUp(self):
        resources = ExitStack()
        self.addCleanup(resources.close)
        directory = Path(resources.enter_context(tempfile.TemporaryDirectory()))
        self.output = directory / "debug"
        self.profile = directory / "profile"
        self.revision = "a" * 40
        self.target = "x86_64-apple-darwin"
        self.run = Mock(spec=launcher.QuickStartRun)
        self.receipt = {
            "workflow": launcher.SOURCE_WORKFLOW,
            "revision": self.revision,
            "profile": "debug",
            "dirty": False,
            "version": "0.2.1",
            "inbox_qa_pack": {"model_target": "gpt2-small"},
            "dependency_provenance": {"cargo_lock_sha256": "b" * 64},
        }
        self.app = self.write_bundle(self.output, "old")
        resources.enter_context(patch.object(launcher, "check_bundle"))
        resources.enter_context(patch.object(launcher.native, "artifact_version", return_value="0.2.1"))
        resources.enter_context(patch.object(launcher.native, "sha256", return_value="b" * 64))
        resources.enter_context(patch.object(launcher.native, "repository_identity",
                                             return_value=(self.revision, False)))
        resources.enter_context(patch.object(launcher, "require_no_other_app"))
        resources.enter_context(patch.object(launcher, "app_pid", return_value=12))

    def write_bundle(self, output, contents):
        app = output / launcher.native.NATIVE_APP
        app.mkdir(parents=True)
        (app / "fixture").write_text(contents)
        (output / launcher.native.NATIVE_MANIFEST).write_text(json.dumps(self.receipt))
        return app

    def prepare_source(self):
        return launcher.prepare_source(self.target, self.output, self.app, self.receipt,
                                       launcher.REPOSITORY, "debug", self.profile, self.run)

    def stage_bundle(self, staged, revision, shared, profile, run, *, target, inbox_artifact):
        self.assertEqual((revision, shared, profile), (self.revision, launcher.REPOSITORY, "debug"))
        self.assertEqual(target, self.target)
        self.assertIsNone(inbox_artifact)
        self.assertIs(run, self.run)
        self.assertEqual((self.app / "fixture").read_text(), "old")
        self.write_bundle(staged, "new")

    def test_matching_receipt_still_builds_and_waits_for_the_companion(self):
        with patch.object(launcher, "build_source", self.stage_bundle), \
                patch.object(launcher, "executable_pid", return_value=13), \
                patch.object(launcher, "embedded_running", return_value=True) as embedded, \
                patch.object(launcher, "bundle_pid", side_effect=[12, 13, None, None]) as running, \
                patch.object(launcher.time, "sleep"), \
                patch.object(launcher.subprocess, "run") as quit_process:
            self.assertEqual(self.prepare_source(), self.app)
        quit_process.assert_called_once()
        self.assertEqual(quit_process.call_args.args[0], ["osascript", "-", "12", str(self.app)])
        embedded.assert_called_once_with(
            self.app, 12, self.profile / ".fleetworks" / "local-backend" / "embedded")
        self.assertEqual(running.call_count, 4)
        self.assertEqual((self.app / "fixture").read_text(), "new")

    def test_failed_build_keeps_the_installed_process_and_bundle(self):
        with patch.object(launcher, "build_source", side_effect=ValueError("build failed")), \
                patch.object(launcher, "close_app") as close:
            with self.assertRaisesRegex(ValueError, "build failed"):
                self.prepare_source()
        close.assert_not_called()
        self.assertEqual((self.app / "fixture").read_text(), "old")

    def test_same_bundle_with_another_profile_is_left_running(self):
        with patch.object(launcher, "build_source", self.stage_bundle), \
                patch.object(launcher, "executable_pid", return_value=None), \
                patch.object(launcher, "app_profile_matches", return_value=False), \
                patch.object(launcher.subprocess, "run") as quit_process:
            with self.assertRaisesRegex(ValueError, "different profile"):
                self.prepare_source()
        quit_process.assert_not_called()
        self.assertEqual((self.app / "fixture").read_text(), "old")

    def test_default_source_is_the_invoking_worktree(self):
        worktree = self.output.parent / "worktree"
        repository = self.output.parent / "repository"
        scripts = worktree / "scripts"
        scripts.mkdir(parents=True)
        for helper in ("fleetworks_candidate.py", "fleetworks_qa_pack.py"):
            (scripts / helper).touch()
        with patch.object(launcher, "SCRIPT_CHECKOUT", worktree), \
                patch.object(sys, "argv", ["fleetworks_quick_start.py", "--start-embedded"]), \
                patch.object(launcher, "git_path", side_effect=lambda checkout, option: (
                    repository / ".git" if option == "--git-common-dir" else checkout)):
            self.assertEqual(launcher.source_checkouts(), (worktree, repository))

    def test_default_profile_is_stable_for_each_checkout_family(self):
        home = self.output.parent / "user home"
        repository = home / "Desktop" / "repository"
        with patch.object(Path, "home", return_value=home):
            profile = launcher.default_quick_start_profile(repository)
            self.assertEqual(profile, launcher.default_quick_start_profile(repository))
            self.assertNotEqual(profile, launcher.default_quick_start_profile(repository.with_name("clone")))
        self.assertEqual(profile.parent, home / "Library" / "Application Support" / "Fleetworks" / "Quick Start")
        self.assertFalse(profile.exists())

    def test_source_build_in_a_worktree_uses_the_main_checkout_target(self):
        directory = self.output.parent.resolve()
        repository = directory / "main checkout"
        worktree = directory / "source worktree"
        previous_cache = worktree / "target" / "agents"
        previous_cache.mkdir(parents=True)
        marker = previous_cache / "retained"
        marker.write_text("existing worktree cache")
        repository.mkdir()
        inherited = {
            "CARGO_TARGET_DIR": str(worktree / "other-target"),
            "ARGOS_EMBED": "1",
            "FLEETWORKS_QUICK_START_TEST_ENV": "preserved",
        }
        with patch.dict(os.environ, inherited), \
                patch.object(launcher, "ROOT", worktree), \
                patch.object(launcher, "source_inbox_pack", return_value=(directory / "pack", directory / "digests")) as pack, \
                patch.object(launcher, "reserve_space"):
            self.run.build.return_value = 0
            launcher.build_source(self.output, self.revision, repository, "debug", self.run, target=self.target)
            self.assertEqual(os.environ["CARGO_TARGET_DIR"], inherited["CARGO_TARGET_DIR"])
            self.assertEqual(os.environ["ARGOS_EMBED"], "1")

        self.run.build.assert_called_once()
        command, = self.run.build.call_args.args
        self.assertEqual(command[:4], [sys.executable, "-B",
                         str(worktree / "scripts" / "fleetworks_candidate.py"), "build-native"])
        self.assertNotIn("--agent", command)
        self.assertIn("--with-companion", command)
        self.assertEqual(command[command.index("--inbox-pack-archive") + 1], str(directory / "pack"))
        self.assertEqual(command[command.index("--inbox-pack-digests") + 1], str(directory / "digests"))
        self.assertEqual(pack.call_args.args[:2], (self.target, self.revision))
        self.assertEqual(self.run.build.call_args.kwargs["cwd"], worktree)
        environment = self.run.build.call_args.kwargs["env"]
        self.assertEqual(environment["CARGO_TARGET_DIR"], str(repository / "target"))
        self.assertEqual(environment["FLEETWORKS_QUICK_START_TEST_ENV"], "preserved")
        self.assertNotIn("ARGOS_EMBED", environment)
        self.assertFalse(previous_cache.is_symlink())
        self.assertEqual(marker.read_text(), "existing worktree cache")

    def test_source_build_requires_a_pack_before_compiling(self):
        with patch.object(launcher, "build_inputs_match", return_value=True), \
                patch.object(launcher, "discover_inbox_artifacts", return_value=()) as discover, \
                patch.object(launcher, "reserve_space"):
            with self.assertRaisesRegex(ValueError, "No exact-revision smoke-verified Assistant pack"):
                launcher.build_source(self.output, self.revision, launcher.REPOSITORY,
                                      "debug", self.run, target=self.target)
        discover.assert_called_once_with(self.target, self.revision, exact_only=True)
        self.run.build.assert_not_called()

    def test_desktop_only_rebuild_uses_the_main_checkout_target(self):
        directory = self.output.parent.resolve()
        repository = directory / "main checkout"
        worktree = directory / "desktop worktree"
        dataset = worktree / "datasets" / "argos_actors.csv"
        dataset.parent.mkdir(parents=True)
        dataset.write_bytes(b"fixture catalog")
        name = launcher.native.NATIVE_BINARY
        binary = repository / "target" / "release" / name
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"local desktop")
        retained = (directory / "hosted.app", {"inbox_qa_pack": {"model_target": "gpt2-small"}})
        messages = "\n".join(json.dumps(message) for message in [
            {"reason": "compiler-artifact", "target": {"name": name, "kind": ["bin"]},
             "package_id": f"{name} 0.2.1 (path+file:///fixture)", "executable": str(binary)},
            {"reason": "build-finished", "success": True},
        ])
        info = SimpleNamespace(native_target=self.target)
        inherited = {"CARGO_TARGET_DIR": str(worktree / "other-target"), "ARGOS_EMBED": "1"}

        def cargo_build(_command, *, stdout, **_options):
            stdout.write(messages)
            return 0

        self.run.build.side_effect = cargo_build
        with patch.dict(os.environ, inherited), \
                patch.object(launcher, "ROOT", worktree), \
                patch.object(launcher, "reserve_space"), \
                patch.object(launcher.shutil, "disk_usage", return_value=SimpleNamespace(free=4 * 1024**3)), \
                patch.object(launcher.native, "validate_toolchain", return_value="fixture toolchain"), \
                patch.object(launcher.native, "locked_rune_revision", return_value="c" * 40), \
                patch.object(launcher.native, "package_native") as package:
            launcher.rebuild_desktop(retained, info, self.target, self.output, repository, "release", self.run)
            self.assertEqual(os.environ["ARGOS_EMBED"], "1")

        self.run.build.assert_called_once()
        command, = self.run.build.call_args.args
        self.assertEqual(command[:5], ["cargo", "build", "--locked", "-p", name])
        self.assertIn("--release", command)
        self.assertNotIn("--target", command)
        self.assertEqual(self.run.build.call_args.kwargs["cwd"], worktree)
        environment = self.run.build.call_args.kwargs["env"]
        self.assertEqual(environment["CARGO_TARGET_DIR"], str(repository / "target"))
        self.assertNotIn("ARGOS_EMBED", environment)
        package.assert_called_once()
        self.assertEqual(package.call_args.args[1], binary)
        self.assertEqual(package.call_args.kwargs["retained_embedded"], retained)
        self.assertFalse((worktree / "target").exists())


class ConcurrentQuickStartTest(unittest.TestCase):
    CANDIDATE = dedent("""
        import argparse
        import json
        import os
        from pathlib import Path
        import signal
        import subprocess
        import sys
        import time
        from types import SimpleNamespace

        DARWIN_NATIVE_TARGETS = ("x86_64-apple-darwin",)
        NATIVE_APP = "Fleetworks.app"
        NATIVE_MANIFEST = "Fleetworks.app.manifest.json"
        MAX_NATIVE_UNPACKED_BYTES = 1024
        MAX_INBOX_PACK_UNPACKED_BYTES = 1024
        EVENTS = Path(os.environ["FLEETWORKS_FIXTURE_EVENTS"])

        def wait_for(marker):
            expiry = time.monotonic() + 20
            while not (EVENTS / marker).exists():
                if time.monotonic() > expiry:
                    raise RuntimeError(f"Timed out waiting for {marker}")
                time.sleep(0.02)

        def detect():
            return SimpleNamespace(native_target=DARWIN_NATIVE_TARGETS[0])

        def native_output(path, target, profile):
            return path.resolve()

        def repository_identity(root, *, revision=None):
            head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
            if revision is not None and head != revision:
                raise ValueError("The selected checkout changed")
            return head, False

        def fake_cargo(case):
            def stop(_signal, _frame):
                (EVENTS / f"{case}.stopping").touch()
                if case == "slow":
                    wait_for("slow.release")
                (EVENTS / f"{case}.exited").touch()
                raise SystemExit(0)

            signal.signal(signal.SIGTERM, stop)
            (EVENTS / f"{case}.build").touch()
            wait_for("unexpected-normal-exit")

        def stage():
            parser = argparse.ArgumentParser()
            parser.add_argument("--output", type=Path, required=True)
            parser.add_argument("--revision", required=True)
            parser.add_argument("--profile", required=True)
            args, _ = parser.parse_known_args()
            case = Path("case.txt").read_text()
            if Path(os.environ["CARGO_TARGET_DIR"]) != Path(os.environ["FLEETWORKS_FIXTURE_TARGET"]):
                raise ValueError("The fake build did not use the shared target")
            repository_identity(Path.cwd(), revision=args.revision)
            if case in ("slow", "orphan"):
                child = subprocess.Popen([sys.executable, "-B", __file__, "fake-cargo", case])
                wait_for(f"{case}.build")
                if case == "slow":
                    child.wait()
            else:
                (EVENTS / f"{case}.build").touch()
            bundle = args.output / NATIVE_APP
            bundle.mkdir(parents=True)
            (bundle / "fixture").write_text(case)
            (args.output / NATIVE_MANIFEST).write_text(json.dumps({
                "fixture": case, "revision": args.revision, "profile": args.profile,
                "inbox_qa_pack": {"model_target": "gpt2-small"},
            }))

        if __name__ == "__main__":
            if sys.argv[1] == "fake-cargo":
                fake_cargo(sys.argv[2])
            else:
                stage()
    """)
    CLI = dedent("""
        import sys
        from pathlib import Path

        checkout = Path(sys.argv.pop(1))
        sys.path.insert(0, str(checkout / "scripts"))
        import fleetworks_quick_start as launcher

        candidate = launcher.native
        events = candidate.EVENTS
        launcher.BUILD_TERMINATION_GRACE_SECONDS = 15
        launcher.require_no_other_app = lambda _app: None
        launcher.bundle_pid = lambda _app: None
        launcher.embedded_running = lambda *_args: False
        launcher.source_inbox_pack = lambda _target, _revision, directory, _identity: (
            directory / "pack.tar.gz", directory / "digests.json")

        def check_bundle(app, manifest, _target, **_kwargs):
            if (app / "fixture").read_text() != manifest["fixture"]:
                raise ValueError("Fake package failed validation")

        def close_app(app, _profile):
            case = (launcher.ROOT / "case.txt").read_text()
            (events / f"{case}.quitting").write_text((app / "fixture").read_text())
            if case == "publishing":
                candidate.wait_for("publishing.release")

        def open_app(app, profile, **_kwargs):
            case = (launcher.ROOT / "case.txt").read_text()
            (events / f"{case}.opened").write_text((app / "fixture").read_text())
            return 12, profile / "embedded"

        probe = launcher.build_group_activity

        def build_group_activity(pid):
            if (launcher.ROOT / "case.txt").read_text() == "slow" and (
                (events / "slow.stopping").exists() and not (events / "probe.release").exists()
            ):
                (events / "probe.failed").touch()
                raise OSError("synthetic process list failure")
            return probe(pid)

        launcher.check_bundle = check_bundle
        launcher.close_app = close_app
        launcher.open_app = open_app
        launcher.build_group_activity = build_group_activity
        launcher.main()
    """)

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.parent = Path(directory.name).resolve()
        self.repository = self.parent / "repository"
        self.linked = self.parent / "linked"
        self.events = self.parent / "events"
        self.events.mkdir()
        self.profile = self.parent / "private-profile"
        self.output = self.parent / "installed"
        self.app = self.output / launcher.native.NATIVE_APP
        self.app.mkdir(parents=True)
        self.installed = self.app / "fixture"
        self.installed.write_text("previous")
        (self.output / launcher.native.NATIVE_MANIFEST).write_text(json.dumps({
            "fixture": "previous", "revision": "a" * 40, "profile": "debug",
        }))
        self.cli = self.parent / "quick-start-fixture.py"
        self.cli.write_text(self.CLI)
        scripts = self.repository / "scripts"
        scripts.mkdir(parents=True)
        shutil.copyfile(launcher.__file__, scripts / "fleetworks_quick_start.py")
        profile_helper = "fleetworks_preview_profile.py"
        shutil.copyfile(Path(launcher.__file__).with_name(profile_helper), scripts / profile_helper)
        (scripts / "fleetworks_candidate.py").write_text(self.CANDIDATE)
        (scripts / "fleetworks_qa_pack.py").touch()
        git = launcher.git_at
        git(self.repository, "init", "--quiet", "-b", "editing")
        git(self.repository, "config", "user.name", "Quick Start Fixture")
        git(self.repository, "config", "user.email", "fixture@example.invalid")
        git(self.repository, "config", "commit.gpgsign", "false")
        git(self.repository, "config", "core.hooksPath", "/dev/null")
        self.revisions = {}
        for case in ("slow", "middle", "newest", "publishing", "orphan"):
            (self.repository / "case.txt").write_text(case)
            git(self.repository, "add", "case.txt", "scripts")
            git(self.repository, "commit", "--quiet", "-m", case)
            self.revisions[case] = git(self.repository, "rev-parse", "HEAD")
        git(self.repository, "worktree", "add", "--quiet", "--detach", str(self.linked), "HEAD")
        self.processes = []
        self.addCleanup(self.finish_processes)

    def finish_processes(self):
        for marker in ("slow.release", "probe.release", "publishing.release"):
            (self.events / marker).touch()
        for process in self.processes:
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                process.send_signal(launcher.signal.SIGINT)
                process.wait(timeout=8)

    def launch(self, case, *, checkout=None, profile=None, label=None):
        checkout = checkout or self.repository
        env = {
            "PATH": os.environ["PATH"],
            "FLEETWORKS_FIXTURE_EVENTS": str(self.events),
            "FLEETWORKS_FIXTURE_TARGET": str(self.repository / "target"),
        }
        logfile = self.events / f"{label or case}.log"
        with logfile.open("w") as log:
            process = subprocess.Popen([
                sys.executable, "-B", str(self.cli), str(checkout), "--commit", self.revisions[case],
                "--profile-dir", str(profile or self.profile), "--output", str(self.output), "--no-inbox-sync",
            ], cwd=checkout, env=env, stdout=log, stderr=subprocess.STDOUT)
        self.processes.append(process)
        return process, logfile

    def wait_for(self, *markers):
        expiry = time.monotonic() + 8
        while not all((self.events / marker).exists() for marker in markers):
            if time.monotonic() > expiry:
                logs = {path.name: path.read_text()[-1500:] for path in self.events.glob("*.log")}
                self.fail(f"Timed out waiting for {markers}: {logs}")
            time.sleep(0.02)

    def wait_until_queued(self, logfile):
        expiry = time.monotonic() + 8
        while "Waiting for the earlier Quick Start" not in logfile.read_text():
            if time.monotonic() > expiry:
                self.fail(f"Quick Start did not wait: {logfile.read_text()[-1500:]}")
            time.sleep(0.02)

    def assert_exit(self, child, status, phrase=None):
        process, log = child
        actual = process.wait(timeout=8)
        output = log.read_text()
        self.assertEqual(actual, status, output)
        if phrase:
            self.assertIn(phrase, output)

    def test_newest_same_profile_waits_for_the_owned_build_group(self):
        first = self.launch("slow", checkout=self.linked)
        self.wait_for("slow.build")
        other_profile = self.launch("newest", profile=self.parent / "other-profile", label="busy")
        self.assert_exit(other_profile, 1, "different profile")
        self.assertFalse((self.events / "slow.stopping").exists())

        middle = self.launch("middle")
        self.wait_for("slow.stopping", "probe.failed")
        newest = self.launch("newest")
        self.wait_until_queued(newest[1])
        self.assert_exit(middle, os.EX_TEMPFAIL, "superseded")
        self.assertFalse((self.events / "middle.build").exists())
        self.assertFalse((self.events / "newest.build").exists())
        self.assertEqual(self.installed.read_text(), "previous")

        (self.events / "slow.release").touch()
        self.wait_for("slow.exited")
        self.assertFalse((self.events / "newest.build").exists(), "the failed probe released the work lock")
        (self.events / "probe.release").touch()
        self.assert_exit(first, os.EX_TEMPFAIL, "superseded")
        self.assert_exit(newest, 0)
        self.assertFalse((self.events / "slow.quitting").exists())
        self.assertEqual((self.events / "newest.opened").read_text(), "newest")

    def test_open_in_progress_finishes_before_the_next_run_builds(self):
        publishing = self.launch("publishing")
        self.wait_for("publishing.quitting")
        newest = self.launch("newest", checkout=self.linked)
        self.wait_until_queued(newest[1])
        self.assertFalse((self.events / "newest.build").exists())
        self.assertEqual(self.installed.read_text(), "previous")
        (self.events / "publishing.release").touch()
        self.assert_exit(publishing, 0)
        self.assert_exit(newest, 0)
        self.assertEqual((self.events / "publishing.opened").read_text(), "publishing")
        self.assertEqual((self.events / "newest.quitting").read_text(), "publishing")

    def test_lingering_process_is_drained_before_rejecting_the_build(self):
        orphan = self.launch("orphan")
        self.assert_exit(orphan, 1, "child processes were still running")
        self.wait_for("orphan.stopping", "orphan.exited")
        self.assertEqual(self.installed.read_text(), "previous")
        self.assertFalse((self.events / "orphan.quitting").exists())

    def test_stale_request_metadata_does_not_take_over_a_legacy_lock(self):
        self.assert_exit(self.launch("newest"), 0)
        scratch = self.repository / ".agent-scratch"
        lock = scratch / "native-quick-start.lock"
        metadata = scratch / "native-quick-start-request.json"
        previous = metadata.read_bytes()
        inode = lock.stat().st_ino
        with launcher.quick_start_lock_file(lock) as legacy:
            self.assertTrue(launcher.try_quick_start_lock(legacy))
            self.assert_exit(self.launch("middle"), 1, "without restart support")
            self.assertEqual(metadata.read_bytes(), previous)
            self.assertEqual(lock.stat().st_ino, inode)
        self.assertFalse((self.events / "middle.build").exists())


class BuildSelectionTest(unittest.TestCase):
    def test_empty_input_uses_nightly(self):
        with patch("builtins.input", return_value=""):
            self.assertEqual(launcher.prompt_source(), "nightly")

    def test_pr_picker_lists_open_nightly_prs_and_uses_the_pr_number(self):
        with patch("builtins.input", side_effect=["pr", "1", "78"]), \
                patch.object(launcher, "command", return_value='\n'.join([
                    json.dumps({"number": 78, "title": "Assistant"}),
                    json.dumps({"number": 77, "title": "Performance"}),
                ])) as gh, redirect_stdout(StringIO()) as output:
            self.assertEqual(launcher.prompt_source(), "#78")
        self.assertIn("#78  Assistant", output.getvalue())
        self.assertIn("#77  Performance", output.getvalue())
        self.assertIn("Select a PR number from the list.", output.getvalue())
        self.assertIn("--paginate", gh.call_args.args)
        self.assertIn("state=open&base=nightly", gh.call_args.args[3])

    def test_explicit_source_flags_bypass_the_prompt(self):
        class SourceSelected(Exception):
            pass

        info = SimpleNamespace(native_target="x86_64-apple-darwin")
        cases = [(["--nightly"], "nightly"), (["--pr", "78"], "#78"),
                 (["--commit", "A" * 40], "a" * 40)]
        with tempfile.TemporaryDirectory() as directory:
            profile = Path(directory) / "profile"
            for flags, expected in cases:
                with self.subTest(flags=flags), \
                        patch.object(sys, "argv", ["quick-start", "--profile-dir", str(profile), *flags]), \
                        patch.object(launcher.native, "detect", return_value=info), \
                        patch.object(launcher, "quick_start_lock", return_value=nullcontext()), \
                        patch.object(launcher, "require_no_other_app"), \
                        patch.object(launcher, "prompt_source", side_effect=AssertionError("unexpected prompt")), \
                        patch.object(launcher, "checkout_build_source", side_effect=SourceSelected) as checkout, \
                        redirect_stdout(StringIO()):
                    with self.assertRaises(SourceSelected):
                        launcher.main()
                    checkout.assert_called_once_with(launcher.REPOSITORY, expected)

    def test_fork_pr_resolves_only_the_verified_head(self):
        sha = "a" * 40
        pull = {"number": 78, "state": "open", "base": {"ref": "nightly",
                "repo": {"full_name": launcher.REPO}}, "head": {"sha": sha}}
        shared = Path("/repo")
        with patch.object(launcher, "gh_json", return_value=pull), \
                patch.object(launcher, "fetch_build_revision", return_value=sha) as fetch:
            self.assertEqual(launcher.build_revision(shared, "#78"), sha)
        fetch.assert_called_once_with(shared, "refs/pull/78/head", remote=f"https://github.com/{launcher.REPO}.git")
        with patch.object(launcher, "gh_json", return_value={**pull, "state": "closed"}), \
                patch.object(launcher, "fetch_build_revision") as fetch:
            with self.assertRaisesRegex(ValueError, "must be open"):
                launcher.build_revision(shared, "#78")
        fetch.assert_not_called()
        with patch.object(launcher, "gh_json", return_value=pull), \
                patch.object(launcher, "fetch_build_revision", return_value="b" * 40):
            with self.assertRaisesRegex(ValueError, "changed while fetching"):
                launcher.build_revision(shared, "#78")

    def test_stacked_pr_rejects_ineligible_parents_before_fetching(self):
        repo = {"full_name": launcher.REPO}
        branch = {"ref": "feat/parent", "repo": repo}
        child = {"number": 81, "state": "open", "base": branch, "head": {"sha": "b" * 40}}
        parent = {"state": "open", "head": branch, "base": {"ref": "nightly", "repo": repo}}
        cases = {
            "missing": [],
            "closed": [{**parent, "state": "closed"}],
            "another level": [{**parent, "base": {"ref": "feat/grandparent", "repo": repo}}],
            "different branch": [{**parent, "head": {**branch, "ref": "feat/other"}}],
            "fork": [{**parent, "head": {**branch, "repo": {"full_name": "fork/argos-osint"}}}],
            "deleted fork": [{**parent, "head": {**branch, "repo": None}}],
        }
        for label, parents in cases.items():
            with self.subTest(label=label), patch.object(launcher, "gh_json", side_effect=[child, parents]), \
                    patch.object(launcher, "fetch_build_revision") as fetch:
                with self.assertRaisesRegex(ValueError, "head branch of an open PR targeting nightly"):
                    launcher.build_revision(Path("/repo"), "#81")
                fetch.assert_not_called()

    def test_switches_build_worktree_and_keeps_editing_checkout(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            repository = directory / "source"
            repository.mkdir()
            origin = directory / "origin"
            origin.mkdir()
            git = launcher.git_at
            git(origin, "init", "--quiet", "--bare")
            git(repository, "init", "--quiet", "-b", "nightly")
            git(repository, "config", "user.name", "Quick Start Fixture")
            git(repository, "config", "user.email", "fixture@example.invalid")
            git(repository, "config", "commit.gpgsign", "false")
            git(repository, "config", "core.hooksPath", "/dev/null")
            git(repository, "remote", "add", "origin", str(origin))
            git(repository, "config", f"url.{origin.as_uri()}.insteadOf", f"https://github.com/{launcher.REPO}.git")
            content = repository / "source.txt"
            content.write_text("nightly")
            git(repository, "add", "source.txt")
            git(repository, "commit", "--quiet", "-m", "nightly")
            nightly = git(repository, "rev-parse", "HEAD")
            git(repository, "push", "--quiet", "origin", "nightly")
            git(repository, "switch", "--quiet", "-c", "editing")
            content.write_text("selected commit")
            git(repository, "commit", "--quiet", "-am", "selected")
            selected = git(repository, "rev-parse", "HEAD")
            git(repository, "push", "--quiet", "origin", f"{selected}:refs/pull/81/head")
            content.write_text("in-progress edits")

            repo = {"full_name": launcher.REPO}
            branch = {"ref": "feat/assistant+bench#parent", "repo": repo}
            child = {"number": 81, "state": "open", "base": branch, "head": {"sha": selected}}
            parent = {"state": "open", "head": branch, "base": {"ref": "nightly", "repo": repo}}

            with patch.object(launcher, "ROOT", repository):
                self.assertFalse(launcher.build_inputs_match(nightly, checkout_revision=selected))
                self.assertTrue(launcher.build_inputs_match(selected, checkout_revision=selected))
                self.assertFalse(launcher.build_inputs_match(selected))

            with redirect_stdout(StringIO()):
                checkout = launcher.checkout_build_source(repository, selected[:12])
                self.assertEqual(git(checkout, "rev-parse", "HEAD"), selected)
                self.assertEqual(launcher.checkout_build_source(repository, "nightly"), checkout)
                self.assertEqual(git(checkout, "rev-parse", "HEAD"), nightly)
                self.assertEqual((checkout / "source.txt").read_text(), "nightly")
                with patch.object(launcher, "gh_json", side_effect=[child, [parent]]) as gh:
                    self.assertEqual(launcher.checkout_build_source(repository, "#81"), checkout)
                self.assertEqual(gh.call_args.args, (
                    "pulls?state=open&base=nightly&head=xxxcess%3Afeat%2Fassistant%2Bbench%23parent",
                ))
                self.assertEqual(git(checkout, "rev-parse", "HEAD"), selected)
                self.assertEqual((checkout / "source.txt").read_text(), "selected commit")
                self.assertEqual(git(repository, "rev-parse", "--abbrev-ref", "HEAD"), "editing")
                self.assertEqual(content.read_text(), "in-progress edits")

                (checkout / "source.txt").write_text("worktree edit")
                with self.assertRaisesRegex(ValueError, "worktree has local changes"):
                    launcher.checkout_build_source(repository, "nightly")
                self.assertEqual((checkout / "source.txt").read_text(), "worktree edit")


class StaleManagedWorktreeTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name).resolve()
        self.repository = self.directory / "editing checkout"
        self.repository.mkdir()
        self.checkout = self.repository / ".agent-scratch" / "worktrees" / "quick-start-source"
        self.git = launcher.git_at
        self.git(self.repository, "init", "--quiet", "-b", "editing")
        self.git(self.repository, "config", "user.name", "Quick Start Fixture")
        self.git(self.repository, "config", "user.email", "fixture@example.invalid")
        self.git(self.repository, "config", "commit.gpgsign", "false")
        self.git(self.repository, "config", "core.hooksPath", "/dev/null")
        (self.repository / "source.txt").write_text("committed source")
        self.git(self.repository, "add", "source.txt")
        self.git(self.repository, "commit", "--quiet", "-m", "source")
        self.revision = self.git(self.repository, "rev-parse", "HEAD")

    def add_worktree(self, checkout, *flags):
        self.git(self.repository, "worktree", "add", "--quiet", *flags, str(checkout), "HEAD")
        return launcher.git_path(checkout, "--absolute-git-dir")

    def select(self):
        with redirect_stdout(StringIO()):
            return launcher.checkout_build_source(self.repository, self.revision)

    def test_recreates_only_the_exact_missing_detached_worktree(self):
        unrelated = self.directory / "another worktree" / self.checkout.name
        unrelated_admin = self.add_worktree(unrelated, "--detach")
        unrelated_pointer = (unrelated_admin / "gitdir").read_bytes()
        self.add_worktree(self.checkout, "--detach")
        shutil.rmtree(unrelated)
        shutil.rmtree(self.checkout)

        self.assertEqual(self.select(), self.checkout)
        self.assertEqual(self.git(self.checkout, "rev-parse", "HEAD"), self.revision)
        self.assertEqual(self.git(self.checkout, "rev-parse", "--abbrev-ref", "HEAD"), "HEAD")
        self.assertEqual((self.checkout / "source.txt").read_text(), "committed source")
        self.assertEqual((unrelated_admin / "gitdir").read_bytes(), unrelated_pointer)
        self.assertFalse(unrelated.exists())

    def test_preserves_a_locked_missing_worktree(self):
        admin = self.add_worktree(self.checkout, "--detach")
        self.git(self.repository, "worktree", "lock", "--reason", "Keep this checkout", str(self.checkout))
        saved_lock = (admin / "locked").read_bytes()
        shutil.rmtree(self.checkout)

        with self.assertRaisesRegex(ValueError, "worktree is locked"):
            self.select()
        self.assertEqual((admin / "locked").read_bytes(), saved_lock)
        self.assertFalse(self.checkout.exists())

    def test_preserves_a_branched_missing_worktree(self):
        admin = self.add_worktree(self.checkout, "-b", "held-branch")
        saved_head = (admin / "HEAD").read_bytes()
        shutil.rmtree(self.checkout)

        with self.assertRaisesRegex(ValueError, "attached to a branch"):
            self.select()
        self.assertEqual((admin / "HEAD").read_bytes(), saved_head)
        self.assertFalse(self.checkout.exists())

    def test_preserves_staged_changes_even_with_an_inherited_clean_index(self):
        admin = self.add_worktree(self.checkout, "--detach")
        (self.checkout / "source.txt").write_text("saved staged work")
        self.git(self.checkout, "add", "source.txt")
        saved_index = (admin / "index").read_bytes()
        shutil.rmtree(self.checkout)

        with patch.dict(os.environ, {"GIT_INDEX_FILE": str(self.repository / ".git" / "index")}):
            with self.assertRaisesRegex(ValueError, "has staged changes"):
                self.select()
        self.assertEqual((admin / "index").read_bytes(), saved_index)
        self.assertFalse(self.checkout.exists())


class CachedBundleLaunchTest(unittest.TestCase):
    target = "x86_64-apple-darwin"
    revision = "a" * 40
    rune_revision = "b" * 40

    def setUp(self):
        resources = ExitStack()
        self.addCleanup(resources.close)
        directory = Path(resources.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.repository = directory / "main checkout"
        self.worktree = directory / "source worktree"
        self.worktree.mkdir()
        resources.enter_context(patch.object(Path, "home", return_value=directory / "user home"))
        self.profile = launcher.default_quick_start_profile(self.repository)
        self.output = self.repository / "target" / "native" / self.target / "debug"
        self.app = self.output / launcher.native.NATIVE_APP
        self.state = self.profile / ".fleetworks" / "local-backend" / "embedded"
        self.outer_receipt = self.output / launcher.native.NATIVE_MANIFEST
        self.embedded_receipt = self.app / "Contents" / "Resources" / "fleetworks-manifest.json"
        self.receipt = {
            "format": launcher.native.NATIVE_FORMAT,
            "workflow": "Fleetworks",
            "revision": self.revision,
            "target": self.target,
            "profile": "debug",
            "dirty": False,
            "version": "0.2.1",
            "rune_revision": self.rune_revision,
            "default_datasets": {"datasets": {"actor_catalog": {}}},
        }
        resources.enter_context(patch.object(launcher, "ROOT", self.worktree))
        resources.enter_context(patch.object(launcher, "REPOSITORY", self.repository))
        resources.enter_context(patch.object(launcher, "DEFAULT_PROFILE", self.profile))
        resources.enter_context(patch.object(launcher.native, "detect",
                                             return_value=SimpleNamespace(native_target=self.target)))
        resources.enter_context(patch.object(launcher.native, "locked_rune_revision",
                                             return_value=self.rune_revision))
        resources.enter_context(patch.object(launcher.native, "_verify_bundled_datasets"))
        resources.enter_context(patch.object(launcher, "quick_start_lock",
                                             return_value=nullcontext(Mock(spec=launcher.QuickStartRun))))
        resources.enter_context(patch.object(launcher, "require_no_other_app"))
        resources.enter_context(patch.object(launcher, "bundle_pid", return_value=None))
        resources.enter_context(patch.object(launcher, "embedded_running", return_value=True))
        resources.enter_context(patch.object(launcher, "sync_inbox", side_effect=AssertionError("unexpected pack sync")))
        self.inputs = resources.enter_context(patch.object(launcher, "build_inputs_match", return_value=False))
        self.prompt = resources.enter_context(patch.object(launcher, "prompt_source",
                                                           side_effect=AssertionError("unexpected source prompt")))
        self.source = resources.enter_context(patch.object(launcher, "prepare_source",
                                                           side_effect=AssertionError("unexpected source build")))
        self.artifact = resources.enter_context(patch.object(launcher, "prepare_artifact",
                                                             side_effect=AssertionError("unexpected download")))
        self.open_app = resources.enter_context(patch.object(launcher, "open_app", return_value=(12, self.state)))

    def write_cached_bundle(self):
        files = {}
        for name in (launcher.DESKTOP, launcher.COMPANION, "Contents/Info.plist"):
            path = self.app / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
            if name != "Contents/Info.plist":
                path.chmod(0o700)
            files[name] = launcher.native.sha256(path)
        self.receipt["files"] = files
        self.receipt["companion"] = {"relative_path": launcher.COMPANION, "sha256": files[launcher.COMPANION]}
        relative = launcher.native._inbox_pack_path(self.target)
        qa = launcher.qa
        machine = qa.TARGETS[self.target][1]
        header = bytes.fromhex("cffaedfe") + machine.to_bytes(4, "little")
        pack_files = {}
        pins = {}
        for name in (qa.WORKER, "lib/libtorch_cpu.dylib", "lib/libc10.dylib",
                     *qa.GENERATOR_FILES[qa.DEFAULT_CHAT_MODEL]):
            path = self.app / relative / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode() if name in qa.GENERATOR_PATHS else header)
            path.chmod(0o755 if name == qa.WORKER else 0o644)
            pack_files[name] = files[f"{relative}/{name}"] = launcher.native.sha256(path)
            if name in qa.GENERATOR_PATHS:
                pins[name] = path.stat().st_size, pack_files[name]
        pin_patch = patch.dict(qa.GENERATOR_FILES, {qa.DEFAULT_CHAT_MODEL: pins})
        pin_patch.start()
        self.addCleanup(pin_patch.stop)
        manifest = self.app / relative / qa.MANIFEST
        manifest.write_text(json.dumps({
            "protocol": 1, "target": self.target, "model_revision": qa.GENERATOR_REVISION,
            "files": pack_files,
        }))
        files[f"{relative}/{qa.MANIFEST}"] = launcher.native.sha256(manifest)
        self.receipt["inbox_qa_pack"] = {
            "relative_path": relative, "model_target": "gpt2-small",
            "archive_sha256": "d" * 64, "manifest_sha256": files[f"{relative}/{launcher.qa.MANIFEST}"],
        }
        self.write_receipts(self.receipt)

    def write_receipts(self, receipt):
        for path in (self.outer_receipt, self.embedded_receipt):
            path.write_text(json.dumps(receipt))

    def launch(self, *flags):
        with patch.object(sys, "argv", [
            "quick-start", "--profile", "debug", *flags,
        ]), redirect_stdout(StringIO()):
            launcher.main()

    def test_apple_silicon_install_upgrade_and_restore_preserve_verified_pack(self):
        self.target = self.receipt["target"] = "aarch64-apple-darwin"
        self.write_cached_bundle()
        installed = self.output.parent / "installed"
        staged = self.output.parent / "upgrade"
        shutil.copytree(self.output, staged)
        companion = staged / launcher.native.NATIVE_APP / launcher.COMPANION
        companion.write_text("new companion")
        updated = launcher.read_receipt(staged / launcher.native.NATIVE_MANIFEST)
        updated["revision"] = "c" * 40
        updated["files"][launcher.COMPANION] = launcher.native.sha256(companion)
        updated["companion"]["sha256"] = updated["files"][launcher.COMPANION]
        for path in (self.outer_receipt, self.embedded_receipt):
            (staged / path.relative_to(self.output)).write_text(json.dumps(updated))
        # The exchange leaves the prior complete pair in staging. Revalidate it
        # through the ordinary publication path before the temporary tree exits.
        for source, expected in ((self.output, self.receipt), (staged, updated), (staged, self.receipt)):
            app, current = launcher.existing_app(installed)
            run = Mock(spec=launcher.QuickStartRun)
            launcher.publish_app(source, installed, app, current, self.target, run,
                                 profile="debug", revision=expected["revision"])
            run.begin_publication.assert_called_once()
            self.assertEqual(launcher.existing_app(installed), (app, expected))
            launcher.validate_installed_output(installed, app, expected, self.target)

    def test_cached_worker_requires_execute_permission_even_when_digest_matches(self):
        self.write_cached_bundle()
        worker = self.app / self.receipt["inbox_qa_pack"]["relative_path"] / launcher.qa.WORKER
        worker.chmod(0o644)
        with self.assertRaisesRegex(ValueError, "not executable"):
            launcher.check_bundle(self.app, self.receipt, self.target)

    def test_rejected_pack_upgrade_keeps_previous_app_and_receipt(self):
        self.write_cached_bundle()
        qa = launcher.qa
        relative = self.receipt["inbox_qa_pack"]["relative_path"]
        model_file = next(iter(qa.GENERATOR_FILES[qa.DEFAULT_CHAT_MODEL]))
        for name, reason in ((qa.WORKER, "does not match"), (model_file, "pinned generator digest")):
            with self.subTest(component=name):
                staged = self.output.parent / Path(name).name
                shutil.copytree(self.output, staged)
                candidate = staged / launcher.native.NATIVE_APP
                pack = candidate / relative
                # Recompute both receipts. The target and model pins must still hold.
                item = pack / name
                item.write_bytes(b"wrong architecture or model")
                inner = pack / qa.MANIFEST
                data = json.loads(inner.read_text())
                data["files"][name] = launcher.native.sha256(item)
                inner.write_text(json.dumps(data))
                receipt = launcher.read_receipt(staged / launcher.native.NATIVE_MANIFEST)
                receipt["files"][f"{relative}/{name}"] = data["files"][name]
                receipt["files"][f"{relative}/{qa.MANIFEST}"] = launcher.native.sha256(inner)
                receipt["inbox_qa_pack"]["manifest_sha256"] = launcher.native.sha256(inner)
                for path in (self.outer_receipt, self.embedded_receipt):
                    (staged / path.relative_to(self.output)).write_text(json.dumps(receipt))
                run = Mock(spec=launcher.QuickStartRun)
                with self.assertRaisesRegex(ValueError, reason):
                    launcher.publish_app(staged, self.output, self.app, self.receipt, self.target,
                                         run, profile="debug", restart_profile=self.profile)
                run.begin_publication.assert_not_called()
                self.assertEqual(launcher.read_receipt(self.outer_receipt), self.receipt)
                launcher.check_bundle(self.app, self.receipt, self.target)

    def test_interrupted_exchange_reopens_one_complete_pair_repeatedly(self):
        self.write_cached_bundle()
        staged = self.output.parent / "staged"
        shutil.copytree(self.output, staged)
        old_revision = self.revision
        self.receipt["revision"] = "c" * 40
        desktop = staged / launcher.native.NATIVE_APP / launcher.DESKTOP
        desktop.write_text("new desktop")
        self.receipt["files"][launcher.DESKTOP] = launcher.native.sha256(desktop)
        for path in (self.outer_receipt, self.embedded_receipt):
            (staged / path.relative_to(self.output)).write_text(json.dumps(self.receipt))
        self.inputs.return_value = True
        program = dedent("""
            import os
            from pathlib import Path
            import sys
            import fleetworks_quick_start as launcher

            if sys.argv[1] == "after":
                launcher.exchange_bundles(Path(sys.argv[2]), Path(sys.argv[3]))
            os._exit(73)
        """)
        for phase, revision in (("before", old_revision), ("after", self.receipt["revision"])):
            with self.subTest(phase=phase), patch.object(launcher, "git_at", return_value=revision):
                child = subprocess.run([sys.executable, "-B", "-c", program, phase, staged, self.output],
                                       cwd=Path(__file__).resolve().parent)
                self.assertEqual(child.returncode, 73)
                for _ in range(2):
                    self.launch()
                    self.assertEqual(launcher.read_receipt(self.outer_receipt)["revision"], revision)
                    self.assertEqual(launcher.read_receipt(self.embedded_receipt)["revision"], revision)
        self.assertEqual(self.open_app.call_count, 4)

    def test_exchange_failure_leaves_installed_pair_in_place(self):
        self.write_cached_bundle()
        with self.assertRaises(OSError):
            launcher.exchange_bundles(self.output.parent / "missing", self.output)
        launcher.validate_installed_output(self.output, self.app, launcher.read_receipt(self.outer_receipt),
                                           self.target)

    def test_default_launch_opens_the_verified_main_checkout_bundle(self):
        self.write_cached_bundle()
        self.inputs.return_value = True
        with patch.object(launcher, "git_at", return_value=self.revision):
            self.launch()
        self.prompt.assert_not_called()
        self.source.assert_not_called()
        self.artifact.assert_not_called()
        self.inputs.assert_called_once_with(self.revision, checkout_revision=self.revision)
        self.open_app.assert_called_once_with(self.app, self.profile, start_embedded=False)

    def test_explicit_profile_keeps_using_the_old_directory(self):
        legacy = self.repository / ".agent-scratch" / "native-quick-start-profile"
        legacy.mkdir(parents=True, mode=0o700)
        marker = legacy / "fixture"
        marker.write_text("existing profile")
        self.write_cached_bundle()
        self.inputs.return_value = True
        with patch.object(launcher, "git_at", return_value=self.revision):
            self.launch("--profile-dir", str(legacy))
        self.open_app.assert_called_once_with(self.app, legacy, start_embedded=False)
        self.assertEqual(marker.read_text(), "existing profile")
        self.assertFalse(self.profile.exists())

    def test_stale_cache_builds_the_committed_invoking_worktree_head(self):
        class BuildSelected(Exception):
            pass

        self.write_cached_bundle()
        current = "c" * 40
        with patch.object(launcher, "git_at", return_value=current) as git, \
                patch.object(launcher, "checkout_build_source", side_effect=BuildSelected) as checkout:
            with self.assertRaises(BuildSelected):
                self.launch()
        git.assert_called_once_with(self.worktree, "rev-parse", "--verify", "HEAD^{commit}")
        self.inputs.assert_called_once_with(self.revision, checkout_revision=current)
        checkout.assert_called_once_with(self.repository, current)
        self.prompt.assert_not_called()
        self.open_app.assert_not_called()

    def test_default_launch_prompts_for_missing_or_incompatible_bundle(self):
        class SourcePrompt(Exception):
            pass

        self.prompt.side_effect = SourcePrompt
        with self.assertRaises(SourcePrompt):
            self.launch()
        self.write_cached_bundle()
        incompatible = [{"dirty": True}, {"target": "aarch64-apple-darwin"},
                        {"profile": "release"}, {"rune_revision": "c" * 40}]
        for fields in incompatible:
            with self.subTest(fields=fields), self.assertRaises(SourcePrompt):
                self.write_receipts({**self.receipt, **fields})
                self.launch()
        self.assertEqual(self.prompt.call_count, len(incompatible) + 1)
        self.open_app.assert_not_called()

    def test_default_launch_checks_bundle_file_digests(self):
        self.write_cached_bundle()
        (self.app / launcher.COMPANION).write_text("changed executable")
        self.inputs.return_value = True
        with patch.object(launcher, "git_at", return_value=self.revision), \
                redirect_stderr(StringIO()) as errors, self.assertRaises(SystemExit) as exit_error:
            self.launch()
        self.assertEqual(exit_error.exception.code, 1)
        self.assertIn("does not match its manifest", errors.getvalue())
        self.open_app.assert_not_called()

    def test_explicit_reuse_requires_matching_checkout_inputs(self):
        self.write_cached_bundle()
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit) as exit_error:
            self.launch("--reuse-bundle")
        self.assertEqual(exit_error.exception.code, 1)
        self.inputs.assert_called_once_with(self.revision)
        self.prompt.assert_not_called()
        self.open_app.assert_not_called()

    def test_explicit_selection_takes_precedence_over_compatible_cache(self):
        class ExplicitSelection(Exception):
            pass

        self.write_cached_bundle()
        self.source.side_effect = self.artifact.side_effect = ExplicitSelection
        for flags, selected in [(("--source-dir", str(self.worktree)), self.source),
                                (("--app-artifact", "42"), self.artifact)]:
            with self.subTest(flags=flags), self.assertRaises(ExplicitSelection):
                self.launch(*flags)
            selected.assert_called_once()
        self.prompt.assert_not_called()
        self.open_app.assert_not_called()


def inbox_artifact_fixture(target, *, smoke_attempt=1, smoke_digest=None, provide_smoke=True,
                           archive_digest=None):
    revision = "a" * 40
    run_id = 23456
    run = {"id": run_id, "head_sha": revision, "status": "completed", "conclusion": "failure",
           "path": ".github/workflows/fleetworks.yml", "run_attempt": smoke_attempt}
    run_info = {"id": run_id, "head_sha": revision, "head_repository_id": 23, "repository_id": 23}
    receipt = {"target": target, "source_sha": revision, "run_id": str(run_id), "run_attempt": 1,
               "archive_bytes": 4, "archive_sha256": archive_digest or "b" * 64, "manifest_sha256": "c" * 64}
    report = {"target": target, "source_sha": revision, "runtime": "embedded-unix-socket",
              "transport_attestation": {"transport": "embedded-unix-socket", "socket_family": "unix",
                                        "socket_type": "stream", "protocol_version": 2,
                                        "min_protocol_version": 2, "dataset_upload_chunk_bytes": 262144,
                                        "dataset_upload_window": 4},
              "terminal_state": "answered", "terminal_events": 1, "model_pid_count": 1,
              "cancelled_terminal_state": "canceled", "cancelled_terminal_events": 1,
              "generated_dialogue": True}
    pack = {"id": 1, "workflow_run": run_info, "expired": False, "digest": "sha256:" + "d" * 64,
            "name": f"Fleetworks-Inbox-QA-Pack-{target}-{revision}-{run_id}.1"}
    smoke = {**pack, "id": 2,
             "name": f"Fleetworks-Inbox-QA-Embedded-{target}-{revision}-{run_id}.{smoke_attempt}"}
    endpoints = {"actions/artifacts/1": pack, "actions/artifacts/2": smoke, f"actions/runs/{run_id}": run}

    def gh_json(endpoint):
        if endpoint.startswith(f"actions/runs/{run_id}/artifacts?name="):
            return {"artifacts": [smoke] if provide_smoke and endpoint.endswith(smoke["name"]) else []}
        return endpoints[endpoint]

    @contextmanager
    def download(artifact, temporary, limit):
        with BytesIO() as stream:
            with ZipFile(stream, "w") as outer:
                if artifact == smoke:
                    smoke_receipt = receipt if smoke_digest is None else {**receipt, "archive_sha256": smoke_digest}
                    outer.writestr(f"pack-digests-{target}.json", json.dumps(smoke_receipt))
                    outer.writestr(f"embedded-{target}.json", json.dumps(report))
                else:
                    outer.writestr(f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz", b"pack")
                    outer.writestr("digests.json", json.dumps(receipt))
            with ZipFile(stream) as outer:
                yield outer

    return gh_json, download, receipt


class EmbeddedLaunchTest(unittest.TestCase):
    app = Path("/fixture checkout/target/Fleetworks.app")
    profile = Path("/fixture checkout/isolated profile")
    state = profile / ".fleetworks" / "local-backend" / "embedded"

    def test_fresh_interactive_launch_leaves_folder_selection_to_the_app(self):
        with patch.object(launcher, "app_pid", side_effect=[None, 42]), \
                patch.object(launcher, "require_no_other_app"), \
                patch.object(launcher, "bundle_pid", return_value=None), \
                patch.object(launcher, "embedded_running") as running, \
                patch.object(launcher.subprocess, "run") as run, redirect_stdout(StringIO()):
            self.assertEqual(launcher.open_app(self.app, self.profile, start_embedded=False), (42, self.state))
        run.assert_called_once_with(
            ["open", "--env", f"CFFIXED_USER_HOME={self.profile}", "--env", f"HOME={self.profile}",
             str(self.app), "--args", "--local-backend-bin", str(self.app / launcher.COMPANION)],
            check=True, timeout=30,
        )
        running.assert_not_called()

    def test_fresh_launch_passes_the_native_startup_argument(self):
        with patch.object(launcher, "app_pid", side_effect=[None, 42]), \
                patch.object(launcher, "require_no_other_app"), \
                patch.object(launcher, "bundle_pid", return_value=None), \
                patch.object(launcher, "embedded_running", return_value=True) as running, \
                patch.object(launcher.subprocess, "run") as run, redirect_stdout(StringIO()):
            self.assertEqual(launcher.open_app(self.app, self.profile, start_embedded=True), (42, self.state))
        run.assert_called_once_with(
            ["open", "--env", f"CFFIXED_USER_HOME={self.profile}", "--env", f"HOME={self.profile}",
             str(self.app), "--args", "--local-backend-bin", str(self.app / launcher.COMPANION),
             "--start-embedded"],
            check=True, timeout=30,
        )
        running.assert_called_once_with(self.app, 42, self.state)

    def test_running_embedded_profile_is_reused(self):
        with patch.object(launcher, "app_pid", return_value=42), \
                patch.object(launcher, "executable_pid", return_value=43), \
                patch.object(launcher, "embedded_running", return_value=True), \
                patch.object(launcher, "close_app") as close, \
                patch.object(launcher.subprocess, "run") as run, redirect_stdout(StringIO()):
            self.assertEqual(launcher.open_app(self.app, self.profile, start_embedded=True), (42, self.state))
        close.assert_not_called()
        run.assert_not_called()

    def test_running_without_embedded_restarts_the_selected_profile(self):
        with patch.object(launcher, "app_pid", side_effect=[42, 44]), \
                patch.object(launcher, "executable_pid", return_value=None), \
                patch.object(launcher, "close_app") as close, \
                patch.object(launcher, "require_no_other_app"), \
                patch.object(launcher, "bundle_pid", return_value=None), \
                patch.object(launcher, "embedded_running", return_value=True), \
                patch.object(launcher.subprocess, "run") as run, redirect_stdout(StringIO()):
            self.assertEqual(launcher.open_app(self.app, self.profile, start_embedded=True), (44, self.state))
        close.assert_called_once_with(self.app, self.profile)
        self.assertEqual(run.call_args.args[0][-1], "--start-embedded")

    def test_interactive_launch_leaves_another_profiles_idle_window_running(self):
        with patch.object(launcher, "app_pid", return_value=42), \
                patch.object(launcher, "app_profile_matches", return_value=False), \
                patch.object(launcher.subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "different profile"):
                launcher.open_app(self.app, self.profile, start_embedded=False)
        run.assert_not_called()

    def test_interactive_launch_reuses_a_profile_connected_to_a_saved_folder(self):
        with patch.object(launcher, "app_pid", return_value=42), \
                patch.object(launcher, "app_profile_matches", return_value=True) as matches, \
                patch.object(launcher, "executable_pid", return_value=43), \
                patch.object(launcher, "embedded_running", return_value=False) as default_companion, \
                patch.object(launcher.subprocess, "run") as run, redirect_stdout(StringIO()):
            self.assertEqual(launcher.open_app(self.app, self.profile, start_embedded=False), (42, self.state))
        matches.assert_called_once_with(42, self.profile)
        default_companion.assert_not_called()
        run.assert_not_called()


class InboxArtifactTest(unittest.TestCase):
    def test_pack_compatibility_ignores_setup_documentation(self):
        revision = "a" * 40
        with patch.object(launcher, "command", side_effect=["deploy/inbox-qa.md", ""]):
            self.assertTrue(launcher.build_inputs_match(revision, local_desktop=True))
        with patch.object(launcher, "command", side_effect=["services/api-host/src/qa_worker.rs", ""]):
            self.assertFalse(launcher.build_inputs_match(revision, local_desktop=True))

    def test_build_inputs_match_ignores_opencode_and_non_packaged_qa_scripts(self):
        revision = "a" * 40
        non_app_paths = [
            ".opencode/skills/argos-testing/SKILL.md",
            ".opencode/tests/tools-registry.test.mjs",
            "scripts/fleetworks_qa_linux_gui.py",
            "scripts/fleetworks_qa_ipc_observer.py",
            "scripts/test_fleetworks_qa_linux_gui.py",
            "scripts/fleetworks_workstation_bench.py",
            "scripts/test_fleetworks_workstation_bench.py",
            "scripts/fleetworks_network_smoke.py",
            "scripts/fleetworks_preview_profile.py",
            "scripts/test_fleetworks_network_smoke.py",
            "scripts/fleetworks_reset_local_data.py",
        ]
        diff_output = "\n".join(non_app_paths)
        with patch.object(launcher, "command", side_effect=[diff_output, ""]):
            self.assertTrue(launcher.build_inputs_match(revision))
        with patch.object(launcher, "command", side_effect=[diff_output, ""]):
            self.assertTrue(launcher.build_inputs_match(revision, local_desktop=True))
        with patch.object(launcher, "command", side_effect=[diff_output + "\ncrates/fleetworks-contracts/src/lib.rs", ""]):
            self.assertFalse(launcher.build_inputs_match(revision))

    def exercise_install(self, target, *, smoke_attempt=1, smoke_digest=None, provide_smoke=True):
        gh_json, download, receipt = inbox_artifact_fixture(
            target, smoke_attempt=smoke_attempt, smoke_digest=smoke_digest, provide_smoke=provide_smoke,
        )
        with tempfile.TemporaryDirectory() as temporary:
            profile = Path(temporary).resolve()
            state = profile / "state"
            state.mkdir(mode=0o700)
            with patch.object(launcher, "gh_json", gh_json), patch.object(launcher, "download_artifact", download), \
                    patch.object(launcher, "build_inputs_match", return_value=True), \
                    patch.object(launcher.qa, "install") as install:
                with self.assertRaisesRegex(ValueError, "successful Fleetworks run"):
                    launcher.artifact_metadata(1, target, ("Fleetworks-Inbox-QA-Pack",))
                try:
                    launcher.install_inbox(1, target, profile, state)
                except ValueError:
                    install.assert_not_called()
                    raise
                install.assert_called_once()
                admitted = install.call_args.args[0]
                self.assertEqual(admitted.target, target)
                self.assertEqual(admitted.state_dir, state)
                self.assertEqual(admitted.archive_sha256, receipt["archive_sha256"])
                self.assertEqual(admitted.manifest_sha256, receipt["manifest_sha256"])

    def test_verified_platform_pack_can_install_when_another_ci_job_failed(self):
        for target in ("x86_64-apple-darwin", "aarch64-apple-darwin"):
            with self.subTest(target=target):
                self.exercise_install(target)

    def test_verified_rerun_can_use_pack_from_an_earlier_attempt(self):
        self.exercise_install("x86_64-apple-darwin", smoke_attempt=2)

    def test_pack_without_platform_smoke_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "No verified Embedded Inbox smoke receipt"):
            self.exercise_install("x86_64-apple-darwin", provide_smoke=False)

    def test_pack_with_different_smoke_digest_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "do not match the verified Embedded smoke"):
            self.exercise_install("x86_64-apple-darwin", smoke_digest="e" * 64)


class AutomaticInboxTest(unittest.TestCase):
    target = "x86_64-apple-darwin"
    revision = "a" * 40

    def setUp(self):
        resources = ExitStack()
        self.addCleanup(resources.close)
        directory = Path(resources.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.profile = directory / "profile"
        self.profile.mkdir(mode=0o700)
        self.state = self.profile / ".fleetworks" / "local-backend" / "embedded"
        for parent in (self.state.parent.parent, self.state.parent, self.state):
            parent.mkdir(mode=0o700)
        self.output = directory / "debug"
        self.app = self.output / launcher.native.NATIVE_APP
        self.app.mkdir(parents=True)
        self.receipt = {
            "workflow": launcher.SOURCE_WORKFLOW,
            "revision": self.revision,
            "profile": "debug",
            "dirty": False,
            "version": "0.2.1",
        }
        (self.output / launcher.native.NATIVE_MANIFEST).write_text(json.dumps(self.receipt))

    def sync(self):
        return launcher.sync_inbox(self.target, self.revision, self.profile, self.state)

    def test_unavailable_candidates_leave_the_existing_pointer_untouched(self):
        pointer = self.state / "qa-pack.json"
        previous = {"root": str(self.profile / "qa-pack-7"), "manifest_sha256": "b" * 64}
        pointer.write_text(json.dumps(previous))
        pointer.chmod(0o600)
        unavailable = (
            (subprocess.CalledProcessError(1, "gh api"), None),
            (None, ValueError("No verified Embedded Inbox smoke receipt")),
        )
        for discovery_error, install_error in unavailable:
            with self.subTest(discovery=discovery_error, install=install_error), \
                    patch.object(launcher, "discover_inbox_artifacts", return_value=iter([8]),
                                 side_effect=discovery_error), \
                    patch.object(launcher, "install_inbox", side_effect=install_error) as install, \
                    redirect_stdout(StringIO()):
                self.assertFalse(self.sync())
                self.assertEqual(json.loads(pointer.read_text()), previous)
                if discovery_error is not None:
                    install.assert_not_called()
                else:
                    self.assertEqual([entry.args[0] for entry in install.call_args_list], [8])

    def test_sync_advances_past_unverified_candidate(self):
        with patch.object(launcher, "discover_inbox_artifacts", return_value=iter([8, 9])), \
                patch.object(launcher, "install_inbox", side_effect=[ValueError("smoke did not match"), None]) as install, \
                redirect_stdout(StringIO()):
            self.assertTrue(self.sync())
        self.assertEqual([entry.args[0] for entry in install.call_args_list], [8, 9])
        self.assertTrue(all(entry.kwargs.get("automatic") is True for entry in install.call_args_list))

    def write_pointer(self, identity, digest):
        pack = self.profile / f"qa-pack-{identity}"
        pack.mkdir(mode=0o700)
        pointer = self.state / "qa-pack.json"
        configuration = {"root": str(pack), "manifest_sha256": digest}
        pointer.write_text(json.dumps(configuration))
        pointer.chmod(0o600)
        return pointer, configuration

    def test_verified_identical_digest_does_not_download_or_replace_the_pack(self):
        gh_json, download, receipt = inbox_artifact_fixture(self.target)
        pointer, previous = self.write_pointer(7, receipt["manifest_sha256"])
        with patch.object(launcher, "gh_json", gh_json), \
                patch.object(launcher, "download_artifact", wraps=download) as acquire, \
                patch.object(launcher, "build_inputs_match", return_value=True), \
                patch.object(launcher.qa, "verify_directory") as verify, \
                patch.object(launcher.qa, "install") as install:
            self.assertFalse(launcher.install_inbox(
                1, self.target, self.profile, self.state, automatic=True,
            ))
        self.assertEqual([entry.args[0]["id"] for entry in acquire.call_args_list], [2])
        verify.assert_called_once_with(Path(previous["root"]), self.target, receipt["manifest_sha256"])
        install.assert_not_called()
        self.assertEqual(json.loads(pointer.read_text()), previous)
        self.assertFalse((self.profile / "qa-pack-1").exists())

    def test_automatic_replacement_waits_for_the_smoke_and_archive_verification(self):
        pointer, previous = self.write_pointer(7, "e" * 64)
        correct_archive = hashlib.sha256(b"pack").hexdigest()
        for archive_digest, smoke_digest, fail_manifest, error in [
            ("b" * 64, "d" * 64, False, "do not match the verified Embedded smoke"),
            ("b" * 64, None, False, "pack archive SHA-256 mismatch"),
            (correct_archive, None, True, "pack manifest SHA-256 mismatch"),
            (correct_archive, None, False, None),
        ]:
            with self.subTest(archive_digest=archive_digest, smoke_digest=smoke_digest,
                              fail_manifest=fail_manifest):
                gh_json, download, receipt = inbox_artifact_fixture(
                    self.target, archive_digest=archive_digest, smoke_digest=smoke_digest,
                )

                def verify(root, target, digest):
                    self.assertEqual(json.loads(pointer.read_text()), previous)
                    self.assertEqual(target, self.target)
                    self.assertEqual(digest, receipt["manifest_sha256"])
                    if fail_manifest:
                        raise ValueError("pack manifest SHA-256 mismatch")
                    return {"target": target, "model_revision": launcher.qa.MODEL_REVISION, "files": {}}

                with patch.object(launcher, "gh_json", gh_json), \
                        patch.object(launcher, "download_artifact", download), \
                        patch.object(launcher, "build_inputs_match", return_value=True), \
                        patch.object(launcher, "reserve_space"), \
                        patch.object(launcher.qa, "extract") as extract, \
                        patch.object(launcher.qa, "verify_directory", side_effect=verify) as verified:
                    if error:
                        with self.assertRaisesRegex(ValueError, error):
                            launcher.install_inbox(1, self.target, self.profile, self.state, automatic=True)
                        self.assertEqual(extract.call_count, int(fail_manifest))
                        self.assertEqual(verified.call_count, int(fail_manifest))
                        self.assertEqual(json.loads(pointer.read_text()), previous)
                        self.assertFalse((self.profile / "qa-pack-1").exists())
                    else:
                        self.assertTrue(launcher.install_inbox(
                            1, self.target, self.profile, self.state, automatic=True,
                        ))
                        extract.assert_called_once()
                        verified.assert_called()
                        self.assertEqual(json.loads(pointer.read_text()), {
                            "root": str(self.profile / "qa-pack-1"),
                            "manifest_sha256": receipt["manifest_sha256"],
                        })
                        self.assertEqual(pointer.stat().st_mode & 0o777, 0o600)
                        self.assertTrue(Path(previous["root"]).is_dir())

    def test_running_profile_rejects_an_explicit_switch_before_pack_download(self):
        gh_json, download, _ = inbox_artifact_fixture(self.target)
        pointer, previous = self.write_pointer(7, "e" * 64)
        with patch.object(launcher, "gh_json", gh_json), \
                patch.object(launcher, "download_artifact", wraps=download) as acquire, \
                patch.object(launcher, "build_inputs_match", return_value=True), \
                patch.object(launcher.qa, "install") as install:
            with self.assertRaisesRegex(ValueError, "Quit Fleetworks before switching"):
                launcher.install_inbox(1, self.target, self.profile, self.state, replace_existing=False)
        self.assertEqual([entry.args[0]["id"] for entry in acquire.call_args_list], [2])
        install.assert_not_called()
        self.assertEqual(json.loads(pointer.read_text()), previous)

    def test_cached_installation_is_adopted_only_after_directory_verification(self):
        gh_json, download, receipt = inbox_artifact_fixture(self.target)
        pointer, previous = self.write_pointer(7, "e" * 64)
        cached = self.profile / "qa-pack-1"
        cached.mkdir(mode=0o700)
        with patch.object(launcher, "gh_json", gh_json), \
                patch.object(launcher, "download_artifact", wraps=download) as acquire, \
                patch.object(launcher, "build_inputs_match", return_value=True), \
                patch.object(launcher.qa, "verify_directory", side_effect=[
                    ValueError("pack manifest SHA-256 mismatch"), None,
                ]) as verify, \
                patch.object(launcher.qa, "install") as install:
            with self.assertRaisesRegex(ValueError, "pack manifest SHA-256 mismatch"):
                launcher.install_inbox(1, self.target, self.profile, self.state, automatic=True)
            self.assertEqual(json.loads(pointer.read_text()), previous)
            self.assertTrue(launcher.install_inbox(1, self.target, self.profile, self.state, automatic=True))
        self.assertEqual([entry.args for entry in verify.call_args_list],
                         [(cached, self.target, receipt["manifest_sha256"])] * 2)
        self.assertEqual([entry.args[0]["id"] for entry in acquire.call_args_list], [2, 2])
        install.assert_not_called()
        self.assertEqual(json.loads(pointer.read_text()), {
            "root": str(cached), "manifest_sha256": receipt["manifest_sha256"],
        })

    def test_discovery_prioritizes_exact_source_and_only_lists_bounded_compatible_runs(self):
        compatible = "b" * 40
        incompatible = "c" * 40

        def run(identity, revision, created, *, repository=launcher.REPO, status="completed"):
            return {
                "id": identity, "path": ".github/workflows/fleetworks.yml", "status": status,
                "head_sha": revision, "run_attempt": 2, "created_at": f"2026-11-26T{created:02}:00:00Z",
                "repository": {"full_name": launcher.REPO},
                "head_repository": {"full_name": repository},
            }

        exact = run(31, self.revision, 9)
        exact_older = run(30, self.revision, 8)
        matching = run(24, compatible, 10)
        other = run(25, incompatible, 11)
        fork = run(26, self.revision, 12, repository="someone/fork")

        def artifact(identity, run, attempt, *, target=self.target, expired=False):
            return {
                "id": identity, "expired": expired,
                "name": f"Fleetworks-Inbox-QA-Pack-{target}-{run['head_sha']}-{run['id']}.{attempt}",
            }

        exact_listing = (
            "actions/workflows/fleetworks.yml/runs?status=completed"
            f"&head_sha={self.revision}&per_page=6"
        )
        recent_listing = "actions/workflows/fleetworks.yml/runs?status=completed&per_page=16"
        endpoints = {
            exact_listing: {"workflow_runs": [exact_older, fork, exact]},
            recent_listing: {"workflow_runs": [other, matching, exact, exact_older]},
            "actions/runs/31/artifacts?per_page=100": {"artifacts": [
                artifact(1, exact, 1), artifact(2, exact, 2),
                artifact(3, exact, 3),
                artifact(4, exact, 2, target="aarch64-apple-darwin"),
                artifact(5, exact, 2, expired=True),
            ]},
            "actions/runs/30/artifacts?per_page=100": {"artifacts": []},
            "actions/runs/24/artifacts?per_page=100": {"artifacts": [artifact(6, matching, 2)]},
        }
        with patch.object(launcher, "gh_json", side_effect=endpoints.__getitem__) as gh, \
                patch.object(launcher, "build_inputs_match",
                             side_effect=lambda revision, **kwargs: revision != incompatible):
            found = iter(launcher.discover_inbox_artifacts(self.target, self.revision))
            self.assertEqual(next(found), 2)
            self.assertNotIn(recent_listing, [entry.args[0] for entry in gh.call_args_list])
            self.assertEqual(list(found), [1, 6])
        self.assertEqual(set(entry.args[0] for entry in gh.call_args_list), set(endpoints))
        self.assertEqual(gh.call_count, len(endpoints))

    def run_launch(self, flags, *, running=False, fresh=False, manual_start=False):
        events = []
        embedded_active = running
        if fresh:
            self.state.rmdir()

        def open_app(app, profile, *, start_embedded):
            nonlocal embedded_active
            self.assertEqual((app, profile), (self.app, self.profile))
            self.assertEqual(start_embedded, "--start-embedded" in flags)
            events.append("open")
            if fresh:
                self.assertFalse(self.state.exists(), "Quick Start must leave state creation to the companion")
                if start_embedded:
                    self.state.mkdir(mode=0o700)
            embedded_active = embedded_active or start_embedded
            return 12, self.state

        def wait_for(check, _message, *, timeout):
            nonlocal embedded_active
            self.assertTrue(manual_start, "Unexpected wait for a manual folder selection")
            self.assertEqual(timeout, launcher.MANUAL_EMBEDDED_START_SECONDS)
            self.assertFalse(check())
            events.append("choose-default")
            self.state.mkdir(mode=0o700)
            embedded_active = True
            return check()

        pid = 12 if running else None
        info = SimpleNamespace(native_target=self.target)
        with patch.object(sys, "argv", [
            "quick-start", "--reuse-bundle", "--output", str(self.output),
            "--profile-dir", str(self.profile), *flags,
        ]), patch.object(launcher.native, "detect", return_value=info), \
                patch.object(launcher.native, "native_output", return_value=self.output), \
                patch.object(launcher, "quick_start_lock", return_value=nullcontext(Mock(spec=launcher.QuickStartRun))), \
                patch.object(launcher, "require_no_other_app"), \
                patch.object(launcher, "prepare_app", return_value=self.app), \
                patch.object(launcher, "app_pid", return_value=pid), \
                patch.object(launcher, "bundle_pid", return_value=pid), \
                patch.object(launcher, "executable_pid", return_value=pid), \
                patch.object(launcher, "app_profile_matches", return_value=True), \
                patch.object(launcher, "embedded_running", side_effect=lambda *_args: embedded_active), \
                patch.object(launcher, "close_app") as close, \
                patch.object(launcher, "sync_inbox", side_effect=lambda *args, **kwargs: events.append("sync") or True) as sync, \
                patch.object(launcher, "install_inbox", side_effect=lambda *args, **kwargs: events.append("explicit")) as install, \
                patch.object(launcher, "open_app", side_effect=open_app), \
                patch.object(launcher, "wait_for", side_effect=wait_for), \
                redirect_stdout(StringIO()):
            launcher.main()
        close.assert_not_called()
        return events, sync, install

    def test_default_sync_precedes_launch_only_for_a_stopped_profile(self):
        stopped, sync, _ = self.run_launch(["--start-embedded"])
        self.assertEqual(stopped, ["sync", "open"])
        sync.assert_called_once()
        self.assertIn(self.revision, sync.call_args.args)
        self.assertIn(self.profile, sync.call_args.args)

        active, sync, _ = self.run_launch(["--start-embedded"], running=True)
        self.assertEqual(active, ["open"])
        sync.assert_not_called()

    def test_interactive_launch_opens_without_checking_default_state(self):
        is_dir = Path.is_dir

        def check(path):
            self.assertNotEqual(path, self.state)
            return is_dir(path)

        with patch.object(Path, "is_dir", check):
            events, sync, install = self.run_launch([])
        self.assertEqual(events, ["open"])
        sync.assert_not_called()
        install.assert_not_called()

    def test_first_embedded_launch_waits_for_the_companion_to_create_its_state(self):
        events, sync, _ = self.run_launch(["--start-embedded"], fresh=True)
        self.assertEqual(events, ["open", "sync"])
        sync.assert_called_once()

    def test_bundled_pack_skips_a_second_download(self):
        self.receipt["inbox_qa_pack"] = {
            "relative_path": "Contents/Resources/inbox-qa-pack",
            "manifest_sha256": "b" * 64,
            "model_target": "gpt2-small",
        }
        (self.output / launcher.native.NATIVE_MANIFEST).write_text(json.dumps(self.receipt))
        events, sync, install = self.run_launch(["--start-embedded"], fresh=True)
        self.assertEqual(events, ["open"])
        sync.assert_not_called()
        install.assert_not_called()

    def test_opt_out_skips_sync_and_explicit_install_remains_strict(self):
        opted_out, sync, install = self.run_launch(["--start-embedded", "--no-inbox-sync"])
        self.assertEqual(opted_out, ["open"])
        sync.assert_not_called()
        install.assert_not_called()

        explicit, sync, install = self.run_launch(["--no-inbox-sync", "--inbox-artifact", "42"])
        self.assertEqual(explicit, ["explicit", "open"])
        sync.assert_not_called()
        install.assert_called_once()
        self.assertEqual(install.call_args.args[0], 42)
        self.assertFalse(install.call_args.kwargs.get("automatic", False))

    def test_explicit_pack_waits_for_manual_default_selection_on_a_fresh_profile(self):
        events, sync, install = self.run_launch(["--inbox-artifact", "42"], fresh=True, manual_start=True)
        self.assertEqual(events, ["open", "choose-default", "explicit"])
        sync.assert_not_called()
        install.assert_called_once_with(42, self.target, self.profile, self.state, replace_existing=False)


class Pkg3FaultRecoveryTest(unittest.TestCase):
    """PKG-3: interrupted download, corrupted cache, low disk, backup, restore, and rollback."""

    target = CachedBundleLaunchTest.target
    revision = CachedBundleLaunchTest.revision
    rune_revision = CachedBundleLaunchTest.rune_revision

    def setUp(self):
        CachedBundleLaunchTest.setUp(self)
        CachedBundleLaunchTest.write_cached_bundle(self)
        self.profile.mkdir(parents=True, mode=0o700, exist_ok=True)
        self.state.mkdir(parents=True, mode=0o700, exist_ok=True)
        self.jobs_ledger = self.state / "jobs.json"
        self.evidence_file = self.state / "evidence-brief-1.json"
        self.qa_pointer = self.state / "qa-pack.json"
        self.jobs_payload = json.dumps({"jobs": [{"id": "job-1", "status": "completed"}]})
        self.evidence_payload = json.dumps({"brief_id": "brief-1", "sha256": "f" * 64})
        self.qa_payload = json.dumps({"root": str(self.profile / "qa-pack-7"), "manifest_sha256": "e" * 64})
        self.jobs_ledger.write_text(self.jobs_payload, encoding="utf-8")
        self.evidence_file.write_text(self.evidence_payload, encoding="utf-8")
        self.qa_pointer.write_text(self.qa_payload, encoding="utf-8")
        self.qa_pointer.chmod(0o600)

    def write_receipts(self, receipt):
        CachedBundleLaunchTest.write_receipts(self, receipt)

    def assert_profile_state_intact(self):
        self.assertEqual(self.jobs_ledger.read_text(encoding="utf-8"), self.jobs_payload)
        self.assertEqual(self.evidence_file.read_text(encoding="utf-8"), self.evidence_payload)
        self.assertEqual(self.qa_pointer.read_text(encoding="utf-8"), self.qa_payload)

    def _stage_upgrade_bundle(self, directory, new_revision, companion_text="upgraded companion"):
        shutil.copytree(self.output, directory)
        companion = directory / launcher.native.NATIVE_APP / launcher.COMPANION
        companion.write_text(companion_text, encoding="utf-8")
        companion.chmod(0o700)
        updated = launcher.read_receipt(directory / launcher.native.NATIVE_MANIFEST)
        updated["revision"] = new_revision
        updated["files"][launcher.COMPANION] = launcher.native.sha256(companion)
        updated["companion"]["sha256"] = updated["files"][launcher.COMPANION]
        for rel in (self.outer_receipt.relative_to(self.output), self.embedded_receipt.relative_to(self.output)):
            (directory / rel).write_text(json.dumps(updated), encoding="utf-8")
        return updated

    def test_interrupted_download_cleans_partial_archive_and_preserves_install_and_data(self):
        destination = self.output.parent / "dl-tmp"
        destination.mkdir()
        artifact = {
            "id": 99,
            "size_in_bytes": 128,
            "digest": "sha256:" + "1" * 64,
        }

        def partial_then_fail(_cmd, *, stdout, **_kwargs):
            stdout.write(b"partial-zip-bytes")
            stdout.flush()
            raise subprocess.CalledProcessError(1, "gh api")

        with patch.object(launcher, "reserve_space"), \
                patch.object(launcher.subprocess, "run", side_effect=partial_then_fail):
            with self.assertRaises(subprocess.CalledProcessError):
                with launcher.download_artifact(artifact, destination, 1024):
                    pass

        self.assertFalse((destination / "actions.zip").exists())
        launcher.validate_installed_output(self.output, self.app, self.receipt, self.target)
        self.assert_profile_state_intact()

        def wrong_digest_download(_cmd, *, stdout, **_kwargs):
            stdout.write(b"x" * 128)
            stdout.flush()
            return SimpleNamespace(returncode=0)

        with patch.object(launcher, "reserve_space"), \
                patch.object(launcher.subprocess, "run", side_effect=wrong_digest_download):
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                with launcher.download_artifact(artifact, destination, 1024):
                    pass

        self.assertFalse((destination / "actions.zip").exists())
        launcher.validate_installed_output(self.output, self.app, self.receipt, self.target)
        self.assert_profile_state_intact()

    def test_corrupted_cache_is_rejected_without_touching_profile_data(self):
        # Corrupted embedded receipt.
        self.embedded_receipt.write_text("{corrupt", encoding="utf-8")
        with self.assertRaises(ValueError):
            launcher.check_bundle(self.app, self.receipt, self.target)
        self.assert_profile_state_intact()

        # Corrupted outer receipt JSON.
        self.outer_receipt.write_text("{truncated", encoding="utf-8")
        with self.assertRaises(ValueError):
            launcher.existing_app(self.output)
        self.assert_profile_state_intact()

    def test_copy_member_spans_multiple_blocks_and_preserves_partial_tail(self):
        payload = bytes(range(256)) * 4096 + b"tail"
        for method in (ZIP_STORED, ZIP_DEFLATED):
            archive = BytesIO()
            with ZipFile(archive, "w", compression=method) as zipped:
                zipped.writestr("app.zip", payload)
            dest = self.output.parent / f"app-{method}.zip"
            with self.subTest(method=method), ZipFile(archive) as zipped, patch.object(launcher, "reserve_space"):
                with self.assertRaises(ValueError):
                    launcher.copy_member(zipped, "app.zip", dest, len(payload) - 1)
                self.assertFalse(dest.exists())
                launcher.copy_member(zipped, "app.zip", dest, len(payload))
                self.assertEqual(dest.read_bytes(), payload)

    def test_low_disk_blocks_download_copy_and_backup_without_leaving_partial_files(self):
        destination = self.output.parent / "low-disk"
        destination.mkdir()
        artifact = {"id": 100, "size_in_bytes": 1024, "digest": "sha256:" + "2" * 64}
        low_free = SimpleNamespace(free=128 * 1024**2)

        with patch.object(launcher.shutil, "disk_usage", return_value=low_free):
            with self.assertRaisesRegex(ValueError, "insufficient free space"):
                with launcher.download_artifact(artifact, destination, 4096):
                    pass
            with self.assertRaisesRegex(ValueError, "insufficient free space"):
                launcher.backup_bundle(self.output, self.output.parent / "backup", self.target)

        self.assertFalse((destination / "actions.zip").exists())
        self.assertFalse((self.output.parent / "backup").exists())
        launcher.validate_installed_output(self.output, self.app, self.receipt, self.target)
        self.assert_profile_state_intact()

        # Mid-copy ENOSPC cleans up partial target file.
        archive_bytes = BytesIO()
        with ZipFile(archive_bytes, "w") as zipped:
            zipped.writestr("payload.bin", b"payload-data")
        archive_bytes.seek(0)
        partial_dest = destination / "payload.bin"
        with ZipFile(archive_bytes, "r") as zipped, \
                patch.object(launcher, "reserve_space"), \
                patch.object(launcher.shutil, "copyfileobj", side_effect=OSError(28, "No space left on device")):
            with self.assertRaises(OSError):
                launcher.copy_member(zipped, "payload.bin", partial_dest, 4096)
        self.assertFalse(partial_dest.exists())
        launcher.validate_installed_output(self.output, self.app, self.receipt, self.target)
        self.assert_profile_state_intact()

    def test_upgrade_backup_rollback_and_restore_preserve_previous_install_and_data(self):
        backup_dir = self.output.parent / "backup"
        backed_up = launcher.backup_bundle(self.output, backup_dir, self.target)
        self.assertEqual(backed_up, self.receipt)
        launcher.validate_installed_output(backup_dir, backup_dir / launcher.native.NATIVE_APP, backed_up, self.target)
        self.assert_profile_state_intact()

        # Failed post-publish check automatically rolls back to the exact previous usable installation.
        staged_bad = self.output.parent / "staged-bad"
        self._stage_upgrade_bundle(staged_bad, "c" * 40, companion_text="failing-upgrade")
        run = Mock(spec=launcher.QuickStartRun)

        def fail_smoke(_app):
            raise ValueError("post-upgrade health check failed")

        with self.assertRaisesRegex(ValueError, "post-upgrade health check failed"):
            launcher.publish_app(
                staged_bad, self.output, self.app, self.receipt, self.target, run,
                profile="debug", revision="c" * 40, post_publish_check=fail_smoke,
            )
        self.assertEqual(launcher.read_receipt(self.outer_receipt), self.receipt)
        self.assertEqual((self.app / launcher.COMPANION).read_text(encoding="utf-8"), launcher.COMPANION)
        launcher.validate_installed_output(self.output, self.app, self.receipt, self.target)
        self.assert_profile_state_intact()

        # Successful upgrade followed by explicit restore from backup returns to previous revision.
        staged_good = self.output.parent / "staged-good"
        upgraded = self._stage_upgrade_bundle(staged_good, "d" * 40, companion_text="good-upgrade")
        launcher.publish_app(
            staged_good, self.output, self.app, self.receipt, self.target, Mock(spec=launcher.QuickStartRun),
            profile="debug", revision="d" * 40,
        )
        self.assertEqual(launcher.read_receipt(self.outer_receipt), upgraded)
        self.assert_profile_state_intact()

        launcher.restore_bundle(
            backup_dir, self.output, self.target, Mock(spec=launcher.QuickStartRun), profile="debug",
        )
        self.assertEqual(launcher.read_receipt(self.outer_receipt), self.receipt)
        self.assertEqual((self.app / launcher.COMPANION).read_text(encoding="utf-8"), launcher.COMPANION)
        launcher.validate_installed_output(self.output, self.app, self.receipt, self.target)
        # Backup itself remains intact after restore.
        launcher.validate_installed_output(backup_dir, backup_dir / launcher.native.NATIVE_APP, backed_up, self.target)
        self.assert_profile_state_intact()


if __name__ == "__main__":
    unittest.main()
