"""Participant-weighted reports and a candidate promotion gate; no file I/O."""

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from math import isfinite
from typing import Literal

import numpy as np

from .case_eval import CaseResult

# Canonical names; view.<id>.<name> metrics have the same direction as <name>.
LOWER_IS_BETTER = frozenset({
    "face_chamfer_mm", "face_pred_to_ref_mm", "face_ref_to_pred_mm",
    "nose_chamfer_mm", "nose_length_mm_abs_error", "tip_projection_mm_abs_error",
    "alar_width_mm_abs_error", "nasofrontal_angle_deg_abs_error",
    "nasolabial_angle_deg_abs_error", "silhouette_iou_error", "landmark_mean_px",
})


@dataclass(frozen=True)
class MetricStats:
    count: int
    mean: float
    median: float
    p95: float
    max: float


def summarize(results: Sequence[CaseResult]) -> dict[str, MetricStats]:
    """Average available successful cases per participant, then participants.

    Count is the number of participants contributing to this metric. Missing
    metrics have no contribution; nonfinite values are rejected, not hidden.
    Percentiles use NumPy's linear interpolation.
    """
    by_metric: dict[str, dict[str, list[float]]] = {}
    for result in results:
        if result.status == "failed":
            continue
        for name, value in result.metrics.items():
            value = float(value)
            if not isfinite(value):
                raise ValueError(f"nonfinite metric: {name}")
            by_metric.setdefault(name, {}).setdefault(
                result.participant_id, []
            ).append(value)
    summaries = {}
    for name, participants in sorted(by_metric.items()):
        values = np.array([np.mean(cases) for cases in participants.values()])
        summaries[name] = MetricStats(
            len(values), float(values.mean()), float(np.median(values)),
            float(np.percentile(values, 95)), float(values.max()),
        )
    return summaries


def group_summaries(
    results: Sequence[CaseResult], group_key: str
) -> dict[str, dict[str, MetricStats]]:
    """Summarize each named group independently; skip missing group labels."""
    groups: dict[str, list[CaseResult]] = {}
    for result in results:
        if group_key in result.groups:
            groups.setdefault(result.groups[group_key], []).append(result)
    return {name: summarize(cases) for name, cases in sorted(groups.items())}


def _metric_kind(name: str) -> str:
    name = name.removesuffix("_abs_error")
    if name.endswith("silhouette_iou_error"):
        return "silhouette_iou_error"
    for unit in ("mm", "deg", "px"):
        if name.endswith(f"_{unit}"):
            return f"*_{unit}"
    return name


def _default_tolerances() -> dict[str, float]:
    units = {"*_mm": 0.05, "*_deg": 0.2, "*_px": 0.2,
             "silhouette_iou_error": 0.005}
    return units | {name: units[_metric_kind(name)] for name in LOWER_IS_BETTER}


@dataclass(frozen=True)
class GateConfig:
    absolute_max: Mapping[str, float] = field(default_factory=lambda: {
        "face_chamfer_mm": 2.0, "nose_chamfer_mm": 1.0,
    })
    regression_tolerance: Mapping[str, float] = field(default_factory=_default_tolerances)
    must_improve: tuple[str, ...] = ("nose_chamfer_mm",)
    max_failed_cases: int = 0


@dataclass(frozen=True)
class GateDecision:
    passed: bool
    mode: Literal["baseline_only", "champion_vs_candidate"]
    checks: tuple[tuple[str, bool, str], ...]
    deltas: dict[str, float]


