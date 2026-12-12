"""Publish and verify content-addressed datasets and synthetic GOR-3 fixtures."""

import argparse
import json
import os
import stat
from collections.abc import Mapping, Sequence
from contextlib import contextmanager
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path, PureWindowsPath
from tempfile import TemporaryDirectory
from typing import Literal

_GENERATOR = "nasoframe.gor3.synthetic-regression.v1"
_MANIFEST = "manifest.json"
_SAMPLES = "samples.json"
_SAMPLE_INDEX = "samples.jsonl"
_MAX_MANIFEST_BYTES = 64 * 1024
_MAX_SAMPLE_LINE_BYTES = 1024 * 1024
_SPLITS = ("train", "validation", "test", "reference")


@dataclass(frozen=True)
class SampleRecord:
    """Input provenance; files use portable, source-relative POSIX paths."""

    sample_id: str
    split: Literal["train", "validation", "test", "reference"]
    files: tuple[str, ...]
    source: str
    consent_ref: str | None = None
    person_id: str | None = None


@dataclass(frozen=True)
class SnapshotInfo:
    """Verified manifest and canonical sample records (including file digests)."""

    snapshot: Path
    manifest: dict
    samples: tuple[dict, ...]

    @property
    def version(self) -> str:
        return self.manifest["version"]


def _json_bytes(value: object) -> bytes:
    return (
        json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n"
    ).encode("utf-8")


def _build(seed: int, samples: int) -> tuple[dict, list[dict], bytes]:
    if (
        isinstance(seed, bool)
        or not isinstance(seed, int)
        or not -(2**63) <= seed < 2**63
    ):
        raise ValueError("seed must be a signed 64-bit integer")
    if (
        isinstance(samples, bool)
        or not isinstance(samples, int)
        or not 20 <= samples <= 10_000
    ):
        raise ValueError("sample count must be an integer from 20 to 10000")

    rows = []
    split_counts = {"train": 0, "validation": 0}
    for index in range(samples):
        digest = sha256(f"{seed}:{index}".encode("ascii")).digest()
        first = int.from_bytes(digest[:2], "big") / 32768 - 1
        second = int.from_bytes(digest[2:4], "big") / 32768 - 1
        # Powers of two keep all generated values exact in binary floating point.
        noise = (digest[4] - 128) / 4096
        split = "validation" if index % 5 == 0 else "train"
        split_counts[split] += 1
        rows.append(
            {
                "sample_id": f"synthetic-{index:05d}",
                "split": split,
                "features": [first, second],
                "target": 1.5 * first - 0.75 * second + 0.25 + noise,
                "source": _GENERATOR,
                "consent_ref": None,
            }
        )

    payload = _json_bytes(rows)
    manifest = {
        "schema_version": 1,
        "generator": _GENERATOR,
        "seed": seed,
        "sample_count": samples,
        "splits": split_counts,
        "payload": {"file": _SAMPLES, "sha256": sha256(payload).hexdigest()},
    }
    manifest["version"] = sha256(_json_bytes(manifest)).hexdigest()
    return manifest, rows, payload


def _check_links(path: Path) -> None:
    for entry in (path, *path.parents):
        junction = getattr(entry, "is_junction", lambda: False)
        if entry.is_symlink() or junction():
            raise ValueError("symlinks and junctions are forbidden")
        # Python < 3.12 has no Path.is_junction on Windows.
        if entry.exists() and getattr(entry.lstat(), "st_file_attributes", 0) & 0x400:
            raise ValueError("reparse points are forbidden")


