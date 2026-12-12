"""Procedural accessories in metres: +Y up, +Z forward, +X subject's left.

Geometry is fitted to the evaluated face, including its translation. Only
clothing colour consumes randomness; all other variation comes from params.
"""

from __future__ import annotations

from itertools import pairwise

import numpy as np

from ml.synth.model import EvaluatedMesh, FaceAsset
from ml.synth.sampling import SampleParamsV2
from ml.synth.scene import SEG_CLASSES, SceneMesh, face_scene_mesh


def _unit(vectors: np.ndarray) -> np.ndarray:
    lengths = np.linalg.norm(vectors, axis=-1, keepdims=True)
    return np.divide(
        vectors, lengths, out=np.broadcast_to([0.0, 0.0, 1.0], vectors.shape).copy(),
        where=lengths > 1e-15,
    )


def _region(asset: FaceAsset, mesh: EvaluatedMesh, name: str) -> np.ndarray:
    if name not in asset.region_names:
        return np.zeros(len(mesh.vertices_world), dtype=bool)
    return mesh.region_ids == asset.region_names.index(name) + 1


def _reference(asset, mesh, name, fallback):
    if name in mesh.ref_points_world:
        return np.array(mesh.ref_points_world[name], dtype=np.float64, copy=True)
    if name in asset.reference_vertices:
        split = np.flatnonzero(asset.source_vertex == asset.reference_vertices[name])
        if len(split):
            return mesh.vertices_world[split[0]].copy()
    points = mesh.vertices_world[_region(asset, mesh, name)]
    # UV seam duplicates must not bias an anatomical region's centre.
    return np.unique(points, axis=0).mean(axis=0) if len(points) else fallback.copy()


def _eyes(asset, mesh):
    lo, hi = mesh.vertices_world.min(axis=0), mesh.vertices_world.max(axis=0)
    middle = (lo + hi) / 2
    fallback = middle + [0, (hi[1] - lo[1]) * 0.15, (hi[2] - lo[2]) * 0.35]
    separation = max((hi[0] - lo[0]) * 0.22, 0.025)
    return (
        _reference(asset, mesh, "left_eye", fallback + [separation, 0, 0]),
        _reference(asset, mesh, "right_eye", fallback - [separation, 0, 0]),
    )


def _cylindrical_uv(vertices):
    lo, hi = vertices.min(axis=0), vertices.max(axis=0)
    relative = vertices - (lo + hi) / 2
    return np.column_stack((
        0.5 + np.arctan2(relative[:, 0], relative[:, 2]) / (2 * np.pi),
        (hi[1] - vertices[:, 1]) / max(hi[1] - lo[1], 1e-12),
    ))


def _scene(name, seg_name, vertices, faces, *, uv=None, alpha=1.0,
           albedo=(0.2, 0.2, 0.2), roughness=0.5):
    vertices = np.asarray(vertices, dtype=np.float64)
    faces = np.asarray(faces, dtype=np.int32)
    triangles = vertices[faces]
    area = np.cross(triangles[:, 1] - triangles[:, 0],
                    triangles[:, 2] - triangles[:, 0])
    normals = np.zeros_like(vertices)
    for corner in range(3):
        np.add.at(normals, faces[:, corner], area)
    return SceneMesh(
        name=name, vertices_world=vertices, normals_world=_unit(normals),
        uv=_cylindrical_uv(vertices) if uv is None else uv,
        faces=faces, seg_id=SEG_CLASSES.index(seg_name),
        region_ids=np.zeros(len(vertices), dtype=np.uint8), is_face=False,
        alpha=float(alpha), albedo_rgb=tuple(float(c) for c in albedo),
        roughness=roughness,
    )


def _join(parts):
    vertices, faces = [], []
    offset = 0
    for points, triangles in parts:
        vertices.append(points)
        faces.append(triangles + offset)
        offset += len(points)
    return np.concatenate(vertices), np.concatenate(faces)


