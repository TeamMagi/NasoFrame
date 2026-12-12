"""Read geometry_pipeline.rs output without changing its units or vertex order."""

import json
import math
from dataclasses import dataclass
from pathlib import Path

from .glb import GlbError, GlbMesh, read_glb


class PipelineOutputError(ValueError):
    """Missing, malformed or unsupported geometry pipeline output."""


@dataclass(frozen=True)
class PipelineCaseOutput:
    case_dir: Path
    mesh: GlbMesh
    measurements: dict[str, float | None]
    scale: dict | None
    timings_ms: dict[str, float]
    report: dict
    raw_measurements: dict


_MEASUREMENT_FIELDS = (
    "nose_length_mm",
    "tip_projection_mm",
    "alar_width_mm",
    "nasofrontal_angle_deg",
    "nasolabial_angle_deg",
    "dorsal_deviation_mm",
)


def _invalid_constant(value):
    raise PipelineOutputError(f"non-finite JSON number: {value}")


def _object(value, label):
    if not isinstance(value, dict):
        raise PipelineOutputError(f"{label} must be an object")
    return value


def _read_json(path, *, optional=False):
    try:
        content = path.read_text(encoding="utf-8")
    except FileNotFoundError as exc:
        if optional:
            return {}
        raise PipelineOutputError(f"missing required file: {path.name}") from exc
    except (OSError, UnicodeError) as exc:
        raise PipelineOutputError(f"cannot read {path.name}") from exc
    try:
        value = json.loads(
            content, parse_constant=_invalid_constant,
            parse_float=lambda value: _number(float(value), "JSON number"),
        )
    except (ValueError, RecursionError) as exc:
        raise PipelineOutputError(f"invalid JSON in {path.name}") from exc
    return _object(value, path.name)


def _number(value, label):
    if type(value) not in (int, float):
        raise PipelineOutputError(f"{label} must be a finite number")
    try:
        value = float(value)
    except OverflowError as exc:
        raise PipelineOutputError(f"{label} must be a finite number") from exc
    if not math.isfinite(value):
        raise PipelineOutputError(f"{label} must be a finite number")
    return value


def read_pipeline_output(case_dir) -> PipelineCaseOutput:
    """Read face.glb and measurements.json, plus optional report/rig JSON.

    Measurements come from ``after_nose_refine`` (mm/degrees); missing fields
    become None. Scale metadata and raw JSON are retained unchanged. Timings
    map stage names to milliseconds, with report.total_ms under ``total``.
    The optional rig is checked as JSON but is not needed by this adapter.
    """
    case_dir = Path(case_dir)
    try:
        mesh = read_glb(case_dir / "face.glb")
    except GlbError as exc:
        raise PipelineOutputError("cannot read required face.glb") from exc
    raw = _read_json(case_dir / "measurements.json")
    unit = raw.get("unit", "mm_deg")
    if unit != "mm_deg":
        raise PipelineOutputError("measurements.unit must be mm_deg")
    measured = _object(raw.get("after_nose_refine", {}), "after_nose_refine")
    measurements = {
        field: None if measured.get(field) is None else _number(measured[field], field)
        for field in _MEASUREMENT_FIELDS
    }
    scale = raw.get("scale")
    if scale is not None:
        _object(scale, "scale")
    report = _read_json(case_dir / "report.json", optional=True)
    _read_json(case_dir / "rig_dense.json", optional=True)
    stages = report.get("stages", [])
    if not isinstance(stages, list):
        raise PipelineOutputError("report.stages must be an array")
    timings = {}
    for stage in stages:
        stage = _object(stage, "report stage")
        name = stage.get("stage")
        if not isinstance(name, str) or not name:
            raise PipelineOutputError("report stage name must be a nonempty string")
        if name == "total" or name in timings:
            raise PipelineOutputError("duplicate or reserved report stage name")
        if stage.get("ms") is not None:
            timings[name] = _number(stage["ms"], f"{name}.ms")
    if report.get("total_ms") is not None:
        timings["total"] = _number(report["total_ms"], "total_ms")
    return PipelineCaseOutput(case_dir, mesh, measurements, scale, timings, report, raw)