@contextmanager
def _open_regular(path: Path):
    """Check the opened descriptor, not just the name checked before open."""
    descriptor = None
    parent = None
    try:
        _check_links(path)
        flags = (
            os.O_RDONLY
            | getattr(os, "O_NOFOLLOW", 0)
            | getattr(os, "O_NONBLOCK", 0)
            | getattr(os, "O_BINARY", 0)
        )
        if os.open in os.supports_dir_fd and hasattr(os, "O_NOFOLLOW"):
            # Anchor every directory on POSIX so a swapped parent cannot redirect
            # the final open through a symlink between validation and use.
            absolute = Path(os.path.abspath(path))
            directory_flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
            parent = os.open(absolute.anchor, directory_flags)
            for part in absolute.parts[1:-1]:
                child = os.open(part, directory_flags, dir_fd=parent)
                os.close(parent)
                parent = child
            descriptor = os.open(absolute.name, flags, dir_fd=parent)
        else:
            descriptor = os.open(path, flags)
        opened = os.fstat(descriptor)
        if not stat.S_ISREG(opened.st_mode) or (
            getattr(opened, "st_file_attributes", 0) & 0x400
        ):
            raise ValueError("snapshot entries must be regular files")
        with os.fdopen(descriptor, "rb") as handle:
            descriptor = None
            yield handle
    except OSError as error:
        raise ValueError("snapshot entry cannot be read as a regular file") from error
    finally:
        if descriptor is not None:
            os.close(descriptor)
        if parent is not None:
            os.close(parent)


def _read_regular(path: Path, limit: int) -> bytes:
    with _open_regular(path) as handle:
        data = handle.read(limit + 1)
    if len(data) > limit:
        raise ValueError("snapshot entry exceeds its size limit")
    return data


def _mkdir_private(path: Path) -> None:
    _check_links(path)
    if not path.exists():
        _mkdir_private(path.parent)
        path.mkdir(mode=0o700 if os.name == "posix" else 0o777, exist_ok=True)
    if not path.is_dir():
        raise ValueError("snapshot storage must be a directory")


def _write_private(path: Path, payload: bytes) -> None:
    with _open_output(path) as handle:
        handle.write(payload)


def _open_output(path: Path):
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
    mode = 0o600 if os.name == "posix" else 0o666
    return os.fdopen(os.open(path, flags, mode), "wb")


def load_smoke_snapshot(snapshot: Path) -> tuple[dict, list[dict]]:
    """Verify the exact generator output and return regenerated metadata and samples."""
    _check_links(snapshot)
    if not snapshot.is_dir():
        raise ValueError("snapshot must be a version directory")
    if {entry.name for entry in snapshot.iterdir()} != {_MANIFEST, _SAMPLES}:
        raise ValueError(
            "snapshot must contain only the manifest and synthetic samples"
        )

    stored_manifest = _read_regular(snapshot / _MANIFEST, _MAX_MANIFEST_BYTES)
    try:
        parameters = json.loads(stored_manifest)
        seed, samples = parameters["seed"], parameters["sample_count"]
    except (UnicodeDecodeError, json.JSONDecodeError, KeyError, TypeError) as error:
        raise ValueError(
            "snapshot manifest must contain valid generator parameters"
        ) from error

    manifest, rows, payload = _build(seed, samples)
    if Path(os.path.abspath(snapshot)).name != manifest[
        "version"
    ] or stored_manifest != _json_bytes(manifest):
        raise ValueError(
            "snapshot version or manifest does not match the generator output"
        )
    # Check exact bytes in addition to the manifest digest. An arbitrary dataset
    # remains invalid even if its manifest and checksum were both rewritten.
    if _read_regular(snapshot / _SAMPLES, len(payload)) != payload:
        raise ValueError("snapshot samples do not match the generator output")
    return manifest, rows


def _verify_existing(directory: Path, expected_manifest: dict) -> None:
    actual, _ = load_smoke_snapshot(directory)
    if actual != expected_manifest:
        raise ValueError("dataset version collision")


