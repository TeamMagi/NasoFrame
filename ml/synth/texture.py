"""Procedural skin albedo and roughness textures in normalized UV space."""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np


@dataclass(frozen=True)
class ProceduralTexture:
    """Linear RGB albedo and roughness maps generated without face imagery."""

    albedo_linear: np.ndarray  # (H, W, 3), float32 in [0, 1]
    roughness: np.ndarray  # (H, W), float32 in [0.25, 0.85]


@dataclass(frozen=True)
class HairTexture:
    """Directional linear RGB hair texture with per-texel coverage alpha."""

    albedo_linear: np.ndarray  # (H, W, 3), float32 in [0, 1]
    alpha: np.ndarray  # (H, W), float32 in [0, 1]
    roughness: np.ndarray  # (H, W), float32 in [0.2, 0.9]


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


def _positive_tex_size(tex_size: int) -> int:
    if isinstance(tex_size, bool) or not isinstance(tex_size, (int, np.integer)) or tex_size < 1:
        raise ValueError("tex_size must be a positive integer")
    return int(tex_size)


def _brow_value(params: dict[str, float], name: str, default: float) -> float:
    value = float(params.get(name, default))
    if not np.isfinite(value):
        raise ValueError(f"{name} must be finite")
    return value


def _validate_texture(tex: ProceduralTexture) -> tuple[np.ndarray, np.ndarray]:
    albedo = np.asarray(tex.albedo_linear)
    roughness = np.asarray(tex.roughness)
    if (
        albedo.ndim != 3
        or albedo.shape[-1] != 3
        or roughness.shape != albedo.shape[:2]
        or albedo.shape[0] < 1
        or albedo.shape[1] < 1
    ):
        raise ValueError("texture maps must have shapes (H, W, 3) and (H, W)")
    if not np.isfinite(albedo).all() or not np.isfinite(roughness).all():
        raise ValueError("texture maps must be finite")
    return albedo, roughness


def _uv_grid(height: int, width: int) -> tuple[np.ndarray, np.ndarray]:
    u = (np.arange(width, dtype=np.float32) + 0.5) / np.float32(width)
    v = (np.arange(height, dtype=np.float32) + 0.5) / np.float32(height)
    return np.meshgrid(u, v)


def _region_split_uv(asset, split_region_ids: np.ndarray, name: str) -> np.ndarray | None:
    if name not in asset.region_names:
        return None
    region_id = asset.region_names.index(name) + 1
    mask = split_region_ids == region_id
    if not np.any(mask):
        return None
    return np.asarray(asset.split_uv[mask], dtype=np.float32)


def eye_uv_centers_from_asset(
    asset,
) -> tuple[tuple[float, float], tuple[float, float]] | None:
    """Compute sorted (right_uv, left_uv) centers in UV space, or None."""
    if "right_eye" not in asset.region_names or "left_eye" not in asset.region_names:
        return None
    split_region_ids = asset.vertex_region_id[asset.source_vertex]
    centers: list[tuple[float, float]] = []
    for name in ("right_eye", "left_eye"):
        uv_points = _region_split_uv(asset, split_region_ids, name)
        if uv_points is None:
            return None
        mean_uv = np.mean(uv_points, axis=0)
        centers.append((float(mean_uv[0]), float(mean_uv[1])))
    centers.sort(key=lambda center: center[0])
    return (centers[0], centers[1])


