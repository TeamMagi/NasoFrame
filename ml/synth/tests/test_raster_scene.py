"""Analytic scene visibility, alpha cutout, shadow and v1 parity checks."""

import json
import unittest
from dataclasses import fields, replace
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter

import numpy as np

from ml.facemodel.nfm import read_nfm
from ml.synth.camera import build_phone_camera, world_to_camera
from ml.synth.model import EvaluatedMesh, evaluate_mesh, load_face_asset
from ml.synth.raster import (
    RasterBuffers,
    SceneBuffers,
    _sample_alpha,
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


def _reference_draw_scene_mesh(
    mesh, cam, z_buffer, *, near, cull_backface=True, texture=None,
    buffers=None, mesh_index=0, lens_alpha=None,
):
    """Original per-face reference loop kept inside tests for exact parity checks."""
    points = world_to_camera(cam, mesh.vertices_world)
    normals = None if buffers is None else np.asarray(mesh.normals_world) @ cam.rotation.T
    valid = np.isfinite(points).all(axis=1) & (points[:, 2] > near)
    pixels = np.full((len(points), 2), np.nan, dtype=np.float64)
    with np.errstate(over="ignore", invalid="ignore"):
        pixels[valid] = (
            points[valid, :2] / points[valid, 2, None] * [cam.fx, cam.fy]
            + [cam.cx, cam.cy]
        )
    valid &= np.isfinite(pixels).all(axis=1)

    for face_id, face in enumerate(mesh.faces):
        if not valid[face].all():
            continue
        triangle = pixels[face]
        a, b, c = triangle
        area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        if not np.isfinite(area) or area == 0 or (cull_backface and area > 0):
            continue
        low, high = triangle.min(axis=0), triangle.max(axis=0)
        if (
            high[0] < 0.5 or high[1] < 0.5
            or low[0] > cam.width - 0.5 or low[1] > cam.height - 0.5
        ):
            continue
        x0, y0 = np.floor(np.maximum(low, 0)).astype(np.int64)
        x1, y1 = np.floor(
            np.minimum(high, [cam.width - 1, cam.height - 1])
        ).astype(np.int64)
        x = np.arange(x0, x1 + 1, dtype=np.float64)[None, :] + 0.5
        y = np.arange(y0, y1 + 1, dtype=np.float64)[:, None] + 0.5

        def edge(p, q, *, x=x, y=y):
            return (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])

        bary = np.stack((edge(b, c), edge(c, a), edge(a, b)), axis=-1) / area
        rows, cols = np.nonzero(np.all(bary >= -1e-12, axis=-1))
        if not len(rows):
            continue
        weights = np.maximum(bary[rows, cols], 0.0)
        weights /= weights.sum(axis=1, keepdims=True)
        weights /= points[face, 2]
        inverse_z = weights.sum(axis=1)
        depth = 1.0 / inverse_z
        weights /= inverse_z[:, None]
        rows, cols = rows + y0, cols + x0
        wins = depth < z_buffer[rows, cols]
        if texture is not None:
            candidates = np.flatnonzero(wins)
            wins[candidates] &= (
                _sample_alpha(texture, weights[candidates] @ mesh.uv[face]) >= 0.35
            )
        if not wins.any():
            continue
        rows, cols = rows[wins], cols[wins]
        depth, weights = depth[wins], weights[wins]
        z_buffer[rows, cols] = depth
        if lens_alpha is not None:
            lens_alpha[rows, cols] = mesh.alpha
        if buffers is None:
            continue

        interpolated = weights @ normals[face]
        lengths = np.linalg.norm(interpolated, axis=1)
        nonzero = lengths > 0
        interpolated[nonzero] /= lengths[nonzero, None]
        if not nonzero.all():
            camera_triangle = points[face]
            geometric = np.cross(
                camera_triangle[1] - camera_triangle[0],
                camera_triangle[2] - camera_triangle[0],
            )
            interpolated[~nonzero] = geometric / np.linalg.norm(geometric)
        buffers.scene_depth[rows, cols] = depth
        buffers.scene_normal[rows, cols] = interpolated
        buffers.scene_uv[rows, cols] = weights @ mesh.uv[face]
        buffers.mesh_index[rows, cols] = mesh_index
        buffers.seg_id[rows, cols] = mesh.seg_id
        if mesh.is_face:
            buffers.region_id[rows, cols] = mesh.region_ids[
                face[np.argmax(weights, axis=1)]
            ]
            buffers.face_id[rows, cols] = face_id


