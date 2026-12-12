"""Synthetic, in-memory integration tests of the GOR-1 metric wrappers."""

import unittest
from dataclasses import FrozenInstanceError

import numpy as np

from ml.eval.case_eval import CaseResult, ViewInputs, evaluate_case
from ml.eval.metrics import nose_measurement_errors, nose_measurements


class CaseEvaluationTests(unittest.TestCase):
    def setUp(self):
        # A plane translated along its normal has exactly the known distance.
        self.vertices = np.array([
            [0, 0, 0], [0.02, 0, 0], [0.02, 0.02, 0], [0, 0.02, 0],
        ])
        self.faces = np.array([[0, 1, 2], [0, 2, 3]])

    def evaluate(self, **kwargs):
        inputs = {
            "case_id": "case-1", "participant_id": "person-1", "groups": {"age": "adult"},
            "predicted_vertices_m": self.vertices, "predicted_faces": self.faces,
            "reference_vertices_m": self.vertices, "reference_faces": self.faces,
            "sample_count": 64,
        }
        inputs.update(kwargs)
        return evaluate_case(**inputs)

    def assert_ok(self, result):
        self.assertEqual(result.status, "ok", result.error)
        self.assertIsNone(result.error)

    def test_identical_mesh_and_metadata(self):
        result = self.evaluate()
        self.assert_ok(result)
        self.assertEqual(result.case_id, "case-1")
        self.assertEqual(result.participant_id, "person-1")
        self.assertEqual(result.groups, {"age": "adult"})
        self.assertEqual(set(result.metrics), {
            "face_chamfer_mm", "face_pred_to_ref_mm", "face_ref_to_pred_mm",
        })
        for value in result.metrics.values():
            self.assertAlmostEqual(value, 0, places=12)
        with self.assertRaises(FrozenInstanceError):
            result.status = "failed"

    def test_one_mm_normal_translation_in_both_directions(self):
        result = self.evaluate(predicted_vertices_m=self.vertices + [0, 0, 0.001])
        self.assert_ok(result)
        for value in result.metrics.values():
            self.assertAlmostEqual(value, 1, places=12)

    def test_directed_distances_have_the_correct_orientation(self):
        predicted = np.vstack((self.vertices, self.vertices + [0, 0, 0.002]))
        faces = np.vstack((self.faces, self.faces + 4))
        result = self.evaluate(predicted_vertices_m=predicted, predicted_faces=faces)
        self.assert_ok(result)
        self.assertAlmostEqual(result.metrics["face_pred_to_ref_mm"], 1)
        self.assertAlmostEqual(result.metrics["face_ref_to_pred_mm"], 0)
        self.assertAlmostEqual(result.metrics["face_chamfer_mm"], 0.5)

    def test_nose_region_uses_only_selected_vertices_and_surface(self):
        reference = np.vstack((self.vertices, self.vertices + [0.04, 0, 0]))
        predicted = reference.copy()
        predicted[4:, 2] += 0.001
        faces = np.vstack((self.faces, self.faces + 4))
        mask = np.array([False] * 4 + [True] * 4)
        result = self.evaluate(
            predicted_vertices_m=predicted, predicted_faces=faces,
            reference_vertices_m=reference, reference_faces=faces,
            predicted_nose_mask=mask, reference_nose_mask=mask,
        )
        self.assert_ok(result)
        self.assertAlmostEqual(result.metrics["face_chamfer_mm"], 0.5)
        self.assertAlmostEqual(result.metrics["nose_chamfer_mm"], 1)

    def test_nose_distance_does_not_match_an_unrelated_face_patch(self):
        # The whole reference face contains an exact match to the predicted nose,
        # but that patch lies outside its nose mask.
        reference = np.vstack((self.vertices, self.vertices + [0, 0, 0.003]))
        predicted = reference.copy()
        predicted[4:] = self.vertices
        faces = np.vstack((self.faces, self.faces + 4))
        mask = np.array([False] * 4 + [True] * 4)
        result = self.evaluate(
            predicted_vertices_m=predicted, predicted_faces=faces,
            reference_vertices_m=reference, reference_faces=faces,
            predicted_nose_mask=mask, reference_nose_mask=mask,
        )
        self.assert_ok(result)
        self.assertAlmostEqual(result.metrics["nose_chamfer_mm"], 3)

    def test_nose_masks_can_use_different_topologies(self):
        predicted = np.vstack((self.vertices, self.vertices.mean(axis=0)))
        faces = np.array([[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]])
        result = self.evaluate(
            predicted_vertices_m=predicted + [0, 0, 0.001], predicted_faces=faces,
            predicted_nose_mask=np.ones(5, dtype=bool),
            reference_nose_mask=np.ones(4, dtype=bool),
        )
        self.assert_ok(result)
        self.assertAlmostEqual(result.metrics["nose_chamfer_mm"], 1)

    def test_measurements_skip_unpaired_and_none_values(self):
        result = self.evaluate(
            predicted_measurements={
                "nose_length_mm": 21, "nasolabial_angle_deg": 90,
                "tip_projection_mm": None, "alar_width_mm": 12, "extra_mm": 3,
            },
            reference_measurements={
                "nose_length_mm": 20, "nasolabial_angle_deg": 92,
                "tip_projection_mm": 12, "alar_width_mm": None,
            },
        )
        self.assert_ok(result)
        errors = {k: v for k, v in result.metrics.items() if k.endswith("_abs_error")}
        self.assertEqual(errors, {
            "nose_length_mm_abs_error": 1, "nasolabial_angle_deg_abs_error": 2,
        })
        self.assert_ok(self.evaluate(predicted_measurements={"nose_length_mm": 3}))

    def test_gor1_landmarks_and_measured_dataclass_are_supported(self):
        names = (
            "glabella", "nasion", "pronasale", "subnasale", "columella",
            "labrale_superius", "alar_left", "alar_right",
        )
        points = 0.001 * np.array([
            [0, 10, 0], [0, 0, 0], [0, -30, 40], [0, -40, 15],
            [0, -40, 25], [0, -50, 15], [15, -30, 10], [-15, -30, 10],
        ])
        reference = dict(zip(names, points, strict=True))
        predicted = reference | {"pronasale": np.array([0, -0.06, 0.06])}
        expected = nose_measurement_errors(predicted, reference)
        for pred, ref in (
            (predicted, reference),
            (nose_measurements(predicted), nose_measurements(reference)),
        ):
            with self.subTest(measurements=type(pred).__name__):
                result = self.evaluate(predicted_measurements=pred, reference_measurements=ref)
                self.assert_ok(result)
                for name, value in vars(expected).items():
                    self.assertAlmostEqual(result.metrics[f"{name}_abs_error"], value)

    def test_view_metrics_and_equal_view_weighting_in_input_pixels(self):
        blank, full = np.zeros((4, 8)), np.ones((4, 8))
        views = (
            ViewInputs("front", full, full, np.array([[3, 4]]), np.zeros((1, 2))),
            ViewInputs("side", blank, full, np.zeros((3, 2)), np.zeros((3, 2))),
            ViewInputs("missing"),
        )
        result = self.evaluate(views=views)
        self.assert_ok(result)
        self.assertEqual(result.metrics["view.front.silhouette_iou_error"], 0)
        self.assertEqual(result.metrics["view.side.silhouette_iou_error"], 1)
        self.assertEqual(result.metrics["silhouette_iou_error"], 0.5)
        self.assertEqual(result.metrics["view.front.landmark_mean_px"], 5)
        self.assertEqual(result.metrics["view.side.landmark_mean_px"], 0)
        self.assertEqual(result.metrics["landmark_mean_px"], 2.5)
        self.assertFalse(any("missing" in key for key in result.metrics))

    def test_unpaired_optional_view_inputs_are_skipped(self):
        result = self.evaluate(views=(
            ViewInputs("front", predicted_mask=np.ones((2, 2)),
                       reference_landmarks_px=np.zeros((1, 2))),
            ViewInputs("side", predicted_landmarks_px=np.array([[3, 4]]),
                       reference_landmarks_px=np.zeros((1, 2))),
        ))
        self.assert_ok(result)
        self.assertNotIn("silhouette_iou_error", result.metrics)
        self.assertEqual(result.metrics["landmark_mean_px"], 5)

    def test_invalid_inputs_fail_without_partial_metrics(self):
        bad_inputs = (
            {"predicted_vertices_m": np.array([[np.nan, 0, 0]])},
            {"reference_vertices_m": np.empty((0, 3))},
            {"predicted_faces": np.array([[0, 1, 8]])},
            {"predicted_faces": np.array([[0.0, 1.0, 2.0]])},
            {"reference_faces": np.array([[0, 0, 0]])},
            {"sample_count": 0}, {"sample_count": True}, {"sample_count": 2.5},
            {"seed": -1},
            {"predicted_nose_mask": np.ones(4, dtype=bool)},
            {"predicted_nose_mask": np.ones(4), "reference_nose_mask": np.ones(4)},
            {"predicted_nose_mask": np.zeros(4, dtype=bool),
             "reference_nose_mask": np.ones(4, dtype=bool)},
            {"views": (ViewInputs("bad", np.zeros((2, 2)), np.zeros((2, 3))),)},
            {"views": (ViewInputs("bad", predicted_landmarks_px=np.zeros((1, 3)),
                                  reference_landmarks_px=np.zeros((1, 2))),)},
            {"views": (ViewInputs("duplicate"), ViewInputs("duplicate"))},
            {"predicted_measurements": {"nose_length_mm": np.inf},
             "reference_measurements": {"nose_length_mm": 1}},
        )
        for inputs in bad_inputs:
            with self.subTest(inputs=inputs):
                result = self.evaluate(**inputs)
                self.assertIsInstance(result, CaseResult)
                self.assertEqual(result.status, "failed")
                self.assertTrue(result.error)
                self.assertEqual(result.metrics, {})
                self.assertEqual(result.case_id, "case-1")

    def test_seeded_sampling_and_input_arrays_are_stable(self):
        vertices, faces = self.vertices.copy(), self.faces.copy()
        predicted = self.vertices.copy()
        predicted[2, 2] = 0.002
        original_predicted = predicted.copy()
        predicted.flags.writeable = False
        state = np.random.get_state()
        first = self.evaluate(predicted_vertices_m=predicted, sample_count=20000, seed=17)
        second = self.evaluate(predicted_vertices_m=predicted, sample_count=20000, seed=17)
        self.assert_ok(first)
        self.assertGreater(first.metrics["face_chamfer_mm"], 0)
        self.assertEqual(first, second)
        np.testing.assert_array_equal(predicted, original_predicted)
        np.testing.assert_array_equal(self.vertices, vertices)
        np.testing.assert_array_equal(self.faces, faces)
        after = np.random.get_state()
        self.assertEqual(state[0], after[0])
        np.testing.assert_array_equal(state[1], after[1])
        self.assertEqual(state[2:], after[2:])


if __name__ == "__main__":
    unittest.main()
