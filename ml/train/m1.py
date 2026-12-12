"""Train an M1 dense-prior prototype on labeled synthetic raster samples."""

import argparse
import json
import struct
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

_HEADER = struct.Struct("<8sIIII")
_CHANNELS = 9


class M1(nn.Module):
    """RGB `[B, 3, H, W]` to camera normal, template UV and foreground logits."""

    def __init__(self):
        super().__init__()
        self.detail = nn.Sequential(nn.Conv2d(3, 24, 3, padding=1), nn.ReLU())
        self.context = nn.Sequential(
            nn.Conv2d(24, 32, 3, stride=2, padding=1),
            nn.ReLU(),
            nn.Conv2d(32, 32, 3, padding=1),
            nn.ReLU(),
        )
        self.head = nn.Sequential(
            nn.Conv2d(56, 24, 3, padding=1), nn.ReLU(), nn.Conv2d(24, 6, 1)
        )
        self.register_buffer(
            "forward_normal", torch.tensor([0.0, 0.0, -1.0]).reshape(1, 3, 1, 1)
        )

    def forward(
        self, rgb: torch.Tensor
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        detail = self.detail(rgb)
        context = F.interpolate(
            self.context(detail),
            size=detail.shape[-2:],
            mode="bilinear",
            align_corners=False,
        )
        output = self.head(torch.cat((detail, context), dim=1))
        normal = output[:, :3] + self.forward_normal
        magnitude = torch.linalg.vector_norm(normal, dim=1, keepdim=True)
        unit_normal = torch.where(
            magnitude > 1e-6, normal / magnitude.clamp_min(1e-6), self.forward_normal
        )
        return unit_normal, output[:, 3:5].sigmoid(), output[:, 5:6]


def load_fixture(path: Path) -> tuple[torch.Tensor, torch.Tensor]:
    raw = path.read_bytes()
    if len(raw) < _HEADER.size:
        raise ValueError("synthetic fixture header is incomplete")
    magic, train_count, validation_count, height, width = _HEADER.unpack_from(raw)
    count = train_count + validation_count
    if magic != b"NASOM1V1" or min(train_count, validation_count, height, width) == 0:
        raise ValueError("invalid synthetic fixture header")
    if len(raw) != _HEADER.size + count * height * width * _CHANNELS * 4:
        raise ValueError("synthetic fixture size does not match its header")

    data = np.frombuffer(raw, dtype="<f4", offset=_HEADER.size).reshape(
        count, height, width, _CHANNELS
    )
    mask = data[..., 8]
    foreground = mask == 1
    if not np.isfinite(data).all() or not np.isin(mask, (0, 1)).all():
        raise ValueError(
            "fixture must contain finite values and a binary foreground mask"
        )
    if not foreground.reshape(count, -1).any(axis=1).all():
        raise ValueError("every synthetic frame must contain foreground")
    if not np.allclose(
        np.linalg.norm(data[..., 3:6][foreground], axis=1), 1, atol=1e-4
    ):
        raise ValueError("fixture foreground normals must have unit length")
    uv = data[..., 6:8][foreground]
    rgb = data[..., :3]
    if (
        (uv < -1e-6).any()
        or (uv > 1 + 1e-6).any()
        or (rgb < 0).any()
        or (rgb > 1).any()
    ):
        raise ValueError("fixture RGB and UV values must be in [0, 1]")

    channels_first = np.ascontiguousarray(data.transpose(0, 3, 1, 2), dtype=np.float32)
    samples = torch.from_numpy(channels_first)
    return samples[:train_count], samples[train_count:]


def m1_loss(
    prediction: tuple[torch.Tensor, torch.Tensor, torch.Tensor], targets: torch.Tensor
) -> torch.Tensor:
    normal, uv, logits = prediction
    mask = targets[:, 5:6]
    valid = mask[:, 0].bool()
    # Index first so missing targets at background pixels do not enter the loss.
    pred_normals = normal.movedim(1, -1)[valid]
    target_normals = targets[:, :3].movedim(1, -1)[valid]
    pred_uv = uv.movedim(1, -1)[valid]
    target_uv = targets[:, 3:5].movedim(1, -1)[valid]
    cosine = (pred_normals * target_normals).sum(dim=-1).clamp(-1, 1)
    pixels = valid.sum().clamp_min(1)
    normal_error = (1 - cosine).sum() / pixels
    uv_error = (pred_uv - target_uv).abs().sum() / (2 * pixels)
    confidence_error = F.binary_cross_entropy_with_logits(logits, mask)
    return normal_error + uv_error + confidence_error


@torch.no_grad()
def _score(model: M1, samples: torch.Tensor) -> float:
    return float(m1_loss(model(samples[:, :3]), samples[:, 3:]))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--epochs", type=int, default=12)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args(argv)
    if args.epochs < 1:
        parser.error("--epochs must be positive")

    torch.manual_seed(args.seed)
    torch.set_num_threads(2)
    train, validation = load_fixture(args.fixture)
    model = M1()
    optimizer = torch.optim.AdamW(model.parameters(), lr=0.003)
    baseline = _score(model, validation)
    for _ in range(args.epochs):
        for indices in torch.randperm(len(train)).split(4):
            batch = train[indices]
            optimizer.zero_grad(set_to_none=True)
            loss = m1_loss(model(batch[:, :3]), batch[:, 3:])
            if not torch.isfinite(loss):
                raise RuntimeError("training loss is non-finite")
            loss.backward()
            optimizer.step()

    report = {
        "kind": "synthetic_smoke",
        "train_frames": len(train),
        "validation_frames": len(validation),
        "validation_loss_before": baseline,
        "validation_loss_after": _score(model, validation),
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("xb") as output:
        torch.save(
            {"schema_version": 1, "state_dict": model.state_dict(), "report": report},
            output,
        )
    print(json.dumps(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
