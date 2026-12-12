"""Radiance RGBE and real L2 spherical-harmonic environment lighting.

Equirectangular maps start at +Y; longitude increases from +Z toward +X.
SH order is 1, y, z, x, xy, yz, (3y²-1), xz, (x²-z²).
"""
import re
from dataclasses import dataclass
from pathlib import Path

import numpy as np


@dataclass(frozen=True)
class EnvLighting:
    sh_coeffs: np.ndarray
    source: str


def read_hdr_rgbe(path: Path) -> np.ndarray:
    """Read a Radiance RGBE image with -Y +X orientation as linear RGB."""
    with open(path, "rb") as f:
        if f.readline().rstrip(b"\r\n") not in (b"#?RADIANCE", b"#?RGBE"):
            raise ValueError("Invalid Radiance signature")
        formats = []
        while True:
            line = f.readline()
            if not line:
                raise ValueError("Truncated Radiance header")
            line = line.rstrip(b"\r\n")
            if not line:
                break
            if line.startswith(b"FORMAT="):
                formats.append(line)
        if formats != [b"FORMAT=32-bit_rle_rgbe"]:
            raise ValueError("Unsupported Radiance format")
        match = re.fullmatch(rb"-Y ([0-9]+) \+X ([0-9]+)\s*", f.readline())
        if not match:
            raise ValueError("Unsupported Radiance orientation or dimensions")
        h, w = map(int, match.groups())
        if h < 1 or w < 1:
            raise ValueError("Invalid Radiance dimensions")
        pixels = np.empty((h, w, 4), dtype=np.uint8)

        def exact(n):
            data = f.read(n)
            if len(data) != n:
                raise ValueError("Truncated Radiance pixel data")
            return data

        for row in range(h):
            first = exact(4)
            if 8 <= w <= 32767 and first[:2] == b"\x02\x02" and not first[2] & 128:
                if (first[2] << 8 | first[3]) != w:
                    raise ValueError("Invalid Radiance scanline width")
                for channel in range(4):
                    pos = 0
                    while pos < w:
                        code = exact(1)[0]
                        if code > 128:
                            count = code - 128
                            if pos + count > w:
                                raise ValueError("Invalid Radiance RLE run")
                            pixels[row, pos:pos + count, channel] = exact(1)[0]
                        else:
                            count = code
                            if count == 0 or pos + count > w:
                                raise ValueError("Invalid Radiance RLE literal")
                            pixels[row, pos:pos + count, channel] = np.frombuffer(exact(count), dtype=np.uint8)
                        pos += count
            else:
                raw = first + exact((w - 1) * 4)
                pixels[row] = np.frombuffer(raw, dtype=np.uint8).reshape(w, 4)
    exponent = pixels[..., 3].astype(np.int32)
    scale = np.where(exponent == 0, 0.0, np.exp2(exponent - 136))
    return (pixels[..., :3] * scale[..., None]).astype(np.float32)


def _basis(d):
    x, y, z = np.moveaxis(np.asarray(d, dtype=np.float64), -1, 0)
    return np.stack((np.full_like(x, 0.28209479177387814),
                     0.4886025119029199*y, 0.4886025119029199*z,
                     0.4886025119029199*x, 1.0925484305920792*x*y,
                     1.0925484305920792*y*z, 0.31539156525252005*(3*y*y-1),
                     1.0925484305920792*x*z, 0.5462742152960396*(x*x-z*z)), axis=-1)


