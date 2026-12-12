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

from dataclasses import dataclass

import numpy as np

from ml.synth.camera import PhoneCamera, world_to_camera
from ml.synth.model import EvaluatedMesh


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
