import unittest

import torch

from ml.train.m1_v1_core import (
    M1UNet,
    M1V1Inference,
    m1_v1_accumulate,
    m1_v1_finalize,
    m1_v1_loss,
    m1_v1_metrics,
)


class M1V1CoreTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.threads = torch.get_num_threads()
        torch.set_num_threads(2)

    @classmethod
    def tearDownClass(cls):
        torch.set_num_threads(cls.threads)

    def setUp(self):
        torch.manual_seed(7)
        self.batch = {
            "normal": torch.tensor([0., 0., -1.]).view(1, 3, 1, 1).expand(1, 3, 16, 16).clone(),
            "uv": torch.full((1, 2, 16, 16), 0.5),
            "mask": torch.ones(1, 1, 16, 16),
            "region": torch.zeros(1, 16, 16, dtype=torch.long),
        }
        self.pred = {
            "normal": self.batch["normal"].clone(),
            "uv": self.batch["uv"].clone(),
            "mask_logits": torch.full((1, 1, 16, 16), 20.),
        }

    def test_shapes_and_inference(self):
        model = M1UNet(base=4).eval()
        rgb = torch.rand(2, 3, 32, 48)
        with torch.no_grad():
            pred = model(rgb)
            normal, uv, confidence = M1V1Inference(model)(rgb)
        self.assertEqual(pred["normal"].shape, (2, 3, 32, 48))
        self.assertEqual(uv.shape, (2, 2, 32, 48))
        self.assertEqual(confidence.shape, (2, 1, 32, 48))
        torch.testing.assert_close(normal.norm(dim=1), torch.ones(2, 32, 48), atol=1e-5, rtol=1e-5)
        self.assertTrue(((confidence >= 0) & (confidence <= 1)).all())
        default = M1UNet()
        self.assertEqual([block[0].out_channels for block in default.encoder], [32, 64, 128, 256])

    def test_perfect_and_accumulation(self):
        loss, parts = m1_v1_loss(self.pred, self.batch, 1)
        self.assertLess(loss.item(), 1e-6)
        self.assertLess(parts["normal"], 1e-6)
        metrics = m1_v1_metrics(self.pred, self.batch, 64)
        for key in ("normal_angle_mean_deg", "normal_angle_median_deg", "uv_l2_px", "uv_mm_est"):
            self.assertAlmostEqual(metrics[key], 0.)
        self.assertEqual(metrics["mask_iou"], 1.)
        state = m1_v1_accumulate(self.pred, self.batch, 64)
        m1_v1_accumulate(self.pred, self.batch, 64, state)
        self.assertEqual(m1_v1_finalize(state), metrics)

    def test_empty_foreground(self):
        self.batch["mask"].zero_()
        self.batch["normal"].fill_(float("nan"))
        self.batch["uv"].fill_(float("nan"))
        loss, parts = m1_v1_loss(self.pred, self.batch, 1)
        self.assertTrue(torch.isfinite(loss))
        self.assertEqual(parts["normal"], 0.)
        self.assertEqual(parts["uv"], 0.)
        self.assertTrue(all(torch.isfinite(torch.tensor(v)) for v in m1_v1_metrics(self.pred, self.batch, 64).values()))

    def test_median_matches_quantile_for_small_batches(self):
        degrees = torch.tensor([0., 12.34, 25.67, 90.12, 120.4, 180.])
        radians = torch.deg2rad(degrees)
        self.pred["normal"] = torch.stack((radians.sin(), torch.zeros_like(radians), -radians.cos())).view(1, 3, 1, -1)
        self.batch["normal"] = torch.tensor([0., 0., -1.]).view(1, 3, 1, 1).expand(1, 3, 1, 6)
        self.batch["mask"] = torch.ones(1, 1, 1, 6)
        self.batch["uv"] = torch.zeros(1, 2, 1, 6)
        self.pred["uv"] = self.batch["uv"].clone()
        self.pred["mask_logits"] = torch.ones(1, 1, 1, 6)
        angles = torch.rad2deg(torch.acos((self.pred["normal"] * self.batch["normal"]).sum(1).clamp(-1, 1)))
        metrics = m1_v1_metrics(self.pred, self.batch, 64)
        self.assertLessEqual(abs(metrics["normal_angle_median_deg"] - torch.quantile(angles, 0.5).item()), 0.05)
        self.assertAlmostEqual(metrics["normal_angle_mean_deg"], angles.mean().item(), places=4)

    def test_median_accumulates_over_twenty_million_angles(self):
        size = 1_000_000
        batch = {
            "normal": torch.tensor([0., 0., -1.]).view(1, 3, 1, 1).expand(1, 3, 1, size),
            "uv": torch.zeros(1, 2, 1, size),
            "mask": torch.ones(1, 1, 1, size),
        }
        pred = {
            "normal": torch.tensor([1., 0., 0.]).view(1, 3, 1, 1).expand(1, 3, 1, size),
            "uv": batch["uv"],
            "mask_logits": batch["mask"],
        }
        state = None
        for _ in range(21):
            state = m1_v1_accumulate(pred, batch, 64, state)
        self.assertEqual(state["count"], 21_000_000)
        self.assertEqual(state["angle_hist"].numel(), 3600)
        self.assertLessEqual(abs(m1_v1_finalize(state)["normal_angle_median_deg"] - 90.), 0.05)

    def test_nose_weight(self):
        self.batch["region"][:, :, :8] = 1
        self.pred["normal"][:, :, :, :8] = torch.tensor([1., 0., 0.]).view(1, 3, 1, 1)
        unweighted, _ = m1_v1_loss(self.pred, self.batch, None)
        weighted, parts = m1_v1_loss(self.pred, self.batch, 1)
        self.assertAlmostEqual(parts["normal"], 1.)
        self.assertGreater(weighted.item(), unweighted.item())

    def test_training_reduces_loss(self):
        model = M1UNet(base=4)
        rgb = torch.rand(2, 3, 64, 64)
        batch = {
            "normal": torch.tensor([0., 0., -1.]).view(1, 3, 1, 1).expand(2, 3, 64, 64),
            "uv": torch.full((2, 2, 64, 64), 0.5),
            "mask": torch.ones(2, 1, 64, 64),
            "region": torch.zeros(2, 64, 64, dtype=torch.long),
        }
        optimizer = torch.optim.Adam(model.parameters(), lr=0.01)
        losses = []
        for _ in range(30):
            optimizer.zero_grad()
            loss, _ = m1_v1_loss(model(rgb), batch, None)
            losses.append(loss.item())
            loss.backward()
            optimizer.step()
        self.assertLess(losses[-1], losses[0] * 0.5)


if __name__ == "__main__":
    unittest.main()
