"""Offline native selection/build/evidence contracts; no Rust/GPU invocation."""

import argparse
import ast
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import unittest
from unittest import mock
import zlib

import fleetworks_native_verify as native
from fleetworks_candidate import cargo_executable
from fleetworks_guided_actions import GUIDED_ACTIONS, SCRIPT_DIR
from fleetworks_platform import PlatformInfo


def options(*argv):
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    native.add_parser(commands)
    return parser.parse_args(["native-ui", *argv])


def png(width, height):
    def chunk(kind, value):
        return struct.pack(">I", len(value)) + kind + value + struct.pack(">I", zlib.crc32(kind + value) & 0xffffffff)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress((b"\0" + b"\x80\x80\x80\xff" * width) * height)) + chunk(b"IEND", b"")


class ProductCaptureTests(unittest.TestCase):
    def test_requires_all_views_and_rejects_live_replay_controls(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            for width, height in native.PRODUCT_VIEWPORTS:
                image = png(width, height)
                for scene, keys in native.PRODUCT_SCENES["bbk"].items():
                    stem = directory / f"bbk-{scene}-{width}"
                    tree = {"bounds": [0, 0, width, height], "children": [{"key": key} for key in keys],
                            "name": {"noon": "12:00", "midnight": "00:00"}.get(scene)}
                    stem.with_suffix(".json").write_text(json.dumps(tree))
                    stem.with_suffix(".png").write_bytes(image)
            native.validate_product_captures("bbk", directory)
            replay = directory / "bbk-replay-1280.json"
            tree = json.loads(replay.read_text())
            tree["children"].append({"key": "End turn"})
            replay.write_text(json.dumps(tree))
            with self.assertRaisesRegex(ValueError, "cannot advance"):
                native.validate_product_captures("bbk", directory)
            (directory / "bbk-setup-640.png").unlink()
            with self.assertRaisesRegex(ValueError, "Missing"):
                native.validate_product_captures("bbk", directory)

    def test_vigil_requires_scoped_start_on_home_and_review_stays_stopped(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            for width, height in native.PRODUCT_VIEWPORTS:
                image = png(width, height)
                for scene, required in native.PRODUCT_SCENES["vigil"].items():
                    stem = directory / f"vigil-{scene}-{width}x{height}"
                    keys = required | ({"watch-start"} if scene == "current" else set())
                    tree = {"bounds": [0, 0, width, height],
                            "children": [{"key": key} for key in keys]}
                    stem.with_suffix(".json").write_text(json.dumps({"accessibility": tree}))
                    stem.with_suffix(".png").write_bytes(image)
            native.validate_product_captures("vigil", directory)
            current = directory / "vigil-current-1440x844.json"
            value = json.loads(current.read_text())
            tree = value["accessibility"]
            tree["children"] = [child for child in tree["children"] if child["key"] != "watch-start"]
            current.write_text(json.dumps(value))
            with self.assertRaisesRegex(ValueError, "offer scoped Start"):
                native.validate_product_captures("vigil", directory)


    def test_studio_captures_require_data_without_gameplay_or_observation_controls(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp)
            (output / "scene.png").write_bytes(png(640, 480))
            for scene, required in native.STUDIO_DATA_SCENES.items():
                case = {"scene": scene, "size": "640x480", "scale": 1, "tree": "scene.json", "png": "scene.png"}

                def capture(keys):
                    value = {"viewport": [640, 480], "scale": 1, "elements": [{"key": "fixture-marker"}],
                             "accessibility": {"children": [{"key": key} for key in keys]}}
                    (output / "scene.json").write_text(json.dumps(value))
                    native.validate_case(output, case)

                with self.subTest(scene=scene):
                    capture(required)
                    with self.assertRaisesRegex(ValueError, "Missing Studio data"):
                        capture(set())
                    for key in ("nav-vigil", "nav-bbk", "watch-start", "bbk-end-turn"):
                        with self.assertRaisesRegex(ValueError, "integrated application"):
                            capture(required | {key})


class NativeSelectionTests(unittest.TestCase):
    def test_studio_agent_preview_pairs_running_and_completed_profiles_once_per_size(self):
        pending = ("--scene", "analysis-profiling")
        related = ("--scene", "analysis-studio-related")
        complete = ("--scene", "analysis-profile")
        for explicit in ((), complete):
            args = options("--agent", *pending, *related, *explicit, "--size", "640x480", "--size", "1280x800")
            scenes, cases = native.selections(args, Path.cwd())
            self.assertEqual(scenes, [pending[1], related[1], complete[1]])
            self.assertEqual([(c["scene"], c["size"]) for c in cases],
                             [(scene, size) for scene in scenes for size in ("640x480", "1280x800")])
        for flags in (("--agent", *pending), ("--agent", *related), (*pending, *related)):
            scenes, _ = native.selections(options(*flags), Path.cwd())
            self.assertNotIn(complete[1], scenes)
        with mock.patch.object(native, "MAX_CASES", 2), self.assertRaisesRegex(ValueError, "captures"):
            native.selections(options("--agent", *pending, *related), Path.cwd())

    def test_studio_assistant_defaults_to_settled_layout_with_first_frame_override(self):
        scenes = ("--scene", "analysis-studio-assistant", "--scene", "analysis-studio-delivery")
        _, cases = native.selections(options(*scenes), Path.cwd())
        self.assertEqual([case["at"] for case in cases], [0.45, 0.0])
        _, first_frame = native.selections(options(*scenes, "--at", "0"), Path.cwd())
        self.assertEqual([case["at"] for case in first_frame], [0.0, 0.0])

    def test_debug_host_build_reuses_implicit_graph_and_explicit_target_is_reviewable(self):
        command = native.build_command(agent=True)
        self.assertIn("agent_cargo.py", command[1])
        self.assertIn("--locked", command)
        self.assertNotIn("--release", command)
        self.assertNotIn("--target", command)
        self.assertNotIn("run", command)
        self.assertIn("--target", native.build_command(target="x86_64-apple-darwin"))

    def test_example_artifact_uses_same_package_and_success_fences_as_packager(self):
        valid = {"reason": "compiler-artifact", "package_id": "path+file:///repo/apps/fleetworks-desktop#fleetworks-desktop@0.2.0",
                 "target": {"name": "native_fixture", "kind": ["example"]}, "executable": "/cache with spaces/native_fixture"}
        irrelevant = {**valid, "package_id": "registry+https://index#unrelated@0.2.0", "executable": "/other/native_fixture"}
        output = "\n".join(map(json.dumps, [irrelevant, valid, {"reason": "build-finished", "success": True}]))
        self.assertEqual(cargo_executable(output, name="native_fixture", kind="example"), Path(valid["executable"]))
        for messages in ([valid], [{**valid, "target": {"name": "native_fixture", "kind": ["bin"]}}, {"reason": "build-finished", "success": True}],
                         [valid, {**valid, "executable": "/second/native_fixture"}, {"reason": "build-finished", "success": True}]):
            with self.subTest(messages=messages), self.assertRaises(ValueError):
                cargo_executable("\n".join(map(json.dumps, messages)), name="native_fixture", kind="example")

    def test_zero_unknown_inventory_invalid_profiles_and_excess_capture_requests_fail(self):
        for values in ("", "page-one\npage-one\n", "Scenes:\npage-one\n", "../escape\n"):
            with self.subTest(values=values), self.assertRaises(ValueError):
                native.inventory(values)
        self.assertEqual(native.inventory("future-scene\nanother_scene\n"), ["future-scene", "another_scene"])
        with self.assertRaisesRegex(ValueError, "at least one"):
            native.selections(options(), Path.cwd())
        for size, scale in (("0x800", "1"), ("4097x800", "1"), ("4096x4096", "2"), ("64x64", "nan"), ("64x64", "2.5")):
            with self.subTest(size=size, scale=scale), self.assertRaises(ValueError):
                native.parse_profiles([size], [scale])
        values = options(*[item for index in range(129) for item in ("--scene", f"scene-{index}")], "--size", "64x64", "--scale", "1")
        with self.assertRaisesRegex(ValueError, "128"):
            native.selections(values, Path.cwd())


class GuidedActionEvidenceTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.output = Path(temporary.name)

    def capture(self, scene, script, presses, final_buttons, size, fault=None):
        width, height = map(int, size.split("x"))
        viewport = [0, 0, width, height]
        scroll = [8, 72, width - 16, height - 80]
        children = [
            {"key": key, "role": "button", "name": key, "actions": ["click"],
             "bounds": [20, height - 40, 80, 32]}
            for key in final_buttons
        ]
        if fault == "final-clip":
            # Inside the window but clipped by the scroll pane with its centre still visible.
            children[0]["bounds"][1] += 2
        if fault == "disabled":
            children[0]["states"] = ["disabled"]
        if fault == "missing":
            children.pop(0)
        children.append({
            "key": "unrelated-scrollable-button", "role": "button", "name": "More",
            "actions": ["click", "scroll-into-view"], "bounds": [20, height + 50, 80, 32],
        })
        tree = {
            "viewport": viewport[2:], "scale": 1, "elements": [{"key": "fixture-marker"}],
            "accessibility": {
                "bounds": viewport,
                "children": [{"states": ["clips"], "bounds": scroll, "children": children}],
            },
        }
        frames = [{"type": "header", "clock": "virtual", "width": width, "height": height, "scale": 1}]
        for index, key in enumerate(presses, 1):
            path = f"app/lesson-{index}/{key}"
            frames.append({
                "m": [{"id": index, "nm": path}],
                "e": [[index, 20, height + 50, 80, 32, 1, 0, 8, 20, height + 50, 80, 0]],
            })
            frames.append({"ev": ["wheel -120"], "e": [[index, 20, height - 40, 80, 32, 1, 0, 0]]})
            if fault == "press-clip":
                frames[-1]["e"] = [[index, 20, height - 38, 80, 32, 1, 0, 8, 20, height - 38, 80, 30]]
            if fault != "missing-press":
                frames.append({"ev": [f"press {path}"], "g": [index]})
        (self.output / "capture.png").write_bytes(png(width, height))
        (self.output / "capture.json").write_text(json.dumps(tree))
        (self.output / "trace.jsonl").write_text("\n".join(map(json.dumps, frames)))
        return native.validate_case(self.output, {
            "scene": scene, "size": size, "scale": 1, "script": f"{SCRIPT_DIR}/{script}",
            "png": "capture.png", "tree": "capture.json", "trace": "trace.jsonl",
        })

    def test_guided_captures_pass_at_review_sizes_with_scroll_before_press(self):
        for (scene, script), (presses, final_buttons) in GUIDED_ACTIONS.items():
            for size in ("1364x1024", "1280x800", "640x480"):
                with self.subTest(script=script, size=size):
                    self.capture(scene, script, presses, final_buttons, size)

    def test_presence_and_a_successful_press_do_not_excuse_clipped_primary_actions(self):
        scene, script = "analysis-exploration-numeric", "guided-histogram.json"
        for fault, reason in (
            ("final-clip", "studio-lesson-back is clipped in the final capture"),
            ("disabled", "studio-lesson-back is not a unique, named and enabled button"),
            ("missing", "studio-lesson-back is missing"),
            ("press-clip", "studio-lesson-next is clipped before press"),
            ("missing-press", r"recorded \(\)"),
        ):
            with self.subTest(fault=fault), self.assertRaisesRegex(ValueError, reason):
                self.capture(scene, script, ("studio-lesson-next",),
                             ("studio-lesson-back", "studio-lesson-next"), "640x480", fault)


class NativeEvidenceTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        (self.root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.95.0"\n')
        (self.root / "Cargo.lock").write_text("\n".join(f'[[package]]\nname = "{name}"\nsource = "git+https://fixture.invalid/rune#{"2" * 40}"' for name in ("rune", "rune-kit")))
        self.binary = self.root / "actual cargo directory with spaces" / "native_fixture"
        self.binary.parent.mkdir()
        self.binary.write_bytes(struct.pack("<8I", 0xFEEDFACF, 0x01000007, 3, 2, 0, 0, 0, 0))
        self.binary.chmod(0o755)
        self.info = PlatformInfo("Darwin", "x86_64", "x86_64", False, "x86_64-apple-darwin", "1.95.0", "x86_64-apple-darwin", "linux/amd64")
        self.commands = []
        self.runtime_environments = []
        self.fail = ""
        self.environment = mock.patch.dict(os.environ, {"CI": "", "CARGO_BUILD_TARGET": ""})
        self.environment.start()
        self.addCleanup(self.environment.stop)

    def arguments(self, *extra):
        return options("--scene", "page-one", "--size", "64x64", "--scale", "1", "--agent", "--output", str(self.root / "evidence"), *extra)

    def runner(self, command, **kwargs):
        self.commands.append(list(command))
        if command[:3] == ["git", "rev-parse", "HEAD"]:
            return subprocess.CompletedProcess(command, 0, "1" * 40 + "\n", "")
        if command[:2] == ["git", "status"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        self.assertEqual(Path(kwargs["cwd"]), self.root)
        if "--example" in command:
            messages = [{"reason": "compiler-artifact", "package_id": "path+file:///repo/apps/fleetworks-desktop#fleetworks-desktop@0.2.0",
                         "target": {"name": "native_fixture", "kind": ["example"]}, "executable": str(self.binary)},
                        {"reason": "build-finished", "success": True}]
            kwargs["stdout"].write("\n".join(map(json.dumps, messages)).encode())
        elif "--list-scenes" in command:
            self.runtime_environments.append(dict(kwargs["env"]))
            self.assertNotEqual(kwargs["env"]["HOME"], str(Path.home()))
            self.assertNotIn("FLEETWORKS_API_TOKEN_FILE", kwargs["env"])
            kwargs["stdout"].write(b"page-one\nfuture-scene\npairing-waiting\n")
        else:
            self.runtime_environments.append(dict(kwargs["env"]))
            def value(flag):
                return command[command.index(flag) + 1]
            width, height = map(int, value("--size").split("x"))
            scale = int(value("--scale"))
            if self.fail != "missing-png":
                image = png(width * scale + (1 if self.fail == "dimensions" else 0), height * scale)
                Path(value("--snap")).write_bytes(image[:-8] if self.fail == "truncated-png" else image)
            if self.fail != "missing-tree":
                keys = ["fixture-marker"] + (["dossier-name"] if "--script" in command and self.fail != "script-key" else [])
                tree = {"viewport": [width, height], "scale": scale, "elements": [{"key": key} for key in keys], "accessibility": {"key": "root"}}
                Path(value("--tree")).write_text(json.dumps(tree) if self.fail != "invalid-tree" else "{}")
            if "--trace" in command:
                trace = [{"type": "header", "clock": "virtual", "width": width, "height": height, "scale": scale}, {"type": "frame"}]
                Path(value("--trace")).write_text("\n".join(map(json.dumps, trace)))
        return subprocess.CompletedProcess(command, 7 if self.fail == "renderer-exit" and "--snap" in command else 0)

    def execute(self, args):
        return native.execute(args, root=self.root, runner=self.runner, info=self.info)

    def test_builds_once_resolves_actual_path_and_keeps_generated_inspection_gui_distinct(self):
        self.assertEqual(self.execute(self.arguments("--scene", "future-scene")), 0)
        manifest = json.loads((self.root / "evidence/manifest.json").read_text())
        self.assertEqual(len([command for command in self.commands if "--example" in command]), 1)
        self.assertEqual(manifest["fixture"]["path"], str(self.binary))
        self.assertEqual(manifest["source_revision"], "1" * 40)
        self.assertEqual(manifest["rune_revision"], "2" * 40)
        self.assertEqual(manifest["state"], "generated")
        self.assertEqual(len(manifest["captures"]), 2)
        self.assertTrue(all(case["generated"] and case["artifacts"]["tree"]["sha256"] for case in manifest["captures"]))
        self.assertEqual(manifest["visual_inspection"], "not_performed")
        self.assertEqual(manifest["real_gui"], "not_run")
        self.assertEqual(manifest["unit_tests"], "not_run_by_this_command")
        self.assertFalse(any("--target" in command for command in self.commands))

    def test_local_review_marker_is_synthetic_and_limited_to_pairing_waiting(self):
        args = options(
            "--scene", "pairing-waiting", "--size", "64x64", "--scale", "1",
            "--agent", "--output", str(self.root / "pairing-evidence"),
            "--local-review-fixture",
        )
        self.assertEqual(self.execute(args), 0)
        manifest = json.loads((args.output / "manifest.json").read_text())
        self.assertTrue(manifest["local_review_fixture"])
        self.assertEqual(len(self.runtime_environments), 2)
        self.assertTrue(all(environment.get("FLEETWORKS_LOCAL_REVIEW_APPROVAL_SOCKET")
                            == "/tmp/fleetworks-review-fixture.sock"
                            for environment in self.runtime_environments))
        self.commands.clear()
        with self.assertRaisesRegex(ValueError, "limited to the pairing-waiting"):
            self.execute(self.arguments("--local-review-fixture"))
        self.assertFalse(any("--example" in command for command in self.commands))

    def test_unknown_selected_scene_fails_before_render_and_retains_failed_evidence(self):
        with self.assertRaisesRegex(ValueError, "absent"):
            self.execute(self.arguments("--scene", "unknown"))
        self.assertFalse(any("--snap" in command for command in self.commands))
        self.assertEqual(json.loads((self.root / "evidence/manifest.json").read_text())["state"], "failed")

    def test_missing_invalid_mismatched_and_failed_renderer_outputs_never_become_generated(self):
        for failure in ("missing-png", "missing-tree", "dimensions", "truncated-png", "invalid-tree", "renderer-exit"):
            with self.subTest(failure=failure):
                self.fail = failure
                args = self.arguments()
                args.output = self.root / failure
                with self.assertRaises(ValueError):
                    self.execute(args)
                manifest = json.loads((args.output / "manifest.json").read_text())
                self.assertEqual(manifest["state"], "failed")
                self.assertFalse(manifest["captures"][0]["generated"])

    def test_script_is_an_additional_case_and_requires_its_real_final_key(self):
        script = self.root / "selected.json"
        script.write_text('{"events":[{"t":0.2,"type":"click","key":"synthetic-hit"}]}')
        args = self.arguments("--script", "page-one=selected.json", "--script-expect-key", "page-one=dossier-name")
        self.assertEqual(self.execute(args), 0)
        manifest = json.loads((args.output / "manifest.json").read_text())
        self.assertEqual(len(manifest["captures"]), 2)
        self.assertIn("trace", manifest["captures"][1]["artifacts"])
        self.fail = "script-key"
        args.output = self.root / "missing-key"
        with self.assertRaisesRegex(ValueError, "script key"):
            self.execute(args)

    def test_listing_is_actual_inventory_only_and_stale_output_is_not_overwritten(self):
        args = options("--list-scenes", "--agent", "--output", str(self.root / "listing"))
        self.assertEqual(self.execute(args), 0)
        self.assertFalse(any("--snap" in command for command in self.commands))
        manifest = json.loads((args.output / "manifest.json").read_text())
        self.assertEqual(manifest["state"], "inventory_recorded")
        self.assertEqual(manifest["captures"], [])
        before = (args.output / "manifest.json").read_bytes()
        with self.assertRaisesRegex(ValueError, "new or empty"):
            self.execute(args)
        self.assertEqual((args.output / "manifest.json").read_bytes(), before)

    def test_physical_mismatch_and_escaping_or_late_scripts_fail_before_any_build(self):
        args = self.arguments()
        args.target = "aarch64-apple-darwin"
        with self.assertRaisesRegex(ValueError, "physical"):
            self.execute(args)
        for specification in ("page-one=../outside.json", "unselected=inside.json"):
            with self.subTest(specification=specification), self.assertRaises(ValueError):
                native.selections(self.arguments("--script", specification), self.root)
        (self.root / "late.json").write_text('{"events":[{"t":5,"type":"click"}]}')
        with self.assertRaisesRegex(ValueError, "event time"):
            native.selections(self.arguments("--script", "page-one=late.json"), self.root)
        self.assertFalse(any("--example" in command for command in self.commands))

    def test_linux_fixture_accepts_x86_64_elf_and_isolates_dbus_while_forwarding_display_env(self):
        elf_header = (
            b"\x7fELF"
            + bytes([2, 1, 1, 0, 0])
            + b"\x00" * 7
            + struct.pack("<HHI", 3, 62, 1)
            + b"\x00" * 40
        )
        self.binary.write_bytes(elf_header)
        self.info = PlatformInfo(
            "Linux", "x86_64", "x86_64", False,
            "x86_64-unknown-linux-gnu", "1.95.0", "x86_64-unknown-linux-gnu", "linux/amd64",
        )
        with mock.patch.dict(os.environ, {
            "DISPLAY": ":0",
            "WAYLAND_DISPLAY": "wayland-0",
            "XDG_RUNTIME_DIR": "/run/user/1000",
            "VK_ICD_FILENAMES": "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
            "DBUS_SESSION_BUS_ADDRESS": "unix:path=/run/user/1000/bus",
        }):
            self.assertEqual(self.execute(self.arguments()), 0)
        self.assertEqual(len(self.runtime_environments), 2)
        for env in self.runtime_environments:
            self.assertEqual(env["DISPLAY"], ":0")
            self.assertEqual(env["WAYLAND_DISPLAY"], "wayland-0")
            self.assertEqual(env["VK_ICD_FILENAMES"], "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json")
            self.assertNotIn("DBUS_SESSION_BUS_ADDRESS", env)
            self.assertTrue(env["XDG_CACHE_HOME"].startswith(str(self.root)))

    def test_excess_command_output_is_bounded_and_never_passes(self):
        output=self.root / "bounded-logs"
        output.mkdir()
        records=[]
        def noisy(command,**kwargs):
            kwargs["stdout"].write(b"x"*129)
            return subprocess.CompletedProcess(command,0)
        with self.assertRaisesRegex(ValueError,"byte bound"):
            native.run_logged(["fixture-command"],output,"bounded",records,environment={},runner=noisy,timeout=1,stdout_limit=128,root=self.root)
        self.assertEqual((output / "bounded.stdout.log").stat().st_size,128)
        self.assertEqual(records[0]["truncated"]["original_bytes"],129)
        self.assertEqual(len(records[0]["logs"][0]["sha256"]),64)


class WorkflowAndGuiContractTests(unittest.TestCase):
    REPO_ROOT = Path(__file__).resolve().parents[1]

    def test_workstation_and_product_workflows_capture_studio_and_applications(self):
        required = set(native.STUDIO_DATA_SCENES) | {"venture-applications", "venture-vigil", "venture-bbk"}
        fixture = (self.REPO_ROOT / "apps/fleetworks-desktop/examples/native_fixture.rs").read_text()
        for scene in required:
            self.assertIn(f'("{scene}",', fixture)
        for workflow in ("fleetworks-native", "fleetworks-native-linux", "fleetworks-products"):
            text = (self.REPO_ROOT / ".github/workflows" / (workflow + ".yml")).read_text()
            scenes = set(re.findall(r"--scene ([a-z0-9-]+)", text))
            self.assertTrue(required <= scenes, (workflow, required - scenes))
            self.assertFalse({scene for scene in scenes if scene.startswith(("watch-", "bbk-"))
                              or scene in {"analysis-apps", "revamp-vigil"}})

    def test_native_workflows_stay_within_capture_batch_cap(self):
        workflows = sorted((self.REPO_ROOT / ".github/workflows").glob("fleetworks-native*.yml"))
        self.assertTrue(workflows, "Expected at least one fleetworks-native workflow")
        checked = 0
        for workflow in workflows:
            text = workflow.read_text()
            arrays = {
                match.group(1): " ".join(match.group(2).split())
                for match in re.finditer(r"^\s*([A-Za-z_][A-Za-z0-9_]*)=\(([^)]*)\)", text, re.M | re.S)
            }
            joined = []
            buffer = ""
            start_line = 1
            for lineno, line in enumerate(text.splitlines(), 1):
                stripped = line.strip()
                if not buffer:
                    start_line = lineno
                if stripped.endswith("\\"):
                    buffer += " " + stripped[:-1]
                else:
                    buffer += " " + stripped
                    joined.append((start_line, buffer.strip()))
                    buffer = ""
            if buffer:
                joined.append((start_line, buffer.strip()))

            for lineno, command in joined:
                if re.match(r"^[A-Za-z_][A-Za-z0-9_]*=\(", command):
                    continue
                expanded = command
                for name, value in arrays.items():
                    expanded = expanded.replace(f'"${{{name}[@]}}"', value).replace(f"${{{name}[@]}}", value)
                if "native-ui" not in expanded:
                    continue
                scenes = re.findall(r"(?:^|\s)--scene(?:\s+|=)(\S+)", expanded)
                scripts = re.findall(r"(?:^|\s)--script(?:\s+|=)(\S+)", expanded)
                sizes = re.findall(r"(?:^|\s)--size(?:\s+|=)(\S+)", expanded)
                scales = re.findall(r"(?:^|\s)--scale(?:\s+|=)(\S+)", expanded)
                if not scenes:
                    continue
                checked += 1
                total = (len(scenes) + len(scripts)) * len(sizes) * max(len(scales), 1)
                with self.subTest(workflow=workflow.name, line=lineno):
                    self.assertGreater(len(sizes), 0)
                    self.assertLessEqual(
                        total, native.MAX_CASES,
                        f"{workflow.name}:{lineno} requests {total} captures "
                        f"({len(scenes)} scenes + {len(scripts)} scripts) x {len(sizes)} sizes "
                        f"x {max(len(scales), 1)} scales > {native.MAX_CASES}",
                    )
        self.assertGreater(checked, 0, "Expected to verify at least one native-ui workflow invocation")

    def test_linux_gui_accessibility_key_constants_exist_in_desktop_source(self):
        gui_path = self.REPO_ROOT / "scripts/fleetworks_qa_linux_gui.py"
        tree = ast.parse(gui_path.read_text())
        src_root = self.REPO_ROOT / "apps/fleetworks-desktop/src"
        rust_sources = "\n".join(path.read_text(errors="replace") for path in sorted(src_root.rglob("*.rs")))

        constants = []
        for node in tree.body:
            if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
                name = node.targets[0].id
                if (name.isupper() and not name.endswith("_QUESTION")
                        and isinstance(node.value, ast.Constant) and isinstance(node.value.value, str)):
                    constants.append((name, node.value.value))

        self.assertGreater(len(constants), 0, "Expected uppercase accessibility-key constants in fleetworks_qa_linux_gui.py")
        for name, value in constants:
            with self.subTest(constant=name, value=value):
                self.assertIn(f'"{value}"', rust_sources)


if __name__ == "__main__":
    unittest.main()
