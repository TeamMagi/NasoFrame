"""Start the development MLflow server with persistent, loopback-only storage."""

import argparse
import os
import subprocess
import sys
from pathlib import Path


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state-dir", type=Path, default=Path("data/gor3/tracking"))
    parser.add_argument("--port", type=int, default=5000)
    parser.add_argument("--auth", action="store_true", help="enable MLflow basic-auth")
    args = parser.parse_args(argv)
    if not 1 <= args.port <= 65535:
        parser.error("--port must be between 1 and 65535")

    state_dir = args.state_dir.resolve()
    state_dir.mkdir(parents=True, exist_ok=True)
    if os.name == "posix":
        state_dir.chmod(0o700)
    artifacts = state_dir / "artifacts"
    artifacts.mkdir(parents=True, exist_ok=True)

    # Resolve the SQLite URL from cwd so drive letters, spaces and URI punctuation
    # in the parent directory are never interpreted by SQLAlchemy.
    result = subprocess.run(
        [
            sys.executable,
            "-m",
            "mlflow",
            "server",
            "--backend-store-uri",
            "sqlite:///tracking.db",
            "--registry-store-uri",
            "sqlite:///tracking.db",
            "--serve-artifacts",
            "--artifacts-destination",
            artifacts.as_uri(),
            "--host",
            "127.0.0.1",
            "--allowed-hosts",
            f"127.0.0.1,localhost,127.0.0.1:{args.port},localhost:{args.port}",
            "--port",
            str(args.port),
            "--workers",
            "1",
            *(["--app-name", "basic-auth"] if args.auth else []),
        ],
        cwd=state_dir,
        env={
            **{
                key: value
                for key, value in os.environ.items()
                if not key.upper().startswith("MLFLOW_")
            },
            "MLFLOW_DISABLE_TELEMETRY": "true",
            "DO_NOT_TRACK": "true",
        },
        check=False,
    )
    return result.returncode


if __name__ == "__main__":
    raise SystemExit(main())
