"""Sharded v2 snapshots, spawn determinism and frozen v1 identity."""

import json
import shutil
import subprocess
import sys
import zipfile
from dataclasses import replace
from hashlib import sha256
from pathlib import Path
from unittest.mock import patch

import numpy as np
import pytest
from PIL import Image

from ml.facemodel.lbs import rodrigues
from ml.facemodel.nfm import read_nfm
from ml.synth import SynthConfig, generate_dataset, verify_dataset
from ml.synth import pipeline as synth_pipeline
from ml.synth.model import (
    apply_nose_variation,
    evaluate_mesh,
    evaluate_mesh_with_local_nose,
    load_face_asset,
)
from ml.synth.pipeline import _json_bytes, export_m1_fixture
from ml.synth.scene import SEG_CLASSES
from ml.synth.tests.test_model import FIXTURE, make_topology
from ml.train.m1 import load_fixture
from ml.train.synth_dataset import load_synth_snapshot


@pytest.fixture(scope="module")
def dataset(tmp_path_factory):
    root = tmp_path_factory.mktemp("pipeline-v2")
    topology = root / "topology.json"
    topology.write_text(json.dumps(make_topology(read_nfm(FIXTURE))), encoding="utf-8")
    config = SynthConfig(
        FIXTURE,
        topology,
        width=64,
        height=64,
        samples=12,
        tex_size=32,
        version=2,
        shard_size=5,
    )
    return root, config, generate_dataset(root / "serial", config)


def rows(snapshot):
    return [
        json.loads(line)
        for line in (snapshot / "samples.jsonl").read_bytes().splitlines()
    ]


def file_bytes(snapshot):
    return {
        path.relative_to(snapshot).as_posix(): path.read_bytes()
        for path in snapshot.rglob("*")
        if path.is_file()
    }


def test_workers_preserve_version_and_every_byte(dataset):
    root, config, snapshot = dataset
    parallel_config = replace(config, workers=2)
    parallel = generate_dataset(root / "parallel", parallel_config)
    assert parallel.name == snapshot.name
    assert file_bytes(parallel) == file_bytes(snapshot)
    assert verify_dataset(parallel, parallel_config) == verify_dataset(snapshot, config)
    assert generate_dataset(root / "parallel", config) == parallel
    assert not list(parallel.parent.glob(".synth-*"))


