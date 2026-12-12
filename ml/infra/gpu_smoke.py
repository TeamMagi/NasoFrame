"""Train on a verified synthetic snapshot and verify its MLflow run over HTTP."""

import argparse
import json
import math
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

import torch
from torch import nn

from ml.infra.dataset import load_smoke_snapshot
from ml.infra.mlflow_session import (
    guard_artifact,
    isolated_mlflow_env,
    require_proxied_artifacts,
    validate_tracking_uri,
)

STEPS = 80
LEARNING_RATE = 0.1
EXPERIMENT = "nasoframe-gor3-smoke"


def _tensors(rows: list[dict], split: str, device: torch.device):
    examples = [row for row in rows if row["split"] == split]
    if len(examples) < 4:
        raise ValueError(
            f"{split} split requires at least 4 examples; got {len(examples)}"
        )
    features = torch.tensor([row["features"] for row in examples], device=device)
    targets = torch.tensor([[row["target"]] for row in examples], device=device)
    return features, targets


def _train(rows: list[dict], device: torch.device) -> tuple[str, dict[str, float]]:
    train_x, train_y = _tensors(rows, "train", device)
    validation_x, validation_y = _tensors(rows, "validation", device)
    model = nn.Linear(train_x.shape[1], 1, device=device)
    mse = nn.MSELoss()
    optimizer = torch.optim.SGD(model.parameters(), lr=LEARNING_RATE)

    with torch.no_grad():
        model.weight.zero_()
        model.bias.zero_()
        before = mse(model(validation_x), validation_y).item()

    for _ in range(STEPS):
        optimizer.zero_grad(set_to_none=True)
        mse(model(train_x), train_y).backward()
        optimizer.step()

    with torch.no_grad():
        after = mse(model(validation_x), validation_y).item()
    if not (math.isfinite(before) and math.isfinite(after) and after < before):
        raise RuntimeError("validation MSE did not improve")
    return str(model.weight.device), {
        "validation_mse_before": before,
        "validation_mse_after": after,
    }


def _log_and_verify(
    tracking_uri: str, params: dict[str, str], metrics: dict[str, float], manifest: dict
) -> str:
    validate_tracking_uri(tracking_uri)
    with isolated_mlflow_env():
        return _log_in_session(tracking_uri, params, metrics, manifest)


def _log_in_session(
    tracking_uri: str, params: dict[str, str], metrics: dict[str, float], manifest: dict
) -> str:
    import mlflow
    from mlflow import MlflowClient

    mlflow.set_tracking_uri(tracking_uri)
    client = MlflowClient(tracking_uri=tracking_uri)
    require_proxied_artifacts(client, EXPERIMENT)
    mlflow.set_experiment(EXPERIMENT)
    require_proxied_artifacts(client, EXPERIMENT)
    report = {**params, **metrics}
    artifacts = {"manifest.json": manifest, "smoke-result.json": report}
    with mlflow.start_run() as run:
        run_id = run.info.run_id
        if not run.info.artifact_uri.startswith("mlflow-artifacts:/"):
            raise RuntimeError("the experiment requires server-proxied artifacts")
        mlflow.log_params(params)
        mlflow.log_metrics(metrics)
        for name, payload in artifacts.items():
            guard_artifact(name)
            mlflow.log_dict(payload, name)

    readback = client.get_run(run_id)
    if (
        readback.info.status != "FINISHED"
        or any(readback.data.params.get(key) != value for key, value in params.items())
        or any(
            key not in readback.data.metrics
            or not math.isclose(
                readback.data.metrics[key], value, rel_tol=1e-12, abs_tol=1e-12
            )
            for key, value in metrics.items()
        )
    ):
        raise RuntimeError("MLflow run verification failed")
    with TemporaryDirectory() as directory:
        for name, expected in artifacts.items():
            path = Path(client.download_artifacts(run_id, name, directory))
            if json.loads(path.read_text(encoding="utf-8")) != expected:
                raise RuntimeError(f"MLflow artifact verification failed: {name}")
    return run_id


def _git_commit() -> str:
    try:
        result = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=Path(__file__).resolve().parents[2],
            capture_output=True,
            text=True,
            check=True,
            timeout=5,
        )
    except (OSError, subprocess.SubprocessError):
        return "unknown"
    return result.stdout.strip() or "unknown"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--snapshot", type=Path, required=True)
    parser.add_argument(
        "--tracking-uri", type=validate_tracking_uri, default="http://127.0.0.1:5000"
    )
    parser.add_argument("--device", choices=("cuda", "cpu"), default="cuda")
    parser.add_argument("--compute-target", default="local")
    args = parser.parse_args(argv)

    if args.device == "cuda" and not torch.cuda.is_available():
        parser.error("CUDA was requested but is unavailable")

    manifest, rows = load_smoke_snapshot(args.snapshot)
    actual_device, metrics = _train(rows, torch.device(args.device))
    params = {
        "dataset_version": manifest["version"],
        "requested_device": args.device,
        "actual_device": actual_device,
        "steps": str(STEPS),
        "learning_rate": str(LEARNING_RATE),
        "git_commit": _git_commit(),
        "torch_version": str(torch.__version__),
        "cuda_version": str(torch.version.cuda),
        "compute_target": args.compute_target,
    }
    if args.device == "cuda":
        if not actual_device.startswith("cuda:"):
            raise RuntimeError("training did not run on CUDA")
        params["gpu_name"] = torch.cuda.get_device_name(torch.device(actual_device))

    run_id = _log_and_verify(args.tracking_uri, params, metrics, manifest)
    print(json.dumps({"run_id": run_id, **params, **metrics}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
