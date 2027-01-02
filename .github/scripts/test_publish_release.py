"""Offline release guards: no Docker, GitHub, builds or credentials are used."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from inbox_qa_smoke_receipt import build_release_receipt

SPEC = importlib.util.spec_from_file_location("publish_release", Path(__file__).with_name("publish_release.py"))
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)


class PublicationTests(unittest.TestCase):
    def plan(self, branch="main"):
        head = "a" * 40
        version = "1.2.3" if branch == "main" else f"1.2.3-{branch}.1.g{head}"
        return {"publish": True, "head": head, "version": version, "image_tag": version,
                "event": "push", "ref": f"refs/heads/{branch}",
                "channel": "stable" if branch == "main" else branch,
                "native": False, "bert": False, "image_targets": ["runtime", "web"],
                "tag": "v" + version, "prerelease": branch != "main"}

    def test_dev_cannot_promote_stable_or_cross_branch_assets(self):
        for key, value in (("channel", "stable"), ("prerelease", False), ("tag", "v1.2.3"),
                           ("image_tag", "1.2.3"), ("ref", "refs/heads/main"), ("event", "pull_request")):
            plan = self.plan("dev")
            plan[key] = value
            with self.subTest(key=key), mock.patch.object(release, "validate_images") as validate:
                with self.assertRaises(ValueError):
                    release.publish(plan, Path("."))
                validate.assert_not_called()

    def manifests(self, directory, plan):
        result = {}
        for index, arch in enumerate(("amd64", "arm64")):
            archive_name = f"fleetworks-images-linux-{arch}.tar.gz"
            archive_bytes = f"synthetic-images-{arch}".encode()
            archive_digest = release.hashlib.sha256(archive_bytes).hexdigest()
            (directory / archive_name).write_bytes(archive_bytes)
            (directory / f"{archive_name}.sha256").write_text(f"{archive_digest}  {archive_name}\n")
            images = {role: {"repository": "ghcr.io/synthetic/fleetworks-" + role,
                             "digest": "sha256:" + str(index + offset + 1) * 64}
                      for offset, role in enumerate(plan["image_targets"])}
            value = {"revision": plan["head"], "version": plan["version"], "image_tag": plan["image_tag"],
                     "arch": arch, "selected": plan["image_targets"], "images": images,
                     "archive": {"name": archive_name, "sha256": archive_digest, "bytes": len(archive_bytes)}}
            (directory / f"release-images-{arch}.json").write_text(json.dumps(value))
            result[arch] = value
        return result

    def bert_bundles(self, directory, plan):
        for arch in ("amd64", "arm64"):
            bundle_dir = directory / f"atlas-bert-bundle-{arch}"
            evidence_dir = directory / f"atlas-bert-evidence-{arch}"
            bundle_dir.mkdir(parents=True, exist_ok=True)
            evidence_dir.mkdir(parents=True, exist_ok=True)
            archive_name = f"atlas-bert-linux-{arch}.tar.gz"
            payload = f"synthetic-bert-{arch}".encode()
            digest = release.hashlib.sha256(payload).hexdigest()
            (bundle_dir / archive_name).write_bytes(payload)
            evidence = {
                "arch": arch,
                "source_sha": plan["head"],
                "status": "passed",
                "dirty": False,
                "unit_tests_passed": 3,
                "build_inference": {"status": "passed"},
                "extracted_inference": {"status": "passed"},
                "archive": {"file": archive_name, "bytes": len(payload), "sha256": digest},
            }
            (evidence_dir / "evidence.json").write_text(json.dumps(evidence))

    def qa_pack_pairs(self, directory, plan):
        for target in release.INBOX_QA_TARGETS:
            target_dir = directory / target
            target_dir.mkdir()
            native_digest = "f" * 64
            if target.endswith("-apple-darwin") or plan.get("native_linux", False):
                extension = ".tar.gz" if target == release.LINUX_DESKTOP else ".zip"
                native = target_dir / f"Fleetworks-{plan['version']}-example-{target}{extension}"
                native.write_bytes(f"native archive {target}".encode())
                native_digest = release.sha256(native)
                native.with_name(native.name + ".sha256").write_text(f"{native_digest}  {native.name}\n")
                manifest_name = release.LINUX_MANIFEST if target == release.LINUX_DESKTOP else release.NATIVE_MANIFEST
                (target_dir / manifest_name).write_text(json.dumps({
                    "revision": plan["head"], "version": plan["version"], "dirty": False,
                    "profile": "release", "target": target,
                }))
            archive = target_dir / f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz"
            archive.write_bytes(f"QA archive {target}".encode())
            receipt = archive.with_name(archive.name + ".digests.json")
            pack = {
                "target": target, "source_sha": plan["head"], "chat_model": "gpt2-small",
                "model_revision": release.GENERATOR_REVISION, "archive_bytes": archive.stat().st_size,
                "archive_sha256": release.sha256(archive), "manifest_sha256": "e" * 64,
            }
            evidence = {
                "target": target, "source_sha": plan["head"],
                "generated_dialogue": True,
                "runtime": "embedded-unix-socket",
                "transport_attestation": {
                    "transport": "embedded-unix-socket",
                    "socket_family": "unix",
                    "socket_type": "stream",
                    "protocol_version": 2,
                    "min_protocol_version": 2,
                    "dataset_upload_chunk_bytes": 262144,
                    "dataset_upload_window": 4,
                },
                "terminal_state": "answered", "terminal_events": 1, "model_pid_count": 1,
                "cancelled_terminal_state": "canceled", "cancelled_terminal_events": 1,
            }
            receipt.write_text(json.dumps(build_release_receipt(
                evidence, pack, target=target, head=plan["head"], version=plan["version"],
                native_archive_sha256=native_digest,
            )))

    def pack_payload(self, directory, plan):
        packages = []
        for target in release.INBOX_QA_TARGETS:
            folder = directory / target
            folder.mkdir()
            for product in ("assistant", "embedded"):
                path = folder / f"{product}-{plan['version']}-{target}.zip"
                path.write_bytes(path.name.encode())
                packages.append(dict(signature=path.name, version=plan["version"], revision=plan["head"],
                                     target=target, product=product, bytes=path.stat().st_size,
                                     sha256=release.sha256(path)))
        path = directory / "packs.json"
        path.write_text(json.dumps(dict(format=1, channel=plan["channel"], packages=packages)))
        plan["pack_inventory_sha256"] = release.sha256(path)
        return path

    def test_pack_publication_requires_exact_set_and_review(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            plan = self.plan("dev")
            path = self.pack_payload(directory, plan)
            self.assertEqual(release.pack_payload(self.plan("dev"), directory), {})
            self.assertEqual(len(release.pack_payload(plan, directory)), 7)
            data = json.loads(path.read_bytes())
            for changes in ({"pack_inventory_sha256": "b" * 64}, {"head": "c" * 40},
                            {"channel": "stable"}, {"version": "1.2.4"}):
                with self.subTest(changes=changes), self.assertRaises(ValueError):
                    release.pack_payload({**plan, **changes}, directory)
            first = next(directory.rglob("assistant-*.zip"))
            extra = directory / "embedded-extra.zip"
            extra.write_bytes(b"extra")
            with self.assertRaises(ValueError):
                release.pack_payload(plan, directory)
            extra.unlink()
            original = first.read_bytes()
            first.write_bytes(b"!" * len(original))
            with self.assertRaises(ValueError):
                release.pack_payload(plan, directory)
            first.unlink()
            with self.assertRaises(ValueError):
                release.pack_payload(plan, directory)
            first.write_bytes(original)
            data["packages"][-1] = data["packages"][0]
            path.write_text(json.dumps(data))
            plan["pack_inventory_sha256"] = release.sha256(path)
            with self.assertRaises(ValueError):
                release.pack_payload(plan, directory)

    def test_pack_draft_repairs_only_missing_approved_zip(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            plan = dict(self.plan(), image_targets=[])
            self.pack_payload(directory, plan)
            original = {name: path.read_bytes() for name, path in release.pack_payload(plan, directory).items()}
            hashes = {name: release.hashlib.sha256(data).hexdigest() for name, data in original.items()}
            original["release.json"] = json.dumps(dict(format=2, plan=plan, assets=hashes)).encode()
            missing = next(name for name in original if name.startswith("embedded-"))
            del original[missing]
            info = dict(isDraft=True, targetCommitish=plan["head"], assets=[{"name": name} for name in original])
            uploads = []

            def run(*args, **kwargs):
                if args[:3] == ("gh", "release", "download"):
                    name = args[args.index("--pattern") + 1]
                    (Path(args[-1]) / name).write_bytes(original[name])
                if args[:3] == ("gh", "release", "upload"):
                    uploads.extend(Path(name).name for name in args[4:])

            with mock.patch.object(release, "run", side_effect=run), \
                    mock.patch.object(release, "lookup_release", return_value=info), \
                    mock.patch.object(release, "advance_channel", return_value=False):
                with self.assertRaisesRegex(ValueError, "another source or selection"):
                    release.load_existing(dict(plan, pack_inventory_sha256="b" * 64), info, directory)
                release.publish(plan, directory)
            self.assertEqual(uploads, [missing])
            self.assertEqual(release.sha256(directory / "assets" / missing), hashes[missing])

    def test_failed_or_untrusted_plan_cannot_call_publish_tools(self):
        with tempfile.TemporaryDirectory() as temporary, mock.patch.object(release, "run") as run:
            plan = self.plan()
            plan["publish"] = False
            with self.assertRaises(ValueError):
                release.publish(plan, Path(temporary))
            run.assert_not_called()

    def test_missing_native_architecture_and_changed_source_fail_before_promotion(self):
        for fault in ("missing", "source"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary, mock.patch.object(release, "run") as run:
                directory = Path(temporary)
                plan = self.plan()
                self.manifests(directory, plan)
                path = directory / "release-images-arm64.json"
                if fault == "missing":
                    path.unlink()
                else:
                    value = json.loads(path.read_text())
                    value["revision"] = "b" * 40
                    path.write_text(json.dumps(value))
                with self.assertRaises(ValueError):
                    release.publish(plan, directory)
                run.assert_not_called()

    def test_all_multiarch_indexes_must_verify_before_any_channel_moves(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            plan = self.plan()
            manifests = self.manifests(directory, plan)
            calls = []

            def run(*command, **_kwargs):
                calls.append(command)
                if "inspect" in command:
                    role = "web" if "fleetworks-web:" in command[-1] else "runtime"
                    descriptors = [{"platform": {"os": "linux", "architecture": arch},
                                    "digest": manifests[arch]["images"][role]["digest"]}
                                   for arch in ("amd64", "arm64")]
                    if role == "web":
                        descriptors.pop()
                    return json.dumps({"manifests": descriptors}).encode()
                return b""

            with mock.patch.object(release, "run", side_effect=run), mock.patch.object(release, "lookup_release", return_value=None):
                with self.assertRaisesRegex(ValueError, "inventory mismatch"):
                    release.publish(plan, directory)
            self.assertFalse(any(any(value.endswith(":stable") for value in command) for command in calls))
            self.assertFalse(any(command[0] == "gh" for command in calls))

    def test_duplicate_architecture_manifest_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary, mock.patch.object(release, "run") as run:
            directory = Path(temporary)
            plan = self.plan()
            self.manifests(directory, plan)
            (directory / "extra").mkdir()
            (directory / "extra/release-images-amd64.json").write_text((directory / "release-images-amd64.json").read_text())
            with self.assertRaises(ValueError):
                release.publish(plan, directory)
            run.assert_not_called()

    def test_wrong_existing_tag_and_asset_never_promote_channel(self):
        for fault in ("tag", "asset"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                plan = self.plan()
                self.manifests(directory, plan)
                calls = []
                info = {"isDraft": False, "assets": [{"name": "release.json"}, {"name": "release-images-amd64.json"}]}
                inventory = {"format": 2, "plan": plan, "assets": {"release-images-amd64.json": "0" * 64}}
                def run(*command, **_kwargs):
                    calls.append(command)
                    if command[:2] == ("gh", "api"):
                        return (("b" if fault == "tag" else "a") * 40 + "\n").encode()
                    if command[:3] == ("gh", "release", "download"):
                        destination = Path(command[command.index("--dir") + 1])
                        name = command[command.index("--pattern") + 1]
                        (destination / name).write_text(json.dumps(inventory) if name == "release.json" else "corrupted original")
                    return b""
                with mock.patch.object(release, "run", side_effect=run), mock.patch.object(release, "lookup_release", return_value=info):
                    with self.assertRaises(ValueError):
                        release.publish(plan, directory)
                self.assertFalse(any(command[0] == "docker" for command in calls))
                self.assertFalse(any(command[:3] == ("gh", "release", "upload") for command in calls))

    def test_completed_retry_reuses_original_pair_without_uploading_new_attempt(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            plan = self.plan()
            plan.update(native=True, image_targets=[])
            original = {}
            for target in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
                base = f"Fleetworks-original-attempt-{target}"
                original[base + ".zip"] = b"original immutable archive"
                original[base + ".zip.sha256"] = (release.hashlib.sha256(original[base + ".zip"]).hexdigest() + "  " + base + ".zip\n").encode()
                original[base + ".manifest.json"] = json.dumps({"revision": plan["head"], "version": plan["version"], "dirty": False, "profile": "release", "target": target}).encode()
            inventory = {"format": 2, "plan": plan.copy(), "assets": {name: release.hashlib.sha256(value).hexdigest() for name, value in original.items()}}
            plan["inbox_qa"] = False  # Old inventories omit this unselected optional field.
            original["release.json"] = json.dumps(inventory).encode()
            info = {"isDraft": False, "assets": [{"name": name} for name in original]}
            calls = []
            def run(*command, **_kwargs):
                calls.append(command)
                if command[:2] == ("gh", "api"):
                    return (plan["head"] + "\n").encode()
                if command[:3] == ("gh", "release", "download"):
                    destination = Path(command[command.index("--dir") + 1])
                    name = command[command.index("--pattern") + 1]
                    (destination / name).write_bytes(original[name])
                return b""
            with mock.patch.object(release, "run", side_effect=run), mock.patch.object(release, "lookup_release", return_value=info), mock.patch.object(release, "prepare_current") as prepare, mock.patch.object(release, "lookup_channel", return_value={"object": {"type": "commit", "sha": plan["head"]}}):
                release.publish(plan, directory)
                prepare.assert_not_called()
            self.assertFalse(any(command[:3] == ("gh", "release", "upload") for command in calls))
            self.assertEqual(len(list((directory / "assets").glob("*.zip"))), 2)


    def test_stale_retry_keeps_both_channels_and_compares_only_after_asset_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            plan = self.plan()
            manifests = self.manifests(directory, plan)
            calls = []
            def run(*command, **_kwargs):
                calls.append(command)
                if "inspect" in command:
                    role = "web" if "fleetworks-web:" in command[-1] else "runtime"
                    return json.dumps({"manifests": [{"platform": {"os": "linux", "architecture": arch},
                        "digest": manifests[arch]["images"][role]["digest"]} for arch in ("amd64", "arm64")]}).encode()
                if command[:2] == ("gh", "api") and "/compare/" in command[2]:
                    return b'{"status":"behind"}'
                return b""
            with mock.patch.object(release, "run", side_effect=run), mock.patch.object(release, "lookup_release", return_value=None), mock.patch.object(release, "lookup_channel", return_value={"object": {"type": "commit", "sha": "b" * 40}}):
                release.publish(plan, directory)
            published = next(index for index, command in enumerate(calls) if command[:3] == ("gh", "release", "edit"))
            compared = next(index for index, command in enumerate(calls) if command[:2] == ("gh", "api") and "/compare/" in command[2])
            uploaded = max(index for index, command in enumerate(calls) if command[:3] == ("gh", "release", "upload"))
            self.assertLess(uploaded, compared)
            self.assertIn("--latest=false", calls[published])
            self.assertFalse(any("PATCH" in command for command in calls))
            self.assertFalse(any(any(value.endswith(":stable") for value in command) for command in calls))

    def test_new_channel_ref_is_created_only_after_complete_asset_publication(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            plan = self.plan()
            manifests = self.manifests(directory, plan)
            calls = []
            def run(*command, **_kwargs):
                calls.append(command)
                if "inspect" in command:
                    role = "web" if "fleetworks-web:" in command[-1] else "runtime"
                    return json.dumps({"manifests": [{"platform": {"os": "linux", "architecture": arch},
                        "digest": manifests[arch]["images"][role]["digest"]} for arch in ("amd64", "arm64")]}).encode()
                return b""
            with mock.patch.object(release, "run", side_effect=run), mock.patch.object(release, "lookup_release", return_value=None), mock.patch.object(release, "lookup_channel", return_value=None):
                release.publish(plan, directory)
            published = next(index for index, command in enumerate(calls) if command[:3] == ("gh", "release", "edit"))
            tagged = next(index for index, command in enumerate(calls) if command[:2] == ("gh", "api") and "POST" in command)
            aliased = [index for index, command in enumerate(calls) if any(value.endswith(":stable") for value in command)]
            self.assertLess(published, tagged)
            self.assertTrue(all(tagged < index for index in aliased))
            self.assertIn("ref=refs/tags/stable", calls[tagged])

    def test_annotated_channel_ref_cannot_be_replaced(self):
        with mock.patch.object(release, "lookup_channel", return_value={"object": {"type": "tag", "sha": "b" * 40}}), mock.patch.object(release, "run") as run:
            with self.assertRaisesRegex(ValueError, "lightweight"):
                release.advance_channel(self.plan())
            run.assert_not_called()

    def test_bert_bundles_and_image_archives_are_verified_and_published(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            plan = self.plan()
            plan["bert"] = True
            manifests = self.manifests(directory, plan)
            self.bert_bundles(directory, plan)
            calls = []

            def run(*command, **_kwargs):
                calls.append(command)
                if "inspect" in command:
                    role = "web" if "fleetworks-web:" in command[-1] else "runtime"
                    return json.dumps({"manifests": [{"platform": {"os": "linux", "architecture": arch},
                        "digest": manifests[arch]["images"][role]["digest"]} for arch in ("amd64", "arm64")]}).encode()
                return b""

            with mock.patch.object(release, "run", side_effect=run), \
                 mock.patch.object(release, "lookup_release", return_value=None), \
                 mock.patch.object(release, "lookup_channel", return_value=None):
                release.publish(plan, directory)

            inventory = json.loads((directory / "assets/release.json").read_text())
            for arch in ("amd64", "arm64"):
                self.assertIn(f"fleetworks-images-linux-{arch}.tar.gz", inventory["assets"])
                self.assertIn(f"fleetworks-images-linux-{arch}.tar.gz.sha256", inventory["assets"])
                self.assertIn(f"atlas-bert-linux-{arch}.tar.gz", inventory["assets"])
                self.assertIn(f"atlas-bert-linux-{arch}.tar.gz.sha256", inventory["assets"])
                self.assertIn(f"atlas-bert-evidence-{arch}.json", inventory["assets"])

    def test_every_bert_lane_ships_evidence_in_the_bundle_artifact_publication_downloads(self):
        workflows = Path(__file__).resolve().parents[1] / "workflows"
        publish = (workflows / "fleetworks.yml").read_text()
        self.assertIn("artifact-ids: ${{ steps.atlas.outputs.ids }}", publish)
        self.assertIn("ATLAS_RECEIPTS: ${{ needs.bert.outputs.verified_bundles }}", publish)
        self.assertNotIn("pattern: Fleetworks-Atlas-BERT-Worker-Bundle-Linux-*", publish)
        self.assertLess(publish.index("node .github/scripts/atlas_bundle_ids.cjs"),
                        publish.index("Download the exact verified native archives by ID"))
        self.assertNotIn("Fleetworks-Atlas-BERT-Runtime-Checks", publish)
        depot = (workflows / "fleetworks-depot-review.yml").read_text()
        upload = depot.partition("name: Fleetworks-Atlas-BERT-Worker-Bundle-Linux-")[2].partition("if-no-files-found:")[0]
        self.assertIn("/atlas-bert-linux-${{ inputs.arch }}.tar.gz", upload)
        self.assertIn("/results/evidence.json", upload)

        # The GitHub lane runs in a container, where only the first path line is mapped.
        github = (workflows / "atlas-bert.yml").read_text()
        stage = github.partition("name: Stage the bundle with its runtime evidence")[2].partition("- name:")[0]
        self.assertIn('ln -f "$source/atlas-bert-linux-${{ matrix.arch }}.tar.gz" "$source/evidence.json" "$stage/"', stage)
        upload = github.partition("name: Fleetworks-Atlas-BERT-Worker-Bundle-Linux-")[2].partition("if-no-files-found:")[0]
        self.assertIn("path: ${{ runner.temp }}/atlas-bert-bundle-${{ matrix.arch }}\n", upload)

    def test_publish_includes_three_smoke_verified_inbox_qa_pack_pairs(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            plan = self.plan("nightly")
            plan.update(channel="nightly", native=True, native_linux=True, inbox_qa=True, image_targets=[],
                        event="push", ref="refs/heads/nightly")
            self.qa_pack_pairs(directory, plan)
            with mock.patch.object(release, "run") as run, \
                 mock.patch.object(release, "lookup_release", return_value=None), \
                 mock.patch.object(release, "lookup_channel", return_value=None):
                release.publish(plan, directory)

            inventory = json.loads((directory / "assets/release.json").read_text())
            self.assertIs(inventory["plan"]["inbox_qa"], True)
            linux = f"Fleetworks-{plan['version']}-example-{release.LINUX_DESKTOP}"
            for name in (f"{linux}.tar.gz", f"{linux}.tar.gz.sha256", f"{linux}.manifest.json"):
                self.assertEqual(inventory["assets"][name], release.sha256(directory / "assets" / name))
            payload_calls = [call.args for call in run.call_args_list
                             if call.args[:3] == ("gh", "release", "upload") and len(call.args) > 5]
            self.assertEqual(len(payload_calls), 1)
            for target in release.INBOX_QA_TARGETS:
                archive = f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz"
                for name in (archive, archive + ".digests.json"):
                    asset = directory / "assets" / name
                    self.assertEqual(inventory["assets"][name], release.sha256(asset))
                    self.assertIn(str(asset), payload_calls[0])

    def test_linux_release_requires_the_verified_tarball_and_smoke_receipt(self):
        for fault in ("missing_tarball", "wrong_smoke_tarball"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                plan = self.plan("nightly")
                plan.update(channel="nightly", native=True, native_linux=True, inbox_qa=True,
                            image_targets=[], event="push", ref="refs/heads/nightly")
                self.qa_pack_pairs(directory, plan)
                target = release.LINUX_DESKTOP
                if fault == "missing_tarball":
                    (directory / target / f"Fleetworks-{plan['version']}-example-{target}.tar.gz").unlink()
                else:
                    receipt = directory / target / f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz.digests.json"
                    evidence = json.loads(receipt.read_text())
                    evidence["native_archive_sha256"] = "b" * 64
                    receipt.write_text(json.dumps(evidence))
                with mock.patch.object(release, "run") as run, \
                     mock.patch.object(release, "lookup_release", return_value=None):
                    with self.assertRaises(ValueError):
                        release.publish(plan, directory)
                    run.assert_not_called()

    def test_invalid_inbox_qa_pairs_stop_publication(self):
        for fault in ("missing", "archive", "source", "wrong_native", "untrusted",
                      "stdio", "missing_handshake", "wrong_family", "wrong_window",
                      "missing_cancel", "duplicate_cancel", "boolean_count", "missing_dialogue"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                plan = self.plan("nightly")
                plan.update(channel="nightly", native=True, inbox_qa=True, image_targets=[],
                            event="push", ref="refs/heads/nightly")
                self.qa_pack_pairs(directory, plan)
                target = "aarch64-apple-darwin"
                archive = directory / target / f"Fleetworks-Inbox-QA-Pack-{target}.tar.gz"
                receipt = archive.with_name(archive.name + ".digests.json")
                if fault == "missing":
                    receipt.unlink()
                elif fault == "archive":
                    archive.write_bytes(b"different pack")
                elif fault == "untrusted":
                    plan["event"] = "workflow_dispatch"
                else:
                    evidence = json.loads(receipt.read_text())
                    if fault == "source":
                        evidence["source_sha"] = "b" * 64
                    elif fault == "wrong_native":
                        evidence["native_archive_sha256"] = "b" * 64
                    elif fault == "stdio":
                        evidence["runtime"] = "embedded-stdio"
                    elif fault == "missing_handshake":
                        del evidence["transport_attestation"]
                    elif fault == "wrong_family":
                        evidence["transport_attestation"]["socket_family"] = "inet"
                    elif fault == "wrong_window":
                        evidence["transport_attestation"]["dataset_upload_window"] = 8
                    elif fault == "missing_cancel":
                        del evidence["cancelled_terminal_events"]
                    elif fault == "duplicate_cancel":
                        evidence["cancelled_terminal_events"] = 2
                    elif fault == "boolean_count":
                        evidence["terminal_events"] = True
                    elif fault == "missing_dialogue":
                        del evidence["generated_dialogue"]
                    receipt.write_text(json.dumps(evidence))

                with mock.patch.object(release, "run") as run, \
                     mock.patch.object(release, "lookup_release", return_value=None):
                    with self.assertRaisesRegex(ValueError, "Trusted exact-source" if fault == "untrusted" else "Inbox QA"):
                        release.publish(plan, directory)
                    run.assert_not_called()

    def test_graphical_receipt_requires_visible_citation_and_stop(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            plan = self.plan()
            self.qa_pack_pairs(directory, plan)
            target = "x86_64-unknown-linux-gnu"
            receipt = next((directory / target).glob("*.digests.json"))
            evidence = json.loads(receipt.read_text())
            del evidence["model_pid_count"]
            evidence.update(graphical="x11", first_citation_while_running=True, stop_while_running=True)
            release.require_embedded_smoke(evidence, target=target, head=plan["head"], graphical=True)
            for field in ("first_citation_while_running", "stop_while_running"):
                with self.subTest(field=field), self.assertRaisesRegex(ValueError, "Inbox QA window"):
                    release.require_embedded_smoke({**evidence, field: False}, target=target,
                                                   head=plan["head"], graphical=True)


if __name__ == "__main__":
    unittest.main()
