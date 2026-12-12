"""Camera convention and phone ISP tests using only synthetic arrays."""

import unittest
from copy import deepcopy
from dataclasses import replace

import numpy as np

from ml.synth.camera import (
    apply_phone_isp,
    build_phone_camera,
    distort_image,
    project_points,
    world_to_camera,
)


def front_camera(width=160, height=120, focal_eq_mm=36.0, **kwargs):
    return build_phone_camera(
        [0, 0, 0.5], [0, 0, 0], [0, 1, 0], width, height, focal_eq_mm, **kwargs
    )


class PhoneCameraTests(unittest.TestCase):
    def test_look_at_is_proper_rotation_and_target_projects_to_center(self):
        eye = np.array([0.2, 0.1, 0.6])
        target = np.array([-0.01, 0.03, 0.0])
        for width, height in ((320, 240), (240, 320)):
            with self.subTest(size=(width, height)):
                cam = build_phone_camera(eye, target, [0, 1, 0], width, height, 24)
                np.testing.assert_allclose(
                    cam.rotation @ cam.rotation.T, np.eye(3), atol=1e-9, rtol=0
                )
                self.assertAlmostEqual(np.linalg.det(cam.rotation), 1.0, delta=1e-9)
                np.testing.assert_allclose(cam.translation, -cam.rotation @ eye, atol=1e-12)
                np.testing.assert_allclose(world_to_camera(cam, eye), 0, atol=1e-12)
                uv, depth, valid = project_points(cam, [target])
                self.assertTrue(valid[0])
                self.assertGreater(depth[0], 0)
                self.assertAlmostEqual(depth[0], np.linalg.norm(target - eye))
                np.testing.assert_allclose(uv[0], [width / 2, height / 2], atol=1e-9)
                self.assertEqual(cam.fx, 24 / 36 * max(width, height))
                self.assertEqual(cam.fy, cam.fx)

    def test_front_view_person_left_is_image_right(self):
        cam = front_camera()
        # ADR 0002: face points along world +Z, so its front camera sits at +Z
        # and looks along -Z. Rows right/down/forward are +X/-Y/-Z; det is +1.
        np.testing.assert_array_equal(cam.rotation, np.diag([1, -1, -1]))
        uv, _, valid = project_points(cam, [[0.05, 0, 0], [0, 0.05, 0]])
        self.assertTrue(valid.all())
        self.assertGreater(uv[0, 0], cam.cx)
        self.assertLess(uv[1, 1], cam.cy)

    def test_degenerate_look_at_matches_rust_fallbacks(self):
        for target, up in (([0, 1, 0], [0, 1, 0]), ([0, 0, 0], [0, 0, 0])):
            with self.subTest(target=target, up=up):
                cam = build_phone_camera([0, 0, 0], target, up, 16, 16, 36)
                np.testing.assert_allclose(
                    cam.rotation @ cam.rotation.T, np.eye(3), atol=1e-9, rtol=0
                )
                self.assertAlmostEqual(np.linalg.det(cam.rotation), 1, delta=1e-9)

    def test_projection_brown_formula_and_half_pixel_centers(self):
        cam = front_camera(k1=0.08, k2=0.02)
        uv, depth, valid = project_points(cam, [[0.1, -0.05, 0]])
        # In camera space x/z=0.2, y/z=0.1, hence r^2=0.05.
        radial = 1 + 0.08 * 0.05 + 0.02 * 0.05**2
        np.testing.assert_allclose(uv[0], [80 + 160 * 0.2 * radial, 60 + 160 * 0.1 * radial])
        np.testing.assert_array_equal(depth, [0.5])
        self.assertTrue(valid[0])
        cam = front_camera(width=161, height=121)
        uv, _, _ = project_points(cam, [0, 0, 0])
        np.testing.assert_array_equal(uv, [80.5, 60.5])

    def test_near_is_strict_and_validity_does_not_clip_to_image(self):
        cam = replace(front_camera(), rotation=np.eye(3), translation=np.zeros(3))
        pts = [[0, 0, z] for z in (-1, 0, 0.05, 0.051)] + [[100, 0, 1]]
        with np.errstate(all="raise"):
            uv, depth, valid = project_points(cam, pts)
        np.testing.assert_array_equal(valid, [False, False, False, True, True])
        np.testing.assert_array_equal(depth, [-1, 0, 0.05, 0.051, 1])
        self.assertTrue(np.isnan(uv[:3]).all())
        self.assertGreater(uv[-1, 0], cam.width)

    def test_point_transform_preserves_batch_shape_and_empty_arrays(self):
        cam = front_camera()
        points = np.arange(18, dtype=np.float64).reshape(2, 3, 3) / 100
        transformed = world_to_camera(cam, points)
        np.testing.assert_allclose(transformed, points * [1, -1, -1] + [0, 0, 0.5])
        uv, depth, valid = project_points(cam, np.empty((0, 3)))
        self.assertEqual(uv.shape, (0, 2))
        self.assertEqual(depth.shape, (0,))
        self.assertEqual(valid.shape, (0,))


