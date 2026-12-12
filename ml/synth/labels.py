"""Shade procedural faces, apply phone optics, and retain aligned labels."""

from collections.abc import Mapping
from dataclasses import dataclass
from io import BytesIO

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

from ml.synth.augment import (
    apply_color_exposure,
    apply_motion_blur,
    apply_partial_occluder,
    generate_background,
)
from ml.synth.camera import PhoneCamera, distort_image, project_points
from ml.synth.lighting import LightingRig, eval_sh_irradiance, shade_surface
from ml.synth.raster import (
    SceneBuffers,
    rasterize_mesh,
    rasterize_scene,
    shadow_visibility,
)
from ml.synth.sampling import SampleParamsV2
from ml.synth.scene import SEG_CLASSES, SceneMesh
from ml.synth.texture import (
    HairTexture,
    ProceduralTexture,
    apply_brows,
    generate_eyebrow_uv_mask,
    sample_texture_bilinear,
)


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


@dataclass(frozen=True, kw_only=True)
class RenderedSampleV2(RenderedSample):
    """V1 face labels plus full-scene classes and hidden face coverage."""

    seg: np.ndarray
    occlusion: np.ndarray


def _shade_scene(scene, buffers, cam, skin_tex, hair_tex, rig, shadow_strength):
    """Shade every nearest opaque surface, including faces behind dark lenses."""
    surface = buffers.mesh_index >= 0
    rows, cols = np.nonzero(surface)
    albedo = np.empty((len(rows), 3), dtype=np.float32)
    roughness = np.empty(len(rows), dtype=np.float32)
    mesh_indices = buffers.mesh_index[surface]
    uv = buffers.scene_uv[surface]
    for index, mesh in enumerate(scene):
        selected = mesh_indices == index
        if not selected.any():
            continue
        if mesh.is_face or mesh.name == "hair":
            texture = skin_tex if mesh.is_face else hair_tex
            albedo[selected], roughness[selected] = sample_texture_bilinear(
                texture, uv[selected]
            )
        else:
            albedo[selected] = mesh.albedo_rgb
            roughness[selected] = mesh.roughness

    rays = np.column_stack((
        (cols + 0.5 - cam.cx) / cam.fx,
        (rows + 0.5 - cam.cy) / cam.fy,
        np.ones(len(rows)),
    ))
    points_camera = rays * buffers.scene_depth[surface, None]
    points = (points_camera - cam.translation) @ cam.rotation
    normals = buffers.scene_normal[surface].astype(np.float64) @ cam.rotation
    view = -points_camera @ cam.rotation
    visibility = np.empty((len(rows), len(rig.lights)), dtype=np.float32)
    for index, light in enumerate(rig.lights):
        visibility[:, index] = 1.0 - shadow_strength * (
            1.0 - shadow_visibility(scene, light.position_world, points)
        )
    return shade_surface(
        points, normals, view, albedo, roughness, rig, shadow_vis=visibility
    )


def _blend_scene_lenses(rgb, scene, buffers, cam):
    """Resolve lens tint; SceneBuffers already supplies coverage and opacity."""
    lenses = [mesh for mesh in scene if 0 < mesh.alpha < 1]
    covered = buffers.lens_alpha > 0
    if not covered.any():
        return
    if len(lenses) == 1:
        tint = np.asarray(lenses[0].albedo_rgb)
    else:
        # The assembled scene has one lens mesh. Resolve per-mesh tint as well
        # when callers supply several transparent layers with different colors.
        tint = np.zeros_like(rgb)
        nearest = np.full(buffers.scene_depth.shape, np.inf)
        for mesh in lenses:
            layer = rasterize_mesh(mesh, cam)
            wins = layer.mask & (layer.depth < nearest)
            tint[wins] = mesh.albedo_rgb
            nearest[wins] = layer.depth[wins]
        tint = tint[covered]
    alpha = buffers.lens_alpha[covered, None]
    rgb[covered] = rgb[covered] * (1 - alpha) + tint * alpha


def _scene_landmarks(ref_points_world, cam, foreground, depth, scene_depth, occluder):
    """Apply the v1 2 mm visibility rule against face, scene and 2D coverage."""
    refs = {} if ref_points_world is None else ref_points_world
    names = tuple(sorted(refs))
    points = np.asarray([refs[name] for name in names]).reshape(-1, 3)
    pixels, landmark_depth, valid = project_points(cam, points)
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
    visible[indices] &= (
        foreground[rows, cols]
        & ~occluder[rows, cols]
        & (landmark_depth[indices] <= depth[rows, cols] + 0.002)
        & (landmark_depth[indices] <= scene_depth[rows, cols] + 0.002)
    )
    return names, pixels, visible


