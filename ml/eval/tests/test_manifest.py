import json
import tempfile
import unittest
from pathlib import Path

import numpy as np

from ml.eval.manifest import (
    ManifestError,
    ReferenceView,
    check_disjoint,
    load_manifest,
    load_reference_mesh,
    load_view_arrays,
)


class ManifestTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.path = self.root / "reference_manifest.json"
        self.case = {"case_id": "c001", "participant_id": "p001", "session_id": "s1",
                     "groups": {"sex": "f", "age_band": "30-39", "skin_tone": "III"},
                     "reference_mesh": "c001/reference.npz",
                     "reference_measurements": {"nose_length_mm": 48.1, "alar_width_mm": None},
                     "input_dir": "c001/input", "views": [{"view_id": "front",
                     "mask": "c001/mask.npy", "landmarks_px": "c001/lm.npy"}], "consent_ref": None}
        self.data = {"schema_version": 1, "dataset_version": "v1", "split": "reference",
                     "is_synthetic": True, "cases": [self.case]}
        (self.root / "c001").mkdir()

    def load(self):
        self.path.write_text(json.dumps(self.data), encoding="utf-8")
        return load_manifest(self.path)

    def mesh(self, **overrides):
        arrays = {"vertices_m": np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0]], dtype=np.float32),
                  "faces": np.array([[0, 1, 2]], dtype=np.int32),
                  "nose_vertex_mask": np.array([True, False, True])}
        arrays.update(overrides)
        np.savez(self.root / "c001/reference.npz", **arrays)
        return load_reference_mesh(self.load().cases[0])

    def test_valid_manifest_and_arrays(self):
        manifest = self.load()
        self.assertEqual(manifest.root, self.root.resolve())
        case = manifest.cases[0]
        self.assertEqual(case.reference_mesh_path, self.root / "c001/reference.npz")
        self.assertEqual(case.input_dir, self.root / "c001/input")
        check_disjoint(manifest, iter(["other"]))
        vertices, faces, mask = self.mesh()
        self.assertEqual(vertices.dtype, np.float64)
        self.assertEqual(faces.dtype, np.int64)
        self.assertEqual(mask.dtype, np.bool_)
        np.save(case.views[0].mask_path, np.ones((2, 3), dtype=bool))
        np.save(case.views[0].landmarks_px_path, np.array([[1, 2]], dtype=np.int32))
        view_mask, landmarks = load_view_arrays(case.views[0])
        self.assertEqual(view_mask.shape, (2, 3))
        self.assertEqual(landmarks.dtype, np.float64)
        self.assertEqual(load_view_arrays(ReferenceView("v", None, None)), (None, None))
        np.savez(case.reference_mesh_path, vertices_m=vertices, faces=faces)
        self.assertIsNone(load_reference_mesh(case)[2])

    def test_manifest_rejections(self):
        for field, value in [("schema_version", 2), ("schema_version", True), ("split", "train"),
                             ("is_synthetic", 1), ("dataset_version", ""), ("cases", {})]:
            with self.subTest(field=field, value=value):
                old = self.data[field]
                self.data[field] = value
                with self.assertRaises(ManifestError): self.load()
                self.data[field] = old
        for field, value in [("participant_id", " "), ("case_id", ""), ("session_id", None),
                             ("groups", {"sex": 1}), ("views", {}),
                             ("reference_measurements", {"unknown": 1}),
                             ("reference_measurements", {"nose_length_mm": float("nan")}),
                             ("reference_measurements", {"nose_length_mm": float("inf")}),
                             ("reference_measurements", {"nose_length_mm": True})]:
            with self.subTest(field=field, value=value):
                old = self.case[field]
                self.case[field] = value
                with self.assertRaises(ManifestError): self.load()
                self.case[field] = old
        self.data["cases"].append(self.case.copy())
        with self.assertRaises(ManifestError): self.load()

    def test_paths_escape(self):
        for value in ("../outside", "c001/../outside", "/absolute", "C:\\outside", "..\\outside"):
            with self.subTest(value=value):
                self.case["reference_mesh"] = value
                with self.assertRaises(ManifestError): self.load()
        self.case["reference_mesh"] = "c001/reference.npz"
        self.case["views"][0]["mask"] = "../outside"
        with self.assertRaises(ManifestError): self.load()

    def test_real_consent_and_disjoint(self):
        self.data["is_synthetic"] = False
        for consent in (None, "", " "):
            self.case["consent_ref"] = consent
            with self.assertRaises(ManifestError): self.load()
        self.case["consent_ref"] = "consent-1"
        manifest = self.load()
        with self.assertRaises(ManifestError): check_disjoint(manifest, iter(["other", "p001"]))

    def test_mesh_rejections(self):
        invalid = [{"vertices_m": np.zeros((3, 2))}, {"vertices_m": np.array([[0., np.nan, 0.]])},
                   {"vertices_m": np.array([[0., np.inf, 0.]])}, {"faces": np.array([[0, 1]])},
                   {"faces": np.array([[0., 1., 2.]])}, {"faces": np.array([[0, 1, 3]])},
                   {"faces": np.array([[-1, 0, 1]])}, {"nose_vertex_mask": np.ones(3, dtype=int)},
                   {"nose_vertex_mask": np.ones(2, dtype=bool)}]
        for item in invalid:
                with self.subTest(item=list(item)), self.assertRaises(ManifestError):
                    self.mesh(**item)
        np.savez(self.root / "c001/reference.npz", faces=np.zeros((0, 3), dtype=int))
        with self.assertRaises(ManifestError): load_reference_mesh(self.load().cases[0])

    def test_view_rejections(self):
        view = self.load().cases[0].views[0]
        for mask in (np.zeros(3, dtype=bool), np.zeros((2, 2), dtype=int), np.array([[object()]])):
            np.save(view.mask_path, mask)
            with self.assertRaises(ManifestError): load_view_arrays(view)
        np.save(view.mask_path, np.zeros((2, 2), dtype=bool))
        for landmarks in (np.zeros((2, 3)), np.array([[1., np.nan]]), np.array([[1., np.inf]]), np.array([["a", "b"]])):
            np.save(view.landmarks_px_path, landmarks)
            with self.assertRaises(ManifestError): load_view_arrays(view)

    def test_bad_files(self):
        with self.assertRaises(ManifestError): load_manifest(self.path)
        self.path.write_text("{", encoding="utf-8")
        with self.assertRaises(ManifestError): load_manifest(self.path)
        case = self.load().cases[0]
        with self.assertRaises(ManifestError): load_reference_mesh(case)
        with self.assertRaises(ManifestError): load_view_arrays(case.views[0])


if __name__ == "__main__":
    unittest.main()
