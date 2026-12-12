"""Accessory geometry contracts on the tiny42 fixture, without external assets."""

import copy
import json
import unittest
from dataclasses import fields, replace
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter
from types import SimpleNamespace

import numpy as np

from ml.facemodel.nfm import read_nfm
from ml.synth.accessories import (
    assemble_scene,
    build_clothing_mesh,
    build_glasses_meshes,
    build_hair_shell,
    build_hat_mesh,
)
from ml.synth.model import evaluate_mesh, load_face_asset
from ml.synth.sampling import sample_params_v2
from ml.synth.scene import SEG_CLASSES
from ml.synth.tests.test_model import FIXTURE, make_topology


def components(mesh):
    """Find connected vertex sets so lens placement tests do not depend on order."""
    neighbours = [set() for _ in mesh.vertices_world]
    for triangle in mesh.faces:
        for vertex in triangle:
            neighbours[vertex].update(triangle)
    unseen = set(range(len(neighbours)))
    result = []
    while unseen:
        pending = [unseen.pop()]
        found = set(pending)
        while pending:
            for other in neighbours[pending.pop()] & unseen:
                unseen.remove(other)
                found.add(other)
                pending.append(other)
        result.append(np.array(sorted(found)))
    return result


class AccessoriesTests(unittest.TestCase):
    def setUp(self):
        self.nfm = read_nfm(FIXTURE)
        self.topology = make_topology(self.nfm)
        temporary = TemporaryDirectory(prefix="synth-accessories-")
        self.addCleanup(temporary.cleanup)
        self.topology_path = Path(temporary.name) / "topology.json"
        self.asset = self.load_topology(self.topology)
        self.mesh = evaluate_mesh(self.asset)
        sampled = sample_params_v2(np.random.default_rng(1), 0, 10, 5, 5,
                                   SimpleNamespace(val_modulus=10))
        self.params = replace(
            sampled,
            hair_params={**sampled.hair_params, "enabled": 1.0},
            glasses_params={**sampled.glasses_params, "enabled": 1.0},
            hat_params={**sampled.hat_params, "enabled": 1.0},
            clothing_enabled=True,
        )

    def load_topology(self, topology):
        self.topology_path.write_text(json.dumps(topology), encoding="utf-8")
        return load_face_asset(FIXTURE, self.topology_path)

    def assemble(self, params=None, asset=None, mesh=None):
        return assemble_scene(asset or self.asset, mesh or self.mesh,
                              np.random.default_rng(42), params or self.params)

    def assert_geometry(self, mesh):
        self.assertGreater(len(mesh.vertices_world), 0)
        self.assertGreater(len(mesh.faces), 0)
        for name in ("vertices_world", "normals_world", "uv"):
            self.assertTrue(np.isfinite(getattr(mesh, name)).all(), name)
            self.assertEqual(getattr(mesh, name).dtype, np.dtype("float64"))
        self.assertEqual(mesh.faces.dtype, np.dtype("int32"))
        self.assertEqual(mesh.region_ids.dtype, np.dtype("uint8"))
        self.assertTrue(np.all((mesh.uv >= 0) & (mesh.uv <= 1)))
        self.assertTrue(np.all(mesh.faces >= 0))
        self.assertTrue(np.all(mesh.faces < len(mesh.vertices_world)))
        np.testing.assert_allclose(np.linalg.norm(mesh.normals_world, axis=1),
                                   1, atol=1e-6, rtol=0)
        triangles = mesh.vertices_world[mesh.faces]
        area = np.cross(triangles[:, 1] - triangles[:, 0],
                        triangles[:, 2] - triangles[:, 0])
        self.assertTrue(np.all(np.linalg.norm(area, axis=1) > 1e-14))
        # Winding and shading normals must agree, including crown and tube seams.
        agreement = np.sum(area * mesh.normals_world[mesh.faces].mean(axis=1), axis=1)
        self.assertTrue(np.all(agreement > 0))
        if not mesh.is_face:
            np.testing.assert_array_equal(mesh.region_ids, 0)
            # Check the camera-facing surface; back faces of a closed shell
            # necessarily point away from a frontal camera.
            front = mesh.normals_world[:, 2] > 0.5
            self.assertTrue(front.any())
            camera = mesh.vertices_world.mean(axis=0) + [0, 0, 3]
            facing = np.sum(mesh.normals_world[front]
                            * (camera - mesh.vertices_world[front]), axis=1)
            self.assertGreater(np.mean(facing > 0), 0.9)

    def lens_centers(self, lens):
        centers = np.array([lens.vertices_world[c].mean(axis=0) for c in components(lens)])
        self.assertEqual(len(centers), 2)
        return centers[np.argsort(centers[:, 0])]

    def assert_lenses_in_front(self, lens, eyes):
        actual = self.lens_centers(lens)
        eyes = np.array(sorted(eyes, key=lambda p: p[0]))
        np.testing.assert_allclose(actual[:, :2], eyes[:, :2], atol=1e-12)
        self.assertTrue(np.all(actual[:, 2] > eyes[:, 2] + 0.010))
        self.assertTrue(np.all(actual[:, 2] < eyes[:, 2] + 0.015))
        # Equal offsets and opposite XY displacements about the eye midpoint.
        np.testing.assert_allclose(actual.mean(axis=0)[:2], eyes.mean(axis=0)[:2], atol=1e-12)
        np.testing.assert_allclose(actual[1] - actual[0], eyes[1] - eyes[0], atol=1e-12)

    def test_assembly_order_segmentation_and_all_styles(self):
        for style in range(3):
            params = replace(
                self.params,
                hair_params={**self.params.hair_params, "style": style},
                glasses_params={**self.params.glasses_params, "style": style},
                hat_params={**self.params.hat_params, "style": style},
            )
            with self.subTest(style=style):
                meshes = self.assemble(params)
                self.assertEqual([m.name for m in meshes],
                                 ["face", "hair", "glasses_frame", "glasses_lens",
                                  "hat", "clothing"])
                self.assertEqual([m.seg_id for m in meshes], [1, 6, 8, 8, 10, 9])
                self.assertEqual([m.is_face for m in meshes], [True] + [False] * 5)
                self.assertEqual(SEG_CLASSES[meshes[4].seg_id], "occluder")
                for mesh in meshes:
                    with self.subTest(mesh=mesh.name):
                        self.assert_geometry(mesh)

    def test_hair_selects_upper_regions_and_offsets_along_normals(self):
        params = {**self.params.hair_params, "offset_m": 0.006, "length_m": 0.04}
        height = np.ptp(self.mesh.vertices_world[:, 1])
        eye_y = max(self.mesh.ref_points_world[n][1] for n in ("left_eye", "right_eye"))
        line = eye_y + max(0.012, 0.1 * height)
        ids = {n: i + 1 for i, n in enumerate(self.asset.region_names)}
        allowed = (self.mesh.region_ids == ids["scalp"]) | (
            (self.mesh.region_ids == ids["face"]) & (self.mesh.vertices_world[:, 1] > line)
        )
        triangles = self.mesh.faces[np.all(allowed[self.mesh.faces], axis=1)]
        indices, expected_faces = np.unique(triangles, return_inverse=True)
        hair = build_hair_shell(self.asset, self.mesh, np.random.default_rng(1), params)
        np.testing.assert_array_equal(hair.faces, expected_faces.reshape(-1, 3))
        delta = hair.vertices_world - self.mesh.vertices_world[indices]
        normals = self.mesh.normals_world[indices]
        np.testing.assert_allclose(np.cross(delta, normals), 0, atol=1e-15)
        lengths = np.sum(delta * normals, axis=1)
        self.assertTrue(np.all(lengths >= params["offset_m"] - 1e-12))
        self.assertTrue(np.all(lengths <= params["offset_m"] + params["length_m"] + 1e-12))
        self.assertGreater(np.ptp(lengths), 0.01)
        self.assertGreater(np.ptp(hair.uv[:, 0]), 0.8)
        self.assertFalse(np.allclose(hair.uv, self.mesh.uv[indices]))
        np.testing.assert_allclose(hair.albedo_rgb, [params[f"color_{c}"] for c in "rgb"])

    def test_glasses_placement_materials_and_backward_temples(self):
        eyes = [self.mesh.ref_points_world[n] for n in ("left_eye", "right_eye")]
        for style in range(3):
            with self.subTest(style=style):
                params = {**self.params.glasses_params, "style": style, "lens_alpha": 0.65,
                          "tint_r": 0.1, "tint_g": 0.2, "tint_b": 0.3}
                frame, lens = build_glasses_meshes(self.asset, self.mesh,
                                                  np.random.default_rng(1), params)
                self.assert_lenses_in_front(lens, eyes)
                self.assertEqual(lens.alpha, 0.65)
                self.assertEqual(lens.albedo_rgb, (0.1, 0.2, 0.3))
                np.testing.assert_allclose(lens.normals_world, np.tile([0, 0, 1],
                                                                      (len(lens.uv), 1)))
                self.assertLess(frame.vertices_world[:, 2].min(), min(e[2] for e in eyes) - 0.05)
                if style == 2:
                    self.assertGreater(frame.vertices_world[:, 1].min(), eyes[0][1] - 0.01)
                else:
                    self.assertLess(frame.vertices_world[:, 1].min(), eyes[0][1] - 0.01)

    def test_missing_eye_references_use_region_centers(self):
        asset = replace(self.asset, reference_vertices={})
        mesh = replace(self.mesh, ref_points_world={})
        eyes = [np.unique(mesh.vertices_world[mesh.region_ids == asset.region_names.index(n) + 1],
                          axis=0).mean(axis=0) for n in ("left_eye", "right_eye")]
        _, lens = build_glasses_meshes(asset, mesh, np.random.default_rng(1),
                                       self.params.glasses_params)
        self.assert_lenses_in_front(lens, eyes)

    def test_asset_vertex_references_work_without_evaluated_reference_points(self):
        mesh = replace(self.mesh, ref_points_world={})
        _, lens = build_glasses_meshes(self.asset, mesh, np.random.default_rng(1),
                                       self.params.glasses_params)
        self.assert_lenses_in_front(lens, [self.mesh.vertices_world[self.asset.reference_vertices[n]]
                                         for n in ("left_eye", "right_eye")])

    def test_anatomical_topology_and_missing_regions(self):
        topology = copy.deepcopy(self.topology)
        vertices = self.nfm.arrays["v_template"]
        topology["regions"]["neck"] = np.flatnonzero(vertices[:, 1] < -0.06).tolist()
        topology["regions"]["face"] = np.flatnonzero(
            (vertices[:, 1] >= -0.06) & (vertices[:, 1] < 0.075)).tolist()
        topology["regions"]["scalp"] = np.flatnonzero(vertices[:, 1] >= 0.075).tolist()
        for name, x in (("left_eye", 0.045), ("right_eye", -0.045)):
            index = int(np.argmin(np.linalg.norm(vertices - [x, 0.028, 0.07], axis=1)))
            topology["regions"][name] = [index]
            topology["reference_vertices"][name] = index
        anatomical = self.load_topology(topology)
        for asset, mesh in (
            (anatomical, evaluate_mesh(anatomical)),
            (replace(self.asset, region_names=(), reference_vertices={}),
             replace(self.mesh, region_ids=np.zeros_like(self.mesh.region_ids), ref_points_world={})),
        ):
            with self.subTest(regions=asset.region_names):
                meshes = self.assemble(asset=asset, mesh=mesh)
                self.assertEqual(len(meshes), 6)
                for item in meshes[1:]:
                    self.assert_geometry(item)
                clothing = meshes[-1]
                self.assertLess(clothing.vertices_world[:, 1].max(), mesh.vertices_world[:, 1].min())
                if "left_eye" in mesh.ref_points_world:
                    self.assert_lenses_in_front(meshes[3], [mesh.ref_points_world[n]
                                                          for n in ("left_eye", "right_eye")])

    def test_hat_styles_and_clothing_fit(self):
        hats = [build_hat_mesh(self.asset, self.mesh, np.random.default_rng(1),
                               {"enabled": 1, "style": style, "height_m": 0.06})
                for style in range(3)]
        self.assertGreater(hats[1].vertices_world[:, 1].max(), hats[0].vertices_world[:, 1].max())
        self.assertGreater(hats[0].vertices_world[:, 2].max(), hats[2].vertices_world[:, 2].max())
        self.assertAlmostEqual(np.ptp(hats[2].vertices_world[:, 1]), 0.035)
        for hat in hats[:2]:
            self.assertGreater(hat.vertices_world[:, 1].max(), self.mesh.vertices_world[:, 1].max())
        self.assertGreaterEqual(hats[2].vertices_world[:, 1].max(),
                                self.mesh.vertices_world[:, 1].max() - 1e-12)
        clothing = build_clothing_mesh(self.mesh, np.random.default_rng(1))
        self.assertLess(clothing.vertices_world[:, 1].max(), self.mesh.vertices_world[:, 1].min())
        self.assertGreater(np.ptp(clothing.vertices_world[:, 0]), np.ptp(self.mesh.vertices_world[:, 0]))

    def test_disabled_accessories_are_absent_and_threshold_is_half(self):
        for enabled in (0.0, 0.49):
            with self.subTest(enabled=enabled):
                params = replace(self.params, hair_params={"enabled": enabled},
                                 glasses_params={"enabled": enabled},
                                 hat_params={"enabled": enabled}, clothing_enabled=False)
                meshes = self.assemble(params)
                self.assertEqual([m.name for m in meshes], ["face"])
                self.assertIsNone(build_hair_shell(self.asset, self.mesh, None, params.hair_params))
                self.assertEqual(build_glasses_meshes(self.asset, self.mesh, None,
                                                      params.glasses_params), [])
                self.assertIsNone(build_hat_mesh(self.asset, self.mesh, None, params.hat_params))
        params = replace(self.params, hair_params={"enabled": 0.5},
                         glasses_params={"enabled": 0.5}, hat_params={"enabled": 0.5})
        self.assertEqual(len(self.assemble(params)), 6)

    def test_determinism_and_inputs_are_unchanged(self):
        before_mesh = copy.deepcopy(self.mesh)
        before_params = copy.deepcopy(self.params)
        first, second = self.assemble(), self.assemble()
        for a, b in zip(first, second):
            for field in fields(a):
                if isinstance(getattr(a, field.name), np.ndarray):
                    np.testing.assert_array_equal(getattr(a, field.name), getattr(b, field.name))
                else:
                    self.assertEqual(getattr(a, field.name), getattr(b, field.name))
        for name in ("vertices_world", "normals_world", "faces", "uv", "region_ids"):
            np.testing.assert_array_equal(getattr(self.mesh, name), getattr(before_mesh, name))
        for name, point in self.mesh.ref_points_world.items():
            np.testing.assert_array_equal(point, before_mesh.ref_points_world[name])
        for name in ("hair_params", "glasses_params", "hat_params"):
            self.assertEqual(getattr(self.params, name), getattr(before_params, name))

    def test_accessories_follow_evaluated_translation(self):
        offset = np.array([0.03, -0.02, 0.04])
        moved = evaluate_mesh(self.asset, translation=offset)
        for original, translated in zip(self.assemble(), self.assemble(mesh=moved)):
            with self.subTest(mesh=original.name):
                np.testing.assert_allclose(translated.vertices_world, original.vertices_world + offset,
                                           atol=1e-12)
                np.testing.assert_allclose(translated.normals_world, original.normals_world, atol=1e-12)
                np.testing.assert_array_equal(translated.faces, original.faces)

    def test_assemble_scene_takes_less_than_half_a_second(self):
        start = perf_counter()
        meshes = self.assemble()
        elapsed = perf_counter() - start
        self.assertEqual(len(meshes), 6)
        self.assertLess(elapsed, 0.5)


if __name__ == "__main__":
    unittest.main()
