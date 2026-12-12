"""Core labels, model and metrics for the synthetic M6 pose/quality task."""

from collections.abc import Mapping
from itertools import pairwise
from typing import Any

import torch
from torch import nn
from torch.nn import functional as F

POSE_CLASSES = (
    "basal",
    "frontal",
    "left_3_4",
    "right_3_4",
    "left_profile",
    "right_profile",
)
QUALITY_CLASSES = ("acceptable", "blurry", "overexposed", "underexposed")


def _get(value: Any, key: str, default: Any = None) -> Any:
    """Read a field from either a mapping or a dataclass-like object."""
    if isinstance(value, Mapping):
        return value.get(key, default)
    return getattr(value, key, default)


def _vector3(value: Any, name: str) -> tuple[float, float, float]:
    if isinstance(value, Mapping):
        values = (value.get("x"), value.get("y"), value.get("z"))
    else:
        values = value
    try:
        if len(values) != 3:
            raise ValueError
        xyz = tuple(float(component) for component in values)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{name} must be a 3D vector") from exc
    if not all(torch.isfinite(torch.tensor(component)).item() for component in xyz):
        raise ValueError(f"{name} must contain finite values")
    return xyz


def camera_angles(eye_world: Any, target_world: Any) -> tuple[float, float]:
    """Return camera yaw and pitch in degrees using the project's +X/+Y/+Z axes.

    Yaw is positive when the camera is at +X (the person's left). Pitch is
    positive when the camera is above the target, matching sampling.py.
    """
    eye = _vector3(eye_world, "eye_world")
    target = _vector3(target_world, "target_world")
    dx, dy, dz = (eye[i] - target[i] for i in range(3))
    yaw = torch.rad2deg(torch.atan2(torch.tensor(dx), torch.tensor(dz))).item()
    horizontal = (dx * dx + dz * dz) ** 0.5
    pitch = torch.rad2deg(torch.atan2(torch.tensor(dy), torch.tensor(horizontal))).item()
    return float(yaw), float(pitch)


def pose_class(yaw_deg: float, pitch_deg: float) -> int:
    """Map camera angles to the fixed six-class pose label."""
    yaw = float(yaw_deg)
    pitch = float(pitch_deg)
    if not (torch.isfinite(torch.tensor(yaw)) and torch.isfinite(torch.tensor(pitch))):
        raise ValueError("camera angles must be finite")
    if pitch <= -18.0:
        return 0
    magnitude = abs(yaw)
    if magnitude < 15.0:
        return 1
    if magnitude <= 45.0:
        return 2 if yaw > 0 else 3
    return 4 if yaw > 0 else 5


def quality_class(
    blur_sigma_px_total: float,
    exposure_gain: float,
    clipped_fraction: float,
    mean_luma: float,
) -> int:
    """Classify the dominant synthetic image-quality issue using SPEC thresholds."""
    values = (blur_sigma_px_total, exposure_gain, clipped_fraction, mean_luma)
    if not all(torch.isfinite(torch.tensor(float(value))).item() for value in values):
        raise ValueError("quality measurements must be finite")
    if blur_sigma_px_total >= 1.5:
        return 1
    if exposure_gain >= 1.6 or clipped_fraction >= 0.15:
        return 2
    if exposure_gain <= 0.45 or mean_luma <= 0.20:
        return 3
    return 0


def derive_m6_labels(sample: Any, aug_meta: Mapping[str, Any]) -> tuple[int, int]:
    """Derive pose and quality labels from a sample and its augmentation metadata.

    Geometry may live at the top level, under ``camera``, or in ``params``.
    Augmentation measurement keys override matching sample/params values.
    """
    camera = _get(sample, "camera", {}) or {}
    params = _get(sample, "params", {}) or {}

    def sample_value(key: str, default: Any = None) -> Any:
        for source in (sample, camera, params):
            value = _get(source, key)
            if value is not None:
                return value
        return default

    eye = sample_value("eye_world")
    target = sample_value("target_world")
    if eye is None or target is None:
        raise ValueError("sample must provide eye_world and target_world")
    yaw, pitch = camera_angles(eye, target)
    pose = pose_class(yaw, pitch)

    base_blur = float(sample_value("blur_sigma_px", sample_value("blur_sigma_px_total", 0.0)))
    aug_blur = float(aug_meta.get("blur_sigma_px", aug_meta.get("blur_sigma_px_added", 0.0)))
    blur_total = float(aug_meta.get("blur_sigma_px_total", (base_blur**2 + aug_blur**2) ** 0.5))
    exposure = float(aug_meta.get("exposure_gain", sample_value("exposure_gain", 1.0)))
    clipped = float(aug_meta.get("clipped_fraction", sample_value("clipped_fraction", 0.0)))
    luma = float(aug_meta.get("mean_luma", sample_value("mean_luma", 0.5)))
    quality = quality_class(blur_total, exposure, clipped, luma)

    if bool(aug_meta.get("mirrored", False)):
        pose = {2: 3, 3: 2, 4: 5, 5: 4}.get(pose, pose)
    return pose, quality


