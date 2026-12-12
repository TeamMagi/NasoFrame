import hashlib
import io
import json
import math
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import numpy as np
import torch
from PIL import Image
from torch.utils.data import DataLoader

from ml.export.m1_v1 import export_m1_v1
from ml.train.m1_v1 import _save_checkpoint, evaluate_m1_v1, main, train_m1_v1
from ml.train.m1_v1_core import M1UNet
from ml.train.synth_dataset import SynthM1Dataset, load_synth_snapshot


def make_snapshot(root: Path) -> dict:
    """SPEC biçiminde, yalnız testte üretilen 12 train + 4 validation kare."""
    root.mkdir()
    yy, xx = np.mgrid[:64, :64]
    mask = ((xx - 32) ** 2 + (yy - 32) ** 2 < 24**2).astype(np.uint8)
    normal = np.zeros((64, 64, 3), dtype=np.float32)
    normal[..., 2] = -mask
    uv = np.stack((xx / 63, yy / 63), axis=-1).astype(np.float32) * mask[..., None]
    region = mask.copy()
    region[mask.astype(bool) & (abs(xx - 32) < 8)] = 3
    rows, files = [], []

    def record(path):
        relative = path.relative_to(root).as_posix()
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        files.append({"path": relative, "sha256": digest, "bytes": path.stat().st_size})
        return relative, digest

    for i in range(16):
        frame = root / "frames" / f"synthetic-{i:05d}"
        frame.mkdir(parents=True)
        rgb = np.stack((xx * 3 + i, yy * 3, mask * 180), axis=-1).astype(np.uint8)
        Image.fromarray(rgb).save(frame / "rgb.jpg")
        np.savez(frame / "labels.npz", cam_normal=normal, uv=uv, mask=mask,
                 region_seg=region, depth=mask.astype(np.float32))
        paths, hashes = {}, {}
        for key, filename in (("rgb", "rgb.jpg"), ("labels", "labels.npz")):
            paths[key], hashes[key] = record(frame / filename)
        rows.append({"sample_id": frame.name, "split": "train" if i < 12 else "validation",
                     "source": "synthetic", "consent_ref": None, "paths": paths,
                     "sha256": hashes, "camera": {}, "params": {},
                     "landmarks_2d": {"a": [10, 10, True], "b": [52, 52, True]}})
    (root / "samples.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
    record(root / "samples.jsonl")
    manifest = {"schema_version": 1, "generator": "nasoframe.gor4.synth.v1", "seed": 0,
                "sample_count": 16, "splits": {"train": 12, "validation": 4},
                "model": {"template_hash": "0000000000000000", "vertex_count": 3,
                          "face_count": 1, "regions": ["face", "nose_tip", "nose"]},
                "image_size": {"width": 64, "height": 64}, "config": {},
                "files": sorted(files, key=lambda row: row["path"])}
    manifest["version"] = hashlib.sha256(
        json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()
    (root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    return manifest


class M1V1TrainTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.threads = torch.get_num_threads()
        torch.set_num_threads(2)

    @classmethod
    def tearDownClass(cls):
        torch.set_num_threads(cls.threads)

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.snapshot = self.root / "snapshot"
        self.manifest = make_snapshot(self.snapshot)

    def test_checkpoint_best_metrics_tracking_and_reproducible_first_epoch(self):
        out = self.root / "weights" / "m1_v1.pt"
        options = {"epochs": 3, "batch_size": 4, "size": 64, "base": 8, "seed": 17, "device": "cpu"}
        with redirect_stdout(io.StringIO()), patch("ml.train.m1_v1.log_model_run", return_value="test-run") as log:
            first = train_m1_v1(self.snapshot, out, tracking_uri="http://127.0.0.1:5000", **options)
            log.assert_called_once()
            self.assertEqual(log.call_args.kwargs["metrics"], first["metrics"])
            self.assertEqual(set(log.call_args.kwargs["json_artifacts"]), {"metrics.json", "manifest.json"})
            self.assertEqual(first["run_id"], "test-run")
        checkpoint = torch.load(out, map_location="cpu", weights_only=True)
        self.assertEqual(set(checkpoint), {"schema_version", "arch", "config", "state_dict",
                                         "dataset_version", "seed", "epoch", "metrics",
                                         "nose_region_id", "model"})
        self.assertEqual(checkpoint["model"], {"vertex_count": 3, "template_hash": "0000000000000000"})
        self.assertEqual(checkpoint["schema_version"], 2)
        self.assertEqual(checkpoint["arch"], "m1_unet_v1")
        self.assertEqual(checkpoint["config"], {"base": 8, "size": 64})
        self.assertEqual(checkpoint["dataset_version"], self.manifest["version"])
        self.assertEqual(checkpoint["seed"], 17)
        self.assertEqual(checkpoint["nose_region_id"], 3)
        self.assertEqual(first["checkpoint"], str(out))
        self.assertEqual(checkpoint["metrics"], first["metrics"])
        self.assertEqual(set(first["metrics"]), {"normal_angle_mean_deg", "normal_angle_median_deg",
                                                "uv_l2_px", "uv_mm_est", "mask_iou", "loss"})
        self.assertTrue(all(isinstance(value, float) and math.isfinite(value) for value in first["metrics"].values()))
        best = min(first["history"], key=lambda row: row["metrics"]["normal_angle_mean_deg"])
        self.assertEqual(checkpoint["epoch"], best["epoch"])
        self.assertEqual(checkpoint["metrics"], best["metrics"])
        self.assertGreater(first["duration_seconds"], 0)
        self.assertEqual(len(first["history"]), 3)

        # Yeniden yüklenen ağırlıklar, kaydedilen en iyi metrikleri üretmeli.
        model = M1UNet(base=8)
        model.load_state_dict(checkpoint["state_dict"], strict=True)
        _, samples = load_synth_snapshot(self.snapshot)
        val = SynthM1Dataset([s for s in samples if s.split == "validation"], size=64, train=False)
        scored = evaluate_m1_v1(model, DataLoader(val, batch_size=4), size=64, nose_region_id=3)
        self.assertEqual(scored, checkpoint["metrics"])

        with redirect_stdout(io.StringIO()), patch("ml.train.m1_v1.log_model_run") as log:
            second = train_m1_v1(self.snapshot, self.root / "repeat.pt", **options)
            log.assert_not_called()
        self.assertEqual(first["history"][0]["train_loss"], second["history"][0]["train_loss"])
        self.assertEqual(first["history"], second["history"])

    def test_cli_final_line_is_json_and_missing_nose_is_allowed(self):
        manifest = self.manifest.copy()
        manifest["model"] = {**manifest["model"], "regions": ["face", "nose_tip", "other"]}
        (self.snapshot / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        output = io.StringIO()
        out = self.root / "cli.pt"
        with redirect_stdout(output), patch("ml.train.m1_v1.torch.autocast") as autocast, \
                patch("ml.train.m1_v1.torch.amp.GradScaler") as scaler:
            code = main(["--snapshot", str(self.snapshot), "--out", str(out), "--epochs", "1",
                         "--batch-size", "4", "--size", "64", "--base", "8", "--device", "cpu"])
            autocast.assert_not_called()
            scaler.assert_not_called()
        self.assertEqual(code, 0)
        summary = json.loads(output.getvalue().splitlines()[-1])
        self.assertEqual(summary["checkpoint"], str(out))
        self.assertGreater(summary["duration_seconds"], 0)
        self.assertIn("normal_angle_mean_deg", summary["metrics"])
        self.assertIsNone(torch.load(out, weights_only=True)["nose_region_id"])

    def test_unavailable_cuda_fails_before_loading_snapshot(self):
        with patch("ml.train.m1_v1.torch.cuda.is_available", return_value=False), \
                patch("ml.train.m1_v1.load_synth_snapshot") as load:
            with self.assertRaisesRegex(RuntimeError, "CUDA istendi"):
                train_m1_v1(self.snapshot, self.root / "unused.pt", device="cuda")
            load.assert_not_called()

    def test_interrupted_save_preserves_previous_checkpoint(self):
        out = self.root / "existing.pt"
        out.write_bytes(b"previous-checkpoint")

        def interrupted_save(checkpoint, stream):
            stream.write(b"incomplete")
            raise OSError("Yazma kesildi")

        with patch("ml.train.m1_v1.torch.save", side_effect=interrupted_save), \
                self.assertRaisesRegex(OSError, "Yazma kesildi"):
            _save_checkpoint({}, out)
        self.assertEqual(out.read_bytes(), b"previous-checkpoint")
        self.assertEqual(list(self.root.glob(".existing.pt.*")), [])

    def test_flame_model_metadata_persists_through_export_without_snapshot(self):
        manifest = dict(self.manifest)
        manifest.pop("version", None)
        manifest["model"] = {**manifest["model"], "vertex_count": 5023}
        manifest["version"] = hashlib.sha256(
            json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
        ).hexdigest()
        (self.snapshot / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")

        out = self.root / "weights" / "m1_v1_flame.pt"
        with redirect_stdout(io.StringIO()):
            train_m1_v1(self.snapshot, out, epochs=1, batch_size=4, size=64, base=8, device="cpu")
        pkg = export_m1_v1(out, self.root / "exported", "1.0.0-flame-ckpt", snapshot=None, parity_samples=1)
        exported_manifest = json.loads((pkg / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(
            exported_manifest["license"]["attribution"],
            "FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
        )
        self.assertIn(
            "FLAME 2023 Open (5023 köşe, CC-BY-4.0)",
            (pkg / "MODEL_CARD.md").read_text(encoding="utf-8"),
        )


if __name__ == "__main__":
    unittest.main()
