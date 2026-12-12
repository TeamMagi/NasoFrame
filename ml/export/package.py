"""Validated ONNX exports and atomic, synthetic-only model packages."""

import copy
import hashlib
import json
import math
import os
import re
import shutil
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter

import numpy as np
import torch
from torch import nn

FLAME_VERTEX_COUNT = 5023


@dataclass
class PackageSpec:
    model_name: str
    version: str
    dataset_version: str
    seed: int
    io_schema: dict
    preprocess: dict
    metrics: dict
    extra_notes: str = ""
    template_source: str = "sentetik (belirtilmedi)"
    contract_manifest: dict | None = None


def load_snapshot_manifest(snapshot: str | Path) -> Mapping:
    """Read a snapshot manifest JSON object from a snapshot directory or file."""
    path = Path(snapshot)
    manifest_path = path if path.is_file() else path / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not isinstance(manifest, Mapping):
        raise ValueError("snapshot manifest must be a JSON object")  # noqa: TRY004
    return manifest


def _extract_vertex_count(source: Mapping | None) -> int | None:
    if not isinstance(source, Mapping):
        return None
    model = source.get("model")
    config = source.get("config")
    for candidate in (
        model.get("vertex_count") if isinstance(model, Mapping) else None,
        source.get("vertex_count"),
        config.get("vertex_count") if isinstance(config, Mapping) else None,
        source.get("template_vertex_count"),
    ):
        if type(candidate) is int and candidate > 0:
            return candidate
    nested = source.get("manifest")
    if isinstance(nested, Mapping):
        nested_model = nested.get("model")
        for candidate in (
            nested_model.get("vertex_count")
            if isinstance(nested_model, Mapping)
            else None,
            nested.get("vertex_count"),
        ):
            if type(candidate) is int and candidate > 0:
                return candidate
    return None


def resolve_template_metadata(
    manifest: Mapping | None = None,
    checkpoint: Mapping | None = None,
) -> tuple[str, str | None]:
    """Return (template_source, license_attribution) from snapshot or checkpoint metadata."""
    vertex_count = _extract_vertex_count(manifest)
    if vertex_count is None:
        vertex_count = _extract_vertex_count(checkpoint)
    if vertex_count == FLAME_VERTEX_COUNT:
        return (
            "FLAME 2023 Open (5023 köşe, CC-BY-4.0)",
            "FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
        )
    if vertex_count is not None:
        return (
            f"sentetik fikstür ({vertex_count} köşe; FLAME 2023 Open değil)",
            None,
        )
    return ("sentetik (şablon köşe sayısı kaydedilmedi)", None)


def build_contract_manifest(
    *,
    name: str,
    version: str,
    inputs: list[dict],
    outputs: list[dict],
    size: int,
    attribution: str | None,
) -> dict:
    """Build a ModelManifest dictionary aligned with crates/contracts/src/model.rs."""
    return {
        "schema_version": 1,
        "name": name,
        "version": version,
        "file": {"path": f"{name}.onnx", "sha256": "0" * 64, "size_bytes": 0},
        "inputs": inputs,
        "outputs": outputs,
        "preprocess": {
            "width": size,
            "height": size,
            "color": "rgb",
            "layout": "nchw",
            "pixel_scale": 1.0 / 255.0,
            "mean": [0.0, 0.0, 0.0],
            "std": [1.0, 1.0, 1.0],
        },
        "license": {
            "code": "NasoFrame-Proprietary",
            "weights": "NasoFrame-Proprietary",
            "training_data": "sentetik",
            "attribution": attribution,
        },
        "encrypted": False,
    }


def _is_finite_real(value) -> bool:
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(value)
    )


