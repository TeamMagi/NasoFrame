"""Dataset provenance and integrity tests using only fabricated temporary files."""

import json
import os
import stat
import unittest
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

from ml.infra import dataset
from ml.infra.dataset import (
    SampleRecord,
    create_snapshot,
    generate_snapshot,
    load_smoke_snapshot,
    load_snapshot,
)


class SyntheticDatasetTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.store = Path(temporary.name)

    def test_versions_are_stable_and_pin_split_provenance(self):
        first = generate_snapshot(self.store, seed=7, samples=20)
        again = generate_snapshot(self.store, seed=7, samples=20)
        other = generate_snapshot(self.store, seed=8, samples=20)
        manifest, rows = load_smoke_snapshot(first)

        self.assertEqual(first, again)
        self.assertNotEqual(first, other)
        self.assertEqual(first.name, manifest["version"])
        self.assertEqual(manifest["splits"], {"train": 16, "validation": 4})
        self.assertEqual(len({row["sample_id"] for row in rows}), 20)
        self.assertTrue(
            all(
                len(row["features"]) == 2 and row["consent_ref"] is None for row in rows
            )
        )
        self.assertTrue(all(row["source"] == manifest["generator"] for row in rows))

    def test_default_version_is_unchanged(self):
        snapshot = generate_snapshot(self.store, seed=42, samples=128)
        self.assertEqual(
            snapshot.name,
            "ebbfd6e5dc67fa9f922762662e3c76f1fcbec956c6f812852852113f3733633c",
        )
        manifest, _ = load_smoke_snapshot(snapshot)
        self.assertTrue(all(count >= 4 for count in manifest["splits"].values()))

    def test_dot_and_parent_paths_are_accepted(self):
        snapshot = generate_snapshot(self.store)
        previous = Path.cwd()
        try:
            os.chdir(snapshot)
            manifest, _ = load_smoke_snapshot(Path("."))
            self.assertEqual(manifest["version"], snapshot.name)
        finally:
            os.chdir(previous)
        sibling = self.store / "sibling"
        sibling.mkdir()
        manifest, _ = load_smoke_snapshot(sibling / ".." / snapshot.name)
        self.assertEqual(manifest["version"], snapshot.name)

    def test_modified_payload_cannot_be_loaded_or_replaced(self):
        snapshot = generate_snapshot(self.store)
        payload = snapshot / "samples.json"
        altered = payload.read_bytes().replace(
            b"synthetic-00000", b"synthetic-99999", 1
        )
        payload.write_bytes(altered)
        with self.assertRaisesRegex(ValueError, "samples do not match"):
            load_smoke_snapshot(snapshot)
        with self.assertRaisesRegex(ValueError, "samples do not match"):
            generate_snapshot(self.store)
        self.assertEqual(payload.read_bytes(), altered)

    def test_unexpected_files_and_provenance_are_rejected(self):
        snapshot = generate_snapshot(self.store)
        extra = snapshot / "untracked.txt"
        extra.write_text("untrusted fixture data", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "contain only"):
            load_smoke_snapshot(snapshot)
        extra.unlink()

        manifest_path = snapshot / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        manifest["generator"] = "untrusted"
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "manifest does not match"):
            load_smoke_snapshot(snapshot)

    def test_concurrent_identical_publishers_reuse_one_snapshot(self):
        with ThreadPoolExecutor(max_workers=4) as workers:
            jobs = [workers.submit(generate_snapshot, self.store) for _ in range(4)]
        outputs = {job.result() for job in jobs}
        self.assertEqual(len(outputs), 1)
        self.assertEqual(set(self.store.iterdir()), outputs)
        load_smoke_snapshot(outputs.pop())

    def test_invalid_arguments_do_not_create_store(self):
        absent = self.store / "absent"
        for kwargs in (
            {"samples": 1},
            {"samples": 19},
            {"samples": 10001},
            {"seed": 2**63},
            {"seed": False},
        ):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                generate_snapshot(absent, **kwargs)
        self.assertFalse(absent.exists())


class GeneralDatasetTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.source = self.root / "source"
        self.source.mkdir()
        (self.source / "nested").mkdir()
        (self.source / "a.bin").write_bytes(b"fabricated sample A\x00")
        (self.source / "nested" / "b.bin").write_bytes(b"fabricated sample B\xff")
        self.store = self.root / "store"
        self.records = (
            SampleRecord(
                "a", "train", ("a.bin",), "volunteer", "consent:fake-a", "p-a"
            ),
            SampleRecord(
                "b",
                "validation",
                ("nested/b.bin",),
                "scan-service",
                "consent:fake-b",
                "p-b",
            ),
            SampleRecord("c", "reference", ("a.bin",), "synthetic"),
            SampleRecord("d", "test", ("nested/b.bin", "a.bin"), "synthetic"),
        )

    def create(self, records=None, **kwargs):
        return create_snapshot(
            self.store,
            self.source,
            self.records if records is None else records,
            generator="test.fixture.v1",
            **kwargs,
        )

    def test_round_trip_and_stable_canonical_content(self):
        snapshot = self.create(extra={"fixture": True})
        info = load_snapshot(snapshot)
        self.assertEqual(info.version, snapshot.name)
        self.assertEqual(info.manifest["sample_count"], 4)
        self.assertEqual(info.manifest["splits"], dict.fromkeys(dataset._SPLITS, 1))
        self.assertEqual(info.manifest["extra"], {"fixture": True})
        self.assertEqual(info.samples[0]["source"], "volunteer")
        self.assertEqual(info.samples[0]["consent_ref"], "consent:fake-a")
        self.assertEqual(info.samples[0]["person_id"], "p-a")
        for row in info.samples:
            for file in row["files"]:
                expected = (self.source / file["path"]).read_bytes()
                self.assertEqual(
                    (snapshot / "files" / file["path"]).read_bytes(), expected
                )
                self.assertEqual(file["sha256"], sha256(expected).hexdigest())
                self.assertEqual(file["bytes"], len(expected))
        index = (snapshot / "samples.jsonl").read_bytes()
        self.assertEqual(info.manifest["samples_sha256"], sha256(index).hexdigest())
        self.assertEqual(
            index, b"".join(dataset._json_bytes(row) for row in info.samples)
        )
        reordered = [
            replace(row, files=tuple(reversed(row.files))) for row in self.records
        ]
        self.assertEqual(
            self.create(tuple(reversed(reordered)), extra={"fixture": True}), snapshot
        )
        self.assertEqual(set(self.store.iterdir()), {snapshot})

    def test_content_provenance_and_configuration_change_version(self):
        original = self.create()
        (self.source / "a.bin").write_bytes(b"different fabricated bytes")
        changed = self.create()
        self.assertNotEqual(original, changed)
        records = (replace(self.records[0], consent_ref="consent:fake-revised"),)
        self.assertNotEqual(self.create(records), self.create((self.records[0],)))
        self.assertNotEqual(self.create(extra={"revision": 1}), changed)
        load_snapshot(original)

    def test_sample_index_can_exceed_small_manifest_limit(self):
        records = tuple(
            SampleRecord(f"fixture-{index:04d}", "train", ("a.bin",), "synthetic")
            for index in range(400)
        )
        snapshot = self.create(records)
        self.assertGreater((snapshot / "samples.jsonl").stat().st_size, 64 * 1024)
        self.assertLess((snapshot / "manifest.json").stat().st_size, 4096)
        self.assertEqual(load_snapshot(snapshot).manifest["sample_count"], 400)

    def test_large_extra_is_rejected_before_creating_store(self):
        with self.assertRaisesRegex(ValueError, "size limit"):
            self.create(extra={"oversized": "x" * (64 * 1024)})
        self.assertFalse(self.store.exists())

    def test_real_sources_require_nonempty_consent(self):
        for source in ("volunteer", "scan-service", "external-fixture"):
            for consent in (None, "", "   "):
                with (
                    self.subTest(source=source, consent=consent),
                    self.assertRaises(ValueError),
                ):
                    self.create(
                        (replace(self.records[0], source=source, consent_ref=consent),)
                    )
        self.assertFalse(self.store.exists())
        load_snapshot(
            self.create(
                (replace(self.records[0], source="synthetic", consent_ref=None),)
            )
        )

    def test_person_leakage_and_duplicate_ids_are_rejected(self):
        for split in ("validation", "test", "reference"):
            records = (
                self.records[0],
                replace(self.records[1], split=split, person_id="p-a"),
            )
            with (
                self.subTest(split=split),
                self.assertRaisesRegex(ValueError, "person_id"),
            ):
                self.create(records)
        with self.assertRaisesRegex(ValueError, "sample_id"):
            self.create((self.records[0], self.records[0]))
        self.assertFalse(self.store.exists())
        records = (
            self.records[0],
            replace(self.records[1], split="train", person_id="p-a"),
        )
        load_snapshot(self.create(records))

    def test_unsafe_paths_are_rejected(self):
        for path in (
            "../escape.bin",
            "/absolute.bin",
            "C:/outside.bin",
            "C:relative.bin",
            "nested/../../a.bin",
            "nested/../a.bin",
            "nested\\b.bin",
            "a.bin:stream",
            ".. /escape.bin",
            "nested/.../a.bin",
            "nested/b.bin.",
        ):
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.create((replace(self.records[0], files=(path,)),))
        self.assertFalse(self.store.exists())

    def test_one_byte_corruption_is_rejected_and_not_overwritten(self):
        snapshot = self.create()
        file = snapshot / "files" / "a.bin"
        altered = b"X" + file.read_bytes()[1:]
        file.write_bytes(altered)
        with self.assertRaisesRegex(ValueError, "digest or size"):
            load_snapshot(snapshot)
        with self.assertRaises(ValueError):
            self.create()
        self.assertEqual(file.read_bytes(), altered)

    def test_manifest_index_and_missing_files_are_rejected(self):
        for relative in ("manifest.json", "samples.jsonl", "files/nested/b.bin"):
            with self.subTest(relative=relative):
                snapshot = self.create()
                path = snapshot / relative
                original = path.read_bytes()
                path.write_bytes(original[:-1] + b"X")
                with self.assertRaises(ValueError):
                    load_snapshot(snapshot)
                path.write_bytes(original)
                path.unlink()
                with self.assertRaises(ValueError):
                    load_snapshot(snapshot)
                path.write_bytes(original)

    def test_untracked_files_are_rejected(self):
        snapshot = self.create()
        (snapshot / "files" / "untracked.bin").write_bytes(b"fabricated")
        with self.assertRaisesRegex(ValueError, "untracked"):
            load_snapshot(snapshot)

    def test_loader_rechecks_provenance_even_when_hashes_are_rewritten(self):
        for change in ("consent", "person", "duplicate", "escape"):
            with self.subTest(change=change):
                snapshot = self.create()
                info = load_snapshot(snapshot)
                rows = [dict(row) for row in info.samples]
                if change == "consent":
                    rows[0]["consent_ref"] = None
                elif change == "person":
                    rows[1]["person_id"] = rows[0]["person_id"]
                elif change == "duplicate":
                    rows[1]["sample_id"] = rows[0]["sample_id"]
                else:
                    rows[0]["files"] = [{**rows[0]["files"][0], "path": "../escape"}]
                index = b"".join(dataset._json_bytes(row) for row in rows)
                manifest = dict(info.manifest)
                manifest.pop("version")
                manifest["samples_sha256"] = sha256(index).hexdigest()
                manifest["version"] = sha256(dataset._json_bytes(manifest)).hexdigest()
                (snapshot / "samples.jsonl").write_bytes(index)
                (snapshot / "manifest.json").write_bytes(dataset._json_bytes(manifest))
                changed = snapshot.rename(self.store / manifest["version"])
                with self.assertRaises(ValueError):
                    load_snapshot(changed)

    def test_dot_parent_path_and_wrong_directory_name(self):
        snapshot = self.create()
        previous = Path.cwd()
        try:
            os.chdir(snapshot)
            self.assertEqual(load_snapshot(Path(".")).version, snapshot.name)
            self.assertEqual(load_snapshot(Path("files/..")).version, snapshot.name)
        finally:
            os.chdir(previous)
        renamed = snapshot.rename(self.store / "incorrect-version")
        with self.assertRaisesRegex(ValueError, "version"):
            load_snapshot(renamed)

    def test_symlink_inputs_and_snapshot_entries_are_rejected(self):
        link = self.source / "link.bin"
        try:
            os.symlink(self.source / "a.bin", link)
        except (OSError, NotImplementedError):
            self.skipTest("OS does not permit creating symlinks")
        with self.assertRaises(ValueError):
            self.create((replace(self.records[0], files=("link.bin",)),))
        directory_link = self.source / "linked-directory"
        os.symlink(self.source / "nested", directory_link, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.create((replace(self.records[0], files=("linked-directory/b.bin",)),))
        snapshot = self.create()
        copied = snapshot / "files" / "a.bin"
        copied.unlink()
        os.symlink(self.source / "a.bin", copied)
        with self.assertRaises(ValueError):
            load_snapshot(snapshot)

    def test_junction_check_when_supported(self):
        with patch.object(Path, "is_junction", return_value=True, create=True):
            with self.assertRaisesRegex(ValueError, "junction"):
                self.create()
            with self.assertRaisesRegex(ValueError, "junction"):
                load_smoke_snapshot(self.source)

    @unittest.skipUnless(os.name == "nt", "Windows junction fixture")
    def test_windows_junction_inputs_and_snapshots_are_rejected(self):
        import _winapi

        link = self.source / "junction"
        try:
            _winapi.CreateJunction(str(self.source / "nested"), str(link))
        except OSError:
            self.skipTest("OS does not permit creating junctions")
        with self.assertRaises(ValueError):
            self.create((replace(self.records[0], files=("junction/b.bin",)),))
        snapshot = self.create()
        nested = snapshot / "files" / "nested"
        (nested / "b.bin").unlink()
        nested.rmdir()
        _winapi.CreateJunction(str(self.source / "nested"), str(nested))
        with self.assertRaises(ValueError):
            load_snapshot(snapshot)
        smoke = generate_snapshot(self.root / "smoke")
        alias = self.root / "smoke-junction"
        _winapi.CreateJunction(str(smoke), str(alias))
        with self.assertRaises(ValueError):
            load_smoke_snapshot(alias)

    def test_opened_descriptor_must_be_a_regular_file(self):
        snapshot = self.create()
        smoke = generate_snapshot(self.store / "smoke")
        with patch.object(
            dataset.os, "fstat", return_value=SimpleNamespace(st_mode=stat.S_IFIFO)
        ):
            with self.assertRaisesRegex(ValueError, "regular file"):
                load_snapshot(snapshot)
            with self.assertRaisesRegex(ValueError, "regular file"):
                load_smoke_snapshot(smoke)

    @unittest.skipUnless(hasattr(os, "O_NOFOLLOW"), "requires O_NOFOLLOW")
    def test_symlink_swap_between_check_and_open_is_rejected(self):
        snapshot = self.create()
        manifest = snapshot / "manifest.json"
        target = self.root / "manifest-copy.json"
        target.write_bytes(manifest.read_bytes())
        real_open = os.open

        def swap_and_open(path, flags, *args, **kwargs):
            if Path(path).name == "manifest.json":
                manifest.unlink()
                os.symlink(target, manifest)
            return real_open(path, flags, *args, **kwargs)

        with (
            patch.object(dataset.os, "open", side_effect=swap_and_open),
            self.assertRaises(ValueError),
        ):
            load_snapshot(snapshot)

    def test_concurrent_publishers_leave_only_one_complete_snapshot(self):
        with ThreadPoolExecutor(max_workers=4) as workers:
            jobs = [workers.submit(self.create) for _ in range(4)]
        outputs = {job.result() for job in jobs}
        self.assertEqual(len(outputs), 1)
        self.assertEqual(set(self.store.iterdir()), outputs)
        load_snapshot(outputs.pop())

    @unittest.skipUnless(os.name == "posix", "POSIX permission modes")
    def test_new_directories_and_files_are_private(self):
        for snapshot in (self.create(), generate_snapshot(self.store / "smoke")):
            entries = [snapshot, *snapshot.rglob("*")]
            for path in entries:
                expected = 0o700 if path.is_dir() else 0o600
                self.assertEqual(stat.S_IMODE(path.stat().st_mode), expected)
        self.assertEqual(stat.S_IMODE(self.store.stat().st_mode), 0o700)
