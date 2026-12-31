import hashlib
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

import fleetworks_model_qualification as qualification


class QualificationTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        self.artifacts = root / "artifacts"
        self.artifacts.mkdir()
        self.inventory_path = root / "inventory.json"
        self.receipt_path = root / "receipt.json"
        self.revocations_path = root / "revocations.json"
        self.revision = "a" * 40
        self.inventory = dict(schema="fleetworks-model-inventory-1", revision=self.revision,
                              checkpoints={name: [] for name in qualification.COMPONENTS})
        self.receipt = dict(schema="fleetworks-model-qualification-1",
                            checkpoints={name: [] for name in qualification.COMPONENTS})
        self.revocations = dict(schema="fleetworks-model-revocations-1", revoked_checkpoint_sha256s=[])
        for component in qualification.COMPONENTS:
            self.add_checkpoint(component)
        self.add_checkpoint("sampled_dense", "second")
        self.entry = self.inventory["checkpoints"]["vigil"][0]
        self.evaluation = self.receipt["checkpoints"]["vigil"][0]

    def add_checkpoint(self, component, name="first"):
        directory = self.artifacts / component
        directory.mkdir(exist_ok=True)
        weights = directory / (name + ".weights")
        encoder = directory / "encoder"
        weights.write_text(f"fixture weights for {component} {name}", encoding="utf-8")
        encoder.write_text(f"fixture encoder for {component}", encoding="utf-8")
        checkpoint_sha256 = hashlib.sha256(weights.read_bytes()).hexdigest()
        encoder_sha256 = hashlib.sha256(encoder.read_bytes()).hexdigest()
        self.inventory["checkpoints"][component].append(dict(
            weights=weights.relative_to(self.artifacts).as_posix(), checkpoint_sha256=checkpoint_sha256,
            encoder=encoder.relative_to(self.artifacts).as_posix(), encoder_sha256=encoder_sha256,
        ))
        self.receipt["checkpoints"][component].append(dict(
            checkpoint_sha256=checkpoint_sha256, encoder_sha256=encoder_sha256,
            panel_sha256="1" * 64, evaluator_sha256="2" * 64, protocol_sha256="3" * 64,
            qualified=True, independent_panel=True, encoder_compatible=True,
        ))

    def write_inputs(self):
        self.receipt["inventory_sha256"] = self.write_json(self.inventory_path, self.inventory)
        self.pins = dict(
            revision=self.revision,
            receipt_sha256=self.write_json(self.receipt_path, self.receipt),
            revocations_sha256=self.write_json(self.revocations_path, self.revocations),
        )

    @staticmethod
    def write_json(path, value):
        body = json.dumps(value).encode("utf-8")
        path.write_bytes(body)
        return hashlib.sha256(body).hexdigest()

    def verify(self):
        return qualification.verify(self.artifacts, self.inventory_path, self.receipt_path,
                                    self.revocations_path, **self.pins)

    def test_verifies_every_promotion_deterministically(self):
        self.write_inputs()
        report = self.verify()
        self.assertEqual(report, dict(status="verified", promoted_checkpoints=6,
                                      inventory_sha256=self.receipt["inventory_sha256"], **self.pins))
        self.assertEqual(self.verify(), report)

    def test_partial_final_block_is_hashed_exactly_once(self):
        weights = self.artifacts / self.entry["weights"]
        body = bytes(range(256)) * 4096 + b"end"
        weights.write_bytes(body)
        digest = hashlib.sha256(body).hexdigest()
        self.entry["checkpoint_sha256"] = self.evaluation["checkpoint_sha256"] = digest
        self.write_inputs()
        self.assertEqual(self.verify()["status"], "verified")
        with weights.open("r+b") as stream:
            stream.seek(-1, 2)
            stream.write(b"!")
        with self.assertRaisesRegex(ValueError, "weights SHA-256 mismatch"):
            self.verify()

    def test_receipt_must_cover_exactly_the_frozen_inventory(self):
        sampled = self.receipt["checkpoints"]["sampled_dense"]
        last = sampled.pop()
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "does not match promoted checkpoints"):
            self.verify()
        sampled.append(last)
        sampled.append(dict(last, checkpoint_sha256="f" * 64))
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "does not match promoted checkpoints"):
            self.verify()
        sampled[-1] = last
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "duplicate receipt checkpoint"):
            self.verify()

    def test_inventory_requires_all_components_and_a_nonempty_promotion(self):
        self.inventory["checkpoints"].pop("bbk")
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "invalid inventory fields"):
            self.verify()
        self.inventory["checkpoints"] = {name: [] for name in qualification.COMPONENTS}
        self.receipt["checkpoints"] = {name: [] for name in qualification.COMPONENTS}
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "inventory declares no promotions"):
            self.verify()

    def test_explicit_component_without_promotions_is_allowed(self):
        self.inventory["checkpoints"]["bbk"].clear()
        self.receipt["checkpoints"]["bbk"].clear()
        self.write_inputs()
        self.assertEqual(self.verify()["promoted_checkpoints"], 5)

    def test_missing_or_unqualified_evaluator_claims_fail_closed(self):
        for field in ("qualified", "independent_panel", "encoder_compatible"):
            for invalid in (False, 1, "true", None):
                with self.subTest(field=field, invalid=invalid):
                    self.evaluation[field] = invalid
                    self.write_inputs()
                    with self.assertRaisesRegex(ValueError, f"receipt requires {field}"):
                        self.verify()
            self.evaluation[field] = True
        self.evaluation.pop("panel_sha256")
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "invalid vigil receipt row fields"):
            self.verify()

    def test_candidate_and_evaluator_encoder_must_match_the_artifact(self):
        original = self.evaluation["encoder_sha256"]
        self.evaluation["encoder_sha256"] = "f" * 64
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "receipt encoder mismatch"):
            self.verify()
        self.evaluation["encoder_sha256"] = original
        self.write_inputs()
        (self.artifacts / self.entry["encoder"]).write_bytes(b"incompatible encoder")
        with self.assertRaisesRegex(ValueError, "encoder SHA-256 mismatch"):
            self.verify()

    def test_missing_empty_and_changed_weights_are_rejected(self):
        self.write_inputs()
        weights = self.artifacts / self.entry["weights"]
        weights.write_bytes(b"modified checkpoint")
        with self.assertRaisesRegex(ValueError, "weights SHA-256 mismatch"):
            self.verify()
        weights.write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "weights file"):
            self.verify()
        weights.unlink()
        with self.assertRaises(FileNotFoundError):
            self.verify()

    def test_bad_artifact_paths_and_symlinked_weights_are_rejected(self):
        original = self.entry["weights"]
        self.entry["weights"] = "vigil/../vigil/first.weights"
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "weights path"):
            self.verify()
        self.entry["weights"] = original
        self.write_inputs()
        weights = self.artifacts / original
        external = self.artifacts.parent / "external"
        weights.rename(external)
        weights.symlink_to(external)
        with self.assertRaises(OSError):
            self.verify()

    def test_new_revocation_rejects_a_previously_qualified_checkpoint(self):
        self.write_inputs()
        original_receipt = self.pins["receipt_sha256"]
        self.revocations["revoked_checkpoint_sha256s"].append(self.entry["checkpoint_sha256"])
        current_pin = self.write_json(self.revocations_path, self.revocations)
        with self.assertRaisesRegex(ValueError, "revocations SHA-256 mismatch"):
            self.verify()
        self.pins["revocations_sha256"] = current_pin
        self.assertEqual(self.pins["receipt_sha256"], original_receipt)
        with self.assertRaisesRegex(ValueError, "is revoked"):
            self.verify()

    def test_missing_independent_receipt_or_revocation_snapshot_is_rejected(self):
        self.write_inputs()
        self.receipt_path.unlink()
        with self.assertRaises(FileNotFoundError):
            self.verify()
        self.write_inputs()
        self.revocations_path.unlink()
        with self.assertRaises(FileNotFoundError):
            self.verify()

    def test_verifies_immutable_identity_before_accepting_json(self):
        self.write_inputs()
        self.inventory_path.write_bytes(b"not JSON")
        with self.assertRaisesRegex(ValueError, "inventory SHA-256 mismatch"):
            self.verify()
        self.inventory["revision"] = "b" * 40
        self.write_inputs()
        with self.assertRaisesRegex(ValueError, "revision differs"):
            self.verify()
        self.inventory["revision"] = self.revision
        self.write_inputs()
        body = self.receipt_path.read_bytes()
        body = b'{"schema": "duplicate", ' + body[1:]
        self.receipt_path.write_bytes(body)
        with self.assertRaisesRegex(ValueError, "independent receipt SHA-256 mismatch"):
            self.verify()
        self.pins["receipt_sha256"] = hashlib.sha256(body).hexdigest()
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            self.verify()

    def test_cli_produces_no_success_output_for_a_forged_receipt(self):
        self.write_inputs()
        command = [sys.executable, qualification.__file__,
                   "--artifact-root", str(self.artifacts), "--inventory", str(self.inventory_path),
                   "--receipt", str(self.receipt_path), "--revocations", str(self.revocations_path),
                   "--revision", self.revision, "--receipt-sha256", self.pins["receipt_sha256"],
                   "--revocations-sha256", self.pins["revocations_sha256"]]
        passed = subprocess.run(command, capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(passed.stdout)["promoted_checkpoints"], 6)
        self.receipt_path.write_bytes(b"forged receipt")
        rejected = subprocess.run(command, capture_output=True, text=True, check=False)
        self.assertEqual(rejected.returncode, 2)
        self.assertEqual(rejected.stdout, "")
        self.assertIn("independent receipt SHA-256 mismatch", rejected.stderr)


if __name__ == "__main__":
    unittest.main()
