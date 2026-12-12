"""Deterministic GOR-4 snapshots, NASOM1V1 export and Turkish CLI."""

from __future__ import annotations

import argparse
import errno
import json
import os
import shutil
import struct
import zipfile
from concurrent.futures import ProcessPoolExecutor
from contextlib import contextmanager
from dataclasses import asdict, dataclass, replace
from hashlib import sha256
from io import BytesIO
from pathlib import Path, PurePosixPath, PureWindowsPath
from tempfile import NamedTemporaryFile, TemporaryDirectory

import numpy as np
from PIL import Image

from ml.synth.accessories import assemble_scene
from ml.synth.camera import build_phone_camera
from ml.synth.labels import render_and_label, render_and_label_v2
from ml.synth.lighting import (
    EnvLighting,
    envmap_to_sh,
    read_hdr_rgbe,
    sample_lighting_rig,
    sample_procedural_sh,
)
from ml.synth.model import (
    apply_nose_variation,
    evaluate_mesh,
    evaluate_mesh_with_local_nose,
    load_face_asset,
)
from ml.synth.sampling import sample_generator, sample_params, sample_params_v2
from ml.synth.scene import SEG_CLASSES
from ml.synth.texture import (
    apply_anatomical_skin_v2,
    eye_uv_centers_from_asset,
    generate_eyebrow_uv_mask,
    generate_hair_texture,
    generate_skin_texture,
)

_GENERATOR = "nasoframe.gor4.synth.v1"
_GENERATOR_V2 = "nasoframe.gor5.synth.v2"
_LABELS = ("cam_normal", "uv", "depth", "mask", "region_seg")
_LABELS_V2 = (*_LABELS, "seg", "occlusion")
_V2_CODE_MODULES = (
    "accessories.py",
    "augment.py",
    "camera.py",
    "labels.py",
    "lighting.py",
    "model.py",
    "pipeline.py",
    "raster.py",
    "sampling.py",
    "texture.py",
)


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
    version: int = 1
    workers: int = 1
    shard_size: int = 1000

    def __post_init__(self):
        for name in (
            "width", "height", "samples", "tex_size", "val_modulus",
            "workers", "shard_size",
        ):
            value = getattr(self, name)
            if type(value) is not int or value < (2 if name == "val_modulus" else 1):
                raise ValueError(f"{name}: pozitif tamsayı gerekli (val_modulus >= 2)")
        if type(self.seed) is not int:
            raise ValueError("seed tamsayı olmalı")
        if type(self.version) is not int or self.version not in (1, 2):
            raise ValueError("version 1 veya 2 olmalı")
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


def _write_labels(path, rendered, names=_LABELS, *, compress: bool = False):
    compression = zipfile.ZIP_DEFLATED if compress else zipfile.ZIP_STORED
    zip_kwargs = {"compresslevel": 1} if compress else {}
    with zipfile.ZipFile(path, "w", compression=compression, **zip_kwargs) as archive:
        for name in names:
            with BytesIO() as array_file:
                np.lib.format.write_array(
                    array_file,
                    np.asarray(getattr(rendered, name)),
                    allow_pickle=False,
                )
                info = zipfile.ZipInfo(name + ".npy", date_time=(1980, 1, 1, 0, 0, 0))
                info.compress_type = compression
                info.create_system = 3
                info.external_attr = 0o600 << 16
                if compress:
                    archive.writestr(info, array_file.getvalue(), compresslevel=1)
                else:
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


def _load_environments(config: SynthConfig) -> tuple[EnvLighting, ...]:
    return tuple(
        EnvLighting(envmap_to_sh(read_hdr_rgbe(p)), p.name) for p in config.hdr_paths
    )


def generate_dataset(
    store: Path, config: SynthConfig, resume_dir: Path | None = None
) -> Path:
    """Render into same-filesystem staging and atomically publish by digest."""
    if config.version == 2:
        return _generate_dataset_v2(store, config, resume_dir=resume_dir)
    if resume_dir is not None:
        raise ValueError("resume_dir yalnızca version=2 için desteklenir")
    store = Path(store)
    _check_links(store)
    asset = load_face_asset(config.nfm_path, config.topology_path)
    metadata = _metadata(config, asset)
    environments = _load_environments(config)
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


