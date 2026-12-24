"""Packaging contracts with synthetic receipts and an inert ELF fixture."""

import base64
import json
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from xml.etree import ElementTree
import zipfile

import fleetworks_candidate as candidate
import fleetworks_linux_installer as installer
import fleetworks_products as products
import fleetworks_verify as verify

LINUX = "x86_64-unknown-linux-gnu"
SHA = "a" * 40


class ProductTests(unittest.TestCase):
    @mock.patch("time.sleep")
    @mock.patch("subprocess.run")
    def test_retry_only_busy_disk_image(self, run, sleep):
        with tempfile.TemporaryDirectory() as root:
            image = Path(root) / "test.dmg"
            busy = subprocess.CalledProcessError(1, "hdiutil", stderr="Resource busy")
            run.side_effect = [busy, None]
            products.create_dmg(Path(root), image, "Test")
            self.assertEqual(run.call_count, 2)
            sleep.assert_called_once_with(3)
            run.reset_mock()
            run.side_effect = subprocess.CalledProcessError(1, "hdiutil", stderr="Permission denied")
            with self.assertRaisesRegex(RuntimeError, "Permission denied"):
                products.create_dmg(Path(root), image, "Test")
            self.assertEqual(run.call_count, 1)
            run.reset_mock()
            run.side_effect = busy
            with self.assertRaisesRegex(RuntimeError, "Resource busy"):
                products.create_dmg(Path(root), image, "Test")
            self.assertEqual(run.call_count, 3)

    def test_trusted_scope_runs_from_scripts_only_archive(self):
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            for script in ("fleetworks_product_scope.py", "fleetworks_verify.py"):
                shutil.copyfile(Path(__file__).with_name(script), folder / script)
            head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
            selected = subprocess.check_output([sys.executable, "-EsB", str(folder / "fleetworks_product_scope.py"),
                                                "--head", head, "--base", ""])
            self.assertEqual(set(json.loads(selected)), set(products.PRODUCTS))

    def test_scope_boundaries(self):
        for product in ("bbk", "vigil"):
            path = f"apps/fleetworks-{product}/src/ui.rs"
            self.assertEqual(verify.affected_products([path]), {product})
            self.assertFalse(verify.path_scopes(path))
            self.assertFalse(verify.images_for(path))
        for path in ("Cargo.lock", "crates/fleetworks-ui/src/lib.rs", "crates/fleetworks-launch/src/lib.rs",
                     "new/unknown.rs", "crates/fleetworks-migration/src/lib.rs"):
            self.assertEqual(verify.affected_products([path]), set(products.PRODUCTS))
        self.assertEqual(verify.affected_products(["apps/fleetworks-desktop/src/app.rs"]), {"venture"})
        self.assertEqual(verify.affected_products(["crates/fleetworks-updater/src/lib.rs"]), {"venture"})

    def test_native_commands_and_dependency_boundary(self):
        for product, name in products.PRODUCTS.items():
            command = candidate.cargo_native_command(LINUX, "debug", product=product)
            self.assertEqual(command[command.index("--bin") + 1], name)
            self.assertEqual(command[command.index("-p") + 1], name)
            self.assertIn("--locked", command)
            self.assertFalse(verify.PRODUCT_MODEL_ASSETS[product])
        self.assertEqual(verify.PRODUCT_MODEL_ASSETS["combined"], verify.REQUIRED_MODEL_ASSETS)
        with self.assertRaises(ValueError):
            candidate.cargo_native_command(LINUX, "debug", product="../other")
        listing = "fleetworks-bbk v1.0.0\nrusqlite v0.1.0\n"
        products.verify_dependencies("bbk", listing)
        for name in ("fleetworks-desktop", "bbk-trainer", "argos-api-host", "surrealdb", "fleetworks-workstation"):
            with self.assertRaises(ValueError):
                products.verify_dependencies("bbk", listing + name + " v1.0.0")

    def test_bundle_identity(self):
        icons = set()
        for product, name in products.PRODUCTS.items():
            with self.subTest(product=product), tempfile.TemporaryDirectory() as tmp:
                target = "aarch64-apple-darwin"
                app = Path(tmp) / candidate.native_bundle_name(target, product=product)
                executable = products.stage(app, Path(__file__), product, target, "1.2.3", release=False)
                self.assertEqual(executable, app / "Contents/MacOS" / name)
                info = products.plistlib.loads((app / "Contents/Info.plist").read_bytes())
                self.assertEqual(info["CFBundleIdentifier"], products.BUNDLE_IDS[product])
                self.assertEqual(info["CFBundleExecutable"], name)
                self.assertEqual(info["CFBundleShortVersionString"], "1.2.3")
                icon_name = "Fleetworks.icns" if product == "venture" else f"{name}.icns"
                self.assertEqual(info["CFBundleIconFile"], icon_name)
                icon = (app / "Contents/Resources" / icon_name).read_bytes()
                self.assertEqual(icon[:4], b"icns")
                self.assertEqual(struct.unpack(">I", icon[4:8])[0], len(icon))
                self.assertNotIn(icon, icons)
                icons.add(icon)
                archive = Path(tmp) / "app.zip"
                candidate._zip_app(app, archive)
                with zipfile.ZipFile(archive) as payload:
                    name = f"{app.name}/Contents/Resources/{icon_name}"
                    method = zipfile.ZIP_DEFLATED if product == "venture" else zipfile.ZIP_STORED
                    self.assertEqual(payload.getinfo(name).compress_type, method)
                    self.assertEqual(payload.read(name), icon)
                    self.assertIsNone(payload.testzip())

    @unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64"
                         and shutil.which("readelf"), "requires Linux ELF tools")
    def test_real_archives_contain_only_selected_runtime(self):
        icons = set()
        for product in ("bbk", "vigil"):
            with self.subTest(product=product), tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                receipt = products.package(folder, Path("/usr/bin/true"), product, LINUX, "1.0.0", SHA)
                path = next(folder.glob("*.zip"))
                with zipfile.ZipFile(path) as archive:
                    files = {i.filename: i.file_size for i in archive.infolist() if not i.is_dir()}
                    self.assertEqual(files, {k: v["bytes"] for k, v in receipt["files"].items()})
                    self.assertEqual(len(files), 3)
                    executable = f"fleetworks-{product}"
                    self.assertIn(f"bin/{executable}", files)
                    self.assertTrue(all(executable in key for key in files))
                    entry = archive.read(f"share/applications/{executable}.desktop").decode().splitlines()
                    self.assertIn(f"Icon={executable}", entry)
                    self.assertIn(f"StartupWMClass={executable}", entry)
                    svg = ElementTree.fromstring(archive.read(f"share/icons/hicolor/scalable/apps/{executable}.svg"))
                    image = svg.find("{http://www.w3.org/2000/svg}image")
                    url = image.attrib["{http://www.w3.org/1999/xlink}href"]
                    prefix = "data:image/png;base64,"
                    self.assertTrue(url.startswith(prefix))
                    icon = base64.b64decode(url[len(prefix):], validate=True)
                    self.assertEqual(icon[:8], b"\x89PNG\r\n\x1a\n")
                    self.assertEqual(struct.unpack(">II", icon[16:24]), (256, 256))
                    self.assertNotIn(icon, icons)
                    icons.add(icon)
                self.assertEqual(candidate.sha256(path), receipt["packages"][path.name]["sha256"])

    @unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64"
                         and shutil.which("readelf") and shutil.which("dpkg-deb"), "requires Linux package tools")
    def test_linux_installers_and_retained_data(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch("os.geteuid", return_value=1000):
            folder = Path(tmp)
            receipt = products.package(folder, Path("/usr/bin/true"), "venture", LINUX, "1.0.0", SHA)
            self.assertEqual({Path(name).suffix for name in receipt["packages"]}, {".run", ".deb"})
            package = next(folder.glob("*.run"))
            data = folder / "Data Directory"
            data.mkdir()
            retained = data / "records"
            retained.write_text("keep")
            for _ in range(2):
                installer.install(package, data)
            root = data / "Fleetworks/applications/venture/current"
            self.assertEqual((root / installer.BINARY).read_bytes(), Path("/usr/bin/true").read_bytes())
            self.assertEqual(retained.read_text(), "keep")
            shortcut = data / "applications/fleetworks-desktop.desktop"
            self.assertIn(f'Exec="{root / installer.BINARY}"', shortcut.read_text())
            damaged = folder / "bad.run"
            with zipfile.ZipFile(package) as original, zipfile.ZipFile(damaged, "w") as output:
                for name in original.namelist():
                    output.writestr(name, b"bad" if name == installer.BINARY else original.read(name))
            with self.assertRaises(ValueError):
                installer.install(damaged, data)
            self.assertEqual((root / installer.BINARY).read_bytes(), Path("/usr/bin/true").read_bytes())


class ProductInventoryTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.plan = {"products": ["bbk"], "head": SHA, "channel": "stable", "version": "1.0.0",
                     "team": "ABCDEF1234", "product_receipts": {},
                     "previous_products": {"format": 3, "packages": []}}
        self.stage("bbk")

    def stage(self, product):
        for target in products.NATIVE_TARGETS:
            mac = target in products.DARWIN_NATIVE_TARGETS
            binary = ("Contents/MacOS/" if mac else "bin/") + products.PRODUCTS[product]
            name = target + "-" + candidate.native_manifest_name(target, product=product)
            path = self.directory / name
            package = self.directory / f"{product}-1.0.0-{target}.zip"
            package.write_bytes(b"sample")
            data = {"profile": "release", "revision": SHA, "target": target, "product": product,
                    "format": 1, "version": "1.0.0", "models": [], "notarized_team": self.plan["team"],
                    "bundle_id": products.BUNDLE_IDS[product], "packages": {
                        package.name: {"sha256": candidate.sha256(package), "bytes": 6}},
                    "files": {binary: {"owner": product, "version": "1.0.0", "bytes": 12}}}
            path.write_text(json.dumps(data))
            self.plan["product_receipts"][name] = candidate.sha256(path)

    def test_product_inventory_and_partial_release(self):
        payload = products.product_payload(self.plan, self.directory)
        self.assertEqual(len(payload), 7)
        self.assertEqual(products.product_payload(self.plan, self.directory, inventory=True), payload)
        previous = json.loads(payload["products.json"].read_text())
        self.assertEqual(len(previous["packages"]), 3)
        self.plan.update(previous_products=previous, products=["vigil"], product_receipts={})
        self.stage("vigil")
        products.product_payload(self.plan, self.directory)
        items = json.loads(payload["products.json"].read_text())["packages"]
        self.assertEqual(items[3:], previous["packages"])
        self.assertTrue(all(item["rollout"] == "paused" for item in items))
        self.assertEqual({item["product"] for item in items}, {"bbk", "vigil"})

    def test_partial_draft_recovery_uses_only_approved_build_inputs(self):
        payload = products.product_payload(self.plan, self.directory)
        recovery = self.directory / "assets"
        recovery.mkdir()
        for name, source in payload.items():
            shutil.copyfile(source, recovery / name)
        self.assertEqual(products.product_payload(self.plan, self.directory), payload)
        next(self.directory.glob("*.inventory.json")).unlink()
        with self.assertRaises(ValueError):
            products.product_payload(self.plan, self.directory)

    def test_missing_damaged_unsigned_or_conflicting_payload(self):
        with self.assertRaises(ValueError):
            products.product_payload(dict(self.plan, team="WRONG01234"), self.directory)
        name = next(iter(self.plan["product_receipts"]))
        receipt = self.directory / name
        data = json.loads(receipt.read_text())
        data["profile"] = "preview"
        receipt.write_text(json.dumps(data))
        with self.assertRaises(ValueError):
            products.product_payload(self.plan, self.directory)
        self.plan["product_receipts"][name] = candidate.sha256(receipt)
        with self.assertRaises(ValueError):
            products.product_payload(self.plan, self.directory)
        self.stage("bbk")
        next(self.directory.glob("*.zip")).write_bytes(b"wrong!")
        with self.assertRaises(ValueError):
            products.product_payload(self.plan, self.directory)
        self.stage("bbk")
        receipt.unlink()
        with self.assertRaises(ValueError):
            products.product_payload(self.plan, self.directory)


if __name__ == "__main__":
    unittest.main()