def _envmap_to_sh_f64(env_rgb: np.ndarray) -> np.ndarray:
    """Project equirectangular linear RGB radiance onto L2 SH in float64."""
    env = np.asarray(env_rgb, dtype=np.float64)
    if env.ndim != 3 or env.shape[2] != 3 or min(env.shape[:2]) < 1 or not np.isfinite(env).all():
        raise ValueError("Expected a finite (H, W, 3) environment map")
    h, w = env.shape[:2]
    # Integrate piecewise-constant pixels in y=cos(theta), phi; dOmega=dy*dphi.
    # Each L2 SH basis function factors into independent 1D integrals over y and phi.
    nodes, weights = np.polynomial.legendre.leggauss(8)
    edges = np.cos(np.arange(h + 1) * np.pi / h)
    dy = (edges[:-1] - edges[1:])[:, None]
    y_pts = ((edges[:-1] + edges[1:]) / 2)[:, None] + (dy / 2) * nodes[None, :]
    wy = (dy / 2) * weights[None, :]
    r_pts = np.sqrt(np.maximum(0.0, 1.0 - y_pts * y_pts))
    r2_pts = r_pts * r_pts

    p_pts = ((np.arange(w) + 0.5) * (2 * np.pi / w))[:, None] + (np.pi / w) * nodes[None, :]
    wp = np.broadcast_to((np.pi / w) * weights[None, :], (w, 8))
    sin_p = np.sin(p_pts)
    cos_p = np.cos(p_pts)

    iy_0 = (wy * 0.28209479177387814).sum(axis=1)
    iy_1 = (wy * (0.4886025119029199 * y_pts)).sum(axis=1)
    iy_r = (wy * (0.4886025119029199 * r_pts)).sum(axis=1)
    iy_yr = (wy * (1.0925484305920792 * y_pts * r_pts)).sum(axis=1)
    iy_6 = (wy * (0.31539156525252005 * (3.0 * y_pts * y_pts - 1.0))).sum(axis=1)
    iy_7 = (wy * (1.0925484305920792 * r2_pts)).sum(axis=1)
    iy_8 = (wy * (0.5462742152960396 * r2_pts)).sum(axis=1)

    p_basis = np.stack(
        (
            wp.sum(axis=1),
            (wp * cos_p).sum(axis=1),
            (wp * sin_p).sum(axis=1),
            (wp * sin_p * cos_p).sum(axis=1),
            (wp * (sin_p * sin_p - cos_p * cos_p)).sum(axis=1),
        ),
        axis=1,
    )
    row_sums = np.tensordot(p_basis, env, axes=([0], [1]))

    result = np.empty((9, 3), dtype=np.float64)
    result[0] = iy_0 @ row_sums[0]
    result[1] = iy_1 @ row_sums[0]
    result[2] = iy_r @ row_sums[1]
    result[3] = iy_r @ row_sums[2]
    result[4] = iy_yr @ row_sums[2]
    result[5] = iy_yr @ row_sums[1]
    result[6] = iy_6 @ row_sums[0]
    result[7] = iy_7 @ row_sums[3]
    result[8] = iy_8 @ row_sums[4]
    return result


def envmap_to_sh(env_rgb: np.ndarray) -> np.ndarray:
    """Project equirectangular linear RGB radiance onto orthonormal real L2 SH."""
    return _envmap_to_sh_f64(env_rgb).astype(np.float32)


def eval_sh_irradiance(normals_world, sh_coeffs) -> np.ndarray:
    """Evaluate cosine-convolved radiance divided by pi for unit world normals."""
    normals = np.asarray(normals_world, dtype=np.float64)
    sh = np.asarray(sh_coeffs, dtype=np.float64)
    if normals.ndim < 1 or normals.shape[-1] != 3 or sh.shape != (9, 3):
        raise ValueError("Expected normals (..., 3) and SH coefficients (9, 3)")
    bands = np.array([1, 2/3, 2/3, 2/3, 1/4, 1/4, 1/4, 1/4, 1/4])
    return np.maximum((_basis(normals) * bands) @ sh, 0).astype(np.float32)


def _temperature_rgb(kelvin):
    """Approximate blackbody sRGB chromaticity, converted to linear RGB."""
    t = kelvin / 100
    red = 255 if t <= 66 else 329.698727446 * (t - 60) ** -0.1332047592
    green = 99.4708025861*np.log(t) - 161.1195681661 if t <= 66 else 288.1221695283*(t-60)**-0.0755148492
    blue = 255 if t >= 66 else (0 if t <= 19 else 138.5177312231*np.log(t-10)-305.0447927307)
    rgb = np.clip(np.array([red, green, blue]) / 255, 0, 1)
    return np.where(rgb <= 0.04045, rgb / 12.92, ((rgb + 0.055) / 1.055)**2.4)