def generate_snapshot(store: Path, *, seed: int = 42, samples: int = 128) -> Path:
    """Publish a complete snapshot and reuse it across identical executions."""
    manifest, _, payload = _build(seed, samples)
    destination = store / manifest["version"]
    _mkdir_private(store)
    if destination.exists() or destination.is_symlink():
        _verify_existing(destination, manifest)
        return destination

    with TemporaryDirectory(prefix=".snapshot-", dir=store) as staging:
        temporary = Path(staging) / destination.name
        _mkdir_private(temporary)
        _write_private(temporary / _SAMPLES, payload)
        _write_private(temporary / _MANIFEST, _json_bytes(manifest))
        try:
            temporary.rename(destination)
        except OSError:
            if not (destination.exists() or destination.is_symlink()):
                raise
            _verify_existing(destination, manifest)
    return destination


def _text(value: object) -> bool:
    return isinstance(value, str) and bool(value.strip())


def _relative_file(value: str) -> str:
    if (
        not _text(value)
        or "\\" in value
        or ":" in value
        or "\x00" in value
        or Path(value).is_absolute()
        or PureWindowsPath(value).drive
        or any(
            part in {"", ".", ".."} or part.endswith((" ", "."))
            for part in value.split("/")
        )
    ):
        raise ValueError("files must be portable relative paths within the root")
    return value


def _record_rows(records: Sequence[SampleRecord]) -> list[dict]:
    rows = []
    ids = set()
    people = {}
    paths = {}
    for record in records:
        if not isinstance(record, SampleRecord):
            raise TypeError("records must contain SampleRecord values")
        if not _text(record.sample_id) or record.sample_id in ids:
            raise ValueError("sample_id must be nonempty and unique")
        ids.add(record.sample_id)
        if record.split not in _SPLITS or not _text(record.source):
            raise ValueError("sample split or source is invalid")
        if record.consent_ref is not None and not _text(record.consent_ref):
            raise ValueError("consent_ref must be a nonempty string or None")
        if record.source != "synthetic" and record.consent_ref is None:
            raise ValueError("non-synthetic samples require consent_ref")
        if record.person_id is not None:
            if not _text(record.person_id):
                raise ValueError("person_id must be a nonempty string or None")
            if people.setdefault(record.person_id, record.split) != record.split:
                raise ValueError("person_id must not occur in different splits")
        if not isinstance(record.files, tuple) or not record.files:
            raise ValueError("each sample requires a nonempty tuple of files")
        files = sorted(_relative_file(path) for path in record.files)
        if len(set(files)) != len(files):
            raise ValueError("a sample must not repeat a file")
        for path in files:
            key = os.path.normcase(path)
            if paths.setdefault(key, path) != path:
                raise ValueError("file paths collide on this filesystem")
        rows.append(
            {
                "sample_id": record.sample_id,
                "split": record.split,
                "source": record.source,
                "consent_ref": record.consent_ref,
                "person_id": record.person_id,
                "files": files,
            }
        )
    return sorted(rows, key=lambda row: row["sample_id"])


def _file_digest(path: Path, destination: Path | None = None) -> dict:
    digest = sha256()
    size = 0
    with _open_regular(path) as source:
        target = None
        try:
            if destination is not None:
                _mkdir_private(destination.parent)
                target = _open_output(destination)
            while chunk := source.read(1024 * 1024):
                digest.update(chunk)
                size += len(chunk)
                if target is not None:
                    target.write(chunk)
        finally:
            if target is not None:
                target.close()
    return {"sha256": digest.hexdigest(), "bytes": size}


def _manifest_bytes(manifest: dict) -> bytes:
    try:
        payload = _json_bytes(manifest)
    except (TypeError, ValueError, UnicodeError) as error:
        raise ValueError("manifest must contain finite JSON values") from error
    if len(payload) > _MAX_MANIFEST_BYTES:
        raise ValueError("manifest exceeds its size limit")
    return payload


