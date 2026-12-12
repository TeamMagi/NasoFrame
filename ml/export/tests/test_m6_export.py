"""CPU integration tests for M6 checkpoint export."""

import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np
import onnxruntime as ort
import torch

from ml.export.m6 import export_m6
from ml.train.m6_core import POSE_CLASSES, QUALITY_CLASSES, M6Net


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
            "m6.onnx", "io_schema.json", "preprocess.json", "metrics.json", "MODEL_CARD.md", "package.json",
        })
        metrics = json.loads((package / "metrics.json").read_text(encoding="utf-8"))
        self.assertLess(max(metrics["max_abs_error"].values()), 1e-5)
        self.assertEqual(metrics["class_counts"], self.data["class_counts"])
        self.assertEqual(metrics["pose_confusion_matrix"], self.data["metrics"]["pose_confusion_matrix"])
        self.assertIn("CPUExecutionProvider", metrics["latency_ms"])
        schema = json.loads((package / "io_schema.json").read_text(encoding="utf-8"))
        self.assertEqual(schema["outputs"]["pose_probs"]["classes"], list(POSE_CLASSES))
        self.assertEqual(schema["outputs"]["quality_probs"]["classes"], list(QUALITY_CLASSES))
        session = ort.InferenceSession(str(package / "m6.onnx"), providers=["CPUExecutionProvider"])
        outputs = session.run(None, {"rgb": np.random.default_rng(1).random((2, 3, 128, 128), dtype=np.float32)})
        self.assertEqual([output.shape for output in outputs], [(2, 6), (2, 4)])
        for output in outputs:
            np.testing.assert_allclose(output.sum(axis=1), 1, atol=1e-6)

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


if __name__ == "__main__":
    unittest.main()
