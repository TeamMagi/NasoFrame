"""Deterministic image-space augmentation for the synthetic renderer."""

from __future__ import annotations

import math

import numpy as np
from scipy import ndimage


def _value_noise(rng: np.random.Generator, height: int, width: int, scale: int) -> np.ndarray:
    """Smooth value noise with roughly ``scale`` pixels between samples."""
    gh = max(2, math.ceil(height / scale) + 1)
    gw = max(2, math.ceil(width / scale) + 1)
    coarse = rng.uniform(-1.0, 1.0, size=(gh, gw)).astype(np.float32)
    return ndimage.zoom(coarse, (height / gh, width / gw), order=1, mode="nearest",
                        prefilter=False)[:height, :width]


def generate_background(rng, height, width, style: int) -> np.ndarray:
    """Generate a linear RGB procedural backdrop in [0, 1].

    Styles are: 0 solid color, 1 vertical gradient, 2 multiscale value noise,
    and 3 a two-plane room with a vertical gradient.
    """
    if height < 1 or width < 1:
        raise ValueError("height and width must be positive")
    if style not in (0, 1, 2, 3):
        raise ValueError("style must be between 0 and 3")

    base = rng.uniform(0.16, 0.82, size=3).astype(np.float32)
    yy, xx = np.mgrid[0:height, 0:width].astype(np.float32)
    y = yy / max(height - 1, 1)
    if style == 0:
        image = np.broadcast_to(base, (height, width, 3)).copy()
    elif style == 1:
        top = rng.uniform(0.72, 1.18, size=3).astype(np.float32)
        bottom = rng.uniform(0.68, 1.12, size=3).astype(np.float32)
        image = (top[None, None, :] * (1.0 - y[..., None])
                 + bottom[None, None, :] * y[..., None]) * base[None, None, :]
    elif style == 2:
        noise = sum(weight * _value_noise(rng, height, width, scale)
                    for scale, weight in ((max(2, min(height, width) // 3), 0.11),
                                         (max(2, min(height, width) // 12), 0.045),
                                         (3, 0.018)))
        # Correlated warm/cool response keeps the result wall- or fabric-like.
        tint = np.array([1.0, 0.83, 0.68], dtype=np.float32)
        image = base[None, None, :] + noise[..., None] * tint[None, None, :]
    else:
        # A corner separates a rear wall from a side wall; both receive a soft
        # top-to-bottom gradient, with a subtle floor band at the bottom.
        seam = float(rng.uniform(0.28, 0.72))
        side = xx / max(width - 1, 1) < seam
        grad = (1.08 - 0.20 * y)[..., None]
        wall = base[None, None, :] * grad
        side_color = np.clip(base * rng.uniform(0.72, 0.94, size=3), 0.0, 1.0)
        image = np.where(side[..., None], wall * side_color[None, None, :] /
                         np.maximum(base[None, None, :], 1e-5), wall)
        floor_start = 0.82
        floor = np.clip(base * rng.uniform(0.72, 1.08, size=3), 0.0, 1.0)
        floor_mix = np.clip((y - floor_start) / max(1.0 - floor_start, 1e-5), 0, 1)
        image = image * (1.0 - floor_mix[..., None]) + floor[None, None, :] * floor_mix[..., None]
    return np.clip(image, 0.0, 1.0).astype(np.float32)


def apply_color_exposure(rgb_linear, exposure: float, gamma_jitter: float) -> np.ndarray:
    """Apply an exposure multiplier and small gamma deviation in linear RGB."""
    rgb = np.asarray(rgb_linear, dtype=np.float32)
    if rgb.ndim < 1 or rgb.shape[-1] != 3:
        raise ValueError("rgb_linear must have a final dimension of 3")
    if not np.isfinite(rgb).all() or not np.isfinite(exposure) or not np.isfinite(gamma_jitter):
        raise ValueError("inputs must be finite")
    multiplier = np.float32(2.0 ** float(exposure))
    gamma = max(0.05, 1.0 + float(gamma_jitter))
    return np.clip(np.maximum(rgb, 0.0) * multiplier, 0.0, 1.0) ** (1.0 / gamma)


def _line_kernel(length_px: float, angle_rad: float) -> np.ndarray:
    half = length_px / 2.0
    radius = max(1, math.ceil(half))
    kernel = np.zeros((2 * radius + 1, 2 * radius + 1), dtype=np.float32)
    steps = max(2, math.ceil(length_px * 4.0) + 1)
    dx, dy = math.cos(angle_rad), math.sin(angle_rad)
    for distance in np.linspace(-half, half, steps):
        x = radius + distance * dx
        y = radius + distance * dy
        x0, y0 = math.floor(x), math.floor(y)
        fx, fy = x - x0, y - y0
        for px, wx in ((x0, 1.0 - fx), (x0 + 1, fx)):
            for py, wy in ((y0, 1.0 - fy), (y0 + 1, fy)):
                if 0 <= px < kernel.shape[1] and 0 <= py < kernel.shape[0]:
                    kernel[py, px] += wx * wy
    total = float(kernel.sum())
    if total <= 0:
        kernel[radius, radius] = 1.0
    else:
        kernel /= total
    return kernel


def apply_motion_blur(rgb_linear, length_px: float, angle_rad: float) -> np.ndarray:
    """Convolve with a normalized line kernel using nearest edge extension."""
    rgb = np.asarray(rgb_linear, dtype=np.float32)
    if rgb.ndim != 3 or rgb.shape[-1] != 3:
        raise ValueError("rgb_linear must have shape (H, W, 3)")
    if not np.isfinite(rgb).all() or not np.isfinite(length_px) or not np.isfinite(angle_rad):
        raise ValueError("inputs must be finite")
    if length_px < 0.5:
        return rgb.copy()
    blurred = ndimage.convolve(rgb, _line_kernel(float(length_px), float(angle_rad))[..., None],
                               mode="nearest")
    # Nearest extension preserves local constants; compensate the small border
    # sum drift so total image energy is stable as required by the synth API.
    source_sum = rgb.sum(axis=(0, 1), dtype=np.float64)
    result_sum = blurred.sum(axis=(0, 1), dtype=np.float64)
    scale = np.divide(source_sum, result_sum, out=np.ones_like(source_sum), where=result_sum != 0)
    return (blurred * scale.astype(np.float32)[None, None, :]).astype(np.float32)


def _polygon_mask(x: np.ndarray, y: np.ndarray, vertices: np.ndarray) -> np.ndarray:
    inside = np.zeros(x.shape, dtype=bool)
    x0, y0 = vertices[-1]
    for x1, y1 in vertices:
        crossing = ((y1 > y) != (y0 > y)) & (
            x < (x0 - x1) * (y - y1) / (y0 - y1 + 1e-12) + x1)
        inside ^= crossing
        x0, y0 = x1, y1
    return inside


def apply_partial_occluder(rng, rgb_linear) -> tuple[np.ndarray, np.ndarray]:
    """Overlay a hand-like or polygonal object entering from an image edge."""
    rgb = np.asarray(rgb_linear, dtype=np.float32)
    if rgb.ndim != 3 or rgb.shape[-1] != 3 or min(rgb.shape[:2]) < 1:
        raise ValueError("rgb_linear must have shape (H, W, 3)")
    if not np.isfinite(rgb).all():
        raise ValueError("rgb_linear must be finite")
    height, width = rgb.shape[:2]
    yy, xx = np.mgrid[0:height, 0:width].astype(np.float32)
    edge = int(rng.integers(0, 4))
    hand = bool(rng.integers(0, 2))
    scale = float(rng.uniform(0.27, 0.47))
    span = scale * min(height, width)
    depth = float(rng.uniform(0.25, 0.62)) * min(height, width)
    # Coordinates are transformed into a frame where the chosen edge is the
    # near edge (u=0) and positive v points along it.
    if edge == 0:  # left
        u, v, inward = xx, yy, np.array([1.0, 0.0])
    elif edge == 1:  # right
        u, v, inward = width - 1 - xx, yy, np.array([-1.0, 0.0])
    elif edge == 2:  # top
        u, v, inward = yy, xx, np.array([0.0, 1.0])
    else:  # bottom
        u, v, inward = height - 1 - yy, xx, np.array([0.0, -1.0])
    center_v = float(rng.uniform(0.25, 0.75) * (height if edge < 2 else width))

    if hand:
        # Palm ellipse plus four tapered, rounded finger capsules.
        palm_u = depth * 0.62
        palm_v = span * 0.34
        palm_center = depth * 0.35
        mask = (((u - palm_center) / max(palm_u, 1.0)) ** 2
                + ((v - center_v) / max(palm_v, 1.0)) ** 2) <= 1.0
        finger_len = depth * 0.9
        finger_r = max(1.0, span * 0.075)
        for idx in range(4):
            start_v = center_v - span * 0.24 + idx * span * 0.16
            end_u = finger_len * float(rng.uniform(0.84, 1.08))
            # Distance to a segment gives each finger a softly rounded end.
            t = np.clip(((u - palm_center) * end_u) / max(end_u * end_u, 1e-6), 0.0, 1.0)
            du = u - (palm_center + t * end_u)
            dv = v - (start_v + t * span * 0.035 - center_v + center_v)
            mask |= du * du + dv * dv <= finger_r * finger_r
        tone = np.array([0.68, 0.43, 0.29], dtype=np.float32) * rng.uniform(0.88, 1.12)
    else:
        # A skewed five-sided polygon reads as a simple handheld object.
        poly = np.array([[0.0, center_v - span * 0.35],
                         [depth * 0.20, center_v - span * 0.5],
                         [depth * 0.94, center_v - span * 0.34],
                         [depth, center_v + span * 0.36],
                         [depth * 0.10, center_v + span * 0.48]], dtype=np.float32)
        mask = _polygon_mask(u, v, poly)
        tone = rng.uniform(0.10, 0.75, size=3).astype(np.float32)

    # Keep the intended occlusion comfortably below 40% even on tiny images.
    max_area = max(1, int(height * width * 0.39))
    if int(mask.sum()) > max_area:
        mask = ndimage.zoom(mask.astype(np.float32),
                            (math.sqrt(max_area / mask.sum()),) * 2,
                            order=0, mode="constant", cval=0, prefilter=False)[:height, :width] > 0.5
    if not mask.any():
        mask[0 if edge == 2 else height - 1 if edge == 3 else int(center_v) % height,
             0 if edge == 0 else width - 1 if edge == 1 else int(center_v) % width] = True

    # A soft offset shadow falls just inside the image from the occluder edge.
    shift_y, shift_x = round(-inward[1] * 3), round(-inward[0] * 3)
    shadow = ndimage.shift(mask.astype(np.float32), (shift_y, shift_x), order=0,
                           mode="constant", cval=0, prefilter=False)
    shadow = ndimage.gaussian_filter(shadow, sigma=max(0.7, min(height, width) * 0.012))
    out = np.clip(rgb * (1.0 - 0.20 * shadow[..., None]), 0.0, 1.0)
    shading = (0.84 + 0.16 * np.clip(1.0 - u / max(depth, 1.0), 0.0, 1.0))[..., None]
    out[mask] = np.clip(tone[None, :] * shading[mask], 0.0, 1.0)
    return out.astype(np.float32), mask.astype(bool)
