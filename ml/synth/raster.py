"""Undistorted NumPy triangle rasterization in OpenCV camera coordinates.

Projection is (fx*x/z + cx, fy*y/z + cy), without a half-pixel shift;
coverage is sampled at (col + 0.5, row + 0.5), as in camera.py.
With the model's outward cross-product normals and camera y pointing down,
front faces have negative signed screen area. For a front-facing plane
perpendicular to the optical axis this also means camera normal z < 0.

Version 1 does not clip triangles: any vertex with z <= near rejects the
entire face. All edges are inclusive; overlapping edges and equal depths
are resolved by the smaller original face index. Lens distortion belongs
to the subsequent label/image warp, never this rasterizer.
"""

from dataclasses import dataclass, replace

import numpy as np

from ml.synth.camera import PhoneCamera, build_phone_camera, world_to_camera
from ml.synth.model import EvaluatedMesh
from ml.synth.scene import SceneMesh


@dataclass(frozen=True)
class RasterBuffers:
    mask: np.ndarray
    depth: np.ndarray
    cam_normal: np.ndarray
    uv: np.ndarray
    region_id: np.ndarray
    face_id: np.ndarray


def rasterize_mesh(
    mesh: EvaluatedMesh, cam: PhoneCamera, near=0.05, cull_backface=True
) -> RasterBuffers:
    """Render metric camera z and perspective-correct normals/UV/regions.

    Region IDs come from the corner with the largest perspective-correct
    barycentric weight (first corner wins a weight tie). Normals are rotated
    without translation, interpolated, then normalized. A cancelling normal
    uses the geometric face normal. Background labels are zero, except
    face_id, which is -1. Inputs are not modified.

    Only triangles are visited in Python; coverage and interpolation within
    each clipped screen bounding box use NumPy arrays. Visibility uses float64
    depth internally so distinct depths cannot tie through float32 rounding.
    """
    if not np.isfinite(near) or near < 0:
        raise ValueError("near must be finite and nonnegative")

    shape = (cam.height, cam.width)
    result = RasterBuffers(
        mask=np.zeros(shape, dtype=bool),
        depth=np.zeros(shape, dtype=np.float32),
        cam_normal=np.zeros(shape + (3,), dtype=np.float32),
        uv=np.zeros(shape + (2,), dtype=np.float32),
        region_id=np.zeros(shape, dtype=np.uint8),
        face_id=np.full(shape, -1, dtype=np.int32),
    )
    points = world_to_camera(cam, mesh.vertices_world)
    normals = np.asarray(mesh.normals_world) @ cam.rotation.T
    valid = np.isfinite(points).all(axis=1) & (points[:, 2] > near)
    pixels = np.full((len(points), 2), np.nan, dtype=np.float64)
    with np.errstate(over="ignore", invalid="ignore"):
        # Match project_points(k1=k2=0), including operation order.
        pixels[valid] = (
            points[valid, :2] / points[valid, 2, None] * [cam.fx, cam.fy]
            + [cam.cx, cam.cy]
        )
    valid &= np.isfinite(pixels).all(axis=1)
    z_buffer = np.full(shape, np.inf, dtype=np.float64)

    for face_id, face in enumerate(mesh.faces):
        if not valid[face].all():
            continue
        triangle = pixels[face]
        a, b, c = triangle
        area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        if not np.isfinite(area) or area == 0 or (cull_backface and area > 0):
            continue

        low, high = triangle.min(axis=0), triangle.max(axis=0)
        if (
            high[0] < 0.5 or high[1] < 0.5
            or low[0] > cam.width - 0.5 or low[1] > cam.height - 0.5
        ):
            continue
        # Conservative integer bounds avoid losing a center on a rounded edge.
        x0, y0 = np.floor(np.maximum(low, 0)).astype(np.int64)
        x1, y1 = np.floor(
            np.minimum(high, [cam.width - 1, cam.height - 1])
        ).astype(np.int64)
        x = np.arange(x0, x1 + 1, dtype=np.float64)[None, :] + 0.5
        y = np.arange(y0, y1 + 1, dtype=np.float64)[:, None] + 0.5

        def edge(p, q, *, x=x, y=y):
            return (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])

        bary = np.stack((edge(b, c), edge(c, a), edge(a, b)), axis=-1) / area
        # Roundoff tolerance is in dimensionless barycentric coordinates.
        inside = np.all(bary >= -1e-12, axis=-1)
        rows, cols = np.nonzero(inside)
        if not len(rows):
            continue
        weights = np.maximum(bary[rows, cols], 0.0)
        weights /= weights.sum(axis=1, keepdims=True)
        weights /= points[face, 2]
        inverse_z = weights.sum(axis=1)
        depth = 1.0 / inverse_z
        weights /= inverse_z[:, None]
        rows, cols = rows + y0, cols + x0
        # Faces are visited in ascending ID order: strict < keeps the smaller
        # ID at exact equality, including shared edges and duplicate faces.
        wins = depth < z_buffer[rows, cols]
        if not wins.any():
            continue
        rows, cols = rows[wins], cols[wins]
        depth, weights = depth[wins], weights[wins]
        interpolated = weights @ normals[face]
        lengths = np.linalg.norm(interpolated, axis=1)
        nonzero = lengths > 0
        interpolated[nonzero] /= lengths[nonzero, None]
        if not nonzero.all():
            camera_triangle = points[face]
            geometric = np.cross(
                camera_triangle[1] - camera_triangle[0],
                camera_triangle[2] - camera_triangle[0],
            )
            interpolated[~nonzero] = geometric / np.linalg.norm(geometric)

        z_buffer[rows, cols] = depth
        result.mask[rows, cols] = True
        result.depth[rows, cols] = depth
        result.cam_normal[rows, cols] = interpolated
        result.uv[rows, cols] = weights @ mesh.uv[face]
        result.region_id[rows, cols] = mesh.region_ids[
            face[np.argmax(weights, axis=1)]
        ]
        result.face_id[rows, cols] = face_id

    return result


