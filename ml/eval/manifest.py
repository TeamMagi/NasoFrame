"""Loading and validation for person-disjoint reference datasets."""
import json
import math
from collections.abc import Iterable, Mapping
from dataclasses import dataclass
from pathlib import Path, PureWindowsPath

import numpy as np
from numpy.typing import NDArray


class ManifestError(ValueError):
    """Invalid reference manifest or associated data."""


@dataclass(frozen=True)
class ReferenceView:
    view_id: str
    mask_path: Path | None
    landmarks_px_path: Path | None


@dataclass(frozen=True)
class ReferenceCase:
    case_id: str
    participant_id: str
    session_id: str
    groups: Mapping[str, str]
    reference_mesh_path: Path
    reference_measurements: Mapping[str, float | None]
    input_dir: Path | None
    views: tuple[ReferenceView, ...]
    consent_ref: str | None


@dataclass(frozen=True)
class ReferenceManifest:
    root: Path
    schema_version: int
    dataset_version: str
    split: str
    is_synthetic: bool
    cases: tuple[ReferenceCase, ...]


_MEASUREMENTS = frozenset({"nose_length_mm", "tip_projection_mm", "alar_width_mm",
                           "nasofrontal_angle_deg", "nasolabial_angle_deg", "dorsal_deviation_mm"})


def _object(value, name):
    if not isinstance(value, dict):
        raise ManifestError(f"{name} must be an object")
    return value


def _string(value, name):
    if not isinstance(value, str) or not value.strip():
        raise ManifestError(f"{name} must be a non-empty string")
    return value


def _path(root, value, name, optional=False):
    if value is None and optional:
        return None
    value = _string(value, name)
    win = PureWindowsPath(value)
    path = Path(value)
    if path.is_absolute() or win.is_absolute() or win.drive or '..' in path.parts or '..' in win.parts:
        raise ManifestError(f"{name} must stay within the manifest directory")
    resolved = (root / path).resolve()
    if not resolved.is_relative_to(root):
        raise ManifestError(f"{name} must stay within the manifest directory")
    return resolved


def load_manifest(path: str | Path) -> ReferenceManifest:
    path = Path(path).resolve()
    try:
        with path.open(encoding="utf-8") as stream:
            data = _object(json.load(stream), "manifest")
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise ManifestError(f"cannot read manifest: {exc}") from exc
    root = path.parent
    version = data.get("schema_version")
    if type(version) is not int or version != 1:
        raise ManifestError("unsupported schema_version")
    dataset_version = _string(data.get("dataset_version"), "dataset_version")
    if data.get("split") != "reference":
        raise ManifestError("split must be reference")
    synthetic = data.get("is_synthetic")
    if type(synthetic) is not bool:
        raise ManifestError("is_synthetic must be a boolean")
    entries = data.get("cases")
    if not isinstance(entries, list):
        raise ManifestError("cases must be a list")
    cases = []
    seen = set()
    for entry in entries:
        entry = _object(entry, "case")
        case_id = _string(entry.get("case_id"), "case_id")
        if case_id in seen:
            raise ManifestError(f"duplicate case_id: {case_id}")
        seen.add(case_id)
        participant = _string(entry.get("participant_id"), "participant_id")
        session = _string(entry.get("session_id"), "session_id")
        groups = _object(entry.get("groups"), "groups")
        if any(not isinstance(k, str) or not isinstance(v, str) for k, v in groups.items()):
            raise ManifestError("group names and values must be strings")
        measurements = _object(entry.get("reference_measurements"), "reference_measurements")
        if set(measurements) - _MEASUREMENTS:
            raise ManifestError("unknown measurement name")
        converted = {}
        for key, value in measurements.items():
            if value is not None:
                if isinstance(value, bool) or not isinstance(value, (int, float)):
                    raise ManifestError(f"invalid measurement: {key}")
                try:
                    value = float(value)
                except OverflowError as exc:
                    raise ManifestError(f"invalid measurement: {key}") from exc
                if not math.isfinite(value):
                    raise ManifestError(f"non-finite measurement: {key}")
            converted[key] = value
        consent = entry.get("consent_ref")
        if consent is not None:
            consent = _string(consent, "consent_ref")
        if not synthetic and consent is None:
            raise ManifestError("real cases require consent_ref")
        view_entries = entry.get("views")
        if not isinstance(view_entries, list):
            raise ManifestError("views must be a list")
        views = []
        for view in view_entries:
            view = _object(view, "view")
            views.append(ReferenceView(_string(view.get("view_id"), "view_id"),
                _path(root, view.get("mask"), "mask", True),
                _path(root, view.get("landmarks_px"), "landmarks_px", True)))
        cases.append(ReferenceCase(case_id, participant, session, dict(groups),
            _path(root, entry.get("reference_mesh"), "reference_mesh"), converted,
            _path(root, entry.get("input_dir"), "input_dir", True), tuple(views), consent))
    return ReferenceManifest(root, version, dataset_version, "reference", synthetic, tuple(cases))


def check_disjoint(manifest: ReferenceManifest, training_participant_ids: Iterable[str]) -> None:
    training = set(training_participant_ids)
    if any(case.participant_id in training for case in manifest.cases):
        raise ManifestError("reference and training participants overlap")


def _numeric(array, name, shape_last):
    if array.ndim != 2 or array.shape[1] != shape_last or array.dtype.kind not in "iuf":
        raise ManifestError(f"invalid {name} shape or dtype")
    with np.errstate(over="ignore", invalid="ignore"):
        result = array.astype(np.float64)
    if not np.isfinite(result).all():
        raise ManifestError(f"non-finite {name}")
    return result


def load_reference_mesh(case: ReferenceCase) -> tuple[NDArray, NDArray, NDArray | None]:
    try:
        with np.load(case.reference_mesh_path, allow_pickle=False) as mesh:
            vertices = _numeric(mesh["vertices_m"], "vertices_m", 3)
            faces = mesh["faces"]
            if faces.ndim != 2 or faces.shape[1] != 3 or faces.dtype.kind not in "iu":
                raise ManifestError("invalid faces shape or dtype")
            if faces.size and (np.any(faces < 0) or np.any(faces >= len(vertices))):
                raise ManifestError("face index out of bounds")
            faces = faces.astype(np.int64)
            mask = mesh.get("nose_vertex_mask", None)
            if mask is not None and (mask.dtype != np.bool_ or mask.shape != (len(vertices),)):
                raise ManifestError("invalid nose_vertex_mask")
            return vertices, faces, mask
    except (OSError, ValueError, KeyError, TypeError, EOFError) as exc:
        if isinstance(exc, ManifestError):
            raise
        raise ManifestError(f"cannot load reference mesh: {exc}") from exc


def load_view_arrays(view: ReferenceView) -> tuple[NDArray | None, NDArray | None]:
    try:
        mask = np.load(view.mask_path, allow_pickle=False) if view.mask_path is not None else None
        if mask is not None and (not isinstance(mask, np.ndarray) or mask.ndim != 2 or mask.dtype != np.bool_):
            raise ManifestError("invalid view mask")
        landmarks = np.load(view.landmarks_px_path, allow_pickle=False) if view.landmarks_px_path is not None else None
        if landmarks is not None:
            if not isinstance(landmarks, np.ndarray):
                raise ManifestError("invalid landmarks")
            landmarks = _numeric(landmarks, "landmarks", 2)
        return mask, landmarks
    except (OSError, ValueError, TypeError, EOFError) as exc:
        if isinstance(exc, ManifestError):
            raise
        raise ManifestError(f"cannot load view arrays: {exc}") from exc