def create_snapshot(
    store: Path,
    source_dir: Path,
    records: Sequence[SampleRecord],
    *,
    generator: str,
    extra: Mapping | None = None,
) -> Path:
    """Copy files and atomically publish canonical, consent-linked provenance.

    Record and file ordering do not affect the version. Consent references are
    recorded identifiers; callers remain responsible for verifying permission.
    """
    rows = _record_rows(records)
    if not _text(generator) or (extra is not None and not isinstance(extra, Mapping)):
        raise ValueError("generator must be nonempty and extra must be a mapping")
    manifest = {
        "schema_version": 1,
        "generator": generator,
        "sample_count": len(rows),
        "splits": {
            split: sum(row["split"] == split for row in rows) for split in _SPLITS
        },
        "samples_sha256": "",
        "extra": dict(extra) if extra is not None else None,
    }
    _manifest_bytes(manifest)
    _check_links(source_dir)
    if not source_dir.is_dir():
        raise ValueError("source_dir must be a directory")
    # Validate every input name before creating storage or copying any bytes.
    for row in rows:
        for path in row["files"]:
            _check_links(source_dir / path)
    _mkdir_private(store)
    with TemporaryDirectory(prefix=".snapshot-", dir=store) as staging:
        temporary = Path(staging) / "content"
        _mkdir_private(temporary / "files")
        copied = {}
        index_digest = sha256()
        index_path = temporary / _SAMPLE_INDEX
        _write_private(index_path, b"")
        with index_path.open("ab") as index:
            for row in rows:
                files = []
                for path in row["files"]:
                    if path not in copied:
                        copied[path] = _file_digest(
                            source_dir / path, temporary / "files" / path
                        )
                    files.append({"path": path, **copied[path]})
                line = _json_bytes({**row, "files": files})
                if len(line) > _MAX_SAMPLE_LINE_BYTES:
                    raise ValueError("sample record exceeds its size limit")
                index.write(line)
                index_digest.update(line)
        manifest["samples_sha256"] = index_digest.hexdigest()
        manifest["version"] = sha256(_manifest_bytes(manifest)).hexdigest()
        _write_private(temporary / _MANIFEST, _manifest_bytes(manifest))
        destination = store / manifest["version"]
        if destination.exists() or destination.is_symlink():
            if load_snapshot(destination).manifest != manifest:
                raise ValueError("dataset version collision")
            return destination
        try:
            temporary.rename(destination)
        except OSError:
            if not (destination.exists() or destination.is_symlink()):
                raise
            if load_snapshot(destination).manifest != manifest:
                raise ValueError("dataset version collision")
    return destination


def _load_json(payload: bytes):
    try:
        return json.loads(payload)
    except (UnicodeError, ValueError, RecursionError) as error:
        raise ValueError("snapshot contains invalid JSON") from error


def _check_inventory(snapshot: Path, files: set[str]) -> None:
    expected = {_MANIFEST, _SAMPLE_INDEX, "files"}
    for file in files:
        path = Path("files") / file
        expected.update(
            parent.as_posix() for parent in path.parents if parent != Path(".")
        )
        expected.add(path.as_posix())
    pending = [snapshot]
    while pending:
        directory = pending.pop()
        _check_links(directory)
        for entry in directory.iterdir():
            _check_links(entry)
            if entry.relative_to(snapshot).as_posix() not in expected:
                raise ValueError("snapshot contains untracked entries")
            if entry.is_dir():
                pending.append(entry)


def load_snapshot(snapshot: Path) -> SnapshotInfo:
    """Verify canonical metadata, provenance rules, inventory and all file bytes."""
    try:
        return _load_snapshot(snapshot)
    except (OSError, TypeError, KeyError, RecursionError, UnicodeError) as error:
        raise ValueError("snapshot structure is invalid") from error