def _validate_contract_manifest(manifest: Mapping, spec: PackageSpec) -> None:
    """Validate ModelManifest fields against crates/contracts/src/model.rs invariants."""
    if type(manifest.get("schema_version")) is not int or manifest["schema_version"] != 1:
        raise ValueError("contract_manifest.schema_version must be 1")
    if manifest.get("name") != spec.model_name:
        raise ValueError("contract_manifest.name must match spec.model_name")
    if manifest.get("version") != spec.version:
        raise ValueError("contract_manifest.version must match spec.version")
    if manifest.get("encrypted") is not False:
        raise ValueError("contract_manifest.encrypted must be False")
    for field in ("inputs", "outputs"):
        tensors = manifest.get(field)
        if not isinstance(tensors, list) or not tensors:
            raise ValueError(f"contract_manifest.{field} must be a non-empty list")
        for index, tensor in enumerate(tensors):
            if not isinstance(tensor, Mapping):
                raise ValueError(  # noqa: TRY004
                    f"contract_manifest.{field}[{index}] must be a mapping"
                )
            tensor_name = tensor.get("name")
            if not isinstance(tensor_name, str) or not tensor_name:
                raise ValueError(
                    f"contract_manifest.{field}[{index}].name must be a non-empty str"
                )
            if tensor.get("dtype") not in {"f32", "f16", "u8", "i64"}:
                raise ValueError(f"contract_manifest.{field}[{index}].dtype is invalid")
            shape = tensor.get("shape")
            if not isinstance(shape, list) or not shape:
                raise ValueError(
                    f"contract_manifest.{field}[{index}].shape must be a non-empty list"
                )
            if not all(dim is None or (type(dim) is int and dim > 0) for dim in shape):
                raise ValueError(
                    f"contract_manifest.{field}[{index}].shape elements must be None or positive int"
                )
    preprocess = manifest.get("preprocess")
    if not isinstance(preprocess, Mapping):
        raise ValueError(  # noqa: TRY004
            "contract_manifest.preprocess must be a mapping"
        )
    for dim in ("width", "height"):
        value = preprocess.get(dim)
        if type(value) is not int or value <= 0:
            raise ValueError(f"contract_manifest.preprocess.{dim} must be a positive int")
    if preprocess.get("color") not in {"rgb", "bgr"}:
        raise ValueError("contract_manifest.preprocess.color must be 'rgb' or 'bgr'")
    if preprocess.get("layout") not in {"nchw", "nhwc"}:
        raise ValueError("contract_manifest.preprocess.layout must be 'nchw' or 'nhwc'")
    if not _is_finite_real(preprocess.get("pixel_scale")):
        raise ValueError("contract_manifest.preprocess.pixel_scale must be finite")
    for field in ("mean", "std"):
        values = preprocess.get(field)
        if (
            not isinstance(values, Sequence)
            or isinstance(values, (str, bytes, bytearray))
            or len(values) != 3
            or not all(_is_finite_real(item) for item in values)
        ):
            raise ValueError(
                f"contract_manifest.preprocess.{field} must be 3 finite numbers"
            )
    if any(item == 0 for item in preprocess["std"]):
        raise ValueError("contract_manifest.preprocess.std must be nonzero")
    license_info = manifest.get("license")
    if not isinstance(license_info, Mapping):
        raise ValueError(  # noqa: TRY004
            "contract_manifest.license must be a mapping"
        )
    for field in ("code", "weights", "training_data"):
        value = license_info.get(field)
        if not isinstance(value, str) or not value:
            raise ValueError(
                f"contract_manifest.license.{field} must be a non-empty str"
            )
    attribution = license_info.get("attribution")
    if attribution is not None and not isinstance(attribution, str):
        raise ValueError("contract_manifest.license.attribution must be None or str")


def _outputs(value) -> tuple[torch.Tensor, ...]:
    if isinstance(value, torch.Tensor):
        return (value,)
    if isinstance(value, Mapping):
        value = value.values()
    return tuple(tensor for item in value for tensor in _outputs(item))


class _FP16Inference(nn.Module):
    def __init__(self, model: nn.Module):
        super().__init__()
        self.model = model.half()

    def forward(self, *inputs):
        outputs = self.model(*(value.half() for value in inputs))
        return tuple(value.float() for value in _outputs(outputs))


class _FlatInference(nn.Module):
    def __init__(self, model: nn.Module):
        super().__init__()
        self.model = model

    def forward(self, *inputs):
        return _outputs(self.model(*inputs))


def _fp32_io_casts(path: Path) -> None:
    """Wrap a half TorchScript export without executing half CPU operators."""
    import onnx

    model = onnx.load(str(path))
    graph = model.graph
    names = {name for node in graph.node for name in (*node.input, *node.output)}
    names.update(value.name for value in (*graph.input, *graph.output))
    for value in (*graph.input, *graph.output):
        internal = value.name + "_fp16"
        while internal in names:
            internal += "_"
        names.add(internal)
        is_input = any(value.name == item.name for item in graph.input)
        for node in graph.node:
            for fields in (node.input, node.output):
                for index, name in enumerate(fields):
                    if name == value.name:
                        fields[index] = internal
        for item in (*graph.value_info, *graph.initializer):
            if item.name == value.name:
                item.name = internal
        value.type.tensor_type.elem_type = onnx.TensorProto.FLOAT
        if is_input:
            cast = onnx.helper.make_node(
                "Cast", [value.name], [internal], to=onnx.TensorProto.FLOAT16
            )
            graph.node.insert(0, cast)
        else:
            cast = onnx.helper.make_node(
                "Cast", [internal], [value.name], to=onnx.TensorProto.FLOAT
            )
            graph.node.append(cast)
    onnx.save(model, str(path))


