"""Load topology contracts and evaluate UV-split synthetic face meshes."""

from __future__ import annotations

import json
from dataclasses import dataclass, replace
from pathlib import Path

import numpy as np

from ml.facemodel.lbs import evaluate_arrays, rodrigues
from ml.facemodel.nfm import NfmModel, read_nfm


@dataclass(frozen=True)
class FaceAsset:
    nfm: NfmModel
    vertex_count: int
    face_count: int
    split_vertex_count: int
    template_hash: str
    source_vertex: np.ndarray
    split_uv: np.ndarray
    split_faces: np.ndarray
    region_names: tuple[str, ...]
    vertex_region_id: np.ndarray
    reference_vertices: dict[str, int]


@dataclass(frozen=True)
class EvaluatedMesh:
    vertices_world: np.ndarray
    normals_world: np.ndarray
    uv: np.ndarray
    faces: np.ndarray
    region_ids: np.ndarray
    ref_points_world: dict[str, np.ndarray]
    joints_world: np.ndarray


def _template_hash(nfm: NfmModel) -> str:
    """Match topology/file.rs: C-order f64 LE coordinates, then u32 LE faces.

    Hash the converted geometry, not the NFM header, padding or array storage
    dtype. Rust's FaceModel exposes template coordinates as f64 even for f32
    NFM inputs.
    """
    value = 0xCBF29CE484222325
    for name, dtype in (("v_template", "<f8"), ("faces", "<u4")):
        for byte in np.asarray(nfm.arrays[name], dtype=dtype).tobytes(order="C"):
            value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{value:016x}"


def _integer(value, name: str) -> int:
    if type(value) is not int:
        raise ValueError(f"{name} must be an integer")
    return value


def _indices(value, shape: tuple[int, ...], upper: int, name: str) -> np.ndarray:
    array = np.asarray(value)
    if array.shape != shape or (array.size and array.dtype.kind not in "iu"):
        raise ValueError(f"{name} must contain integer indices with shape {shape}")
    if np.any(array < 0) or np.any(array >= upper):
        raise ValueError(f"{name} indices must be in [0, {upper})")
    return array.astype(np.int32)


def _floats(value, shape: tuple[int, ...], name: str) -> np.ndarray:
    array = np.asarray(value)
    if array.shape != shape or array.dtype.kind not in "iuf":
        raise ValueError(f"{name} must be numeric with shape {shape}")
    array = array.astype(np.float64)
    if not np.isfinite(array).all():
        raise ValueError(f"{name} must be finite")
    return array


def _region_priority(name: str) -> int:
    return {"nose": 4, "lips": 3, "left_eye": 2, "right_eye": 2, "face": 1}.get(
        name, 0
    )


