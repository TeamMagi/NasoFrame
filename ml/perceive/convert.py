"""MediaPipe ağlarını imzasız ONNX paketlerine ve TFLite parite verisine çevirir."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile


TASK_SHA256 = "64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff"
MODELS = (
    {
        "name": "face_detector",
        "source": "face_detector.tflite",
        "input": ("input", [1, 128, 128, 3]),
        "outputs": [("regressors", [1, 896, 16]), ("classificators", [1, 896, 1])],
        "scale": 1 / 127.5,
        "mean": [1, 1, 1],
    },
    {
        "name": "face_landmarker",
        "source": "face_landmarks_detector.tflite",
        "input": ("input_12", [1, 256, 256, 3]),
        "outputs": [
            ("Identity", [1, 1, 1, 1434]),
            ("Identity_1", [1, 1, 1, 1]),
            ("Identity_2", [1, 1]),
        ],
        "scale": 1 / 255,
        "mean": [0, 0, 0],
    },
)


def write_json(path, value):
    """JSON'u UTF-8 BOM'suz, LF satır sonlarıyla yazar."""
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2, allow_nan=False) + "\n",
                    encoding="utf-8", newline="\n")


def tensor_spec(name, shape):
    return {"name": name, "dtype": "f32", "shape": shape}


def convert_model(spec, source, out):
    """Dönüştürür; bütün giriş ve çıkışları ad, tür, boyut ve değerle doğrular."""
    import numpy as np
    import onnx
    import onnxruntime as ort
    import tensorflow as tf

    name = spec["name"]
    package = out / "packages" / name / "1.0.0"
    package.mkdir(parents=True, exist_ok=True)
    manifest_path = package / "manifest.json"
    # Başarısız yeniden üretim eski manifesti geçerliymiş gibi bırakmasın.
    manifest_path.unlink(missing_ok=True)
    model_path = package / f"{name}.onnx"
    result = subprocess.run(
        [sys.executable, "-m", "tf2onnx.convert", "--tflite", str(source),
         "--output", str(model_path), "--opset", "17"],
        capture_output=True, text=True, encoding="utf-8", errors="replace", check=False,
    )
    if result.returncode:
        raise RuntimeError(f"{name}: ONNX dönüşümü başarısız.\n{result.stderr[-6000:]}")
    model = onnx.load(str(model_path))
    for tensor in list(model.graph.input) + list(model.graph.output):
        dims = tensor.type.tensor_type.shape.dim
        if dims and (dims[0].dim_param or not dims[0].HasField("dim_value")):
            dims[0].ClearField("dim_param")
            dims[0].dim_value = 1
    onnx.checker.check_model(model)
    onnx.save(model, str(model_path))

    session = ort.InferenceSession(str(model_path), providers=["CPUExecutionProvider"])
    input_name, input_shape = spec["input"]
    expected_outputs = dict(spec["outputs"])
    inputs, outputs = session.get_inputs(), session.get_outputs()
    if len(inputs) != 1 or inputs[0].name != input_name:
        raise RuntimeError(f"{name}: ONNX giriş adları sözleşmeyle uyuşmuyor.")
    if inputs[0].type != "tensor(float)" or inputs[0].shape != input_shape:
        raise RuntimeError(f"{name}: ONNX giriş türü veya boyutu sözleşmeyle uyuşmuyor.")
    if len(outputs) != len(expected_outputs) or {o.name for o in outputs} != set(expected_outputs):
        raise RuntimeError(f"{name}: ONNX çıkış sayısı veya adları sözleşmeyle uyuşmuyor.")
    for output in outputs:
        if output.type != "tensor(float)" or output.shape != expected_outputs[output.name]:
            raise RuntimeError(f"{name}/{output.name}: ONNX çıkış türü veya boyutu hatalı.")

    interpreter = tf.lite.Interpreter(model_path=str(source), num_threads=1)
    interpreter.allocate_tensors()
    lite_inputs = interpreter.get_input_details()
    lite_outputs = interpreter.get_output_details()
    if (len(lite_inputs) != 1 or lite_inputs[0]["name"] != input_name
            or lite_inputs[0]["shape"].tolist() != input_shape
            or lite_inputs[0]["dtype"] != np.float32):
        raise RuntimeError(f"{name}: TFLite girişi sözleşmeyle uyuşmuyor.")
    if (len(lite_outputs) != len(expected_outputs)
            or {o["name"] for o in lite_outputs} != set(expected_outputs)):
        raise RuntimeError(f"{name}: TFLite çıkış sayısı veya adları uyuşmuyor.")
    rng = np.random.default_rng(1)
    x = rng.uniform(0, 1, size=input_shape).astype(np.float32)
    if name == "face_detector":
        x = x * 2 - 1
    interpreter.set_tensor(lite_inputs[0]["index"], x)
    interpreter.invoke()
    references = {}
    for detail in lite_outputs:
        ref = interpreter.get_tensor(detail["index"])
        if ref.dtype != np.float32 or list(ref.shape) != expected_outputs[detail["name"]]:
            raise RuntimeError(f"{name}/{detail['name']}: TFLite çıkış türü veya boyutu hatalı.")
        references[detail["name"]] = ref
    actual = session.run([o[0] for o in spec["outputs"]], {input_name: x})
    for (output_name, shape), value in zip(spec["outputs"], actual, strict=True):
        ref = references[output_name]
        if (list(value.shape) != shape or not np.isfinite(ref).all()
                or not np.isfinite(value).all()
                or np.any(np.abs(value - ref) > 1e-3 * (1 + np.abs(ref)))):
            raise RuntimeError(f"{name}/{output_name}: TFLite–ONNX paritesi sağlanamadı.")
        print(f"{name}/{output_name}: en büyük mutlak fark {np.max(np.abs(value - ref)):.6g}")

    network = out / "parity" / "network" / name
    network.mkdir(parents=True, exist_ok=True)
    x.astype("<f4").tofile(network / "input.bin")
    index = {"input": {"name": input_name, "file": "input.bin", "shape": input_shape},
             "outputs": []}
    for output_name, shape in spec["outputs"]:
        filename = f"{output_name}.bin"
        references[output_name].astype("<f4").tofile(network / filename)
        index["outputs"].append({"name": output_name, "file": filename, "shape": shape})
    write_json(network / "index.json", index)
    data = model_path.read_bytes()
    write_json(manifest_path, {
        "schema_version": 1, "name": name, "version": "1.0.0",
        "file": {"path": model_path.name, "sha256": hashlib.sha256(data).hexdigest(),
                 "size_bytes": len(data)},
        "inputs": [tensor_spec(input_name, input_shape)],
        "outputs": [tensor_spec(n, s) for n, s in spec["outputs"]],
        "preprocess": {"width": input_shape[2], "height": input_shape[1],
                       "color": "rgb", "layout": "nhwc", "pixel_scale": spec["scale"],
                       "mean": spec["mean"], "std": [1, 1, 1]},
        "license": {"code": "Apache-2.0", "weights": "Apache-2.0",
                    "training_data": "Google iç veri seti (model kartında ayrıntı yok)",
                    "attribution": "MediaPipe BlazeFace / Face Mesh V2, Google"},
        "encrypted": False,
    })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task", type=Path, required=True, help="MediaPipe task dosyası")
    parser.add_argument("--out", type=Path, required=True, help="Üretilecek çıktı dizini")
    args = parser.parse_args()
    try:
        data = args.task.read_bytes()
        if hashlib.sha256(data).hexdigest() != TASK_SHA256:
            raise ValueError("Task dosyasının SHA-256 özeti beklenen değerle uyuşmuyor.")
        args.out.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="naso-perceive-") as temporary:
            with zipfile.ZipFile(args.task) as archive:
                for spec in MODELS:
                    source = Path(temporary) / spec["source"]
                    source.write_bytes(archive.read(spec["source"]))
                    convert_model(spec, source, args.out)
        print(f"Model paketleri ve ağ parite referansları yazıldı: {args.out}")
    except Exception as exc:
        print(f"Hata: Model dönüşümü tamamlanamadı: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
