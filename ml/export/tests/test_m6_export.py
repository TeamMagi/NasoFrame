"""CPU integration tests for M6 checkpoint export."""

import hashlib
import json
import math
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import numpy as np
import onnxruntime as ort
import torch
from PIL import Image

from ml.export.m6 import export_m6, main
from ml.export.package import export_onnx_with_parity
from ml.train.m6_core import POSE_CLASSES, QUALITY_CLASSES, M6Net
from ml.train.synth_dataset import SynthM6Dataset, load_synth_snapshot


def _assert_m6_contract_manifest(
    testcase: unittest.TestCase,
    package: Path,
    *,
    version: str,
    size: int = 128,
    attribution: str | None = None,
) -> dict:
    manifest_bytes = (package / "manifest.json").read_bytes()
    manifest = json.loads(manifest_bytes.decode("utf-8"))
    testcase.assertEqual(
        set(manifest),
        {
            "schema_version",
            "name",
            "version",
            "file",
            "inputs",
            "outputs",
            "preprocess",
            "license",
            "encrypted",
        },
    )
    testcase.assertEqual(manifest["schema_version"], 1)
    testcase.assertEqual(manifest["name"], "m6")
    testcase.assertEqual(manifest["version"], version)
    onnx_bytes = (package / "m6.onnx").read_bytes()
    testcase.assertEqual(
        manifest["file"],
        {
            "path": "m6.onnx",
            "sha256": hashlib.sha256(onnx_bytes).hexdigest(),
            "size_bytes": len(onnx_bytes),
        },
    )
    testcase.assertEqual(
        manifest["inputs"],
        [{"name": "rgb", "dtype": "f32", "shape": [None, 3, size, size]}],
    )
    testcase.assertEqual(
        manifest["outputs"],
        [
            {"name": "pose_probs", "dtype": "f32", "shape": [None, 6]},
            {"name": "quality_probs", "dtype": "f32", "shape": [None, 4]},
        ],
    )
    for tensor in (*manifest["inputs"], *manifest["outputs"]):
        testcase.assertEqual(tensor["dtype"], "f32")
        testcase.assertIsNone(tensor["shape"][0])
    preprocess = manifest["preprocess"]
    testcase.assertEqual(preprocess["width"], size)
    testcase.assertEqual(preprocess["height"], size)
    testcase.assertEqual(preprocess["color"], "rgb")
    testcase.assertEqual(preprocess["layout"], "nchw")
    testcase.assertTrue(math.isclose(preprocess["pixel_scale"], 1.0 / 255.0, rel_tol=0.0, abs_tol=1e-12))
    testcase.assertEqual(preprocess["mean"], [0.0, 0.0, 0.0])
    testcase.assertEqual(preprocess["std"], [1.0, 1.0, 1.0])
    testcase.assertEqual(
        manifest["license"],
        {
            "code": "NasoFrame-Proprietary",
            "weights": "NasoFrame-Proprietary",
            "training_data": "sentetik",
            "attribution": attribution,
        },
    )
    testcase.assertIs(manifest["encrypted"], False)
    package_manifest = json.loads((package / "package.json").read_text(encoding="utf-8"))
    entries = {entry["path"]: entry for entry in package_manifest["files"]}
    testcase.assertIn("manifest.json", entries)
    testcase.assertEqual(
        entries["manifest.json"]["sha256"],
        hashlib.sha256(manifest_bytes).hexdigest(),
    )
    testcase.assertEqual(entries["manifest.json"]["bytes"], len(manifest_bytes))
    return manifest