def load_face_asset(nfm_path: Path, topology_path: Path) -> FaceAsset:
    """Read an NFM and validate its schema-1 topology; reject bad contracts.

    Region lists follow Rust's sorted, unique index-set contract. Ties between
    regions of equal priority are resolved by the first alphabetical name.
    References are optional and every supplied name is preserved.
    """
    nfm = read_nfm(nfm_path)
    topology = json.loads(Path(topology_path).read_text(encoding="utf-8"))
    try:
        template = nfm.arrays["v_template"]
        if template.ndim != 2 or template.shape[1] != 3 or not len(template):
            raise ValueError("v_template must have shape (N, 3), N > 0")
        n = len(template)
        _floats(template, (n, 3), "v_template")
        faces = nfm.arrays["faces"]
        f = len(faces)
        _indices(faces, (f, 3), n, "model faces")
        if _integer(topology["schema_version"], "schema_version") != 1:
            raise ValueError("unsupported schema_version")
        model_info = topology["model"]
        if _integer(model_info["vertex_count"], "vertex_count") != n:
            raise ValueError("vertex_count does not match NFM")
        if _integer(model_info["face_count"], "face_count") != f:
            raise ValueError("face_count does not match NFM")
        template_hash = _template_hash(nfm)
        if model_info["template_hash"] != template_hash:
            raise ValueError("template_hash does not match NFM")
        axes = topology["axes"]
        for name, expected in {"up": "+Y", "forward": "+Z", "left": "+X", "unit": "m"}.items():
            if axes[name] != expected:
                raise ValueError(f"axes.{name} must be {expected}")

        uv = topology["uv"]
        if uv["method"] != "cylindrical-v0":
            raise ValueError("unsupported UV method")
        m = _integer(uv["split_vertex_count"], "split_vertex_count")
        if not n <= m <= np.iinfo(np.int32).max:
            raise ValueError("split_vertex_count must be >= vertex_count and fit int32")
        source = _indices(uv["source_vertex"], (m,), n, "source_vertex")
        if not np.array_equal(source[:n], np.arange(n)):
            raise ValueError("first N source_vertex entries must preserve vertex order")
        split_uv = _floats(uv["uv"], (m, 2), "uv")
        if np.any(split_uv < 0) or np.any(split_uv > 1):
            raise ValueError("uv must be in [0, 1]")
        split_faces = _indices(uv["faces"], (f, 3), m, "split faces")
        if not np.array_equal(source[split_faces], faces):
            raise ValueError("split faces must preserve source faces and winding")

        regions = topology["regions"]
        if not isinstance(regions, dict) or len(regions) > 255:
            raise ValueError("regions must be an object with at most 255 names")
        names = tuple(sorted(regions))
        sets = {}
        for name in names:
            indices = _indices(regions[name], (len(regions[name]),), n, f"region {name}")
            if np.any(np.diff(indices) <= 0):
                raise ValueError(f"region {name} must be sorted and unique")
            sets[name] = indices
        if not set(sets.get("nose", ())).issubset(sets.get("face", ())):
            raise ValueError("nose must be a subset of face")
        if set(sets.get("left_eye", ())) & set(sets.get("right_eye", ())):
            raise ValueError("left_eye and right_eye must be disjoint")
        region_ids = np.zeros(n, dtype=np.uint8)
        ids = {name: index + 1 for index, name in enumerate(names)}
        for name in sorted(names, key=lambda name: (-_region_priority(name), name)):
            indices = sets[name]
            unassigned = indices[region_ids[indices] == 0]
            region_ids[unassigned] = ids[name]

        references = topology["reference_vertices"]
        if not isinstance(references, dict):
            raise ValueError("reference_vertices must be an object")  # noqa: TRY004 - public topology validation consistently raises ValueError.
        for name, index in references.items():
            if not 0 <= _integer(index, f"reference {name}") < n:
                raise ValueError(f"reference {name} is out of range")
    except (KeyError, TypeError, IndexError, OverflowError) as exc:
        raise ValueError(f"invalid face topology: {exc}") from exc

    return FaceAsset(
        nfm=nfm,
        vertex_count=n,
        face_count=f,
        split_vertex_count=m,
        template_hash=template_hash,
        source_vertex=source,
        split_uv=split_uv,
        split_faces=split_faces,
        region_names=names,
        vertex_region_id=region_ids,
        reference_vertices=dict(references),
    )


def _vertex_normals(vertices: np.ndarray, faces: np.ndarray) -> np.ndarray:
    """Area-weighted source normals, before any UV seam duplication.

    Isolated vertices and zero-area/cancelling fans have no defined normal;
    use +Z there so the unit-normal output contract still holds.
    """
    triangles = vertices[faces]
    area_normals = np.cross(
        triangles[:, 1] - triangles[:, 0], triangles[:, 2] - triangles[:, 0]
    )
    normals = np.zeros_like(vertices, dtype=np.float64)
    for corner in range(3):
        np.add.at(normals, faces[:, corner], area_normals)
    lengths = np.linalg.norm(normals, axis=1)
    valid = lengths > 0
    normals[valid] /= lengths[valid, None]
    normals[~valid] = (0.0, 0.0, 1.0)
    return normals


def evaluate_mesh(
    asset, shape=None, expression=None, pose=None, translation=None
) -> EvaluatedMesh:
    """Evaluate LBS in metres, then expand vertices and normals in UV order."""
    arrays = asset.nfm.arrays
    parameters = {}
    for name, value, expected in (
        ("shape", shape, (arrays["shapedirs"].shape[2],)),
        ("expression", expression, (arrays["exprdirs"].shape[2],)),
        ("pose", pose, (len(arrays["parents"]), 3)),
        ("translation", translation, (3,)),
    ):
        parameters[name] = None if value is None else _floats(value, expected, name)
    result = evaluate_arrays(arrays, **parameters)
    vertices = result["vertices"]
    normals = _vertex_normals(vertices, arrays["faces"])
    return EvaluatedMesh(
        vertices_world=vertices[asset.source_vertex],
        normals_world=normals[asset.source_vertex],
        uv=asset.split_uv,
        faces=asset.split_faces,
        region_ids=asset.vertex_region_id[asset.source_vertex],
        ref_points_world={
            name: vertices[index].copy()
            for name, index in asset.reference_vertices.items()
        },
        joints_world=result["joints"],
    )