def test_v2_manifest_inventory_metadata_and_labels(dataset):
    _, config, snapshot = dataset
    manifest = verify_dataset(snapshot, config)
    assert manifest["schema_version"] == 2
    assert manifest["generator"] == "nasoframe.gor5.synth.v2"
    assert manifest["seg_classes"] == list(SEG_CLASSES)
    assert manifest["sample_count"] == 12
    assert manifest["image_size"] == {"width": 64, "height": 64}
    assert manifest["splits"] == {"train": 9, "validation": 3}
    assert manifest["shard_size"] == 5
    assert "workers" not in manifest["config"]
    assert (
        manifest["samples_sha256"]
        == sha256((snapshot / "samples.jsonl").read_bytes()).hexdigest()
    )
    assert (
        manifest["version"]
        == sha256(
            _json_bytes(
                {key: value for key, value in manifest.items() if key != "version"}
            )
        ).hexdigest()
    )
    assert (
        len(manifest["files"]) == 4
    )  # Index + three shard manifests; no payload duplication.
    for index, (shard, count) in enumerate(zip(manifest["shards"], (5, 5, 2))):
        assert shard["shard_id"] == f"s{index:04d}"
        assert shard["path"] == f"shards/s{index:04d}/shard_manifest.json"
        payload = (snapshot / shard["path"]).read_bytes()
        assert shard["sha256"] == sha256(payload).hexdigest()
        assert shard["bytes"] == len(payload)
        assert shard["sample_count"] == count
        shard_manifest = json.loads(payload)
        assert shard_manifest["sample_count"] == count
        assert len(shard_manifest["files"]) == count * 2
        assert shard_manifest["files"] == sorted(
            shard_manifest["files"], key=lambda entry: entry["path"]
        )
        for entry in shard_manifest["files"]:
            data = (snapshot / entry["path"]).read_bytes()
            assert entry["sha256"] == sha256(data).hexdigest()
            assert entry["bytes"] == len(data)
    for index, row in enumerate(rows(snapshot)):
        assert row["sample_id"] == f"synthetic-{index:06d}"
        prefix = f"shards/s{index // 5:04d}/{row['sample_id']}"
        assert row["paths"] == {
            "rgb": prefix + "/rgb.jpg",
            "labels": prefix + "/labels.npz",
        }
        assert row["source"] == "synthetic" and row["consent_ref"] is None
        assert {"hair", "glasses", "hat", "brows", "clothing", "meshes"} <= row[
            "accessories"
        ].keys()
        assert len(row["lighting"]["lights"]) in (1, 2, 3)
        assert isinstance(row["lighting"]["flash"]["enabled"], bool)
        assert "occluder_prob" in row["augment"]
        assert isinstance(row["params"]["blur_sigma_px"], float)
        assert row["params"]["blur_sigma_px"] >= 0.0
        assert np.isclose(
            row["params"]["exposure_gain"], 2.0 ** row["augment"]["exposure"]
        )
        assert row["landmarks_2d"]  # Reference points survive scene conversion.
        path = snapshot / row["paths"]["labels"]
        with zipfile.ZipFile(path) as archive:
            assert archive.namelist() == [
                name + ".npy"
                for name in (
                    "cam_normal",
                    "uv",
                    "depth",
                    "mask",
                    "region_seg",
                    "seg",
                    "occlusion",
                )
            ]
            assert all(
                member.date_time == (1980, 1, 1, 0, 0, 0)
                for member in archive.infolist()
            )
            assert all(
                member.compress_type == zipfile.ZIP_DEFLATED
                for member in archive.infolist()
            )
        with np.load(path, allow_pickle=False) as labels:
            assert labels["seg"].shape == labels["occlusion"].shape == (64, 64)
            assert labels["seg"].dtype == labels["occlusion"].dtype == np.uint8
            assert np.isin(labels["seg"], np.arange(len(SEG_CLASSES))).all()
            assert np.isin(labels["occlusion"], [0, 1]).all()
            assert not labels["mask"][labels["occlusion"].astype(bool)].any()


@pytest.mark.parametrize("target", ["rgb", "labels", "index", "shard"])
def test_single_byte_corruption_is_rejected(dataset, tmp_path, target):
    _, config, source = dataset
    snapshot = Path(shutil.copytree(source, tmp_path / source.name))
    relative = {
        **rows(snapshot)[0]["paths"],
        "index": "samples.jsonl",
        "shard": "shards/s0000/shard_manifest.json",
    }[target]
    path = snapshot / relative
    payload = path.read_bytes()
    path.write_bytes(bytes([payload[0] ^ 1]) + payload[1:])
    with pytest.raises(ValueError):
        verify_dataset(snapshot, config)


def test_samples_sha256_is_verified_even_with_updated_file_digest(dataset, tmp_path):
    _, config, source = dataset
    snapshot = Path(shutil.copytree(source, tmp_path / source.name))
    path = snapshot / "manifest.json"
    manifest = json.loads(path.read_bytes())
    manifest["samples_sha256"] = "0" * 64
    manifest.pop("version")
    manifest["version"] = sha256(_json_bytes(manifest)).hexdigest()
    path.write_bytes(_json_bytes(manifest))
    renamed = snapshot.with_name(manifest["version"])
    snapshot.rename(renamed)
    with pytest.raises(ValueError):
        verify_dataset(renamed, config)


def test_missing_extra_files_and_config_mismatch(dataset, tmp_path):
    _, config, source = dataset
    snapshot = Path(shutil.copytree(source, tmp_path / source.name))
    extra = snapshot / "shards" / "extra"
    extra.write_bytes(b"extra")
    with pytest.raises(ValueError):
        verify_dataset(snapshot, config)
    extra.unlink()
    (snapshot / rows(snapshot)[0]["paths"]["rgb"]).unlink()
    with pytest.raises(ValueError):
        verify_dataset(snapshot, config)
    for fields in ({"seed": 43}, {"version": 1}, {"shard_size": 4}):
        with pytest.raises(ValueError):
            verify_dataset(source, replace(config, **fields))