@dataclass(frozen=True)
class SceneBuffers(RasterBuffers):
    """Visible face labels, opaque scene surfaces and a separate lens layer."""

    seg_id: np.ndarray
    face_raw_mask: np.ndarray
    mesh_index: np.ndarray
    scene_depth: np.ndarray
    scene_normal: np.ndarray
    scene_uv: np.ndarray
    lens_alpha: np.ndarray


def _sample_alpha(texture, uv):
    """Bilinear, edge-clamped UV sampling; v increases from top to bottom."""
    height, width = texture.shape
    xy = np.clip(uv, 0, 1) * [width - 1, height - 1]
    x0, y0 = np.floor(xy).astype(np.intp).T
    x1, y1 = np.minimum(x0 + 1, width - 1), np.minimum(y0 + 1, height - 1)
    wx, wy = (xy - np.column_stack((x0, y0))).T
    top = texture[y0, x0] * (1 - wx) + texture[y0, x1] * wx
    bottom = texture[y1, x0] * (1 - wx) + texture[y1, x1] * wx
    return top * (1 - wy) + bottom * wy


def _draw_scene_mesh(
    mesh, cam, z_buffer, *, near, cull_backface=True, texture=None,
    buffers=None, mesh_index=0, lens_alpha=None,
):
    """Draw into shared float64 depth; optional outputs avoid shadow shading work.

    Coverage, perspective interpolation and depth ties follow rasterize_mesh.
    Keeping the v2 loop separate leaves the v1 implementation unchanged.
    """
    points = world_to_camera(cam, mesh.vertices_world)
    normals = None if buffers is None else np.asarray(mesh.normals_world) @ cam.rotation.T
    valid = np.isfinite(points).all(axis=1) & (points[:, 2] > near)
    pixels = np.full((len(points), 2), np.nan, dtype=np.float64)
    with np.errstate(over="ignore", invalid="ignore"):
        pixels[valid] = (
            points[valid, :2] / points[valid, 2, None] * [cam.fx, cam.fy]
            + [cam.cx, cam.cy]
        )
    valid &= np.isfinite(pixels).all(axis=1)

    for face_id, face in enumerate(mesh.faces):
        if not valid[face].all():
            continue
        triangle = pixels[face]
        a, b, c = triangle
        area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        if not np.isfinite(area) or area == 0 or (cull_backface and area > 0):
            continue
        low, high = triangle.min(axis=0), triangle.max(axis=0)
        if (
            high[0] < 0.5 or high[1] < 0.5
            or low[0] > cam.width - 0.5 or low[1] > cam.height - 0.5
        ):
            continue
        x0, y0 = np.floor(np.maximum(low, 0)).astype(np.int64)
        x1, y1 = np.floor(
            np.minimum(high, [cam.width - 1, cam.height - 1])
        ).astype(np.int64)
        x = np.arange(x0, x1 + 1, dtype=np.float64)[None, :] + 0.5
        y = np.arange(y0, y1 + 1, dtype=np.float64)[:, None] + 0.5

        def edge(p, q, *, x=x, y=y):
            return (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])

        bary = np.stack((edge(b, c), edge(c, a), edge(a, b)), axis=-1) / area
        rows, cols = np.nonzero(np.all(bary >= -1e-12, axis=-1))
        if not len(rows):
            continue
        weights = np.maximum(bary[rows, cols], 0.0)
        weights /= weights.sum(axis=1, keepdims=True)
        weights /= points[face, 2]
        inverse_z = weights.sum(axis=1)
        depth = 1.0 / inverse_z
        weights /= inverse_z[:, None]
        rows, cols = rows + y0, cols + x0
        wins = depth < z_buffer[rows, cols]
        if texture is not None:
            # Cut out before committing depth: a farther triangle of this same
            # mesh can still be visible through a hole in its front surface.
            candidates = np.flatnonzero(wins)
            wins[candidates] &= (
                _sample_alpha(texture, weights[candidates] @ mesh.uv[face]) >= 0.35
            )
        if not wins.any():
            continue
        rows, cols = rows[wins], cols[wins]
        depth, weights = depth[wins], weights[wins]
        z_buffer[rows, cols] = depth
        if lens_alpha is not None:
            lens_alpha[rows, cols] = mesh.alpha
        if buffers is None:
            continue

        interpolated = weights @ normals[face]
        lengths = np.linalg.norm(interpolated, axis=1)
        nonzero = lengths > 0
        interpolated[nonzero] /= lengths[nonzero, None]
        if not nonzero.all():
            camera_triangle = points[face]
            geometric = np.cross(
                camera_triangle[1] - camera_triangle[0],
                camera_triangle[2] - camera_triangle[0],
            )
            interpolated[~nonzero] = geometric / np.linalg.norm(geometric)
        buffers.scene_depth[rows, cols] = depth
        buffers.scene_normal[rows, cols] = interpolated
        buffers.scene_uv[rows, cols] = weights @ mesh.uv[face]
        buffers.mesh_index[rows, cols] = mesh_index
        buffers.seg_id[rows, cols] = mesh.seg_id
        if mesh.is_face:
            buffers.region_id[rows, cols] = mesh.region_ids[
                face[np.argmax(weights, axis=1)]
            ]
            buffers.face_id[rows, cols] = face_id