def _tube(path, radius=0.0015, *, closed=False):
    """Sweep an eight-sided tube, keeping its winding outward."""
    path = np.asarray(path, dtype=np.float64)
    tangents = _unit(np.roll(path, -1, axis=0) - np.roll(path, 1, axis=0)
                     if closed else np.gradient(path, axis=0))
    axis = np.eye(3)[np.argmin(np.max(np.abs(tangents), axis=0))]
    across = _unit(np.cross(tangents, axis))
    other = np.cross(tangents, across)
    angle = np.arange(8) * (2 * np.pi / 8)
    normals = (across[:, None] * np.cos(angle)[None, :, None]
               + other[:, None] * np.sin(angle)[None, :, None])
    vertices = (path[:, None] + radius * normals).reshape(-1, 3)
    rows = np.arange(len(path) if closed else len(path) - 1)[:, None]
    columns = np.arange(8)[None, :]
    a = rows * 8 + columns
    b = rows * 8 + (columns + 1) % 8
    c = ((rows + 1) % len(path)) * 8 + columns
    d = ((rows + 1) % len(path)) * 8 + (columns + 1) % 8
    faces = np.stack((np.stack((a, b, c), -1), np.stack((b, d, c), -1)), -2)
    faces = faces.reshape(-1, 3)
    triangles = vertices[faces]
    winding = np.cross(triangles[:, 1] - triangles[:, 0],
                       triangles[:, 2] - triangles[:, 0])
    inward = np.sum(winding * normals.reshape(-1, 3)[faces].mean(axis=1), axis=1) < 0
    faces[inward] = faces[inward, ::-1]
    return vertices, faces


def _lathe(center, radii, heights, *, angles=None):
    """Revolve a top-to-bottom elliptical profile; use a single crown pole."""
    closed = angles is None
    if angles is None:
        angles = np.arange(48) * (2 * np.pi / 48)
    count = len(angles)
    points, rings, faces = [], [], []
    for (rx, rz), y in zip(radii, heights):
        if rx == 0 and rz == 0:
            rings.append(np.array([len(points)]))
            points.append(np.asarray(center) + [0, y, 0])
        else:
            rings.append(np.arange(len(points), len(points) + count))
            points.extend(np.asarray(center) + np.column_stack((
                rx * np.sin(angles), np.full(count, y), rz * np.cos(angles),
            )))
    for upper, lower in pairwise(rings):
        for j in range(count if closed else count - 1):
            k = (j + 1) % count
            if len(upper) == 1:
                faces.append((upper[0], lower[j], lower[k]))
            else:
                faces.extend(((upper[j], lower[j], upper[k]),
                              (upper[k], lower[j], lower[k])))
    return np.asarray(points), np.asarray(faces, dtype=np.int32)


def build_hair_shell(
    asset: FaceAsset, face_mesh: EvaluatedMesh, rng: np.random.Generator,
    params: dict[str, float],
) -> SceneMesh | None:
    """Offset scalp and upper-face triangles along the source face normals."""
    if params.get("enabled", 0.0) < 0.5 or not len(face_mesh.faces):
        return None
    vertices = face_mesh.vertices_world
    height = max(float(np.ptp(vertices[:, 1])), 1e-6)
    eyes = _eyes(asset, face_mesh)
    hairline = max(eyes[0][1], eyes[1][1]) + max(0.012, height * 0.10)
    selected = _region(asset, face_mesh, "scalp") | (
        _region(asset, face_mesh, "face") & (vertices[:, 1] > hairline)
    )
    if "scalp" not in asset.region_names and "face" not in asset.region_names:
        selected = vertices[:, 1] > hairline
    triangles = face_mesh.faces[np.all(selected[face_mesh.faces], axis=1)]
    if not len(triangles):
        return None
    source, faces = np.unique(triangles, return_inverse=True)
    points = vertices[source]
    elevation = (points[:, 1] - points[:, 1].min()) / max(np.ptp(points[:, 1]), 1e-6)
    style = int(params.get("style", 0)) % 3
    profile = 0.3 + 0.7 * elevation ** (0.7 if style == 1 else 1.5)
    if style == 2:
        profile *= 0.85 + 0.15 * np.cos(2 * np.pi * _cylindrical_uv(points)[:, 0]) ** 2
    distance = max(params.get("offset_m", 0.005), 0.0)
    distance = distance + max(params.get("length_m", 0.03), 0.0) * profile
    points = points + _unit(face_mesh.normals_world[source]) * distance[:, None]
    color = tuple(params.get(f"color_{c}", default)
                  for c, default in zip("rgb", (0.08, 0.035, 0.02)))
    return _scene("hair", "hair", points, faces.reshape(-1, 3), albedo=color,
                  roughness=0.75)


