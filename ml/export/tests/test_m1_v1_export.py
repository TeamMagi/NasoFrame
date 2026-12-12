import json
import tempfile
import unittest
from pathlib import Path

import torch

from ml.export.m1_v1 import export_m1_v1
from ml.train.m1_v1_core import M1UNet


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
                    "m1.onnx", "io_schema.json", "preprocess.json", "metrics.json",
                    "MODEL_CARD.md", "package.json"})
                schema = json.loads((package / "io_schema.json").read_text(encoding="utf-8"))
                self.assertEqual(set(schema["inputs"]), {"rgb"})
                self.assertEqual(set(schema["outputs"]), {"normal", "uv", "confidence"})
                metrics = json.loads((package / "metrics.json").read_text(encoding="utf-8"))
                self.assertEqual(metrics["loss"], 0.5)
                self.assertLess(max(metrics["parity"]["max_abs_error"].values()), 1e-4)
                saved["arch"] = "wrong"
                torch.save(saved, checkpoint)
                with self.assertRaisesRegex(ValueError, "arch"):
                    export_m1_v1(checkpoint, root / "models", "bad")
        finally:
            torch.set_num_threads(previous_threads)


if __name__ == "__main__":
    unittest.main()