def rasterize_scene(
    meshes: list[SceneMesh], cam: PhoneCamera,
    alpha_textures: dict[str, np.ndarray] | None = None, near=0.05,
    region_names: tuple[str, ...] | None = None,
) -> SceneBuffers:
    """Rasterize opaque meshes together, then resolve the nearest foreground lens.

    Face fields retain v1 meanings and background values. Region IDs are
    one-based indices into FaceAsset.region_names; absent/unknown names map to
    skin. Lenses never write opaque depth. Alpha <= 0.5 preserves face labels
    and face segmentation; alpha > 0.5 hides face labels and assigns class 8.
    Equal depths retain the earlier mesh, then the smaller triangle index.
    """
    if not np.isfinite(near) or near < 0:
        raise ValueError("near must be finite and nonnegative")
    if len(meshes) > np.iinfo(np.int16).max + 1:
        raise ValueError("too many meshes for int16 mesh_index")
    textures = {}
    for name, texture in (alpha_textures or {}).items():
        texture = np.asarray(texture)
        if (
            texture.ndim != 2 or min(texture.shape) < 1
            or not np.isfinite(texture).all()
            or np.any((texture < 0) | (texture > 1))
        ):
            raise ValueError("alpha textures must be nonempty finite (H, W) maps in [0, 1]")
        textures[name] = texture

    shape = (cam.height, cam.width)
    result = SceneBuffers(
        mask=np.zeros(shape, dtype=bool),
        depth=np.zeros(shape, dtype=np.float32),
        cam_normal=np.zeros(shape + (3,), dtype=np.float32),
        uv=np.zeros(shape + (2,), dtype=np.float32),
        region_id=np.zeros(shape, dtype=np.uint8),
        face_id=np.full(shape, -1, dtype=np.int32),
        seg_id=np.zeros(shape, dtype=np.uint8),
        face_raw_mask=np.zeros(shape, dtype=bool),
        mesh_index=np.full(shape, -1, dtype=np.int16),
        scene_depth=np.zeros(shape, dtype=np.float32),
        scene_normal=np.zeros(shape + (3,), dtype=np.float32),
        scene_uv=np.zeros(shape + (2,), dtype=np.float32),
        lens_alpha=np.zeros(shape, dtype=np.float32),
    )
    opaque_z = np.full(shape, np.inf, dtype=np.float64)
    for index, mesh in enumerate(meshes):
        if mesh.is_face:
            result.face_raw_mask[:] |= rasterize_mesh(mesh, cam, near=near).mask
        if mesh.alpha >= 1:
            _draw_scene_mesh(
                mesh, cam, opaque_z, near=near, texture=textures.get(mesh.name),
                buffers=result, mesh_index=index,
            )

    # Starting at opaque depth excludes lenses behind any opaque surface,
    # including lenses whose float32 depths would round to the same value.
    lens_z = opaque_z.copy()
    for mesh in meshes:
        if 0 < mesh.alpha < 1:
            _draw_scene_mesh(
                mesh, cam, lens_z, near=near, texture=textures.get(mesh.name),
                lens_alpha=result.lens_alpha,
            )
    for index, mesh in enumerate(meshes):
        if mesh.is_face:
            result.mask[:] |= result.mesh_index == index
    result.mask[:] &= result.lens_alpha <= 0.5
    visible = result.mask
    result.depth[visible] = result.scene_depth[visible]
    result.cam_normal[visible] = result.scene_normal[visible]
    result.uv[visible] = result.scene_uv[visible]
    result.region_id[~visible] = 0
    result.face_id[~visible] = -1
    classes = np.ones(256, dtype=np.uint8)
    for index, name in enumerate(region_names or (), start=1):
        if index < len(classes):
            classes[index] = {"nose": 2, "lips": 3, "left_eye": 4, "right_eye": 4}.get(
                name, 1
            )
    result.seg_id[visible] = classes[result.region_id[visible]]
    result.seg_id[result.lens_alpha > 0.5] = 8
    return result


