"""Offline contracts for verified cross-revision native component reuse."""

import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import fleetworks_nightly_component as component
from fleetworks_platform import PlatformInfo


HEAD = "a" * 40
NEXT = "b" * 40
LINUX = "x86_64-unknown-linux-gnu"
MAC = "aarch64-apple-darwin"


class ComponentTests(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.output = self.base / "artifact"
        self.binary = self.base / "cargo-output"
        self.binary.write_bytes(b"\x7fELF\x02\x01" + bytes(10) + b"\x03\x00\x3e\x00")
        self.origin = dict(source=HEAD, run_id="312", run_attempt=1)
        self.enterContext(mock.patch.dict(os.environ, GITHUB_RUN_ID="312", GITHUB_RUN_ATTEMPT="1",
                                          FLEETWORKS_PACK_VERSION="old", FLEETWORKS_HEAD=HEAD,
                                          FLEETWORKS_PACK_REVISION=HEAD, FLEETWORKS_BUNDLED_CATALOG="/stale"))
        self.fingerprints = self.enterContext(mock.patch.object(
            component.inputs, "fingerprints", return_value={name: "c" * 64 for name in component.PRODUCTS}))
        self.checkout = self.enterContext(mock.patch.object(component.candidate, "repository_identity",
                                                           return_value=(HEAD, False)))
        self.enterContext(mock.patch.object(component, "detect", return_value=PlatformInfo(
            "Linux", "x86_64", "x86_64", False, LINUX, "1.95.0", LINUX, "linux/amd64")))
        self.enterContext(mock.patch.object(component.candidate, "validate_toolchain"))
        self.check_backend = self.enterContext(mock.patch.object(component.candidate, "verify_engine_free"))
        self.tools = self.enterContext(mock.patch.object(component.candidate, "_run", side_effect=self.tool))
        self.cargo = self.enterContext(mock.patch.object(component.candidate, "_run_cargo",
                                                         side_effect=self.compiler))

    def tool(self, command, **kwargs):
        if command[0] == "readelf":
            return "(NEEDED) Shared library: [libc.so.6]"
        self.assertEqual(command[:3], ["cargo", "tree", "--locked"])
        return command[command.index("-p") + 1] + " v1.0.0"

    def compiler(self, command, *, environment, timeout):
        self.assertTrue(command[1].endswith("scripts/agent_cargo.py"))
        self.assertIn("--locked", command)
        self.assertIn("--release", command)
        self.assertEqual(environment["FLEETWORKS_CHANNEL"], "nightly")
        self.assertEqual(environment["CARGO_PROFILE_RELEASE_OPT_LEVEL"], "2")
        for key in ("FLEETWORKS_PACK_VERSION", "FLEETWORKS_PACK_REVISION", "FLEETWORKS_BUNDLED_CATALOG",
                    "FLEETWORKS_HEAD", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"):
            self.assertNotIn(key, environment)
        name = command[command.index("--bin") + 1]
        return "\n".join(map(json.dumps, [
            dict(reason="compiler-artifact", package_id=name + "@1.0.0",
                 target=dict(name=name, kind=["bin"]), executable=str(self.binary)),
            dict(reason="build-finished", success=True),
        ]))

    def test_clean_host_build_can_be_staged_at_another_matching_revision(self):
        for product, executable in (("embedded", "argos-api-host"), ("vigil", "fleetworks-vigil"),
                                    ("bbk", "fleetworks-bbk")):
            with self.subTest(product=product):
                directory = self.base / product
                component.build(directory, product, LINUX, HEAD)
                self.assertIn(executable, self.cargo.call_args.args[0])
                raw = component.verify(directory, product, LINUX, NEXT, **self.origin)
                self.fingerprints.assert_called_with(NEXT, LINUX)
                self.assertEqual(raw.read_bytes(), self.binary.read_bytes())
                self.assertFalse(raw.stat().st_mode & 0o111)
        self.check_backend.assert_called_once()

    def test_changed_input_or_wrong_origin_requires_a_new_artifact(self):
        component.build(self.output, "embedded", LINUX, HEAD)
        for key, value in (("source", NEXT), ("run_id", "313"), ("run_attempt", 2)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                component.verify(self.output, "embedded", LINUX, NEXT, **{**self.origin, key: value})
        for product, target in (("bbk", LINUX), ("embedded", MAC)):
            with self.assertRaises(ValueError):
                component.verify(self.output, product, target, NEXT, **self.origin)
        self.fingerprints.return_value["embedded"] = "e" * 64
        with self.assertRaises(ValueError):
            component.verify(self.output, "embedded", LINUX, NEXT, **self.origin)

    def test_reject_tampering_even_with_same_size_or_same_bytes_through_a_link(self):
        component.build(self.output, "bbk", LINUX, HEAD)
        binary = self.output / "binary"
        binary.write_bytes(b"x" * binary.stat().st_size)
        with self.assertRaises(ValueError):
            component.verify(self.output, "bbk", LINUX, NEXT, **self.origin)
        binary.unlink()
        binary.symlink_to(self.binary)
        with self.assertRaises(ValueError):
            component.verify(self.output, "bbk", LINUX, NEXT, **self.origin)

    def test_reject_ambiguous_receipt_and_extra_files(self):
        component.build(self.output, "vigil", LINUX, HEAD)
        receipt = self.output / "component.json"
        raw = receipt.read_text()
        for malformed in ('{"format":1,' + raw[1:], raw.replace('"run_attempt": 1', '"run_attempt": true')):
            receipt.write_text(malformed)
            with self.assertRaises(ValueError):
                component.verify(self.output, "vigil", LINUX, NEXT, **self.origin)
        receipt.write_text(raw)
        (self.output / "another").touch()
        with self.assertRaises(ValueError):
            component.verify(self.output, "vigil", LINUX, NEXT, **self.origin)

    def test_wrong_host_dirty_source_and_forbidden_dependency_fail_before_cargo_build(self):
        with self.assertRaises(ValueError):
            component.build(self.output, "bbk", MAC, HEAD)
        self.tools.side_effect = None
        self.tools.return_value = "fleetworks-bbk v1.0.0\nargos-api-host v1.0.0"
        with self.assertRaisesRegex(ValueError, "dependency graph"):
            component.build(self.output, "bbk", LINUX, HEAD)
        self.checkout.return_value = HEAD, True
        with self.assertRaisesRegex(ValueError, "clean checkout"):
            component.build(self.output, "embedded", LINUX, HEAD)
        self.cargo.assert_not_called()
        self.assertFalse(self.output.exists())

    def test_invalid_architecture_never_reaches_artifact_directory(self):
        self.binary.write_bytes(b"invalid")
        with self.assertRaisesRegex(ValueError, "ELF executable"):
            component.build(self.output, "bbk", LINUX, HEAD)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