def _reference_rasterize_scene(
    meshes, cam, alpha_textures=None, near=0.05, region_names=None,
):
    shape = (cam.height, cam.width)
    textures = {k: np.asarray(v) for k, v in (alpha_textures or {}).items()}
    result = SceneBuffers(
        mask=np.zeros(shape, dtype=bool),
        depth=np.zeros(shape, dtype=np.float32),
        cam_normal=np.zeros(shape + (3,), dtype=np.float32),
        uv=np.zeros(shape + (2,), dtype=np.float32),
        region_id=np.zeros(shape, dtype=np.uint8),
        face_id=np.full(shape, -1, dtype=np.int32),
        seg_id=np.zeros(shape, dtype=np.uint8),
        face_raw_mask=np.zeros(shape, dtype=bool),
        mesh_index=np.full(shape, -1, dtype=np.int16),
        scene_depth=np.zeros(shape, dtype=np.float32),
        scene_normal=np.zeros(shape + (3,), dtype=np.float32),
        scene_uv=np.zeros(shape + (2,), dtype=np.float32),
        lens_alpha=np.zeros(shape, dtype=np.float32),
    )
    opaque_z = np.full(shape, np.inf, dtype=np.float64)
    for index, mesh in enumerate(meshes):
        if mesh.is_face:
            result.face_raw_mask[:] |= rasterize_mesh(mesh, cam, near=near).mask
        if mesh.alpha >= 1:
            _reference_draw_scene_mesh(
                mesh, cam, opaque_z, near=near, texture=textures.get(mesh.name),
                buffers=result, mesh_index=index,
            )
    lens_z = opaque_z.copy()
    for mesh in meshes:
        if 0 < mesh.alpha < 1:
            _reference_draw_scene_mesh(
                mesh, cam, lens_z, near=near, texture=textures.get(mesh.name),
                lens_alpha=result.lens_alpha,
            )
    for index, mesh in enumerate(meshes):
        if mesh.is_face:
            result.mask[:] |= result.mesh_index == index
    result.mask[:] &= result.lens_alpha <= 0.5
    visible = result.mask
    result.depth[visible] = result.scene_depth[visible]
    result.cam_normal[visible] = result.scene_normal[visible]
    result.uv[visible] = result.scene_uv[visible]
    result.region_id[~visible] = 0
    result.face_id[~visible] = -1
    classes = np.ones(256, dtype=np.uint8)
    for index, name in enumerate(region_names or (), start=1):
        if index < len(classes):
            classes[index] = {"nose": 2, "lips": 3, "left_eye": 4, "right_eye": 4}.get(
                name, 1
            )
    result.seg_id[visible] = classes[result.region_id[visible]]
    result.seg_id[result.lens_alpha > 0.5] = 8
    return result


def _reference_shadow_visibility(meshes, light_pos_world, pts_world, size=128):
    points = np.asarray(pts_world, dtype=np.float64)
    light = np.asarray(light_pos_world, dtype=np.float64)
    visibility = np.ones(len(points), dtype=np.float32)
    opaque = [mesh for mesh in meshes if mesh.alpha >= 1 and len(mesh.faces)]
    if not opaque or not len(points):
        return visibility
    vertices = np.concatenate([mesh.vertices_world for mesh in opaque])
    center = (vertices.min(axis=0) + vertices.max(axis=0)) / 2
    cam = build_phone_camera(light, center, [0, 1, 0], size, size, 18)
    camera_vertices = world_to_camera(cam, vertices)
    near = 1e-6
    forward = camera_vertices[:, 2] > near
    if not forward.any():
        return visibility
    extent = np.max(np.abs(
        camera_vertices[forward, :2] / camera_vertices[forward, 2, None]
    ))
    focal = size / (2 * 1.05 * max(float(extent), 1e-3))
    cam = replace(cam, fx=focal, fy=focal)
    depth_map = np.full((size, size), np.inf, dtype=np.float64)
    for mesh in opaque:
        _reference_draw_scene_mesh(mesh, cam, depth_map, near=near, cull_backface=False)
    camera_points = world_to_camera(cam, points)
    valid = camera_points[:, 2] > near
    pixels = np.full((len(points), 2), np.nan, dtype=np.float64)
    with np.errstate(over="ignore", invalid="ignore"):
        pixels[valid] = (
            camera_points[valid, :2] / camera_points[valid, 2, None] * focal
            + [cam.cx, cam.cy]
        )
    valid &= np.isfinite(pixels).all(axis=1)
    valid &= np.all((pixels >= 0) & (pixels < size), axis=1)
    indices = np.flatnonzero(valid)
    cols, rows = np.floor(pixels[valid]).astype(np.intp).T
    visibility[indices] = camera_points[valid, 2] <= depth_map[rows, cols] + 0.003
    return visibility