def _inputs(value, names: Sequence[str]) -> tuple[torch.Tensor, ...]:
    if isinstance(value, torch.Tensor):
        result = (value,)
    elif isinstance(value, Mapping):
        if set(value) != set(names):
            raise ValueError("input mapping must match input_names")
        result = tuple(value[name] for name in names)
    else:
        result = tuple(value)
    if len(result) != len(names) or not all(
        isinstance(item, torch.Tensor) and item.dtype == torch.float32
        for item in result
    ):
        raise ValueError("each named input must be a float32 tensor")
    return tuple(item.detach().cpu().contiguous() for item in result)


def _half_unsupported(error: RuntimeError) -> bool:
    message = str(error).lower()
    return ("half" in message or "float16" in message) and any(
        word in message for word in ("not implemented", "not supported", "unsupported")
    )


def _reference(model, inputs, fp16):
    """Return CPU outputs, or an explicit reason if CPU half kernels are absent."""
    try:
        return _outputs(model(*inputs)), "cpu", None
    except RuntimeError as error:
        if not fp16 or not _half_unsupported(error):
            raise
        if not torch.cuda.is_available():
            return None, None, str(error)
        gpu_model = copy.deepcopy(model).cuda()
        outputs = _outputs(gpu_model(*(value.cuda() for value in inputs)))
        return outputs, "cuda", None