def test_existing_training_reader_loads_v2_and_m1_export_matches_channels(dataset):
    root, config, snapshot = dataset
    manifest, samples = load_synth_snapshot(snapshot)
    assert manifest == verify_dataset(snapshot, config)
    assert len(samples) == 12
    assert samples[-1].sample_id == "synthetic-000011"
    assert samples[-1].labels_path.is_file()
    output = root / "v2-m1.bin"
    export_m1_fixture(snapshot, output)
    train, validation = load_fixture(output)
    assert tuple(train.shape) == (9, 9, 64, 64)
    assert tuple(validation.shape) == (3, 9, 64, 64)
    ordered = sorted(
        samples, key=lambda sample: (sample.split != "train", sample.sample_id)
    )
    for actual, sample in zip(list(train.numpy()) + list(validation.numpy()), ordered):
        with Image.open(sample.rgb_path) as image:
            expected_rgb = np.asarray(image.convert("RGB"), dtype=np.float32) / 255
        with np.load(sample.labels_path, allow_pickle=False) as labels:
            expected = np.concatenate(
                (
                    expected_rgb,
                    labels["cam_normal"],
                    labels["uv"],
                    labels["mask"][..., None],
                ),
                axis=-1,
            )
        np.testing.assert_array_equal(actual, expected.transpose(2, 0, 1))


def test_v1_small_snapshot_keeps_pre_v2_digest(dataset):
    root, config, _ = dataset
    legacy = replace(config, version=1, samples=6, workers=2, shard_size=1)
    snapshot = generate_dataset(root / "v1", legacy)
    assert (
        snapshot.name
        == "fc2cdb25d72924a6fd4e4d60b429b52ca3af3b9eae5ec7f3573b043c0acacb80"
    )
    assert verify_dataset(snapshot, legacy)["schema_version"] == 1


def test_failed_shard_does_not_publish_partial_snapshot(dataset, tmp_path):
    _, config, _ = dataset
    store = tmp_path / "failed"
    with (
        patch(
            "ml.synth.pipeline._render_sample_v2",
            side_effect=RuntimeError("failed shard"),
        ),
        pytest.raises(RuntimeError, match="failed shard"),
    ):
        generate_dataset(store, config)
    assert list(store.iterdir()) == []


@pytest.mark.parametrize("option", ["--synth-version", "--version-v"])
def test_cli_supports_v2_workers_and_shard_size(dataset, tmp_path, option):
    _, config, _ = dataset
    result = subprocess.run(
        [
            sys.executable,
            "-m",
            "ml.synth.pipeline",
            "--nfm",
            str(config.nfm_path),
            "--topology",
            str(config.topology_path),
            "--store",
            str(tmp_path / "cli"),
            "--samples",
            "2",
            "--width",
            "64",
            "--height",
            "64",
            option,
            "2",
            "--workers",
            "2",
            "--shard-size",
            "1",
            "--verify",
        ],
        capture_output=True,
        check=True,
        text=True,
    )
    assert "RuntimeWarning" not in result.stderr
    snapshot = Path(result.stdout.splitlines()[-1])
    verify_dataset(
        snapshot, replace(config, samples=2, workers=2, shard_size=1, tex_size=512)
    )


@pytest.mark.parametrize(
    "fields",
    [
        {"version": 3},
        {"version": True},
        {"version": 2.0},
        {"workers": 0},
        {"workers": True},
        {"shard_size": -1},
        {"shard_size": 1.5},
    ],
)
def test_invalid_v2_configuration_is_rejected(dataset, fields):
    with pytest.raises(ValueError):
        replace(dataset[1], **fields)


