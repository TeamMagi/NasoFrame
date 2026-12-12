"""Index local, unlabeled JPEGs from one directory per participant."""

import argparse
import hashlib
import json
import sys
from pathlib import Path
from tempfile import NamedTemporaryFile

_CHECKOUT = Path(__file__).resolve().parents[2]
_JPEG_SUFFIXES = {".jpg", ".jpeg"}


def build_manifest(root: Path, *, seed: int = 42) -> dict:
    """Create deterministic train, validation and holdout splits by participant."""
    if not root.is_dir():
        raise ValueError("photo root must be a directory")
    profiles = {}
    hashes = set()
    for photo in sorted(root.rglob("*")):
        if photo.suffix.lower() not in _JPEG_SUFFIXES or not photo.is_file():
            continue
        relative = photo.relative_to(root)
        if len(relative.parts) != 2:
            raise ValueError(
                "JPEGs must be directly inside one directory per participant"
            )
        if (
            photo.is_symlink()
            or photo.parent.is_symlink()
            or photo.resolve() != photo.absolute()
        ):
            raise ValueError(
                "participant photo directories must contain local files only"
            )
        data = photo.read_bytes()
        if not data.startswith(b"\xff\xd8\xff"):
            raise ValueError("an input file has an invalid JPEG signature")
        digest = hashlib.sha256(data).hexdigest()
        if digest in hashes:
            raise ValueError("duplicate photo bytes found in the dataset")
        hashes.add(digest)
        profiles.setdefault(relative.parts[0], []).append(
            {"path": relative.as_posix(), "sha256": digest}
        )
    if len(profiles) < 3:
        raise ValueError(
            "three or more participant directories with photos are required"
        )

    # Rank whole participant groups. Keep at least one member of each holdout split.
    groups = sorted(
        profiles,
        key=lambda name: hashlib.sha256(f"{seed}:{name}".encode()).digest(),
    )
    holdout_size = max(1, len(groups) // 5)
    train_size = len(groups) - 2 * holdout_size
    splits = {
        "train": groups[:train_size],
        "validation": groups[train_size : train_size + holdout_size],
        "holdout": groups[train_size + holdout_size :],
    }
    identifiers = {
        group: f"p{index:04d}" for index, group in enumerate(groups, start=1)
    }
    return {
        "schema_version": 1,
        "kind": "unlabeled_jpeg",
        "split_seed": seed,
        "splits": {
            name: [
                {"participant_id": identifiers[group], "photos": profiles[group]}
                for group in members
            ]
            for name, members in splits.items()
        },
    }


def _write_manifest(output: Path, manifest: dict) -> None:
    data = json.dumps(manifest, ensure_ascii=False, indent=2) + "\n"
    output.parent.mkdir(parents=True, exist_ok=True)
    with NamedTemporaryFile(
        mode="w", encoding="utf-8", newline="\n", dir=output.parent, delete=False
    ) as handle:
        temporary = Path(handle.name)
        handle.write(data)
    try:
        # Publish atomically without replacing a previous split snapshot.
        if output.exists():
            if output.read_text(encoding="utf-8") != data:
                raise ValueError(
                    "use a new output path to preserve the existing split snapshot"
                )
        else:
            output.hardlink_to(
                temporary
            )  # output must be absent even on concurrent runs
    finally:
        temporary.unlink(missing_ok=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args(argv)
    root = args.root.resolve()
    output = args.out.resolve()
    if output.is_relative_to(root) or (
        output.is_relative_to(_CHECKOUT)
        and not output.is_relative_to(_CHECKOUT / "data")
    ):
        print(
            "use a local output outside the photo root and tracked checkout",
            file=sys.stderr,
        )
        return 1
    try:
        manifest = build_manifest(root, seed=args.seed)
        _write_manifest(output, manifest)
    except ValueError as error:
        print(f"photo manifest: {error}", file=sys.stderr)
        return 1
    except OSError:
        print("photo manifest: input or output is unavailable", file=sys.stderr)
        return 1
    summary = {
        name: {
            "participants": len(groups),
            "photos": sum(len(g["photos"]) for g in groups),
        }
        for name, groups in manifest["splits"].items()
    }
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
