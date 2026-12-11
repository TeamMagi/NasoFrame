"""Export the M1 prototype and check it against PyTorch on synthetic frames."""

import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np
import onnxruntime as ort
import torch
from torch import nn

from ml.train.m1 import M1, load_fixture

_OUTPUT_NAMES = ("normal", "uv", "confidence")


class M1Inference(nn.Module):
    def __init__(self, model: M1):
        super().__init__()
        self.model = model

    def forward(self, rgb: torch.Tensor):
        normal, uv, logits = self.model(rgb)
        return normal, uv, logits.sigmoid()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkpoint", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.out.exists():
        parser.error("--out must be a new ONNX file")

    torch.set_num_threads(2)
    checkpoint = torch.load(args.checkpoint, weights_only=True, map_location="cpu")
    if checkpoint.get("schema_version") != 1:
        raise ValueError("unsupported M1 checkpoint schema")
    model = M1()
    model.load_state_dict(checkpoint["state_dict"])
    inference = M1Inference(model).eval()
    _, validation = load_fixture(args.fixture)
    rgb = validation[:1, :3].contiguous()

    args.out.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=args.out.parent) as folder:
        candidate = Path(folder) / "m1.onnx"
        torch.onnx.export(
            inference,
            (rgb,),
            candidate,
            input_names=["rgb"],
            output_names=list(_OUTPUT_NAMES),
            opset_version=17,
            dynamo=False,
        )
        session = ort.InferenceSession(
            str(candidate), providers=["CPUExecutionProvider"]
        )
        errors = dict.fromkeys(_OUTPUT_NAMES, 0.0)
        with torch.inference_mode():
            for sample in validation[:, :3].split(1):
                expected = inference(sample)
                actual = session.run(
                    list(_OUTPUT_NAMES), {"rgb": sample.contiguous().numpy()}
                )
                for key, reference, predicted in zip(
                    _OUTPUT_NAMES, expected, actual, strict=True
                ):
                    np.testing.assert_allclose(
                        predicted, reference.numpy(), atol=1e-5, rtol=1e-5
                    )
                    errors[key] = max(
                        errors[key],
                        float(np.max(np.abs(predicted - reference.numpy()))),
                    )
        args.out.hardlink_to(candidate)
    print(json.dumps({"checked_frames": len(validation), "max_abs_error": errors}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