def _metadata_v2(config, asset):
    return {
        **_metadata(config, asset),
        "schema_version": 2,
        "generator": _GENERATOR_V2,
        "shard_size": config.shard_size,
        "seg_classes": list(SEG_CLASSES),
    }


def _render_sample_v2(config, asset, environments, index):
    rng = sample_generator(config.seed, index)
    arrays = asset.nfm.arrays
    params = sample_params_v2(
        rng, index, arrays["shapedirs"].shape[2], arrays["exprdirs"].shape[2],
        len(arrays["parents"]), config,
    )
    params = replace(params, sample_id=f"synthetic-{index:06d}")
    mesh = evaluate_mesh_with_local_nose(
        asset,
        params.shape,
        params.expression,
        params.pose,
        params.translation,
        params.nose_params,
    )
    center = (mesh.vertices_world.min(axis=0) + mesh.vertices_world.max(axis=0)) / 2
    target = center + params.target_world
    eye = target + (params.eye_world - params.target_world)
    cam = build_phone_camera(
        eye, target, params.up_world, config.width, config.height,
        params.focal_eq_mm, *params.distortion_k1_k2,
    )
    skin = generate_skin_texture(
        sample_generator(params.sh_seed, 0), config.tex_size, params.skin_tone_params
    )
    skin = apply_anatomical_skin_v2(skin, asset, sample_generator(params.sh_seed, 4))
    light_rng = sample_generator(params.sh_seed, 1)
    env = (
        environments[int(light_rng.integers(len(environments)))]
        if environments and index % 2 == 1
        else sample_procedural_sh(light_rng)
    )
    rig = sample_lighting_rig(
        light_rng, eye, cam.rotation[2], env, params.light_params
    )
    scene = assemble_scene(asset, mesh, sample_generator(params.sh_seed, 2), params)
    hair = generate_hair_texture(
        sample_generator(params.sh_seed, 3), config.tex_size, params.hair_params
    )
    eye_centers = eye_uv_centers_from_asset(asset)
    brows = generate_eyebrow_uv_mask(
        config.tex_size, params.brow_params, eye_uv_centers=eye_centers
    )
    # render_and_label_v2 applies apply_brows exactly once to the supplied skin.
    rendered = render_and_label_v2(
        scene, cam, skin, hair, rig, params, rng,
        region_names=asset.region_names, eyebrow_mask=brows,
        ref_points_world=mesh.ref_points_world,
        eye_uv_centers=eye_centers,
    )
    return params, cam, rig, rendered, [mesh.name for mesh in scene[1:]]


def _plain_json(value):
    if isinstance(value, np.ndarray):
        return value.tolist()
    if isinstance(value, np.generic):
        return value.item()
    if isinstance(value, dict):
        return {key: _plain_json(item) for key, item in value.items()}
    if isinstance(value, (tuple, list)):
        return [_plain_json(item) for item in value]
    return value


