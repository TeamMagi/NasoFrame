"""Unsigned distances between prealigned triangle meshes in metres."""

from dataclasses import dataclass
from operator import index

import numpy as np
from numpy.typing import ArrayLike, NDArray

_MM_PER_M = 1000.0
_POINT_BATCH = 128
_TRIANGLE_BATCH = 256


@dataclass(frozen=True)
class SurfaceErrors:
    predicted_to_reference_mm: float
    reference_to_predicted_mm: float
    chamfer_mm: float


def _points(values: ArrayLike, name: str) -> NDArray[np.float64]:
    points = np.asarray(values, dtype=np.float64)
    if points.ndim != 2 or points.shape[1] != 3 or len(points) == 0:
        raise ValueError(f"{name} must have shape (N, 3) with N > 0")
    if not np.isfinite(points).all():
        raise ValueError(f"{name} must contain only finite coordinates")
    return points


def _triangles(vertices_m: ArrayLike, faces: ArrayLike):
    vertices = _points(vertices_m, "vertices_m")
    indices = np.asarray(faces)
    if indices.ndim != 2 or indices.shape[1] != 3 or len(indices) == 0:
        raise ValueError("faces must have shape (F, 3) with F > 0")
    if indices.dtype.kind not in "iu":
        raise ValueError("faces must contain integer vertex indices")
    if (indices < 0).any() or (indices >= len(vertices)).any():
        raise ValueError("faces contain an out-of-range vertex index")

    triangles = vertices[indices]
    edge_a = triangles[:, 1] - triangles[:, 0]
    edge_b = triangles[:, 2] - triangles[:, 0]
    normals = np.cross(edge_a, edge_b)
    double_areas = np.linalg.norm(normals, axis=1)
    usable = double_areas > 0
    if not usable.any():
        raise ValueError("faces must contain at least one triangle with positive area")
    areas = double_areas[usable]
    return triangles[usable], normals[usable] / areas[:, None], areas


def _surface_samples(triangles, double_areas, count):
    rng = np.random.default_rng(0)
    cumulative_areas = np.cumsum(double_areas)
    # Stratify across the area CDF, then sample uniformly within each triangle.
    quantiles = (np.arange(count) + rng.random(count)) / count
    triangle_indices = np.searchsorted(
        cumulative_areas, quantiles * cumulative_areas[-1]
    )
    a, b, c = triangles[triangle_indices].transpose(1, 0, 2)
    radius = np.sqrt(rng.random(count))[:, None]
    fraction = rng.random((count, 1))
    return a + radius * ((1 - fraction) * (b - a) + fraction * (c - a))


def _closest_distances_mm(points, triangles, normals):
    edges = np.roll(triangles, -1, axis=1) - triangles
    edge_lengths_sq = np.einsum("tei,tei->te", edges, edges)
    inward = np.cross(normals[:, None, :], edges)
    nearest_sq = np.full(len(points), np.inf)

    # Bound memory independently of the number of points and the mesh size.
    for start in range(0, len(triangles), _TRIANGLE_BATCH):
        block = slice(start, start + _TRIANGLE_BATCH)
        for offset in range(0, len(points), _POINT_BATCH):
            rows = slice(offset, offset + _POINT_BATCH)
            queries = points[rows, None, :]
            plane_delta = queries - triangles[block, 0]
            plane_distance = np.einsum("pti,ti->pt", plane_delta, normals[block])
            inside = np.ones(plane_distance.shape, dtype=bool)
            edge_min_sq = np.full(plane_distance.shape, np.inf)

            for side in range(3):
                delta = queries - triangles[block, side]
                edge = edges[block, side]
                # The inward vector lies in the plane, so the sign also holds
                # for the point's orthogonal projection onto that plane.
                inside &= np.einsum("pti,ti->pt", delta, inward[block, side]) >= 0
                fraction = np.einsum("pti,ti->pt", delta, edge)
                fraction /= edge_lengths_sq[block, side]
                np.clip(fraction, 0, 1, out=fraction)
                delta -= fraction[:, :, None] * edge
                distance_sq = np.einsum("pti,pti->pt", delta, delta)
                np.minimum(edge_min_sq, distance_sq, out=edge_min_sq)

            # If the projection is outside, the closest point lies on a segment.
            distances_sq = np.where(inside, plane_distance**2, edge_min_sq)
            np.minimum(nearest_sq[rows], distances_sq.min(axis=1), out=nearest_sq[rows])

    return np.sqrt(nearest_sq) * _MM_PER_M


def point_to_surface_distances_mm(
    points_m: ArrayLike, vertices_m: ArrayLike, faces: ArrayLike
) -> NDArray[np.float64]:
    """Return an unsigned distance in mm per point to the closest mesh triangle.

    All coordinates are prealigned metres. Zero-area triangles are skipped.
    """
    points = _points(points_m, "points_m")
    triangles, normals, _ = _triangles(vertices_m, faces)
    return _closest_distances_mm(points, triangles, normals)


def surface_errors(
    predicted_vertices_m: ArrayLike,
    predicted_faces: ArrayLike,
    reference_vertices_m: ArrayLike,
    reference_faces: ArrayLike,
    *,
    sample_count: int = 4096,
) -> SurfaceErrors:
    """Estimate surface Chamfer in mm by averaging the two directed mean distances.

    Each direction uses deterministic area-weighted samples and exact distances to
    the target triangles. Supply prealigned meshes and pass only the corresponding
    regional face lists to measure a region such as the nose separately.
    """
    if isinstance(sample_count, (bool, np.bool_)):
        raise TypeError("sample_count must be an integer")
    try:
        count = index(sample_count)
    except TypeError as error:
        raise TypeError("sample_count must be an integer") from error
    if count < 1:
        raise ValueError("sample_count must be positive")

    predicted, predicted_normals, predicted_areas = _triangles(
        predicted_vertices_m, predicted_faces
    )
    reference, reference_normals, reference_areas = _triangles(
        reference_vertices_m, reference_faces
    )
    predicted_samples = _surface_samples(predicted, predicted_areas, count)
    reference_samples = _surface_samples(reference, reference_areas, count)
    forward = float(
        _closest_distances_mm(predicted_samples, reference, reference_normals).mean()
    )
    reverse = float(
        _closest_distances_mm(reference_samples, predicted, predicted_normals).mean()
    )
    return SurfaceErrors(forward, reverse, (forward + reverse) / 2)
