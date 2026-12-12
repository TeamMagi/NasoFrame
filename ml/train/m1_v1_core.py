"""M1 v1 U-Net, training loss, and foreground evaluation metrics."""

import torch
from torch import nn
from torch.nn import functional as F


def _block(in_channels: int, out_channels: int) -> nn.Sequential:
    return nn.Sequential(
        nn.Conv2d(in_channels, out_channels, 3, padding=1),
        nn.BatchNorm2d(out_channels),
        nn.SiLU(),
        nn.Conv2d(out_channels, out_channels, 3, padding=1),
        nn.BatchNorm2d(out_channels),
        nn.SiLU(),
    )


class M1UNet(nn.Module):
    """Four encoder levels, followed by bilinear upsampling and skip connections."""

    def __init__(self, base: int = 32, depth: int = 4):
        super().__init__()
        if base < 1 or depth < 2:
            raise ValueError("base must be positive and depth must be at least 2")
        channels = [base * 2**i for i in range(depth)]
        self.encoder = nn.ModuleList()
        in_channels = 3
        for out_channels in channels:
            self.encoder.append(_block(in_channels, out_channels))
            in_channels = out_channels
        self.pool = nn.MaxPool2d(2)
        self.decoder = nn.ModuleList(
            _block(channels[i] + channels[i - 1], channels[i - 1])
            for i in range(depth - 1, 0, -1)
        )
        self.head = nn.Conv2d(base, 6, 1)
        self.register_buffer("forward_normal", torch.tensor([0., 0., -1.]).view(1, 3, 1, 1))

    def forward(self, rgb: torch.Tensor) -> dict[str, torch.Tensor]:
        skips = []
        x = rgb
        for i, block in enumerate(self.encoder):
            if i:
                x = self.pool(x)
            x = block(x)
            skips.append(x)
        for block, skip in zip(self.decoder, reversed(skips[:-1])):
            x = F.interpolate(x, size=skip.shape[-2:], mode="bilinear", align_corners=False)
            x = block(torch.cat((x, skip), dim=1))
        output = self.head(x)
        normal = output[:, :3] + self.forward_normal
        magnitude = torch.linalg.vector_norm(normal, dim=1, keepdim=True)
        normal = torch.where(magnitude > 1e-6, normal / magnitude.clamp_min(1e-6), self.forward_normal)
        return {"normal": normal, "uv": output[:, 3:5].sigmoid(), "mask_logits": output[:, 5:6]}


class M1V1Inference(nn.Module):
    """Expose ONNX outputs in normal, UV, confidence order."""

    def __init__(self, model: nn.Module):
        super().__init__()
        self.model = model

    def forward(self, rgb: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        pred = self.model(rgb)
        return pred["normal"], pred["uv"], pred["mask_logits"].sigmoid()


def m1_v1_loss(pred: dict, batch: dict, nose_region_id: int | None, nose_weight: float = 2.0) -> tuple[torch.Tensor, dict[str, float]]:
    valid = batch["mask"][:, 0].bool()
    normals = pred["normal"].movedim(1, -1)[valid]
    targets = batch["normal"].movedim(1, -1)[valid]
    uv = pred["uv"].movedim(1, -1)[valid]
    target_uv = batch["uv"].movedim(1, -1)[valid]
    cosine = (normals * targets).sum(dim=-1).clamp(-1, 1)
    weights = torch.ones_like(cosine)
    if nose_region_id is not None:
        weights = torch.where(batch["region"][valid] == nose_region_id, nose_weight, weights)
    count = valid.sum().clamp_min(1)
    normal_loss = (weights * (1 - cosine)).sum() / count
    uv_loss = F.smooth_l1_loss(uv, target_uv, beta=0.02, reduction="sum") / (2 * count)
    mask = batch["mask"].to(dtype=pred["mask_logits"].dtype)
    logits = pred["mask_logits"]
    probabilities = logits.sigmoid()
    dice = 1 - (2 * (probabilities * mask).sum() + 1e-6) / (probabilities.sum() + mask.sum() + 1e-6)
    mask_loss = F.binary_cross_entropy_with_logits(logits, mask) + dice
    total = normal_loss + 2 * uv_loss + mask_loss
    return total, {"normal": normal_loss.item(), "uv": uv_loss.item(), "mask": mask_loss.item(), "total": total.item()}


@torch.no_grad()
def m1_v1_accumulate(pred: dict, batch: dict, crop_size: int, state: dict | None = None) -> dict:
    """Accumulate pixel-weighted statistics and a bounded angle histogram."""
    if state is None:
        state = {"angle_hist": torch.zeros(3600, dtype=torch.int64), "angle_sum": 0.0,
                 "uv_sum": 0.0, "uv_px_sum": 0.0, "count": 0, "intersection": 0, "union": 0}
    valid = batch["mask"][:, 0].bool()
    normal = pred["normal"].movedim(1, -1)[valid]
    target = batch["normal"].movedim(1, -1)[valid]
    cosine = (normal * target).sum(dim=-1).clamp(-1, 1)
    angles = torch.rad2deg(torch.acos(cosine)).cpu()
    distances = torch.linalg.vector_norm((pred["uv"] - batch["uv"]).movedim(1, -1)[valid], dim=-1)
    state["angle_hist"] += torch.histc(angles, bins=3600, min=0, max=180).to(torch.int64)
    state["angle_sum"] += angles.sum(dtype=torch.float64).item()
    uv_sum = distances.sum().item()
    state["uv_sum"] += uv_sum
    state["uv_px_sum"] += uv_sum * crop_size
    state["count"] += valid.sum().item()
    predicted_mask = pred["mask_logits"] >= 0
    target_mask = batch["mask"].bool()
    state["intersection"] += (predicted_mask & target_mask).sum().item()
    state["union"] += (predicted_mask | target_mask).sum().item()
    return state


def m1_v1_finalize(state: dict) -> dict[str, float]:
    """Finalize pixel-weighted metrics; empty foreground errors are defined as zero."""
    count = state["count"]
    median = 0.0
    if count:
        cumulative = state["angle_hist"].cumsum(0)
        ranks = torch.tensor([(count - 1) // 2 + 1, count // 2 + 1])
        bins = torch.searchsorted(cumulative, ranks)
        median = bins.to(torch.float64).mean().item() * 0.05
    return {
        "normal_angle_mean_deg": state["angle_sum"] / count if count else 0.0,
        "normal_angle_median_deg": median,
        "uv_l2_px": state["uv_px_sum"] / count if count else 0.0,
        "uv_mm_est": state["uv_sum"] * 140 / count if count else 0.0,
        "mask_iou": state["intersection"] / state["union"] if state["union"] else 1.0,
    }


def m1_v1_metrics(pred: dict, batch: dict, crop_size: int) -> dict[str, float]:
    return m1_v1_finalize(m1_v1_accumulate(pred, batch, crop_size))
