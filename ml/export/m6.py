"""Export an M6 checkpoint as a validated ONNX model package."""

import argparse
import math
from pathlib import Path
from tempfile import TemporaryDirectory

import torch

from ml.export.package import (
    PackageSpec,
    build_contract_manifest,
    export_onnx_with_parity,
    load_snapshot_manifest,
    resolve_template_metadata,
    write_model_package,
)
from ml.train.m6_core import POSE_CLASSES, QUALITY_CLASSES, M6Inference, M6Net
from ml.train.synth_dataset import SynthM6Dataset, load_synth_snapshot


def export_m6(
    checkpoint,
    out_root,
    version,
    *,
    snapshot: Path | None = None,
    parity_samples=16,
    fp16=False,
) -> Path:
    """Load an M6 checkpoint, check ONNX parity, and publish a model package."""
    if type(parity_samples) is not int or parity_samples < 1:
        raise ValueError("parity_samples must be a positive integer")
    data = torch.load(checkpoint, map_location="cpu", weights_only=True)
    if not isinstance(data, dict):
        raise TypeError("checkpoint must be a dictionary")
    required = {
        "schema_version", "arch", "config", "state_dict", "dataset_version", "seed",
        "epoch", "metrics", "pose_classes", "quality_classes", "class_counts",
    }
    if not required.issubset(data):
        raise ValueError(f"checkpoint missing fields: {sorted(required - data.keys())}")
    config = data["config"]
    if (type(data["schema_version"]) is not int or data["schema_version"] != 1
            or data["arch"] != M6Net.arch or not isinstance(config, dict)
            or type(config.get("size")) is not int or config["size"] <= 0
            or not isinstance(data["state_dict"], dict)
            or not isinstance(data["dataset_version"], str) or not data["dataset_version"]
            or type(data["seed"]) is not int or type(data["epoch"]) is not int
            or not isinstance(data["metrics"], dict)
            or not isinstance(data["class_counts"], dict)):
        raise ValueError("invalid M6 checkpoint metadata")
    if data["pose_classes"] != list(POSE_CLASSES) or data["quality_classes"] != list(QUALITY_CLASSES):
        raise ValueError("checkpoint class lists do not match M6 classes")

    size = config["size"]
    manifest = None
    samples = None
    if snapshot is not None:
        snapshot_path = Path(snapshot)
        if snapshot_path.is_dir() and (snapshot_path / "samples.jsonl").is_file():
            manifest, snapshot_samples = load_synth_snapshot(snapshot_path)
            validation = [s for s in snapshot_samples if s.split == "validation"]
            if not validation:
                raise ValueError("snapshot has no validation samples")
            dataset = SynthM6Dataset(
                validation,
                size=size,
                train=False,
                seed=data["seed"],
                label_fn=lambda _s, _m: (0, 0),
                quality_augmentation=False,
            )
            samples = [
                dataset[i]["rgb"].unsqueeze(0)
                for i in range(min(parity_samples, len(dataset)))
            ]
        else:
            manifest = load_snapshot_manifest(snapshot_path)
    template_source, attribution = resolve_template_metadata(manifest=manifest, checkpoint=data)
    contract_manifest = build_contract_manifest(
        name="m6",
        version=version,
        inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, size, size]}],
        outputs=[
            {"name": "pose_probs", "dtype": "f32", "shape": [None, 6]},
            {"name": "quality_probs", "dtype": "f32", "shape": [None, 4]},
        ],
        size=size,
        attribution=attribution,
    )
    model = M6Net()
    model.load_state_dict(data["state_dict"], strict=True)
    inference = M6Inference(model).eval()
    if samples is None:
        generator = torch.Generator().manual_seed(data["seed"])
        samples = [torch.rand(1, 3, size, size, generator=generator) for _ in range(parity_samples)]
    axes = {name: {0: "batch"} for name in ("rgb", "pose_probs", "quality_probs")}
    io_schema = {
        "inputs": {"rgb": {"shape": ["B", 3, size, size], "dtype": "float32"}},
        "outputs": {
            "pose_probs": {"shape": ["B", 6], "dtype": "float32", "meaning": "probability", "classes": list(POSE_CLASSES)},
            "quality_probs": {"shape": ["B", 4], "dtype": "float32", "meaning": "probability", "classes": list(QUALITY_CLASSES)},
        },
        "capture_contract_mapping": {
            "pose": {
                "basal": "basal",
                "frontal": "front",
                "left_3_4": "left_oblique",
                "right_3_4": "right_oblique",
                "left_profile": "left_profile",
                "right_profile": "right_profile",
            },
            "quality": {
                "acceptable": None,
                "blurry": "blurry",
                "overexposed": "too_bright",
                "underexposed": "too_dark",
            },
        },
    }
    preprocess = {
        "face_crop": {
            "method": "compute_face_crop",
            "policy": "mask_first",
            "margin": 0.25,
            "padding": "edge",
        },
        "size": size,
        "resize": {"size": [size, size], "interpolation": "bilinear"},
        "color_space": "RGB",
        "range": [0, 1],
        "dtype": "float32",
        "channel_order": "CHW",
        "left_right_definition": "left_* = kamera kişinin sol tarafında",
    }
    pose_accuracy = data["metrics"].get("pose_accuracy")
    if (
        isinstance(pose_accuracy, (int, float))
        and not isinstance(pose_accuracy, bool)
        and math.isfinite(pose_accuracy)
    ):
        pose_note = f"sentetik doğrulama poz doğruluğu {pose_accuracy:.4f}"
    else:
        pose_note = "sentetik doğrulama poz doğruluğu raporlanmadı"
    with TemporaryDirectory(prefix="m6-export-") as directory:
        onnx = Path(directory) / "m6.onnx"
        result = export_onnx_with_parity(
            inference, samples[0], ["rgb"], ["pose_probs", "quality_probs"],
            onnx, samples[1:], dynamic_axes=axes, atol=1e-5,
        )
        metrics = dict(data["metrics"])
        metrics.update({"class_counts": data["class_counts"], **result})
        fp16_path = None
        if fp16:
            fp16_path = Path(directory) / "m6_fp16.onnx"
            metrics["fp16_export"] = export_onnx_with_parity(
                inference, samples[0], ["rgb"], ["pose_probs", "quality_probs"],
                fp16_path, samples[1:], dynamic_axes=axes, fp16=True, atol=1e-2,
            )
        spec = PackageSpec(
            model_name="m6", version=version, dataset_version=data["dataset_version"],
            seed=data["seed"], io_schema=io_schema, preprocess=preprocess, metrics=metrics,
            extra_notes="M6 v2 yalnız sentetik; açı sınıfları kamera konumundan türetildi; kalite sınıfları kontrollü artırmayla; "
                        f"gerçek çekimde doğrulanmadı. {pose_note}; eşik/etiket dengesi ayrıca ayarlanmalı",
            template_source=template_source,
            contract_manifest=contract_manifest,
        )
        return write_model_package(out_root, spec, onnx, fp16_onnx=fp16_path)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkpoint", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--snapshot", type=Path)
    parser.add_argument("--parity-samples", type=int, default=16)
    parser.add_argument("--fp16", action="store_true")
    args = parser.parse_args(argv)
    print(
        export_m6(
            args.checkpoint,
            args.out,
            args.version,
            snapshot=args.snapshot,
            parity_samples=args.parity_samples,
            fp16=args.fp16,
        )
    )


if __name__ == "__main__":
    main()
