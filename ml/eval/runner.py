"""Reference-set evaluation orchestration, failure isolation and optional tracking."""

import json
import math
import subprocess
from datetime import datetime, timezone
from pathlib import Path, PureWindowsPath
from tempfile import TemporaryDirectory

import numpy as np

from .aggregate import gate, results_from_json
from .case_eval import CaseResult, ViewInputs, evaluate_case
from .manifest import (
    ManifestError,
    check_disjoint,
    load_manifest,
    load_reference_mesh,
    load_view_arrays,
)
from .pipeline_io import PipelineOutputError, read_pipeline_output
from .report import REPORT_SCHEMA_VERSION, build_report, write_report


class EvaluationInputError(ValueError):
    """A run cannot start with these inputs."""


def _child(root, identifier):
    """IDs are single path components, including on Windows and through symlinks."""
    if (not identifier or identifier in {".", ".."}
            or "/" in identifier or "\\" in identifier or ":" in identifier
            or PureWindowsPath(identifier).drive):
        raise EvaluationInputError("Vaka/görünüm kimliği tek bir klasör adı olmalı.")
    root = Path(root).resolve()
    path = (root / identifier).resolve()
    if path == root or not path.is_relative_to(root):
        raise EvaluationInputError("Vaka/görünüm yolu kök klasörün dışına çıkamaz.")
    return path


def _champion(path, manifest):
    if path is None:
        return None, None
    try:
        report = json.loads(Path(path).read_text(encoding="utf-8"))
        if (not isinstance(report, dict)
                or type(report.get("schema_version")) is not int
                or report["schema_version"] != REPORT_SCHEMA_VERSION
                or report.get("dataset_version") != manifest.dataset_version
                or report.get("split") != manifest.split
                or report.get("is_synthetic") is not manifest.is_synthetic):
            raise ValueError("incompatible report")
        results = results_from_json(report["cases"])
        identities = {case.case_id: (case.participant_id, dict(case.groups))
                      for case in manifest.cases}
        if (len(results) != len(identities)
                or len({case.case_id for case in results}) != len(results)
                or any(identities.get(case.case_id) != (case.participant_id, dict(case.groups))
                       for case in results)):
            raise ValueError("incompatible cases")
        ref = report.get("report_id")
        if not isinstance(ref, str) or not ref:
            ref = Path(path).name
        return results, ref
    except (OSError, UnicodeError, ValueError, TypeError, KeyError, OverflowError) as exc:
        raise EvaluationInputError("Şampiyon raporu okunamadı veya referans setiyle uyumsuz.") from exc


def _array(path):
    return np.load(path, allow_pickle=False) if path.is_file() else None


def _evaluate(case, directory, reference, reference_views):
    output = read_pipeline_output(directory)
    vertices, faces, nose = reference
    predicted_nose = None
    if nose is not None:
        predicted_nose = _array(directory / "nose_vertex_mask.npy")
        if predicted_nose is None:
            if len(vertices) != len(output.mesh.positions_m) or not np.array_equal(faces, output.mesh.faces):
                raise PipelineOutputError("nose mask requires matching topology")
            predicted_nose = nose
    views = []
    for view_id, (mask, landmarks) in reference_views:
        view_dir = _child(directory / "views", view_id)
        predicted_mask = _array(view_dir / "mask.npy") if mask is not None else None
        predicted_landmarks = _array(view_dir / "landmarks_px.npy") if landmarks is not None else None
        # Missing predictions for known references must fail, never disappear
        # from the gate's intersection of metrics.
        if ((mask is not None and predicted_mask is None)
                or (landmarks is not None and predicted_landmarks is None)):
            raise PipelineOutputError("missing view prediction")
        views.append(ViewInputs(view_id, predicted_mask, mask, predicted_landmarks, landmarks))
    if any(value is not None and output.measurements.get(name) is None
           for name, value in case.reference_measurements.items()):
        raise PipelineOutputError("missing measurement prediction")
    result = evaluate_case(
        case.case_id, case.participant_id, case.groups,
        output.mesh.positions_m, output.mesh.faces, vertices, faces,
        reference_nose_mask=nose, predicted_nose_mask=predicted_nose,
        predicted_measurements=output.measurements,
        reference_measurements=case.reference_measurements, views=views,
    )
    if result.status == "failed":
        return _failed(case, "Vaka metrikleri hesaplanamadı.")
    return result


def _failed(case, message):
    return CaseResult(case.case_id, case.participant_id, dict(case.groups), "failed", message, {})


def _run_cases(manifest, predictions, pipeline_cmd, timeout_s):
    results = []
    for case in manifest.cases:
        # Reference-side failures invalidate the input; prediction-side failures
        # become failed cases so the other cases still run.
        reference = load_reference_mesh(case)
        reference_views = [(view.view_id, load_view_arrays(view)) for view in case.views]
        directory = _child(predictions, case.case_id)
        try:
            if pipeline_cmd is not None:
                if case.input_dir is None or not case.input_dir.is_dir():
                    raise EvaluationInputError("Pipeline için her vakada geçerli input_dir gerekli.")
                directory.mkdir(parents=True, exist_ok=False)
                subprocess.run(
                    [*pipeline_cmd, str(case.input_dir), str(directory)],
                    shell=False, timeout=timeout_s, check=True,
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                )
            results.append(_evaluate(case, directory, reference, reference_views))
        except EvaluationInputError:
            raise
        except subprocess.TimeoutExpired:
            results.append(_failed(case, "Pipeline zaman aşımına uğradı."))
        except subprocess.CalledProcessError:
            results.append(_failed(case, "Pipeline başarısız çıkış kodu döndürdü."))
        except (OSError, ValueError, EOFError):
            results.append(_failed(case, "Tahmin çıktısı eksik, geçersiz veya okunamadı."))
    return results


