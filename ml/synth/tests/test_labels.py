"""Synthetic rendering contracts, visibility and single JPEG encoding."""

import json
import unittest
from dataclasses import replace
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import numpy as np
from PIL import Image

from ml.facemodel.nfm import read_nfm
from ml.synth.camera import (
    apply_phone_isp,
    build_phone_camera,
    distort_image,
    project_points,
)
from ml.synth.labels import apply_phone_isp_with_jpeg, render_and_label
from ml.synth.lighting import EnvLighting
from ml.synth.model import EvaluatedMesh, evaluate_mesh, load_face_asset
from ml.synth.raster import rasterize_mesh
from ml.synth.sampling import sample_generator, sample_params
from ml.synth.tests.test_model import FIXTURE, make_topology
from ml.synth.texture import generate_skin_texture


class LabelTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(prefix="synth-labels-")
        self.addCleanup(temporary.cleanup)
        topology = Path(temporary.name) / "topology.json"
        topology.write_text(
            json.dumps(make_topology(read_nfm(FIXTURE))), encoding="utf-8"
        )
        self.asset = load_face_asset(FIXTURE, topology)
        self.mesh = evaluate_mesh(self.asset)
        center = (self.mesh.vertices_world.min(0) + self.mesh.vertices_world.max(0)) / 2
        self.cam = build_phone_camera(
            center + [0, 0, 0.5], center, [0, 1, 0], 64, 64, 48, -0.08, 0.02
        )
        config = type("Config", (), {"val_modulus": 5})()
        self.params = sample_params(sample_generator(42, 0), 0, 10, 5, 5, config)
        self.texture = generate_skin_texture(sample_generator(1, 0), 32)
        sh = np.zeros((9, 3), dtype=np.float32)
        sh[0] = 3.0
        sh[2] = 0.8
        self.lighting = EnvLighting(sh, "procedural-sh")

    def render(self, mesh=None, cam=None, params=None):
        return render_and_label(
            self.mesh if mesh is None else mesh,
            self.cam if cam is None else cam,
            self.texture,
            self.lighting,
            self.params if params is None else params,
            sample_generator(42, 1),
        )

    def test_dense_labels_are_aligned_unit_and_zero_in_background(self):
        rendered = self.render()
        self.assertEqual(rendered.rgb_u8.shape, (64, 64, 3))
        self.assertEqual(rendered.rgb_u8.dtype, np.uint8)
        self.assertEqual(rendered.mask.dtype, np.uint8)
        self.assertEqual(set(np.unique(rendered.mask)), {0, 1})
        foreground = rendered.mask.astype(bool)
        for name in ("cam_normal", "uv", "depth"):
            array = getattr(rendered, name)
            self.assertEqual(array.dtype, np.float32)
            self.assertTrue(np.isfinite(array).all())
            self.assertTrue((array[~foreground] == 0).all())
        np.testing.assert_allclose(
            np.linalg.norm(rendered.cam_normal[foreground], axis=-1), 1, atol=1e-6
        )
        self.assertTrue((rendered.cam_normal[..., 2][foreground] < 0).all())
        self.assertTrue(((rendered.uv >= 0) & (rendered.uv <= 1)).all())
        self.assertTrue((rendered.depth[foreground] > 0).all())
        buffers = rasterize_mesh(self.mesh, self.cam)
        np.testing.assert_array_equal(
            rendered.mask,
            distort_image(buffers.mask.astype(np.uint8), self.cam, nearest=True),
        )
        np.testing.assert_array_equal(
            rendered.region_seg,
            distort_image(buffers.region_id, self.cam, nearest=True),
        )
        coverage = distort_image(buffers.mask.astype(np.float32), self.cam)
        expected_uv = distort_image(buffers.uv, self.cam) / np.maximum(
            coverage[..., None], 1e-12
        )
        np.testing.assert_allclose(
            rendered.uv[foreground], expected_uv[foreground], atol=1e-6
        )
        self.assertEqual(
            rendered.landmark_names, tuple(sorted(self.asset.reference_vertices))
        )
        self.assertTrue(rendered.landmarks_visible.any())
        for xy, visible in zip(rendered.landmarks_2d, rendered.landmarks_visible):
            if visible:
                x, y = np.floor(xy).astype(int)
                self.assertEqual(rendered.mask[y, x], 1)
        with Image.open(BytesIO(rendered.jpeg_bytes)) as image:
            np.testing.assert_array_equal(
                np.asarray(image.convert("RGB")), rendered.rgb_u8
            )

    def test_visibility_uses_distorted_projection_and_two_mm_z_buffer(self):
        # A front-facing square, with references at/before/behind its surface.
        vertices = np.array(
            [[-0.1, -0.1, 0], [0.1, -0.1, 0], [0.1, 0.1, 0], [-0.1, 0.1, 0]]
        )
        refs = {
            "surface": np.array([0.0, 0.0, 0.0]),
            "tolerance": np.array([0.0, 0.0, -0.001]),
            "occluded": np.array([0.0, 0.0, -0.004]),
            "outside": np.array([2.0, 0.0, 0.0]),
            "behind_camera": np.array([0.0, 0.0, 1.0]),
        }
        mesh = EvaluatedMesh(
            vertices,
            np.tile([0.0, 0.0, 1.0], (4, 1)),
            np.array([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
            np.array([[0, 1, 2], [0, 2, 3]]),
            np.ones(4, dtype=np.uint8),
            refs,
            np.empty((0, 3)),
        )
        cam = build_phone_camera(
            [0, 0, 0.5], [0, 0, 0], [0, 1, 0], 64, 64, 48, 0.08, -0.01
        )
        rendered = self.render(mesh, cam)
        visibility = dict(zip(rendered.landmark_names, rendered.landmarks_visible))
        self.assertEqual(
            visibility,
            {
                "surface": True,
                "tolerance": True,
                "occluded": False,
                "outside": False,
                "behind_camera": False,
            },
        )
        expected, _, _ = project_points(
            cam, np.array([refs[n] for n in rendered.landmark_names])
        )
        np.testing.assert_allclose(rendered.landmarks_2d, expected, atol=1e-5)

    def test_isp_adapter_matches_original_pixels_and_random_stream(self):
        rgb = np.random.default_rng(7).uniform(-0.1, 1.2, (24, 32, 3))
        for blur, noise, quality in ((0.0, 0.0, 75), (0.7, 0.013, 91), (1.2, 0.02, 98)):
            first, second = sample_generator(8, 0), sample_generator(8, 0)
            options = ((0.9, 1.0, 1.1), blur, noise, quality)
            expected = apply_phone_isp(rgb, first, *options)
            actual, payload = apply_phone_isp_with_jpeg(rgb, second, *options)
            np.testing.assert_array_equal(actual, expected)
            self.assertEqual(first.bit_generator.state, second.bit_generator.state)
            self.assertTrue(payload.startswith(b"\xff\xd8"))

    def test_render_is_deterministic_and_roughness_changes_specular(self):
        first, second = self.render(), self.render()
        self.assertEqual(first.jpeg_bytes, second.jpeg_bytes)
        params = replace(self.params, sensor_noise_sigma=0.0, blur_sigma_px=0.0)
        with patch.object(
            self, "texture", replace(self.texture, roughness=np.full((32, 32), 0.25))
        ):
            smooth = self.render(params=params)
        with patch.object(
            self, "texture", replace(self.texture, roughness=np.full((32, 32), 0.85))
        ):
            rough = self.render(params=params)
        self.assertFalse(np.array_equal(smooth.rgb_u8, rough.rgb_u8))


if __name__ == "__main__":
    unittest.main()