def _write_shard_v2(task):
    """Spawn-safe worker: precomputed SH environments, paths, config and index cross processes."""
    if len(task) == 3:
        content, config, shard_index = task
        environments = None
    elif len(task) == 4:
        content, config, shard_index, environments = task
    else:
        raise ValueError(f"Beklenmeyen shard görevi uzunluğu: {len(task)}")
    asset = load_face_asset(config.nfm_path, config.topology_path)
    if environments is None:
        environments = _load_environments(config)
    shard_id = f"s{shard_index:04d}"
    folder = content / "shards" / shard_id
    folder.mkdir(parents=True)
    start = shard_index * config.shard_size
    stop = min(start + config.shard_size, config.samples)
    files = []
    # Sidecar stays outside published content and is streamed into the root index.
    with (content.parent / f"{shard_id}.jsonl").open("wb") as index_file:
        for index in range(start, stop):
            params, cam, rig, rendered, meshes = _render_sample_v2(
                config, asset, environments, index
            )
            (folder / params.sample_id).mkdir()
            paths = {
                "rgb": f"shards/{shard_id}/{params.sample_id}/rgb.jpg",
                "labels": f"shards/{shard_id}/{params.sample_id}/labels.npz",
            }
            (content / paths["rgb"]).write_bytes(rendered.jpeg_bytes)
            _write_labels(
                content / paths["labels"], rendered, _LABELS_V2, compress=True
            )
            digests = {key: _digest(content / path) for key, path in paths.items()}
            files.extend({"path": path, **digests[key]} for key, path in paths.items())
            row = _sample_row(params, cam, rig.env, rendered, paths, digests)
            row["params"].update(
                pitch_deg=params.pitch_deg,
                yaw_deg=params.yaw_deg,
                blur_sigma_px=float(params.blur_sigma_px),
                exposure_gain=float(2.0 ** params.aug_params["exposure"]),
            )
            row["accessories"] = {
                "meshes": meshes, "hair": params.hair_params,
                "glasses": params.glasses_params, "hat": params.hat_params,
                "brows": params.brow_params, "clothing": params.clothing_enabled,
            }
            row["lighting"].update(
                lights=[_plain_json(asdict(light)) for light in rig.lights],
                flash=_plain_json(asdict(rig.flash)),
                params=params.light_params,
            )
            row["augment"] = params.aug_params
            index_file.write(_json_bytes(row))
    shard_manifest = {
        "shard_id": shard_id, "sample_count": stop - start,
        "files": sorted(files, key=lambda item: item["path"]),
    }
    manifest_path = folder / "shard_manifest.json"
    manifest_path.write_bytes(_json_bytes(shard_manifest))
    return {
        "shard_id": shard_id, "path": manifest_path.relative_to(content).as_posix(),
        "sample_count": stop - start, **_digest(manifest_path),
    }


def _validate_completed_shard(
    content: Path, staging: Path, config: SynthConfig, shard_index: int
) -> dict | None:
    shard_id = f"s{shard_index:04d}"
    folder = content / "shards" / shard_id
    manifest_path = folder / "shard_manifest.json"
    sidecar_path = staging / f"{shard_id}.jsonl"
    if not folder.is_dir() or not manifest_path.is_file() or not sidecar_path.is_file():
        return None
    try:
        _check_links(folder)
        _check_links(manifest_path)
        _check_links(sidecar_path)
        shard_raw = manifest_path.read_bytes()
        shard = json.loads(shard_raw)
        expected_count = min(
            config.shard_size, config.samples - shard_index * config.shard_size
        )
        prefix = f"shards/{shard_id}/"
        if (
            shard_raw != _json_bytes(shard)
            or shard["shard_id"] != shard_id
            or shard["sample_count"] != expected_count
            or len(shard["files"]) != 2 * expected_count
            or shard["files"] != sorted(shard["files"], key=lambda item: item["path"])
        ):
            return None
        tracked = {}
        for entry in shard["files"]:
            rel = _relative_path(entry["path"])
            if not rel.startswith(prefix) or rel in tracked:
                return None
            file_path = content / rel
            _check_links(file_path)
            if _digest(file_path) != {"sha256": entry["sha256"], "bytes": entry["bytes"]}:
                return None
            tracked[rel] = entry
        expected_paths = {manifest_path.relative_to(content).as_posix(), *tracked}
        for path in tuple(expected_paths):
            expected_paths.update(
                parent.as_posix()
                for parent in PurePosixPath(path).parents
                if parent.as_posix().startswith(prefix)
            )
        actual_paths = set()
        pending = [folder]
        while pending:
            for item in pending.pop().iterdir():
                _check_links(item)
                actual_paths.add(item.relative_to(content).as_posix())
                if item.is_dir():
                    pending.append(item)
        if actual_paths != expected_paths:
            return None

        sidecar_raw = sidecar_path.read_bytes()
        sidecar_rows = [json.loads(line) for line in sidecar_raw.splitlines()]
        if (
            sidecar_raw != b"".join(_json_bytes(row) for row in sidecar_rows)
            or len(sidecar_rows) != expected_count
        ):
            return None
        start = shard_index * config.shard_size
        for offset, row in enumerate(sidecar_rows):
            if not isinstance(row, dict):
                return None
            index = start + offset
            sample_id = f"synthetic-{index:06d}"
            sample_prefix = f"{prefix}{sample_id}"
            expected_split = (
                "validation" if index % config.val_modulus == 0 else "train"
            )
            expected_row_paths = {
                "rgb": f"{sample_prefix}/rgb.jpg",
                "labels": f"{sample_prefix}/labels.npz",
            }
            lighting = row.get("lighting")
            if (
                row.get("sample_id") != sample_id
                or row.get("split") != expected_split
                or row.get("source") != "synthetic"
                or "consent_ref" not in row
                or row["consent_ref"] is not None
                or row.get("paths") != expected_row_paths
                or row.get("sha256")
                != {key: tracked[path]["sha256"] for key, path in expected_row_paths.items()}
                or not isinstance(row.get("accessories"), dict)
                or not isinstance(lighting, dict)
                or not isinstance(lighting.get("lights"), list)
                or not isinstance(lighting.get("flash"), dict)
                or not isinstance(row.get("augment"), dict)
            ):
                return None
    except (OSError, KeyError, TypeError, ValueError, UnicodeError):
        return None
    return {
        "shard_id": shard_id,
        "path": manifest_path.relative_to(content).as_posix(),
        "sample_count": expected_count,
        **_digest(manifest_path),
    }