class M6Net(nn.Module):
    """Five-stage classifier preserving a 4x4 spatial grid for pose prediction.

    At 128x128 input, the backbone has a 187-pixel receptive field.
    """

    arch = "m6_net_v2"

    def __init__(self):
        super().__init__()
        channels = (3, 24, 48, 96, 128, 128)
        blocks: list[nn.Module] = []
        for input_channels, output_channels in pairwise(channels):
            blocks.extend(
                (
                    nn.Conv2d(input_channels, output_channels, 3, stride=2, padding=1),
                    nn.BatchNorm2d(output_channels),
                    nn.SiLU(),
                    nn.Conv2d(output_channels, output_channels, 3, padding=1),
                    nn.BatchNorm2d(output_channels),
                    nn.SiLU(),
                )
            )
        self.features = nn.Sequential(*blocks)
        self.pool = nn.AdaptiveAvgPool2d(1)
        self.pose_pool = nn.AdaptiveAvgPool2d(4)
        self.dropout = nn.Dropout(0.2)
        self.pose_head = nn.Linear(128 * 4 * 4, len(POSE_CLASSES))
        self.quality_head = nn.Linear(128, len(QUALITY_CLASSES))

    def forward(self, rgb: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
        features = self.features(rgb)
        # The native 128px path is already 4x4. Avoid adaptive pooling's
        # nondeterministic CUDA backward when no spatial reduction is needed.
        pose_grid = features if features.shape[-2:] == (4, 4) else self.pose_pool(features)
        pose_features = self.dropout(pose_grid.flatten(1))
        quality_features = self.dropout(self.pool(features).flatten(1))
        return self.pose_head(pose_features), self.quality_head(quality_features)


class M6Inference(nn.Module):
    """Expose normalized pose and quality probabilities for inference/export."""

    def __init__(self, model: M6Net):
        super().__init__()
        self.model = model

    def forward(self, rgb: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
        pose_logits, quality_logits = self.model(rgb)
        return pose_logits.softmax(dim=1), quality_logits.softmax(dim=1)


def m6_loss(
    pose_logits: torch.Tensor,
    quality_logits: torch.Tensor,
    pose_t: torch.Tensor,
    quality_t: torch.Tensor,
) -> torch.Tensor:
    """Sum the two label-smoothed cross entropy losses."""
    return F.cross_entropy(pose_logits, pose_t.long(), label_smoothing=0.05) + F.cross_entropy(
        quality_logits, quality_t.long(), label_smoothing=0.05
    )


def _labels(values: Any, classes: int, name: str) -> torch.Tensor:
    tensor = torch.as_tensor(values).detach().to(device="cpu")
    if tensor.ndim == 2:
        tensor = tensor.argmax(dim=1)
    if tensor.ndim != 1:
        raise ValueError(f"{name} must be a vector of labels or a [N,C] score matrix")
    tensor = tensor.long()
    if tensor.numel() and bool(((tensor < 0) | (tensor >= classes)).any()):
        raise ValueError(f"{name} contains an out-of-range class")
    return tensor


def _metrics(prediction: torch.Tensor, truth: torch.Tensor, classes: int) -> tuple[float, float, list[list[int]]]:
    if prediction.numel() != truth.numel():
        raise ValueError("prediction and truth lengths must match")
    confusion = torch.zeros((classes, classes), dtype=torch.int64)
    if truth.numel():
        indices = truth * classes + prediction
        confusion = torch.bincount(indices, minlength=classes * classes).reshape(classes, classes)
    diagonal = confusion.diag().to(torch.float64)
    denominator = confusion.sum(dim=0) + confusion.sum(dim=1)
    present = denominator > 0
    f1 = 2 * diagonal[present] / denominator[present]
    accuracy = float(diagonal.sum() / truth.numel()) if truth.numel() else 0.0
    macro_f1 = float(f1.mean()) if f1.numel() else 0.0
    return accuracy, macro_f1, confusion.tolist()


def m6_metrics(
    pose_pred: Any,
    pose_true: Any,
    quality_pred: Any,
    quality_true: Any,
) -> dict[str, Any]:
    """Compute accuracies, macro F1 scores and row-truth confusion matrices."""
    pose_p = _labels(pose_pred, len(POSE_CLASSES), "pose_pred")
    pose_t = _labels(pose_true, len(POSE_CLASSES), "pose_true")
    quality_p = _labels(quality_pred, len(QUALITY_CLASSES), "quality_pred")
    quality_t = _labels(quality_true, len(QUALITY_CLASSES), "quality_true")
    pose_accuracy, pose_f1, pose_matrix = _metrics(pose_p, pose_t, len(POSE_CLASSES))
    quality_accuracy, quality_f1, quality_matrix = _metrics(
        quality_p, quality_t, len(QUALITY_CLASSES)
    )
    return {
        "pose_accuracy": pose_accuracy,
        "quality_accuracy": quality_accuracy,
        "pose_macro_f1": pose_f1,
        "quality_macro_f1": quality_f1,
        "pose_confusion_matrix": pose_matrix,
        "quality_confusion_matrix": quality_matrix,
    }