def export_onnx_with_parity(
    module: nn.Module,
    example_input,
    input_names: Sequence[str],
    output_names: Sequence[str],
    out_onnx: str | Path,
    test_inputs: Iterable,
    dynamic_axes=None,
    fp16: bool = False,
    atol: float | Mapping[str, float] | None = None,
    *,
    warmup: int = 5,
    repeats: int = 30,
) -> dict:
    """Export opset 17, check every output and benchmark batch-one ORT inference.

    Inputs are FP32 tensors, positional tuples, or mappings of input names. Each
    item of ``test_inputs`` is one such call. The example is always checked too.
    ``latency_ms`` is keyed by provider, with median/p95, warmup and repeat counts;
    session.run includes host/device transfers. Use a batch-one example, or a
    dynamic batch axis, for the latency probe. FP16's default tolerance is 1e-2.
    A tolerance mapping must contain exactly one finite nonnegative value per output.
    The caller's module, device, dtype and training flags are never changed.
    ``parity`` reports checked/skipped status and the PyTorch reference device;
    missing half kernels may skip parity, but never produce a false zero error.
    Publication replaces out_onnx atomically only after all checks pass.
    """
    import onnx
    import onnxruntime as ort

    input_names, output_names = tuple(input_names), tuple(output_names)
    if (
        not input_names
        or not output_names
        or any(len(set(names)) != len(names) for names in (input_names, output_names))
    ):
        raise ValueError("input and output names must be nonempty and unique")
    if atol is None:
        default_atol = 1e-2 if fp16 else 1e-4
        tolerances = dict.fromkeys(output_names, default_atol)
    elif isinstance(atol, Mapping):
        if set(atol) != set(output_names):
            raise ValueError("atol mapping must match output_names")
        tolerances = dict(atol)
    else:
        tolerances = dict.fromkeys(output_names, atol)
    if any(
        isinstance(value, bool) or not math.isfinite(value) or value < 0
        for value in tolerances.values()
    ):
        raise ValueError("atol must be finite and nonnegative")
    if warmup < 0 or repeats < 1:
        raise ValueError("warmup must be nonnegative and repeats must be positive")
    example = _inputs(example_input, input_names)
    model = copy.deepcopy(module).cpu().float().eval()
    if fp16:
        model = _FP16Inference(model).eval()
    destination = Path(out_onnx)
    destination.parent.mkdir(parents=True, exist_ok=True)
    errors = dict.fromkeys(output_names, 0.0)
    parity = {"status": "checked", "reference_device": "cpu"}
    latency = {}
    providers = ["CPUExecutionProvider"]
    if "CUDAExecutionProvider" in ort.get_available_providers():
        providers.append("CUDAExecutionProvider")

    with TemporaryDirectory(prefix=".onnx-", dir=destination.parent) as folder:
        candidate = Path(folder) / "model.onnx"
        with torch.inference_mode():
            # Tracing also needs working half kernels, so choose CUDA if needed.
            _, reference_device, skip_reason = _reference(model, example, fp16)
            export_model, export_example = model, example
            scripted_half = fp16 and skip_reason is not None
            if reference_device == "cuda":
                export_model = copy.deepcopy(model).cuda()
                export_example = tuple(value.cuda() for value in example)
            elif scripted_half:
                # Trace in FP32, then convert the copied ScriptModule weights.
                # Exporting its graph does not execute unavailable CPU kernels.
                trace_model = _FlatInference(copy.deepcopy(module).cpu().float().eval())
                export_model = torch.jit.trace(trace_model, example).half()
                export_example = tuple(value.half() for value in example)
            torch.onnx.export(
                export_model,
                export_example,
                str(candidate),
                input_names=list(input_names),
                output_names=list(output_names),
                dynamic_axes=dynamic_axes,
                opset_version=17,
                dynamo=False,
                external_data=False,
            )
            if scripted_half:
                _fp32_io_casts(candidate)
            onnx.checker.check_model(str(candidate), full_check=True)
            options = ort.SessionOptions()
            options.intra_op_num_threads = 1
            options.inter_op_num_threads = 1
            sessions = {}
            provider_errors = {provider: dict(errors) for provider in providers}
            for provider in providers:
                session = ort.InferenceSession(
                    str(candidate), sess_options=options, providers=[provider]
                )
                if provider not in session.get_providers():
                    raise RuntimeError(
                        f"requested ORT provider unavailable: {provider}"
                    )
                sessions[provider] = session

            def check(inputs):
                expected, device, reason = _reference(model, inputs, fp16)
                if expected is None:
                    parity.update(
                        status="skipped", reference_device=None, reason=reason
                    )
                elif len(expected) != len(output_names):
                    raise ValueError("output_names must match every model output")
                elif device == "cuda" and parity["status"] != "skipped":
                    parity["reference_device"] = "cuda"
                feeds = {
                    name: value.numpy()
                    for name, value in zip(input_names, inputs, strict=True)
                }
                for provider, session in sessions.items():
                    actual = session.run(list(output_names), feeds)
                    if expected is None:
                        for name, predicted in zip(output_names, actual, strict=True):
                            if not np.isfinite(predicted).all():
                                raise ValueError(
                                    f"invalid ONNX output: {provider}/{name}"
                                )
                        continue
                    for name, reference, predicted in zip(
                        output_names, expected, actual, strict=True
                    ):
                        reference = reference.detach().cpu().numpy()
                        if reference.shape != predicted.shape or not (
                            np.isfinite(reference).all()
                            and np.isfinite(predicted).all()
                        ):
                            raise ValueError(f"invalid ONNX output: {provider}/{name}")
                        error = float(
                            np.max(
                                np.abs(
                                    predicted.astype(np.float64)
                                    - reference.astype(np.float64)
                                ),
                                initial=0.0,
                            )
                        )
                        tolerance = tolerances[name]
                        if error > tolerance:
                            raise ValueError(
                                f"ONNX parity failed: {provider}/{name}: {error} > {tolerance}"
                            )
                        errors[name] = max(errors[name], error)
                        provider_errors[provider][name] = max(
                            provider_errors[provider][name], error
                        )

            check(example)
            for sample in test_inputs:
                check(_inputs(sample, input_names))
            probe = {
                name: value[:1].numpy() if value.ndim else value.numpy()
                for name, value in zip(input_names, example, strict=True)
            }
            for provider, session in sessions.items():
                for _ in range(warmup):
                    session.run(list(output_names), probe)
                times = []
                for _ in range(repeats):
                    start = perf_counter()
                    session.run(list(output_names), probe)
                    times.append((perf_counter() - start) * 1000)
                latency[provider] = {
                    "median": float(np.median(times)),
                    "p95": float(np.percentile(times, 95)),
                    "warmup": warmup,
                    "repeats": repeats,
                    "batch_size": 1,
                }
            sessions.clear()
        if parity["status"] == "skipped":
            errors = dict.fromkeys(output_names)
            provider_errors = {
                provider: dict.fromkeys(output_names) for provider in providers
            }
        os.replace(candidate, destination)
    return {
        "max_abs_error": errors,
        "latency_ms": latency,
        "providers": providers,
        "fp16": fp16,
        "opset": 17,
        "parity": parity,
        "max_abs_error_by_provider": provider_errors,
    }


def _json(value) -> str:
    return json.dumps(value, ensure_ascii=False, indent=2, allow_nan=False) + "\n"