def _publish_content(
    content: Path, destination: Path, store: Path, config: SynthConfig, manifest: dict
) -> None:
    if destination.exists() or destination.is_symlink():
        if verify_dataset(destination, config) != manifest:
            raise ValueError("Veri sürümü çakışması")
        return
    try:
        content.rename(destination)
    except OSError as exc:
        if destination.exists():
            if verify_dataset(destination, config) != manifest:
                raise ValueError("Veri sürümü çakışması")
            return
        if getattr(exc, "errno", None) != errno.EXDEV and getattr(exc, "winerror", None) != 17:
            raise
        with TemporaryDirectory(prefix=".synth-", dir=store) as local_staging:
            local_content = Path(local_staging) / "content"
            shutil.copytree(content, local_content)
            try:
                local_content.rename(destination)
            except OSError:
                if not destination.exists():
                    raise
                if verify_dataset(destination, config) != manifest:
                    raise ValueError("Veri sürümü çakışması")


def _stage_and_build_v2(
    store: Path,
    config: SynthConfig,
    metadata: dict,
    staging: Path,
    *,
    resumable: bool,
    environments: tuple[EnvLighting, ...] | None = None,
) -> Path:
    content = staging / "content"
    _check_links(content)
    content.mkdir(parents=True, exist_ok=True)
    shard_count = (config.samples + config.shard_size - 1) // config.shard_size
    cached: dict[int, dict] = {}
    if resumable:
        valid_shard_ids = {f"s{index:04d}" for index in range(shard_count)}
        shards_dir = content / "shards"
        if shards_dir.exists():
            _check_links(shards_dir)
            for item in list(shards_dir.iterdir()):
                _check_links(item)
                if item.name not in valid_shard_ids or not item.is_dir():
                    if item.is_dir():
                        shutil.rmtree(item)
                    else:
                        item.unlink()
        for item in list(content.iterdir()):
            _check_links(item)
            if item.name != "shards":
                if item.is_dir():
                    shutil.rmtree(item)
                else:
                    item.unlink()
        for shard_index in range(shard_count):
            summary = _validate_completed_shard(content, staging, config, shard_index)
            if summary is not None:
                cached[shard_index] = summary
            else:
                shard_id = f"s{shard_index:04d}"
                partial = content / "shards" / shard_id
                if partial.exists():
                    _check_links(partial)
                    shutil.rmtree(partial)
                sidecar_path = staging / f"{shard_id}.jsonl"
                _check_links(sidecar_path)
                if sidecar_path.is_dir():
                    shutil.rmtree(sidecar_path)
                else:
                    sidecar_path.unlink(missing_ok=True)

    pending_indices = [i for i in range(shard_count) if i not in cached]
    if pending_indices and environments is None:
        environments = _load_environments(config)
    tasks = [(content, config, index, environments) for index in pending_indices]
    generated: dict[int, dict] = {}
    if tasks:
        if config.workers == 1:
            results = map(_write_shard_v2, tasks)
            for shard_index, summary in zip(pending_indices, results):
                generated[shard_index] = summary
        else:
            with ProcessPoolExecutor(max_workers=config.workers) as executor:
                # map yields in submission order, regardless of completion order.
                results = executor.map(_write_shard_v2, tasks)
                for shard_index, summary in zip(pending_indices, results):
                    generated[shard_index] = summary

    shards: list[dict] = []
    with (content / "samples.jsonl").open("wb") as index_file:
        for shard_index in range(shard_count):
            shard = (
                cached[shard_index]
                if shard_index in cached
                else generated[shard_index]
            )
            shards.append(shard)
            sidecar = staging / f"{shard['shard_id']}.jsonl"
            with sidecar.open("rb") as source:
                while block := source.read(1024 * 1024):
                    index_file.write(block)
            if not resumable:
                sidecar.unlink()

    samples_digest = _digest(content / "samples.jsonl")
    # Keep the existing training reader compatible without duplicating the
    # per-sample inventory: it hashes these entries, then each row's payloads.
    files = [{"path": "samples.jsonl", **samples_digest}] + [
        {key: shard[key] for key in ("path", "sha256", "bytes")}
        for shard in shards
    ]
    manifest = {
        **metadata,
        "shards": shards,
        "samples_sha256": samples_digest["sha256"],
        "files": sorted(files, key=lambda item: item["path"]),
    }
    manifest["version"] = sha256(_json_bytes(manifest)).hexdigest()
    (content / "manifest.json").write_bytes(_json_bytes(manifest))
    destination = store / manifest["version"]
    _publish_content(content, destination, store, config, manifest)
    return destination


