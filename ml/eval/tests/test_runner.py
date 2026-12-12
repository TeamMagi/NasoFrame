"""Synthetic end-to-end runs, subprocess isolation, gate failures and tracking."""

import json
import subprocess
import sys
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock

import numpy as np
import pytest

from ml.eval import (
    load_manifest,
    load_reference_mesh,
    make_synthetic_refset,
    run_evaluation,
)
from ml.eval.__main__ import _command, main
from ml.eval.glb import read_glb


@pytest.fixture
def refset(tmp_path):
    return make_synthetic_refset(tmp_path / "set", cases=2, participants=1)


def _run(manifest, tmp_path, **kwargs):
    return run_evaluation(manifest, manifest.parent / "predictions", tmp_path / "reports", **kwargs)


def _edit_manifest(path, update):
    manifest = json.loads(path.read_text(encoding="utf-8"))
    update(manifest)
    path.write_text(json.dumps(manifest), encoding="utf-8")


def test_synthetic_end_to_end_schema_and_known_perturbation(refset, tmp_path):
    manifest = load_manifest(refset)
    vertices, faces, nose = load_reference_mesh(manifest.cases[0])
    prediction = read_glb(refset.parent / "predictions/case-000/face.glb")
    np.testing.assert_allclose(prediction.positions_m - vertices, np.tile([0, 0, 0.0005], (len(vertices), 1)),
                               atol=1e-8)
    np.testing.assert_array_equal(prediction.faces, faces)
    assert nose.any()
    report, code = _run(refset, tmp_path, group_keys=("sex", "age_band"))
    assert code == 0 and report["gate"]["passed"]
    assert report["schema_version"] == 1 and report["is_synthetic"]
    assert len(report["cases"]) == 2
    assert report["summary"]["nose_length_mm_abs_error"]["mean"] == 0.5
    assert report["summary"]["nose_chamfer_mm"]["count"] == 1
    assert set(report["groups"]) == {"sex", "age_band"}
    for suffix in ("json", "md", "html"):
        assert (tmp_path / "reports" / f"report.{suffix}").is_file()
    assert json.loads((tmp_path / "reports/report.json").read_text(encoding="utf-8")) == report


def test_champion_regression_fails_and_improvement_passes(refset, tmp_path):
    champion, code = _run(refset, tmp_path)
    assert code == 0
    champion_path = tmp_path / "reports/report.json"
    worse = make_synthetic_refset(tmp_path / "worse", cases=2, participants=1, perturb_mm=3)
    report, code = run_evaluation(worse, worse.parent / "predictions", tmp_path / "candidate",
                                  champion_report=champion_path)
    assert code == 1
    assert report["champion_ref"] == champion["report_id"]
    assert report["gate"]["mode"] == "champion_vs_candidate"
    assert report["gate"]["deltas"]["nose_chamfer_mm"] > 0
    better = make_synthetic_refset(tmp_path / "better", cases=2, participants=1, perturb_mm=0.1)
    report, code = run_evaluation(better, better.parent / "predictions", tmp_path / "better-report",
                                  champion_report=champion_path)
    assert code == 0 and report["gate"]["deltas"]["nose_chamfer_mm"] < 0
    _, code = run_evaluation(refset, refset.parent / "predictions", tmp_path / "equal",
                             champion_report=champion_path)
    assert code == 1  # Equality does not promote a candidate.


def test_input_errors_return_two(refset, tmp_path):
    bad = tmp_path / "bad.json"
    bad.write_text("{broken", encoding="utf-8")
    report, code = _run(bad, tmp_path)
    assert code == 2 and "error" in report
    train = tmp_path / "train.txt"
    train.write_text("synthetic-000\n", encoding="utf-8")
    assert _run(refset, tmp_path, training_participants=train)[1] == 2
    assert _run(refset, tmp_path, training_participants=tmp_path / "absent.txt")[1] == 2
    assert _run(refset, tmp_path, champion_report=bad)[1] == 2
    assert _run(refset, tmp_path, timeout_s=0)[1] == 2
    _edit_manifest(refset, lambda data: data["cases"][0].update(case_id="../escape"))
    assert _run(refset, tmp_path)[1] == 2


def test_invalid_reference_and_incompatible_champion(refset, tmp_path):
    assert _run(refset, tmp_path)[1] == 0
    champion = tmp_path / "reports/report.json"
    saved = json.loads(champion.read_text(encoding="utf-8"))
    saved["dataset_version"] = "different-dataset"
    champion.write_text(json.dumps(saved), encoding="utf-8")
    assert _run(refset, tmp_path, champion_report=champion)[1] == 2
    load_manifest(refset).cases[0].reference_mesh_path.write_bytes(b"broken")
    assert _run(refset, tmp_path)[1] == 2


def test_missing_prediction_is_isolated_and_error_contains_no_source_data(refset, tmp_path):
    path = refset.parent / "predictions/case-000/measurements.json"
    path.write_text('{"after_nose_refine":{"nose_length_mm":"PRIVATE_PAYLOAD"}}', encoding="utf-8")
    report, code = _run(refset, tmp_path)
    assert code == 1
    assert [case["status"] for case in report["cases"]] == ["failed", "ok"]
    assert "PRIVATE_PAYLOAD" not in json.dumps(report)
    assert str(refset.parent) not in json.dumps(report)


