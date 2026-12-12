"""Analytic rasterization checks and synthetic NFM integration/performance."""

import json
import unittest
from dataclasses import fields, replace
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter

import numpy as np

from ml.facemodel.nfm import read_nfm
from ml.synth.camera import (
    PhoneCamera,
    build_phone_camera,
    project_points,
    world_to_camera,
)
from ml.synth.model import EvaluatedMesh, evaluate_mesh, load_face_asset
from ml.synth.raster import rasterize_mesh
from ml.synth.tests.test_model import FIXTURE, make_topology


def camera(width=64, height=64):
    return PhoneCamera(
        fx=64.0, fy=64.0, cx=width / 2, cy=height / 2,
        width=width, height=height, rotation=np.eye(3), translation=np.zeros(3),
        k1=0.0, k2=0.0, focal_eq_mm=36.0,
    )


def screen_mesh(cam, pixels, depths, faces, uv=None, normals=None, regions=None):
    """Construct a world mesh from prescribed undistorted screen coordinates."""
    pixels = np.asarray(pixels, dtype=np.float64)
    z = np.broadcast_to(np.asarray(depths, dtype=np.float64), (len(pixels),))
    camera_points = np.column_stack((
        (pixels[:, 0] - cam.cx) / cam.fx * z,
        (pixels[:, 1] - cam.cy) / cam.fy * z, z,
    ))
    if normals is None:
        normals = np.tile([0.0, 0.0, -1.0], (len(pixels), 1))
    return EvaluatedMesh(
        vertices_world=(camera_points - cam.translation) @ cam.rotation,
        normals_world=np.asarray(normals, dtype=np.float64) @ cam.rotation,
        uv=np.zeros((len(pixels), 2)) if uv is None else np.asarray(uv, dtype=np.float64),
        faces=np.asarray(faces, dtype=np.int32).reshape(-1, 3),
        region_ids=np.ones(len(pixels), dtype=np.uint8) if regions is None else np.asarray(regions, dtype=np.uint8),
        ref_points_world={}, joints_world=np.empty((0, 3)),
    )


