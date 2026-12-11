"""Anatomical and image-space metrics for offline evaluation."""

from collections.abc import Mapping
from dataclasses import dataclass, fields

import numpy as np
from numpy.typing import ArrayLike, NDArray

_NOSE_LANDMARKS = (
    "glabella",
    "nasion",
    "pronasale",
    "subnasale",
    "columella",
    "labrale_superius",
    "alar_left",
    "alar_right",
)


@dataclass(frozen=True)
class NoseMeasurements:
    nose_length_mm: float
    tip_projection_mm: float
    alar_width_mm: float
    nasofrontal_angle_deg: float
    nasolabial_angle_deg: float


@dataclass(frozen=True)
class SilhouetteErrors:
    iou_error: float
    nose_iou_error: float | None


@dataclass(frozen=True)
class LandmarkErrors:
    mean_px: float
    rms_px: float
    count: int


def _angle_deg(a, vertex, b, name: str) -> float:
    left = a - vertex
    right = b - vertex
    left_length = np.linalg.norm(left)
    right_length = np.linalg.norm(right)
    if left_length == 0 or right_length == 0:
        raise ValueError(f"{name} requires two nonzero rays")
    left /= left_length
    right /= right_length
    return float(
        np.degrees(np.arctan2(np.linalg.norm(np.cross(left, right)), left @ right))
    )


def nose_measurements(landmarks_m: Mapping[str, ArrayLike]) -> NoseMeasurements:
    """Measure resolved 3D rig landmarks in metres (+Z forward).

    Nose length is the nasion–pronasale chord. Tip projection is the Z difference
    from subnasale to pronasale. Alar width is the distance between the two alar
    points. The angles are at nasion (glabella–pronasale rays) and subnasale
    (columella–labrale superius rays), respectively.
    """
    points = {}
    for name in _NOSE_LANDMARKS:
        if name not in landmarks_m:
            raise ValueError(f"missing nose landmark: {name}")
        point = np.asarray(landmarks_m[name], dtype=np.float64)
        if point.shape != (3,) or not np.isfinite(point).all():
            raise ValueError(f"{name} must be a finite 3D point in metres")
        points[name] = point

    nasion = points["nasion"]
    tip = points["pronasale"]
    subnasale = points["subnasale"]
    return NoseMeasurements(
        nose_length_mm=float(np.linalg.norm(nasion - tip) * 1000),
        tip_projection_mm=float((tip[2] - subnasale[2]) * 1000),
        alar_width_mm=float(
            np.linalg.norm(points["alar_left"] - points["alar_right"]) * 1000
        ),
        nasofrontal_angle_deg=_angle_deg(
            points["glabella"], nasion, tip, "nasofrontal angle"
        ),
        nasolabial_angle_deg=_angle_deg(
            points["columella"],
            subnasale,
            points["labrale_superius"],
            "nasolabial angle",
        ),
    )


def nose_measurement_errors(
    predicted_landmarks_m: Mapping[str, ArrayLike],
    reference_landmarks_m: Mapping[str, ArrayLike],
) -> NoseMeasurements:
    """Return the absolute error of each rig measurement in mm or degrees."""
    predicted = nose_measurements(predicted_landmarks_m)
    reference = nose_measurements(reference_landmarks_m)
    return NoseMeasurements(
        **{
            field.name: abs(
                getattr(predicted, field.name) - getattr(reference, field.name)
            )
            for field in fields(NoseMeasurements)
        }
    )


def _binary_mask(values: ArrayLike, name: str) -> NDArray[np.bool_]:
    mask = np.asarray(values)
    if mask.ndim != 2 or mask.size == 0:
        raise ValueError(f"{name} must be a nonempty 2D mask")
    if not np.isin(mask, (0, 1, 255)).all():
        raise ValueError(
            f"{name} must be binary (0 for background, 1 or 255 for foreground)"
        )
    return mask.astype(bool, copy=False)


def _iou_error(predicted, reference) -> float:
    union = np.count_nonzero(predicted | reference)
    return np.count_nonzero(predicted ^ reference) / union if union else 0.0


def silhouette_errors(
    predicted_mask: ArrayLike,
    reference_mask: ArrayLike,
    *,
    nose_window: tuple[int, int, int, int] | None = None,
) -> SilhouetteErrors:
    """Return 1 - IoU in one view, optionally also within the same nose window.

    Masks must share an image grid. The optional window is (x0, y0, x1, y1),
    with exclusive upper bounds. Two empty masks have zero error.
    """
    predicted = _binary_mask(predicted_mask, "predicted_mask")
    reference = _binary_mask(reference_mask, "reference_mask")
    if predicted.shape != reference.shape:
        raise ValueError("silhouette masks must share the same image dimensions")

    nose_error = None
    if nose_window is not None:
        bounds = np.asarray(nose_window)
        if bounds.shape != (4,) or bounds.dtype.kind not in "iu":
            raise ValueError("nose_window must contain four integer bounds")
        x0, y0, x1, y1 = bounds
        height, width = predicted.shape
        if not (0 <= x0 < x1 <= width and 0 <= y0 < y1 <= height):
            raise ValueError("nose_window must be nonempty and inside the image")
        crop = np.s_[y0:y1, x0:x1]
        nose_error = _iou_error(predicted[crop], reference[crop])
    return SilhouetteErrors(_iou_error(predicted, reference), nose_error)


def landmark_reprojection_errors(
    projected_px: ArrayLike,
    reference_px: ArrayLike,
    image_size: tuple[int, int],
    *,
    visible: ArrayLike | None = None,
) -> LandmarkErrors:
    """Compare corresponding projected and observed (x, y) pixels in one view.

    image_size is (width, height). Distances are scaled isotropically so the full
    image's long edge is 1024 px. A Boolean visibility vector can exclude rows
    before checking coordinates or computing distances.
    """
    projected = np.asarray(projected_px, dtype=np.float64)
    reference = np.asarray(reference_px, dtype=np.float64)
    if (
        projected.ndim != 2
        or projected.shape[1] != 2
        or projected.shape != reference.shape
    ):
        raise ValueError("projected and reference landmarks must share a shape (N, 2)")
    size = np.asarray(image_size)
    if size.shape != (2,) or size.dtype.kind not in "iu" or (size <= 0).any():
        raise ValueError("image_size must contain positive integer width and height")
    if visible is not None:
        keep = np.asarray(visible)
        if keep.shape != (len(projected),) or keep.dtype.kind != "b":
            raise ValueError("visible must contain one Boolean per landmark")
        projected, reference = projected[keep], reference[keep]
    if len(projected) == 0:
        raise ValueError("at least one visible landmark is required")
    if not np.isfinite(projected).all() or not np.isfinite(reference).all():
        raise ValueError("visible landmarks must have finite coordinates")

    delta = projected - reference
    distances = np.hypot(delta[:, 0], delta[:, 1]) * (1024 / int(size.max()))
    return LandmarkErrors(
        mean_px=float(distances.mean()),
        rms_px=float(np.sqrt(np.mean(distances**2))),
        count=len(distances),
    )