def _v2_code_fingerprint() -> str:
    """Hash sorted synth module bytes so code/renderer edits invalidate resume staging."""
    synth_dir = Path(__file__).resolve().parent
    digest = sha256()
    for name in sorted(_V2_CODE_MODULES):
        path = synth_dir / name
        if not path.is_file():
            raise FileNotFoundError(f"Sentetik modül dosyası bulunamadı: {path}")
        _check_links(path)
        data = path.read_bytes()
        digest.update(name.encode("utf-8"))
        digest.update(b"\x00")
        digest.update(len(data).to_bytes(8, "little"))
        digest.update(data)
    return digest.hexdigest()


@contextmanager
def _staging_lock(staging: Path):
    """Acquire a non-blocking exclusive OS file lock on ``staging / '.lock'``."""
    lock_path = staging / ".lock"
    _check_links(lock_path)
    with lock_path.open("a+b") as handle:
        fd = handle.fileno()
        locked = False
        try:
            if os.name == "nt":
                import msvcrt

                handle.seek(0, os.SEEK_END)
                if handle.tell() == 0:
                    handle.write(b"0")
                    handle.flush()
                handle.seek(0)
                try:
                    msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
                except OSError as error:
                    raise RuntimeError(
                        f"Aynı resume_dir üzerinde başka bir üretim süreci çalışıyor: {staging}"
                    ) from error
                locked = True
            else:
                import fcntl

                try:
                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except OSError as error:
                    raise RuntimeError(
                        f"Aynı resume_dir üzerinde başka bir üretim süreci çalışıyor: {staging}"
                    ) from error
                locked = True
            yield
        finally:
            if locked:
                if os.name == "nt":
                    import msvcrt

                    handle.seek(0)
                    msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)
                else:
                    import fcntl

                    fcntl.flock(fd, fcntl.LOCK_UN)