def test_pipeline_command_real_subprocess_and_temp_cleanup(refset, tmp_path):
    script = (
        "import pathlib,shutil,sys; "
        "src=pathlib.Path(sys.argv[1]); dst=pathlib.Path(sys.argv[2]); "
        "shutil.copytree(src.parents[1]/'predictions'/src.name,dst,dirs_exist_ok=True)"
    )
    report, code = run_evaluation(refset, None, tmp_path / "pipeline-report",
                                  pipeline_cmd=[sys.executable, "-c", script])
    assert code == 0 and len(report["cases"]) == 2
    assert sorted(path.name for path in (tmp_path / "pipeline-report").iterdir()) == [
        "report.html", "report.json", "report.md"
    ]


@pytest.mark.parametrize("command,timeout", [
    ([sys.executable, "-c", "raise SystemExit(9)"], 10),
    ([sys.executable, "-c", "import time; time.sleep(10)"], 0.02),
    (["missing-nasoframe-executable-123"], 10),
])
def test_pipeline_failure_timeout_and_spawn_failure_are_isolated(refset, tmp_path, command, timeout):
    # A stale prediction folder cannot rescue a failed pipeline invocation.
    report, code = run_evaluation(refset, None, tmp_path / "reports",
                                  pipeline_cmd=command, timeout_s=timeout)
    assert code == 1 and len(report["cases"]) == 2
    assert all(case["status"] == "failed" for case in report["cases"])


def test_optional_nose_mask_and_views(refset, tmp_path):
    mask = np.array([[True, False], [False, True]])
    landmarks = np.array([[0., 0.], [1., 1.]])
    np.save(refset.parent / "mask.npy", mask)
    np.save(refset.parent / "landmarks.npy", landmarks)
    _edit_manifest(refset, lambda data: data["cases"][0].update(views=[{
        "view_id": "front", "mask": "mask.npy", "landmarks_px": "landmarks.npy"
    }]))
    case_dir = refset.parent / "predictions/case-000"
    (case_dir / "nose_vertex_mask.npy").unlink()  # Identical topology reuses the reference mask.
    view_dir = case_dir / "views/front"
    view_dir.mkdir(parents=True)
    np.save(view_dir / "mask.npy", mask)
    np.save(view_dir / "landmarks_px.npy", landmarks + [3, 4])
    report, code = _run(refset, tmp_path)
    assert code == 0
    assert report["cases"][0]["metrics"]["landmark_mean_px"] == 5
    assert report["cases"][0]["metrics"]["silhouette_iou_error"] == 0
    (view_dir / "mask.npy").unlink()
    report, code = _run(refset, tmp_path)
    assert code == 1 and report["cases"][0]["status"] == "failed"


def test_unexpected_errors_return_three(refset, tmp_path, monkeypatch):
    monkeypatch.setattr("ml.eval.runner.write_report", Mock(side_effect=RuntimeError("PRIVATE")))
    report, code = _run(refset, tmp_path)
    assert code == 3 and "PRIVATE" not in report["error"]


def test_optional_mlflow_logs_only_reports(refset, tmp_path, monkeypatch):
    fake = Mock()
    fake.MlflowClient.return_value.get_experiment_by_name.return_value = SimpleNamespace(
        artifact_location="mlflow-artifacts:/eval"
    )
    fake.start_run.return_value = nullcontext(SimpleNamespace(
        info=SimpleNamespace(artifact_uri="mlflow-artifacts:/eval/run")))
    monkeypatch.setitem(sys.modules, "mlflow", fake)
    report, code = _run(refset, tmp_path, tracking_uri="http://127.0.0.1:5000")
    assert code == 0
    fake.set_tracking_uri.assert_called_once_with("http://127.0.0.1:5000")
    assert {Path(call.args[0]).name for call in fake.log_artifact.call_args_list} == {
        "report.json", "report.md", "report.html"
    }
    assert fake.log_metrics.call_args.args[0]["gate_passed"] == 1
    assert fake.log_params.call_args.args[0]["report_id"] == report["report_id"]


def test_missing_mlflow_leaves_local_reports_and_explains_error(refset, tmp_path, monkeypatch):
    monkeypatch.setitem(sys.modules, "mlflow", None)
    report, code = _run(refset, tmp_path, tracking_uri="http://127.0.0.1:5000")
    assert code == 3 and "mlflow paketi kurulu değil" in report["error"]
    assert (tmp_path / "reports/report.json").is_file()


def test_cli_and_windows_command_quoting(tmp_path, capsys):
    assert _command('"C:\\Program Files\\NasoFrame\\pipeline.exe" --version v1') == [
        "C:\\Program Files\\NasoFrame\\pipeline.exe", "--version", "v1"
    ]
    assert main(["make-synthetic", "--out", str(tmp_path / "set"),
                 "--cases", "1", "--participants", "1"]) == 0
    assert main(["--manifest", str(tmp_path / "set/manifest.json"),
                 "--predictions", str(tmp_path / "set/predictions"),
                 "--out", str(tmp_path / "reports")]) == 0
    assert "GEÇTİ" in capsys.readouterr().out
    cli = subprocess.run([sys.executable, "-m", "ml.eval", "--manifest", str(tmp_path / "missing"),
                          "--predictions", str(tmp_path / "set/predictions"),
                          "--out", str(tmp_path / "bad")], capture_output=True, check=False)
    assert cli.returncode == 2


@pytest.mark.parametrize("kwargs", [{"cases": 0}, {"participants": 0},
                                      {"perturb_mm": -1}, {"perturb_mm": float("nan")}])
def test_synthetic_invalid_parameters(tmp_path, kwargs):
    with pytest.raises(ValueError):
        make_synthetic_refset(tmp_path, **kwargs)
