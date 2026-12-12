"""Export a trained M1 v1 checkpoint as a validated ONNX model package."""

from __future__ import annotations

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

import torch

from ml.export.package import (
    PackageSpec,
    build_contract_manifest,
    export_onnx_with_parity,
    resolve_template_metadata,
    write_model_package,
)
from ml.train.m1_v1_core import M1UNet, M1V1Inference
from ml.train.synth_dataset import SynthM1Dataset, load_synth_snapshot


def export_m1_v1(
    checkpoint: Path, out_root: Path, version: str, *, snapshot: Path | None = None,
    parity_samples: int = 8, fp16: bool = False,
) -> Path:
    """Export with dynamic batch and measure parity on validation or seeded inputs."""
    if parity_samples < 1:
        raise ValueError("parity_samples must be positive")
    saved = torch.load(checkpoint, map_location="cpu", weights_only=True)
    if saved.get("schema_version") != 2 or saved.get("arch") != "m1_unet_v1":
        raise ValueError("unsupported checkpoint schema_version or arch")
    config = saved["config"]
    size = config["size"]
    model = M1UNet(base=config["base"])
    model.load_state_dict(saved["state_dict"], strict=True)
    model = M1V1Inference(model).eval()

    manifest = None
    if snapshot is not None:
        manifest, samples = load_synth_snapshot(snapshot)
        validation = [sample for sample in samples if sample.split == "validation"]
        if not validation:
            raise ValueError("snapshot has no validation samples")
        dataset = SynthM1Dataset(validation, size=size, train=False, seed=saved["seed"])
        inputs = [dataset[i]["rgb"].unsqueeze(0) for i in range(min(parity_samples, len(dataset)))]
    else:
        generator = torch.Generator().manual_seed(saved["seed"])
        inputs = [torch.rand((1, 3, size, size), generator=generator) for _ in range(parity_samples)]

    template_source, attribution = resolve_template_metadata(manifest=manifest, checkpoint=saved)
    contract_manifest = build_contract_manifest(
        name="m1",
        version=version,
        inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, size, size]}],
        outputs=[
            {"name": "normal", "dtype": "f32", "shape": [None, 3, size, size]},
            {"name": "uv", "dtype": "f32", "shape": [None, 2, size, size]},
            {"name": "confidence", "dtype": "f32", "shape": [None, 1, size, size]},
        ],
        size=size,
        attribution=attribution,
    )

    names = ("normal", "uv", "confidence")
    axes = {name: {0: "batch"} for name in ("rgb", *names)}
    shape = lambda channels: ["B", channels, size, size]
    schema = {
        "inputs": {"rgb": {"shape": shape(3), "dtype": "float32", "range": [0, 1]}},
        "outputs": {
            "normal": {"shape": shape(3), "dtype": "float32", "range": [-1, 1],
                       "axis": "camera space; n_z < 0 faces the camera", "normalization": "unit vector"},
            "uv": {"shape": shape(2), "dtype": "float32", "range": [0, 1]},
            "confidence": {"shape": shape(1), "dtype": "float32", "range": [0, 1]},
        },
    }
    preprocess = {
        "crop": {"method": "compute_face_crop", "policy": "mask_first", "margin": 0.25, "padding": "edge"},
        "resize": {"size": [size, size], "interpolation": "bilinear"},
        "color": "RGB", "range": [0, 1], "dtype": "float32", "channel_order": "CHW",
    }
    with TemporaryDirectory(prefix="m1-export-") as tmp:
        onnx_path = Path(tmp) / "m1.onnx"
        common = {
            "module": model,
            "example_input": inputs[0],
            "input_names": ["rgb"],
            "output_names": names,
            "test_inputs": inputs[1:],
            "dynamic_axes": axes,
        }
        result = export_onnx_with_parity(out_onnx=onnx_path, **common)
        metrics = dict(saved["metrics"])
        metrics.update({"parity": result, "latency_ms": result["latency_ms"]})
        fp16_path = None
        if fp16:
            fp16_path = Path(tmp) / "m1_fp16.onnx"
            # FP16 mantissa has ~1e-3 relative precision; accumulated error across the
            # 256x256 U-Net combines with sigmoid boundary sensitivity (d(sigmoid)/dx = 0.25
            # near logit=0) and L2-normalized unit normal sensitivity (especially on low-norm
            # background/boundary pixels under CUDA half vs CPU ORT) on 5,023-vertex FLAME
            # silhouettes; UV stays tight at 2e-2.
            metrics["fp16_parity"] = export_onnx_with_parity(
                out_onnx=fp16_path, fp16=True,
                atol={"normal": 5e-2, "uv": 2e-2, "confidence": 5e-2}, **common
            )
        spec = PackageSpec(
            model_name="m1", version=version, dataset_version=saved["dataset_version"],
            seed=saved["seed"], io_schema=schema, preprocess=preprocess, metrics=metrics,
            extra_notes="M1 v1 yalnız sentetik veriyle eğitildi; gerçek fotoğrafta doğruluk ölçülmedi; GOR-10'da gerçek taramalarla ince ayar planlı",
            template_source=template_source,
            contract_manifest=contract_manifest,
        )
        return write_model_package(out_root, spec, onnx_path, fp16_path)


def main(argv: list[str] | None = None) -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkpoint", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--snapshot", type=Path)
    parser.add_argument("--parity-samples", type=int, default=8)
    parser.add_argument("--fp16", action="store_true")
    args = parser.parse_args(argv)
    print(export_m1_v1(args.checkpoint, args.out, args.version, snapshot=args.snapshot,
                       parity_samples=args.parity_samples, fp16=args.fp16))


if __name__ == "__main__":
    main()

