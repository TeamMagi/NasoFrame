"""Procedural, reproducible GOR-8 fixtures; no external face data or assets."""

import json
import math
import struct
from pathlib import Path

import numpy as np


def _glb_bytes(vertices, faces):
    """Rust-compatible GLB: little-endian POSITION and unsigned triangle indices."""
    positions = np.asarray(vertices, dtype="<f4").tobytes()
    indices = np.asarray(faces, dtype="<u4").tobytes()
    binary = positions + indices
    document = {
        "asset": {"version": "2.0", "generator": "NasoFrame synthetic refset"},
        "buffers": [{"byteLength": len(binary)}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": len(positions)},
            {"buffer": 0, "byteOffset": len(positions), "byteLength": len(indices)},
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": len(vertices), "type": "VEC3",
             "min": np.min(vertices, axis=0).tolist(), "max": np.max(vertices, axis=0).tolist()},
            {"bufferView": 1, "componentType": 5125, "count": np.size(faces), "type": "SCALAR"},
        ],
        "meshes": [{"name": "synthetic face", "primitives": [
            {"attributes": {"POSITION": 0}, "indices": 1, "mode": 4}
        ]}],
        "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}], "scene": 0,
    }
    encoded = json.dumps(document, separators=(",", ":"), allow_nan=False).encode("utf-8")
    encoded += b" " * (-len(encoded) % 4)
    binary += b"\0" * (-len(binary) % 4)
    chunks = (struct.pack("<I4s", len(encoded), b"JSON") + encoded
              + struct.pack("<I4s", len(binary), b"BIN\0") + binary)
    return struct.pack("<4sII", b"glTF", 2, 12 + len(chunks)) + chunks


def _face(rng):
    # A triangulated front ellipsoid patch with a Gaussian nose, +Y up/+Z front.
    axis = np.linspace(-1, 1, 5)
    x, y = np.meshgrid(axis, axis)
    x, y = x.ravel(), y.ravel()
    width = 0.07 * rng.uniform(0.97, 1.03)
    z = 0.05 * np.sqrt(np.maximum(0.1, 1 - 0.4 * x*x - 0.4 * y*y))
    z += 0.025 * np.exp(-8 * x*x - 5 * y*y)
    vertices = np.column_stack((width * x, 0.095 * y, z))
    faces = []
    for row in range(4):
        for col in range(4):
            a = row * 5 + col
            faces.extend(((a, a + 1, a + 5), (a + 1, a + 6, a + 5)))
    nose_mask = (abs(x) <= 0.5) & (abs(y) <= 0.5)
    return vertices, np.array(faces, dtype=np.int64), nose_mask


def make_synthetic_refset(
    out_dir, *, cases=6, participants=3, seed=0, perturb_mm=0.5,
) -> Path:
    """Create a manifest and predictions; perturbation is a +Z translation in mm.

    The reference geometry depends only on seed/case count, so two directories
    made with different perturb_mm values can be compared on the same case set.
    Synthetic measurements have an absolute perturb_mm error (angles unchanged).
    """
    if type(cases) is not int or type(participants) is not int or not 1 <= participants <= cases:
        raise ValueError("Vaka ve katılımcı sayıları pozitif; katılımcı sayısı en çok vaka sayısı olmalı.")
    if isinstance(perturb_mm, bool) or not math.isfinite(perturb_mm) or perturb_mm < 0:
        raise ValueError("Bozulma sonlu ve negatif olmayan mm değeri olmalı.")
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    rng = np.random.default_rng(seed)
    entries = []
    for index in range(cases):
        case_id = f"case-{index:03d}"
        vertices, faces, nose_mask = _face(rng)
        reference = out_dir / "reference" / case_id
        prediction = out_dir / "predictions" / case_id
        reference.mkdir(parents=True, exist_ok=True)
        prediction.mkdir(parents=True, exist_ok=True)
        np.savez(reference / "mesh.npz", vertices_m=vertices, faces=faces,
                 nose_vertex_mask=nose_mask)
        predicted = vertices + np.array([0, 0, perturb_mm / 1000])
        (prediction / "face.glb").write_bytes(_glb_bytes(predicted, faces))
        np.save(prediction / "nose_vertex_mask.npy", nose_mask)
        measurements = {
            "nose_length_mm": 50.0, "tip_projection_mm": 25.0,
            "alar_width_mm": 32.0, "nasofrontal_angle_deg": 125.0,
            "nasolabial_angle_deg": 95.0, "dorsal_deviation_mm": 0.0,
        }
        (prediction / "measurements.json").write_text(json.dumps({
            "unit": "mm_deg", "after_nose_refine": {
                name: value + (perturb_mm if name.endswith("_mm") else 0)
                for name, value in measurements.items()
            },
        }, sort_keys=True, allow_nan=False), encoding="utf-8")
        entries.append({
            "case_id": case_id, "participant_id": f"synthetic-{index % participants:03d}",
            "session_id": f"session-{index // participants:03d}",
            "groups": {"sex": ("synthetic-a", "synthetic-b")[index % participants % 2],
                       "age_band": "synthetic-adult"},
            "reference_mesh": f"reference/{case_id}/mesh.npz",
            "reference_measurements": measurements,
            "input_dir": f"reference/{case_id}", "views": [],
        })
    manifest = {
        "schema_version": 1, "dataset_version": f"synthetic-v1-seed-{seed}-n-{cases}-p-{participants}",
        "split": "reference", "is_synthetic": True, "cases": entries,
    }
    path = out_dir / "manifest.json"
    path.write_text(json.dumps(manifest, sort_keys=True, indent=2), encoding="utf-8")
    return path
