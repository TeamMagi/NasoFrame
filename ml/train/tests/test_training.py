import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import torch

from ml.train.m1 import M1, m1_loss
from ml.train.photo_manifest import build_manifest


class PhotoManifestTests(unittest.TestCase):
    def test_assigns_all_photos_of_each_participant_to_one_split(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for participant in range(5):
                folder = root / str(participant)
                folder.mkdir()
                for view in range(2):
                    (folder / f"{view}.jpg").write_bytes(
                        b"\xff\xd8\xff" + bytes([participant, view])
                    )
            manifest = build_manifest(root)
            self.assertEqual(manifest, build_manifest(root))
            splits = manifest["splits"]
            self.assertEqual([len(records) for records in splits.values()], [3, 1, 1])
            participants = set()
            for records in splits.values():
                for entry in records:
                    groups = {Path(photo["path"]).parts[0] for photo in entry["photos"]}
                    self.assertEqual(len(groups), 1)
                    self.assertTrue(participants.isdisjoint(groups))
                    participants.update(groups)
            self.assertEqual(len(participants), 5)

    def test_rejects_duplicate_bytes_between_participants(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("first", "second"):
                (root / name).mkdir()
                (root / name / "photo.jpg").write_bytes(b"\xff\xd8\xffduplicate")
            with self.assertRaisesRegex(ValueError, "duplicate"):
                build_manifest(root)


class M1Tests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(2)

    def test_outputs_pixel_aligned_normal_uv_and_confidence(self):
        model = M1()
        normal, uv, logits = model(torch.rand(2, 3, 17, 19))
        self.assertEqual(normal.shape, (2, 3, 17, 19))
        self.assertEqual(uv.shape, (2, 2, 17, 19))
        self.assertEqual(logits.shape, (2, 1, 17, 19))
        torch.testing.assert_close(normal.norm(dim=1), torch.ones(2, 17, 19))
        self.assertTrue(bool(((uv >= 0) & (uv <= 1)).all()))

    def test_empty_background_excludes_invalid_geometry_and_trains_confidence(self):
        model = M1()
        prediction = model(torch.zeros(1, 3, 8, 8))
        targets = torch.zeros(1, 6, 8, 8)
        targets[:, :5] = torch.nan
        loss = m1_loss(prediction, targets)
        reference = torch.nn.functional.softplus(prediction[2]).mean()
        torch.testing.assert_close(loss, reference)
        loss.backward()
        grads = [param.grad for param in model.parameters()]
        self.assertTrue(all(bool(torch.isfinite(grad).all()) for grad in grads))
        self.assertTrue(any(bool(grad.abs().sum()) for grad in grads))
