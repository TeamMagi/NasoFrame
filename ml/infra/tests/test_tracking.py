import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from ml.infra.tracking import main


class TrackingTests(unittest.TestCase):
    def test_loopback_server_uses_persistent_state_with_spaces(self):
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory).resolve() / "tracking state"
            with patch("ml.infra.tracking.subprocess.run") as process:
                process.return_value.returncode = 0
                self.assertEqual(main(["--state-dir", str(state), "--port", "5100"]), 0)

            command = process.call_args.args[0]
            self.assertEqual(command[1:4], ["-m", "mlflow", "server"])
            self.assertEqual(process.call_args.kwargs["cwd"], state)
            self.assertEqual(
                process.call_args.kwargs["env"]["MLFLOW_DISABLE_TELEMETRY"], "true"
            )
            self.assertIn("sqlite:///tracking.db", command)
            self.assertEqual(
                command[command.index("--backend-store-uri") + 1],
                "sqlite:///tracking.db",
            )
            self.assertEqual(
                command[command.index("--registry-store-uri") + 1],
                "sqlite:///tracking.db",
            )
            self.assertNotIn("--app-name", command)
            self.assertEqual(process.call_args.kwargs["env"]["DO_NOT_TRACK"], "true")
            self.assertIn("--serve-artifacts", command)
            self.assertIn((state / "artifacts").as_uri(), command)
            self.assertEqual(command[command.index("--host") + 1], "127.0.0.1")
            self.assertIn(
                "127.0.0.1:5100", command[command.index("--allowed-hosts") + 1]
            )
            self.assertEqual(command[command.index("--port") + 1], "5100")
            self.assertEqual(command[command.index("--workers") + 1], "1")
            self.assertTrue((state / "artifacts").is_dir())
            if os.name == "posix":
                self.assertEqual(state.stat().st_mode & 0o777, 0o700)

    def test_auth_and_clean_subprocess_environment(self):
        inherited = {
            "MLFLOW_RUN_ID": "old-run",
            "MLFLOW_TRACKING_URI": "https://external",
            "MLFLOW_EXPERIMENT_ID": "42",
            "MLFLOW_EXPERIMENT_NAME": "old",
            "MLFLOW_REGISTRY_URI": "https://external",
            "MLFLOW_FUTURE_SETTING": "value",
            "MLFLOW_DISABLE_TELEMETRY": "false",
            "DO_NOT_TRACK": "false",
            "PATH": "preserved",
        }
        with tempfile.TemporaryDirectory() as directory:
            with (
                patch.dict(os.environ, inherited, clear=True),
                patch("ml.infra.tracking.subprocess.run") as process,
            ):
                process.return_value.returncode = 7
                self.assertEqual(main(["--state-dir", directory, "--auth"]), 7)
                self.assertEqual(dict(os.environ), inherited)
            command = process.call_args.args[0]
            self.assertEqual(command[command.index("--app-name") + 1], "basic-auth")
            self.assertEqual(
                process.call_args.kwargs["env"],
                {
                    "PATH": "preserved",
                    "MLFLOW_DISABLE_TELEMETRY": "true",
                    "DO_NOT_TRACK": "true",
                },
            )
