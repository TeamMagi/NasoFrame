"""Analytic scene visibility, alpha cutout, shadow and v1 parity checks."""

import json
import unittest
from dataclasses import fields, replace
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter

import numpy as np

from ml.facemodel.nfm import read_nfm
from ml.synth.camera import build_phone_camera
from ml.synth.model import evaluate_mesh, load_face_asset
from ml.synth.raster import (
    RasterBuffers,
    rasterize_mesh,
    rasterize_scene,
    shadow_visibility,
)
from ml.synth.scene import face_scene_mesh
from ml.synth.tests.test_model import FIXTURE, make_topology
from ml.synth.tests.test_raster import camera, screen_mesh


def plane(cam, depth=0.5, bounds=(16, 16, 48, 48), **kwargs):
    """A front-facing square with normalized top-to-bottom UV coordinates."""
    x0, y0, x1, y1 = bounds
    mesh = screen_mesh(
        cam, [[x0, y0], [x0, y1], [x1, y1], [x1, y0]], depth,
        [[0, 1, 2], [0, 2, 3]], uv=[[0, 0], [0, 1], [1, 1], [1, 0]],
    )
    return replace(face_scene_mesh(mesh), **kwargs)


class RasterSceneTests(unittest.TestCase):
    def setUp(self):
        self.cam = camera()
        self.face = plane(self.cam)
        self.occluder = plane(
            self.cam, 0.3, (24, 24, 40, 40),
            name="occluder", is_face=False, seg_id=10,
        )

    def assert_face_fields_equal(self, scene, expected):
        for field in fields(RasterBuffers):
            np.testing.assert_array_equal(
                getattr(scene, field.name), getattr(expected, field.name),
                err_msg=field.name,
            )

    def assert_no_face_labels(self, result, pixels):
        for name in ("mask", "depth", "cam_normal", "uv", "region_id", "face_id"):
            np.testing.assert_array_equal(
                getattr(result, name)[pixels], -1 if name == "face_id" else 0,
                err_msg=name,
            )

    def test_face_only_matches_v1_exactly_including_perspective_and_ties(self):
        sloped = screen_mesh(
            self.cam, [[8.5, 8.5], [8.5, 48.5], [48.5, 8.5]],
            [0.2, 0.8, 0.4], [[0, 1, 2], [0, 1, 2]],
            uv=[[0, 0], [0, 1], [1, 0]],
            normals=[[0, 0, -1], [0.6, 0, -0.8], [0, 0.8, -0.6]],
            regions=[3, 7, 9],
        )
        cancelling = replace(self.face, normals_world=np.zeros((4, 3)))
        backface = replace(self.face, faces=self.face.faces[:, ::-1])
        clipped = replace(sloped, vertices_world=sloped.vertices_world * 0.1)
        for mesh in (self.face, sloped, cancelling, backface, clipped):
            with self.subTest(mesh=type(mesh).__name__):
                wrapped = mesh if hasattr(mesh, "is_face") else face_scene_mesh(mesh)
                result = rasterize_scene([wrapped], self.cam)
                expected = rasterize_mesh(mesh, self.cam)
                self.assert_face_fields_equal(result, expected)
                np.testing.assert_array_equal(result.face_raw_mask, expected.mask)
                np.testing.assert_array_equal(result.scene_depth, expected.depth)
                np.testing.assert_array_equal(result.scene_normal, expected.cam_normal)
                np.testing.assert_array_equal(result.scene_uv, expected.uv)
                np.testing.assert_array_equal(result.mesh_index, np.where(expected.mask, 0, -1))

    def test_opaque_occlusion_uses_shared_depth_in_both_mesh_orders(self):
        for meshes in ([self.face, self.occluder], [self.occluder, self.face]):
            with self.subTest(order=[mesh.name for mesh in meshes]):
                result = rasterize_scene(meshes, self.cam)
                covered = np.s_[24:40, 24:40]
                self.assert_no_face_labels(result, covered)
                np.testing.assert_array_equal(result.seg_id[covered], 10)
                np.testing.assert_array_equal(result.face_raw_mask[covered], True)
                np.testing.assert_array_equal(result.mesh_index[covered], meshes.index(self.occluder))
                np.testing.assert_allclose(result.scene_depth[covered], 0.3)
                np.testing.assert_array_equal(result.scene_normal[32, 32], [0, 0, -1])
                np.testing.assert_allclose(result.scene_uv[32, 32], [0.53125, 0.53125])
                self.assertTrue(result.mask[20, 20])
                self.assertEqual(result.seg_id[20, 20], 1)

    def test_distinct_depths_below_float32_precision_and_equal_depth_mesh_order(self):
        near = plane(self.cam, 0.5 - 1e-9, name="hair", is_face=False, seg_id=6)
        result = rasterize_scene([self.face, near], self.cam)
        self.assertEqual(result.seg_id[32, 32], 6)
        self.assertFalse(result.mask.any())
        equal = replace(near, vertices_world=self.face.vertices_world.copy())
        for meshes in ([self.face, equal], [equal, self.face]):
            result = rasterize_scene(meshes, self.cam)
            self.assertEqual(result.mesh_index[32, 32], 0)
            self.assertEqual(result.seg_id[32, 32], meshes[0].seg_id)

    def test_lens_threshold_preserves_face_class_until_alpha_exceeds_half(self):
        for alpha in (0.3, 0.5, 0.7):
            with self.subTest(alpha=alpha):
                lens = replace(self.occluder, name="glasses_lens", seg_id=8, alpha=alpha)
                result = rasterize_scene([lens, self.face], self.cam)
                np.testing.assert_array_equal(result.mask[24:40, 24:40], alpha <= 0.5)
                np.testing.assert_allclose(result.lens_alpha[24:40, 24:40], alpha)
                np.testing.assert_array_equal(result.seg_id[24:40, 24:40], 1 if alpha <= 0.5 else 8)
                np.testing.assert_allclose(result.scene_depth[24:40, 24:40], 0.5)
                np.testing.assert_array_equal(result.mesh_index[24:40, 24:40], 1)
                self.assertTrue(result.face_raw_mask[32, 32])
                if alpha > 0.5:
                    self.assert_no_face_labels(result, np.s_[24:40, 24:40])
                else:
                    self.assert_face_fields_equal(result, rasterize_mesh(self.face, self.cam))

    def test_nearest_lens_wins_regardless_of_order_without_writing_scene_depth(self):
        front = replace(self.occluder, name="front_lens", alpha=0.3)
        back = plane(self.cam, 0.4, name="back_lens", is_face=False, seg_id=8, alpha=0.7)
        for meshes in ([front, back, self.face], [self.face, back, front]):
            result = rasterize_scene(meshes, self.cam)
            self.assertAlmostEqual(float(result.lens_alpha[32, 32]), 0.3, places=6)
            self.assertTrue(result.mask[32, 32])
            self.assertEqual(result.seg_id[32, 32], 1)
            self.assertAlmostEqual(float(result.scene_depth[32, 32]), 0.5)

    def test_lenses_behind_opaque_or_equal_depth_are_ignored(self):
        for depth in (0.5, 0.5 + 1e-9, 0.7):
            lens = plane(self.cam, depth, name="lens", is_face=False, seg_id=8, alpha=0.7)
            result = rasterize_scene([lens, self.face], self.cam)
            np.testing.assert_array_equal(result.lens_alpha, 0)
            self.assert_face_fields_equal(result, rasterize_mesh(self.face, self.cam))
        lens = plane(self.cam, 0.4, name="lens", is_face=False, seg_id=8, alpha=0.7)
        result = rasterize_scene([self.face, lens, self.occluder], self.cam)
        self.assertEqual(result.lens_alpha[32, 32], 0)
        self.assertEqual(result.seg_id[32, 32], 10)

    def test_lens_without_opaque_surface_keeps_scene_background(self):
        for alpha in (0.0, 0.3, 0.7):
            lens = replace(self.occluder, name="lens", alpha=alpha)
            result = rasterize_scene([lens], self.cam)
            self.assert_no_face_labels(result, np.s_[:, :])
            self.assertEqual(result.mesh_index[32, 32], -1)
            self.assertEqual(result.scene_depth[32, 32], 0)
            self.assertEqual(result.seg_id[32, 32], 8 if alpha > 0.5 else 0)
            self.assertAlmostEqual(float(result.lens_alpha[32, 32]), alpha, places=6)

    def test_alpha_texture_samples_both_uv_axes_and_reveals_face(self):
        hair = plane(self.cam, 0.3, name="hair", is_face=False, seg_id=6)
        for texture, hole, solid in (
            (np.array([[0.0, 1.0], [0.0, 1.0]]), (32, 20), (32, 40)),
            (np.array([[0.0, 0.0], [1.0, 1.0]]), (20, 32), (40, 32)),
        ):
            result = rasterize_scene([self.face, hair], self.cam, {"hair": texture})
            self.assertTrue(result.mask[hole])
            self.assertEqual(result.seg_id[hole], 1)
            self.assertAlmostEqual(float(result.scene_depth[hole]), 0.5)
            self.assertFalse(result.mask[solid])
            self.assertEqual(result.seg_id[solid], 6)
            self.assertAlmostEqual(float(result.scene_depth[solid]), 0.3, places=6)
            self.assertTrue(result.face_raw_mask[solid])

    def test_cutout_threshold_and_deeper_surface_of_same_mesh(self):
        # Front triangles sample u=0 (hole), back triangles u=1 (opaque).
        front = plane(self.cam, 0.3)
        back = plane(self.cam, 0.4)
        hair = replace(
            front, name="hair", is_face=False, seg_id=6,
            vertices_world=np.concatenate((front.vertices_world, back.vertices_world)),
            normals_world=np.tile([0.0, 0.0, -1.0], (8, 1)),
            uv=np.array([[0.0, 0.0]] * 4 + [[1.0, 0.0]] * 4),
            faces=np.concatenate((front.faces, back.faces + 4)),
            region_ids=np.zeros(8, dtype=np.uint8),
        )
        result = rasterize_scene([self.face, hair], self.cam, {"hair": np.array([[0.0, 1.0]])})
        self.assertEqual(result.seg_id[32, 32], 6)
        self.assertAlmostEqual(float(result.scene_depth[32, 32]), 0.4, places=6)
        for alpha in (np.nextafter(0.35, 0), 0.35):
            result = rasterize_scene(
                [self.face, self.occluder], self.cam,
                {"occluder": np.full((1, 1), alpha)},
            )
            self.assertEqual(bool(result.mask[32, 32]), alpha < 0.35)

    def test_region_names_are_one_based_and_optional(self):
        names = ("right_eye", "scalp", "nose", "left_eye", "lips", "face")
        for region_id, expected_class in enumerate((1, 4, 1, 2, 4, 3, 1)):
            face = replace(self.face, region_ids=np.full(4, region_id, dtype=np.uint8))
            result = rasterize_scene([face], self.cam, region_names=names)
            np.testing.assert_array_equal(result.seg_id[result.mask], expected_class)
            np.testing.assert_array_equal(result.region_id[result.mask], region_id)
        result = rasterize_scene([face], self.cam)
        np.testing.assert_array_equal(result.seg_id[result.mask], 1)

    def test_empty_scene_background_shapes_and_dtypes(self):
        result = rasterize_scene([], self.cam)
        expected = {
            "mask": (np.bool_, ()), "depth": (np.float32, ()),
            "cam_normal": (np.float32, (3,)), "uv": (np.float32, (2,)),
            "region_id": (np.uint8, ()), "face_id": (np.int32, ()),
            "seg_id": (np.uint8, ()), "face_raw_mask": (np.bool_, ()),
            "mesh_index": (np.int16, ()), "scene_depth": (np.float32, ()),
            "scene_normal": (np.float32, (3,)), "scene_uv": (np.float32, (2,)),
            "lens_alpha": (np.float32, ()),
        }
        for name, (dtype, tail) in expected.items():
            array = getattr(result, name)
            self.assertEqual(array.dtype, np.dtype(dtype))
            self.assertEqual(array.shape, (64, 64) + tail)
            np.testing.assert_array_equal(array, -1 if name in ("face_id", "mesh_index") else 0)

    def test_camera_distortion_is_ignored_and_inputs_are_unchanged(self):
        before = {field.name: getattr(self.face, field.name).copy()
                  for field in fields(self.face)
                  if isinstance(getattr(self.face, field.name), np.ndarray)}
        texture = np.array([[0.0, 1.0]])
        expected = rasterize_scene([self.face], self.cam, {"face": texture})
        actual = rasterize_scene(
            [self.face], replace(self.cam, k1=0.1, k2=-0.03), {"face": texture},
        )
        for field in fields(expected):
            np.testing.assert_array_equal(getattr(expected, field.name), getattr(actual, field.name))
        for name, value in before.items():
            np.testing.assert_array_equal(getattr(self.face, name), value)
        np.testing.assert_array_equal(texture, [[0.0, 1.0]])

    def test_invalid_near_and_alpha_maps(self):
        for near in (-0.1, np.nan, np.inf):
            with self.subTest(near=near), self.assertRaises(ValueError):
                rasterize_scene([], self.cam, near=near)
        for texture in (np.empty((0, 2)), np.zeros((2, 2, 1)), [[np.nan]], [[-0.1]], [[1.1]]):
            with self.subTest(texture=texture), self.assertRaises(ValueError):
                rasterize_scene([self.face], self.cam, {"face": texture})


