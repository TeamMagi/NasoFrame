"""Small, allowlisted MLflow run logger; MLflow is an optional dependency."""

import json

from ml.infra.mlflow_session import (
    guard_artifact,
    isolated_mlflow_env,
    require_proxied_artifacts,
    validate_tracking_uri,
)

_ALLOWED_ARTIFACTS = frozenset(
    {
        "metrics.json",
        "manifest.json",
        "io_schema.json",
        "preprocess.json",
        "MODEL_CARD.md",
    }
)


def log_model_run(
    tracking_uri: str,
    experiment: str,
    params: dict,
    metrics: dict,
    json_artifacts: dict[str, dict | str],
) -> str:
    """Log only the five permitted JSON/Markdown documents to proxied storage.

    String JSON values are document contents, never local file paths. Validate
    the entire artifact set before contacting MLflow. Inherited environment and
    the fluent tracking URI are restored even when logging fails.
    """
    validate_tracking_uri(tracking_uri)
    documents = {}
    for name, payload in json_artifacts.items():
        guard_artifact(name)
        if name not in _ALLOWED_ARTIFACTS:
            raise ValueError(f"artifact is not allowlisted: {name}")
        if name.endswith(".json"):
            if isinstance(payload, str):
                payload = json.loads(payload)
            if not isinstance(payload, dict):
                raise ValueError("JSON artifacts must contain objects")
            documents[name] = json.dumps(payload, ensure_ascii=False, allow_nan=False)
        elif not isinstance(payload, str):
            raise ValueError("MODEL_CARD.md must contain Markdown text")
        else:
            documents[name] = payload

    with isolated_mlflow_env():
        import mlflow

        previous_uri = mlflow.get_tracking_uri()
        try:
            mlflow.set_tracking_uri(tracking_uri)
            client = mlflow.MlflowClient(tracking_uri=tracking_uri)
            require_proxied_artifacts(client, experiment)
            mlflow.set_experiment(experiment)
            require_proxied_artifacts(client, experiment)
            with mlflow.start_run() as run:
                if not run.info.artifact_uri.startswith("mlflow-artifacts:/"):
                    raise ValueError("the run requires server-proxied artifacts")
                mlflow.log_params(params)
                mlflow.log_metrics(metrics)
                for name, document in documents.items():
                    guard_artifact(name)
                    mlflow.log_text(document, name)
                return run.info.run_id
        finally:
            mlflow.set_tracking_uri(previous_uri)
