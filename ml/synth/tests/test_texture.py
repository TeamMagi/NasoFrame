import unittest

import numpy as np

from ml.synth.texture import (
    ProceduralTexture,
    generate_skin_texture,
    sample_texture_bilinear,
)


class GenerateSkinTextureTests(unittest.TestCase):
    def test_shape_dtype_finite_and_ranges(self):
        texture = generate_skin_texture(
            np.random.default_rng(12),
            tex_size=64,
            params={"melanin": 0.4, "hemoglobin": 0.5, "pore_amp": 0.8, "freckle_density": 0.2},
        )
        self.assertEqual(texture.albedo_linear.shape, (64, 64, 3))
        self.assertEqual(texture.albedo_linear.dtype, np.float32)
        self.assertEqual(texture.roughness.shape, (64, 64))
        self.assertEqual(texture.roughness.dtype, np.float32)
        self.assertTrue(np.isfinite(texture.albedo_linear).all())
        self.assertTrue(np.isfinite(texture.roughness).all())
        self.assertGreaterEqual(float(texture.albedo_linear.min()), 0.0)
        self.assertLessEqual(float(texture.albedo_linear.max()), 1.0)
        self.assertGreaterEqual(float(texture.roughness.min()), 0.25)
        self.assertLessEqual(float(texture.roughness.max()), 0.85)

    def test_same_seed_is_byte_identical(self):
        params = {"melanin": 0.31, "hemoglobin": 0.62, "pore_amp": 0.4, "freckle_density": 0.12}
        first = generate_skin_texture(np.random.default_rng(123), 48, params)
        second = generate_skin_texture(np.random.default_rng(123), 48, params)
        self.assertEqual(first.albedo_linear.tobytes(), second.albedo_linear.tobytes())
        self.assertEqual(first.roughness.tobytes(), second.roughness.tobytes())

    def test_default_params_are_seeded(self):
        first = generate_skin_texture(np.random.default_rng(5), 24)
        second = generate_skin_texture(np.random.default_rng(5), 24)
        np.testing.assert_array_equal(first.albedo_linear, second.albedo_linear)
        np.testing.assert_array_equal(first.roughness, second.roughness)

    def test_more_melanin_is_darker(self):
        common = {"hemoglobin": 0.4, "pore_amp": 0.0, "freckle_density": 0.0}
        light = generate_skin_texture(np.random.default_rng(8), 64, {**common, "melanin": 0.1})
        dark = generate_skin_texture(np.random.default_rng(8), 64, {**common, "melanin": 0.9})
        self.assertLess(float(dark.albedo_linear.mean()), float(light.albedo_linear.mean()) - 0.2)

    def test_nan_params_are_rejected(self):
        with self.assertRaises(ValueError):
            generate_skin_texture(np.random.default_rng(1), 8, {"melanin": float("nan")})


class SampleTextureTests(unittest.TestCase):
    def setUp(self):
        albedo = np.array(
            [
                [[0.1, 0.2, 0.3], [0.4, 0.5, 0.6]],
                [[0.7, 0.8, 0.9], [1.0, 0.9, 0.8]],
            ],
            dtype=np.float32,
        )
        roughness = np.array([[0.25, 0.35], [0.75, 0.85]], dtype=np.float32)
        self.texture = ProceduralTexture(albedo, roughness)

    def test_corner_uvs_return_exact_corner_pixels(self):
        uv = np.array([[0, 0], [1, 1], [0, 1]], dtype=np.float32)
        albedo, roughness = sample_texture_bilinear(self.texture, uv)
        np.testing.assert_array_equal(albedo, self.texture.albedo_linear[[0, 1, 1], [0, 1, 0]])
        np.testing.assert_array_equal(roughness, self.texture.roughness[[0, 1, 1], [0, 1, 0]])

    def test_midpoint_is_average_and_edges_clamp(self):
        albedo, roughness = sample_texture_bilinear(
            self.texture, np.array([[0.5, 0], [-2, 0], [1, 4]], dtype=np.float32)
        )
        np.testing.assert_allclose(albedo[0], (self.texture.albedo_linear[0, 0] + self.texture.albedo_linear[0, 1]) / 2)
        self.assertAlmostEqual(float(roughness[0]), 0.3, places=6)
        np.testing.assert_array_equal(albedo[1], self.texture.albedo_linear[0, 0])
        np.testing.assert_array_equal(albedo[2], self.texture.albedo_linear[1, 1])
        self.assertEqual(roughness.dtype, np.float32)


if __name__ == "__main__":
    unittest.main()
