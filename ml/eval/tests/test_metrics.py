"""Analytic regression cases using synthetic data only."""

import math
import unittest

import numpy as np

from ml.eval import (
    landmark_reprojection_errors,
    nose_measurement_errors,
    nose_measurements,
    point_to_surface_distances_mm,
    silhouette_errors,
    surface_errors,
)


class SurfaceTests(unittest.TestCase):
    def setUp(self):
        self.square = 0.001 * np.array([[0, 0, 0], [20, 0, 0], [20, 20, 0], [0, 20, 0]])
        self.faces = np.array([[0, 1, 2], [0, 2, 3]])

    def test_closest_point_on_triangle_interior_edge_and_vertex(self):
        triangle = 0.001 * np.array([[0, 0, 0], [10, 0, 0], [0, 10, 0]])
        queries = 0.001 * np.array([[2, 2, 3], [5, -3, 4], [-3, -4, 12], [5, 5, 0]])
        for faces in ([[0, 1, 2]], [[2, 1, 0]]):
            with self.subTest(faces=faces):
                distances = point_to_surface_distances_mm(queries, triangle, faces)
                np.testing.assert_allclose(distances, [3, 5, 13, 0], atol=1e-12)

    def test_parallel_meshes_measure_known_offset(self):
        raised = self.square + [0, 0, 0.003]
        errors = surface_errors(raised, self.faces, self.square, self.faces)
        self.assertAlmostEqual(errors.predicted_to_reference_mm, 3)
        self.assertAlmostEqual(errors.reference_to_predicted_mm, 3)
        self.assertAlmostEqual(errors.chamfer_mm, 3)

    def test_point_to_surface_is_invariant_under_rigid_rotation(self):
        cosine, sine = 0.6, 0.8
        rotation = np.array([[cosine, 0, sine], [0, 1, 0], [-sine, 0, cosine]])
        queries = np.array([[0.005, 0.008, 0.004], [0.023, 0.023, 0]])
        distances = point_to_surface_distances_mm(
            queries @ rotation.T, self.square @ rotation.T, self.faces
        )
        np.testing.assert_allclose(distances, [4, 3 * math.sqrt(2)])

    def test_retessellation_of_the_same_surface_has_zero_error(self):
        vertices = np.vstack((self.square, self.square.mean(axis=0)))
        fan = [[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]]
        errors = surface_errors(self.square, self.faces, vertices, fan)
        self.assertAlmostEqual(errors.chamfer_mm, 0)

    def test_directed_errors_weight_samples_by_area(self):
        base = self.square[[0, 1, 3]]
        raised = base / 2 + [0, 0, 0.004]
        reference = np.vstack((base, raised))
        base_faces = [[0, 1, 2]]
        layered_faces = [[0, 1, 2], [3, 4, 5]]
        forward = surface_errors(
            base, base_faces, reference, layered_faces, sample_count=100
        )
        reverse = surface_errors(
            reference, layered_faces, base, base_faces, sample_count=100
        )

        # The raised triangle has 1/5 of the reference area. Its samples are 4 mm away.
        self.assertAlmostEqual(forward.predicted_to_reference_mm, 0)
        self.assertAlmostEqual(forward.reference_to_predicted_mm, 0.8)
        self.assertAlmostEqual(forward.chamfer_mm, 0.4)
        self.assertEqual(forward.chamfer_mm, reverse.chamfer_mm)
        self.assertEqual(
            forward.reference_to_predicted_mm, reverse.predicted_to_reference_mm
        )

    def test_nose_region_is_measured_independently_from_the_whole_face(self):
        reference = np.vstack((self.square, self.square + [0.04, 0, 0]))
        predicted = reference.copy()
        predicted[4:, 2] += 0.004
        nose_faces = self.faces + 4
        all_faces = np.vstack((self.faces, nose_faces))
        whole = surface_errors(predicted, all_faces, reference, all_faces)
        nose = surface_errors(predicted, nose_faces, reference, nose_faces)
        self.assertAlmostEqual(whole.chamfer_mm, 2)
        self.assertAlmostEqual(nose.chamfer_mm, 4)

    def test_skips_degenerate_faces_and_scans_all_batches(self):
        on_surface = np.repeat([[0.005, 0.005, 0.002]], 130, axis=0)
        far_triangles = np.tile([0, 1, 2], (256, 1))
        vertices = np.vstack((self.square, self.square + [0, 0, 0.002]))
        faces = np.vstack((far_triangles, [4, 4, 4], [4, 5, 6]))
        distances = point_to_surface_distances_mm(on_surface, vertices, faces)
        np.testing.assert_array_equal(distances, np.zeros(130))

    def test_rejects_invalid_surfaces_and_sample_counts(self):
        for faces in ([], [[0, 0, 0]], [[0, -1, 2]], [[0, 1, 4]], [[0, 1, 2.0]]):
            with self.subTest(faces=faces), self.assertRaises(ValueError):
                point_to_surface_distances_mm(self.square, self.square, faces)
        for count, exception in (
            (0, ValueError),
            (-1, ValueError),
            (1.5, TypeError),
            (True, TypeError),
        ):
            with self.subTest(count=count), self.assertRaises(exception):
                surface_errors(
                    self.square, self.faces, self.square, self.faces, sample_count=count
                )