def generate_eyebrow_uv_mask(
    tex_size: int,
    brow_params: dict[str, float],
    eye_uv_centers: tuple | None = None,
) -> np.ndarray:
    """Create a boolean UV mask for two curved brows and their broken strands.

    UV ``v`` increases down the image, so each arch rises (toward smaller v)
    at its center. ``density`` controls the coverage of the strand-like breaks;
    a value of zero always returns an empty mask.
    """
    size = _positive_tex_size(tex_size)
    if not isinstance(brow_params, dict):
        raise TypeError("brow_params must be a dict")
    density = _brow_value(brow_params, "density", 0.8)
    thickness = _brow_value(brow_params, "thickness", 0.025)
    arch = _brow_value(brow_params, "arch", 0.025)
    if density < 0.0 or thickness < 0.0:
        raise ValueError("density and thickness must be non-negative")
    result = np.zeros((size, size), dtype=bool)
    if density == 0.0 or thickness == 0.0:
        return result

    if eye_uv_centers is None:
        centers = ((0.37, 0.39), (0.63, 0.39))
    else:
        centers = np.asarray(eye_uv_centers, dtype=np.float32)
        if centers.shape != (2, 2) or not np.isfinite(centers).all():
            raise ValueError("eye_uv_centers must contain two finite (u, v) centers")

    u = (np.arange(size, dtype=np.float32) + 0.5) / np.float32(size)
    v = (np.arange(size, dtype=np.float32) + 0.5) / np.float32(size)
    uu, vv = np.meshgrid(u, v)
    base = np.zeros((size, size), dtype=bool)
    half_width = 0.085
    for eye_u, eye_v in centers:
        x = (uu - eye_u) / half_width
        within = np.abs(x) <= 1.0
        # Gentle quadratic arch, lifted above the eye's center.
        curve = eye_v - 0.055 - arch * (1.0 - np.square(np.clip(x, -1.0, 1.0)))
        base |= within & (np.abs(vv - curve) <= thickness * 0.5)

    # Deterministic fine streaks break the solid band into hair-like marks.
    strand_phase = (
        np.sin(uu * np.float32(size * 2.17) + np.sin(vv * np.float32(size * 0.31)) * 2.0)
        + 0.35 * np.sin(vv * np.float32(size * 1.73) + uu * np.float32(size * 0.43))
    )
    coverage = np.clip(density, 0.0, 1.0)
    cutoff = np.float32(1.0 - 2.0 * coverage)
    return base & (strand_phase >= cutoff)


def apply_brows(
    tex: ProceduralTexture,
    brow_mask: np.ndarray,
    rng: np.random.Generator,
    brow_params: dict[str, float],
    *,
    eye_uv_centers: tuple | None = None,
) -> ProceduralTexture:
    """Blend dark brow pigment, roughness, and optional upper-lid lashes."""
    if not isinstance(brow_params, dict):
        raise TypeError("brow_params must be a dict")
    albedo, roughness = _validate_texture(tex)
    mask = np.asarray(brow_mask)
    if mask.shape != roughness.shape or mask.dtype != np.bool_:
        raise ValueError("brow_mask must be a bool array matching the texture size")

    centers = None
    if eye_uv_centers is not None:
        centers = np.asarray(eye_uv_centers, dtype=np.float32)
        if centers.shape != (2, 2) or not np.isfinite(centers).all():
            raise ValueError("eye_uv_centers must contain two finite (u, v) centers")

    color = np.array(
        [_brow_value(brow_params, key, default) for key, default in
         (("color_r", 0.12), ("color_g", 0.065), ("color_b", 0.045))],
        dtype=np.float32,
    )
    color = np.clip(color, 0.0, 1.0)
    density = np.clip(_brow_value(brow_params, "density", 0.8), 0.0, 1.0)
    lash_density = np.clip(_brow_value(brow_params, "lash_density", 0.0), 0.0, 1.0)
    out_albedo = np.array(albedo, dtype=np.float32, copy=True)
    # Small RNG variation suggests individual hairs without changing unmasked texels.
    variation = rng.uniform(0.78, 1.0, size=roughness.shape).astype(np.float32)
    pigment = color[None, None, :] * variation[..., None]
    blend = (0.78 * density) * mask.astype(np.float32)
    out_albedo[mask] = (
        out_albedo[mask] * (1.0 - blend[mask, None])
        + pigment[mask] * blend[mask, None]
    )
    out_roughness = np.array(roughness, dtype=np.float32, copy=True)
    out_roughness[mask] = np.clip(
        out_roughness[mask] * 0.55 + 0.34, 0.25, 0.85
    )

    if centers is not None and lash_density > 0.0:
        height, width = roughness.shape
        uu, vv = _uv_grid(height, width)
        lash_half_width = np.float32(0.048)
        sigma_v = np.float32(max(0.0035, 0.6 / height))
        lash_band = np.zeros((height, width), dtype=np.float32)
        for eye_u, eye_v in centers:
            x = (uu - eye_u) / lash_half_width
            within = np.abs(x) <= 1.0
            curve = eye_v - 0.018 + 0.005 * np.square(np.clip(x, -1.0, 1.0))
            arc = np.exp(-0.5 * np.square((vv - curve) / sigma_v))
            taper = 1.0 - 0.35 * np.square(np.clip(x, -1.0, 1.0))
            lash_band = np.maximum(lash_band, np.where(within, arc * taper, 0.0))
        lash_band[lash_band < 0.05] = 0.0
        strands = (0.70 + 0.30 * np.sin(uu * np.float32(width * 2.7))).astype(np.float32)
        lash_alpha = np.clip(
            np.float32(0.85 * lash_density) * lash_band * strands, 0.0, 0.90
        )
        active = lash_alpha > 0.0
        if np.any(active):
            lash_color = np.minimum(
                color * np.float32(0.55), np.array([0.06, 0.04, 0.03], dtype=np.float32)
            )
            lash_pigment = lash_color[None, None, :] * variation[..., None]
            out_albedo[active] = (
                out_albedo[active] * (1.0 - lash_alpha[active, None])
                + lash_pigment[active] * lash_alpha[active, None]
            )
            r_blend = np.float32(0.35) * lash_alpha[active]
            out_roughness[active] = np.clip(
                out_roughness[active] * (1.0 - r_blend) + np.float32(0.38) * r_blend,
                0.25,
                0.85,
            )

    return ProceduralTexture(
        albedo_linear=np.clip(out_albedo, 0.0, 1.0).astype(np.float32),
        roughness=out_roughness.astype(np.float32),
    )


