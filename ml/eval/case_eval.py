"""Evaluate one prealigned case in memory; isolate failures from the run."""

from collections.abc import Mapping, Sequence
from dataclasses import asdict, dataclass
from typing import Literal

import numpy as np
from numpy.typing import NDArray

from .metrics import (
    NoseMeasurements,
    landmark_reprojection_errors,
    nose_measurement_errors,
    silhouette_errors,
)
from .surface import point_to_surface_distances_mm, surface_errors


@dataclass(frozen=True)
class ViewInputs:
    view_id: str
    predicted_mask: NDArray | None = None
    reference_mask: NDArray | None = None
    predicted_landmarks_px: NDArray | None = None
    reference_landmarks_px: NDArray | None = None


@dataclass(frozen=True)
class CaseResult:
    case_id: str
    participant_id: str
    groups: Mapping[str, str]
    status: Literal["ok", "failed"]
    error: str | None
    metrics: Mapping[str, float]


def _nose_region(vertices, faces, mask, name):
    keep = np.asarray(mask)
    if keep.shape != (len(vertices),) or keep.dtype.kind != "b":
        raise ValueError(f"{name} must contain one Boolean per vertex")
    # Boundary triangles are excluded: all three corners must belong to the nose.
    region_faces = faces[keep[faces].all(axis=1)]
    if not keep.any() or len(region_faces) == 0:
        raise ValueError(f"{name} must select a nonempty nose surface")
    return vertices[keep], region_faces


def _measurement_errors(predicted, reference):
    """Accept measured scalars (including None), or GOR-1 landmark mappings."""
    if isinstance(predicted, NoseMeasurements):
        predicted = asdict(predicted)
    if isinstance(reference, NoseMeasurements):
        reference = asdict(reference)
    if not isinstance(predicted, Mapping) or not isinstance(reference, Mapping):
        raise ValueError("measurements must be mappings or NoseMeasurements")  # noqa: TRY004 - preserve the evaluator's public validation exception.
    paired = {
        name: (value, reference[name])
        for name, value in predicted.items()
        if value is not None and reference.get(name) is not None
    }
    if any(np.asarray(value).ndim != 0 for pair in paired.values() for value in pair):
        # GOR-1 computes anatomical measurements from the named 3D landmarks.
        return asdict(nose_measurement_errors(predicted, reference))
    return {
        name: abs(float(value) - float(target))
        for name, (value, target) in paired.items()
    }


def evaluate_case(
    case_id: str,
    participant_id: str,
    groups: Mapping[str, str],
    predicted_vertices_m: NDArray,
    predicted_faces: NDArray,
    reference_vertices_m: NDArray,
    reference_faces: NDArray,
    *,
    reference_nose_mask: NDArray | None = None,
    predicted_nose_mask: NDArray | None = None,
    predicted_measurements: Mapping | NoseMeasurements | None = None,
    reference_measurements: Mapping | NoseMeasurements | None = None,
    views: Sequence[ViewInputs] = (),
    sample_count: int = 20000,
    seed: int = 0,
) -> CaseResult:
    """Return mm, degree and pixel errors, or a failed result with no metrics.

    Nose masks are Boolean vertex masks, supplied together. Nose Chamfer is the
    mean of selected vertices' directed distances to the opposite nose surface.
    Scalar measurement maps use names with units, e.g. ``nose_length_mm``;
    missing/None pairs are skipped. GOR-1 3D landmark maps are also supported.
    Landmark errors stay in input pixels: ViewInputs has no image-size field.
    The seed orders triangles before GOR-1's deterministic area sampling and
    never changes the caller's arrays or NumPy's global random state.
    """
    try:
        predicted = np.asarray(predicted_vertices_m, dtype=np.float64)
        reference = np.asarray(reference_vertices_m, dtype=np.float64)
        pred_faces = np.asarray(predicted_faces)
        ref_faces = np.asarray(reference_faces)
        rng = np.random.default_rng(seed)
        face = surface_errors(
            predicted,
            pred_faces[rng.permutation(len(pred_faces))],
            reference,
            ref_faces[rng.permutation(len(ref_faces))],
            sample_count=sample_count,
        )
        metrics = {
            "face_chamfer_mm": face.chamfer_mm,
            "face_pred_to_ref_mm": face.predicted_to_reference_mm,
            "face_ref_to_pred_mm": face.reference_to_predicted_mm,
        }
        if reference_nose_mask is not None or predicted_nose_mask is not None:
            if reference_nose_mask is None or predicted_nose_mask is None:
                raise ValueError("both reference and predicted nose masks are required")
            pred_points, pred_nose_faces = _nose_region(
                predicted, pred_faces, predicted_nose_mask, "predicted_nose_mask"
            )
            ref_points, ref_nose_faces = _nose_region(
                reference, ref_faces, reference_nose_mask, "reference_nose_mask"
            )
            forward = point_to_surface_distances_mm(
                pred_points, reference, ref_nose_faces
            ).mean()
            reverse = point_to_surface_distances_mm(
                ref_points, predicted, pred_nose_faces
            ).mean()
            metrics["nose_chamfer_mm"] = float((forward + reverse) / 2)

        if predicted_measurements is not None and reference_measurements is not None:
            for name, value in _measurement_errors(
                predicted_measurements, reference_measurements
            ).items():
                metrics[f"{name}_abs_error"] = value

        seen_views = set()
        view_metrics: dict[str, list[float]] = {}
        for view in views:
            if not view.view_id or view.view_id in seen_views:
                raise ValueError("view_id must be nonempty and unique within a case")
            seen_views.add(view.view_id)
            values = {}
            if view.predicted_mask is not None and view.reference_mask is not None:
                values["silhouette_iou_error"] = silhouette_errors(
                    view.predicted_mask, view.reference_mask
                ).iou_error
            if (
                view.predicted_landmarks_px is not None
                and view.reference_landmarks_px is not None
            ):
                # A canonical long edge of 1024 disables GOR-1's pixel scaling.
                values["landmark_mean_px"] = landmark_reprojection_errors(
                    view.predicted_landmarks_px,
                    view.reference_landmarks_px,
                    (1024, 1024),
                ).mean_px
            for name, value in values.items():
                metrics[f"view.{view.view_id}.{name}"] = value
                view_metrics.setdefault(name, []).append(value)
        for name, values in view_metrics.items():
            metrics[name] = float(np.mean(values))
        if not all(np.isfinite(value) for value in metrics.values()):
            raise ValueError("metrics must be finite")
        return CaseResult(case_id, participant_id, dict(groups), "ok", None, metrics)
    except Exception as error:  # noqa: BLE001 - a malformed case must become a failed result instead of aborting the batch.
        return CaseResult(case_id, participant_id, groups, "failed", str(error), {})