def _prepare_resume_staging(staging: Path, resume_meta: dict) -> None:
    """Validate ``resume_meta.json`` and purge stale staging payloads on mismatch."""
    meta_path = staging / "resume_meta.json"
    _check_links(meta_path)
    meta_valid = False
    if meta_path.is_file():
        try:
            meta_valid = json.loads(meta_path.read_bytes()) == resume_meta
        except (OSError, TypeError, ValueError, UnicodeError):
            meta_valid = False
    if not meta_valid:
        if meta_path.is_dir():
            shutil.rmtree(meta_path)
        content_dir = staging / "content"
        if content_dir.exists() or content_dir.is_symlink():
            _check_links(content_dir)
            if content_dir.is_dir():
                shutil.rmtree(content_dir)
            else:
                content_dir.unlink()
        for sidecar in staging.glob("*.jsonl"):
            _check_links(sidecar)
            if sidecar.is_dir():
                shutil.rmtree(sidecar)
            else:
                sidecar.unlink()
        meta_path.write_bytes(_json_bytes(resume_meta))


def _generate_dataset_v2(store, config, *, resume_dir: Path | None = None):
    store = Path(store)
    _check_links(store)
    metadata = _metadata_v2(
        config, load_face_asset(config.nfm_path, config.topology_path)
    )
    store.mkdir(parents=True, exist_ok=True)
    if resume_dir is None:
        environments = _load_environments(config)
        with TemporaryDirectory(prefix=".synth-", dir=store) as staging:
            return _stage_and_build_v2(
                store,
                config,
                metadata,
                Path(staging),
                resumable=False,
                environments=environments,
            )
    resume_root = Path(resume_dir)
    _check_links(resume_root)
    resume_root.mkdir(parents=True, exist_ok=True)
    code_fp = _v2_code_fingerprint()
    resume_meta = {"metadata": metadata, "code_fingerprint": code_fp}
    resume_key = sha256(_json_bytes(resume_meta)).hexdigest()[:16]
    staging = resume_root / f"synth-v2-{resume_key}"
    _check_links(staging)
    staging.mkdir(parents=True, exist_ok=True)
    with _staging_lock(staging):
        _prepare_resume_staging(staging, resume_meta)
        destination = _stage_and_build_v2(
            store,
            config,
            metadata,
            staging,
            resumable=True,
            environments=None,
        )
    shutil.rmtree(staging, ignore_errors=True)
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
    if manifest.get("schema_version") == 2:
        return _verify_snapshot_v2(snapshot, manifest, raw)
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


def _verify_files_v2(snapshot, entries, tracked):
    if entries != sorted(entries, key=lambda entry: entry["path"]):
        raise ValueError("Dosya listesi sıralı olmalı")
    for entry in entries:
        path = _relative_path(entry["path"])
        if path in tracked or path == "manifest.json":
            raise ValueError("Tekrarlanan veya geçersiz dosya kaydı")
        _check_links(snapshot / path)
        if _digest(snapshot / path) != {
            "sha256": entry["sha256"], "bytes": entry["bytes"],
        }:
            raise ValueError(f"Dosya özeti uyuşmuyor: {path}")
        tracked[path] = entry