def apply_anatomical_skin_v2(
    tex: ProceduralTexture, asset, rng: np.random.Generator
) -> ProceduralTexture:
    """Apply procedural lip tone, eye sclera/iris, and optional lower-face stubble."""
    albedo, roughness = _validate_texture(tex)
    out_albedo = np.array(albedo, dtype=np.float32, copy=True)
    out_roughness = np.array(roughness, dtype=np.float32, copy=True)
    height, width = out_roughness.shape
    uu, vv = _uv_grid(height, width)
    split_region_ids = asset.vertex_region_id[asset.source_vertex]

    exclusion_mask = np.zeros((height, width), dtype=bool)

    lips_uv = _region_split_uv(asset, split_region_ids, "lips")
    if lips_uv is not None:
        u_min, v_min = lips_uv.min(axis=0)
        u_max, v_max = lips_uv.max(axis=0)
        cu = 0.5 * float(u_min + u_max)
        cv = 0.5 * float(v_min + v_max)
        ru = max(0.5 * float(u_max - u_min), 0.020, 0.7 / width)
        rv = max(0.5 * float(v_max - v_min), 0.010, 0.7 / height)
        lip_r = np.sqrt(((uu - cu) / ru) ** 2 + ((vv - cv) / rv) ** 2)
        lip_weight = np.clip((1.0 - lip_r) / 0.35, 0.0, 1.0).astype(np.float32)
        exclusion_mask |= lip_r <= 1.15
        lip_red_shift = np.float32(rng.uniform(0.04, 0.10))
        lip_strength = np.float32(rng.uniform(0.35, 0.55))
        lip_roughness = np.float32(rng.uniform(0.31, 0.39))
        lip_target = np.empty_like(out_albedo)
        lip_target[..., 0] = out_albedo[..., 0] * np.float32(0.92) + lip_red_shift
        lip_target[..., 1] = out_albedo[..., 1] * np.float32(0.66)
        lip_target[..., 2] = out_albedo[..., 2] * np.float32(0.64)
        lip_target = np.clip(lip_target, 0.0, 1.0)
        blend = (lip_strength * lip_weight)[..., None]
        out_albedo = out_albedo * (1.0 - blend) + lip_target * blend
        out_roughness = out_roughness * (1.0 - lip_weight) + lip_roughness * lip_weight

    iris_palette = np.array(
        [
            [0.08, 0.045, 0.025],
            [0.18, 0.10, 0.045],
            [0.21, 0.18, 0.08],
            [0.11, 0.21, 0.12],
            [0.10, 0.17, 0.27],
        ],
        dtype=np.float32,
    )
    iris_color = iris_palette[int(rng.integers(0, len(iris_palette)))] * np.float32(
        rng.uniform(0.85, 1.15)
    )
    iris_color = np.clip(iris_color, 0.02, 0.45)
    sclera_color = np.clip(
        np.array([0.84, 0.82, 0.80], dtype=np.float32) * np.float32(rng.uniform(0.95, 1.03)),
        0.0,
        0.92,
    )
    pupil_color = np.array([0.02, 0.02, 0.02], dtype=np.float32)

    for eye_name in ("right_eye", "left_eye"):
        eye_uv = _region_split_uv(asset, split_region_ids, eye_name)
        if eye_uv is None:
            continue
        cu = float(eye_uv[:, 0].mean())
        cv = float(eye_uv[:, 1].mean())
        span_u = float(eye_uv[:, 0].max() - eye_uv[:, 0].min())
        span_v = float(eye_uv[:, 1].max() - eye_uv[:, 1].min())
        ru = max(0.5 * span_u, 0.024, 0.9 / width)
        rv = max(0.5 * span_v, 0.014, 0.9 / height)
        sclera_r = np.sqrt(((uu - cu) / ru) ** 2 + ((vv - cv) / rv) ** 2)
        sclera_w = np.clip((1.0 - sclera_r) / 0.25, 0.0, 1.0).astype(np.float32)
        exclusion_mask |= sclera_r <= 1.2

        iris_ru = max(min(ru * 0.48, 0.013), 0.55 / width)
        iris_rv = max(min(rv * 0.78, 0.011), 0.55 / height)
        iris_r = np.sqrt(((uu - cu) / iris_ru) ** 2 + ((vv - cv) / iris_rv) ** 2)
        iris_w = np.clip((1.0 - iris_r) / 0.20, 0.0, 1.0).astype(np.float32)
        pupil_w = np.clip((1.0 - iris_r / 0.45) / 0.25, 0.0, 1.0).astype(np.float32)

        eye_coverage = np.maximum(sclera_w, iris_w)
        if np.any(eye_coverage > 0):
            sclera_blend = (0.88 * sclera_w)[..., None]
            out_albedo = (
                out_albedo * (1.0 - sclera_blend)
                + sclera_color[None, None, :] * sclera_blend
            )
            iris_blend = iris_w[..., None]
            out_albedo = (
                out_albedo * (1.0 - iris_blend)
                + iris_color[None, None, :] * iris_blend
            )
            pupil_blend = pupil_w[..., None]
            out_albedo = (
                out_albedo * (1.0 - pupil_blend)
                + pupil_color[None, None, :] * pupil_blend
            )
            out_roughness = (
                out_roughness * (1.0 - eye_coverage) + np.float32(0.25) * eye_coverage
            )

    if rng.random() < 0.35:
        lower_face = (vv >= 0.50) & ~exclusion_mask
        if np.any(lower_face):
            v_ramp = np.clip((vv - 0.52) / 0.10, 0.0, 1.0) * np.clip(
                (0.94 - vv) / 0.08, 0.0, 1.0
            )
            u_ramp = np.clip((0.30 - np.abs(uu - 0.5)) / 0.08, 0.0, 1.0)
            region_w = np.where(lower_face, v_ramp * u_ramp, 0.0).astype(np.float32)
            grain = rng.uniform(0.0, 1.0, size=(height, width)).astype(np.float32)
            grid_size = max(2, min(14, min(height, width)))
            if height == width:
                patch = 0.65 + 0.35 * _value_noise(rng, height, grid_size)
            else:
                # Non-square fallback still stays deterministic using rng.
                patch = 0.65 + 0.35 * _value_noise(rng, max(height, width), grid_size)[:height, :width]
            dots = np.clip((grain - 0.38) / 0.62, 0.0, 1.0) * np.clip(patch, 0.2, 1.0)
            strength = np.float32(rng.uniform(0.20, 0.45))
            stubble = strength * region_w * dots
            out_albedo *= (1.0 - stubble)[..., None]
            out_roughness = out_roughness + np.float32(0.06) * region_w * dots

    return ProceduralTexture(
        albedo_linear=np.clip(out_albedo, 0.0, 1.0).astype(np.float32),
        roughness=np.clip(out_roughness, 0.25, 0.85).astype(np.float32),
    )


