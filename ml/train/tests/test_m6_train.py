"""M6 eğitim sözleşmesi: yalnız geçici, sentetik 64×64 kareler."""

import copy
import hashlib
import io
import json
import math
import shutil
import unittest
from contextlib import redirect_stdout
from dataclasses import asdict, replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np
import torch

from ml.export.m6 import export_m6
from ml.synth.camera import build_phone_camera
from ml.train import m6
from ml.train.m6_core import POSE_CLASSES, QUALITY_CLASSES, M6Net
from ml.train.synth_dataset import SynthM6Dataset, load_synth_snapshot
from ml.train.tests import test_synth_dataset as synth_fixture


class M6TrainTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.previous_threads = torch.get_num_threads()
        torch.set_num_threads(2)

    @classmethod
    def tearDownClass(cls):
        torch.set_num_threads(cls.previous_threads)

    def setUp(self):
        # Mevcut 64×64 snapshot yardımcısını tekrar kullan; dosyasını değiştirme.
        fixture = synth_fixture.SynthDatasetTests()
        fixture.setUp()
        self.addCleanup(fixture.doCleanups)
        self.root = fixture.root
        rows = copy.deepcopy(fixture.rows)
        for i in range(8, 16):
            row = copy.deepcopy(rows[i - 8])
            row["sample_id"] = f"synthetic-{i:05d}"
            folder = self.root / "frames" / row["sample_id"]
            folder.mkdir()
            for key, old_path in row["paths"].items():
                new_path = folder / Path(old_path).name
                shutil.copyfile(self.root / old_path, new_path)
                row["paths"][key] = new_path.relative_to(self.root).as_posix()
            rows.append(row)
        angles = [(0, -25), (0, 0), (30, 5), (-30, 0), (60, 10), (-60, 0)]
        for i, row in enumerate(rows):
            row["split"] = "train" if i < 12 else "validation"
            yaw, pitch = np.deg2rad(angles[i % len(angles)])
            target = np.array([0.0, 0.02, 0.02])
            eye = target + 0.5 * np.array([
                np.sin(yaw) * np.cos(pitch), np.sin(pitch), np.cos(yaw) * np.cos(pitch)
            ])
            geometry = {"eye_world": eye.tolist(), "target_world": target.tolist()}
            row["camera"] = geometry if i % 2 else {}
            row["params"] = {} if i % 2 else geometry
        fixture.rows = rows
        fixture.write_rows()
        manifest = copy.deepcopy(fixture.manifest)
        manifest.pop("version")
        manifest.update(sample_count=16, splits={"train": 12, "validation": 4})
        paths = [path for row in rows for path in row["paths"].values()] + ["samples.jsonl"]
        manifest["files"] = [
            {"path": path, "sha256": synth_fixture.digest(self.root / path),
             "bytes": (self.root / path).stat().st_size}
            for path in sorted(paths)
        ]
        canonical = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
        manifest["version"] = hashlib.sha256(canonical).hexdigest()
        (self.root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        self.manifest = manifest

    def test_three_epoch_training_checkpoint_metrics_tracking_and_determinism(self):
        out = self.root / "output" / "m6.pt"
        with redirect_stdout(io.StringIO()), patch.object(m6, "log_model_run", return_value="m6-run") as log:
            summary = m6.train_m6(
                self.root, out, epochs=3, batch_size=4, size=64, device="cpu", seed=7,
                tracking_uri="http://127.0.0.1:5000",
            )
        checkpoint = torch.load(out, map_location="cpu", weights_only=True)
        self.assertEqual(set(checkpoint), {
            "schema_version", "arch", "config", "state_dict", "dataset_version", "seed",
            "epoch", "metrics", "pose_classes", "quality_classes", "class_counts", "model",
        })
        self.assertEqual(checkpoint["model"], {})
        self.assertEqual(checkpoint["schema_version"], 1)
        self.assertEqual(checkpoint["arch"], M6Net.arch)
        self.assertEqual(checkpoint["config"], {"size": 64})
        self.assertEqual(checkpoint["dataset_version"], self.manifest["version"])
        self.assertEqual(checkpoint["seed"], 7)
        self.assertEqual(checkpoint["pose_classes"], list(POSE_CLASSES))
        self.assertEqual(checkpoint["quality_classes"], list(QUALITY_CLASSES))
        self.assertEqual(summary["train_count"], 12)
        self.assertEqual(summary["validation_count"], 4)
        self.assertEqual(summary["metrics"], checkpoint["metrics"])
        self.assertEqual(summary["class_counts"], checkpoint["class_counts"])
        self.assertTrue(summary["class_balance"])
        self.assertEqual(len(summary["history"]), 3)
        best = max(summary["history"], key=lambda item:
                   item["metrics"]["pose_macro_f1"] + item["metrics"]["quality_macro_f1"])
        self.assertEqual(checkpoint["epoch"], best["epoch"])
        _, samples = load_synth_snapshot(self.root)
        training = SynthM6Dataset([s for s in samples if s.split == "train"],
                                  size=64, seed=7, label_fn=m6._label_fn)
        for epoch in summary["history"]:
            self.assertTrue(math.isfinite(epoch["train_loss"]))
            training.set_epoch(epoch["epoch"] - 1)
            self.assertEqual(epoch["class_counts"], m6._class_counts(training))
            for head, classes in (("pose", POSE_CLASSES), ("quality", QUALITY_CLASSES)):
                self.assertEqual(set(epoch["class_counts"][head]), set(classes))
                self.assertEqual(sum(epoch["class_counts"][head].values()), 12)
                matrix = epoch["metrics"][head + "_confusion_matrix"]
                self.assertIsInstance(matrix, list)
                self.assertEqual(np.asarray(matrix).shape, (len(classes), len(classes)))
                self.assertEqual(sum(map(sum, matrix)), 4)
                for metric in ("accuracy", "macro_f1"):
                    value = epoch["metrics"][head + "_" + metric]
                    self.assertTrue(math.isfinite(value))
                    self.assertTrue(0 <= value <= 1)
        # Kaydedilen ağırlıkların doğrulaması checkpoint metriklerini üretmeli.
        model = M6Net()
        model.load_state_dict(checkpoint["state_dict"], strict=True)
        validation = SynthM6Dataset([s for s in samples if s.split == "validation"],
                                    size=64, train=False, seed=7, label_fn=m6._label_fn)
        metrics = m6._evaluate(model, torch.utils.data.DataLoader(validation, batch_size=4), "cpu")
        self.assertEqual(metrics, checkpoint["metrics"])
        log.assert_called_once()
        args = log.call_args.args
        self.assertEqual(args[0], "http://127.0.0.1:5000")
        self.assertEqual(args[2]["arch"], M6Net.arch)
        self.assertTrue(all(isinstance(value, (float, int)) for value in args[3].values()))
        self.assertEqual(set(args[4]), {"metrics.json", "manifest.json"})
        self.assertEqual(args[4]["metrics.json"]["pose_confusion_matrix"],
                         checkpoint["metrics"]["pose_confusion_matrix"])
        self.assertEqual(summary["run_id"], "m6-run")

        repeat_out = self.root / "repeat.pt"
        with redirect_stdout(io.StringIO()):
            repeat = m6.train_m6(self.root, repeat_out, epochs=3, batch_size=4,
                                  size=64, device="cpu", seed=7)
        self.assertEqual(summary["history"], repeat["history"])
        repeated = torch.load(repeat_out, map_location="cpu", weights_only=True)
        for key, value in checkpoint["state_dict"].items():
            self.assertTrue(torch.equal(value, repeated["state_dict"][key]), key)
        self.assertEqual(list(out.parent.glob("*.tmp")), [])

    def test_cli_outputs_json_last_and_can_disable_class_balance(self):
        output = io.StringIO()
        with redirect_stdout(output), patch.object(m6, "m6_loss", wraps=m6.m6_loss) as loss:
            result = m6.main([
                "--snapshot", str(self.root), "--out", str(self.root / "cli.pt"),
                "--epochs", "1", "--batch-size", "4", "--size", "64", "--device", "cpu",
                "--seed", "3", "--no-class-balance",
            ])
        self.assertEqual(result, 0)
        summary = json.loads(output.getvalue().splitlines()[-1])
        self.assertFalse(summary["class_balance"])
        self.assertEqual(summary["validation_count"], 4)
        self.assertGreater(loss.call_count, 0)

    def test_label_adapter_handles_missing_isp_blur_sum_exposure_and_mirror(self):
        geometry = {"eye_world": [1, 0, 2], "target_world": [0, 0, 0]}
        for camera, params in ((geometry, {}), ({}, geometry)):
            sample = SimpleNamespace(camera=camera, params=params)
            for meta, expected in [
                ({}, (2, 0)),
                ({"blur_sigma": 1.8, "distortion": "blur"}, (2, 1)),
                ({"exposure_factor": 1.8, "distortion": "overexposed"}, (2, 2)),
                ({"exposure_factor": 0.3, "distortion": "underexposed"}, (2, 3)),
                ({"mirrored": True}, (3, 0)),
            ]:
                with self.subTest(camera=camera, meta=meta):
                    self.assertEqual(m6._label_fn(sample, meta), expected)
        # 0.8 + 0.8 >= 1.5; karesel toplam bu örneği yanlış sınıflandırırdı.
        sample = SimpleNamespace(camera=geometry, params={"blur_sigma_px": 0.8})
        self.assertEqual(m6._label_fn(sample, {"blur_sigma": 0.8}), (2, 1))
        sample.params = {"blur_sigma_px_total": 1.5}
        self.assertEqual(m6._label_fn(sample, {}), (2, 1))
        sample.params = {"exposure_gain": 1.2}
        self.assertEqual(m6._label_fn(sample, {"exposure_factor": 1.4}), (2, 2))
        sample.camera = {"eye_world": [0, -1, 2], "target_world": [0, 0, 0]}
        sample.params = {}
        self.assertEqual(m6._label_fn(sample, {}), (0, 0))

    def test_label_adapter_derives_pipeline_camera_geometry(self):
        for yaw_deg, pitch_deg, expected in [
            (50, 0, "left_profile"),
            (0, 0, "frontal"),
            (0, -30, "basal"),
            (50, -30, "basal"),
            (-50, 0, "right_profile"),
            (30, 0, "left_3_4"),
            (-30, 0, "right_3_4"),
        ]:
            with self.subTest(yaw=yaw_deg, pitch=pitch_deg):
                yaw, pitch = np.deg2rad([yaw_deg, pitch_deg])
                target = np.array([0.4, 0.15, -0.2])
                eye = target + 0.5 * np.array([
                    np.sin(yaw) * np.cos(pitch), np.sin(pitch),
                    np.cos(yaw) * np.cos(pitch),
                ])
                camera = build_phone_camera(eye, target, [0, 1, 0], 64, 64, 35)
                camera = {key: value.tolist() if isinstance(value, np.ndarray) else value
                          for key, value in asdict(camera).items()}
                sample = SimpleNamespace(camera=camera, params={
                    "shape": [], "expression": [], "pose": [], "translation": [0, 0, 0],
                })
                original = copy.deepcopy(sample)
                self.assertEqual(m6._label_fn(sample, {}), (POSE_CLASSES.index(expected), 0))
                self.assertEqual(sample, original)
                if expected == "left_profile":
                    self.assertEqual(m6._label_fn(sample, {"mirrored": True}),
                                     (POSE_CLASSES.index("right_profile"), 0))

                # Mevcut eye/target, farklı yöndeki rotation/translation'dan önceliklidir.
                geometry = {"eye_world": [0, 0, 1], "target_world": [0, 0, 0]}
                for source in (sample.camera, sample.params):
                    source.update(geometry)
                    self.assertEqual(m6._label_fn(sample, {}),
                                     (POSE_CLASSES.index("frontal"), 0))
                    for key in geometry:
                        source.pop(key)

    def test_class_weights_handle_absent_classes(self):
        weights = m6._class_weights({"a": 8, "b": 2, "absent": 0}, "cpu")
        torch.testing.assert_close(weights, torch.tensor([0.625, 2.5, 0.0]))
        self.assertTrue(torch.isfinite(weights).all())

    def test_dataset_mirror_flips_pixels_and_swaps_pose_exactly_once(self):
        _, samples = load_synth_snapshot(self.root)
        sample = replace(samples[0], camera={"eye_world": [1, 0, 1],
                                             "target_world": [0, 0, 0]}, params={})
        base = SynthM6Dataset([sample], size=32, train=False,
                              quality_augmentation=False, label_fn=m6._label_fn)[0]
        training = SynthM6Dataset([sample] * 32, size=32, seed=7,
                                  quality_augmentation=False, label_fn=m6._label_fn)
        seen = set()
        for item in training:
            pose = int(item['pose'])
            seen.add(pose)
            expected = base['rgb'] if pose == int(base['pose']) else base['rgb'].flip(2)
            self.assertTrue(torch.equal(item['rgb'], expected))
        self.assertEqual(seen, {POSE_CLASSES.index('left_3_4'),
                                POSE_CLASSES.index('right_3_4')})

    def test_cuda_unavailable_and_empty_validation_fail_explicitly(self):
        with patch.object(torch.cuda, "is_available", return_value=False), \
                self.assertRaisesRegex(RuntimeError, "CUDA.*cpu"):
            m6.train_m6(self.root, self.root / "cuda.pt")
        manifest, samples = load_synth_snapshot(self.root)
        with patch.object(m6, "load_synth_snapshot", return_value=(manifest, samples[:12])), \
                self.assertRaisesRegex(ValueError, "validation"):
            m6.train_m6(self.root, self.root / "empty.pt", device="cpu")

    def test_atomic_save_failure_preserves_existing_checkpoint(self):
        out = self.root / "previous.pt"
        out.write_bytes(b"previous checkpoint")

        def fail(checkpoint, stream):
            stream.write(b"partial checkpoint")
            raise OSError("sentetik yazma hatası")

        with patch.object(torch, "save", side_effect=fail), \
                self.assertRaisesRegex(OSError, "sentetik"):
            m6._save_checkpoint(out, {})
        self.assertEqual(out.read_bytes(), b"previous checkpoint")
        self.assertEqual(list(self.root.glob("*.tmp")), [])

    def test_flame_model_metadata_persists_through_export_without_snapshot(self):
        manifest = copy.deepcopy(self.manifest)
        manifest.pop("version", None)
        manifest["model"] = {"vertex_count": 5023, "template_hash": "632527ca26eb64ae"}
        canonical = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
        manifest["version"] = hashlib.sha256(canonical).hexdigest()
        (self.root / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")

        out = self.root / "output" / "m6_flame.pt"
        with redirect_stdout(io.StringIO()):
            m6.train_m6(self.root, out, epochs=1, batch_size=4, size=128, device="cpu", seed=7)
        pkg = export_m6(out, self.root / "exported", "1.0.0-flame-ckpt", snapshot=None, parity_samples=1)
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