def shadow_visibility(meshes, light_pos_world, pts_world, size=128) -> np.ndarray:
    """Return (N,) float32 visibility using an opaque perspective shadow map.

    Aim at the opaque scene's bounding-box center and fit its forward vertices
    with a 5% border. Shadow casters are two-sided. A fixed 3 mm camera-z bias
    limits self-shadowing; points outside the map or behind the light are lit.
    Transparent lenses do not cast shadows. No texture input is available here,
    so alpha-tested meshes cast their geometric silhouette.
    """
    points = np.asarray(pts_world, dtype=np.float64)
    light = np.asarray(light_pos_world, dtype=np.float64)
    if points.ndim != 2 or points.shape[1] != 3 or not np.isfinite(points).all():
        raise ValueError("pts_world must have finite shape (N, 3)")
    if light.shape != (3,) or not np.isfinite(light).all():
        raise ValueError("light_pos_world must be a finite 3-vector")
    if isinstance(size, (bool, np.bool_)) or not isinstance(size, (int, np.integer)) or size < 1:
        raise ValueError("size must be a positive integer")
    visibility = np.ones(len(points), dtype=np.float32)
    opaque = [mesh for mesh in meshes if mesh.alpha >= 1 and len(mesh.faces)]
    if not opaque or not len(points):
        return visibility
    vertices = np.concatenate([mesh.vertices_world for mesh in opaque])
    center = (vertices.min(axis=0) + vertices.max(axis=0)) / 2
    cam = build_phone_camera(light, center, [0, 1, 0], size, size, 18)
    camera_vertices = world_to_camera(cam, vertices)
    near = 1e-6
    forward = camera_vertices[:, 2] > near
    if not forward.any():
        return visibility
    extent = np.max(np.abs(
        camera_vertices[forward, :2] / camera_vertices[forward, 2, None]
    ))
    focal = size / (2 * 1.05 * max(float(extent), 1e-3))
    cam = replace(cam, fx=focal, fy=focal)
    depth_map = np.full((size, size), np.inf, dtype=np.float64)
    for mesh in opaque:
        _draw_scene_mesh(mesh, cam, depth_map, near=near, cull_backface=False)

    camera_points = world_to_camera(cam, points)
    valid = camera_points[:, 2] > near
    pixels = np.full((len(points), 2), np.nan, dtype=np.float64)
    with np.errstate(over="ignore", invalid="ignore"):
        pixels[valid] = (
            camera_points[valid, :2] / camera_points[valid, 2, None] * focal
            + [cam.cx, cam.cy]
        )
    valid &= np.isfinite(pixels).all(axis=1)
    valid &= np.all((pixels >= 0) & (pixels < size), axis=1)
    indices = np.flatnonzero(valid)
    cols, rows = np.floor(pixels[valid]).astype(np.intp).T
    visibility[indices] = camera_points[valid, 2] <= depth_map[rows, cols] + 0.003
    return visibility