def _model_card(spec: PackageSpec) -> str:
    rows = []
    for name, value in spec.metrics.items():
        if name == "latency_ms":
            continue
        rendered = json.dumps(value, ensure_ascii=False, allow_nan=False)
        rows.append(f"| {name} | {rendered.replace('|', '&#124;')} |")
    metrics = "\n".join(rows) or "| — | Henüz raporlanmadı |"
    latency = spec.metrics.get("latency_ms", "Henüz ölçülmedi")
    return f"""# Model kartı: {spec.model_name}

## Model adı ve sürüm
Model: {spec.model_name}; sürüm: {spec.version}; tohum: {spec.seed}.

## Amaç
NasoFrame çevrimdışı eğitim hattında üretilen {spec.model_name} modelinin
ONNX çıkarımı; kesin görev ve tensör sözleşmesi giriş/çıkış şemasındadır.

## Giriş/çıkış
```json
{_json(spec.io_schema).rstrip()}
```

## Ön işleme
```json
{_json(spec.preprocess).rstrip()}
```

## Eğitim verisi
yalnız sentetik; veri sürümü {spec.dataset_version}; gerçek kişi verisi yok.

## Lisanslar
- Kod: proje lisansı.
- PyTorch: BSD-3-Clause (BSD-3).
- ONNX: Apache-2.0.
- ONNX Runtime (ORT): MIT.
- Şablon geometrisi: {spec.template_source}.

## Metrikler
| Metrik | Değer |
|---|---|
{metrics}

## Gecikme
Sağlayıcı bazında medyan/p95 (ms), ısınma ve tekrar sayısı:
```json
{_json(latency).rstrip()}
```

## Bilinen sınırlar
- Sentetik→gerçek alan farkı; gerçek görüntülerde başarı doğrulanmamıştır.
- Sentetik eğitim kapsamı, poz/ışık çeşitliliği ve örtülmeler.

## Ek notlar
{spec.extra_notes or "Yok."}
"""


def write_model_package(
    out_root: str | Path,
    spec: PackageSpec,
    onnx_path: str | Path,
    fp16_onnx: str | Path | None = None,
) -> Path:
    """Publish a new version by directory rename; never replace an existing one.

    package.json inventories every payload file, excluding itself (a manifest
    cannot include its own checksum). No model or data files are uploaded.
    """
    for name in (spec.model_name, spec.version):
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", name) or name.endswith("."):
            raise ValueError("model_name and version must be safe path components")
    parent = Path(out_root) / spec.model_name
    destination = parent / spec.version
    if destination.exists() or destination.is_symlink():
        raise FileExistsError(f"model version already exists: {destination}")
    parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".package-", dir=parent) as folder:
        candidate = Path(folder) / "payload"
        candidate.mkdir()
        packaged_onnx = candidate / f"{spec.model_name}.onnx"
        shutil.copyfile(onnx_path, packaged_onnx)
        if fp16_onnx is not None:
            shutil.copyfile(fp16_onnx, candidate / f"{spec.model_name}_fp16.onnx")
        for name, value in (
            ("io_schema.json", spec.io_schema),
            ("preprocess.json", spec.preprocess),
            ("metrics.json", spec.metrics),
        ):
            (candidate / name).write_text(_json(value), encoding="utf-8", newline="\n")
        if spec.contract_manifest is not None:
            if not isinstance(spec.contract_manifest, Mapping):
                raise TypeError("contract_manifest must be a mapping")
            manifest = copy.deepcopy(dict(spec.contract_manifest))
            _validate_contract_manifest(manifest, spec)
            with packaged_onnx.open("rb") as stream:
                onnx_sha256 = hashlib.file_digest(stream, "sha256").hexdigest()
            manifest["file"] = {
                "path": f"{spec.model_name}.onnx",
                "sha256": onnx_sha256,
                "size_bytes": packaged_onnx.stat().st_size,
            }
            (candidate / "manifest.json").write_text(
                _json(manifest), encoding="utf-8", newline="\n"
            )
        (candidate / "MODEL_CARD.md").write_text(
            _model_card(spec), encoding="utf-8", newline="\n"
        )
        files = []
        for path in sorted(candidate.iterdir(), key=lambda path: path.name):
            with path.open("rb") as stream:
                checksum = hashlib.file_digest(stream, "sha256").hexdigest()
            files.append(
                {"path": path.name, "sha256": checksum, "bytes": path.stat().st_size}
            )
        (candidate / "package.json").write_text(
            _json(
                {
                    "model_name": spec.model_name,
                    "version": spec.version,
                    "files": files,
                    "created_by": "nasoframe.ml.export.package.v1",
                }
            ),
            encoding="utf-8",
            newline="\n",
        )
        # Windows rename refuses existing targets; on POSIX even an empty target
        # must be rejected by the explicit check immediately before publication.
        if destination.exists() or destination.is_symlink():
            raise FileExistsError(f"model version already exists: {destination}")
        candidate.rename(destination)
    return destination
