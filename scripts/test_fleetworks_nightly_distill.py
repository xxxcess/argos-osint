import json
from pathlib import Path
import tempfile
import unittest

from fleetworks_candidate import COMPILED_MODELS, MODEL_RESOURCES, RESEARCH_MODELS, release_model_inputs
from fleetworks_distill import NAMES, STUDIO, verify


class DistilledReleaseTests(unittest.TestCase):
    def test_separate_standalone_students(self):
        for key, frozen in COMPILED_MODELS.items():
            report = verify(RESEARCH_MODELS[key], frozen, frozen.read_bytes())
            data = json.loads(frozen.read_bytes())
            self.assertEqual(data.get("distilled_from", data.get("teacher_sha256")), report["teacher_sha256"])
        for name in NAMES:
            frozen = STUDIO / "students" / name
            report = verify(STUDIO / name, frozen, frozen.read_bytes())
            self.assertEqual(json.loads(frozen.read_bytes())["distilled_from"], report["teacher_sha256"])

    def test_stale_or_larger_student_blocks_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            teacher, student = Path(tmp) / "full", Path(tmp) / "small"
            teacher.write_bytes(b"full")
            for contents in (b"", b"full", b"larger", b"old"):
                student.write_bytes(contents)
                with self.assertRaises(ValueError):
                    verify(teacher, student, b"new" if contents == b"old" else contents)

    def test_optional_weights_cannot_override_release_policy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for key, relative in MODEL_RESOURCES.items():
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(RESEARCH_MODELS[key].read_bytes() if key in RESEARCH_MODELS else b"moe")
                with self.assertRaisesRegex(ValueError, "Unqualified release model"):
                    release_model_inputs(root)
                path.unlink()
            release_model_inputs(root)