def _load_snapshot(snapshot: Path) -> SnapshotInfo:
    _check_links(snapshot)
    if not snapshot.is_dir():
        raise ValueError("snapshot must be a version directory")
    payload = _read_regular(snapshot / _MANIFEST, _MAX_MANIFEST_BYTES)
    manifest = _load_json(payload)
    if not isinstance(manifest, dict) or set(manifest) != {
        "schema_version",
        "generator",
        "sample_count",
        "splits",
        "samples_sha256",
        "extra",
        "version",
    }:
        raise ValueError("snapshot manifest schema is invalid")
    if (
        type(manifest["schema_version"]) is not int
        or manifest["schema_version"] != 1
        or not _text(manifest["generator"])
        or type(manifest["sample_count"]) is not int
        or manifest["sample_count"] < 0
        or not isinstance(manifest["splits"], dict)
        or any(type(count) is not int for count in manifest["splits"].values())
        or (manifest["extra"] is not None and not isinstance(manifest["extra"], dict))
    ):
        raise ValueError("snapshot manifest fields are invalid")
    unsigned = {key: value for key, value in manifest.items() if key != "version"}
    version = sha256(_manifest_bytes(unsigned)).hexdigest()
    if (
        manifest["version"] != version
        or Path(os.path.abspath(snapshot)).name != version
        or payload != _manifest_bytes(manifest)
    ):
        raise ValueError("snapshot version or manifest digest does not match")
    rows = []
    records = []
    index_digest = sha256()
    with _open_regular(snapshot / _SAMPLE_INDEX) as index:
        while line := index.readline(_MAX_SAMPLE_LINE_BYTES + 1):
            if (
                len(line) > _MAX_SAMPLE_LINE_BYTES
                or len(rows) >= manifest["sample_count"]
            ):
                raise ValueError("sample index exceeds its declared limits")
            row = _load_json(line)
            if (
                not isinstance(row, dict)
                or set(row)
                != {
                    "sample_id",
                    "split",
                    "source",
                    "consent_ref",
                    "person_id",
                    "files",
                }
                or not isinstance(row["files"], list)
            ):
                raise ValueError("sample record schema is invalid")
            paths = []
            for file in row["files"]:
                if (
                    not isinstance(file, dict)
                    or set(file) != {"path", "sha256", "bytes"}
                    or type(file["bytes"]) is not int
                    or file["bytes"] < 0
                ):
                    raise ValueError("file record schema is invalid")
                paths.append(_relative_file(file["path"]))
            records.append(
                SampleRecord(
                    row["sample_id"],
                    row["split"],
                    tuple(paths),
                    row["source"],
                    row["consent_ref"],
                    row["person_id"],
                )
            )
            if line != _json_bytes(row):
                raise ValueError("sample records must use canonical JSON lines")
            rows.append(row)
            index_digest.update(line)
    canonical = _record_rows(records)
    if (
        len(rows) != manifest["sample_count"]
        or index_digest.hexdigest() != manifest["samples_sha256"]
        or manifest["splits"]
        != {split: sum(row["split"] == split for row in rows) for split in _SPLITS}
        or canonical
        != [{**row, "files": [file["path"] for file in row["files"]]} for row in rows]
    ):
        raise ValueError("sample index digest, counts or ordering do not match")
    _check_links(snapshot / "files")
    if not (snapshot / "files").is_dir():
        raise ValueError("snapshot files directory is missing")
    verified = {}
    for row in rows:
        for file in row["files"]:
            path = file["path"]
            if path not in verified:
                verified[path] = _file_digest(snapshot / "files" / path)
            if {"path": path, **verified[path]} != file:
                raise ValueError("snapshot file digest or size does not match")
    _check_inventory(snapshot, set(verified))
    return SnapshotInfo(snapshot, manifest, tuple(rows))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--store", type=Path, required=True, help="local snapshot storage directory"
    )
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--samples", type=int, default=128)
    args = parser.parse_args()
    try:
        destination = generate_snapshot(
            args.store, seed=args.seed, samples=args.samples
        )
    except ValueError as error:
        parser.error(str(error))
    except OSError:
        parser.exit(1, "dataset snapshot storage is unavailable\n")
    print(destination)


if __name__ == "__main__":
    main()