def _rim(center, radius, style, *, upper=False):
    angles = (np.linspace(0, np.pi, 25) if upper
              else np.arange(48) * (2 * np.pi / 48))
    x, y = np.cos(angles), np.sin(angles)
    if style == 1:
        # sqrt would magnify roundoff at the four axes and break symmetry.
        x[np.abs(x) < 1e-14] = 0
        y[np.abs(y) < 1e-14] = 0
        x, y = np.sign(x) * np.sqrt(np.abs(x)), 0.75 * np.sign(y) * np.sqrt(np.abs(y))
    return center + radius * np.column_stack((x, y, np.zeros_like(x)))


def build_glasses_meshes(
    asset: FaceAsset, face_mesh: EvaluatedMesh, rng: np.random.Generator,
    params: dict[str, float],
) -> list[SceneMesh]:
    """Two rims, a bridge and backward temples, with a separate tinted lens mesh."""
    if params.get("enabled", 0.0) < 0.5 or not len(face_mesh.vertices_world):
        return []
    eyes = _eyes(asset, face_mesh)
    centers = [eye + [0, 0, 0.012] for eye in eyes]
    radius = max(float(params.get("frame_r_m", 0.024)), 0.001)
    style = int(params.get("style", 0)) % 3
    frame_parts = [_tube(_rim(c, radius, style, upper=style == 2), closed=style != 2)
                   for c in centers]
    inner_left, inner_right = centers[0] - [radius, 0, 0], centers[1] + [radius, 0, 0]
    t = np.linspace(0, 1, 9)
    bridge = inner_left * (1 - t[:, None]) + inner_right * t[:, None]
    bridge[:, 1] += 0.003 * np.sin(np.pi * t)
    frame_parts.append(_tube(bridge))
    depth = float(np.ptp(face_mesh.vertices_world[:, 2]))
    for center, side in zip(centers, (1, -1)):
        outer = center + [side * radius, 0, 0]
        temple = np.array([outer, outer + [side * 0.005, 0, -0.012],
                           outer + [side * 0.005, -0.006, -max(0.07, depth * 0.65)]])
        frame_parts.append(_tube(temple))
    frame = _scene("glasses_frame", "glasses", *_join(frame_parts),
                   albedo=(0.035, 0.035, 0.04), roughness=0.3)
    lens_parts, lens_uv = [], []
    for center in centers:
        center = center - [0, 0, 0.0005]
        rim = _rim(center, radius * 0.94, style)
        points = np.vstack((center, rim))
        index = np.arange(len(rim))
        faces = np.column_stack((np.zeros(len(rim), dtype=np.int32),
                                 index + 1, (index + 1) % len(rim) + 1))
        lens_parts.append((points, faces))
        lens_uv.append(0.5 + (points[:, :2] - center[:2]) / (2 * radius))
    tint = tuple(params.get(f"tint_{c}", 0.85) for c in "rgb")
    lens = _scene("glasses_lens", "glasses", *_join(lens_parts),
                  uv=np.concatenate(lens_uv), alpha=params.get("lens_alpha", 0.3),
                  albedo=tint, roughness=0.08)
    return [frame, lens]


