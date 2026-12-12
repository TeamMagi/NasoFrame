"""Synthetic geometry_pipeline.rs folders created entirely in temporary storage."""

import json
import unittest
from dataclasses import FrozenInstanceError
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from ml.eval.pipeline_io import PipelineOutputError, read_pipeline_output
from ml.eval.tests.test_glb import POSITIONS, make_glb

FIELDS = (
    "nose_length_mm", "tip_projection_mm", "alar_width_mm",
    "nasofrontal_angle_deg", "nasolabial_angle_deg", "dorsal_deviation_mm",
)


class PipelineOutputTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.case_dir = Path(directory.name) / "synthetic case"
        self.case_dir.mkdir()
        (self.case_dir / "face.glb").write_bytes(make_glb())
        self.raw = {
            "unit": "mm_deg",
            "before_nose_refine": dict.fromkeys(FIELDS, 99.0),
            "after_nose_refine": dict(zip(FIELDS, (50, 25.5, None, 120, 90, 0), strict=True)),
            "ground_truth": dict.fromkeys(FIELDS, 88.0),
            "scale": {"scale": 1.01, "sigma_rel": 0.02, "source": "combined",
                      "estimated": True, "iris_ipd_prior_scale": 1.02, "fit_ipd_mm": 63.0},
        }
        self.write_json("measurements.json", self.raw)

    def write_json(self, name, value):
        (self.case_dir / name).write_text(json.dumps(value), encoding="utf-8")

    def test_reads_exact_rust_layout_and_preserves_raw_metadata(self):
        report = {
            "base_vertices": 4, "dense_vertices": 4, "glb_vertices": 4,
            "total_ms": 12.5,
            "stages": [
                {"stage": "fit_multiview", "ms": 10.0, "mean_vertex_error_mm": 0.1},
                {"stage": "export", "ms": 2, "mean_vertex_error_mm": None},
            ],
        }
        self.write_json("report.json", report)
        self.write_json("rig_dense.json", {"synthetic": True})
        output = read_pipeline_output(str(self.case_dir))
        self.assertEqual(output.case_dir, self.case_dir)
        np.testing.assert_allclose(output.mesh.positions_m, POSITIONS)
        self.assertEqual(output.measurements, self.raw["after_nose_refine"])
        self.assertEqual(set(output.measurements), set(FIELDS))
        self.assertIsInstance(output.measurements["nose_length_mm"], float)
        self.assertEqual(output.scale, self.raw["scale"])
        self.assertEqual(output.timings_ms, {"fit_multiview": 10.0, "export": 2.0, "total": 12.5})
        self.assertEqual(output.report, report)
        self.assertEqual(output.raw_measurements, self.raw)
        with self.assertRaises(FrozenInstanceError):
            output.case_dir = Path("changed")

    def test_missing_optional_files(self):
        output = read_pipeline_output(self.case_dir)
        self.assertEqual(output.report, {})
        self.assertEqual(output.timings_ms, {})
        self.assertEqual(output.measurements["tip_projection_mm"], 25.5)

    def test_missing_measurements_and_scale_are_none(self):
        for raw in ({}, {"after_nose_refine": {"nose_length_mm": 50}}):
            with self.subTest(raw=raw):
                self.write_json("measurements.json", raw)
                output = read_pipeline_output(self.case_dir)
                expected = dict.fromkeys(FIELDS)
                expected.update(raw.get("after_nose_refine", {}))
                self.assertEqual(output.measurements, expected)
                self.assertIsNone(output.scale)

    def test_missing_required_files(self):
        for name in ("face.glb", "measurements.json"):
            with self.subTest(name=name):
                path = self.case_dir / name
                contents = path.read_bytes()
                path.unlink()
                try:
                    with self.assertRaisesRegex(PipelineOutputError, name):
                        read_pipeline_output(self.case_dir)
                finally:
                    path.write_bytes(contents)
        with self.assertRaises(PipelineOutputError):
            read_pipeline_output(self.case_dir / "missing case")

    def test_invalid_glb_is_wrapped(self):
        (self.case_dir / "face.glb").write_bytes(b"invalid GLB")
        with self.assertRaisesRegex(PipelineOutputError, "face.glb"):
            read_pipeline_output(self.case_dir)

    def test_malformed_json_files_are_errors_even_when_optional(self):
        for name in ("measurements.json", "report.json", "rig_dense.json"):
            for data in (
                b"{bad", b"[]", b"null", b"\xff", b'{"bad": NaN}', b'{"bad": 1e400}',
                b'{"bad": ' + b"1" * 5000 + b"}",
            ):
                with self.subTest(name=name, data=data):
                    path = self.case_dir / name
                    path.write_bytes(data)
                    with self.assertRaises(PipelineOutputError):
                        read_pipeline_output(self.case_dir)
                    if name == "measurements.json":
                        self.write_json(name, self.raw)
                    else:
                        path.unlink()

    def test_invalid_measurement_values_and_shapes(self):
        for value in (True, "50", [], {}, float("nan"), float("inf"), 10**400):
            with self.subTest(value=value):
                self.write_json("measurements.json", {"after_nose_refine": {FIELDS[0]: value}})
                with self.assertRaises(PipelineOutputError):
                    read_pipeline_output(self.case_dir)
        for raw in ({"after_nose_refine": []}, {"scale": []}, {"unit": "metres"}):
            with self.subTest(raw=raw):
                self.write_json("measurements.json", raw)
                with self.assertRaises(PipelineOutputError):
                    read_pipeline_output(self.case_dir)

    def test_report_timings_validate_types_and_ignore_null_durations(self):
        self.write_json("report.json", {
            "total_ms": None, "stages": [{"stage": "export", "ms": None}]
        })
        self.assertEqual(read_pipeline_output(self.case_dir).timings_ms, {})
        invalid_reports = [
            {"stages": {}}, {"stages": [None]}, {"stages": [{"stage": 1, "ms": 1}]},
            {"stages": [{"stage": "export", "ms": True}]},
            {"stages": [{"stage": "export", "ms": "2"}]},
            {"total_ms": float("inf")}, {"total_ms": 10**400},
            {"stages": [{"stage": "total", "ms": 1}]},
            {"stages": [{"stage": "export", "ms": 1}] * 2},
        ]
        for report in invalid_reports:
            with self.subTest(report=report):
                self.write_json("report.json", report)
                with self.assertRaises(PipelineOutputError):
                    read_pipeline_output(self.case_dir)
