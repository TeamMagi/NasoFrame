"""Deterministic GOR-4 snapshots, NASOM1V1 export and Turkish CLI."""

from __future__ import annotations

import argparse
import json
import os
import struct
import zipfile
from dataclasses import asdict, dataclass
from hashlib import sha256
from io import BytesIO
from pathlib import Path, PurePosixPath, PureWindowsPath
from tempfile import NamedTemporaryFile, TemporaryDirectory

import numpy as np
from PIL import Image

from ml.synth.camera import build_phone_camera
from ml.synth.labels import render_and_label
from ml.synth.lighting import (
    EnvLighting,
    envmap_to_sh,
    read_hdr_rgbe,
    sample_procedural_sh,
)
from ml.synth.model import apply_nose_variation, evaluate_mesh, load_face_asset
from ml.synth.sampling import sample_generator, sample_params
from ml.synth.texture import generate_skin_texture

_GENERATOR = "nasoframe.gor4.synth.v1"
_LABELS = ("cam_normal", "uv", "depth", "mask", "region_seg")


@dataclass(frozen=True)
class SynthConfig:
    nfm_path: Path
    topology_path: Path
    width: int = 256
    height: int = 256
    samples: int = 64
    seed: int = 42
    tex_size: int = 512
    val_modulus: int = 5
    hdr_paths: tuple[Path, ...] = ()

    def __post_init__(self):
        for name in ("width", "height", "samples", "tex_size", "val_modulus"):
            value = getattr(self, name)
            if type(value) is not int or value < (2 if name == "val_modulus" else 1):
                raise ValueError(f"{name}: pozitif tamsayı gerekli (val_modulus >= 2)")
        if type(self.seed) is not int:
            raise ValueError("seed tamsayı olmalı")
        object.__setattr__(self, "nfm_path", Path(self.nfm_path))
        object.__setattr__(self, "topology_path", Path(self.topology_path))
        object.__setattr__(self, "hdr_paths", tuple(Path(p) for p in self.hdr_paths))


def _json_bytes(value) -> bytes:
    return (
        json.dumps(
            value,
            sort_keys=True,
            separators=(",", ":"),
            allow_nan=False,
        )
        + "\n"
    ).encode("utf-8")


def _digest(path: Path) -> dict:
    digest = sha256()
    size = 0
    with path.open("rb") as handle:
        while block := handle.read(1024 * 1024):
            size += len(block)
            digest.update(block)
    return {"sha256": digest.hexdigest(), "bytes": size}


def _metadata(config, asset) -> dict:
    validation = (config.samples + config.val_modulus - 1) // config.val_modulus
    return {
        "schema_version": 1,
        "generator": _GENERATOR,
        "seed": config.seed,
        "sample_count": config.samples,
        "splits": {"train": config.samples - validation, "validation": validation},
        "model": {
            "template_hash": asset.template_hash,
            "vertex_count": asset.vertex_count,
            "face_count": asset.face_count,
            "regions": list(asset.region_names),
        },
        "image_size": {"width": config.width, "height": config.height},
        "config": {
            "tex_size": config.tex_size,
            "val_modulus": config.val_modulus,
            "nfm_sha256": _digest(config.nfm_path)["sha256"],
            "topology_sha256": _digest(config.topology_path)["sha256"],
            "hdr": [
                {"name": p.name, "sha256": _digest(p)["sha256"]}
                for p in config.hdr_paths
            ],
        },
    }


