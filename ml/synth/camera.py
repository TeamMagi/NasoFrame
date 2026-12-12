"""Phone optics and a deterministic CPU ISP for synthetic images.

World axes follow ADR 0002: +X is the person's left, +Y up, +Z forward.
As in crates/render/src/camera.rs, camera axes are right/down/forward and
``p_camera = R @ p_world + t``. Projection returns continuous pixel coordinates:
array element [row, col] has center (col + 0.5, row + 0.5). There is no extra
half-pixel shift in projection; image resampling subtracts 0.5 to address arrays.
"""

from dataclasses import dataclass
from io import BytesIO

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter, map_coordinates


@dataclass(frozen=True)
class PhoneCamera:
    fx: float
    fy: float
    cx: float
    cy: float
    width: int
    height: int
    rotation: np.ndarray
    translation: np.ndarray
    k1: float
    k2: float
    focal_eq_mm: float


def build_phone_camera(
    eye, target, up, width, height, focal_eq_mm, k1=0.0, k2=0.0
) -> PhoneCamera:
    """Build a look-at camera with the same axis construction as camera.rs.

    Coincident eye/target use +Z forward; a parallel or zero up vector uses
    a fallback world axis, matching Rust's degenerate look-at behavior.
    """
    eye, target, up = (np.asarray(v, dtype=np.float64) for v in (eye, target, up))
    if any(v.shape != (3,) or not np.isfinite(v).all() for v in (eye, target, up)):
        raise ValueError("eye, target and up must be finite 3-vectors")
    if any(
        isinstance(v, (bool, np.bool_)) or not isinstance(v, (int, np.integer)) or v <= 0
        for v in (width, height)
    ):
        raise ValueError("width and height must be positive integers")
    if not np.isfinite([focal_eq_mm, k1, k2]).all() or focal_eq_mm <= 0:
        raise ValueError("focal length must be positive and optics must be finite")

    forward = target - eye
    length = np.linalg.norm(forward)
    forward = forward / length if length > 1e-12 else np.array([0.0, 0.0, 1.0])
    right = np.cross(forward, up)
    if np.linalg.norm(right) < 1e-12:
        fallback_up = [0.0, 1.0, 0.0] if abs(forward[1]) < 0.9 else [0.0, 0.0, 1.0]
        right = np.cross(forward, fallback_up)
    right /= np.linalg.norm(right)
    down = np.cross(forward, right)
    down /= np.linalg.norm(down)
    rotation = np.stack((right, down, forward))
    focal = float(focal_eq_mm / 36.0 * max(width, height))
    return PhoneCamera(
        fx=focal,
        fy=focal,
        cx=width / 2.0,
        cy=height / 2.0,
        width=int(width),
        height=int(height),
        rotation=rotation,
        translation=-rotation @ eye,
        k1=float(k1),
        k2=float(k2),
        focal_eq_mm=float(focal_eq_mm),
    )


def world_to_camera(cam, pts_world) -> np.ndarray:
    """Transform (..., 3) world points to camera space, in metres."""
    points = np.asarray(pts_world, dtype=np.float64)
    if points.ndim < 1 or points.shape[-1] != 3:
        raise ValueError("points must have shape (..., 3)")
    return points @ cam.rotation.T + cam.translation


