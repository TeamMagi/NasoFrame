"""Procedural skin albedo and roughness textures in normalized UV space."""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np


@dataclass(frozen=True)
class ProceduralTexture:
    """Linear RGB albedo and roughness maps generated without face imagery."""

    albedo_linear: np.ndarray  # (H, W, 3), float32 in [0, 1]
    roughness: np.ndarray  # (H, W), float32 in [0.25, 0.85]


_PARAM_RANGES = {
    "melanin": (0.0, 1.0),
    "hemoglobin": (0.0, 1.0),
    "pore_amp": (0.0, 1.0),
    "freckle_density": (0.0, 0.3),
}


def _value_noise(rng: np.random.Generator, size: int, grid_size: int) -> np.ndarray:
    """Return smooth, deterministic value noise of the requested square size."""
    grid = rng.uniform(-1.0, 1.0, size=(grid_size, grid_size)).astype(np.float32)
    source_axis = np.linspace(0.0, 1.0, grid_size, dtype=np.float32)
    target_axis = np.linspace(0.0, 1.0, size, dtype=np.float32)
    horizontal = np.empty((grid_size, size), dtype=np.float32)
    for row in range(grid_size):
        horizontal[row] = np.interp(target_axis, source_axis, grid[row])
    result = np.empty((size, size), dtype=np.float32)
    for col in range(size):
        result[:, col] = np.interp(target_axis, source_axis, horizontal[:, col])
    return result


def _add_freckles(
    albedo: np.ndarray, rng: np.random.Generator, density: float
) -> None:
    """Darken small Gaussian spots in place; density is spots per 1024 pixels."""
    height, width, _ = albedo.shape
    count = round(density * height * width / 1024.0)
    for _ in range(count):
        center_x = float(rng.uniform(0, width))
        center_y = float(rng.uniform(0, height))
        sigma = float(rng.uniform(0.0018, 0.006) * min(height, width))
        radius = max(1, int(np.ceil(3.0 * sigma)))
        x0, x1 = max(0, int(center_x) - radius), min(width, int(center_x) + radius + 1)
        y0, y1 = max(0, int(center_y) - radius), min(height, int(center_y) + radius + 1)
        yy, xx = np.mgrid[y0:y1, x0:x1]
        spot = np.exp(-((xx - center_x) ** 2 + (yy - center_y) ** 2) / (2.0 * sigma**2))
        strength = float(rng.uniform(0.12, 0.32)) * spot.astype(np.float32)
        # A warm dark-brown pigment, applied as a soft multiplicative mark.
        pigment = np.array([0.56, 0.37, 0.27], dtype=np.float32)
        albedo[y0:y1, x0:x1] *= 1.0 - strength[..., None] * (1.0 - pigment)


def _add_blush(albedo: np.ndarray, rng: np.random.Generator) -> None:
    """Add a few broad, softly varying red areas at random UV locations."""
    height, width, _ = albedo.shape
    for _ in range(int(rng.integers(2, 4))):
        center_x = float(rng.uniform(0, width))
        center_y = float(rng.uniform(0, height))
        sigma_x = float(rng.uniform(0.045, 0.12) * width)
        sigma_y = float(rng.uniform(0.04, 0.10) * height)
        x0, x1 = max(0, int(center_x - 3 * sigma_x)), min(width, int(center_x + 3 * sigma_x + 1))
        y0, y1 = max(0, int(center_y - 3 * sigma_y)), min(height, int(center_y + 3 * sigma_y + 1))
        yy, xx = np.mgrid[y0:y1, x0:x1]
        blush = np.exp(
            -0.5 * (((xx - center_x) / sigma_x) ** 2 + ((yy - center_y) / sigma_y) ** 2)
        ).astype(np.float32)
        albedo[y0:y1, x0:x1, 0] += blush * np.float32(rng.uniform(0.025, 0.065))
        albedo[y0:y1, x0:x1, 1] += blush * np.float32(0.006)


