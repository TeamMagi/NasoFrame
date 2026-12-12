import unittest
from unittest.mock import patch

import torch

from ml.train.m6_core import (
    M6Inference,
    M6Net,
    camera_angles,
    derive_m6_labels,
    m6_loss,
    m6_metrics,
    pose_class,
    quality_class,
)


class M6LabelTests(unittest.TestCase):
    def test_pose_angle_boundaries_and_basal_priority(self):
        self.assertEqual(pose_class(14.9, 0), 1)
        self.assertEqual(pose_class(15, 0), 2)
        self.assertEqual(pose_class(45, 0), 2)
        self.assertEqual(pose_class(45.1, 0), 4)
        self.assertEqual(pose_class(-14.9, 0), 1)
        self.assertEqual(pose_class(-15, 0), 3)
        self.assertEqual(pose_class(-45, 0), 3)
        self.assertEqual(pose_class(-45.1, 0), 5)
        self.assertEqual(pose_class(90, -18), 0)
        self.assertEqual(pose_class(90, -17.99), 4)

    def test_camera_sign_and_sample_label_derivation(self):
        yaw, pitch = camera_angles((1, 1, 1), (0, 0, 0))
        self.assertGreater(yaw, 0)
        self.assertGreater(pitch, 0)
        sample = {"camera": {"eye_world": (1, 0, 2), "target_world": (0, 0, 0)}}
        self.assertEqual(derive_m6_labels(sample, {}), (2, 0))
        self.assertEqual(derive_m6_labels(sample, {"mirrored": True}), (3, 0))

    def test_mirror_swaps_profile_and_three_quarter_labels(self):
        sample = {"params": {"eye_world": (2, 0, 1), "target_world": (0, 0, 0)}}
        self.assertEqual(derive_m6_labels(sample, {})[0], 4)
        self.assertEqual(derive_m6_labels(sample, {"mirrored": True})[0], 5)

    def test_quality_thresholds(self):
        self.assertEqual(quality_class(1.49, 1.0, 0.149, 0.21), 0)
        self.assertEqual(quality_class(1.5, 1.0, 0.0, 0.5), 1)
        self.assertEqual(quality_class(0, 1.6, 0.0, 0.5), 2)
        self.assertEqual(quality_class(0, 1.0, 0.15, 0.5), 2)
        self.assertEqual(quality_class(0, 0.45, 0.0, 0.5), 3)
        self.assertEqual(quality_class(0, 1.0, 0.0, 0.20), 3)

    def test_derive_quality_uses_total_blur_and_aug_measurements(self):
        sample = {
            "eye_world": (0, 0, 1),
            "target_world": (0, 0, 0),
            "params": {"blur_sigma_px": 1.0},
        }
        self.assertEqual(derive_m6_labels(sample, {"blur_sigma_px": 1.2}), (1, 1))
        self.assertEqual(
            derive_m6_labels(sample, {"exposure_gain": 1.6})[1], 2
        )


class M6ModelTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(2)

    def test_network_and_inference_output_shapes(self):
        model = M6Net().eval()
        inputs = torch.rand(2, 3, 128, 128)
        pose_logits, quality_logits = model(inputs)
        self.assertEqual(pose_logits.shape, (2, 6))
        self.assertEqual(quality_logits.shape, (2, 4))
        pose_probs, quality_probs = M6Inference(model)(inputs)
        self.assertEqual(pose_probs.shape, (2, 6))
        self.assertEqual(quality_probs.shape, (2, 4))
        torch.testing.assert_close(pose_probs.sum(1), torch.ones(2))
        torch.testing.assert_close(quality_probs.sum(1), torch.ones(2))

    def test_spatial_pose_features_receptive_field_and_parameter_budget(self):
        model = M6Net().eval()
        self.assertEqual(model.arch, "m6_net_v2")
        self.assertLessEqual(sum(p.numel() for p in model.parameters()), 1_000_000)
        receptive_field, jump = 1, 1
        for layer in model.features:
            if isinstance(layer, torch.nn.Conv2d):
                receptive_field += (layer.kernel_size[0] - 1) * jump
                jump *= layer.stride[0]
        self.assertGreaterEqual(receptive_field, 128)
        features = model.features(torch.rand(2, 3, 128, 128))
        self.assertEqual(features.shape, (2, 128, 4, 4))
        # Equal channel means but different locations must reach different pose inputs.
        shifted = features.roll(1, dims=3)
        torch.testing.assert_close(model.pool(features), model.pool(shifted))
        self.assertFalse(torch.equal(model.pose_pool(features), model.pose_pool(shifted)))
        self.assertEqual(model.pose_pool(features).flatten(1).shape[1], model.pose_head.in_features)

    def test_native_grid_backward_does_not_use_adaptive_pose_pool(self):
        model = M6Net()
        with patch.object(model.pose_pool, "forward", side_effect=AssertionError("unneeded pool")):
            pose, quality = model(torch.rand(2, 3, 128, 128))
            m6_loss(pose, quality, torch.tensor([1, 2]), torch.tensor([0, 1])).backward()
        self.assertTrue(torch.isfinite(model.pose_head.weight.grad).all())

    def test_loss_is_finite_and_metrics_cover_all_samples(self):
        torch.manual_seed(4)
        loss = m6_loss(torch.randn(3, 6), torch.randn(3, 4), torch.tensor([0, 1, 2]), torch.tensor([0, 1, 3]))
        self.assertTrue(torch.isfinite(loss))
        metrics = m6_metrics([0, 1, 2], [0, 1, 2], [0, 2, 3], [0, 2, 3])
        self.assertEqual(sum(map(sum, metrics["pose_confusion_matrix"])), 3)
        self.assertEqual(sum(map(sum, metrics["quality_confusion_matrix"])), 3)
        self.assertEqual(metrics["pose_macro_f1"], 1.0)
        self.assertEqual(metrics["quality_macro_f1"], 1.0)


if __name__ == "__main__":
    unittest.main()