class RasterTests(unittest.TestCase):
    def setUp(self):
        self.cam = camera()
        self.square = screen_mesh(
            self.cam, [[16, 16], [16, 48], [48, 48], [48, 16]], 0.5,
            [[0, 1, 2], [0, 2, 3]], uv=[[0, 0], [0, 1], [1, 1], [1, 0]],
        )

    def assert_same_buffers(self, a, b):
        for field in fields(a):
            np.testing.assert_array_equal(getattr(a, field.name), getattr(b, field.name))

    def test_square_coverage_depth_normals_uv_and_background(self):
        result = rasterize_mesh(self.square, self.cam)
        expected = np.zeros((64, 64), dtype=bool)
        expected[16:48, 16:48] = True
        np.testing.assert_array_equal(result.mask, expected)
        np.testing.assert_allclose(result.depth[expected], 0.5, atol=1e-4, rtol=0)
        np.testing.assert_allclose(np.linalg.norm(result.cam_normal[expected], axis=1), 1, atol=1e-5, rtol=0)
        self.assertTrue((result.cam_normal[expected, 2] < 0).all())
        rows, cols = np.nonzero(expected)
        np.testing.assert_allclose(result.uv[expected], np.column_stack(((cols + 0.5 - 16) / 32, (rows + 0.5 - 16) / 32)), atol=1e-7)
        self.assertTrue(((result.uv[expected] >= 0) & (result.uv[expected] <= 1)).all())
        for name, dtype, tail in (
            ("mask", np.bool_, ()), ("depth", np.float32, ()),
            ("cam_normal", np.float32, (3,)), ("uv", np.float32, (2,)),
            ("region_id", np.uint8, ()), ("face_id", np.int32, ()),
        ):
            array = getattr(result, name)
            self.assertEqual(array.shape, (64, 64) + tail)
            self.assertEqual(array.dtype, np.dtype(dtype))
            np.testing.assert_array_equal(array[~expected], -1 if name == "face_id" else 0)

    def test_nearer_face_wins_in_both_orders_even_below_float32_precision(self):
        pixels = [[12, 12], [12, 52], [52, 12]] * 2
        for depths in ((0.7, 0.3), (0.3, 0.7), (0.5, 0.5 - 1e-9)):
            with self.subTest(depths=depths):
                mesh = screen_mesh(self.cam, pixels, np.repeat(depths, 3), [[0, 1, 2], [3, 4, 5]], regions=[1] * 3 + [2] * 3)
                result = rasterize_mesh(mesh, self.cam)
                winner = int(np.argmin(depths))
                self.assertTrue(result.mask.any())
                np.testing.assert_array_equal(result.face_id[result.mask], winner)
                np.testing.assert_array_equal(result.region_id[result.mask], winner + 1)
                np.testing.assert_allclose(result.depth[result.mask], min(depths), atol=1e-4, rtol=0)

    def test_equal_depth_and_shared_edge_choose_smaller_face_id(self):
        mesh = replace(self.square, faces=np.array([[0, 1, 2], [0, 1, 2]], dtype=np.int32))
        result = rasterize_mesh(mesh, self.cam)
        np.testing.assert_array_equal(result.face_id[result.mask], 0)
        square = rasterize_mesh(self.square, self.cam)
        np.testing.assert_array_equal(square.face_id[np.arange(16, 48), np.arange(16, 48)], 0)

    def test_backface_culling_uses_winding_and_preserves_normal_direction(self):
        # Camera -Z outward normals agree with negative cross-product z.
        points = world_to_camera(self.cam, self.square.vertices_world)
        geometric = np.cross(points[1] - points[0], points[2] - points[0])
        self.assertLess(geometric[2], 0)
        self.assertTrue(rasterize_mesh(self.square, self.cam).mask.any())
        back = replace(self.square, faces=self.square.faces[:, ::-1], normals_world=-self.square.normals_world)
        self.assertFalse(rasterize_mesh(back, self.cam, cull_backface=True).mask.any())
        result = rasterize_mesh(back, self.cam, cull_backface=False)
        self.assertTrue(result.mask.any())
        self.assertTrue((result.cam_normal[result.mask, 2] > 0).all())

    def test_perspective_correct_depth_uv_normals_and_region(self):
        normals = np.array([[0, 0, -1], [0.6, 0, -0.8], [0, 0.8, -0.6]])
        mesh = screen_mesh(self.cam, [[8.5, 8.5], [8.5, 48.5], [48.5, 8.5]], [0.2, 0.8, 0.4], [[0, 1, 2]], uv=[[0, 0], [0, 1], [1, 0]], normals=normals, regions=[3, 7, 9])
        result = rasterize_mesh(mesh, self.cam)
        # Pixel (row=30,col=12): affine weights .35,.55,.10 would pick region
        # 7, whereas perspective weights pick the much closer first corner.
        weights = np.array([0.35, 0.55, 0.10]) / [0.2, 0.8, 0.4]
        depth = 1 / weights.sum()
        weights /= weights.sum()
        self.assertAlmostEqual(float(result.depth[30, 12]), depth, delta=1e-4)
        np.testing.assert_allclose(result.uv[30, 12], weights @ mesh.uv, atol=1e-7)
        expected_normal = weights @ normals
        expected_normal /= np.linalg.norm(expected_normal)
        np.testing.assert_allclose(result.cam_normal[30, 12], expected_normal, atol=1e-7)
        self.assertEqual(result.region_id[30, 12], 3)
        for corner, (col, row) in enumerate(((8, 8), (8, 48), (48, 8))):
            self.assertTrue(result.mask[row, col])
            np.testing.assert_allclose(result.uv[row, col], mesh.uv[corner], atol=1e-7)
            self.assertAlmostEqual(float(result.depth[row, col]), [0.2, 0.8, 0.4][corner], delta=1e-4)
        np.testing.assert_allclose(np.linalg.norm(result.cam_normal[result.mask], axis=1), 1, atol=1e-5, rtol=0)

    def test_projection_matches_camera_at_vertex_pixel_centers(self):
        # Nontrivial extrinsics, non-square pixels, off-center principal point.
        cam = replace(build_phone_camera([0.2, 0.1, 0.6], [0, 0, 0], [0, 1, 0], 71, 59, 35), fx=80.0, fy=67.0, cx=34.25, cy=28.75)
        pixels = np.array([[10.5, 11.5], [10.5, 43.5], [52.5, 11.5]])
        mesh = screen_mesh(cam, pixels, [0.4, 0.6, 0.8], [[0, 1, 2]], uv=[[0, 0], [0, 1], [1, 0]])
        before = {field.name: getattr(mesh, field.name).copy() for field in fields(mesh) if isinstance(getattr(mesh, field.name), np.ndarray)}
        projected, depth, valid = project_points(cam, mesh.vertices_world)
        self.assertTrue(valid.all())
        np.testing.assert_allclose(projected, pixels, atol=1e-12, rtol=0)
        result = rasterize_mesh(mesh, cam)
        for i, pixel in enumerate(projected):
            col, row = np.rint(pixel - 0.5).astype(int)
            self.assertTrue(result.mask[row, col])
            np.testing.assert_allclose(result.uv[row, col], mesh.uv[i], atol=1e-6)
            self.assertAlmostEqual(float(result.depth[row, col]), depth[i], delta=1e-4)
            np.testing.assert_allclose(result.cam_normal[row, col], [0, 0, -1], atol=1e-6)
        for name, original in before.items():
            np.testing.assert_array_equal(getattr(mesh, name), original)
        # The rasterizer must ignore optics even when the camera carries them.
        self.assert_same_buffers(result, rasterize_mesh(mesh, replace(cam, k1=0.08, k2=-0.02)))

    def test_near_rejects_whole_triangle_without_clipping(self):
        for z in (-1.0, 0.0, 0.05, 0.051):
            with self.subTest(z=z):
                mesh = screen_mesh(self.cam, [[12, 12], [12, 52], [52, 12]], [z, 0.3, 0.3], [[0, 1, 2]])
                result = rasterize_mesh(mesh, self.cam)
                self.assertEqual(bool(result.mask.any()), z > 0.05)
                if z <= 0.05:
                    for field in fields(result):
                        np.testing.assert_array_equal(getattr(result, field.name), -1 if field.name == "face_id" else 0)

    def test_degenerate_empty_offscreen_and_partial_screen_triangles(self):
        for pixels, faces in (
            ([[10, 10], [20, 20], [30, 30]], [[0, 1, 2]]),
            ([[100, 10], [100, 30], [130, 10]], [[0, 1, 2]]),
            ([], []),
        ):
            with self.subTest(pixels=pixels):
                mesh = screen_mesh(self.cam, np.asarray(pixels).reshape(-1, 2), 0.5, faces)
                self.assertFalse(rasterize_mesh(mesh, self.cam).mask.any())
        mesh = screen_mesh(self.cam, [[-20, -20], [-20, 100], [100, -20]], 0.5, [[0, 1, 2]])
        result = rasterize_mesh(mesh, self.cam)
        rows, cols = np.indices((64, 64))
        np.testing.assert_array_equal(result.mask, rows + cols + 1 <= 80)

    def test_invalid_near_is_rejected(self):
        for near in (-0.1, np.inf, np.nan):
            with self.subTest(near=near), self.assertRaises(ValueError):
                rasterize_mesh(self.square, self.cam, near=near)


