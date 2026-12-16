"""Exercise the Linux curriculum handoff without running a training job."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / ".github/scripts/bbk_curriculum_trainer.sh"


class CurriculumTrainer(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="bbk handoff ")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.revision = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
        ).strip()
        self.env = dict(os.environ, SOURCE=self.revision, RUNNER_TEMP=str(self.root),
                        GIT_DIR=subprocess.check_output(
                            ["git", "rev-parse", "--absolute-git-dir"], cwd=ROOT, text=True
                        ).strip())
        binary = self.root / "target/agents/release/bbk-trainer"
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"test trainer")
        self.run_step("stage")
        self.arm = self.root / "bbk-arms/bbk-mode-classic-control"
        shutil.copytree(self.root / "bbk-curriculum", self.arm)
        (self.arm / "source.txt").write_text(self.revision + "\n")
        self.trainer = self.arm / "bbk-trainer"

    def run_step(self, step, success=True):
        result = subprocess.run(["bash", str(SCRIPT), step], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
        if not success:
            self.assertFalse(os.access(self.trainer, os.X_OK))

    def test_valid_artifact_restores_permission(self):
        self.assertFalse(os.access(self.trainer, os.X_OK))
        self.run_step("restore")
        self.assertTrue(os.access(self.trainer, os.X_OK))

    def test_rejects_foreign_revision_and_checkout(self):
        (self.arm / "source.txt").write_text("0" * 40 + "\n")
        self.run_step("restore", False)
        self.env["SOURCE"] = "0" * 40
        self.run_step("restore", False)

    def test_rejects_corrupt_and_missing_artifacts(self):
        self.trainer.write_bytes(b"changed")
        self.run_step("restore", False)
        self.trainer.write_bytes(b"test trainer")
        (self.arm / "trainer.sha256").unlink()
        self.run_step("restore", False)

    def test_rejects_redirected_trainer(self):
        moved = self.trainer.rename(self.root / "other")
        self.trainer.symlink_to(moved)
        self.run_step("restore", False)

    def test_both_consumers_use_the_verified_executable(self):
        workflow = (ROOT / ".github/workflows/bbk-curriculum.yml").read_text()
        self.assertEqual(workflow.count("build --locked --release -p bbk-trainer"), 1)
        self.assertEqual(workflow.count("bash .github/scripts/bbk_curriculum_trainer.sh stage"), 1)
        for name in ("learning", "architecture"):
            section = workflow.split(f"\n  {name}:\n")[1].split("\n\n  ")[0]
            self.assertIn("needs: train", section)
            self.assertIn("bash .github/scripts/bbk_curriculum_trainer.sh restore", section)
            self.assertIn('--trainer "$RUNNER_TEMP/bbk-arms/bbk-mode-classic-control/bbk-trainer"', section)