def gate(
    candidate: Sequence[CaseResult],
    champion: Sequence[CaseResult] | None,
    config: GateConfig | None = None,
) -> GateDecision:
    """Apply inclusive absolute limits to participant-weighted metric means.

    With a champion, compare common means with inclusive regression tolerances
    and require strictly negative deltas for every must_improve metric. Missing
    threshold/improvement metrics fail closed. Unknown units have zero tolerance.
    Regression keys can be exact metric names or unit patterns (*_mm/deg/px).
    """
    if config is None:
        config = GateConfig()
    mode = "baseline_only" if champion is None else "champion_vs_candidate"
    checks: list[tuple[str, bool, str]] = []
    deltas = {}
    failed = sum(result.status == "failed" for result in candidate)
    checks.append(("failed_cases", failed <= config.max_failed_cases,
                   f"{failed} failed cases; limit {config.max_failed_cases}"))
    checks.append(("nonempty", bool(candidate), "candidate must contain cases"))
    candidate_ids = {result.case_id for result in candidate}
    checks.append(("unique_case_ids", len(candidate_ids) == len(candidate),
                   "candidate case IDs must be unique"))
    if champion is not None:
        champion_ids = {result.case_id for result in champion}
        checks.append(("case_set", candidate_ids == champion_ids,
                       "same case set" if candidate_ids == champion_ids
                       else "case set mismatch"))
        checks.append(("champion_unique_case_ids", len(champion_ids) == len(champion),
                       "champion case IDs must be unique"))
    try:
        current = summarize(candidate)
        previous = summarize(champion) if champion is not None else {}
    except (ValueError, TypeError, OverflowError) as error:
        checks.append(("valid_metrics", False, str(error)))
        return GateDecision(False, mode, tuple(checks), deltas)

    checks.append(("evaluated_metrics", bool(current),
                   "candidate must contain successful measurements"))

    for name, limit in sorted(config.absolute_max.items()):
        stats = current.get(name)
        passed = stats is not None and isfinite(limit) and stats.mean <= limit
        detail = f"mean {stats.mean:g} <= {limit:g}" if stats else "missing metric"
        checks.append((f"absolute_max.{name}", passed, detail))

    if champion is not None:
        for name in sorted(current.keys() & previous.keys()):
            delta = current[name].mean - previous[name].mean
            deltas[name] = delta
            tolerance = config.regression_tolerance.get(
                name, config.regression_tolerance.get(_metric_kind(name), 0.0)
            )
            checks.append((f"regression.{name}",
                           isfinite(tolerance) and tolerance >= 0
                           and current[name].mean <= previous[name].mean + tolerance,
                           f"delta {delta:g}; tolerance {tolerance:g}"))
        for name in config.must_improve:
            delta = deltas.get(name)
            checks.append((f"must_improve.{name}", delta is not None and delta < 0,
                           "missing metric" if delta is None
                           else f"delta {delta:g} must be < 0"))
    return GateDecision(all(passed for _, passed, _ in checks), mode,
                        tuple(checks), deltas)


def results_to_json(results: Sequence[CaseResult]) -> list[dict]:
    """Return JSON-compatible records (use json.dumps to obtain text)."""
    records = [{
        "case_id": result.case_id,
        "participant_id": result.participant_id,
        "groups": dict(result.groups),
        "status": result.status,
        "error": result.error,
        "metrics": {name: float(value) for name, value in result.metrics.items()},
    } for result in results]
    results_from_json(records)  # Apply the same schema validation in both directions.
    return records


def results_from_json(obj: object) -> list[CaseResult]:
    """Validate records returned by json.loads; never read a file implicitly."""
    if not isinstance(obj, list):
        raise ValueError("results must be a JSON list")  # noqa: TRY004 - preserve the public ValueError for malformed payloads.
    results = []
    expected = {"case_id", "participant_id", "groups", "status", "error", "metrics"}
    for record in obj:
        if not isinstance(record, dict) or set(record) != expected:
            raise ValueError("invalid CaseResult fields")
        if not all(isinstance(record[key], str) for key in ("case_id", "participant_id")):
            raise ValueError("case_id and participant_id must be strings")
        groups = record["groups"]
        if not isinstance(groups, dict) or not all(
            isinstance(key, str) and isinstance(value, str)
            for key, value in groups.items()
        ):
            raise ValueError("groups must map strings to strings")
        status, error, metrics = record["status"], record["error"], record["metrics"]
        if status not in ("ok", "failed") or (error is not None and not isinstance(error, str)):
            raise ValueError("invalid status or error")
        if not isinstance(metrics, dict) or not all(
            isinstance(key, str) and isinstance(value, (int, float))
            and not isinstance(value, bool) and isfinite(value)
            for key, value in metrics.items()
        ):
            raise ValueError("metrics must map strings to finite numbers")
        if (status == "ok" and error is not None) or (
            status == "failed" and (error is None or metrics)
        ):
            raise ValueError("status, error and metrics are inconsistent")
        results.append(CaseResult(
            record["case_id"], record["participant_id"], dict(groups), status, error,
            {name: float(value) for name, value in metrics.items()},
        ))
    return results