def sample_procedural_sh(rng) -> EnvLighting:
    """Sample sky, fill and a soft key (occasionally a frontal flash)."""
    h, w = 32, 64
    theta = (np.arange(h)[:, None] + 0.5) * np.pi / h
    phi = (np.arange(w)[None, :] + 0.5) * 2*np.pi / w
    x, y, z = np.broadcast_arrays(np.sin(theta)*np.sin(phi), np.cos(theta), np.sin(theta)*np.cos(phi))
    directions = np.stack((x, y, z), axis=-1)
    sky = _temperature_rgb(rng.uniform(4500, 7500))
    key = _temperature_rgb(rng.uniform(3000, 7500))
    if rng.random() < 0.15:
        direction = np.array([0., 0., 1.])
        sharpness = rng.uniform(10, 22)
    else:
        azimuth = rng.uniform(-np.pi/2, np.pi/2) if rng.random() < 0.8 else rng.uniform(-np.pi, np.pi)
        elevation = rng.uniform(0.1, 1.1)
        direction = np.array([np.cos(elevation)*np.sin(azimuth), np.sin(elevation), np.cos(elevation)*np.cos(azimuth)])
        sharpness = rng.uniform(3, 12)
    lobe = np.exp(sharpness * (directions @ direction - 1))
    env = (0.25 + 0.55*np.maximum(y, 0))[..., None]*sky + rng.uniform(1.5, 4)*lobe[..., None]*key + 0.12
    sh = envmap_to_sh(env)
    # The spherical mean of E/pi is L00 / sqrt(4*pi).
    mean = float(np.mean(sh[0])) / np.sqrt(4*np.pi)
    sh *= np.float32(rng.uniform(0.6, 1.4) / mean)
    return EnvLighting(sh, "procedural-sh")

@dataclass(frozen=True)
class PointAreaLight:
    position_world: np.ndarray
    color_rgb: np.ndarray
    radius_m: float


@dataclass(frozen=True)
class FlashLight:
    enabled: bool
    intensity: float
    color_rgb: np.ndarray
    beam_cos_exp: float
    position_world: np.ndarray = None
    forward_world: np.ndarray = None


@dataclass(frozen=True)
class LightingRig:
    env: EnvLighting
    lights: tuple[PointAreaLight, ...]
    flash: FlashLight


def _unit(vector):
    vector = np.asarray(vector, dtype=np.float64)
    return vector / np.maximum(np.linalg.norm(vector, axis=-1, keepdims=True), 1e-12)


def sample_lighting_rig(rng, cam_position_world, cam_forward_world, env=None, light_params=None) -> LightingRig:
    """Sample a camera-relative rig around a face at the world origin.

    Light RGB includes intensity; the finite radius softens near-field falloff.
    """
    params = {} if light_params is None else light_params
    cam_position = np.asarray(cam_position_world, dtype=np.float64).copy()
    forward = _unit(cam_forward_world)
    if cam_position.shape != (3,) or forward.shape != (3,) or np.linalg.norm(forward) < 1e-12:
        raise ValueError("Expected a camera position and nonzero forward vector of shape (3,)")
    base_env = sample_procedural_sh(rng) if env is None else env
    count = int(params.get("n_lights", rng.integers(1, 4)))
    if count < 0:
        raise ValueError("n_lights must be nonnegative")
    flash_enabled = bool(params.get("flash_enabled", False))
    flash_intensity = float(params.get("flash_intensity", 0.0))
    # Keep an average direct-light budget relative to the v1 environment.
    mean_env = max(float(np.mean(base_env.sh_coeffs[0])) / np.sqrt(4*np.pi), 0.0)
    target = rng.uniform(0.7, 1.5)
    env_fraction = min(target, 0.85) if count else target
    sampled_env = EnvLighting(np.asarray(base_env.sh_coeffs) * env_fraction, base_env.source)
    budget = max(target - env_fraction, 0.0) * mean_env
    front = -forward
    up = np.array([0.0, 1.0, 0.0])
    right = np.cross(up, front)
    if np.linalg.norm(right) < 1e-12:
        right = np.cross(np.array([1.0, 0.0, 0.0]), front)
    right = _unit(right)
    lights = []
    for _ in range(count):
        azimuth = rng.uniform(-np.pi/2, np.pi/2) if rng.random() < 0.8 else rng.uniform(-np.pi, np.pi)
        elevation = rng.uniform(0.1, 1.1)
        direction = _unit(np.cos(elevation) * (np.cos(azimuth)*front + np.sin(azimuth)*right)
                          + np.sin(elevation)*up)
        distance = rng.uniform(0.5, 2.0)
        color = _temperature_rgb(rng.uniform(3000, 7500))
        color *= budget * distance**2 / (count * max(float(np.mean(color)), 1e-12))
        lights.append(PointAreaLight(direction * distance, color, rng.uniform(0, 0.2)))
    flash = FlashLight(flash_enabled, flash_intensity, np.ones(3), 8.0, cam_position, forward.copy())
    return LightingRig(sampled_env, tuple(lights), flash)


