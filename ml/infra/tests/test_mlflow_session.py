import os
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

from ml.infra.mlflow_session import (
    FORBIDDEN_ARTIFACT_SUFFIXES,
    guard_artifact,
    isolated_mlflow_env,
    require_proxied_artifacts,
    validate_tracking_uri,
)


class MlflowSessionTests(unittest.TestCase):
    def test_uri_validation(self):
        with patch.dict(os.environ, {}, clear=True):
            for uri in ("http://127.0.0.1:5000", "https://127.0.0.1/"):
                with self.subTest(uri=uri):
                    self.assertEqual(validate_tracking_uri(uri), uri)
            for uri in (
                "http://127.0.0.1:99999",
                "http://127.0.0.1:abc",
                "http://127.0.0.1:0",
                "http://127.0.0.1:",
                "http://127.0.0.1/yanlis",
                "http://untrusted.example",
                "http://localhost:5000",
                "http://[::1]:5000",
                "file:///127.0.0.1",
                "ftp://127.0.0.1",
                "http://user:password@127.0.0.1",
                "http://127.0.0.1?x=1",
                "http://127.0.0.1#fragment",
                "http://[127.0.0.1",
                "http://127.0.0.1\n",
            ):
                with self.subTest(uri=uri), self.assertRaises(ValueError):
                    validate_tracking_uri(uri)

    def test_explicit_and_environment_hosts(self):
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(
                validate_tracking_uri(
                    "https://tracking.internal", ("tracking.internal",)
                ),
                "https://tracking.internal",
            )
        with patch.dict(
            os.environ,
            {"NASOFRAME_MLFLOW_ALLOWED_HOSTS": " tracking.internal,localhost,::1 "},
            clear=True,
        ):
            for uri in (
                "https://tracking.internal",
                "http://localhost",
                "http://[::1]",
            ):
                self.assertEqual(validate_tracking_uri(uri), uri)

    def test_environment_isolation_restores_values_even_after_failure(self):
        original = {
            "MLFLOW_RUN_ID": "inherited-run",
            "MLFLOW_EXPERIMENT_ID": "123",
            "MLFLOW_EXPERIMENT_NAME": "inherited-experiment",
            "MLFLOW_DISABLE_TELEMETRY": "false",
            "DO_NOT_TRACK": "false",
            "NO_PROXY": "existing.internal,127.0.0.1",
            "no_proxy": "lower.internal",
            "NASOFRAME_MLFLOW_ALLOWED_HOSTS": "tracking.internal",
            "UNRELATED": "preserved",
        }
        with patch.dict(os.environ, original, clear=True):
            # Windows shares uppercase/lowercase proxy keys; POSIX keeps both.
            previous = dict(os.environ)
            previous_proxies = {
                key: os.environ[key].split(",") for key in ("NO_PROXY", "no_proxy")
            }
            with (
                self.assertRaisesRegex(RuntimeError, "test failure"),
                isolated_mlflow_env(("127.0.0.1", "explicit.internal")),
            ):
                for key in (
                    "MLFLOW_RUN_ID",
                    "MLFLOW_EXPERIMENT_ID",
                    "MLFLOW_EXPERIMENT_NAME",
                ):
                    self.assertNotIn(key, os.environ)
                self.assertEqual(os.environ["MLFLOW_DISABLE_TELEMETRY"], "true")
                self.assertEqual(os.environ["DO_NOT_TRACK"], "true")
                for key in ("NO_PROXY", "no_proxy"):
                    hosts = os.environ[key].split(",")
                    for host in ("127.0.0.1", "tracking.internal", "explicit.internal"):
                        self.assertIn(host, hosts)
                    for host in previous_proxies[key]:
                        self.assertIn(host, hosts)
                    self.assertEqual(hosts.count("127.0.0.1"), 1)
                raise RuntimeError("test failure")
            self.assertEqual(dict(os.environ), previous)

    def test_environment_restores_absent_keys_and_nested_sessions(self):
        with patch.dict(os.environ, {}, clear=True):
            with isolated_mlflow_env():
                outer = dict(os.environ)
                with isolated_mlflow_env():
                    self.assertEqual(dict(os.environ), outer)
                self.assertEqual(dict(os.environ), outer)
            self.assertEqual(dict(os.environ), {})

    def test_artifact_guard(self):
        self.assertEqual(
            FORBIDDEN_ARTIFACT_SUFFIXES,
            {
                ".jpg",
                ".jpeg",
                ".png",
                ".bmp",
                ".webp",
                ".heic",
                ".tif",
                ".tiff",
                ".exr",
                ".hdr",
            },
        )
        for suffix in FORBIDDEN_ARTIFACT_SUFFIXES:
            with self.subTest(suffix=suffix), self.assertRaises(ValueError):
                guard_artifact("face" + suffix.upper())
            guard_artifact("synthetic" + suffix, allow_synthetic_images=True)
        guard_artifact("manifest.json")

    def test_proxied_artifact_requirement(self):
        client = Mock()
        for location in ("file:///tmp/artifacts", "s3://external", "https://external"):
            client.get_experiment_by_name.return_value = SimpleNamespace(
                artifact_location=location
            )
            with self.subTest(location=location), self.assertRaises(ValueError):
                require_proxied_artifacts(client, "experiment")
        client.get_experiment_by_name.return_value = None
        require_proxied_artifacts(client, "new-experiment")
        client.get_experiment_by_name.return_value = SimpleNamespace(
            artifact_location="mlflow-artifacts:/123"
        )
        require_proxied_artifacts(client, "experiment")
        client.get_experiment_by_name.assert_called_with("experiment")
