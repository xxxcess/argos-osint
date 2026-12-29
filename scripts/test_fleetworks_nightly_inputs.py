"""Exercise Nightly reuse decisions against immutable local Git trees."""

from pathlib import Path
import subprocess
import tempfile
import unittest

from fleetworks_nightly_inputs import fingerprints, locked_graph

LINUX = "x86_64-unknown-linux-gnu"


class NightlyInputs(unittest.TestCase):
    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, text=True).strip()

    def write(self, name, data):
        file = self.root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(data, encoding="utf-8")

    def commit(self):
        self.git("add", "-A")
        return self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test",
                        "commit-tree", self.git("write-tree"), "-m", "Fixture")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "--quiet")
        for path in ("version.txt", "rust-toolchain.toml", "Cargo.lock", "tools/assistant-bert/Cargo.lock"):
            self.write(path, "pinned")
        self.write("Cargo.toml", '[workspace.dependencies]\nui = {path = "crates/ui"}')
        self.write("tools/assistant-bert/Cargo.toml", "[workspace]")
        for name in ("bbk", "vigil", "desktop"):
            extra = '\nengine = {path = "../../crates/engine"}' if name == "bbk" else ""
            self.write(f"apps/fleetworks-{name}/Cargo.toml", '[dependencies]\nui.workspace = true' + extra)
        self.write("services/api-host/Cargo.toml",
                   '[dependencies]\nengine = {path = "../../crates/engine", optional = true}')
        self.write("crates/engine/Cargo.toml", '[target.\'cfg(unix)\'.build-dependencies]\npin = {path = "../pin"}')
        for name in ("pin", "ui"):
            self.write(f"crates/{name}/Cargo.toml", "[dependencies]")
        self.original = self.commit()
        self.baseline = fingerprints(self.original, LINUX, root=self.root)

    def test_affected_components_follow_transitive_inputs(self):
        all_components = {"bbk", "vigil", "venture", "embedded", "assistant"}
        self.assertEqual(set(self.baseline), all_components)
        self.assertEqual(len(set(self.baseline.values())), 5)
        for key in self.baseline.values():
            self.assertRegex(key, "^[a-f0-9]{64}$")
        previous = self.baseline
        for name, expected in [
            ("docs/guide.md", set()),
            ("tools/watch-trainer/release_vigil.py", {"embedded"}),
            ("tools/dataset-scenarios/release/complete.jsonl.gz", {"embedded"}),
            ("apps/fleetworks-bbk/src/main.rs", {"bbk"}),
            ("apps/fleetworks-vigil/src/main.rs", {"vigil"}),
            ("apps/fleetworks-desktop/src/main.rs", {"venture"}),
            ("services/api-host/src/main.rs", {"embedded"}),
            ("services/api-host/models/analysis-deep-sets.json", {"embedded"}),
            ("crates/pin/src/lib.rs", {"bbk", "embedded"}),
            ("crates/ui/src/lib.rs", {"bbk", "vigil", "venture"}),
            ("apps/fleetworks-desktop/resources/Info.plist", {"bbk", "vigil", "venture"}),
            ("datasets/native-defaults.json", {"venture"}),
            ("tools/assistant-bert/Cargo.lock", {"assistant"}),
            ("crates/fleetworks-contracts/src/qa_models.json", {"assistant"}),
            ("crates/fleetworks-contracts/src/qa_worker.rs", {"assistant"}),
            ("crates/fleetworks-contracts/src/qa_calculation.rs", {"assistant"}),
            ("Cargo.lock", all_components - {"assistant"}),
            (".github/workflows/venture-nightly-build.yml", {"venture"}),
            (".github/workflows/venture-nightly-compile.yml", all_components - {"assistant"}),
            ("rust-toolchain.toml", all_components),
        ]:
            with self.subTest(name=name):
                self.write(name, "new")
                latest = fingerprints(self.commit(), LINUX, root=self.root)
                self.assertEqual({k for k in latest if previous[k] != latest[k]}, expected)
                previous = latest
        self.assertEqual(fingerprints(self.original, LINUX, root=self.root), self.baseline)

    def test_locked_graph_keeps_shared_dependencies_and_disjoint_changes_separate(self):
        shared = {"name": "runtime", "version": "1", "checksum": "first"}
        app = {"name": "app", "dependencies": ["runtime 1", "ui"]}
        engine = {"name": "backend", "dependencies": ["runtime 1"]}
        ui = {"name": "ui", "checksum": "old"}
        lock = {"version": 4, "package": [app, engine, shared, ui]}
        previous = locked_graph(lock, "backend")
        previous_app = locked_graph(lock, "app")
        self.assertIsNotNone(previous)
        ui["checksum"] = "updated"
        self.assertNotEqual(locked_graph(lock, "app"), previous_app)
        self.assertEqual(locked_graph(lock, "backend"), previous)
        shared["checksum"] = "changed"
        self.assertNotEqual(locked_graph(lock, "backend"), previous)
        self.assertIsNone(locked_graph(lock, "absent"))
        self.assertIsNone(locked_graph(dict(lock, version=5), "backend"))
        lock["package"].remove(shared)
        self.assertIsNone(locked_graph(lock, "backend"))

    def test_target_mode_rename_and_removal(self):
        other = fingerprints(self.original, "aarch64-apple-darwin", root=self.root)
        for product in self.baseline:
            self.assertNotEqual(other[product], self.baseline[product])
        self.write("services/api-host/src/worker", "same bytes")
        worker = self.root / "services/api-host/src/worker"
        self.assertEqual(fingerprints(self.original, LINUX, root=self.root), self.baseline)
        a = fingerprints(self.commit(), LINUX, root=self.root)
        self.git("update-index", "--chmod=+x", "services/api-host/src/worker")
        tree = self.git("write-tree")
        head = self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test",
                        "commit-tree", tree, "-m", "Executable")
        b = fingerprints(head, LINUX, root=self.root)
        worker = worker.rename(worker.with_name("renamed"))
        c = fingerprints(self.commit(), LINUX, root=self.root)
        self.assertEqual(len({x["embedded"] for x in (self.baseline, a, b, c)}), 4)
        worker.unlink()
        self.assertEqual(fingerprints(self.commit(), LINUX, root=self.root), self.baseline)

    def test_unsupported_and_unclosed_inputs_fail(self):
        for rev, target in [("HEAD", LINUX), (self.original, "unknown")]:
            with self.assertRaises(ValueError):
                fingerprints(rev, target, root=self.root)
        link = self.root / "apps/fleetworks-vigil/external"
        link.symlink_to("../../untracked")
        with self.assertRaisesRegex(ValueError, "Unsupported build input"):
            fingerprints(self.commit(), LINUX, root=self.root)
        link.unlink()
        for path in ("../missing", "../../../external", "/outside"):
            self.write("crates/ui/Cargo.toml", f'[dependencies]\nother = {{path = "{path}"}}')
            with self.assertRaises(ValueError):
                fingerprints(self.commit(), LINUX, root=self.root)


if __name__ == "__main__":
    unittest.main()
