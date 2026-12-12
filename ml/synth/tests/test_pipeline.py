"""Content-addressed snapshots and compatibility with the real M1 reader."""

import json
import subprocess
import sys
import unittest
import zipfile
from dataclasses import replace
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import numpy as np
from PIL import Image

from ml.facemodel.nfm import read_nfm
from ml.synth import SynthConfig, generate_dataset, verify_dataset
from ml.synth.model import evaluate_mesh
from ml.synth.pipeline import export_m1_fixture
from ml.synth.tests.test_model import FIXTURE, make_topology
from ml.train.m1 import load_fixture


class PipelineTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = TemporaryDirectory(prefix="synth-pipeline-")
        cls.addClassCleanup(temporary.cleanup)
        cls.folder = Path(temporary.name)
        topology = cls.folder / "topology.json"
        topology.write_text(
            json.dumps(make_topology(read_nfm(FIXTURE))), encoding="utf-8"
        )
        cls.config = SynthConfig(
            FIXTURE, topology, width=64, height=64, samples=6, tex_size=32
        )
        cls.snapshot = generate_dataset(cls.folder / "store-a", cls.config)

    def rows(self, snapshot=None):
        return [
            json.loads(line)
            for line in ((snapshot or self.snapshot) / "samples.jsonl")
            .read_text()
            .splitlines()
        ]

    def test_two_independent_runs_have_identical_version_and_every_byte(self):
        second = generate_dataset(self.folder / "store-b", self.config)
        self.assertEqual(self.snapshot.name, second.name)
        first_files = {
            p.relative_to(self.snapshot): p.read_bytes()
            for p in self.snapshot.rglob("*")
            if p.is_file()
        }
        second_files = {
            p.relative_to(second): p.read_bytes()
            for p in second.rglob("*")
            if p.is_file()
        }
        self.assertEqual(first_files, second_files)
        self.assertEqual(generate_dataset(self.folder / "store-b", self.config), second)
        manifest = verify_dataset(second, self.config)
        unsigned = {key: value for key, value in manifest.items() if key != "version"}
        canonical = (
            json.dumps(unsigned, sort_keys=True, separators=(",", ":")) + "\n"
        ).encode()
        self.assertEqual(second.name, sha256(canonical).hexdigest())
        self.assertEqual(
            manifest["files"], sorted(manifest["files"], key=lambda f: f["path"])
        )
        self.assertFalse(
            any(p.name.startswith(".synth-") for p in second.parent.iterdir())
        )

    def test_manifest_provenance_split_and_deterministic_zip(self):
        manifest = verify_dataset(self.snapshot, self.config)
        self.assertEqual(manifest["splits"], {"train": 4, "validation": 2})
        for index, row in enumerate(self.rows()):
            self.assertEqual(row["source"], "synthetic")
            self.assertIsNone(row["consent_ref"])
            self.assertEqual(row["split"], "validation" if index % 5 == 0 else "train")
            with zipfile.ZipFile(self.snapshot / row["paths"]["labels"]) as archive:
                self.assertEqual(
                    archive.namelist(),
                    [
                        n + ".npy"
                        for n in ("cam_normal", "uv", "depth", "mask", "region_seg")
                    ],
                )
                for member in archive.infolist():
                    self.assertEqual(member.date_time, (1980, 1, 1, 0, 0, 0))
                    self.assertEqual(member.compress_type, zipfile.ZIP_STORED)
            with np.load(self.snapshot / row["paths"]["labels"]) as labels:
                foreground = labels["mask"].astype(bool)
                self.assertTrue(foreground.any())
                np.testing.assert_allclose(
                    np.linalg.norm(labels["cam_normal"][foreground], axis=-1),
                    1,
                    atol=1e-6,
                )
                self.assertGreater(
                    np.mean(labels["cam_normal"][..., 2][foreground] < 0), 0.95
                )
                for xy_visible in row["landmarks_2d"].values():
                    if xy_visible[2]:
                        x, y = np.floor(xy_visible[:2]).astype(int)
                        self.assertEqual(labels["mask"][y, x], 1)

    def test_corrupted_missing_or_extra_file_and_config_mismatch_are_rejected(self):
        target = self.snapshot / self.rows()[0]["paths"]["rgb"]
        original = target.read_bytes()
        try:
            target.write_bytes(bytes([original[0] ^ 1]) + original[1:])
            with self.assertRaises(ValueError):
                verify_dataset(self.snapshot, self.config)
        finally:
            target.write_bytes(original)
        try:
            target.unlink()
            with self.assertRaises(ValueError):
                verify_dataset(self.snapshot, self.config)
        finally:
            target.write_bytes(original)
        extra = self.snapshot / "extra"
        try:
            extra.write_bytes(b"unexpected")
            with self.assertRaises(ValueError):
                verify_dataset(self.snapshot, self.config)
        finally:
            extra.unlink()
        for field in (
            {"seed": 43},
            {"samples": 7},
            {"width": 32},
            {"tex_size": 64},
            {"val_modulus": 3},
        ):
            with self.subTest(field=field), self.assertRaises(ValueError):
                verify_dataset(self.snapshot, replace(self.config, **field))

    def test_export_is_readable_by_m1_and_every_channel_matches(self):
        output = self.folder / "m1.bin"
        export_m1_fixture(self.snapshot, output)
        train, validation = load_fixture(output)
        self.assertEqual(tuple(train.shape), (4, 9, 64, 64))
        self.assertEqual(tuple(validation.shape), (2, 9, 64, 64))
        rows = sorted(
            self.rows(), key=lambda row: (row["split"] != "train", row["sample_id"])
        )
        for actual, row in zip(list(train.numpy()) + list(validation.numpy()), rows):
            with Image.open(self.snapshot / row["paths"]["rgb"]) as image:
                np.testing.assert_array_equal(
                    actual[:3],
                    (np.array(image, dtype=np.float32) / 255).transpose(2, 0, 1),
                )
            with np.load(self.snapshot / row["paths"]["labels"]) as labels:
                np.testing.assert_array_equal(
                    actual[3:6], labels["cam_normal"].transpose(2, 0, 1)
                )
                np.testing.assert_array_equal(
                    actual[6:8], labels["uv"].transpose(2, 0, 1)
                )
                np.testing.assert_array_equal(actual[8], labels["mask"])

    def test_hdr_half_usage_hash_and_relocated_model_paths(self):
        hdr = self.folder / "cc0-test.hdr"
        hdr.write_bytes(
            b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n"
            + bytes([128, 128, 128, 129])
        )
        config = replace(self.config, hdr_paths=(hdr,))
        snapshot = generate_dataset(self.folder / "hdr-store", config)
        rows = self.rows(snapshot)
        self.assertEqual(sum(row["lighting"]["source"] == hdr.name for row in rows), 3)
        self.assertEqual(
            verify_dataset(snapshot, config)["config"]["hdr"][0]["sha256"],
            sha256(hdr.read_bytes()).hexdigest(),
        )
        # Different input filenames with identical bytes do not change identity.
        model_copy, topology_copy = self.folder / "copy.nfm", self.folder / "copy.json"
        model_copy.write_bytes(FIXTURE.read_bytes())
        topology_copy.write_bytes(self.config.topology_path.read_bytes())
        relocated = replace(
            self.config, nfm_path=model_copy, topology_path=topology_copy
        )
        verify_dataset(self.snapshot, relocated)
        original = hdr.read_bytes()
        try:
            hdr.write_bytes(original[:-1] + bytes([128]))
            with self.assertRaises(ValueError):
                verify_dataset(snapshot, config)
        finally:
            hdr.write_bytes(original)

    def test_render_failure_never_publishes_partial_snapshot(self):
        store = self.folder / "failed-store"
        with (
            patch(
                "ml.synth.pipeline.render_and_label",
                side_effect=RuntimeError("render failed"),
            ),
            self.assertRaisesRegex(RuntimeError, "render failed"),
        ):
            generate_dataset(store, self.config)
        self.assertEqual(list(store.iterdir()), [])

    def test_model_world_origin_does_not_change_framing(self):
        offset = np.array([1.2, -2.1, 3.7])

        def shifted_mesh(*args, **kwargs):
            mesh = evaluate_mesh(*args, **kwargs)
            return replace(
                mesh,
                vertices_world=mesh.vertices_world + offset,
                ref_points_world={
                    name: point + offset
                    for name, point in mesh.ref_points_world.items()
                },
                joints_world=mesh.joints_world + offset,
            )

        with patch("ml.synth.pipeline.evaluate_mesh", side_effect=shifted_mesh):
            shifted = generate_dataset(
                self.folder / "shifted", replace(self.config, samples=2)
            )
        for original, moved in zip(self.rows()[:2], self.rows(shifted)):
            rotation = np.array(original["camera"]["rotation"])
            np.testing.assert_allclose(
                moved["camera"]["rotation"], rotation, atol=1e-12
            )
            np.testing.assert_allclose(
                moved["camera"]["translation"],
                np.array(original["camera"]["translation"]) - rotation @ offset,
                atol=1e-12,
            )
            with (
                np.load(self.snapshot / original["paths"]["labels"]) as first,
                np.load(shifted / moved["paths"]["labels"]) as second,
            ):
                np.testing.assert_array_equal(first["mask"], second["mask"])

    def test_invalid_manifest_is_always_a_value_error(self):
        target = self.snapshot / "manifest.json"
        original = target.read_bytes()
        try:
            for payload in (b"[]\n", b"null\n", b"{", b"{}\n", original[:-1]):
                with self.subTest(payload=payload[:10]):
                    target.write_bytes(payload)
                    with self.assertRaises(ValueError):
                        verify_dataset(self.snapshot, self.config)
        finally:
            target.write_bytes(original)

    def test_cli_generates_verifies_and_exports_and_last_line_is_path(self):
        result = subprocess.run(
            [
                sys.executable,
                "-m",
                "ml.synth.pipeline",
                "--nfm",
                str(FIXTURE),
                "--topology",
                str(self.config.topology_path),
                "--store",
                str(self.folder / "cli-store"),
                "--samples",
                "6",
                "--seed",
                "42",
                "--width",
                "64",
                "--height",
                "64",
                "--verify",
                "--m1-fixture",
                str(self.folder / "cli.bin"),
            ],
            capture_output=True,
            check=True,
        )
        self.assertNotIn(b"RuntimeWarning", result.stderr)
        snapshot = Path(os_decode(result.stdout).splitlines()[-1])
        verify_dataset(snapshot, replace(self.config, tex_size=512))
        train, validation = load_fixture(self.folder / "cli.bin")
        self.assertEqual((len(train), len(validation)), (4, 2))

    def test_invalid_configuration_is_rejected(self):
        for fields in (
            {"width": 0},
            {"height": True},
            {"samples": -1},
            {"tex_size": 0},
            {"val_modulus": 1},
            {"seed": 1.5},
        ):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                replace(self.config, **fields)


def os_decode(value):
    # Paths here are ASCII except for platform temp roots; use the child's codec.
    import locale

    return value.decode(locale.getpreferredencoding(False))


if __name__ == "__main__":
    unittest.main()