def _track(report, paths, tracking_uri):
    import mlflow
    from mlflow import MlflowClient

    from ml.infra.mlflow_session import (
        guard_artifact,
        isolated_mlflow_env,
        require_proxied_artifacts,
        validate_tracking_uri,
    )

    validate_tracking_uri(tracking_uri)
    experiment = "nasoframe-gor8-eval"
    with isolated_mlflow_env():
        mlflow.set_tracking_uri(tracking_uri)
        client = MlflowClient(tracking_uri=tracking_uri)
        require_proxied_artifacts(client, experiment)
        mlflow.set_experiment(experiment)
        require_proxied_artifacts(client, experiment)
        with mlflow.start_run() as run:
            if not run.info.artifact_uri.startswith("mlflow-artifacts:/"):
                raise RuntimeError("MLflow deneyi sunucu üzerinden artifact aktarımı gerektiriyor.")
            mlflow.log_params({
                "report_id": report["report_id"], "dataset_version": report["dataset_version"],
                "pipeline_name": report["pipeline"]["name"],
                "pipeline_version": report["pipeline"]["version"],
                "is_synthetic": str(report["is_synthetic"]),
            })
            metrics = {f"{name}.{stat}": float(value)
                       for name, stats in report["summary"].items() for stat, value in stats.items()}
            metrics["gate_passed"] = float(report["gate"]["passed"])
            metrics["failed_cases"] = float(sum(case["status"] == "failed" for case in report["cases"]))
            mlflow.log_metrics(metrics)
            for kind in ("json", "md", "html"):
                path = paths[kind]
                guard_artifact(path)
                mlflow.log_artifact(str(path))


def run_evaluation(
    manifest_path, predictions_dir, out_dir, *, pipeline_cmd: list[str] | None = None,
    champion_report: Path | None = None, training_participants: Path | None = None,
    timeout_s=600, tracking_uri=None, group_keys=(),
) -> tuple[dict, int]:
    """Return (report, 0/1), or ({error: Turkish message}, 2/3).

    Exactly one prediction source is required. Pipeline output lives in a fresh
    temporary directory under out_dir and is removed after evaluation. Errors
    never include raw subprocess output, array contents or source paths.
    """
    try:
        if (predictions_dir is None) == (pipeline_cmd is None):
            raise EvaluationInputError("Tam olarak bir tahmin klasörü veya pipeline komutu gerekli.")
        if pipeline_cmd is not None and (
            not isinstance(pipeline_cmd, list) or not pipeline_cmd
            or any(not isinstance(arg, str) or not arg for arg in pipeline_cmd)
        ):
            raise EvaluationInputError("Pipeline komutu boş olmayan bir argüman listesi olmalı.")
        if (isinstance(timeout_s, bool) or not isinstance(timeout_s, (int, float))
                or not math.isfinite(timeout_s) or timeout_s <= 0):
            raise EvaluationInputError("Zaman aşımı pozitif ve sonlu saniye değeri olmalı.")
        manifest = load_manifest(manifest_path)
        for case in manifest.cases:
            _child(out_dir, case.case_id)
            for view in case.views:
                _child(out_dir, view.view_id)
        if training_participants is not None:
            try:
                ids = Path(training_participants).read_text(encoding="utf-8").splitlines()
            except (OSError, UnicodeError) as exc:
                raise EvaluationInputError("Eğitim katılımcı listesi okunamadı.") from exc
            check_disjoint(manifest, (line.strip() for line in ids if line.strip()))
        champion, champion_ref = _champion(champion_report, manifest)
        if predictions_dir is not None and not Path(predictions_dir).is_dir():
            raise EvaluationInputError("Tahmin kök klasörü bulunamadı.")
        Path(out_dir).mkdir(parents=True, exist_ok=True)
        if pipeline_cmd is None:
            results = _run_cases(manifest, Path(predictions_dir), None, timeout_s)
        else:
            with TemporaryDirectory(prefix="pipeline-", dir=out_dir) as temporary:
                results = _run_cases(manifest, Path(temporary), pipeline_cmd, timeout_s)
        decision = gate(results, champion)
        report = build_report(
            manifest=manifest, results=results, gate_decision=decision,
            pipeline_name=Path(pipeline_cmd[0]).name if pipeline_cmd else "pipeline",
            pipeline_version="unknown",
            generated_at_utc=datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
            champion_ref=champion_ref, group_keys=group_keys,
        )
        paths = write_report(report, out_dir)
        if tracking_uri is not None:
            try:
                _track(report, paths, tracking_uri)
            except ImportError:
                return {"error": "MLflow kaydı istendi ancak mlflow paketi kurulu değil."}, 3
            except Exception:  # noqa: BLE001 - third-party failures map to exit 3 without raw diagnostics.
                return {"error": "MLflow kaydı başarısız; yerel rapor dosyaları yazıldı. "
                        "mlflow paketini, izinli tracking URI ve sunucu artifact ayarlarını kontrol edin."}, 3
        return report, 0 if decision.passed else 1
    except EvaluationInputError as exc:
        return {"error": str(exc)}, 2
    except ManifestError:
        return {"error": "Manifest veya referans verileri geçersiz; kişi ayrımını da kontrol edin."}, 2
    except Exception:  # noqa: BLE001 - public boundary guarantees exit 3 and data-free diagnostics.
        return {"error": "Değerlendirme sırasında beklenmeyen bir hata oluştu."}, 3
