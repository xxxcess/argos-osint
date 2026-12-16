"""Offline tests for BBK-3 artifact and replay checks."""

from copy import deepcopy
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest import mock

import fleetworks_bbk_recovery as recovery
from fleetworks_bbk_pack import PACK_FILES


REVISION = "1" * 40
WEIGHTS = b"synthetic pack bytes used for validation tests"
CHECKSUM = recovery.sha256_bytes(WEIGHTS)


def receipt(phase):
    fallback = phase == "corrupt"
    source = "fallback" if fallback else "autopilot"
    return {"accepted": 1, "revision": 2, "replayed": False, "source": source,
            "events": [{"event": "action", "source": source}],
            "autopilot": [{"source": source, "ran": 1,
                           "policy": {"checksum": None if fallback else CHECKSUM,
                                      "model_version": None if fallback else 1,
                                      "fallback": "invalid_policy" if fallback else None}}]}


def history_for(session_name, value):
    return {"session": session_name, "perspective": "P1", "live_revision": value["revision"],
            "turns": [{"turn": 0}, {"turn": 1, "events": [{"event": "turn_ended", "seq": 2}],
                                   "autopilot": value["autopilot"]}]}


class BbkRecoveryTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.app = self.root / "Fleetworks"
        self.models = self.root / "workstation-models"
        self.venv = self.root / "venv"
        self.venv.mkdir()
        self.pack = self.models / "models/bbk"
        self.binary = self.app / "bin/argos-api-host"
        self.native_manifest = self.app / "share/fleetworks/fleetworks-manifest.json"
        self.binary.parent.mkdir(parents=True)
        # The architecture reader checks this fixed header. No test executes it.
        self.binary.write_bytes(b"\x7fELF\x02\x01" + bytes(10) + struct.pack("<HH", 2, 62))
        self.binary.chmod(0o700)
        self.native_manifest.parent.mkdir(parents=True)
        self.native_pin = self.write_native_manifest()
        self.pack.mkdir(parents=True)
        for name in PACK_FILES:
            (self.pack / name).write_bytes(WEIGHTS if name == recovery.CHECKPOINT else b"fixture")
        self.pack_pin = self.write_pack_manifest()

    def write_native_manifest(self, **overrides):
        value = {"target": "x86_64-unknown-linux-gnu", "revision": REVISION, "dirty": False,
                 "companion": {"relative_path": "bin/argos-api-host", "sha256": recovery.sha256(self.binary)},
                 **overrides}
        self.native_manifest.write_text(json.dumps(value), encoding="utf-8")
        return recovery.sha256(self.native_manifest)

    def write_pack_manifest(self, **overrides):
        value = {"source": REVISION, "model": "Fleetworks MoE", "checkpoint": recovery.CHECKPOINT,
                 "checkpoint_sha256": CHECKSUM, "checkpoint_version": 1, **overrides}
        (self.pack / "manifest.json").write_text(json.dumps(value), encoding="utf-8")
        lines = (f"{recovery.sha256(self.pack / name)}  models/bbk/{name}\n" for name in PACK_FILES)
        sums = self.models / "SHA256SUMS"
        sums.write_text("".join(lines), encoding="utf-8")
        return recovery.sha256(sums)

    def test_rejects_untrusted_native_manifest_or_companion_bytes(self):
        with self.assertRaisesRegex(ValueError, "Native manifest SHA-256 mismatch"):
            recovery.verify_companion(self.app, REVISION, "0" * 64)
        self.binary.write_bytes(b"changed executable")
        with self.assertRaisesRegex(ValueError, "Companion SHA-256 mismatch"):
            recovery.verify_companion(self.app, REVISION, self.native_pin)

    def test_rejects_dirty_or_retained_companion_from_another_revision(self):
        for fields, message in [
            ({"dirty": True}, "clean revision"),
            ({"revision": "2" * 40}, "clean revision"),
            ({"dependency_provenance": {"embedded_bundle": {"revision": "2" * 40}}}, "retained"),
        ]:
            with self.subTest(fields=fields), self.assertRaisesRegex(ValueError, message):
                recovery.verify_companion(self.app, REVISION, self.write_native_manifest(**fields))

    def test_rejects_wrong_pack_digest_revision_or_checkpoint_pin(self):
        with self.assertRaisesRegex(ValueError, "SHA256SUMS digest mismatch"):
            recovery.verified_pack(self.models, REVISION, "0" * 64)
        for fields, message in [({"source": "2" * 40}, "source revision"),
                                ({"checkpoint_sha256": "0" * 64}, "manifest checkpoint SHA-256")]:
            with self.subTest(fields=fields), self.assertRaisesRegex(ValueError, message):
                recovery.verified_pack(self.models, REVISION, self.write_pack_manifest(**fields))

    def test_rejects_changed_runner_and_symlinked_checkpoint(self):
        runner = self.pack / "runner.py"
        runner.write_bytes(b"changed runner")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch: runner.py"):
            recovery.verified_pack(self.models, REVISION, self.pack_pin)
        checkpoint = self.pack / recovery.CHECKPOINT
        external = self.root / "original-weights"
        checkpoint.rename(external)
        checkpoint.symlink_to(external)
        with self.assertRaisesRegex(ValueError, "symlink"):
            recovery.verified_pack(self.models, REVISION, self.pack_pin)
        self.assertEqual(external.read_bytes(), WEIGHTS)

    def test_rejects_duplicate_checksum_entries(self):
        sums = self.models / "SHA256SUMS"
        first = sums.read_text(encoding="utf-8").splitlines()[0]
        with sums.open("a", encoding="utf-8") as output:
            output.write(first + "\n")
        with self.assertRaisesRegex(ValueError, "Duplicate model pack checksum"):
            recovery.verified_pack(self.models, REVISION, recovery.sha256(sums))

    def test_learned_decision_requires_verified_digest_and_version(self):
        for fields in ({"checksum": "0" * 64}, {"model_version": True}, {"fallback": "timeout"}):
            with self.subTest(fields=fields):
                value = receipt("restored")
                value["autopilot"][0]["policy"].update(fields)
                with self.assertRaisesRegex(ValueError, "verified checkpoint"):
                    recovery.validate_decisions(value, checksum=CHECKSUM, model_version=1)

    def test_corrupt_phase_requires_explicit_fallback_without_checkpoint(self):
        for fields, message in [({"checksum": CHECKSUM}, "invalid model provenance"),
                                ({"model_version": 1}, "invalid model provenance"),
                                ({"fallback": "missing_policy"}, "did not report invalid policy")]:
            with self.subTest(fields=fields):
                value = receipt("corrupt")
                value["autopilot"][0]["policy"].update(fields)
                with self.assertRaisesRegex(ValueError, message):
                    recovery.validate_decisions(value, checksum=None, model_version=1)
        with self.assertRaisesRegex(ValueError, "wrong producer"):
            recovery.validate_decisions(receipt("corrupt"), checksum=CHECKSUM, model_version=1)

    def test_rejects_no_op_or_unrecorded_turn(self):
        for fields, message in [({"accepted": 0}, "newly accepted"), ({"replayed": True}, "newly accepted"),
                                ({"autopilot": []}, "No recorded"), ({"source": "fallback"}, "Turn source"),
                                ({"events": []}, "committed Auto pilot actions")]:
            with self.subTest(fields=fields), self.assertRaisesRegex(ValueError, message):
                recovery.validate_decisions({**receipt("initial"), **fields}, checksum=CHECKSUM, model_version=1)

    def test_rejects_changed_saved_events_or_replayed_decisions(self):
        original = receipt("initial")
        saved = history_for("S1", original)
        earlier = recovery.Play({"session": "S1", "perspective": "P1"}, original, saved, {})
        changed_events = deepcopy(saved)
        changed_events["turns"][1]["events"][0]["seq"] = 3
        changed_retry = deepcopy(original)
        changed_retry["replayed"] = True
        changed_retry["autopilot"][0]["policy"]["checksum"] = "0" * 64
        for responses, message in [([changed_events], "changed across restart"),
                                   ([saved, changed_retry], "receipt differs"),
                                   ([saved, {**original, "replayed": True}, changed_events], "Retry changed")]:
            with self.subTest(message=message):
                ipc = mock.Mock()
                ipc.request_json.side_effect = [(response, 0) for response in responses]
                with self.assertRaisesRegex(ValueError, message):
                    recovery.verify_replay(ipc, {}, earlier)

    def test_replacing_scratch_checkpoint_never_writes_through_a_symlink(self):
        model = self.root.resolve() / "scratch-model"
        model.mkdir()
        checkpoint = model / recovery.CHECKPOINT
        original = self.pack / recovery.CHECKPOINT
        checkpoint.symlink_to(original)
        recovery.replace_scratch_checkpoint(model, b"")
        self.assertFalse(checkpoint.is_symlink())
        self.assertEqual(checkpoint.read_bytes(), b"")
        self.assertEqual(original.read_bytes(), WEIGHTS)

    def test_driver_keeps_corruption_in_scratch_and_reopens_both_sessions(self):
        opened, saved, reads = [], {}, []
        context = {"registration_id": "test-registration"}

        def fake_companion(binary, state, *, client_name, isolated_root):
            self.assertEqual(binary, self.binary)
            self.assertEqual(client_name, "fleetworks-bbk-recovery")
            phase = isolated_root.name
            checkpoint = state / "models/bbk" / recovery.CHECKPOINT
            self.assertEqual(checkpoint.read_bytes(), b"" if phase == "corrupt" else WEIGHTS)
            self.assertEqual((self.pack / recovery.CHECKPOINT).read_bytes(), WEIGHTS)
            ipc = mock.Mock()
            opened.append((phase, state, ipc))
            ipc.proc.pid = 500 + len(opened)
            ipc.hello.return_value = {"compatible": True, "capabilities": {"deployment_id": "deployment"}}
            ipc.shutdown.return_value = ({"checkpointed": True}, 0)

            def answer(request, *, registration):
                op, args = request["op"], request.get("args", {})
                if op == "registration_ensure":
                    self.assertEqual(phase, "initial")
                    return {"registration_id": "test-registration", "revision": 1}, 0
                if op == "registration_context":
                    return {"context": context}, 0
                self.assertEqual(registration, context)
                if op == "apps_list":
                    return {"apps": [{"id": "bbk", "phase": "ready",
                                      "capabilities": [recovery.MOE_CAPABILITY]}]}, 0
                if op == "bbk_session_create":
                    self.assertEqual(args["simulation"], {"mode": "classic", "initial_hour": 12})
                    return {"ruleset_version": 4, "session": phase, "first_team": "P1",
                            "controller_epoch": 0, "revision": 1, "turn": 1}, 0
                earlier = args["session"]
                if op == "bbk_autopilot" and earlier == phase:
                    saved[earlier] = receipt(phase)
                    return saved[earlier], 0
                if op == "bbk_autopilot":
                    return {**saved[earlier], "replayed": True}, 0
                self.assertEqual(op, "bbk_history")
                reads.append((phase, earlier))
                return history_for(earlier, saved[earlier]), 0

            ipc.request_json.side_effect = answer
            return ipc

        with (mock.patch.object(recovery, "LocalIpcSession", side_effect=fake_companion),
              mock.patch.object(recovery, "check_cpu_venv", return_value="2.8.0+cpu")):
            report = recovery.run_recovery(self.app, self.models, self.venv, REVISION, self.native_pin, self.pack_pin)
        self.assertEqual([phase for phase, _, _ in opened], ["initial", "corrupt", "restored"])
        states = {state for _, state, _ in opened}
        self.assertEqual(len(states), 1)
        self.assertFalse(next(iter(states)).exists())
        for _, _, ipc in opened:
            ipc.shutdown.assert_called_once()
            ipc.close_unconditionally.assert_called_once()
        self.assertEqual(reads.count(("restored", "initial")), 2)
        self.assertEqual(reads.count(("restored", "corrupt")), 2)
        self.assertEqual(report["phases"]["restored"]["first_decision_checksum"], CHECKSUM)
        self.assertEqual(report["phases"]["corrupt"]["first_decision_fallback"], "invalid_policy")
        self.assertEqual((self.pack / recovery.CHECKPOINT).read_bytes(), WEIGHTS)


if __name__ == "__main__":
    unittest.main()
