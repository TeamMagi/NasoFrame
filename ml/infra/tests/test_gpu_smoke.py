import contextlib
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import torch

from ml.infra.dataset import generate_snapshot, load_smoke_snapshot
from ml.infra.gpu_smoke import EXPERIMENT, _git_commit, _log_and_verify, _train, main


class GpuSmokeTests(unittest.TestCase):
    def test_verified_fixture_improves_validation_on_cpu(self):
        with tempfile.TemporaryDirectory() as directory:
            snapshot = generate_snapshot(Path(directory))
            _, rows = load_smoke_snapshot(snapshot)
            device, metrics = _train(rows, torch.device("cpu"))

        self.assertEqual(device, "cpu")
        self.assertLess(
            metrics["validation_mse_after"], metrics["validation_mse_before"]
        )

    def test_cuda_request_fails_when_unavailable(self):
        with (
            patch("ml.infra.gpu_smoke.torch.cuda.is_available", return_value=False),
            contextlib.redirect_stderr(io.StringIO()) as output,
            self.assertRaises(SystemExit) as exit_status,
        ):
            main(["--snapshot", "not-read", "--device", "cuda"])

        self.assertEqual(exit_status.exception.code, 2)
        self.assertIn("CUDA was requested but is unavailable", output.getvalue())

    def test_invalid_uri_fails_before_loading_snapshot_or_checking_cuda(self):
        with patch.dict(os.environ, {}, clear=True):
            for uri in (
                "http://127.0.0.1:99999",
                "http://127.0.0.1:abc",
                "http://127.0.0.1/yanlis",
                "https://untrusted.example",
            ):
                with (
                    self.subTest(uri=uri),
                    patch("ml.infra.gpu_smoke.load_smoke_snapshot") as load,
                    patch("ml.infra.gpu_smoke.torch.cuda.is_available") as cuda,
                    contextlib.redirect_stderr(io.StringIO()),
                    self.assertRaises(SystemExit) as status,
                ):
                    main(["--snapshot", "not-read", "--tracking-uri", uri])
                self.assertEqual(status.exception.code, 2)
                load.assert_not_called()
                cuda.assert_not_called()

    def test_small_splits_fail_clearly(self):
        for split in ("train", "validation"):
            for count in (0, 3):
                rows = [
                    {"split": name, "features": [0.0], "target": 1.0}
                    for name in ("train", "validation")
                    for _ in range(count if name == split else 4)
                ]
                with (
                    self.subTest(split=split, count=count),
                    self.assertRaisesRegex(
                        ValueError,
                        f"{split} split requires at least 4 examples; got {count}",
                    ),
                ):
                    _train(rows, torch.device("cpu"))

    def test_metadata_is_logged_and_printed(self):
        for target in (None, "internal-gpu"):
            with (
                self.subTest(target=target),
                patch(
                    "ml.infra.gpu_smoke.load_smoke_snapshot",
                    return_value=({"version": "v1"}, []),
                ),
                patch("ml.infra.gpu_smoke._train", return_value=("cpu", {"mse": 0.1})),
                patch("ml.infra.gpu_smoke._git_commit", return_value="abc123"),
                patch(
                    "ml.infra.gpu_smoke._log_and_verify", return_value="run-id"
                ) as log,
                contextlib.redirect_stdout(io.StringIO()) as output,
            ):
                args = ["--snapshot", "not-read", "--device", "cpu"]
                if target:
                    args.extend(["--compute-target", target])
                self.assertEqual(main(args), 0)
            params = log.call_args.args[1]
            printed = json.loads(output.getvalue())
            for key, value in {
                "git_commit": "abc123",
                "torch_version": str(torch.__version__),
                "cuda_version": str(torch.version.cuda),
                "compute_target": target or "local",
            }.items():
                self.assertEqual(params[key], value)
                self.assertEqual(printed[key], value)
            self.assertEqual(printed["run_id"], "run-id")

    def test_git_commit_fallback(self):
        for failure in (
            FileNotFoundError(),
            subprocess.CalledProcessError(1, "git"),
            subprocess.TimeoutExpired("git", 5),
        ):
            with patch("ml.infra.gpu_smoke.subprocess.run", side_effect=failure):
                self.assertEqual(_git_commit(), "unknown")
        with patch("ml.infra.gpu_smoke.subprocess.run") as process:
            process.return_value.stdout = "abc123\n"
            self.assertEqual(_git_commit(), "abc123")

    def _mock_mlflow(self, metrics=None, location="mlflow-artifacts:/1"):
        mlflow = MagicMock()
        client = mlflow.MlflowClient.return_value
        client.get_experiment_by_name.return_value = SimpleNamespace(
            artifact_location=location
        )
        mlflow.start_run.return_value.__enter__.return_value.info = SimpleNamespace(
            run_id="run-id", artifact_uri="mlflow-artifacts:/1/run-id/artifacts"
        )
        client.get_run.return_value = SimpleNamespace(
            info=SimpleNamespace(status="FINISHED"),
            data=SimpleNamespace(params={"example": "value"}, metrics=metrics or {}),
        )
        payloads = {}
        mlflow.log_dict.side_effect = lambda payload, name: payloads.update(
            {name: payload}
        )

        def download(run_id, name, directory):
            path = Path(directory) / name
            path.write_text(json.dumps(payloads[name]), encoding="utf-8")
            return str(path)

        client.download_artifacts.side_effect = download
        return mlflow, client

    def test_log_readback_uses_isclose_and_restores_environment(self):
        mlflow, client = self._mock_mlflow({"large": 1e6 + 1e-7, "small": 1e-13})
        inherited = {"MLFLOW_RUN_ID": "old", "MLFLOW_EXPERIMENT_NAME": "old"}

        def check_environment():
            self.assertNotIn("MLFLOW_RUN_ID", os.environ)
            self.assertNotIn("MLFLOW_EXPERIMENT_NAME", os.environ)
            self.assertEqual(os.environ["DO_NOT_TRACK"], "true")
            self.assertIn("127.0.0.1", os.environ["NO_PROXY"])
            return mlflow.start_run.return_value

        mlflow.start_run.side_effect = check_environment
        with (
            patch.dict("sys.modules", {"mlflow": mlflow}),
            patch.dict(os.environ, inherited, clear=True),
        ):
            self.assertEqual(
                _log_and_verify(
                    "http://127.0.0.1:5000",
                    {"example": "value"},
                    {"large": 1e6, "small": 0.0},
                    {},
                ),
                "run-id",
            )
            self.assertEqual(dict(os.environ), inherited)
        client.get_experiment_by_name.assert_called_with(EXPERIMENT)
        self.assertEqual(client.download_artifacts.call_count, 2)

    def test_readback_rejects_changed_missing_and_nonfinite_metrics(self):
        for metrics in (
            {"mse": 1.01},
            {},
            {"mse": float("nan")},
            {"mse": float("inf")},
        ):
            mlflow, _ = self._mock_mlflow(metrics)
            with (
                self.subTest(metrics=metrics),
                patch.dict("sys.modules", {"mlflow": mlflow}),
                self.assertRaisesRegex(RuntimeError, "run verification failed"),
            ):
                _log_and_verify(
                    "http://127.0.0.1:5000", {"example": "value"}, {"mse": 1.0}, {}
                )

    def test_unsafe_experiment_is_rejected_before_starting_a_run(self):
        mlflow, _ = self._mock_mlflow(location="file:///unsafe")
        with (
            patch.dict("sys.modules", {"mlflow": mlflow}),
            patch.dict(os.environ, {"MLFLOW_RUN_ID": "old"}, clear=True),
        ):
            with self.assertRaisesRegex(ValueError, "server-proxied"):
                _log_and_verify("http://127.0.0.1:5000", {}, {}, {})
            self.assertEqual(dict(os.environ), {"MLFLOW_RUN_ID": "old"})
        mlflow.start_run.assert_not_called()
        mlflow.set_experiment.assert_not_called()

    def test_new_experiment_is_checked_before_starting_a_run(self):
        mlflow, client = self._mock_mlflow()
        client.get_experiment_by_name.side_effect = [
            None,
            SimpleNamespace(artifact_location="file:///unsafe"),
        ]
        with (
            patch.dict("sys.modules", {"mlflow": mlflow}),
            self.assertRaisesRegex(ValueError, "server-proxied"),
        ):
            _log_and_verify("http://127.0.0.1:5000", {}, {}, {})
        mlflow.set_experiment.assert_called_once_with(EXPERIMENT)
        mlflow.start_run.assert_not_called()
