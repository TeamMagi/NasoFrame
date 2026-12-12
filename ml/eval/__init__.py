"""Offline mesh and image quality metrics."""

from .aggregate import (
    GateConfig,
    GateDecision,
    MetricStats,
    gate,
    group_summaries,
    results_from_json,
    results_to_json,
    summarize,
)
from .case_eval import CaseResult, ViewInputs, evaluate_case
from .manifest import (
    ManifestError,
    ReferenceCase,
    ReferenceManifest,
    ReferenceView,
    check_disjoint,
    load_manifest,
    load_reference_mesh,
    load_view_arrays,
)
from .metrics import (
    LandmarkErrors,
    NoseMeasurements,
    SilhouetteErrors,
    landmark_reprojection_errors,
    nose_measurement_errors,
    nose_measurements,
    silhouette_errors,
)
from .pipeline_io import PipelineCaseOutput, PipelineOutputError, read_pipeline_output
from .report import REPORT_SCHEMA_VERSION, build_report, write_report
from .runner import run_evaluation
from .surface import SurfaceErrors, point_to_surface_distances_mm, surface_errors
from .synthetic_refset import make_synthetic_refset

__all__ = [
    "REPORT_SCHEMA_VERSION",
    "CaseResult",
    "GateConfig",
    "GateDecision",
    "LandmarkErrors",
    "ManifestError",
    "MetricStats",
    "NoseMeasurements",
    "PipelineCaseOutput",
    "PipelineOutputError",
    "ReferenceCase",
    "ReferenceManifest",
    "ReferenceView",
    "SilhouetteErrors",
    "SurfaceErrors",
    "ViewInputs",
    "build_report",
    "check_disjoint",
    "evaluate_case",
    "gate",
    "group_summaries",
    "landmark_reprojection_errors",
    "load_manifest",
    "load_reference_mesh",
    "load_view_arrays",
    "make_synthetic_refset",
    "nose_measurement_errors",
    "nose_measurements",
    "point_to_surface_distances_mm",
    "read_pipeline_output",
    "results_from_json",
    "results_to_json",
    "run_evaluation",
    "silhouette_errors",
    "summarize",
    "surface_errors",
    "write_report",
]