def test_evaluate_mesh_with_local_nose_follows_head_rotation(dataset):
    _, config, _ = dataset
    asset = load_face_asset(config.nfm_path, config.topology_path)
    nose_params = {"projection_m": 0.005, "width_scale": 1.12}

    neutral_expected = apply_nose_variation(asset, evaluate_mesh(asset), nose_params)
    neutral_actual = evaluate_mesh_with_local_nose(asset, nose_params=nose_params)
    np.testing.assert_array_equal(
        neutral_actual.vertices_world, neutral_expected.vertices_world
    )
    np.testing.assert_array_equal(
        neutral_actual.normals_world, neutral_expected.normals_world
    )

    pose = np.zeros((len(asset.nfm.arrays["parents"]), 3), dtype=np.float64)
    pose[0] = [0.15, -0.3, 0.05]
    pose[1] = [0.0, np.pi / 2, 0.0]
    r_head = rodrigues(pose[0]) @ rodrigues(pose[1])

    base = evaluate_mesh(asset, pose=pose)
    projected = evaluate_mesh_with_local_nose(
        asset, pose=pose, nose_params={"projection_m": 0.005, "width_scale": 1.0}
    )
    tip_delta = projected.ref_points_world["nose_tip"] - base.ref_points_world["nose_tip"]
    np.testing.assert_allclose(tip_delta, 0.005 * r_head[:, 2], atol=1e-12)

    widened = evaluate_mesh_with_local_nose(
        asset, pose=pose, nose_params={"projection_m": 0.0, "width_scale": 1.15}
    )
    nose_id = asset.region_names.index("nose") + 1
    mask = asset.vertex_region_id == nose_id
    delta_local = (
        widened.vertices_world[:asset.vertex_count][mask]
        - base.vertices_world[:asset.vertex_count][mask]
    ) @ r_head
    np.testing.assert_allclose(delta_local[:, 1:], 0.0, atol=1e-12)
    assert np.any(np.abs(delta_local[:, 0]) > 1e-6)
    np.testing.assert_allclose(
        np.linalg.norm(widened.normals_world, axis=1), 1.0, atol=1e-6
    )


def test_resume_dir_recovers_partial_and_corrupted_shards_byte_identical(
    dataset, tmp_path
):
    _, config, snapshot = dataset
    resume_dir = tmp_path / "resume"
    store = tmp_path / "resumed-store"
    real_render = synth_pipeline._render_sample_v2

    def fail_on_second_shard(cfg, asset, envs, index):
        if index == 7:
            raise RuntimeError("interrupted shard 1")
        return real_render(cfg, asset, envs, index)

    with (
        patch.object(
            synth_pipeline, "_render_sample_v2", side_effect=fail_on_second_shard
        ),
        pytest.raises(RuntimeError, match="interrupted shard 1"),
    ):
        generate_dataset(store, config, resume_dir=resume_dir)
    assert list(store.iterdir()) == []

    # Shard 0 finished; shard 1 left a partial directory without shard_manifest.json.
    staging_dirs = list(resume_dir.iterdir())
    assert len(staging_dirs) == 1
    staging = staging_dirs[0]
    assert (staging / "content" / "shards" / "s0000" / "shard_manifest.json").is_file()
    assert (staging / "s0000.jsonl").is_file()
    assert (staging / "content" / "shards" / "s0001").is_dir()
    assert not (
        staging / "content" / "shards" / "s0001" / "shard_manifest.json"
    ).exists()

    seen_shards = []
    real_write_shard = synth_pipeline._write_shard_v2

    def tracked_write_shard(task):
        seen_shards.append(task[2])
        return real_write_shard(task)

    with patch.object(
        synth_pipeline, "_write_shard_v2", side_effect=tracked_write_shard
    ):
        resumed = generate_dataset(store, config, resume_dir=resume_dir)

    assert seen_shards == [1, 2]
    assert resumed.name == snapshot.name
    assert file_bytes(resumed) == file_bytes(snapshot)
    assert verify_dataset(resumed, config) == verify_dataset(snapshot, config)

    # Corrupt a completed shard inside resume_dir and ensure it is rebuilt cleanly.
    store2 = tmp_path / "resumed-store-2"
    resume_dir2 = tmp_path / "resume-2"

    def fail_on_shard_2(cfg, asset, envs, index):
        if index == 10:
            raise RuntimeError("interrupted shard 2")
        return real_render(cfg, asset, envs, index)

    with (
        patch.object(synth_pipeline, "_render_sample_v2", side_effect=fail_on_shard_2),
        pytest.raises(RuntimeError, match="interrupted shard 2"),
    ):
        generate_dataset(store2, config, resume_dir=resume_dir2)

    staging2 = next(resume_dir2.iterdir())
    corrupt_rgb = (
        staging2 / "content" / "shards" / "s0000" / "synthetic-000000" / "rgb.jpg"
    )
    payload = corrupt_rgb.read_bytes()
    corrupt_rgb.write_bytes(bytes([payload[0] ^ 1]) + payload[1:])

    rebuilt_shards = []

    def tracked_rebuild(task):
        rebuilt_shards.append(task[2])
        return real_write_shard(task)

    with patch.object(synth_pipeline, "_write_shard_v2", side_effect=tracked_rebuild):
        rebuilt = generate_dataset(store2, config, resume_dir=resume_dir2)

    assert rebuilt_shards == [0, 2]
    assert rebuilt.name == snapshot.name
    assert file_bytes(rebuilt) == file_bytes(snapshot)