def build_hat_mesh(
    asset: FaceAsset, face_mesh: EvaluatedMesh, rng: np.random.Generator,
    params: dict[str, float],
) -> SceneMesh | None:
    """Fit a cap (with visor), beanie or open headband above the scalp."""
    if params.get("enabled", 0.0) < 0.5 or not len(face_mesh.vertices_world):
        return None
    vertices = face_mesh.vertices_world
    lo, hi = vertices.min(axis=0), vertices.max(axis=0)
    center = (lo + hi) / 2
    scalp = vertices[_region(asset, face_mesh, "scalp")]
    top = float(scalp[:, 1].max()) if len(scalp) else hi[1]
    base = top - min(0.035, (hi[1] - lo[1]) * 0.16)
    center[1] = base
    rx, rz = np.maximum((hi - lo)[[0, 2]] * 0.54, 0.035)
    height = max(float(params.get("height_m", 0.06)), 0.005)
    style = int(params.get("style", 0)) % 3
    if style == 2:
        radii = [(rx, rz), (rx, rz)]
        heights = [min(height, 0.035), 0.0]
    else:
        angle = np.linspace(0, np.pi / 2, 12)
        radii = np.sin(angle)[:, None] * [rx, rz]
        heights = np.cos(angle) * (top - base + height * (1.2 if style == 1 else 1))
        if style == 1:
            radii = np.vstack((radii, [rx * 1.03, rz * 1.03]))
            heights = np.append(heights, -0.012)
    parts = [_lathe(center, radii, heights)]
    if style == 0:
        parts.append(_lathe(center, [(rx, rz), (rx * 1.12, rz * 1.55)],
                            [-0.001, -0.008], angles=np.linspace(-1.1, 1.1, 25)))
    return _scene("hat", "occluder", *_join(parts), albedo=(0.12, 0.16, 0.24),
                  roughness=0.85)


def build_clothing_mesh(
    face_mesh: EvaluatedMesh, rng: np.random.Generator,
) -> SceneMesh | None:
    """Flare a collar into shoulders beneath the lowest neck vertices.

    EvaluatedMesh carries numeric region IDs without their names. Fit its lower
    geometric band instead, which also works for assets without a neck region.
    """
    vertices = face_mesh.vertices_world
    if not len(vertices):
        return None
    lo, hi = vertices.min(axis=0), vertices.max(axis=0)
    lower = vertices[vertices[:, 1] <= lo[1] + (hi[1] - lo[1]) * 0.12]
    center = (lower.min(axis=0) + lower.max(axis=0)) / 2
    chin = face_mesh.ref_points_world.get("chin", lo)
    center[1] = min(lo[1] - 0.003, chin[1] - 0.008)
    neck_x, neck_z = np.maximum(np.ptp(lower, axis=0)[[0, 2]] * 0.55, [0.028, 0.025])
    shoulder = max((hi[0] - lo[0]) * 0.9, neck_x * 1.8, 0.11)
    radii = [(neck_x, neck_z), (neck_x * 1.06, neck_z * 1.06),
             (shoulder * 0.75, neck_z * 1.6), (shoulder, neck_z * 1.9)]
    points, faces = _lathe(center, radii, [0, -0.015, -0.045, -0.085])
    return _scene("clothing", "clothing", points, faces,
                  albedo=rng.uniform(0.035, 0.6, 3), roughness=0.85)


def assemble_scene(
    asset: FaceAsset, face_mesh: EvaluatedMesh, rng: np.random.Generator,
    params: SampleParamsV2,
) -> list[SceneMesh]:
    """Assemble face, hair, frame, lenses, hat and clothing in a fixed order."""
    meshes = [face_scene_mesh(face_mesh)]
    hair = build_hair_shell(asset, face_mesh, rng, params.hair_params)
    if hair is not None:
        meshes.append(hair)
    meshes.extend(build_glasses_meshes(asset, face_mesh, rng, params.glasses_params))
    hat = build_hat_mesh(asset, face_mesh, rng, params.hat_params)
    if hat is not None:
        meshes.append(hat)
    if params.clothing_enabled:
        clothing = build_clothing_mesh(face_mesh, rng)
        if clothing is not None:
            meshes.append(clothing)
    return meshes
