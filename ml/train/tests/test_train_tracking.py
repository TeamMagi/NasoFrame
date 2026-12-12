import importlib
import json
import os
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import MagicMock, call, patch

from ml.infra.mlflow_session import guard_artifact
from ml.train.tracking import log_model_run


class TrackingTests(unittest.TestCase):
    def setUp(self):
        self.mlflow = MagicMock()
        self.client = self.mlflow.MlflowClient.return_value
        self.client.get_experiment_by_name.return_value = SimpleNamespace(
            artifact_location="mlflow-artifacts:/1"
        )
        self.mlflow.get_tracking_uri.return_value = "http://127.0.0.1:9999"
        self.mlflow.start_run.return_value.__enter__.return_value.info = (
            SimpleNamespace(
                run_id="synthetic-run", artifact_uri="mlflow-artifacts:/1/run/artifacts"
            )
        )
        self.addCleanup(patch.stopall)
        patch.dict(sys.modules, {"mlflow": self.mlflow}).start()
        patch.dict(os.environ, {}, clear=True).start()

    def log(self, artifacts=None, uri="http://127.0.0.1:5000"):
        return log_model_run(
            uri,
            "synthetic-experiment",
            {"seed": 42},
            {"loss": 0.25},
            artifacts if artifacts is not None else {},
        )

    def test_import_does_not_require_mlflow(self):
        with patch.dict(sys.modules, {"mlflow": None}):
            importlib.reload(sys.modules["ml.train.tracking"])

    def test_disallowed_uri_is_rejected_before_mlflow_calls(self):
        for uri in (
            "https://external.example",
            "file:///tmp/mlruns",
            "http://127.0.0.1/path",
            "http://user:secret@127.0.0.1",
            "http://127.0.0.1?token=secret",
        ):
            with (
                self.subTest(uri=uri),
                self.assertRaisesRegex(ValueError, "tracking URI"),
            ):
                self.log(uri=uri)
        self.assertEqual(self.mlflow.mock_calls, [])

    def test_guard_rejects_jpg_and_is_used_for_each_artifact(self):
        with self.assertRaisesRegex(ValueError, "raw image"):
            guard_artifact("x.jpg")
        with patch("ml.train.tracking.guard_artifact", wraps=guard_artifact) as guard:
            with self.assertRaisesRegex(ValueError, "raw image"):
                self.log({"metrics.json": {"loss": 0.25}, "x.jpg": "forbidden"})
            self.assertEqual(
                guard.call_args_list, [call("metrics.json"), call("x.jpg")]
            )
        self.assertEqual(self.mlflow.mock_calls, [])

    def test_only_allowlisted_json_and_markdown_contents_are_uploaded(self):
        artifacts = {
            "metrics.json": {"loss": 0.25},
            "manifest.json": '{"source": "synthetic"}',
            "io_schema.json": {"rgb": "float32"},
            "preprocess.json": {"range": [0, 1]},
            "MODEL_CARD.md": "# Model\nyalnız sentetik; veri sürümü abc",
        }
        with patch("ml.train.tracking.guard_artifact", wraps=guard_artifact) as guard:
            self.assertEqual(self.log(artifacts), "synthetic-run")
        self.assertEqual(
            {entry.args[0] for entry in guard.call_args_list}, set(artifacts)
        )
        uploaded = {
            entry.args[1]: entry.args[0]
            for entry in self.mlflow.log_text.call_args_list
        }
        self.assertEqual(set(uploaded), set(artifacts))
        self.assertEqual(uploaded["MODEL_CARD.md"], artifacts["MODEL_CARD.md"])
        for name in set(artifacts) - {"MODEL_CARD.md"}:
            expected = artifacts[name]
            if isinstance(expected, str):
                expected = json.loads(expected)
            self.assertEqual(json.loads(uploaded[name]), expected)
        self.mlflow.log_params.assert_called_once_with({"seed": 42})
        self.mlflow.log_metrics.assert_called_once_with({"loss": 0.25})
        self.mlflow.log_artifact.assert_not_called()
        self.mlflow.log_artifacts.assert_not_called()
        self.mlflow.log_image.assert_not_called()
        self.client.get_experiment_by_name.assert_has_calls(
            [call("synthetic-experiment"), call("synthetic-experiment")]
        )

    def test_nonallowlisted_and_traversal_names_are_rejected_before_logging(self):
        for name in (
            "model.onnx",
            "weights.pt",
            "report.json",
            "report.md",
            "../metrics.json",
            "nested/metrics.json",
            "nested\\metrics.json",
            "METRICS.JSON",
        ):
            with (
                self.subTest(name=name),
                self.assertRaisesRegex(ValueError, "allowlisted"),
            ):
                self.log({name: {}})
        self.assertEqual(self.mlflow.mock_calls, [])

    def test_invalid_artifact_content_is_rejected_before_logging(self):
        for artifacts in (
            {"metrics.json": "not JSON"},
            {"metrics.json": [1, 2]},
            {"metrics.json": '{"bad": NaN}'},
            {"MODEL_CARD.md": {}},
            {"metrics.json": "[]"},
            {"manifest.json": {"nan": float("nan")}},
        ):
            with self.subTest(artifacts=artifacts), self.assertRaises(ValueError):
                self.log(artifacts)
        self.assertEqual(self.mlflow.mock_calls, [])

    def test_direct_artifact_storage_is_rejected_before_starting_run(self):
        self.client.get_experiment_by_name.return_value.artifact_location = (
            "file:///unsafe"
        )
        with self.assertRaisesRegex(ValueError, "server-proxied"):
            self.log()
        self.mlflow.set_experiment.assert_not_called()
        self.mlflow.start_run.assert_not_called()

    def test_new_experiment_storage_is_checked_before_starting_run(self):
        self.client.get_experiment_by_name.side_effect = [
            None,
            SimpleNamespace(artifact_location="s3://unsafe"),
        ]
        with self.assertRaisesRegex(ValueError, "server-proxied"):
            self.log()
        self.mlflow.set_experiment.assert_called_once_with("synthetic-experiment")
        self.mlflow.start_run.assert_not_called()

    def test_run_storage_is_checked_before_any_payload_is_logged(self):
        self.mlflow.start_run.return_value.__enter__.return_value.info.artifact_uri = (
            "file:///unsafe"
        )
        with self.assertRaisesRegex(ValueError, "server-proxied"):
            self.log({"metrics.json": {}})
        self.mlflow.log_params.assert_not_called()
        self.mlflow.log_metrics.assert_not_called()
        self.mlflow.log_text.assert_not_called()

    def test_environment_and_tracking_uri_restored_on_success_and_failure(self):
        original = {
            "MLFLOW_RUN_ID": "inherited",
            "MLFLOW_EXPERIMENT_ID": "42",
            "MLFLOW_EXPERIMENT_NAME": "inherited-experiment",
            "DO_NOT_TRACK": "old",
            "NO_PROXY": "localhost",
            "no_proxy": "localhost",
        }

        def start():
            self.assertNotIn("MLFLOW_RUN_ID", os.environ)
            self.assertNotIn("MLFLOW_EXPERIMENT_ID", os.environ)
            self.assertNotIn("MLFLOW_EXPERIMENT_NAME", os.environ)
            self.assertEqual(os.environ["DO_NOT_TRACK"], "true")
            self.assertIn("127.0.0.1", os.environ["NO_PROXY"])
            return self.mlflow.start_run.return_value

        self.mlflow.start_run.side_effect = start
        for failure in (False, True):
            with (
                self.subTest(failure=failure),
                patch.dict(os.environ, original, clear=True),
            ):
                # Windows normalizes environment variable names to uppercase.
                environment_before = dict(os.environ)
                self.mlflow.log_text.side_effect = (
                    RuntimeError("upload failed") if failure else None
                )
                if failure:
                    with self.assertRaisesRegex(RuntimeError, "upload failed"):
                        self.log({"MODEL_CARD.md": "sentetik"})
                else:
                    self.log({"MODEL_CARD.md": "sentetik"})
                self.assertEqual(dict(os.environ), environment_before)
                self.assertEqual(
                    self.mlflow.set_tracking_uri.call_args,
                    call("http://127.0.0.1:9999"),
                )


if __name__ == "__main__":
    unittest.main()