def generate_skin_texture(
    rng: np.random.Generator,
    tex_size: int = 512,
    params: dict[str, float] | None = None,
) -> ProceduralTexture:
    """Generate deterministic procedural skin maps using only ``rng``.

    ``params`` may provide any subset of melanin, hemoglobin, pore_amp, and
    freckle_density. Missing values are sampled from the corresponding ranges.
    No face images or learned texture assets are used.
    """
    if isinstance(tex_size, bool) or not isinstance(tex_size, (int, np.integer)) or tex_size < 1:
        raise ValueError("tex_size must be a positive integer")
    if params is not None and not isinstance(params, dict):
        raise TypeError("params must be a dict or None")

    values: dict[str, float] = {}
    supplied = {} if params is None else params
    unknown = set(supplied) - set(_PARAM_RANGES)
    if unknown:
        raise ValueError(f"unknown texture parameter(s): {', '.join(sorted(unknown))}")
    for name, (low, high) in _PARAM_RANGES.items():
        value = float(rng.uniform(low, high)) if name not in supplied else float(supplied[name])
        if not np.isfinite(value) or not low <= value <= high:
            raise ValueError(f"{name} must be finite and in [{low}, {high}]")
        values[name] = value

    melanin = values["melanin"]
    hemoglobin = values["hemoglobin"]
    # Simple two-chromophore linear RGB approximation. Melanin lowers all
    # channels, especially blue; hemoglobin raises red relative to green/blue.
    base_rgb = np.array(
        [
            0.91 - 0.43 * melanin + 0.055 * hemoglobin,
            0.78 - 0.48 * melanin - 0.075 * hemoglobin,
            0.68 - 0.48 * melanin - 0.055 * hemoglobin,
        ],
        dtype=np.float32,
    )
    albedo = np.broadcast_to(base_rgb, (tex_size, tex_size, 3)).copy()

    # Four spatial scales combine to a bounded low-frequency color drift of
    # at most about five percent. A shared component preserves natural color.
    broad = (
        0.48 * _value_noise(rng, tex_size, max(2, min(5, tex_size)))
        + 0.30 * _value_noise(rng, tex_size, max(2, min(11, tex_size)))
        + 0.22 * _value_noise(rng, tex_size, max(2, min(25, tex_size)))
    )
    color_tint = rng.uniform(0.82, 1.0, size=(1, 1, 3)).astype(np.float32)
    albedo *= 1.0 + (0.05 * broad[..., None] * color_tint)

    pore_amp = values["pore_amp"]
    pore_noise = _value_noise(rng, tex_size, max(2, min(tex_size, max(2, tex_size // 3))))
    albedo *= 1.0 + pore_noise[..., None] * np.float32(0.03 * pore_amp)

    _add_freckles(albedo, rng, values["freckle_density"])
    _add_blush(albedo, rng)

    # Pore variation also gives roughness a subtle spatial relationship while
    # keeping the full map inside the specified material range.
    roughness = np.clip(
        0.58 + pore_noise * np.float32(0.12 * pore_amp), 0.25, 0.85
    ).astype(np.float32)
    albedo = np.clip(albedo, 0.0, 1.0).astype(np.float32)
    return ProceduralTexture(albedo_linear=albedo, roughness=roughness)


def sample_texture_bilinear(
    tex: ProceduralTexture, uv: np.ndarray
) -> tuple[np.ndarray, np.ndarray]:
    """Sample texture maps at normalized UV coordinates with clamped edges.

    UV has shape ``(..., 2)`` with ``u`` increasing across columns and ``v``
    increasing from the **top row** toward the bottom row. Coordinates outside
    ``[0, 1]`` are clamped. Returns float32 albedo ``(..., 3)`` and roughness
    ``(...)`` arrays.
    """
    coords = np.asarray(uv, dtype=np.float32)
    if coords.ndim < 1 or coords.shape[-1] != 2:
        raise ValueError("uv must have shape (..., 2)")
    albedo_map = np.asarray(tex.albedo_linear)
    roughness_map = np.asarray(tex.roughness)
    if (
        albedo_map.ndim != 3
        or albedo_map.shape[-1] != 3
        or roughness_map.shape != albedo_map.shape[:2]
        or albedo_map.shape[0] < 1
        or albedo_map.shape[1] < 1
    ):
        raise ValueError("texture maps must have shapes (H, W, 3) and (H, W)")

    height, width = roughness_map.shape
    u = np.clip(coords[..., 0], 0.0, 1.0) * np.float32(width - 1)
    v = np.clip(coords[..., 1], 0.0, 1.0) * np.float32(height - 1)
    x0 = np.floor(u).astype(np.intp)
    y0 = np.floor(v).astype(np.intp)
    x1 = np.minimum(x0 + 1, width - 1)
    y1 = np.minimum(y0 + 1, height - 1)
    wx = (u - x0).astype(np.float32)
    wy = (v - y0).astype(np.float32)

    def interpolate(image: np.ndarray, channels: bool) -> np.ndarray:
        wx_expanded = wx[..., None] if channels else wx
        wy_expanded = wy[..., None] if channels else wy
        top = image[y0, x0] * (1.0 - wx_expanded) + image[y0, x1] * wx_expanded
        bottom = image[y1, x0] * (1.0 - wx_expanded) + image[y1, x1] * wx_expanded
        return np.asarray(top * (1.0 - wy_expanded) + bottom * wy_expanded, dtype=np.float32)

    return interpolate(albedo_map, True), interpolate(roughness_map, False)
