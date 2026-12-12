import hashlib
import json
import math
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np
import torch
from PIL import Image

from ml.export.m1_v1 import export_m1_v1, main
from ml.export.package import export_onnx_with_parity
from ml.train.m1_v1_core import M1UNet


def _assert_contract_manifest(
    testcase: unittest.TestCase,
    package: Path,
    *,
    name: str,
    version: str,
    inputs: list[dict],
    outputs: list[dict],
    size: int,
    attribution: str | None,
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
    testcase.assertEqual(manifest["name"], name)
    testcase.assertEqual(manifest["version"], version)
    onnx_bytes = (package / f"{name}.onnx").read_bytes()
    testcase.assertEqual(
        manifest["file"],
        {
            "path": f"{name}.onnx",
            "sha256": hashlib.sha256(onnx_bytes).hexdigest(),
            "size_bytes": len(onnx_bytes),
        },
    )
    testcase.assertEqual(manifest["inputs"], inputs)
    testcase.assertEqual(manifest["outputs"], outputs)
    for tensor in (*manifest["inputs"], *manifest["outputs"]):
        testcase.assertEqual(tensor["dtype"], "f32")
        testcase.assertIsNone(tensor["shape"][0])
    preprocess = manifest["preprocess"]
    testcase.assertEqual(
        set(preprocess),
        {"width", "height", "color", "layout", "pixel_scale", "mean", "std"},
    )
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


class M1V1ExportTest(unittest.TestCase):
    def test_export_and_reject_wrong_architecture(self):
        previous_threads = torch.get_num_threads()
        torch.set_num_threads(1)
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                checkpoint = root / "checkpoint.pt"
                saved = {"schema_version": 2, "arch": "m1_unet_v1",
                         "config": {"base": 8, "size": 64},
                         "state_dict": M1UNet(base=8).state_dict(),
                         "dataset_version": "synthetic-test", "seed": 42, "epoch": 1,
                         "metrics": {"loss": 0.5}, "nose_region_id": None}
                torch.save(saved, checkpoint)
                package = export_m1_v1(checkpoint, root / "models", "1.0.0-synth", parity_samples=2)
                self.assertEqual({p.name for p in package.iterdir()}, {
                    "m1.onnx", "manifest.json", "io_schema.json", "preprocess.json", "metrics.json",
                    "MODEL_CARD.md", "package.json"})
                _assert_contract_manifest(
                    self,
                    package,
                    name="m1",
                    version="1.0.0-synth",
                    inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, 64, 64]}],
                    outputs=[
                        {"name": "normal", "dtype": "f32", "shape": [None, 3, 64, 64]},
                        {"name": "uv", "dtype": "f32", "shape": [None, 2, 64, 64]},
                        {"name": "confidence", "dtype": "f32", "shape": [None, 1, 64, 64]},
                    ],
                    size=64,
                    attribution=None,
                )
                card = (package / "MODEL_CARD.md").read_text(encoding="utf-8")
                self.assertIn("sentetik (şablon köşe sayısı kaydedilmedi)", card)
                self.assertNotIn("FLAME 2023 Open", card)
                schema = json.loads((package / "io_schema.json").read_text(encoding="utf-8"))
                self.assertEqual(set(schema["inputs"]), {"rgb"})
                self.assertEqual(set(schema["outputs"]), {"normal", "uv", "confidence"})
                preprocess = json.loads((package / "preprocess.json").read_text(encoding="utf-8"))
                self.assertEqual(
                    preprocess["crop"],
                    {
                        "method": "compute_face_crop",
                        "policy": "mask_first",
                        "margin": 0.25,
                        "padding": "edge",
                    },
                )
                metrics = json.loads((package / "metrics.json").read_text(encoding="utf-8"))
                self.assertEqual(metrics["loss"], 0.5)
                self.assertLess(max(metrics["parity"]["max_abs_error"].values()), 1e-4)
                with patch("ml.export.m1_v1.export_onnx_with_parity", wraps=export_onnx_with_parity) as export:
                    half_package = export_m1_v1(
                        checkpoint, root / "models", "1.0.0-half", parity_samples=1, fp16=True
                    )
                self.assertEqual(export.call_args_list[1].kwargs["atol"], {
                    "normal": 0.05, "uv": 0.02, "confidence": 0.05,
                })
                half_metrics = json.loads((half_package / "metrics.json").read_text(encoding="utf-8"))
                self.assertFalse(half_metrics["parity"]["fp16"])
                self.assertTrue(half_metrics["fp16_parity"]["fp16"])
                self.assertTrue((half_package / "m1_fp16.onnx").exists())
                _assert_contract_manifest(
                    self,
                    half_package,
                    name="m1",
                    version="1.0.0-half",
                    inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, 64, 64]}],
                    outputs=[
                        {"name": "normal", "dtype": "f32", "shape": [None, 3, 64, 64]},
                        {"name": "uv", "dtype": "f32", "shape": [None, 2, 64, 64]},
                        {"name": "confidence", "dtype": "f32", "shape": [None, 1, 64, 64]},
                    ],
                    size=64,
                    attribution=None,
                )
                saved["arch"] = "wrong"
                torch.save(saved, checkpoint)
                with self.assertRaisesRegex(ValueError, "arch"):
                    export_m1_v1(checkpoint, root / "models", "bad")
        finally:
            torch.set_num_threads(previous_threads)

    def test_template_source_from_snapshot_and_checkpoint(self):
        previous_threads = torch.get_num_threads()
        torch.set_num_threads(1)
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                checkpoint = root / "checkpoint.pt"
                saved = {
                    "schema_version": 2,
                    "arch": "m1_unet_v1",
                    "config": {"base": 8, "size": 64},
                    "state_dict": M1UNet(base=8).state_dict(),
                    "dataset_version": "synthetic-test",
                    "seed": 42,
                    "epoch": 1,
                    "metrics": {"loss": 0.5},
                    "nose_region_id": None,
                }
                torch.save(saved, checkpoint)

                tiny_snapshot = root / "snap-tiny"
                _write_snapshot(tiny_snapshot, vertex_count=222)
                tiny_pkg = export_m1_v1(
                    checkpoint, root / "models", "1.0.0-tiny", snapshot=tiny_snapshot, parity_samples=1
                )
                tiny_card = (tiny_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
                self.assertIn("- Şablon geometrisi: sentetik fikstür (222 köşe; FLAME 2023 Open değil).", tiny_card)
                self.assertNotIn("CC-BY-4.0", tiny_card)
                _assert_contract_manifest(
                    self,
                    tiny_pkg,
                    name="m1",
                    version="1.0.0-tiny",
                    inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, 64, 64]}],
                    outputs=[
                        {"name": "normal", "dtype": "f32", "shape": [None, 3, 64, 64]},
                        {"name": "uv", "dtype": "f32", "shape": [None, 2, 64, 64]},
                        {"name": "confidence", "dtype": "f32", "shape": [None, 1, 64, 64]},
                    ],
                    size=64,
                    attribution=None,
                )

                flame_snapshot = root / "snap-flame"
                _write_snapshot(flame_snapshot, vertex_count=5023)
                flame_pkg = export_m1_v1(
                    checkpoint, root / "models", "1.0.0-flame", snapshot=flame_snapshot, parity_samples=1
                )
                flame_card = (flame_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
                self.assertIn("- Şablon geometrisi: FLAME 2023 Open (5023 köşe, CC-BY-4.0).", flame_card)
                _assert_contract_manifest(
                    self,
                    flame_pkg,
                    name="m1",
                    version="1.0.0-flame",
                    inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, 64, 64]}],
                    outputs=[
                        {"name": "normal", "dtype": "f32", "shape": [None, 3, 64, 64]},
                        {"name": "uv", "dtype": "f32", "shape": [None, 2, 64, 64]},
                        {"name": "confidence", "dtype": "f32", "shape": [None, 1, 64, 64]},
                    ],
                    size=64,
                    attribution="FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
                )

                saved["model"] = {"vertex_count": 5023}
                torch.save(saved, checkpoint)
                main([
                    "--checkpoint", str(checkpoint),
                    "--out", str(root / "models"),
                    "--version", "1.0.0-ckpt",
                    "--parity-samples", "1",
                ])
                ckpt_pkg = root / "models" / "m1" / "1.0.0-ckpt"
                ckpt_card = (ckpt_pkg / "MODEL_CARD.md").read_text(encoding="utf-8")
                self.assertIn("- Şablon geometrisi: FLAME 2023 Open (5023 köşe, CC-BY-4.0).", ckpt_card)
                ckpt_manifest = json.loads((ckpt_pkg / "manifest.json").read_text(encoding="utf-8"))
                self.assertEqual(
                    ckpt_manifest["license"]["attribution"],
                    "FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
                )
        finally:
            torch.set_num_threads(previous_threads)


if __name__ == "__main__":
    unittest.main()