class RasterIntegrationTests(unittest.TestCase):
    def test_tiny42_front_render_regions_outward_winding_and_speed(self):
        nfm = read_nfm(FIXTURE)
        with TemporaryDirectory(prefix="synth-raster-") as folder:
            topology_path = Path(folder) / "topology.json"
            topology_path.write_text(json.dumps(make_topology(nfm)), encoding="utf-8")
            asset = load_face_asset(FIXTURE, topology_path)
            mesh = evaluate_mesh(asset)
        cam = build_phone_camera([0, 0, 0.5], [0, 0, 0], [0, 1, 0], 256, 256, 36)
        start = perf_counter()
        result = rasterize_mesh(mesh, cam)
        elapsed = perf_counter() - start
        self.assertLess(elapsed, 1.0, f"tiny42 ({len(mesh.faces)} triangles): {elapsed:.3f}s")
        self.assertGreater(result.mask.sum(), 0)
        self.assertGreater(len(np.unique(result.region_id[result.mask])), 1)
        np.testing.assert_allclose(np.linalg.norm(result.cam_normal[result.mask], axis=1), 1, atol=1e-5, rtol=0)
        self.assertTrue((result.cam_normal[result.mask, 2] < 0).all())
        # Establish the winding convention from actual model geometry, rather
        # than assigning normals by hand. Rotation preserves cross products.
        camera_vertices = world_to_camera(cam, mesh.vertices_world)
        triangles = camera_vertices[mesh.faces[np.unique(result.face_id[result.mask])]]
        geometric = np.cross(triangles[:, 1] - triangles[:, 0], triangles[:, 2] - triangles[:, 0])
        self.assertTrue((geometric[:, 2] < 0).all())
        self.assertTrue((np.sum(geometric * triangles.mean(axis=1), axis=1) < 0).all())

    def test_flame_scale_synthetic_mesh_speed(self):
        # 71x71 grid: 5041 vertices / 9800 small, visible triangles. This tests
        # the requested scale without FLAME assets or any external data.
        cam = camera(256, 256)
        x, y = np.meshgrid(np.linspace(8, 248, 71), np.linspace(8, 248, 71))
        indices = np.arange(71 * 71).reshape(71, 71)
        a = indices[:-1, :-1].ravel()
        b = indices[1:, :-1].ravel()
        c = indices[1:, 1:].ravel()
        d = indices[:-1, 1:].ravel()
        faces = np.concatenate((np.column_stack((a, b, c)), np.column_stack((a, c, d))))
        mesh = screen_mesh(cam, np.column_stack((x.ravel(), y.ravel())), 0.5, faces)
        start = perf_counter()
        result = rasterize_mesh(mesh, cam)
        elapsed = perf_counter() - start
        self.assertLess(elapsed, 3.0, f"{len(mesh.faces)} triangles: {elapsed:.3f}s")
        self.assertEqual(int(result.mask.sum()), 240 * 240)


if __name__ == "__main__":
    unittest.main()