class NoseTests(unittest.TestCase):
    def setUp(self):
        names = [
            "glabella",
            "nasion",
            "pronasale",
            "subnasale",
            "columella",
            "labrale_superius",
            "alar_left",
            "alar_right",
        ]
        # Vertices of a synthetic nose profile and two alar points, in metres.
        points_mm = np.array(
            [
                [0, 10, 0],
                [0, 0, 0],
                [0, -30, 40],
                [0, -40, 15],
                [0, -40, 25],
                [0, -50, 15],
                [15, -30, 10],
                [-15, -30, 10],
            ]
        )
        self.landmarks = dict(zip(names, 0.001 * points_mm, strict=True))

    def test_measurements_follow_rig_definitions(self):
        values = nose_measurements(self.landmarks)
        self.assertAlmostEqual(values.nose_length_mm, 50)
        self.assertAlmostEqual(values.tip_projection_mm, 25)
        self.assertAlmostEqual(values.alar_width_mm, 30)
        self.assertAlmostEqual(
            values.nasofrontal_angle_deg, math.degrees(math.acos(-0.6))
        )
        self.assertAlmostEqual(values.nasolabial_angle_deg, 90)

    def test_measurement_errors_for_known_deformation(self):
        predicted = self.landmarks | {
            "pronasale": [0, -0.06, 0.06],
            "columella": [0, -0.03, 0.025],
            "alar_left": [0.012, -0.03, 0.01],
        }
        errors = nose_measurement_errors(predicted, self.landmarks)
        self.assertAlmostEqual(errors.nose_length_mm, 60 * math.sqrt(2) - 50)
        self.assertAlmostEqual(errors.tip_projection_mm, 20)
        self.assertAlmostEqual(errors.alar_width_mm, 3)
        self.assertAlmostEqual(
            errors.nasofrontal_angle_deg, 135 - math.degrees(math.acos(-0.6))
        )
        self.assertAlmostEqual(errors.nasolabial_angle_deg, 45)

    def test_rejects_missing_landmarks_and_zero_length_angle_ray(self):
        missing = self.landmarks.copy()
        del missing["nasion"]
        with self.assertRaisesRegex(ValueError, "missing nose landmark: nasion"):
            nose_measurements(missing)
        with self.assertRaisesRegex(ValueError, "nasofrontal angle"):
            nose_measurements(self.landmarks | {"nasion": self.landmarks["glabella"]})


class ImageTests(unittest.TestCase):
    def test_silhouettes_use_a_shared_crop_per_view(self):
        # Two slightly shifted synthetic projected rectangles in the profile view.
        predicted = np.zeros((4, 8), dtype=bool)
        reference = np.zeros((4, 8), dtype=np.uint8)
        predicted[1:3, 3:6] = True
        reference[1:3, 4:7] = 255
        profile = silhouette_errors(predicted, reference, nose_window=(4, 1, 7, 3))
        frontal = silhouette_errors(reference, reference)
        self.assertAlmostEqual(profile.iou_error, 0.5)
        self.assertAlmostEqual(profile.nose_iou_error, 1 / 3)
        self.assertEqual(frontal.iou_error, 0)
        self.assertIsNone(frontal.nose_iou_error)

    def test_silhouette_handles_empty_foreground_and_rejects_invalid_masks(self):
        blank = np.zeros((2, 3))
        self.assertEqual(
            silhouette_errors(blank, blank, nose_window=(0, 0, 2, 1)).nose_iou_error, 0
        )
        self.assertEqual(silhouette_errors(blank, np.ones_like(blank)).iou_error, 1)
        with self.assertRaisesRegex(ValueError, "binary"):
            silhouette_errors(blank, blank + 0.5)
        with self.assertRaisesRegex(ValueError, "same image dimensions"):
            silhouette_errors(blank, blank.T)
        with self.assertRaisesRegex(ValueError, "inside the image"):
            silhouette_errors(blank, blank, nose_window=(0, 0, 4, 1))

    def test_landmark_mean_and_rms_are_isotropically_normalized(self):
        observed = np.array([[100.5, 150.5], [200.5, 250.5]])
        projected = observed + [[3, 4], [0, 0]]
        for size, scale in (((1024, 512), 1), ((2048, 1024), 2), ((512, 1024), 1)):
            with self.subTest(size=size):
                errors = landmark_reprojection_errors(
                    projected * scale, observed * scale, size
                )
                self.assertAlmostEqual(errors.mean_px, 2.5)
                self.assertAlmostEqual(errors.rms_px, math.sqrt(25 / 2))
                self.assertEqual(errors.count, 2)

    def test_landmark_visibility_controls_valid_rows(self):
        projected = [[20, 20], [np.nan, np.nan]]
        observed = [[20, 20], [0, 0]]
        errors = landmark_reprojection_errors(
            projected, observed, (1024, 512), visible=[True, False]
        )
        self.assertEqual(errors.mean_px, 0)
        self.assertEqual(errors.count, 1)
        with self.assertRaisesRegex(ValueError, "finite coordinates"):
            landmark_reprojection_errors(projected, observed, (1024, 512))
        with self.assertRaisesRegex(ValueError, "at least one visible"):
            landmark_reprojection_errors(
                projected, observed, (1024, 512), visible=[False, False]
            )
        with self.assertRaisesRegex(ValueError, "image_size"):
            landmark_reprojection_errors(projected, observed, (0, 512))
