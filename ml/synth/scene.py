"""Shared scene mesh types for the v2 synthetic renderer."""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np

from ml.synth.model import EvaluatedMesh

SEG_CLASSES = (
    "background",
    "skin",
    "nose",
    "lips",
    "eye",
    "eyebrow",
    "hair",
    "ear",
    "glasses",
    "clothing",
    "occluder",
)


@dataclass(frozen=True)
class SceneMesh:
    name: str
    vertices_world: np.ndarray
    normals_world: np.ndarray
    uv: np.ndarray
    faces: np.ndarray
    seg_id: int
    region_ids: np.ndarray
    is_face: bool
    alpha: float = 1.0
    albedo_rgb: tuple[float, float, float] = (0.2, 0.2, 0.2)
    roughness: float = 0.5

    def __post_init__(self) -> None:
        try:
            vertices = np.asarray(self.vertices_world)
            normals = np.asarray(self.normals_world)
            uv = np.asarray(self.uv)
            faces = np.asarray(self.faces)
            region_ids = np.asarray(self.region_ids)

            if vertices.ndim != 2 or vertices.shape[1:] != (3,):
                raise ValueError("vertices_world must have shape (M, 3)")
            vertex_count = vertices.shape[0]
            if normals.shape != (vertex_count, 3):
                raise ValueError("normals_world must have shape (M, 3)")
            if uv.shape != (vertex_count, 2):
                raise ValueError("uv must have shape (M, 2)")
            if region_ids.shape != (vertex_count,):
                raise ValueError("region_ids must have shape (M,)")
            if faces.ndim != 2 or faces.shape[1:] != (3,):
                raise ValueError("faces must have shape (F, 3)")
            if faces.dtype.kind not in "iu":
                raise ValueError("faces must contain integer indices")
            if faces.size and (np.any(faces < 0) or np.any(faces >= vertex_count)):
                raise ValueError("faces contain an out-of-range vertex index")

            for name, array in (
                ("vertices_world", vertices),
                ("normals_world", normals),
                ("uv", uv),
            ):
                if array.dtype.kind not in "iuf" or not np.isfinite(array).all():
                    raise ValueError(f"{name} must contain finite numeric values")
            if region_ids.dtype.kind not in "iu":
                raise ValueError("region_ids must contain integer values")
            if not np.isfinite((self.alpha, *self.albedo_rgb, self.roughness)).all():
                raise ValueError("material values must be finite")
        except (TypeError, OverflowError) as exc:
            raise ValueError(f"invalid SceneMesh: {exc}") from exc


def face_scene_mesh(mesh: EvaluatedMesh) -> SceneMesh:
    """Wrap an evaluated v1 face mesh as the first mesh in a scene."""
    return SceneMesh(
        name="face",
        vertices_world=np.array(mesh.vertices_world, copy=True),
        normals_world=np.array(mesh.normals_world, copy=True),
        uv=np.array(mesh.uv, copy=True),
        faces=np.array(mesh.faces, copy=True),
        seg_id=1,
        region_ids=np.array(mesh.region_ids, copy=True),
        is_face=True,
    )
