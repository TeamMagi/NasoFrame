"""Shade procedural faces, apply phone optics, and retain aligned labels."""

from dataclasses import dataclass
from io import BytesIO

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

from ml.synth.camera import distort_image, project_points
from ml.synth.lighting import eval_sh_irradiance
from ml.synth.raster import rasterize_mesh
from ml.synth.texture import sample_texture_bilinear


@dataclass(frozen=True)
class RenderedSample:
    rgb_u8: np.ndarray
    cam_normal: np.ndarray
    uv: np.ndarray
    depth: np.ndarray
    mask: np.ndarray
    region_seg: np.ndarray
    landmark_names: tuple[str, ...]
    landmarks_2d: np.ndarray
    landmarks_visible: np.ndarray
    jpeg_bytes: bytes = b""


def apply_phone_isp_with_jpeg(
    rgb_linear, rng, wb_gains, blur_sigma, noise_sigma, jpeg_quality
) -> tuple[np.ndarray, bytes]:
    """Byte-returning ISP adapter, matching camera.apply_phone_isp exactly.

    camera.py exposes only decoded pixels. Keep its arithmetic and Pillow
    settings here so publishing never JPEG-encodes those decoded pixels again.
    Parity (including RNG advancement) is checked against the original ISP.
    Inputs here come from the validated sampler and finite rendering buffers.
    """
    signal = np.asarray(rgb_linear, dtype=np.float64) * np.asarray(wb_gains)
    if blur_sigma > 0:
        signal = gaussian_filter(signal, sigma=(blur_sigma, blur_sigma, 0.0))
    if noise_sigma > 0:
        sigma = noise_sigma * np.sqrt(np.maximum(signal, 0.0))
        signal += rng.normal(size=signal.shape) * sigma
    signal = np.clip(signal, 0.0, 1.0)
    srgb = np.where(
        signal <= 0.0031308,
        12.92 * signal,
        1.055 * np.power(signal, 1.0 / 2.4) - 0.055,
    )
    pixels = np.rint(srgb * 255.0).astype(np.uint8)
    with BytesIO() as encoded:
        Image.fromarray(pixels).save(
            encoded,
            format="JPEG",
            quality=int(jpeg_quality),
            subsampling=0,
            optimize=False,
            progressive=False,
        )
        payload = encoded.getvalue()
        encoded.seek(0)
        with Image.open(encoded) as decoded:
            return np.array(decoded.convert("RGB"), dtype=np.uint8), payload


def _shade(buffers, cam, texture, lighting):
    foreground = buffers.mask
    albedo, roughness = sample_texture_bilinear(texture, buffers.uv[foreground])
    normals = buffers.cam_normal[foreground].astype(np.float64) @ cam.rotation
    diffuse = albedo * eval_sh_irradiance(normals, lighting.sh_coeffs)

    # Real SH order is 1,y,z,x,...; the first radiance moment gives the key.
    luminance = np.asarray(lighting.sh_coeffs) @ [0.2126, 0.7152, 0.0722]
    direction = luminance[[3, 1, 2]].astype(np.float64)
    length = np.linalg.norm(direction)
    direction = direction / length if length > 1e-12 else np.array([0.0, 0.0, 1.0])
    rows, cols = np.nonzero(foreground)
    view_camera = -np.column_stack(
        (
            (cols + 0.5 - cam.cx) / cam.fx,
            (rows + 0.5 - cam.cy) / cam.fy,
            np.ones(len(rows)),
        )
    )
    view = view_camera @ cam.rotation
    view /= np.linalg.norm(view, axis=1, keepdims=True)
    half = view + direction
    half /= np.maximum(np.linalg.norm(half, axis=1, keepdims=True), 1e-12)
    exponent = np.maximum(2.0 / roughness**4 - 2.0, 1.0)
    specular = np.maximum(np.sum(normals * half, axis=1), 0.0) ** exponent
    specular *= np.maximum(normals @ direction, 0.0)
    key_rgb = eval_sh_irradiance(direction, lighting.sh_coeffs)
    return diffuse + 0.035 * specular[:, None] * key_rgb


def render_and_label(mesh, cam, texture, lighting, params, rng) -> RenderedSample:
    """Rasterize, shade in world space, warp all maps, then apply the ISP.

    Dense labels are zero outside the nearest-warped mask. Bilinear depth and
    UV are divided by warped coverage to avoid mixing zero background values
    into foreground at silhouettes. Pixel addressing uses floor(x), floor(y).
    """
    buffers = rasterize_mesh(mesh, cam)
    color_a = rng.uniform(0.015, 0.4, 3)
    color_b = rng.uniform(0.015, 0.4, 3) if rng.random() < 0.5 else color_a
    gradient = np.linspace(0, 1, cam.height)[:, None, None]
    rgb = np.broadcast_to(
        color_a * (1 - gradient) + color_b * gradient,
        (cam.height, cam.width, 3),
    ).copy()
    rgb[buffers.mask] = _shade(buffers, cam, texture, lighting)
    rgb = distort_image(rgb, cam)
    mask = distort_image(buffers.mask.astype(np.uint8), cam, nearest=True)
    foreground = mask.astype(bool)
    coverage = distort_image(buffers.mask.astype(np.float32), cam)
    normal = distort_image(buffers.cam_normal, cam)
    normal /= np.maximum(np.linalg.norm(normal, axis=-1, keepdims=True), 1e-12)
    uv = distort_image(buffers.uv, cam) / np.maximum(coverage[..., None], 1e-12)
    depth = distort_image(buffers.depth, cam) / np.maximum(coverage, 1e-12)
    region = distort_image(buffers.region_id, cam, nearest=True)
    for dense in (normal, uv, depth, region):
        dense[~foreground] = 0
    uv = np.clip(uv, 0, 1)

    names = tuple(sorted(mesh.ref_points_world))
    points = np.asarray([mesh.ref_points_world[name] for name in names]).reshape(-1, 3)
    pixels, landmark_depth, valid = project_points(cam, points)
    # Use the stored precision for bounds and pixel selection too: rounding a
    # coordinate just below width to float32 must not leave it marked visible.
    pixels = pixels.astype(np.float32)
    visible = (
        valid
        & (pixels[:, 0] >= 0)
        & (pixels[:, 0] < cam.width)
        & (pixels[:, 1] >= 0)
        & (pixels[:, 1] < cam.height)
    )
    indices = np.flatnonzero(visible)
    cols, rows = np.floor(pixels[indices]).astype(int).T
    visible[indices] &= foreground[rows, cols] & (
        landmark_depth[indices] <= depth[rows, cols] + 0.002
    )
    rgb_u8, jpeg_bytes = apply_phone_isp_with_jpeg(
        rgb,
        rng,
        params.wb_gains_rgb,
        params.blur_sigma_px,
        params.sensor_noise_sigma,
        params.jpeg_quality,
    )
    return RenderedSample(
        rgb_u8=rgb_u8,
        cam_normal=normal.astype(np.float32),
        uv=uv.astype(np.float32),
        depth=depth.astype(np.float32),
        mask=mask,
        region_seg=region,
        landmark_names=names,
        landmarks_2d=pixels.astype(np.float32),
        landmarks_visible=visible,
        jpeg_bytes=jpeg_bytes,
    )
