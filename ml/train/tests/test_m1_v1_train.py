import hashlib
import io
import json
import math
import random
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

    def test_epoch_resume_matches_uninterrupted_training_exactly(self):
        options = {"epochs": 2, "batch_size": 4, "size": 32, "base": 2,
                   "seed": 17, "device": "cpu", "tracking_uri": "http://127.0.0.1:5000"}
        full_out, resumed_out = self.root / "full.pt", self.root / "resumed.pt"
        draws = []

        def evaluate_with_random_draws(*args, **kwargs):
            # Exercise all global RNG streams, even though this model has no dropout.
            draws.append((random.random(), float(np.random.random()), float(torch.rand(()))))
            return evaluate_m1_v1(*args, **kwargs)

        with redirect_stdout(io.StringIO()), \
                patch("ml.train.m1_v1.evaluate_m1_v1", side_effect=evaluate_with_random_draws), \
                patch("ml.train.m1_v1.log_model_run", return_value="full-run") as log:
            full = train_m1_v1(self.snapshot, full_out, **options)
            log.assert_called_once()
        full_draws = draws[:]
        draws.clear()

        def interrupt_after_first_epoch(checkpoint, path):
            _save_checkpoint(checkpoint, path)
            if path == Path(f"{resumed_out}.state.pt") and checkpoint["epoch"] == 1:
                raise OSError("Test interruption after epoch 1")

        with redirect_stdout(io.StringIO()), \
                patch("ml.train.m1_v1.evaluate_m1_v1", side_effect=evaluate_with_random_draws), \
                patch("ml.train.m1_v1._save_checkpoint", side_effect=interrupt_after_first_epoch), \
                patch("ml.train.m1_v1.log_model_run") as log:
            with self.assertRaisesRegex(OSError, "Test interruption"):
                train_m1_v1(self.snapshot, resumed_out, **options)
            log.assert_not_called()
        partial = torch.load(f"{resumed_out}.state.pt", weights_only=True)
        self.assertEqual(partial["epoch"], 1)
        self.assertEqual(partial["args"]["epochs"], 2)
        self.assertEqual(partial["args"]["dataset_version"], self.manifest["version"])
        self.assertEqual(partial["args"]["device"], "cpu")
        self.assertEqual(partial["args"]["num_workers"], 0)
        self.assertEqual(partial["scheduler_state_dict"]["last_epoch"], 1)
        self.assertIsNone(partial["scaler_state_dict"])

        argv = ["--snapshot", str(self.snapshot), "--out", str(resumed_out), "--resume",
                "--num-workers", "1"]
        for name, value in options.items():
            argv.extend([f"--{name.replace('_', '-')}", str(value)])
        output = io.StringIO()
        with redirect_stdout(output), \
                patch("ml.train.m1_v1.evaluate_m1_v1", side_effect=evaluate_with_random_draws), \
                patch("ml.train.m1_v1.log_model_run", return_value="resumed-run") as log:
            self.assertEqual(main(argv), 0)
            log.assert_called_once()
            self.assertEqual(log.call_args.kwargs["metrics"], full["metrics"])
        self.assertEqual(draws, full_draws)
        self.assertNotIn("Epoch 1/2:", output.getvalue())
        self.assertIn("Epoch 2/2:", output.getvalue())
        summary = json.loads(output.getvalue().splitlines()[-1])
        self.assertEqual(summary["metrics"], full["metrics"])
        self.assertEqual(summary["epoch"], full["epoch"])

        def assert_identical(actual, expected):
            if isinstance(expected, torch.Tensor):
                self.assertTrue(torch.equal(actual, expected))
            elif isinstance(expected, dict):
                self.assertEqual(actual.keys(), expected.keys())
                for key in expected:
                    assert_identical(actual[key], expected[key])
            elif isinstance(expected, (list, tuple)):
                self.assertEqual(len(actual), len(expected))
                for item, reference in zip(actual, expected):
                    assert_identical(item, reference)
            else:
                self.assertEqual(actual, expected)

        full_best = torch.load(full_out, weights_only=True)
        resumed_best = torch.load(resumed_out, weights_only=True)
        assert_identical(resumed_best, full_best)
        full_state = torch.load(f"{full_out}.state.pt", weights_only=True)
        resumed_state = torch.load(f"{resumed_out}.state.pt", weights_only=True)
        self.assertEqual(resumed_state["args"]["num_workers"], 1)
        for key in ("epoch", "history", "model_state_dict", "optimizer_state_dict",
                    "scheduler_state_dict", "rng_state", "best_metrics", "best_epoch"):
            assert_identical(resumed_state[key], full_state[key])

    def test_resume_rejects_mismatched_arguments_and_dataset_version(self):
        out = self.root / "mismatch.pt"
        options = {"epochs": 1, "batch_size": 4, "size": 32, "base": 2, "seed": 17,
                   "lr": 1e-3, "device": "cpu"}
        with redirect_stdout(io.StringIO()):
            train_m1_v1(self.snapshot, out, **options)
        for name, value in {"epochs": 2, "batch_size": 2, "size": 64, "base": 4,
                            "seed": 18, "lr": 2e-3, "tracking_uri": "different"}.items():
            with self.subTest(argument=name), \
                    patch("ml.train.m1_v1.M1UNet") as model, \
                    self.assertRaisesRegex(ValueError, f"Devam etme argümanı uyuşmuyor: {name}"):
                train_m1_v1(self.snapshot, out, resume=True, **{**options, name: value})
            model.assert_not_called()
        manifest = {**self.manifest, "version": "different-dataset-version"}
        (self.snapshot / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Devam etme argümanı uyuşmuyor: dataset_version"):
            train_m1_v1(self.snapshot, out, resume=True, **options)

    def test_resume_missing_state_starts_fresh_completed_state_is_noop_and_restart_overwrites(self):
        out = self.root / "restart.pt"
        state_path = Path(f"{out}.state.pt")
        options = {"epochs": 1, "batch_size": 4, "size": 32, "base": 2, "device": "cpu"}
        self.assertFalse(state_path.exists())
        with redirect_stdout(io.StringIO()):
            first = train_m1_v1(self.snapshot, out, resume=True, **options)
        previous = (out.read_bytes(), state_path.read_bytes())
        timestamps = (out.stat().st_mtime_ns, state_path.stat().st_mtime_ns)
        output = io.StringIO()
        with redirect_stdout(output), patch("ml.train.m1_v1.M1UNet") as model, \
                patch("ml.train.m1_v1.DataLoader") as loader, \
                patch("ml.train.m1_v1._save_checkpoint") as save, \
                patch("ml.train.m1_v1.log_model_run") as log:
            self.assertEqual(main([
                "--snapshot", str(self.snapshot), "--out", str(out), "--resume",
                "--epochs", "1", "--batch-size", "4", "--size", "32", "--base", "2",
                "--device", "cpu:0", "--num-workers", "2",
            ]), 0)
            model.assert_not_called()
            loader.assert_not_called()
            save.assert_not_called()
            log.assert_not_called()
        self.assertIn("Eğitim zaten tamamlandı", output.getvalue())
        self.assertEqual(json.loads(output.getvalue().splitlines()[-1])["metrics"], first["metrics"])
        self.assertEqual((out.read_bytes(), state_path.read_bytes()), previous)
        self.assertEqual((out.stat().st_mtime_ns, state_path.stat().st_mtime_ns), timestamps)
        with redirect_stdout(io.StringIO()):
            restarted = train_m1_v1(self.snapshot, out, **{**options, "seed": 123})
        state = torch.load(state_path, weights_only=True)
        self.assertEqual(state["args"]["seed"], 123)
        self.assertEqual(state["history"], restarted["history"])
        self.assertEqual(len(state["history"]), 1)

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