def generate_hair_texture(
    rng: np.random.Generator,
    tex_size: int = 512,
    params: dict[str, float] | None = None,
) -> HairTexture:
    """Generate directional strand coverage, color variation, and roughness.

    Strands run along the image's vertical axis. Parameter colors (when present)
    take precedence; otherwise a dark-to-light brown color is sampled from rng.
    """
    size = _positive_tex_size(tex_size)
    if params is not None and not isinstance(params, dict):
        raise TypeError("params must be a dict or None")
    supplied = {} if params is None else params
    density = _brow_value(supplied, "density", 0.75)
    if density < 0.0:
        raise ValueError("density must be non-negative")
    if all(key in supplied for key in ("color_r", "color_g", "color_b")):
        color = np.array(
            [_brow_value(supplied, key, 0.0) for key in ("color_r", "color_g", "color_b")],
            dtype=np.float32,
        )
    else:
        base = float(rng.uniform(0.035, 0.22))
        color = np.array([base * 1.28, base, base * 0.78], dtype=np.float32)
    if np.any(color < 0.0) or np.any(color > 1.0):
        raise ValueError("hair color channels must be in [0, 1]")

    # Narrow, vertically coherent noise gives anisotropic strand structure.
    nx = max(2, min(size, round(size * 0.22)))
    ny = max(2, min(size, round(size * 0.035)))
    grid = rng.uniform(0.0, 1.0, size=(ny, nx)).astype(np.float32)
    grid_x = np.linspace(0.0, 1.0, nx, dtype=np.float32)
    grid_y = np.linspace(0.0, 1.0, ny, dtype=np.float32)
    target = np.linspace(0.0, 1.0, size, dtype=np.float32)
    horizontal = np.stack([np.interp(target, grid_x, row) for row in grid])
    noise = np.stack([np.interp(target, grid_y, horizontal[:, col]) for col in range(size)], axis=1)
    strand_freq = max(1, round(size * (0.10 + min(density, 1.5) * 0.22)))
    x = np.arange(size, dtype=np.float32)[None, :]
    y = np.arange(size, dtype=np.float32)[:, None]
    wiggle = 1.5 * np.sin(y * np.float32(0.035))
    strand_signal = 0.5 + 0.5 * np.sin((x + wiggle) * np.float32(2.0 * np.pi * strand_freq / size))
    coverage = np.clip((strand_signal * 0.68 + noise * 0.32 - 0.40) * 3.2, 0.0, 1.0)
    tip_fade = np.clip(np.minimum((y + 1.0) / max(1.0, size * 0.10),
                                  (size - y) / max(1.0, size * 0.10)), 0.0, 1.0)
    alpha = (coverage * tip_fade * np.float32(min(density, 1.0))).astype(np.float32)
    shade = np.clip(0.78 + 0.38 * noise, 0.0, 1.0).astype(np.float32)
    albedo = np.clip(shade[..., None] * color[None, None, :], 0.0, 1.0).astype(np.float32)
    roughness = np.clip(0.48 + 0.22 * (1.0 - noise), 0.2, 0.9).astype(np.float32)
    return HairTexture(albedo_linear=albedo, alpha=alpha, roughness=roughness)
