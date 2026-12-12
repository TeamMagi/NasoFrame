import unittest
from dataclasses import fields
from types import SimpleNamespace

import numpy as np

from ml.synth.sampling import SampleParams, sample_generator, sample_params


class SamplingTests(unittest.TestCase):
    config = SimpleNamespace(val_modulus=5)

    def sample(self, index, joints=5, seed=42):
        return sample_params(sample_generator(seed, index), index, 20, 12, joints, self.config)

    def test_deterministic_all_fields_and_independent_index(self):
        first, second = self.sample(17), self.sample(17)
        for field in fields(SampleParams):
            a, b = getattr(first, field.name), getattr(second, field.name)
            with self.subTest(field=field.name):
                if isinstance(a, np.ndarray):
                    self.assertTrue(np.array_equal(a, b))
                else:
                    self.assertEqual(a, b)
        self.assertFalse(np.array_equal(first.shape, self.sample(18).shape))
        self.assertFalse(np.array_equal(first.shape, self.sample(17, seed=43).shape))

    def test_ranges_and_split(self):
        validation = 0
        for index in range(1000):
            p = self.sample(index)
            validation += p.split == "validation"
            self.assertEqual(p.sample_id, f"synthetic-{index:05d}")
            self.assertEqual(p.split, "validation" if index % 5 == 0 else "train")
            self.assertEqual(p.shape.dtype, np.float32)
            self.assertEqual(p.expression.dtype, np.float32)
            self.assertEqual(p.pose.dtype, np.float32)
            self.assertEqual(p.translation.dtype, np.float32)
            self.assertTrue(np.all(np.abs(p.shape) <= 3))
            self.assertTrue(np.all(np.abs(p.expression) <= 2))
            self.assertTrue(np.all(np.abs(p.pose[0]) <= 0.150001))
            self.assertTrue(np.all(np.abs(p.pose[1]) <= 0.300001))
            self.assertTrue(0 <= p.pose[2, 0] <= 0.25)
            np.testing.assert_array_equal(p.pose[2, 1:], 0)
            self.assertTrue(np.all(np.abs(p.pose[3:5]) <= 0.100001))
            self.assertTrue(np.all(np.isfinite(p.translation)))
            self.assertEqual(p.target_world.dtype, np.float64)
            self.assertEqual(p.eye_world.dtype, np.float64)
            self.assertTrue(np.all(np.abs(p.target_world - [0, 0.02, 0.02]) <= 0.01))
            delta = p.eye_world - p.target_world
            distance = np.linalg.norm(delta)
            self.assertTrue(0.35 <= distance <= 0.75)
            self.assertGreater(delta[2], 0)
            self.assertLessEqual(abs(np.arctan2(delta[0], delta[2])), np.pi / 3)
            self.assertLessEqual(abs(np.arcsin(delta[1] / distance)), np.deg2rad(25))
            np.testing.assert_array_equal(p.up_world, [0, 1, 0])
            for value, low, high in (
                (p.focal_eq_mm, 24, 77), (p.distortion_k1_k2[0], -0.08, 0.08),
                (p.distortion_k1_k2[1], -0.02, 0.02),
                (p.sensor_noise_sigma, 0.002, 0.02), (p.blur_sigma_px, 0, 1.2),
                (p.jpeg_quality, 75, 98),
                (p.skin_tone_params["melanin"], 0.05, 0.9),
                (p.skin_tone_params["hemoglobin"], 0.2, 0.8),
                (p.skin_tone_params["pore_amp"], 0, 1),
                (p.skin_tone_params["freckle_density"], 0, 0.3),
                (p.nose_params["projection_m"], -0.004, 0.004),
                (p.nose_params["width_scale"], 0.9, 1.1),
                (p.sh_seed, 0, 2**64 - 1),
            ):
                self.assertTrue(low <= value <= high, (index, value, low, high))
            self.assertEqual(p.wb_gains_rgb[1], 1.0)
            self.assertTrue(all(0.85 <= x <= 1.15 for x in p.wb_gains_rgb))
        self.assertEqual(validation, 200)

    def test_joint_counts(self):
        for joints in range(1, 6):
            with self.subTest(joints=joints):
                p = self.sample(0, joints)
                self.assertEqual(p.shape.shape, (20,))
                self.assertEqual(p.expression.shape, (12,))
                self.assertEqual(p.pose.shape, (joints, 3))
                self.assertEqual(p.translation.shape, (3,))


if __name__ == "__main__":
    unittest.main()