def render_and_label_v2(
    scene: list[SceneMesh],
    cam: PhoneCamera,
    skin_tex: ProceduralTexture,
    hair_tex: HairTexture,
    rig: LightingRig,
    params: SampleParamsV2,
    rng: np.random.Generator,
    *,
    region_names: tuple[str, ...],
    eyebrow_mask: np.ndarray | None = None,
    ref_points_world: Mapping[str, np.ndarray] | None = None,
    eye_uv_centers: tuple | None = None,
) -> RenderedSampleV2:
    """Render a v2 scene and keep face supervision only where the face is visible.

    Pass EvaluatedMesh.ref_points_world explicitly: SceneMesh does not retain
    reference points. Without it the landmark arrays are empty. Skin is supplied
    before brow application; an optional bool UV mask controls pigment and seg=5.
    All geometry/coverage is warped together before RGB-only motion blur/ISP.
    """
    buffers: SceneBuffers = rasterize_scene(
        scene, cam, alpha_textures={"hair": hair_tex.alpha}, region_names=region_names
    )
    if eyebrow_mask is None:
        eyebrow_mask = generate_eyebrow_uv_mask(
            skin_tex.roughness.shape[0],
            params.brow_params,
            eye_uv_centers=eye_uv_centers,
        )
    skin = apply_brows(
        skin_tex,
        eyebrow_mask,
        rng,
        params.brow_params,
        eye_uv_centers=eye_uv_centers,
    )
    shaded = _shade_scene(
        scene, buffers, cam, skin, hair_tex, rig,
        params.light_params.get("shadow_strength", 1.0),
    )
    aug = params.aug_params
    bg_raw = generate_background(rng, cam.height, cam.width, int(aug.get("bg_style", 0)))
    rgb = bg_raw.copy()
    rgb[buffers.mesh_index >= 0] = shaded
    _blend_scene_lenses(rgb, scene, buffers, cam)
    rgb = apply_color_exposure(
        rgb, aug.get("exposure", 0.0), aug.get("gamma_jitter", 0.0)
    )

    face = buffers.mask.copy()
    seg = buffers.seg_id.copy()
    # Complete the topology and lens decisions from SPEC_V2 without changing
    # raster.py: low-opacity lenses preserve labels but still belong to seg=8.
    for index, name in enumerate(region_names, start=1):
        if name in ("left_ear", "right_ear"):
            seg[face & (buffers.region_id == index)] = SEG_CLASSES.index("ear")
    uv = buffers.uv[face]
    height, width = eyebrow_mask.shape
    brow_xy = np.floor(np.clip(uv, 0, 1) * [width - 1, height - 1] + 0.5).astype(int)
    brows = np.zeros_like(face)
    brows[face] = eyebrow_mask[brow_xy[:, 1], brow_xy[:, 0]]
    seg[brows] = SEG_CLASSES.index("eyebrow")
    seg[buffers.lens_alpha > 0] = SEG_CLASSES.index("glasses")
    occluder = np.zeros_like(face)
    probability = aug.get("occluder_prob", 0.0)
    if probability > 0 and rng.random() < probability:
        rgb, occluder = apply_partial_occluder(rng, rgb)
        face[occluder] = False
        seg[occluder] = SEG_CLASSES.index("occluder")

    # Zero covered labels before interpolation so no hidden face values bleed
    # into the visible silhouette; coverage division retains metric depth/UV.
    normal = np.where(face[..., None], buffers.cam_normal, 0)
    uv = np.where(face[..., None], buffers.uv, 0)
    depth = np.where(face, buffers.depth, 0)
    region = np.where(face, buffers.region_id, 0)
    rgb = distort_image(rgb, cam, border_mode="nearest")
    in_bounds = distort_image(
        np.ones((cam.height, cam.width), dtype=np.uint8), cam, nearest=True
    ).astype(bool)
    if not in_bounds.all():
        bg_exposed = apply_color_exposure(
            bg_raw, aug.get("exposure", 0.0), aug.get("gamma_jitter", 0.0)
        )
        bg_warped = distort_image(bg_exposed, cam, border_mode="nearest")
        rgb[~in_bounds] = bg_warped[~in_bounds]
    mask = distort_image(face.astype(np.uint8), cam, nearest=True)
    foreground = mask.astype(bool)
    coverage = distort_image(face.astype(np.float32), cam)
    normal = distort_image(normal, cam)
    normal /= np.maximum(np.linalg.norm(normal, axis=-1, keepdims=True), 1e-12)
    uv = distort_image(uv, cam) / np.maximum(coverage[..., None], 1e-12)
    depth = distort_image(depth, cam) / np.maximum(coverage, 1e-12)
    region = distort_image(region, cam, nearest=True)
    seg = distort_image(seg, cam, nearest=True)
    occlusion = distort_image(
        (buffers.face_raw_mask & ~face).astype(np.uint8), cam, nearest=True
    )
    for dense in (normal, uv, depth, region):
        dense[~foreground] = 0
    uv = np.clip(uv, 0, 1)

    scene_coverage = distort_image((buffers.mesh_index >= 0).astype(np.float32), cam)
    scene_depth = distort_image(buffers.scene_depth, cam) / np.maximum(scene_coverage, 1e-12)
    occluder = distort_image(occluder, cam, nearest=True)
    names, pixels, visible = _scene_landmarks(
        ref_points_world, cam, foreground, depth, scene_depth, occluder
    )
    rgb = apply_motion_blur(rgb, aug.get("motion_px", 0.0), aug.get("motion_rad", 0.0))
    # The existing byte-returning adapter has pixel/RNG parity with
    # camera.apply_phone_isp and preserves RenderedSample.jpeg_bytes.
    rgb_u8, jpeg_bytes = apply_phone_isp_with_jpeg(
        rgb, rng, params.wb_gains_rgb, params.blur_sigma_px,
        params.sensor_noise_sigma, params.jpeg_quality,
    )
    return RenderedSampleV2(
        rgb_u8=rgb_u8,
        cam_normal=normal.astype(np.float32),
        uv=uv.astype(np.float32),
        depth=depth.astype(np.float32),
        mask=mask,
        region_seg=region,
        landmark_names=names,
        landmarks_2d=pixels,
        landmarks_visible=visible,
        jpeg_bytes=jpeg_bytes,
        seg=seg,
        occlusion=occlusion,
    )