class ShadowVisibilityTests(unittest.TestCase):
    def setUp(self):
        self.cam = camera()
        self.blocker = plane(self.cam, 0.3, name="blocker", is_face=False, seg_id=10)

    def test_blocker_between_light_and_point_casts_shadow_with_metric_bias(self):
        points = np.array([
            [0, 0, 0.5], [0, 0, 0.2], [0, 0, 0.3],
            [0, 0, 0.302], [0, 0, 0.306], [1, 0, 0.5], [0, 0, -0.1],
        ])
        visibility = shadow_visibility([self.blocker], [0, 0, 0], points)
        self.assertEqual(visibility.dtype, np.dtype(np.float32))
        self.assertEqual(visibility.shape, (7,))
        np.testing.assert_array_equal(visibility, [0, 1, 1, 1, 0, 1, 1])
        np.testing.assert_array_equal(shadow_visibility([], [0, 0, 0], points), 1)

    def test_transparent_meshes_do_not_cast_and_casters_are_two_sided(self):
        points = [[0, 0, 0.5]]
        glass = replace(self.blocker, alpha=0.7)
        np.testing.assert_array_equal(shadow_visibility([glass], [0, 0, 0], points), [1])
        back = replace(self.blocker, faces=self.blocker.faces[:, ::-1])
        np.testing.assert_array_equal(shadow_visibility([back], [0, 0, 0], points), [0])

    def test_translated_scene_and_light_use_world_coordinates(self):
        offset = np.array([0.7, -0.2, 1.1])
        blocker = replace(self.blocker, vertices_world=self.blocker.vertices_world + offset)
        points = np.array([[0, 0, 0.5], [0, 0, 0.2]]) + offset
        np.testing.assert_array_equal(shadow_visibility([blocker], offset, points, size=64), [0, 1])

    def test_empty_points_and_invalid_inputs(self):
        result = shadow_visibility([self.blocker], [0, 0, 0], np.empty((0, 3)))
        self.assertEqual(result.shape, (0,))
        for size in (0, -1, 2.5, True):
            with self.subTest(size=size), self.assertRaises(ValueError):
                shadow_visibility([], [0, 0, 0], [[0, 0, 1]], size=size)
        with self.assertRaises(ValueError):
            shadow_visibility([], [0, np.nan, 0], [[0, 0, 1]])
        with self.assertRaises(ValueError):
            shadow_visibility([], [0, 0, 0], np.zeros((3, 2)))