def _write_labels(path, rendered):
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as archive:
        for name in _LABELS:
            with BytesIO() as array_file:
                np.lib.format.write_array(
                    array_file,
                    np.asarray(getattr(rendered, name)),
                    allow_pickle=False,
                )
                info = zipfile.ZipInfo(name + ".npy", date_time=(1980, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_STORED
                info.create_system = 3
                info.external_attr = 0o600 << 16
                archive.writestr(info, array_file.getvalue())


def _render_sample(config, asset, environments, index):
    rng = sample_generator(config.seed, index)
    arrays = asset.nfm.arrays
    params = sample_params(
        rng,
        index,
        arrays["shapedirs"].shape[2],
        arrays["exprdirs"].shape[2],
        len(arrays["parents"]),
        config,
    )
    mesh = evaluate_mesh(
        asset, params.shape, params.expression, params.pose, params.translation
    )
    mesh = apply_nose_variation(asset, mesh, params.nose_params)
    center = (mesh.vertices_world.min(axis=0) + mesh.vertices_world.max(axis=0)) / 2
    target = center + params.target_world
    eye = target + (params.eye_world - params.target_world)
    cam = build_phone_camera(
        eye,
        target,
        params.up_world,
        config.width,
        config.height,
        params.focal_eq_mm,
        *params.distortion_k1_k2,
    )
    texture_rng = sample_generator(params.sh_seed, 0)
    light_rng = sample_generator(params.sh_seed, 1)
    texture = generate_skin_texture(
        texture_rng, config.tex_size, params.skin_tone_params
    )
    # Exact half (rounded down), distributed throughout the sample sequence.
    lighting = (
        environments[int(light_rng.integers(len(environments)))]
        if environments and index % 2 == 1
        else sample_procedural_sh(light_rng)
    )
    return (
        params,
        cam,
        lighting,
        render_and_label(mesh, cam, texture, lighting, params, rng),
    )


def _sample_row(params, cam, lighting, rendered, paths, digests):
    camera = {
        key: value.tolist() if isinstance(value, np.ndarray) else value
        for key, value in asdict(cam).items()
    }
    landmarks = {}
    for name, xy, visible in zip(
        rendered.landmark_names,
        rendered.landmarks_2d,
        rendered.landmarks_visible,
    ):
        # Behind-camera projections have no finite pixel location; canonical
        # JSON represents those coordinates as null and visibility as false.
        landmarks[name] = [float(v) if np.isfinite(v) else None for v in xy] + [
            bool(visible)
        ]
    return {
        "sample_id": params.sample_id,
        "split": params.split,
        "source": "synthetic",
        "consent_ref": None,
        "params": {
            name: getattr(params, name).tolist()
            for name in ("shape", "expression", "pose", "translation")
        },
        "camera": camera,
        "lighting": {
            "source": lighting.source,
            "sh_coeffs": lighting.sh_coeffs.tolist(),
        },
        "landmarks_2d": landmarks,
        "paths": paths,
        "sha256": {key: value["sha256"] for key, value in digests.items()},
    }


def _check_links(path):
    for entry in (path, *path.parents):
        if entry.is_symlink() or (
            entry.exists() and getattr(entry.lstat(), "st_file_attributes", 0) & 0x400
        ):
            raise ValueError("Sembolik bağ veya reparse noktası kullanılamaz")


def generate_dataset(store: Path, config: SynthConfig) -> Path:
    """Render into same-filesystem staging and atomically publish by digest."""
    store = Path(store)
    _check_links(store)
    asset = load_face_asset(config.nfm_path, config.topology_path)
    metadata = _metadata(config, asset)
    environments = [
        EnvLighting(envmap_to_sh(read_hdr_rgbe(p)), p.name) for p in config.hdr_paths
    ]
    store.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".synth-", dir=store) as staging:
        content = Path(staging) / "content"
        content.mkdir()
        files = []
        with (content / "samples.jsonl").open("wb") as index_file:
            for index in range(config.samples):
                params, cam, lighting, rendered = _render_sample(
                    config, asset, environments, index
                )
                folder = content / "frames" / params.sample_id
                folder.mkdir(parents=True)
                paths = {
                    "rgb": f"frames/{params.sample_id}/rgb.jpg",
                    "labels": f"frames/{params.sample_id}/labels.npz",
                }
                (content / paths["rgb"]).write_bytes(rendered.jpeg_bytes)
                _write_labels(content / paths["labels"], rendered)
                digests = {key: _digest(content / path) for key, path in paths.items()}
                files.extend(
                    {"path": path, **digests[key]} for key, path in paths.items()
                )
                index_file.write(
                    _json_bytes(
                        _sample_row(
                            params,
                            cam,
                            lighting,
                            rendered,
                            paths,
                            digests,
                        )
                    )
                )
        files.append({"path": "samples.jsonl", **_digest(content / "samples.jsonl")})
        manifest = {**metadata, "files": sorted(files, key=lambda item: item["path"])}
        manifest["version"] = sha256(_json_bytes(manifest)).hexdigest()
        (content / "manifest.json").write_bytes(_json_bytes(manifest))
        destination = store / manifest["version"]
        if destination.exists() or destination.is_symlink():
            if verify_dataset(destination, config) != manifest:
                raise ValueError("Veri sürümü çakışması")
        else:
            try:
                content.rename(destination)
            except OSError:
                if not destination.exists():
                    raise
                if verify_dataset(destination, config) != manifest:
                    raise ValueError("Veri sürümü çakışması")
    return destination


def _relative_path(value):
    if (
        not isinstance(value, str)
        or not value
        or "\\" in value
        or ":" in value
        or "\x00" in value
        or PurePosixPath(value).is_absolute()
        or PureWindowsPath(value).drive
        or any(part in ("", ".", "..") for part in value.split("/"))
    ):
        raise ValueError("Geçersiz veri dosyası yolu")
    return value


def _verify_snapshot(snapshot):
    snapshot = Path(snapshot)
    _check_links(snapshot)
    _check_links(snapshot / "manifest.json")
    raw = (snapshot / "manifest.json").read_bytes()
    manifest = json.loads(raw)
    if not isinstance(manifest, dict):
        raise TypeError("Manifest bir JSON nesnesi olmalı")
    unsigned = {key: value for key, value in manifest.items() if key != "version"}
    if (
        raw != _json_bytes(manifest)
        or manifest["schema_version"] != 1
        or manifest["generator"] != _GENERATOR
        or manifest["version"] != sha256(_json_bytes(unsigned)).hexdigest()
        or snapshot.name != manifest["version"]
    ):
        raise ValueError("Manifest veya sürüm özeti uyuşmuyor")
    entries = manifest["files"]
    if entries != sorted(entries, key=lambda item: item["path"]):
        raise ValueError("Dosya listesi sıralı olmalı")
    tracked = {}
    for entry in entries:
        path = _relative_path(entry["path"])
        if path in tracked or path == "manifest.json":
            raise ValueError("Tekrarlanan veya geçersiz dosya kaydı")
        _check_links(snapshot / path)
        if _digest(snapshot / path) != {
            "sha256": entry["sha256"],
            "bytes": entry["bytes"],
        }:
            raise ValueError(f"Dosya özeti uyuşmuyor: {path}")
        tracked[path] = entry
    expected = {"manifest.json", *tracked}
    for path in tuple(expected):
        expected.update(
            p.as_posix() for p in PurePosixPath(path).parents if str(p) != "."
        )
    actual = set()
    pending = [snapshot]
    while pending:
        for entry in pending.pop().iterdir():
            _check_links(entry)
            actual.add(entry.relative_to(snapshot).as_posix())
            if entry.is_dir():
                pending.append(entry)
    if actual != expected:
        raise ValueError("Veri sürümünde eksik veya kayıtsız dosya var")
    index_raw = (snapshot / "samples.jsonl").read_bytes()
    rows = [json.loads(line) for line in index_raw.splitlines()]
    if (
        index_raw != b"".join(_json_bytes(row) for row in rows)
        or len(rows) != manifest["sample_count"]
    ):
        raise ValueError("Örnek dizini uyuşmuyor")
    counts = {"train": 0, "validation": 0}
    payloads = {"samples.jsonl"}
    for index, row in enumerate(rows):
        sample_id = f"synthetic-{index:05d}"
        split = (
            "validation" if index % manifest["config"]["val_modulus"] == 0 else "train"
        )
        paths = {
            "rgb": f"frames/{sample_id}/rgb.jpg",
            "labels": f"frames/{sample_id}/labels.npz",
        }
        if (
            row["sample_id"] != sample_id
            or row["split"] != split
            or row["source"] != "synthetic"
            or row["consent_ref"] is not None
            or row["paths"] != paths
            or row["sha256"]
            != {key: tracked[path]["sha256"] for key, path in paths.items()}
        ):
            raise ValueError("Örnek kaydı uyuşmuyor")
        counts[split] += 1
        payloads.update(paths.values())
    if counts != manifest["splits"] or payloads != set(tracked):
        raise ValueError("Örnek bölmeleri veya dosya listesi uyuşmuyor")
    return manifest, rows


def verify_dataset(snapshot: Path, config: SynthConfig) -> dict:
    """Verify canonical manifest, inventory, hashes, provenance and input config."""
    try:
        manifest, _ = _verify_snapshot(snapshot)
        expected = _metadata(
            config, load_face_asset(config.nfm_path, config.topology_path)
        )
        if {
            k: v for k, v in manifest.items() if k not in ("version", "files")
        } != expected:
            raise ValueError("Veri sürümü yapılandırmayla uyuşmuyor")
        return manifest
    except (OSError, KeyError, TypeError, UnicodeError, ZeroDivisionError) as error:
        raise ValueError("Veri sürümü okunamadı veya yapısı geçersiz") from error


def export_m1_fixture(snapshot: Path, out_path: Path) -> None:
    """Export train then validation as RGB, XYZ normal, UV, mask, LE float32."""
    snapshot, out_path = Path(snapshot), Path(out_path)
    try:
        manifest, rows = _verify_snapshot(snapshot)
    except (OSError, KeyError, TypeError, UnicodeError, ZeroDivisionError) as error:
        raise ValueError("Dışa aktarılacak veri sürümü geçersiz") from error
    counts = manifest["splits"]
    if min(counts.values()) < 1:
        raise ValueError("NASOM1V1 için eğitim ve doğrulama örnekleri gerekli")
    if out_path.resolve().is_relative_to(snapshot.resolve()):
        raise ValueError("Dışa aktarma yolu veri sürümü dışında olmalı")
    width, height = (manifest["image_size"][key] for key in ("width", "height"))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    temporary = None
    try:
        with NamedTemporaryFile(
            dir=out_path.parent, prefix=".m1-", delete=False
        ) as output:
            temporary = Path(output.name)
            output.write(
                struct.pack(
                    "<8sIIII",
                    b"NASOM1V1",
                    counts["train"],
                    counts["validation"],
                    height,
                    width,
                )
            )
            for row in sorted(
                rows, key=lambda row: (row["split"] != "train", row["sample_id"])
            ):
                with Image.open(snapshot / row["paths"]["rgb"]) as image:
                    rgb = np.asarray(image.convert("RGB"), dtype=np.float32) / 255.0
                with np.load(
                    snapshot / row["paths"]["labels"], allow_pickle=False
                ) as labels:
                    channels = np.concatenate(
                        (
                            rgb,
                            labels["cam_normal"],
                            labels["uv"],
                            labels["mask"][..., None],
                        ),
                        axis=-1,
                    ).astype("<f4")
                foreground = channels[..., 8] == 1
                if (
                    channels.shape != (height, width, 9)
                    or not np.isfinite(channels).all()
                    or not np.isin(channels[..., 8], (0, 1)).all()
                    or not foreground.any()
                    or not np.allclose(
                        np.linalg.norm(channels[..., 3:6][foreground], axis=-1),
                        1,
                        atol=1e-4,
                    )
                    or (channels[..., 6:8] < 0).any()
                    or (channels[..., 6:8] > 1).any()
                ):
                    raise ValueError("Örnek NASOM1V1 kanal sözleşmesini sağlamıyor")
                output.write(channels.tobytes(order="C"))
        os.replace(temporary, out_path)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="GOR-4 sentetik yüz verisi üretimi")
    parser.add_argument("--nfm", type=Path, required=True, help="NFM model yolu")
    parser.add_argument(
        "--topology", type=Path, required=True, help="Topoloji JSON yolu"
    )
    parser.add_argument("--store", type=Path, required=True, help="Veri sürümü deposu")
    parser.add_argument("--samples", type=int, default=64, help="Örnek sayısı")
    parser.add_argument("--seed", type=int, default=42, help="Rastgelelik tohumu")
    parser.add_argument("--width", type=int, default=256, help="Piksel genişliği")
    parser.add_argument("--height", type=int, default=256, help="Piksel yüksekliği")
    parser.add_argument(
        "--hdr",
        type=Path,
        nargs="+",
        action="extend",
        default=[],
        help="CC0 HDRI yolları",
    )
    parser.add_argument("--m1-fixture", type=Path, help="NASOM1V1 çıktı yolu")
    parser.add_argument("--verify", action="store_true", help="Üretilen sürümü doğrula")
    args = parser.parse_args(argv)
    try:
        config = SynthConfig(
            args.nfm,
            args.topology,
            width=args.width,
            height=args.height,
            samples=args.samples,
            seed=args.seed,
            hdr_paths=tuple(args.hdr),
        )
        snapshot = generate_dataset(args.store, config)
        if args.verify:
            verify_dataset(snapshot, config)
            print("Veri sürümü doğrulandı.")
        if args.m1_fixture:
            export_m1_fixture(snapshot, args.m1_fixture)
            print(f"NASOM1V1 yazıldı: {args.m1_fixture}")
        print(snapshot)
        return 0
    except (OSError, ValueError) as error:
        parser.exit(2, f"Hata: {error}\n")


if __name__ == "__main__":
    raise SystemExit(main())