def test_resume_dir_staging_lock_blocks_concurrent_writer_without_deleting_shards(
    dataset, tmp_path
):
    _, config, snapshot = dataset
    resume_dir = tmp_path / "resume-locked"
    store = tmp_path / "store-locked"
    real_render = synth_pipeline._render_sample_v2

    def fail_on_shard_1(cfg, asset, envs, index):
        if index == 7:
            raise RuntimeError("interrupted shard 1")
        return real_render(cfg, asset, envs, index)

    with (
        patch.object(synth_pipeline, "_render_sample_v2", side_effect=fail_on_shard_1),
        pytest.raises(RuntimeError, match="interrupted shard 1"),
    ):
        generate_dataset(store, config, resume_dir=resume_dir)

    staging = next(resume_dir.iterdir())
    shard0_manifest = staging / "content" / "shards" / "s0000" / "shard_manifest.json"
    shard0_sidecar = staging / "s0000.jsonl"
    assert shard0_manifest.is_file()
    assert shard0_sidecar.is_file()
    assert (staging / "resume_meta.json").is_file()

    with synth_pipeline._staging_lock(staging):
        with pytest.raises(RuntimeError, match="başka bir üretim süreci"):
            generate_dataset(store, config, resume_dir=resume_dir)
        assert shard0_manifest.is_file()
        assert shard0_sidecar.is_file()

    resumed = generate_dataset(store, config, resume_dir=resume_dir)
    assert resumed.name == snapshot.name
    assert file_bytes(resumed) == file_bytes(snapshot)


def test_resume_dir_code_fingerprint_change_invalidates_old_shards(
    dataset, tmp_path
):
    _, config, snapshot = dataset
    resume_dir = tmp_path / "resume-fp"
    store = tmp_path / "store-fp"
    real_render = synth_pipeline._render_sample_v2
    real_write_shard = synth_pipeline._write_shard_v2

    def fail_on_shard_1(cfg, asset, envs, index):
        if index == 7:
            raise RuntimeError("interrupted shard 1")
        return real_render(cfg, asset, envs, index)

    with (
        patch.object(synth_pipeline, "_render_sample_v2", side_effect=fail_on_shard_1),
        pytest.raises(RuntimeError, match="interrupted shard 1"),
    ):
        generate_dataset(store, config, resume_dir=resume_dir)

    seen_shards = []

    def tracked_write(task):
        seen_shards.append(task[2])
        return real_write_shard(task)

    with (
        patch.object(synth_pipeline, "_v2_code_fingerprint", return_value="0" * 64),
        patch.object(synth_pipeline, "_write_shard_v2", side_effect=tracked_write),
    ):
        resumed = generate_dataset(store, config, resume_dir=resume_dir)

    assert seen_shards == [0, 1, 2]
    assert resumed.name == snapshot.name
    assert file_bytes(resumed) == file_bytes(snapshot)

    # Corrupting/staling resume_meta.json in-place also purges cached shards.
    resume_dir2 = tmp_path / "resume-meta-stale"
    store2 = tmp_path / "store-meta-stale"
    with (
        patch.object(synth_pipeline, "_render_sample_v2", side_effect=fail_on_shard_1),
        pytest.raises(RuntimeError, match="interrupted shard 1"),
    ):
        generate_dataset(store2, config, resume_dir=resume_dir2)

    staging2 = next(resume_dir2.iterdir())
    meta_path = staging2 / "resume_meta.json"
    stale_meta = json.loads(meta_path.read_bytes())
    stale_meta["code_fingerprint"] = "f" * 64
    meta_path.write_bytes(_json_bytes(stale_meta))

    rebuilt_shards = []

    def tracked_rebuild(task):
        rebuilt_shards.append(task[2])
        return real_write_shard(task)

    with patch.object(synth_pipeline, "_write_shard_v2", side_effect=tracked_rebuild):
        rebuilt = generate_dataset(store2, config, resume_dir=resume_dir2)

    assert rebuilt_shards == [0, 1, 2]
    assert rebuilt.name == snapshot.name
    assert file_bytes(rebuilt) == file_bytes(snapshot)