class RasterScenePerformanceTests(unittest.TestCase):
    def test_tiny42_with_cutout_hair_frame_and_lenses_at_256(self):
        nfm = read_nfm(FIXTURE)
        with TemporaryDirectory(prefix="synth-scene-") as folder:
            topology_path = Path(folder) / "topology.json"
            topology_path.write_text(json.dumps(make_topology(nfm)), encoding="utf-8")
            asset = load_face_asset(FIXTURE, topology_path)
            face = face_scene_mesh(evaluate_mesh(asset))
        cam = build_phone_camera([0, 0, 0.5], [0, 0, 0], [0, 1, 0], 256, 256, 36)
        hair = replace(
            face, name="hair", is_face=False, seg_id=6,
            vertices_world=face.vertices_world * 1.04 + [0, 0.02, 0],
        )
        frame = plane(cam, 0.35, (80, 90, 176, 96), name="frame", is_face=False, seg_id=8)
        lens = plane(
            cam, 0.36, (80, 96, 176, 128), name="lens", is_face=False, seg_id=8, alpha=0.3,
        )
        meshes = [face, hair, frame, lens]
        alpha = {"hair": np.tile([0.0, 1.0], (16, 8))}
        start = perf_counter()
        result = rasterize_scene(meshes, cam, alpha, region_names=asset.region_names)
        elapsed = perf_counter() - start
        print(f"tiny42 + accessories, 256x256, {sum(len(m.faces) for m in meshes)} triangles: {elapsed:.4f}s")
        self.assertLess(elapsed, 0.5)
        self.assertTrue(result.mask.any())
        np.testing.assert_allclose(np.linalg.norm(result.cam_normal[result.mask], axis=1), 1, atol=1e-5)
        self.assertTrue(result.face_raw_mask.any())
        self.assertTrue(np.any(result.seg_id == 6))

    def test_flame_scale_9800_visible_triangles_at_256(self):
        cam = camera(256, 256)
        x, y = np.meshgrid(np.linspace(8, 248, 71), np.linspace(8, 248, 71))
        grid = np.arange(71 * 71).reshape(71, 71)
        a, b = grid[:-1, :-1].ravel(), grid[1:, :-1].ravel()
        c, d = grid[1:, 1:].ravel(), grid[:-1, 1:].ravel()
        faces = np.concatenate((np.column_stack((a, b, c)), np.column_stack((a, c, d))))
        mesh = face_scene_mesh(screen_mesh(cam, np.column_stack((x.ravel(), y.ravel())), 0.5, faces))
        start = perf_counter()
        result = rasterize_scene([mesh], cam)
        elapsed = perf_counter() - start
        print(f"FLAME-scale synthetic grid, 256x256, {len(faces)} triangles: {elapsed:.4f}s")
        self.assertLess(elapsed, 3.0)
        self.assertEqual(int(result.mask.sum()), 240 * 240)


if __name__ == "__main__":
    unittest.main()
