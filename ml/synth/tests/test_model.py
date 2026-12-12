"""Synthetic-only tests for the face asset and topology contract."""

import copy
import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from ml.facemodel.lbs import evaluate_arrays, rodrigues
from ml.facemodel.nfm import read_nfm, write_nfm
from ml.synth.model import apply_nose_variation, evaluate_mesh, load_face_asset

FIXTURE = Path(__file__).resolve().parents[3] / "crates/facemodel/tests/fixtures/tiny42.nfm"
TINY42_HASH = "69e35ae4fbf15ffb"


def make_topology(nfm):
    """Build cylindrical UVs and small region sets without running Rust."""
    vertices = nfm.arrays["v_template"]
    faces = nfm.arrays["faces"].copy()
    n = len(vertices)
    u = 0.5 + np.arctan2(vertices[:, 0], vertices[:, 2]) / (2 * np.pi)
    v = 1 - (vertices[:, 1] - vertices[:, 1].min()) / np.ptp(vertices[:, 1])
    uv = np.column_stack((u, v)).tolist()
    source = list(range(n))
    for face_index, face in enumerate(nfm.arrays["faces"]):
        if np.ptp(u[face]) > 0.5:
            for corner, index in enumerate(face):
                if u[index] < 0.5:
                    faces[face_index, corner] = len(source)
                    source.append(int(index))
                    uv.append([1.0, float(v[index])])
    tip = int(np.argmax(vertices[:, 2]))
    # Also exercise a duplicated nose vertex, even though it is off the seam.
    face_index, corner = np.argwhere(nfm.arrays["faces"] == tip)[0]
    faces[face_index, corner] = len(source)
    source.append(tip)
    uv.append(uv[tip].copy())
    nearest = np.argsort(np.linalg.norm(vertices - vertices[tip], axis=1))[:7]
    nose = sorted(int(index) for index in nearest)
    return {
        "schema_version": 1,
        "model": {
            "source": nfm.source,
            "vertex_count": n,
            "face_count": len(faces),
            "template_hash": TINY42_HASH,
        },
        "axes": {"up": "+Y", "forward": "+Z", "left": "+X", "unit": "m"},
        "regions": {
            "scalp": [0, 1, 2],
            "nose": nose,
            "lips": [1, 2],
            "right_eye": [4],
            "face": list(range(n - 1)),
            "left_eye": [3],
        },
        "uv": {
            "method": "cylindrical-v0",
            "split_vertex_count": len(source),
            "source_vertex": source,
            "uv": uv,
            "faces": faces.tolist(),
        },
        "reference_vertices": {
            "nose_tip": tip,
            "chin": int(np.argmin(vertices[:, 1])),
            "left_eye": int(np.argmax(vertices[:, 0])),
            "right_eye": int(np.argmin(vertices[:, 0])),
            "custom_landmark": 1,
        },
    }


class FaceModelTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(prefix="synth-model-")
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.nfm = read_nfm(FIXTURE)
        self.topology = make_topology(self.nfm)
        self.topology_path = self.folder / "topology.json"
        self.asset = self.load_topology(self.topology)

    def load_topology(self, topology, nfm_path=FIXTURE):
        self.topology_path.write_text(json.dumps(topology), encoding="utf-8")
        return load_face_asset(nfm_path, self.topology_path)

    def assert_unit_normals(self, mesh):
        self.assertTrue(np.isfinite(mesh.normals_world).all())
        np.testing.assert_allclose(
            np.linalg.norm(mesh.normals_world, axis=1), 1, atol=1e-6, rtol=0
        )

    def test_loads_fixture_and_matches_rust_hash(self):
        asset = self.asset
        self.assertEqual(asset.template_hash, TINY42_HASH)
        self.assertEqual(asset.vertex_count, 222)
        self.assertEqual(asset.face_count, 440)
        self.assertGreater(asset.split_vertex_count, asset.vertex_count)
        self.assertEqual(asset.region_names, tuple(sorted(self.topology["regions"])))
        self.assertEqual(asset.reference_vertices, self.topology["reference_vertices"])
        for array in (asset.source_vertex, asset.split_faces):
            self.assertEqual(array.dtype, np.dtype("int32"))
        self.assertEqual(asset.split_uv.dtype, np.dtype("float64"))
        self.assertEqual(asset.vertex_region_id.dtype, np.dtype("uint8"))
        np.testing.assert_array_equal(
            asset.source_vertex[:asset.vertex_count], np.arange(asset.vertex_count)
        )
        np.testing.assert_array_equal(
            asset.source_vertex[asset.split_faces], self.nfm.arrays["faces"]
        )

    def test_hash_converts_f32_template_coordinates_to_f64(self):
        modified = copy.deepcopy(self.nfm)
        modified.arrays["v_template"] = modified.arrays["v_template"].astype(np.float32)
        path = self.folder / "float32.nfm"
        write_nfm(path, modified)
        topology = copy.deepcopy(self.topology)
        # FNV over each f32 coordinate promoted to f64 LE, followed by u32 faces.
        topology["model"]["template_hash"] = "ecfb9af1f2b82ecb"
        asset = self.load_topology(topology, path)
        self.assertEqual(asset.template_hash, "ecfb9af1f2b82ecb")
        self.assertEqual(asset.nfm.arrays["v_template"].dtype, np.dtype("float32"))

    def test_hash_rejects_modified_coordinates_and_face_order(self):
        for name in ("v_template", "faces"):
            with self.subTest(array=name):
                modified = copy.deepcopy(self.nfm)
                if name == "v_template":
                    modified.arrays[name][0, 0] += 1e-6
                else:
                    modified.arrays[name][0] = modified.arrays[name][0, ::-1]
                path = self.folder / f"modified-{name}.nfm"
                write_nfm(path, modified)
                with self.assertRaisesRegex(ValueError, "template_hash"):
                    self.load_topology(self.topology, path)

    def test_bad_contract_fields_raise_value_error(self):
        # Each case starts with a valid independent contract.
        cases = [
            (("schema_version",), 2),
            (("model", "template_hash"), "0000000000000000"),
            (("model", "vertex_count"), 223),
            (("model", "face_count"), 441),
            (("axes", "up"), "-Y"),
            (("axes", "forward"), "-Z"),
            (("axes", "left"), "-X"),
            (("axes", "unit"), "mm"),
            (("uv", "method"), "other"),
            (("uv", "split_vertex_count"), 221),
            (("uv", "source_vertex"), self.topology["uv"]["source_vertex"][:-1]),
            (("uv", "uv"), self.topology["uv"]["uv"][:-1]),
            (("uv", "faces"), self.topology["uv"]["faces"][:-1]),
            (("uv", "uv", 0), [0.5]),
            (("uv", "uv", 0), [float("nan"), 0.5]),
            (("uv", "uv", 0), [0.5, float("inf")]),
            (("uv", "uv", 0), [-0.01, 0.5]),
            (("uv", "uv", 0), [0.5, 1.01]),
            (("uv", "source_vertex", 0), 1),
            (("uv", "source_vertex", -1), 222),
            (("uv", "source_vertex", -1), -1),
            (("uv", "source_vertex", -1), 1.5),
            (("uv", "faces", 0, 0), self.asset.split_vertex_count),
            (("uv", "faces", 0, 0), 20),
            (("regions", "lips"), [222]),
            (("regions", "lips"), [2, 1]),
            (("regions", "lips"), [1, 1]),
            (("regions", "face"), []),
            (("regions", "right_eye"), [3]),
            (("reference_vertices", "custom_landmark"), 222),
            (("reference_vertices", "custom_landmark"), -1),
            (("reference_vertices", "custom_landmark"), True),
        ]
        for keys, value in cases:
            with self.subTest(keys=keys, value=value):
                topology = copy.deepcopy(self.topology)
                parent = topology
                for key in keys[:-1]:
                    parent = parent[key]
                parent[keys[-1]] = value
                with self.assertRaises(ValueError):
                    self.load_topology(topology)

    def test_missing_fields_and_malformed_json_raise_value_error(self):
        for key in self.topology:
            with self.subTest(key=key):
                topology = copy.deepcopy(self.topology)
                del topology[key]
                with self.assertRaises(ValueError):
                    self.load_topology(topology)
        self.topology_path.write_text("{", encoding="utf-8")
        with self.assertRaises(ValueError):
            load_face_asset(FIXTURE, self.topology_path)

    def test_region_ids_use_alphabetical_names_and_anatomical_priority(self):
        topology = copy.deepcopy(self.topology)
        topology["regions"] = {
            "scalp": [1, 2, 3, 4, 5, 7],
            "right_eye": [4],
            "nose": [1],
            "lips": [1, 2],
            "left_eye": [1, 2, 3],
            "face": list(range(7)),
        }
        asset = self.load_topology(topology)
        ids = {name: index + 1 for index, name in enumerate(asset.region_names)}
        expected = [ids[name] for name in ("face", "nose", "lips", "left_eye", "right_eye", "face", "face", "scalp")]
        np.testing.assert_array_equal(asset.vertex_region_id[:8], expected)
        self.assertEqual(asset.vertex_region_id[8], 0)
        mesh = evaluate_mesh(asset)
        np.testing.assert_array_equal(mesh.region_ids, asset.vertex_region_id[asset.source_vertex])

    def test_zero_parameters_preserve_template_order_uvs_and_references(self):
        mesh = evaluate_mesh(self.asset)
        expected = self.nfm.arrays["v_template"]
        np.testing.assert_allclose(mesh.vertices_world, expected[self.asset.source_vertex], atol=1e-14, rtol=0)
        np.testing.assert_allclose(mesh.vertices_world[:len(expected)], expected, atol=1e-14, rtol=0)
        np.testing.assert_array_equal(mesh.uv, self.asset.split_uv)
        np.testing.assert_array_equal(mesh.faces, self.asset.split_faces)
        self.assertTrue(np.all((mesh.uv >= 0) & (mesh.uv <= 1)))
        self.assertEqual(mesh.vertices_world.dtype, np.dtype("float64"))
        self.assertEqual(mesh.normals_world.dtype, np.dtype("float64"))
        self.assertEqual(mesh.joints_world.shape, (5, 3))
        np.testing.assert_allclose(mesh.joints_world, self.nfm.arrays["j_regressor"] @ expected, atol=1e-14)
        for name, index in self.asset.reference_vertices.items():
            np.testing.assert_array_equal(mesh.ref_points_world[name], mesh.vertices_world[index])
        self.assert_unit_normals(mesh)

    def test_normals_are_area_weighted_and_shared_across_seams(self):
        mesh = evaluate_mesh(self.asset)
        vertices = mesh.vertices_world[:self.asset.vertex_count]
        normals = np.zeros_like(vertices)
        for a, b, c in self.nfm.arrays["faces"]:
            area_normal = np.cross(vertices[b] - vertices[a], vertices[c] - vertices[a])
            normals[[a, b, c]] += area_normal
        normals /= np.linalg.norm(normals, axis=1, keepdims=True)
        np.testing.assert_allclose(mesh.normals_world, normals[self.asset.source_vertex], atol=1e-14)
        np.testing.assert_array_equal(mesh.normals_world, mesh.normals_world[self.asset.source_vertex])

    def test_nonzero_parameters_match_lbs(self):
        rng = np.random.default_rng(42)
        params = {
            "shape": rng.normal(0, 0.3, 10),
            "expression": rng.normal(0, 0.2, 5),
            "pose": rng.normal(0, 0.05, (5, 3)),
            "translation": np.array([0.01, -0.02, 0.03]),
        }
        expected = evaluate_arrays(self.nfm.arrays, **params)
        mesh = evaluate_mesh(self.asset, **params)
        np.testing.assert_allclose(mesh.vertices_world, expected["vertices"][self.asset.source_vertex], atol=1e-14)
        np.testing.assert_allclose(mesh.joints_world, expected["joints"], atol=1e-14)
        self.assert_unit_normals(mesh)

    def test_root_rotation_rotates_normals_and_translation_only_moves_positions(self):
        neutral = evaluate_mesh(self.asset)
        pose = np.zeros((5, 3))
        pose[0] = [0.1, -0.2, 0.3]
        rotation = rodrigues(pose[0])
        translation = np.array([0.03, 0.02, -0.01])
        mesh = evaluate_mesh(self.asset, pose=pose, translation=translation)
        pivot = neutral.joints_world[0]
        expected = (neutral.vertices_world - pivot) @ rotation.T + pivot + translation
        np.testing.assert_allclose(mesh.vertices_world, expected, atol=1e-14)
        np.testing.assert_allclose(mesh.normals_world, neutral.normals_world @ rotation.T, atol=1e-14)

    def test_invalid_parameter_shapes_and_nonfinite_values(self):
        for params in (
            {"shape": np.zeros(9)},
            {"expression": np.zeros((5, 1))},
            {"pose": np.zeros(15)},
            {"translation": np.zeros((1, 3))},
            {"translation": [0, 0, float("nan")]},
        ):
            with self.subTest(params=params), self.assertRaises(ValueError):
                evaluate_mesh(self.asset, **params)

    def test_nose_variation_is_local_smooth_and_updates_references_and_normals(self):
        mesh = evaluate_mesh(self.asset)
        before_vertices = mesh.vertices_world.copy()
        before_normals = mesh.normals_world.copy()
        changed = apply_nose_variation(self.asset, mesh, {"projection_m": 0.004, "width_scale": 1.1})
        nose_id = self.asset.region_names.index("nose") + 1
        mask = mesh.region_ids == nose_id
        np.testing.assert_array_equal(changed.vertices_world[~mask], mesh.vertices_world[~mask])
        np.testing.assert_array_equal(changed.vertices_world[:, 1], mesh.vertices_world[:, 1])
        np.testing.assert_array_equal(mesh.vertices_world, before_vertices)
        np.testing.assert_array_equal(mesh.normals_world, before_normals)
        delta_z = changed.vertices_world[mask, 2] - mesh.vertices_world[mask, 2]
        self.assertTrue(np.all(delta_z > 0))
        self.assertTrue(np.all(delta_z <= 0.004 + 1e-15))
        self.assertGreater(np.ptp(delta_z), 0)
        tip = self.asset.reference_vertices["nose_tip"]
        self.assertAlmostEqual(changed.vertices_world[tip, 2] - mesh.vertices_world[tip, 2], 0.004)
        center_x = mesh.vertices_world[:self.asset.vertex_count][mask[:self.asset.vertex_count], 0].mean()
        before_width = np.abs(mesh.vertices_world[mask, 0] - center_x)
        after_width = np.abs(changed.vertices_world[mask, 0] - center_x)
        self.assertTrue(np.all(after_width >= before_width - 1e-15))
        self.assertTrue(np.any(after_width > before_width + 1e-12))
        self.assert_unit_normals(changed)
        self.assertFalse(np.allclose(changed.normals_world, mesh.normals_world))
        np.testing.assert_array_equal(changed.vertices_world, changed.vertices_world[self.asset.source_vertex])
        np.testing.assert_array_equal(changed.normals_world, changed.normals_world[self.asset.source_vertex])
        for name, index in self.asset.reference_vertices.items():
            np.testing.assert_array_equal(changed.ref_points_world[name], changed.vertices_world[index])
        for name in ("uv", "faces", "region_ids", "joints_world"):
            np.testing.assert_array_equal(getattr(changed, name), getattr(mesh, name))

    def test_nose_projection_and_width_can_be_varied_independently(self):
        mesh = evaluate_mesh(self.asset)
        projected = apply_nose_variation(self.asset, mesh, {"projection_m": -0.004})
        np.testing.assert_array_equal(projected.vertices_world[:, :2], mesh.vertices_world[:, :2])
        self.assertTrue(np.any(projected.vertices_world[:, 2] < mesh.vertices_world[:, 2]))
        narrowed = apply_nose_variation(self.asset, mesh, {"width_scale": 0.9})
        np.testing.assert_array_equal(narrowed.vertices_world[:, 1:], mesh.vertices_world[:, 1:])
        self.assertTrue(np.any(narrowed.vertices_world[:, 0] != mesh.vertices_world[:, 0]))

    def test_missing_nose_tip_is_identity(self):
        topology = copy.deepcopy(self.topology)
        del topology["reference_vertices"]["nose_tip"]
        asset = self.load_topology(topology)
        mesh = evaluate_mesh(asset)
        self.assertIs(apply_nose_variation(asset, mesh, {"projection_m": 0.004, "width_scale": 1.1}), mesh)

    def test_empty_or_missing_nose_and_neutral_params_are_identity(self):
        mesh = evaluate_mesh(self.asset)
        for params in ({}, {"projection_m": 0, "width_scale": 1}):
            self.assertIs(apply_nose_variation(self.asset, mesh, params), mesh)
        for empty in (True, False):
            topology = copy.deepcopy(self.topology)
            if empty:
                topology["regions"]["nose"] = []
            else:
                del topology["regions"]["nose"]
            asset = self.load_topology(topology)
            mesh = evaluate_mesh(asset)
            self.assertIs(apply_nose_variation(asset, mesh, {"projection_m": 0.004}), mesh)

    def test_nonfinite_nose_parameters_are_rejected(self):
        mesh = evaluate_mesh(self.asset)
        for params in ({"projection_m": float("nan")}, {"width_scale": float("inf")}, {"width_scale": 0}):
            with self.subTest(params=params), self.assertRaises(ValueError):
                apply_nose_variation(self.asset, mesh, params)