def assert_scene_buffers_equal(actual: SceneBuffers, expected: SceneBuffers):
    for field in fields(SceneBuffers):
        np.testing.assert_array_equal(
            getattr(actual, field.name), getattr(expected, field.name),
            err_msg=field.name,
        )


def make_flame_scale_sphere(n_lat_bands=59, n_lon=86):
    """Construct an outward-wound 9,976-triangle deformed head ellipsoid."""
    lats = np.linspace(0, np.pi, n_lat_bands + 1)[1:-1]
    lons = np.linspace(0, 2 * np.pi, n_lon, endpoint=False)
    lat_g, lon_g = np.meshgrid(lats, lons, indexing="ij")
    rx, ry, rz = 0.08, 0.11, 0.09
    bump = 1.0 + 0.15 * np.exp(
        -((lat_g - np.pi / 2) ** 2 / 0.12 + (lon_g - np.pi / 2) ** 2 / 0.12)
    )
    x = rx * bump * np.sin(lat_g) * np.cos(lon_g)
    y = ry * np.cos(lat_g)
    z = rz * bump * np.sin(lat_g) * np.sin(lon_g)
    verts = np.vstack((
        [[0.0, ry, 0.0]],
        np.column_stack((x.ravel(), y.ravel(), z.ravel())),
        [[0.0, -ry, 0.0]],
    ))
    north, south = 0, len(verts) - 1
    ring = lambda r, c: 1 + r * n_lon + (c % n_lon)
    faces = []
    for c in range(n_lon):
        faces.append([north, ring(0, c + 1), ring(0, c)])
    for r in range(len(lats) - 1):
        for c in range(n_lon):
            a, b = ring(r, c), ring(r, c + 1)
            d, e = ring(r + 1, c), ring(r + 1, c + 1)
            faces.append([a, b, e])
            faces.append([a, e, d])
    last_r = len(lats) - 1
    for c in range(n_lon):
        faces.append([south, ring(last_r, c), ring(last_r, c + 1)])
    faces_arr = np.array(faces, dtype=np.int32)
    norms = verts / np.linalg.norm(verts, axis=1, keepdims=True)
    u = np.arctan2(verts[:, 0], verts[:, 2]) / (2 * np.pi) + 0.5
    v = 0.5 - verts[:, 1] / (2 * ry)
    uv = np.column_stack((u, v))
    regions = (1 + (np.arange(len(verts)) % 6)).astype(np.uint8)
    return face_scene_mesh(EvaluatedMesh(
        vertices_world=verts, normals_world=norms, uv=uv, faces=faces_arr,
        region_ids=regions, ref_points_world={}, joints_world=np.empty((0, 3)),
    ))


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

    def test_random_mixed_small_large_triangles_cutout_and_lenses_match_reference(self):
        rng = np.random.default_rng(20261212)
        cam = camera(96, 96)

        def random_mesh(n_small, depth_range, *, include_large=True, **kwargs):
            # Mix small triangles, huge triangles (>4096 box pixels), duplicates,
            # shared edges, cancelling normals, backfaces, and clipped/offscreen faces.
            verts_xy = []
            verts_z = []
            faces = []
            normals = []
            uvs = []
            regions = []

            def add_tri(pts_xy, zs, *, norm=None, reg=None):
                base = len(verts_xy)
                for i in range(3):
                    verts_xy.append(pts_xy[i])
                    verts_z.append(zs[i])
                    normals.append(
                        norm[i] if norm is not None else rng.normal(size=3)
                    )
                    uvs.append(rng.uniform(0.0, 1.0, size=2))
                    regions.append(int(reg[i]) if reg is not None else int(rng.integers(1, 7)))
                faces.append([base, base + 1, base + 2])

            # Huge triangle #0 (before small triangles)
            if include_large:
                add_tri([[4.0, 4.0], [4.0, 86.0], [86.0, 86.0]], [0.58, 0.56, 0.59])

            for idx in range(n_small):
                cx, cy = rng.uniform(4.0, 92.0, size=2)
                tri_xy = np.column_stack((cx, cy)) + rng.uniform(-9.0, 9.0, size=(3, 2))
                zs = rng.uniform(*depth_range, size=3)
                if idx % 25 == 0:
                    # Exact cancelling normals -> triggers geometric normal fallback
                    n = np.array([[0.0, 0.0, -1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]])
                    add_tri(tri_xy, [zs[0]] * 3, norm=n)
                    faces.append(faces[-1])  # Exact duplicate face for tie-breaking
                elif idx % 17 == 0:
                    # Shared edge quad at equal depth
                    q0 = [cx - 4.0, cy - 4.0]
                    q1 = [cx - 4.0, cy + 4.0]
                    q2 = [cx + 4.0, cy + 4.0]
                    q3 = [cx + 4.0, cy - 4.0]
                    add_tri([q0, q1, q2], [zs[0]] * 3)
                    add_tri([q0, q2, q3], [zs[0]] * 3)
                else:
                    add_tri(tri_xy, zs)
                if include_large and idx == n_small // 2:
                    # Huge triangle in middle of face array
                    add_tri([[10.0, 6.0], [10.0, 90.0], [90.0, 6.0]], [0.54, 0.57, 0.55])

            # Behind-near, offscreen, and degenerate triangles
            add_tri([[20.0, 20.0], [20.0, 40.0], [40.0, 40.0]], [0.02, 0.4, 0.4])
            add_tri([[120.0, 10.0], [120.0, 40.0], [150.0, 40.0]], [0.4, 0.4, 0.4])
            add_tri([[10.0, 10.0], [20.0, 20.0], [30.0, 30.0]], [0.4, 0.4, 0.4])

            if include_large:
                add_tri([[8.0, 10.0], [8.0, 88.0], [88.0, 88.0]], [0.55, 0.55, 0.55])

            mesh = screen_mesh(
                cam, np.asarray(verts_xy), np.asarray(verts_z), np.asarray(faces),
                uv=np.asarray(uvs), normals=np.asarray(normals), regions=np.asarray(regions),
            )
            return replace(face_scene_mesh(mesh), **kwargs)

        face = random_mesh(260, (0.42, 0.62))
        hair = random_mesh(220, (0.28, 0.56), name="hair", is_face=False, seg_id=6)
        occluder = plane(
            cam, 0.38, (60, 12, 92, 50), name="occluder", is_face=False, seg_id=10,
        )
        lens_front = plane(
            cam, 0.25, (20, 20, 72, 72), name="lens_a", is_face=False, seg_id=8, alpha=0.3,
        )
        lens_back = plane(
            cam, 0.45, (30, 30, 84, 84), name="lens_b", is_face=False, seg_id=8, alpha=0.7,
        )
        # Continuous gradient + checkerboard around alpha=0.35 cutout threshold
        gx, _ = np.meshgrid(np.linspace(0.0, 1.0, 32), np.linspace(0.0, 1.0, 32))
        hair_tex = np.clip(0.2 + 0.5 * gx + 0.25 * (((np.arange(32)[:, None] + np.arange(32)[None, :]) % 2) == 0), 0.0, 1.0)
        textures = {"hair": hair_tex}
        names = ("nose", "lips", "left_eye", "right_eye", "cheek", "forehead")

        meshes = [face, hair, occluder, lens_back, lens_front]
        actual = rasterize_scene(meshes, cam, textures, region_names=names)
        expected = _reference_rasterize_scene(meshes, cam, textures, region_names=names)
        assert_scene_buffers_equal(actual, expected)

        pts = np.column_stack((
            rng.uniform(-0.4, 0.4, size=400),
            rng.uniform(-0.4, 0.4, size=400),
            rng.uniform(-0.1, 0.8, size=400),
        ))
        light = [0.25, -0.15, 0.0]
        actual_vis = shadow_visibility(meshes, light, pts, size=64)
        expected_vis = _reference_shadow_visibility(meshes, light, pts, size=64)
        np.testing.assert_array_equal(actual_vis, expected_vis)

    def test_multi_batch_chunk_boundary_parity(self):
        # Exceed _BATCH_BOX_PIXELS (262,144) using ~120 triangles of ~55x55 px (<=4096)
        # to verify multi-batch chunking preserves exact depth ties across chunks.
        cam = camera(96, 96)
        rng = np.random.default_rng(99)
        verts = []
        faces = []
        zs = []
        for i in range(120):
            x0, y0 = rng.uniform(2.0, 36.0, size=2)
            base = len(verts)
            verts.extend([[x0, y0], [x0, y0 + 54.0], [x0 + 54.0, y0 + 54.0]])
            z = 0.4 if i in (10, 110) else float(rng.uniform(0.35, 0.6))
            zs.extend([z, z, z])
            faces.append([base, base + 1, base + 2])
        mesh = face_scene_mesh(screen_mesh(cam, verts, zs, faces))
        actual = rasterize_scene([mesh], cam)
        expected = _reference_rasterize_scene([mesh], cam)
        assert_scene_buffers_equal(actual, expected)

    def test_semi_transparent_face_mesh_raw_mask_parity(self):
        cam = camera(64, 64)
        face = replace(self.face, alpha=0.4)
        textures = {"face": np.array([[0.0, 1.0], [0.0, 1.0]])}
        actual = rasterize_scene([face], cam, textures)
        expected = _reference_rasterize_scene([face], cam, textures)
        assert_scene_buffers_equal(actual, expected)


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

    def test_flame_9976_sphere_parity_and_speedup(self):
        face = make_flame_scale_sphere()
        self.assertEqual(len(face.faces), 9976)
        cam = build_phone_camera([0, 0, 0.32], [0, 0, 0], [0, 1, 0], 256, 256, 36)
        region_names = ("nose", "lips", "left_eye", "right_eye", "cheek", "forehead")
        light_pos = [0.22, 0.18, 0.38]
        shadow_pts = np.vstack((
            face.vertices_world,
            face.vertices_world + [0.0, 0.0, -0.05],
        ))

        t0 = perf_counter()
        ref_scene = _reference_rasterize_scene([face], cam, region_names=region_names)
        t1 = perf_counter()
        ref_shadow = _reference_shadow_visibility([face], light_pos, shadow_pts, size=128)
        t2 = perf_counter()

        t3 = perf_counter()
        new_scene = rasterize_scene([face], cam, region_names=region_names)
        t4 = perf_counter()
        new_shadow = shadow_visibility([face], light_pos, shadow_pts, size=128)
        t5 = perf_counter()

        old_scene_ms = (t1 - t0) * 1000.0
        old_shadow_ms = (t2 - t1) * 1000.0
        new_scene_ms = (t4 - t3) * 1000.0
        new_shadow_ms = (t5 - t4) * 1000.0
        old_total_ms = old_scene_ms + old_shadow_ms
        new_total_ms = new_scene_ms + new_shadow_ms
        speedup = old_total_ms / new_total_ms
        print(
            f"FLAME 9976 sphere: scene {old_scene_ms:.1f}ms -> {new_scene_ms:.1f}ms, "
            f"shadow128 {old_shadow_ms:.1f}ms -> {new_shadow_ms:.1f}ms, "
            f"total {old_total_ms:.1f}ms -> {new_total_ms:.1f}ms ({speedup:.1f}x)"
        )

        assert_scene_buffers_equal(new_scene, ref_scene)
        np.testing.assert_array_equal(new_shadow, ref_shadow)
        self.assertGreaterEqual(speedup, 3.0)

        # Also verify parity on 9976 sphere + cutout hair shell + transparent lens
        hair = replace(
            face, name="hair", is_face=False, seg_id=6,
            vertices_world=face.vertices_world * 1.05 + [0.0, 0.015, 0.0],
        )
        lens = plane(
            cam, 0.16, (90, 96, 166, 128), name="lens", is_face=False, seg_id=8, alpha=0.35,
        )
        alpha = {"hair": np.tile([0.0, 1.0], (16, 8))}
        scene_meshes = [face, hair, lens]
        expected_combo = _reference_rasterize_scene(
            scene_meshes, cam, alpha, region_names=region_names
        )
        actual_combo = rasterize_scene(
            scene_meshes, cam, alpha, region_names=region_names
        )
        assert_scene_buffers_equal(actual_combo, expected_combo)
        expected_combo_shadow = _reference_shadow_visibility(
            scene_meshes, light_pos, shadow_pts, size=128
        )
        actual_combo_shadow = shadow_visibility(
            scene_meshes, light_pos, shadow_pts, size=128
        )
        np.testing.assert_array_equal(actual_combo_shadow, expected_combo_shadow)


if __name__ == "__main__":
    unittest.main()