def project_points(cam, pts_world, near=0.05) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Project world points with Brown radial distortion.

    Returns (..., 2) pixels, (...) camera z and (...) validity. Validity means
    finite projection and z > near, independent of image bounds. Invalid pixels
    are NaN; depth retains the original z, including for rejected points.
    """
    if not np.isfinite(near) or near < 0:
        raise ValueError("near must be finite and nonnegative")
    points = world_to_camera(cam, pts_world)
    depth = points[..., 2]
    valid = np.isfinite(points).all(axis=-1) & (depth > near)
    xy = np.full(points.shape[:-1] + (2,), np.nan, dtype=np.float64)
    np.divide(points[..., :2], depth[..., None], out=xy, where=valid[..., None])
    with np.errstate(over="ignore", invalid="ignore"):
        r2 = np.sum(xy * xy, axis=-1)
        radial = 1.0 + cam.k1 * r2 + cam.k2 * r2 * r2
        pixels = xy * radial[..., None] * [cam.fx, cam.fy] + [cam.cx, cam.cy]
    valid = valid & np.isfinite(pixels).all(axis=-1)
    return np.where(valid[..., None], pixels, np.nan), depth, valid


_BORDER_MODES = ("constant", "nearest", "reflect", "wrap")


def distort_image(
    img, cam, *, nearest: bool = False, border_mode: str = "constant"
) -> np.ndarray:
    """Warp an (H,W) or (H,W,C) array using inverse Brown distortion.

    Twelve fixed-point iterations invert the mild phone lens coefficients used
    by the sampler. Nearest sampling preserves label IDs; the default is bilinear.
    Shape and dtype are preserved, outside samples use ``border_mode`` (default
    zero-padded ``"constant"``), and zero distortion returns an exact independent
    copy (also for boolean masks).
    """
    if border_mode not in _BORDER_MODES:
        raise ValueError(f"border_mode must be one of {_BORDER_MODES}")
    image = np.asarray(img)
    if image.ndim not in (2, 3) or image.shape[:2] != (cam.height, cam.width):
        raise ValueError("image must have shape (camera.height, camera.width[, C])")
    if cam.k1 == 0.0 and cam.k2 == 0.0:
        return image.copy()

    rows, cols = np.indices(image.shape[:2], dtype=np.float64)
    xd = (cols + 0.5 - cam.cx) / cam.fx
    yd = (rows + 0.5 - cam.cy) / cam.fy
    x, y = xd.copy(), yd.copy()
    with np.errstate(divide="ignore", invalid="ignore", over="ignore"):
        for _ in range(12):
            r2 = x * x + y * y
            radial = 1.0 + cam.k1 * r2 + cam.k2 * r2 * r2
            x, y = xd / radial, yd / radial
        source = np.stack((cam.fy * y + cam.cy - 0.5, cam.fx * x + cam.cx - 0.5))
    source = np.where(np.isfinite(source), source, -1.0)
    options = {
        "order": 0 if nearest else 1,
        "mode": border_mode,
        "cval": 0.0,
        "prefilter": False,
    }
    if image.ndim == 2:
        return map_coordinates(image, source, **options)
    result = np.empty_like(image)
    for channel in range(image.shape[2]):
        result[..., channel] = map_coordinates(image[..., channel], source, **options)
    return result


def apply_phone_isp(
    rgb_linear, rng, wb_gains, blur_sigma, noise_sigma, jpeg_quality
) -> np.ndarray:
    """Apply WB, spatial blur, shot-like noise, sRGB transfer and JPEG.

    Noise has standard deviation noise_sigma * sqrt(max(signal, 0)) in linear
    space. Only the supplied Generator supplies randomness. JPEG uses 4:4:4
    subsampling, optimize=False and progressive=False; repeatability is within
    the same NumPy/Pillow environment, as specified by SPEC.md.
    """
    rgb = np.asarray(rgb_linear, dtype=np.float64)
    gains = np.asarray(wb_gains, dtype=np.float64)
    if rgb.ndim != 3 or rgb.shape[2] != 3 or min(rgb.shape[:2]) == 0:
        raise ValueError("rgb_linear must have nonempty shape (H, W, 3)")
    if not np.isfinite(rgb).all():
        raise ValueError("rgb_linear must be finite")
    if gains.shape != (3,) or not np.isfinite(gains).all() or (gains < 0).any():
        raise ValueError("wb_gains must be three finite nonnegative gains")
    if not np.isfinite([blur_sigma, noise_sigma]).all() or min(blur_sigma, noise_sigma) < 0:
        raise ValueError("blur_sigma and noise_sigma must be finite and nonnegative")
    if (
        isinstance(jpeg_quality, (bool, np.bool_))
        or not isinstance(jpeg_quality, (int, np.integer))
        or not 1 <= jpeg_quality <= 100
    ):
        raise ValueError("jpeg_quality must be an integer in [1, 100]")

    signal = rgb * gains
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
    rgb_u8 = np.rint(srgb * 255.0).astype(np.uint8)
    with BytesIO() as encoded:
        Image.fromarray(rgb_u8).save(
            encoded,
            format="JPEG",
            quality=int(jpeg_quality),
            subsampling=0,
            optimize=False,
            progressive=False,
        )
        encoded.seek(0)
        with Image.open(encoded) as decoded:
            return np.array(decoded.convert("RGB"), dtype=np.uint8)