def _verify_snapshot_v2(snapshot, manifest, raw):
    unsigned = {key: value for key, value in manifest.items() if key != "version"}
    if (
        raw != _json_bytes(manifest)
        or manifest["generator"] != _GENERATOR_V2
        or manifest["version"] != sha256(_json_bytes(unsigned)).hexdigest()
        or snapshot.name != manifest["version"]
        or manifest["seg_classes"] != list(SEG_CLASSES)
    ):
        raise ValueError("Manifest veya sürüm özeti uyuşmuyor")
    samples, shard_size = manifest["sample_count"], manifest["shard_size"]
    modulus = manifest["config"]["val_modulus"]
    if (
        type(samples) is not int or samples < 1
        or type(shard_size) is not int or shard_size < 1
        or type(modulus) is not int or modulus < 2
    ):
        raise ValueError("Geçersiz örnek veya shard yapılandırması")
    shards = manifest["shards"]
    if len(shards) != (samples + shard_size - 1) // shard_size:
        raise ValueError("Shard sayısı uyuşmuyor")
    root_files = [{
        "path": "samples.jsonl", "sha256": manifest["samples_sha256"],
        "bytes": (snapshot / "samples.jsonl").stat().st_size,
    }]
    root_files.extend(
        {key: shard[key] for key in ("path", "sha256", "bytes")} for shard in shards
    )
    if manifest["files"] != sorted(root_files, key=lambda entry: entry["path"]):
        raise ValueError("Kök dosya envanteri uyuşmuyor")
    tracked = {}
    _verify_files_v2(snapshot, manifest["files"], tracked)
    for index, summary in enumerate(shards):
        shard_id = f"s{index:04d}"
        prefix = f"shards/{shard_id}/"
        count = min(shard_size, samples - index * shard_size)
        if (
            summary["shard_id"] != shard_id
            or summary["path"] != prefix + "shard_manifest.json"
            or summary["sample_count"] != count
        ):
            raise ValueError("Shard özeti uyuşmuyor")
        shard_raw = (snapshot / summary["path"]).read_bytes()
        shard = json.loads(shard_raw)
        if (
            shard_raw != _json_bytes(shard)
            or shard["shard_id"] != shard_id
            or shard["sample_count"] != count
            or len(shard["files"]) != 2 * count
            or any(not entry["path"].startswith(prefix) for entry in shard["files"])
        ):
            raise ValueError("Shard manifesti uyuşmuyor")
        _verify_files_v2(snapshot, shard["files"], tracked)
    expected = {"manifest.json", *tracked}
    for path in tuple(expected):
        expected.update(
            parent.as_posix() for parent in PurePosixPath(path).parents
            if str(parent) != "."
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
        sha256(index_raw).hexdigest() != manifest["samples_sha256"]
        or index_raw != b"".join(_json_bytes(row) for row in rows)
        or len(rows) != samples
    ):
        raise ValueError("Örnek dizini uyuşmuyor")
    counts = {"train": 0, "validation": 0}
    payloads = {entry["path"] for entry in root_files}
    for index, row in enumerate(rows):
        sample_id = f"synthetic-{index:06d}"
        prefix = f"shards/s{index // shard_size:04d}/{sample_id}"
        paths = {"rgb": prefix + "/rgb.jpg", "labels": prefix + "/labels.npz"}
        split = "validation" if index % modulus == 0 else "train"
        if (
            row["sample_id"] != sample_id or row["split"] != split
            or row["source"] != "synthetic" or row["consent_ref"] is not None
            or row["paths"] != paths
            or row["sha256"] != {
                key: tracked[path]["sha256"] for key, path in paths.items()
            }
            or not isinstance(row["accessories"], dict)
            or not isinstance(row["lighting"]["lights"], list)
            or not isinstance(row["lighting"]["flash"], dict)
            or not isinstance(row["augment"], dict)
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
        metadata = _metadata_v2 if config.version == 2 else _metadata
        expected = metadata(
            config, load_face_asset(config.nfm_path, config.topology_path)
        )
        inventory_keys = {"version", "files"}
        if config.version == 2:
            inventory_keys.update(("shards", "samples_sha256"))
        if {
            k: v for k, v in manifest.items()
            if k not in inventory_keys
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
        "--synth-version", "--version-v", type=int, choices=(1, 2), default=1,
        help="Sentetik üretim sürümü (varsayılan: 1)",
    )
    parser.add_argument("--workers", type=int, default=1, help="İşçi süreç sayısı")
    parser.add_argument(
        "--shard-size", type=int, default=1000, help="Shard başına örnek sayısı (v2)"
    )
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
    parser.add_argument(
        "--resume-dir",
        type=Path,
        default=None,
        help="Kesintiden devam için geçici çalışma dizini (v2)",
    )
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
            version=args.synth_version,
            workers=args.workers,
            shard_size=args.shard_size,
        )
        snapshot = generate_dataset(args.store, config, resume_dir=args.resume_dir)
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