class ImageDistortionTests(unittest.TestCase):
    def test_zero_distortion_is_exact_independent_copy(self):
        cam = front_camera(19, 17)
        for dtype in (np.float32, np.uint8, np.bool_):
            for channels in (None, 3):
                shape = (17, 19) if channels is None else (17, 19, channels)
                image = np.arange(np.prod(shape)).reshape(shape).astype(dtype)
                for nearest in (False, True):
                    with self.subTest(dtype=dtype, channels=channels, nearest=nearest):
                        result = distort_image(image, cam, nearest=nearest)
                        np.testing.assert_array_equal(result, image)
                        self.assertEqual(result.dtype, image.dtype)
                        self.assertFalse(np.shares_memory(result, image))

    def test_bright_pixel_warp_agrees_with_distorted_projection(self):
        # A short focal length makes the positive radial displacement > 1 px.
        for size in ((160, 120), (121, 161)):
            cam = front_camera(*size, focal_eq_mm=24, k1=0.08, k2=0.02)
            for row, col in ((20, 25), (int(size[1] * 0.8), int(size[0] * 0.8))):
                pixel = np.array([col + 0.5, row + 0.5])
                cam_point = np.array([
                    (pixel[0] - cam.cx) / cam.fx, (pixel[1] - cam.cy) / cam.fy, 1.0
                ])
                world_point = cam.rotation.T @ (cam_point - cam.translation)
                projected, _, valid = project_points(cam, world_point)
                self.assertTrue(valid)
                self.assertGreater(np.linalg.norm(projected - pixel), 1.0)
                for nearest in (False, True):
                    with self.subTest(size=size, pixel=(row, col), nearest=nearest):
                        image = np.zeros((cam.height, cam.width), dtype=np.float32)
                        image[row, col] = 1
                        warped = distort_image(image, cam, nearest=nearest)
                        self.assertGreater(warped.max(), 0)
                        out_row, out_col = np.unravel_index(np.argmax(warped), warped.shape)
                        np.testing.assert_allclose(
                            [out_col + 0.5, out_row + 0.5], projected, atol=1, rtol=0
                        )
                        self.assertEqual(image[row, col], 1)

    def test_bilinear_sampling_uses_pixel_centers_and_keeps_channels_separate(self):
        cam = front_camera(41, 31, focal_eq_mm=24, k1=0.08, k2=0.01)
        row, col = np.indices((31, 41), dtype=np.float32)
        image = np.stack((col, row, 2 * col + 3 * row), axis=-1)
        warped = distort_image(image, cam)
        # A sampled affine ramp directly reveals the inverse source coordinates.
        source_col, source_row = warped[5, 7, :2]
        source_world = cam.rotation.T @ (
            np.array([(source_col + 0.5 - cam.cx) / cam.fx,
                      (source_row + 0.5 - cam.cy) / cam.fy, 1]) - cam.translation
        )
        uv, _, _ = project_points(cam, source_world)
        np.testing.assert_allclose(uv, [7.5, 5.5], atol=1e-5)
        self.assertAlmostEqual(float(warped[5, 7, 2]), 2 * source_col + 3 * source_row, delta=1e-5)
        self.assertEqual(warped.dtype, np.float32)

    def test_negative_distortion_fills_outside_with_zero_and_preserves_labels(self):
        cam = front_camera(41, 31, focal_eq_mm=24, k1=-0.08)
        image = np.full((31, 41), 7, dtype=np.uint8)
        warped = distort_image(image, cam, nearest=True)
        self.assertEqual(warped[0, 0], 0)
        self.assertEqual(warped[15, 20], 7)
        self.assertEqual(set(np.unique(warped)), {0, 7})
        mask = distort_image(image.astype(bool), cam, nearest=True)
        self.assertEqual(mask.dtype, np.bool_)
        np.testing.assert_array_equal(mask, warped != 0)


class PhoneISPTests(unittest.TestCase):
    def test_same_rng_state_gives_byte_identical_rgb_without_mutating_input(self):
        image = np.linspace(0, 0.8, 19 * 23 * 3, dtype=np.float32).reshape(19, 23, 3)
        original = image.copy()
        rng = np.random.default_rng(917)
        rng.normal(size=17)  # Test a saved state, rather than just a fresh seed.
        state = deepcopy(rng.bit_generator.state)
        first = apply_phone_isp(image, rng, (1.2, 1, 0.8), 0.7, 0.02, 91)
        rng.bit_generator.state = state
        second = apply_phone_isp(image, rng, (1.2, 1, 0.8), 0.7, 0.02, 91)
        self.assertEqual(first.shape, image.shape)
        self.assertEqual(first.dtype, np.uint8)
        self.assertEqual(first.tobytes(), second.tobytes())
        np.testing.assert_array_equal(image, original)
        other = apply_phone_isp(image, np.random.default_rng(918), (1.2, 1, 0.8), 0.7, 0.02, 91)
        self.assertNotEqual(first.tobytes(), other.tobytes())

    def test_white_balance_precedes_srgb_and_blur_does_not_mix_channels(self):
        image = np.full((16, 16, 3), 0.1)
        result = apply_phone_isp(image, np.random.default_rng(1), (0.02, 1, 2), 1, 0, 100)
        # sRGB(0.002, 0.1, 0.2), including the linear toe; allow JPEG rounding.
        np.testing.assert_allclose(result[8, 8], [7, 89, 124], atol=2, rtol=0)

    def test_blur_spreads_signal_spatially(self):
        image = np.zeros((33, 33, 3))
        image[16, 16] = 1
        plain = apply_phone_isp(image, np.random.default_rng(1), (1, 1, 1), 0, 0, 100)
        blurred = apply_phone_isp(image, np.random.default_rng(1), (1, 1, 1), 1, 0, 100)
        self.assertLess(blurred[16, 16, 0], plain[16, 16, 0])
        self.assertGreater(blurred[16, 17, 0], plain[16, 17, 0])

    def test_signal_dependent_noise_leaves_black_black(self):
        result = apply_phone_isp(
            np.zeros((9, 11, 3)), np.random.default_rng(3), (1, 1, 1), 0, 0.02, 90
        )
        np.testing.assert_array_equal(result, np.zeros((9, 11, 3), dtype=np.uint8))


if __name__ == "__main__":
    unittest.main()