def apply_nose_variation(asset, mesh, nose_params) -> EvaluatedMesh:
    """Apply smoothly weighted +Z projection and X scaling in the nose region.

    The Gaussian weight is 1 at nose_tip and exp(-2) at the most distant nose
    vertex. X scaling is relative to the mean X of the unsplit nose vertices.
    Other regions' positions and the LBS joint positions remain unchanged.
    """
    if "nose_tip" not in asset.reference_vertices or "nose" not in asset.region_names:
        return mesh
    nose_id = asset.region_names.index("nose") + 1
    mask = asset.vertex_region_id == nose_id
    if not mask.any():
        return mesh
    projection = float(nose_params.get("projection_m", 0.0))
    width = float(nose_params.get("width_scale", 1.0))
    if not np.isfinite([projection, width]).all() or width <= 0:
        raise ValueError("nose parameters must be finite and width_scale positive")
    if projection == 0 and width == 1:
        return mesh

    vertices = mesh.vertices_world[:asset.vertex_count].copy()
    tip = vertices[asset.reference_vertices["nose_tip"]]
    nose = vertices[mask].copy()
    distances = np.linalg.norm(nose - tip, axis=1)
    radius = float(distances.max())
    weight = np.exp(-2.0 * (distances / radius) ** 2) if radius > 0 else np.ones(len(nose))
    center_x = float(nose[:, 0].mean())
    nose[:, 0] += (nose[:, 0] - center_x) * (width - 1.0) * weight
    nose[:, 2] += projection * weight
    vertices[mask] = nose
    normals = _vertex_normals(vertices, asset.nfm.arrays["faces"])
    return replace(
        mesh,
        vertices_world=vertices[asset.source_vertex],
        normals_world=normals[asset.source_vertex],
        ref_points_world={
            name: vertices[index].copy()
            for name, index in asset.reference_vertices.items()
        },
    )


def _head_world_rotation(asset, pose) -> np.ndarray:
    parents = np.asarray(asset.nfm.arrays["parents"], dtype=np.int64)
    if pose is None or len(parents) == 0:
        return np.eye(3, dtype=np.float64)
    pose_arr = _floats(pose, (len(parents), 3), "pose")
    joint = min(1, len(parents) - 1)
    chain: list[int] = []
    visited: set[int] = set()
    while joint >= 0:
        if joint in visited:
            raise ValueError("cyclic parents chain in NFM")
        visited.add(joint)
        chain.append(joint)
        joint = int(parents[joint])
    rotation = np.eye(3, dtype=np.float64)
    for idx in reversed(chain):
        rotation = rotation @ rodrigues(pose_arr[idx])
    return rotation


def evaluate_mesh_with_local_nose(
    asset,
    shape=None,
    expression=None,
    pose=None,
    translation=None,
    nose_params=None,
) -> EvaluatedMesh:
    """Evaluate LBS mesh and apply nose variation in the posed head's local frame."""
    mesh = evaluate_mesh(asset, shape, expression, pose, translation)
    if nose_params is None:
        return mesh
    if "nose_tip" not in asset.reference_vertices or "nose" not in asset.region_names:
        return mesh
    nose_id = asset.region_names.index("nose") + 1
    mask = asset.vertex_region_id == nose_id
    if not mask.any():
        return mesh
    projection = float(nose_params.get("projection_m", 0.0))
    width = float(nose_params.get("width_scale", 1.0))
    if not np.isfinite([projection, width]).all() or width <= 0:
        raise ValueError("nose parameters must be finite and width_scale positive")
    if projection == 0 and width == 1:
        return mesh

    r_head = _head_world_rotation(asset, pose)
    if np.array_equal(r_head, np.eye(3)):
        return apply_nose_variation(asset, mesh, nose_params)

    vertices = mesh.vertices_world[:asset.vertex_count].copy()
    tip = vertices[asset.reference_vertices["nose_tip"]].copy()
    nose = vertices[mask].copy()
    distances = np.linalg.norm(nose - tip, axis=1)
    radius = float(distances.max())
    weight = np.exp(-2.0 * (distances / radius) ** 2) if radius > 0 else np.ones(len(nose))
    local = (nose - tip) @ r_head
    center_x = float(local[:, 0].mean())
    local[:, 0] += (local[:, 0] - center_x) * (width - 1.0) * weight
    local[:, 2] += projection * weight
    vertices[mask] = tip + local @ r_head.T
    normals = _vertex_normals(vertices, asset.nfm.arrays["faces"])
    return replace(
        mesh,
        vertices_world=vertices[asset.source_vertex],
        normals_world=normals[asset.source_vertex],
        ref_points_world={
            name: vertices[index].copy()
            for name, index in asset.reference_vertices.items()
        },
    )
