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

from ml.facemodel.nfm import read_nfm
from ml.synth import SynthConfig, generate_dataset, verify_dataset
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