def shade_surface(pts_world, normals_world, view_dir, albedo, roughness, rig, shadow_vis=None) -> np.ndarray:
    """Shade world-space surfaces with v1 SH and direct Blinn–Phong lighting.

    Visibility's last axis corresponds to rig.lights; flash is unshadowed.
    Area lights use a softened point approximation, without stochastic sampling.
    """
    pts = np.asarray(pts_world, dtype=np.float64)
    normals = _unit(normals_world)
    view = _unit(view_dir)
    albedo = np.asarray(albedo, dtype=np.float64)
    roughness = np.asarray(roughness, dtype=np.float64)
    exponent = np.maximum(2.0 / np.maximum(roughness, 1e-6)**4 - 2.0, 1.0)
    result = albedo * eval_sh_irradiance(normals, rig.env.sh_coeffs)
    luminance = np.asarray(rig.env.sh_coeffs) @ [0.2126, 0.7152, 0.0722]
    key = luminance[[3, 1, 2]].astype(np.float64)
    key = _unit(key) if np.linalg.norm(key) > 1e-12 else np.array([0., 0., 1.])

    def specular(direction):
        half = _unit(view + direction)
        return (np.maximum(np.sum(normals * half, axis=-1), 0.0)**exponent
                * np.maximum(np.sum(normals * direction, axis=-1), 0.0))

    result = result + 0.035 * specular(key)[..., None] * eval_sh_irradiance(key, rig.env.sh_coeffs)
    visibility = None if shadow_vis is None else np.asarray(shadow_vis, dtype=np.float64)
    if visibility is not None and visibility.shape != pts.shape[:-1] + (len(rig.lights),):
        raise ValueError("shadow_vis must have shape (..., number of lights)")
    for index, light in enumerate(rig.lights):
        delta = np.asarray(light.position_world) - pts
        distance_sq = np.sum(delta * delta, axis=-1)
        direction = _unit(delta)
        irradiance = np.asarray(light.color_rgb) / np.maximum(distance_sq[..., None] + light.radius_m**2, 1e-12)
        if visibility is not None:
            irradiance = irradiance * np.clip(visibility[..., index, None], 0, 1)
        cosine = np.maximum(np.sum(normals * direction, axis=-1), 0.0)
        result = result + (albedo * cosine[..., None] + 0.035 * specular(direction)[..., None]) * irradiance
    flash = rig.flash
    if flash.enabled:
        if flash.position_world is None or flash.forward_world is None:
            raise ValueError("Enabled flash requires camera position and forward direction")
        delta = np.asarray(flash.position_world) - pts
        distance_sq = np.sum(delta * delta, axis=-1)
        direction = _unit(delta)
        beam = np.maximum(np.sum(-direction * _unit(flash.forward_world), axis=-1), 0.0)**flash.beam_cos_exp
        irradiance = (flash.intensity * np.asarray(flash.color_rgb) * beam[..., None]
                      / np.maximum(distance_sq[..., None], 1e-12))
        cosine = np.maximum(np.sum(normals * direction, axis=-1), 0.0)
        result = result + (albedo * cosine[..., None] + 0.035 * specular(direction)[..., None]) * irradiance
    return np.maximum(result, 0.0)
