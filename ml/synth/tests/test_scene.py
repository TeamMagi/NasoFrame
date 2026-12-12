"""Tests for scene mesh types using the tiny42 face fixture."""

import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from ml.facemodel.nfm import read_nfm
from ml.synth.model import evaluate_mesh, load_face_asset
from ml.synth.scene import SEG_CLASSES, SceneMesh, face_scene_mesh
from ml.synth.tests.test_model import FIXTURE, make_topology


class SceneMeshTests(unittest.TestCase):
    def setUp(self):
        self.nfm = read_nfm(FIXTURE)
        topology = make_topology(self.nfm)
        self.temporary = TemporaryDirectory(prefix="synth-scene-")
        self.addCleanup(self.temporary.cleanup)
        topology_path = Path(self.temporary.name) / "topology.json"
        topology_path.write_text(json.dumps(topology), encoding="utf-8")
        self.mesh = evaluate_mesh(load_face_asset(FIXTURE, topology_path))

    def test_face_scene_mesh_copies_evaluated_mesh_fields(self):
        scene = face_scene_mesh(self.mesh)
        self.assertEqual(scene.name, "face")
        self.assertEqual(scene.seg_id, 1)
        self.assertTrue(scene.is_face)
        for field in ("vertices_world", "normals_world", "uv", "faces", "region_ids"):
            original = getattr(self.mesh, field)
            copied = getattr(scene, field)
            np.testing.assert_array_equal(copied, original)
            self.assertIsNot(copied, original)

    def test_segmentation_class_order(self):
        self.assertEqual(
            SEG_CLASSES,
            (
                "background", "skin", "nose", "lips", "eye", "eyebrow",
                "hair", "ear", "glasses", "clothing", "occluder",
            ),
        )
        self.assertEqual(len(SEG_CLASSES), 11)

    def test_inconsistent_shapes_raise_value_error(self):
        with self.assertRaises(ValueError):
            SceneMesh(
                name="broken",
                vertices_world=np.zeros((2, 3)),
                normals_world=np.zeros((1, 3)),
                uv=np.zeros((2, 2)),
                faces=np.zeros((0, 3), dtype=np.int32),
                seg_id=1,
                region_ids=np.zeros(2, dtype=np.uint8),
                is_face=False,
            )


if __name__ == "__main__":
    unittest.main()
