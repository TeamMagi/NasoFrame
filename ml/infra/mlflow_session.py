"""Shared privacy and environment boundaries for self-hosted MLflow sessions."""

import os
from collections.abc import Iterable, Iterator
from contextlib import contextmanager
from pathlib import Path
from urllib.parse import urlsplit

DEFAULT_ALLOWED_HOSTS = ("127.0.0.1",)
FORBIDDEN_ARTIFACT_SUFFIXES = {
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
}


def _allowed_hosts(allowed_hosts: Iterable[str]) -> tuple[str, ...]:
    configured = os.environ.get("NASOFRAME_MLFLOW_ALLOWED_HOSTS", "").split(",")
    return tuple(
        dict.fromkeys(
            host.strip().lower()
            for host in (*allowed_hosts, *configured)
            if host.strip()
        )
    )


def validate_tracking_uri(
    uri: str, allowed_hosts: Iterable[str] = DEFAULT_ALLOWED_HOSTS
) -> str:
    """Accept only HTTP(S) server roots on explicitly permitted hosts.

    NASOFRAME_MLFLOW_ALLOWED_HOSTS adds comma-separated hosts to the allowlist.
    Credentials, queries and fragments are never accepted in tracking URLs.
    """
    try:
        parsed = urlsplit(uri)
        port = parsed.port  # Raises ValueError for nonnumeric/out-of-range ports.
        valid = (
            parsed.scheme in {"http", "https"}
            and parsed.hostname in _allowed_hosts(allowed_hosts)
            and parsed.path in {"", "/"}
            and parsed.username is None
            and parsed.password is None
            and not parsed.query
            and not parsed.fragment
            and not parsed.netloc.endswith(":")
            and (port is None or 1 <= port <= 65535)
            and not any(character.isspace() for character in uri)
        )
    except ValueError:
        valid = False
    if not valid:
        raise ValueError("tracking URI must be an HTTP(S) root URL on an allowed host")
    return uri


@contextmanager
def isolated_mlflow_env(
    allowed_hosts: Iterable[str] = DEFAULT_ALLOWED_HOSTS,
) -> Iterator[None]:
    """Temporarily detach inherited run selection and bypass proxies for hosts."""
    removed = ("MLFLOW_RUN_ID", "MLFLOW_EXPERIMENT_ID", "MLFLOW_EXPERIMENT_NAME")
    settings = {
        "MLFLOW_DISABLE_TELEMETRY": "true",
        "DO_NOT_TRACK": "true",
        "MLFLOW_DISABLE_AGENT_HINT": "true",
        # Decorated MLflow run links exceed Windows legacy stdout encodings.
        "MLFLOW_SUPPRESS_PRINTING_URL_TO_STDOUT": "true",
    }
    hosts = _allowed_hosts(allowed_hosts)
    for key in ("NO_PROXY", "no_proxy"):
        entries = [
            entry.strip()
            for entry in os.environ.get(key, "").split(",")
            if entry.strip()
        ]
        settings[key] = ",".join(dict.fromkeys([*entries, *hosts]))
    previous = {key: os.environ.get(key) for key in (*removed, *settings)}
    try:
        for key in removed:
            os.environ.pop(key, None)
        os.environ.update(settings)
        yield
    finally:
        for key, value in previous.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value


def guard_artifact(
    path: str | os.PathLike[str], *, allow_synthetic_images: bool = False
) -> None:
    """Reject image artifacts unless the caller explicitly attests synthetic data."""
    if (
        Path(path).suffix.lower() in FORBIDDEN_ARTIFACT_SUFFIXES
        and not allow_synthetic_images
    ):
        raise ValueError("raw image artifacts must not be uploaded to MLflow")


def require_proxied_artifacts(client, experiment_name: str) -> None:
    """Reject existing experiments with direct artifact storage before a run opens."""
    experiment = client.get_experiment_by_name(experiment_name)
    if experiment is not None and not experiment.artifact_location.startswith(
        "mlflow-artifacts:/"
    ):
        raise ValueError("the experiment requires server-proxied artifacts")