@pytest.mark.parametrize("field", ["source", "split", "consent_ref"])
def test_resume_dir_rejects_corrupted_sidecar_row_and_rebuilds(
    dataset, tmp_path, field
):
    _, config, snapshot = dataset
    resume_dir = tmp_path / f"resume-sidecar-{field}"
    store = tmp_path / f"store-sidecar-{field}"
    real_render = synth_pipeline._render_sample_v2
    real_write_shard = synth_pipeline._write_shard_v2

    def fail_on_shard_2(cfg, asset, envs, index):
        if index == 10:
            raise RuntimeError("interrupted shard 2")
        return real_render(cfg, asset, envs, index)

    with (
        patch.object(synth_pipeline, "_render_sample_v2", side_effect=fail_on_shard_2),
        pytest.raises(RuntimeError, match="interrupted shard 2"),
    ):
        generate_dataset(store, config, resume_dir=resume_dir)

    staging = next(resume_dir.iterdir())
    sidecar_path = staging / "s0000.jsonl"
    sidecar_rows = [json.loads(line) for line in sidecar_path.read_bytes().splitlines()]
    if field == "source":
        sidecar_rows[0]["source"] = "photo"
    elif field == "split":
        sidecar_rows[0]["split"] = (
            "train" if sidecar_rows[0]["split"] == "validation" else "validation"
        )
    else:
        sidecar_rows[0]["consent_ref"] = "x"
    sidecar_path.write_bytes(b"".join(_json_bytes(row) for row in sidecar_rows))

    rebuilt_shards = []

    def tracked_rebuild(task):
        rebuilt_shards.append(task[2])
        return real_write_shard(task)

    with patch.object(synth_pipeline, "_write_shard_v2", side_effect=tracked_rebuild):
        rebuilt = generate_dataset(store, config, resume_dir=resume_dir)

    assert rebuilt_shards == [0, 2]
    assert rebuilt.name == snapshot.name
    assert file_bytes(rebuilt) == file_bytes(snapshot)


def test_resume_dir_lazy_loads_environments_only_when_shards_pending(
    dataset, tmp_path
):
    _, config, snapshot = dataset
    resume_dir = tmp_path / "resume-lazy-env"
    store = tmp_path / "store-lazy-env"

    with (
        patch.object(
            synth_pipeline,
            "_publish_content",
            side_effect=RuntimeError("interrupted publish"),
        ),
        pytest.raises(RuntimeError, match="interrupted publish"),
    ):
        generate_dataset(store, config, resume_dir=resume_dir)

    with patch.object(
        synth_pipeline,
        "_load_environments",
        side_effect=AssertionError("_load_environments should not be called"),
    ):
        resumed = generate_dataset(store, config, resume_dir=resume_dir)

    assert resumed.name == snapshot.name
    assert file_bytes(resumed) == file_bytes(snapshot)


def test_cli_supports_resume_dir(dataset, tmp_path):
    _, config, _ = dataset
    resume_dir = tmp_path / "cli-resume"
    store = tmp_path / "cli-store"
    result = subprocess.run(
        [
            sys.executable,
            "-m",
            "ml.synth.pipeline",
            "--nfm",
            str(config.nfm_path),
            "--topology",
            str(config.topology_path),
            "--store",
            str(store),
            "--samples",
            "4",
            "--width",
            "64",
            "--height",
            "64",
            "--synth-version",
            "2",
            "--shard-size",
            "2",
            "--resume-dir",
            str(resume_dir),
            "--verify",
        ],
        capture_output=True,
        check=True,
        text=True,
    )
    assert "RuntimeWarning" not in result.stderr
    snapshot = Path(result.stdout.splitlines()[-1])
    verify_dataset(snapshot, replace(config, samples=4, shard_size=2, tex_size=512))
