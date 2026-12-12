"""V2 supervision, scene materials and augmentations on synthetic-only assets."""

import json
import unittest
from dataclasses import fields, replace
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np
from PIL import Image

from ml.facemodel.nfm import read_nfm
from ml.synth.accessories import assemble_scene
from ml.synth.camera import build_phone_camera, distort_image, project_points
from ml.synth.labels import RenderedSample, RenderedSampleV2, render_and_label_v2
from ml.synth.lighting import EnvLighting, sample_lighting_rig, shade_surface
from ml.synth.model import evaluate_mesh, load_face_asset
from ml.synth.raster import rasterize_scene, shadow_visibility
from ml.synth.sampling import sample_generator, sample_params_v2
from ml.synth.scene import SEG_CLASSES
from ml.synth.tests.test_model import FIXTURE, make_topology
from ml.synth.tests.test_raster import camera
from ml.synth.tests.test_raster_scene import plane
from ml.synth.texture import generate_hair_texture, generate_skin_texture


class LabelsV2Tests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(prefix="synth-labels-v2-")
        self.addCleanup(temporary.cleanup)
        nfm = read_nfm(FIXTURE)
        topology = make_topology(nfm)
        vertices = nfm.arrays["v_template"]
        # Give tiny42 anatomical eyes and scalp so real assembly exercises
        # accessories in front of the face rather than at the sphere's poles.
        topology["regions"]["scalp"] = np.flatnonzero(vertices[:, 1] >= 0.075).tolist()
        topology["regions"]["face"] = np.flatnonzero(vertices[:, 1] < 0.075).tolist()
        for name, x in (("left_eye", 0.045), ("right_eye", -0.045)):
            index = int(np.argmin(np.linalg.norm(vertices - [x, 0.028, 0.07], axis=1)))
            topology["regions"][name] = [index]
            topology["reference_vertices"][name] = index
        path = Path(temporary.name) / "topology.json"
        path.write_text(json.dumps(topology), encoding="utf-8")
        self.asset = load_face_asset(FIXTURE, path)
        self.mesh = evaluate_mesh(self.asset)
        center = (self.mesh.vertices_world.min(0) + self.mesh.vertices_world.max(0)) / 2
        self.cam = build_phone_camera(
            center + [0, 0, 0.5], center, [0, 1, 0], 64, 64, 48, -0.08, 0.02
        )
        sampled = sample_params_v2(
            sample_generator(42, 0), 0, 10, 5, 5, SimpleNamespace(val_modulus=5)
        )
        self.params = replace(
            sampled,
            hair_params={**sampled.hair_params, "enabled": 0.0},
            glasses_params={**sampled.glasses_params, "enabled": 0.0},
            hat_params={**sampled.hat_params, "enabled": 0.0},
            clothing_enabled=False,
            brow_params={"thickness": 0.025, "arch": 0.025, "density": 0.8},
            aug_params={"bg_style": 2.0, "exposure": 0.0, "gamma_jitter": 0.0,
                        "motion_px": 0.0, "motion_rad": 0.0, "occluder_prob": 0.0},
        )
        self.skin = generate_skin_texture(sample_generator(1, 0), 32)
        self.hair = generate_hair_texture(sample_generator(2, 0), 32)
        sh = np.zeros((9, 3), dtype=np.float32)
        sh[0], sh[2] = 0.8, 0.2
        self.rig = sample_lighting_rig(
            sample_generator(3, 0), -self.cam.translation @ self.cam.rotation,
            self.cam.rotation[2], EnvLighting(sh, "test-sh"),
            {"n_lights": 2, "flash_enabled": False},
        )

    def scene(self, params=None):
        return assemble_scene(
            self.asset, self.mesh, sample_generator(4, 0),
            self.params if params is None else params,
        )

    def render(self, scene=None, cam=None, params=None, **kwargs):
        params = self.params if params is None else params
        kwargs.setdefault("region_names", self.asset.region_names)
        kwargs.setdefault("ref_points_world", self.mesh.ref_points_world)
        return render_and_label_v2(
            self.scene(params) if scene is None else scene,
            self.cam if cam is None else cam, self.skin, self.hair, self.rig,
            params, sample_generator(42, 1), **kwargs,
        )

    def assert_dense_contract(self, rendered):
        self.assertIsInstance(rendered, RenderedSampleV2)
        self.assertIsInstance(rendered, RenderedSample)
        self.assertEqual(rendered.rgb_u8.shape, (64, 64, 3))
        self.assertEqual(rendered.rgb_u8.dtype, np.uint8)
        foreground = rendered.mask.astype(bool)
        self.assertTrue(foreground.any())
        for name in ("mask", "region_seg", "seg", "occlusion"):
            self.assertEqual(getattr(rendered, name).dtype, np.uint8)
        self.assertTrue(np.isin(rendered.mask, [0, 1]).all())
        self.assertTrue(np.isin(rendered.occlusion, [0, 1]).all())
        self.assertTrue(np.isin(rendered.seg, np.arange(len(SEG_CLASSES))).all())
        for name in ("cam_normal", "uv", "depth"):
            array = getattr(rendered, name)
            self.assertEqual(array.dtype, np.float32)
            self.assertTrue(np.isfinite(array).all())
            np.testing.assert_array_equal(array[~foreground], 0)
        np.testing.assert_array_equal(rendered.region_seg[~foreground], 0)
        np.testing.assert_allclose(
            np.linalg.norm(rendered.cam_normal[foreground], axis=-1),
            1, atol=1e-4, rtol=0,
        )
        self.assertGreater(np.mean(rendered.cam_normal[foreground, 2] < 0), 0.5)
        self.assertTrue(((rendered.uv >= 0) & (rendered.uv <= 1)).all())
        self.assertTrue((rendered.depth[foreground] > 0).all())
        np.testing.assert_array_equal(rendered.mask[rendered.occlusion == 1], 0)

    def test_tiny42_dense_labels_and_jpeg_payload(self):
        rendered = self.render()
        self.assert_dense_contract(rendered)
        buffers = rasterize_scene(self.scene(), self.cam, region_names=self.asset.region_names)
        np.testing.assert_array_equal(
            rendered.mask, distort_image(buffers.mask.astype(np.uint8), self.cam, nearest=True)
        )
        np.testing.assert_array_equal(rendered.occlusion, 0)
        self.assertTrue(rendered.landmarks_visible.any())
        with Image.open(BytesIO(rendered.jpeg_bytes)) as image:
            np.testing.assert_array_equal(np.asarray(image.convert("RGB")), rendered.rgb_u8)

    def test_opaque_accessory_hides_labels_and_warps_occlusion(self):
        cam = replace(camera(), k1=0.2, k2=-0.03)
        face = plane(cam)
        clothing = plane(cam, 0.3, (24, 24, 40, 40), name="clothing",
                         is_face=False, seg_id=9)
        rendered = self.render([face, clothing], cam, ref_points_world={})
        self.assert_dense_contract(rendered)
        covered = distort_image(
            rasterize_scene([clothing], cam).mesh_index >= 0, cam, nearest=True
        )
        self.assertTrue(covered.any())
        np.testing.assert_array_equal(rendered.occlusion[covered], 1)
        np.testing.assert_array_equal(rendered.seg[covered], 9)
        for name in ("mask", "cam_normal", "uv", "depth", "region_seg"):
            np.testing.assert_array_equal(getattr(rendered, name)[covered], 0)

    def test_two_dimensional_occluder_clears_labels_only_on_face_coverage(self):
        scene = self.scene()
        buffers = rasterize_scene(scene, self.cam, region_names=self.asset.region_names)
        occluder = np.zeros((64, 64), dtype=bool)
        occluder[20:44, :36] = True

        def overlay(rng, rgb):
            result = rgb.copy()
            result[occluder] = [0.2, 0.3, 0.4]
            return result, occluder

        params = replace(self.params, aug_params={**self.params.aug_params, "occluder_prob": 1})
        with patch("ml.synth.labels.apply_partial_occluder", side_effect=overlay) as apply:
            rendered = self.render(scene, params=params)
        apply.assert_called_once()
        self.assert_dense_contract(rendered)
        covered = distort_image(occluder, self.cam, nearest=True)
        raw = distort_image(buffers.face_raw_mask, self.cam, nearest=True)
        self.assertTrue((covered & raw).any())
        self.assertTrue((covered & ~raw).any())
        np.testing.assert_array_equal(rendered.seg[covered], 10)
        np.testing.assert_array_equal(rendered.mask[covered], 0)
        np.testing.assert_array_equal(rendered.occlusion, raw & ~rendered.mask.astype(bool))
        np.testing.assert_array_equal(rendered.occlusion[covered & ~raw], 0)
        for xy, visible in zip(rendered.landmarks_2d, rendered.landmarks_visible):
            if visible:
                x, y = np.floor(xy).astype(int)
                self.assertFalse(covered[y, x])

    def test_assembled_hair_and_glasses_have_segmentation(self):
        params = replace(
            self.params,
            hair_params={**self.params.hair_params, "enabled": 1.0, "density": 1.0},
            glasses_params={**self.params.glasses_params, "enabled": 1.0, "lens_alpha": 0.3},
        )
        rendered = self.render(params=params)
        self.assert_dense_contract(rendered)
        self.assertTrue((rendered.seg == 6).any())
        self.assertTrue((rendered.seg == 8).any())
        self.assertTrue(rendered.occlusion.any())

    def test_hair_alpha_cutout_does_not_hide_face(self):
        cam = camera()
        scene = [plane(cam), plane(cam, 0.3, (24, 24, 40, 40),
                                  name="hair", is_face=False, seg_id=6)]
        with patch.object(self, "hair", replace(self.hair, alpha=np.zeros((32, 32)))):
            cutout = self.render(scene, cam, ref_points_world={})
        with patch.object(self, "hair", replace(self.hair, alpha=np.ones((32, 32)))):
            solid = self.render(scene, cam, ref_points_world={})
        self.assertEqual(cutout.mask[32, 32], 1)
        self.assertEqual(cutout.occlusion[32, 32], 0)
        self.assertEqual(solid.mask[32, 32], 0)
        self.assertEqual(solid.seg[32, 32], 6)
        self.assertEqual(solid.occlusion[32, 32], 1)

    def test_lens_threshold_segmentation_and_tint(self):
        cam = camera()
        face = plane(cam)
        refs = {"center": np.array([0.0, 0.0, 0.5])}
        for alpha, visible in ((0.3, True), (0.5, True), (0.65, False)):
            with self.subTest(alpha=alpha):
                lens = plane(cam, 0.3, (24, 24, 40, 40), name="glasses_lens",
                             is_face=False, seg_id=8, alpha=alpha,
                             albedo_rgb=(0.1, 0.3, 0.5))
                rendered = self.render([face, lens], cam, ref_points_world=refs,
                                       eyebrow_mask=np.ones((32, 32), dtype=bool))
                self.assert_dense_contract(rendered)
                self.assertEqual(rendered.seg[32, 32], 8)
                self.assertEqual(bool(rendered.mask[32, 32]), visible)
                self.assertEqual(bool(rendered.occlusion[32, 32]), not visible)
                self.assertEqual(bool(rendered.landmarks_visible[0]), visible)
                red = replace(lens, albedo_rgb=(0.8, 0.1, 0.1))
                changed = self.render([face, red], cam, ref_points_world=refs,
                                      eyebrow_mask=np.ones((32, 32), dtype=bool))
                self.assertFalse(np.array_equal(rendered.rgb_u8, changed.rgb_u8))
                np.testing.assert_array_equal(rendered.mask, changed.mask)

    def test_topology_segmentation_ears_and_brows(self):
        cam = camera()
        face = plane(cam)
        names = ("nose", "lips", "left_eye", "right_eye", "left_ear", "right_ear", "face")
        empty_brows = np.zeros((32, 32), dtype=bool)
        for index, expected in enumerate((2, 3, 4, 4, 7, 7, 1), start=1):
            with self.subTest(region=names[index - 1]):
                mesh = replace(face, region_ids=np.full(4, index, dtype=np.uint8))
                rendered = self.render([mesh], cam, region_names=names,
                                       eyebrow_mask=empty_brows, ref_points_world={})
                np.testing.assert_array_equal(rendered.seg[rendered.mask == 1], expected)
        uv_brows = empty_brows.copy()
        uv_brows[:, :16] = True
        with_brows = self.render([face], cam, eyebrow_mask=uv_brows, ref_points_world={})
        no_brows = self.render([face], cam, eyebrow_mask=empty_brows, ref_points_world={})
        self.assertEqual(with_brows.seg[32, 24], 5)
        self.assertEqual(with_brows.seg[32, 40], 1)
        self.assertFalse(np.array_equal(with_brows.rgb_u8, no_brows.rgb_u8))

    def test_landmarks_use_v1_tolerance_scene_and_2d_occlusion(self):
        cam = replace(camera(), k1=0.12, k2=-0.02)
        refs = {"surface": [0, 0, 0.5], "tolerance": [0, 0, 0.501],
                "behind": [0, 0, 0.504], "outside": [2, 0, 0.5],
                "behind_camera": [0, 0, -1]}
        face = plane(cam)
        rendered = self.render([face], cam, ref_points_world=refs)
        visibility = dict(zip(rendered.landmark_names, rendered.landmarks_visible))
        self.assertEqual(visibility, {"surface": True, "tolerance": True, "behind": False,
                                      "outside": False, "behind_camera": False})
        expected, _, _ = project_points(cam, np.array([refs[n] for n in rendered.landmark_names]))
        np.testing.assert_allclose(rendered.landmarks_2d, expected, atol=1e-5)
        cover = plane(cam, 0.3, (24, 24, 40, 40), name="hair", is_face=False, seg_id=6)
        opaque_hair = replace(self.hair, alpha=np.ones((32, 32)))
        with patch.object(self, "hair", opaque_hair):
            hidden = self.render([face, cover], cam, ref_points_world=refs)
        self.assertFalse(hidden.landmarks_visible.any())

        def overlay(rng, rgb):
            occluder = np.zeros((64, 64), dtype=bool)
            occluder[24:40, 24:40] = True
            return rgb.copy(), occluder

        params = replace(self.params, aug_params={**self.params.aug_params, "occluder_prob": 1})
        with patch("ml.synth.labels.apply_partial_occluder", side_effect=overlay):
            hidden_2d = self.render([face], cam, params, ref_points_world=refs)
        self.assertFalse(hidden_2d.landmarks_visible.any())
        empty = self.render([face], cam, ref_points_world=None)
        self.assertEqual(empty.landmark_names, ())
        self.assertEqual(empty.landmarks_2d.shape, (0, 2))
        self.assertEqual(empty.landmarks_visible.shape, (0,))

    def test_material_shading_reconstructs_world_points_and_shadows(self):
        scene = self.scene()
        with (
            patch("ml.synth.labels.shade_surface", wraps=shade_surface) as shade,
            patch("ml.synth.labels.shadow_visibility", wraps=shadow_visibility) as shadow,
        ):
            self.render(scene)
        self.assertEqual(shadow.call_count, len(self.rig.lights))
        shade.assert_called_once()
        pts, normals, view, albedo, roughness, rig = shade.call_args.args
        self.assertIs(rig, self.rig)
        self.assertEqual(albedo.shape, pts.shape)
        self.assertEqual(roughness.shape, pts.shape[:1])
        camera_points = pts @ self.cam.rotation.T + self.cam.translation
        buffers = rasterize_scene(scene, self.cam)
        surface = buffers.mesh_index >= 0
        np.testing.assert_allclose(camera_points[:, 2], buffers.scene_depth[surface], atol=1e-7)
        np.testing.assert_allclose(normals @ self.cam.rotation.T,
                                   buffers.scene_normal[surface], atol=1e-7)
        eye = -self.cam.translation @ self.cam.rotation
        np.testing.assert_allclose(view, eye - pts, atol=1e-7)
        self.assertEqual(shade.call_args.kwargs["shadow_vis"].shape,
                         (len(pts), len(self.rig.lights)))

    def test_determinism_with_accessories_occluder_and_rgb_only_motion(self):
        params = replace(
            self.params,
            hair_params={**self.params.hair_params, "enabled": 1.0},
            glasses_params={**self.params.glasses_params, "enabled": 1.0},
            aug_params={**self.params.aug_params, "occluder_prob": 1.0,
                        "motion_px": 4.0, "motion_rad": 0.7},
        )
        first, second = self.render(params=params), self.render(params=params)
        self.assert_dense_contract(first)
        for field in fields(RenderedSampleV2):
            np.testing.assert_equal(getattr(first, field.name), getattr(second, field.name),
                                    err_msg=field.name)
        sharp = self.render(params=replace(
            params, aug_params={**params.aug_params, "motion_px": 0.0}
        ))
        self.assertFalse(np.array_equal(first.rgb_u8, sharp.rgb_u8))
        for field in fields(RenderedSampleV2):
            if field.name not in ("rgb_u8", "jpeg_bytes"):
                np.testing.assert_equal(getattr(first, field.name), getattr(sharp, field.name),
                                        err_msg=field.name)


if __name__ == "__main__":
    unittest.main()