def _write_snapshot(root: Path, vertex_count: int) -> None:
    root.mkdir(parents=True, exist_ok=True)
    yy, xx = np.mgrid[:64, :64]
    mask = ((xx - 32) ** 2 + (yy - 32) ** 2 < 24**2).astype(np.uint8)
    normal = np.zeros((64, 64, 3), dtype=np.float32)
    normal[..., 2] = -mask
    uv = np.stack((xx / 63, yy / 63), axis=-1).astype(np.float32) * mask[..., None]
    region = mask.copy()
    frame = root / "frames" / "synthetic-00000"
    frame.mkdir(parents=True)
    rgb = np.stack((xx * 3, yy * 3, mask * 180), axis=-1).astype(np.uint8)
    Image.fromarray(rgb).save(frame / "rgb.jpg")
    np.savez(
        frame / "labels.npz",
        cam_normal=normal,
        uv=uv,
        mask=mask,
        region_seg=region,
        depth=mask.astype(np.float32),
    )
    files = []
    paths, hashes = {}, {}
    for key, filename in (("rgb", "rgb.jpg"), ("labels", "labels.npz")):
        rel = (frame / filename).relative_to(root).as_posix()
        digest = hashlib.sha256((frame / filename).read_bytes()).hexdigest()
        files.append({"path": rel, "sha256": digest, "bytes": (frame / filename).stat().st_size})
        paths[key], hashes[key] = rel, digest
    row = {
        "sample_id": "synthetic-00000",
        "split": "validation",
        "source": "synthetic",
        "consent_ref": None,
        "paths": paths,
        "sha256": hashes,
        "camera": {},
        "params": {},
        "landmarks_2d": {"a": [10, 10, True], "b": [52, 52, True]},
    }
    (root / "samples.jsonl").write_text(json.dumps(row) + "\n", encoding="utf-8")
    samples_digest = hashlib.sha256((root / "samples.jsonl").read_bytes()).hexdigest()
    files.append({"path": "samples.jsonl", "sha256": samples_digest, "bytes": (root / "samples.jsonl").stat().st_size})
    manifest = {
        "schema_version": 1,
        "generator": "nasoframe.gor4.synth.v1",
        "seed": 0,
        "sample_count": 1,
        "splits": {"train": 0, "validation": 1},
        "model": {
            "template_hash": "0000000000000000",
            "vertex_count": vertex_count,
            "face_count": 1,
            "regions": ["face"],
        },
        "image_size": {"width": 64, "height": 64},
        "config": {},
        "files": sorted(files, key=lambda item: item["path"]),
    }
    manifest["version"] = hashlib.sha256(
        json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    (root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")


class M6ExportTest(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.checkpoint = self.root / "checkpoint.pt"
        self.data = {
            "schema_version": 1, "arch": M6Net.arch, "config": {"size": 128},
            "state_dict": M6Net().state_dict(), "dataset_version": "synthetic-test",
            "seed": 42, "epoch": 1,
            "metrics": {"pose_accuracy": 0.5, "pose_confusion_matrix": [[0] * 6 for _ in range(6)],
                        "quality_confusion_matrix": [[0] * 4 for _ in range(4)]},
            "pose_classes": list(POSE_CLASSES), "quality_classes": list(QUALITY_CLASSES),
            "class_counts": {"pose": [1] * 6, "quality": [1] * 4},
        }
        torch.save(self.data, self.checkpoint)

    def test_export_package_and_probabilities(self):
        package = export_m6(self.checkpoint, self.root, "1.0.0-synth", parity_samples=3)
        self.assertEqual(package, self.root / "m6" / "1.0.0-synth")
        self.assertEqual({p.name for p in package.iterdir()}, {
            "m6.onnx", "manifest.json", "io_schema.json", "preprocess.json", "metrics.json", "MODEL_CARD.md", "package.json",
        })
        _assert_m6_contract_manifest(self, package, version="1.0.0-synth", size=128, attribution=None)
        metrics = json.loads((package / "metrics.json").read_text(encoding="utf-8"))
        self.assertLess(max(metrics["max_abs_error"].values()), 1e-5)
        self.assertEqual(metrics["class_counts"], self.data["class_counts"])
        self.assertEqual(metrics["pose_confusion_matrix"], self.data["metrics"]["pose_confusion_matrix"])
        self.assertIn("CPUExecutionProvider", metrics["latency_ms"])
        schema = json.loads((package / "io_schema.json").read_text(encoding="utf-8"))
        self.assertEqual(schema["outputs"]["pose_probs"]["classes"], list(POSE_CLASSES))
        self.assertEqual(schema["outputs"]["quality_probs"]["classes"], list(QUALITY_CLASSES))
        self.assertEqual(
            schema["capture_contract_mapping"],
            {
                "pose": {
                    "basal": "basal",
                    "frontal": "front",
                    "left_3_4": "left_oblique",
                    "right_3_4": "right_oblique",
                    "left_profile": "left_profile",
                    "right_profile": "right_profile",
                },
                "quality": {
                    "acceptable": None,
                    "blurry": "blurry",
                    "overexposed": "too_bright",
                    "underexposed": "too_dark",
                },
            },
        )
        preprocess = json.loads((package / "preprocess.json").read_text(encoding="utf-8"))
        self.assertEqual(preprocess["face_crop"]["policy"], "mask_first")
        self.assertEqual(preprocess["face_crop"]["padding"], "edge")
        self.assertEqual(preprocess["dtype"], "float32")
        self.assertEqual(preprocess["channel_order"], "CHW")
        card = (package / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("- Şablon geometrisi: sentetik (şablon köşe sayısı kaydedilmedi).", card)
        self.assertNotIn("FLAME 2023 Open", card)
        self.assertIn("0.5000", card)
        self.assertNotIn("0,26", card)
        session = ort.InferenceSession(str(package / "m6.onnx"), providers=["CPUExecutionProvider"])
        outputs = session.run(None, {"rgb": np.random.default_rng(1).random((2, 3, 128, 128), dtype=np.float32)})
        self.assertEqual([output.shape for output in outputs], [(2, 6), (2, 4)])
        for output in outputs:
            np.testing.assert_allclose(output.sum(axis=1), 1, atol=1e-6)

    def test_dynamic_pose_accuracy_and_missing_metric_in_model_card(self):
        self.data["metrics"]["pose_accuracy"] = 0.84
        torch.save(self.data, self.checkpoint)
        package = export_m6(self.checkpoint, self.root, "1.0.0-acc", parity_samples=1)
        card = (package / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("0.8400", card)
        self.assertNotIn("0,26", card)

        self.data["metrics"]["pose_accuracy"] = 0.605
        torch.save(self.data, self.checkpoint)
        rounding_pkg = export_m6(self.checkpoint, self.root, "1.0.0-acc-605", parity_samples=1)
        rounding_card = (rounding_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("0.6050", rounding_card)

        del self.data["metrics"]["pose_accuracy"]
        torch.save(self.data, self.checkpoint)
        missing_pkg = export_m6(self.checkpoint, self.root, "1.0.0-missing", parity_samples=1)
        missing_card = (missing_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("raporlanmadı", missing_card)
        self.assertNotIn("0,26", missing_card)

    def test_template_source_from_snapshot_checkpoint_and_cli(self):
        flame_snapshot = self.root / "snap-flame"
        flame_snapshot.mkdir()
        (flame_snapshot / "manifest.json").write_text(
            json.dumps({"model": {"vertex_count": 5023}}),
            encoding="utf-8",
        )
        main([
            "--checkpoint", str(self.checkpoint),
            "--out", str(self.root),
            "--version", "1.0.0-flame",
            "--snapshot", str(flame_snapshot),
        ])
        flame_pkg = self.root / "m6" / "1.0.0-flame"
        flame_card = (flame_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("- Şablon geometrisi: FLAME 2023 Open (5023 köşe, CC-BY-4.0).", flame_card)
        _assert_m6_contract_manifest(
            self,
            flame_pkg,
            version="1.0.0-flame",
            size=128,
            attribution="FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
        )

        tiny_snapshot = self.root / "snap-tiny"
        tiny_snapshot.mkdir()
        (tiny_snapshot / "manifest.json").write_text(
            json.dumps({"model": {"vertex_count": 222}}),
            encoding="utf-8",
        )
        tiny_pkg = export_m6(self.checkpoint, self.root, "1.0.0-tiny", snapshot=tiny_snapshot, parity_samples=1)
        tiny_card = (tiny_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("- Şablon geometrisi: sentetik fikstür (222 köşe; FLAME 2023 Open değil).", tiny_card)
        self.assertNotIn("CC-BY-4.0", tiny_card)
        _assert_m6_contract_manifest(self, tiny_pkg, version="1.0.0-tiny", size=128, attribution=None)

        self.data["model"] = {"vertex_count": 222}
        torch.save(self.data, self.checkpoint)
        ckpt_pkg = export_m6(self.checkpoint, self.root, "1.0.0-ckpt", parity_samples=1)
        ckpt_card = (ckpt_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("- Şablon geometrisi: sentetik fikstür (222 köşe; FLAME 2023 Open değil).", ckpt_card)
        _assert_m6_contract_manifest(self, ckpt_pkg, version="1.0.0-ckpt", size=128, attribution=None)

    def test_rejects_old_architecture(self):
        self.data["arch"] = "m6_net_v1"
        torch.save(self.data, self.checkpoint)
        with self.assertRaisesRegex(ValueError, "metadata"):
            export_m6(self.checkpoint, self.root, "old")

    def test_rejects_class_mismatch(self):
        for key in ("pose_classes", "quality_classes"):
            with self.subTest(key=key):
                bad = dict(self.data)
                bad[key] = list(reversed(bad[key]))
                torch.save(bad, self.checkpoint)
                with self.assertRaisesRegex(ValueError, "class lists"):
                    export_m6(self.checkpoint, self.root, "bad")

    def test_fp16_export_and_cli(self):
        package = export_m6(self.checkpoint, self.root, "1.0.0-fp16", parity_samples=2, fp16=True)
        main([
            "--checkpoint", str(self.checkpoint),
            "--out", str(self.root),
            "--version", "1.0.0-fp16-cli",
            "--parity-samples", "2",
            "--fp16",
        ])
        cli_package = self.root / "m6" / "1.0.0-fp16-cli"
        for pkg in (package, cli_package):
            self.assertTrue((pkg / "m6_fp16.onnx").is_file())
            metrics = json.loads((pkg / "metrics.json").read_text(encoding="utf-8"))
            self.assertIn("fp16_export", metrics)
            self.assertTrue(metrics["fp16_export"]["fp16"])
            session = ort.InferenceSession(str(pkg / "m6_fp16.onnx"), providers=["CPUExecutionProvider"])
            outputs = session.run(None, {"rgb": np.random.default_rng(7).random((2, 3, 128, 128), dtype=np.float32)})
            self.assertEqual([output.shape for output in outputs], [(2, 6), (2, 4)])
            for output in outputs:
                np.testing.assert_allclose(output.sum(axis=1), 1, atol=1e-2)

    def test_snapshot_validation_samples_used_for_parity(self):
        flame_snapshot = self.root / "snap-flame-full"
        _write_snapshot(flame_snapshot, vertex_count=5023)
        _, snapshot_samples = load_synth_snapshot(flame_snapshot)
        expected = SynthM6Dataset(
            snapshot_samples,
            size=128,
            train=False,
            seed=self.data["seed"],
            label_fn=lambda _s, _m: (0, 0),
            quality_augmentation=False,
        )[0]["rgb"].unsqueeze(0)
        fallback_rand = torch.rand(1, 3, 128, 128, generator=torch.Generator().manual_seed(self.data["seed"]))

        with patch("ml.export.m6.export_onnx_with_parity", wraps=export_onnx_with_parity) as export_spy:
            package = export_m6(
                self.checkpoint,
                self.root,
                "1.0.0-snap-val",
                snapshot=flame_snapshot,
                parity_samples=2,
            )

        example_input = export_spy.call_args.args[1]
        torch.testing.assert_close(example_input, expected)
        self.assertFalse(torch.allclose(example_input, fallback_rand))
        _assert_m6_contract_manifest(
            self,
            package,
            version="1.0.0-snap-val",
            size=128,
            attribution="FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
        )


if __name__ == "__main__":
    unittest.main()
