"""Read the embedded, triangle-mesh subset of GLB 2.0 using NumPy only.

As in naso-glb, the first mesh's first primitive is read in mesh coordinates
(metres). Scene transforms are not applied. Vertex order and UVs are preserved;
sparse/normalized accessors and external resources are not supported.
"""

import json
import struct
from dataclasses import dataclass
from pathlib import Path

import numpy as np


class GlbError(ValueError):
    """Invalid or unsupported GLB input."""


@dataclass(frozen=True)
class GlbMesh:
    positions_m: np.ndarray
    faces: np.ndarray
    normals: np.ndarray | None = None
    uvs: np.ndarray | None = None
    name: str | None = None
    extras: dict | None = None


def _object(value, label):
    if not isinstance(value, dict):
        raise GlbError(f"{label} must be an object")
    return value


def _integer(value, label, minimum=0):
    if type(value) is not int or value < minimum:
        raise GlbError(f"{label} must be an integer >= {minimum}")
    return value


def _item(values, index, label):
    index = _integer(index, label)
    if not isinstance(values, list) or index >= len(values):
        raise GlbError(f"{label} index out of range")
    return _object(values[index], label)


def _invalid_constant(value):
    raise GlbError(f"non-finite JSON number: {value}")


def _json_float(value):
    number = float(value)
    if not np.isfinite(number):
        raise GlbError("JSON numbers must be finite")
    return number


def _chunks(data):
    if len(data) < 12:
        raise GlbError("truncated GLB header")
    magic, version, length = struct.unpack_from("<4sII", data)
    if magic != b"glTF":
        raise GlbError("invalid GLB magic")
    if version != 2:
        raise GlbError("GLB version must be 2")
    if length != len(data):
        raise GlbError("GLB length does not match header")
    chunks = {}
    offset = 12
    while offset < length:
        if length - offset < 8:
            raise GlbError("truncated chunk header")
        size, kind = struct.unpack_from("<I4s", data, offset)
        offset += 8
        if size % 4 or size > length - offset:
            raise GlbError("invalid chunk length or alignment")
        if kind not in (b"JSON", b"BIN\0"):
            raise GlbError("unsupported chunk type")
        if not chunks and kind != b"JSON":
            raise GlbError("JSON chunk must be first")
        if kind in chunks:
            raise GlbError("duplicate chunk")
        chunks[kind] = data[offset : offset + size]
        offset += size
    if b"JSON" not in chunks or b"BIN\0" not in chunks:
        raise GlbError("JSON and BIN chunks are required")
    return chunks[b"JSON"], chunks[b"BIN\0"]


def _accessor(root, binary, index, label, element_type, components, dtypes):
    accessor = _item(root.get("accessors"), index, f"{label} accessor")
    if accessor.get("sparse") is not None:
        raise GlbError(f"{label}: sparse accessors are unsupported")
    if accessor.get("normalized", False) is not False:
        raise GlbError(f"{label}: normalized accessors are unsupported")
    component = _integer(accessor.get("componentType"), f"{label} componentType")
    if accessor.get("type") != element_type or component not in dtypes:
        raise GlbError(f"{label}: unsupported accessor type/componentType")
    dtype = np.dtype(dtypes[component])
    count = _integer(accessor.get("count"), f"{label} count", minimum=1)
    view = _item(root.get("bufferViews"), accessor.get("bufferView"), "bufferView")
    if _integer(view.get("buffer"), "bufferView.buffer") != 0:
        raise GlbError("only embedded buffer 0 is supported")
    view_offset = _integer(view.get("byteOffset", 0), "bufferView.byteOffset")
    view_length = _integer(view.get("byteLength"), "bufferView.byteLength", 1)
    view_end = view_offset + view_length
    if view_end > len(binary):
        raise GlbError("bufferView exceeds declared buffer length")
    offset = _integer(accessor.get("byteOffset", 0), f"{label} byteOffset")
    element_size = components * dtype.itemsize
    stride = _integer(view.get("byteStride", element_size), "byteStride", 1)
    if stride < element_size or stride % dtype.itemsize:
        raise GlbError("invalid byteStride")
    if "byteStride" in view and (stride < 4 or stride > 252 or stride % 4):
        raise GlbError("byteStride must be a multiple of 4 in [4, 252]")
    start = view_offset + offset
    if offset % dtype.itemsize or start % dtype.itemsize:
        raise GlbError(f"{label}: misaligned accessor")
    if start + (count - 1) * stride + element_size > view_end:
        raise GlbError(f"{label}: accessor exceeds bufferView bounds")
    values = np.ndarray(
        (count, components), dtype=dtype, buffer=binary,
        offset=start, strides=(stride, dtype.itemsize),
    ).astype(np.float64 if component == 5126 else np.int64)
    if not np.isfinite(values).all():
        raise GlbError(f"{label}: values must be finite")
    return values


def read_glb_bytes(data: bytes) -> GlbMesh:
    """Decode one triangle mesh, rejecting malformed bounds and nonfinite data."""
    json_bytes, binary = _chunks(data)
    try:
        root = _object(
            json.loads(
                json_bytes.decode("utf-8"),
                parse_constant=_invalid_constant, parse_float=_json_float,
            ),
            "GLB JSON",
        )
    except (UnicodeError, ValueError, RecursionError) as exc:
        raise GlbError("invalid GLB JSON") from exc
    asset = _object(root.get("asset"), "asset")
    if asset.get("version") != "2.0":
        raise GlbError("asset.version must be 2.0")
    if root.get("extensionsRequired"):
        raise GlbError("required extensions are unsupported")
    buffers = root.get("buffers")
    if not isinstance(buffers, list) or len(buffers) != 1:
        raise GlbError("exactly one embedded buffer 0 is required")
    buffer = _object(buffers[0], "buffer 0")
    if "uri" in buffer:
        raise GlbError("external and data URI buffers are unsupported")
    size = _integer(buffer.get("byteLength"), "buffer.byteLength", 1)
    if size > len(binary) or len(binary) - size > 3:
        raise GlbError("BIN chunk does not match declared buffer length")
    binary = binary[:size]  # Padding is not accessible through bufferViews.
    images = root.get("images", [])
    if not isinstance(images, list):
        raise GlbError("images must be an array")
    for image in images:
        if "uri" in _object(image, "image"):
            raise GlbError("external and data URI images are unsupported")

    mesh = _item(root.get("meshes"), 0, "mesh")
    primitive = _item(mesh.get("primitives"), 0, "primitive")
    if _integer(primitive.get("mode", 4), "primitive.mode") != 4:
        raise GlbError("only TRIANGLES primitives are supported")
    attributes = _object(primitive.get("attributes"), "attributes")
    if "POSITION" not in attributes:
        raise GlbError("POSITION is required")

    def attribute(name, width):
        return _accessor(
            root, binary, attributes[name], name, f"VEC{width}", width, {5126: "<f4"}
        )

    positions = attribute("POSITION", 3)
    normals = attribute("NORMAL", 3) if "NORMAL" in attributes else None
    uvs = attribute("TEXCOORD_0", 2) if "TEXCOORD_0" in attributes else None
    for label, values in (("NORMAL", normals), ("TEXCOORD_0", uvs)):
        if values is not None and len(values) != len(positions):
            raise GlbError(f"{label} count must match POSITION")
    if "indices" in primitive:
        indices = _accessor(
            root, binary, primitive["indices"], "indices", "SCALAR", 1,
            {5121: "u1", 5123: "<u2", 5125: "<u4"},
        ).ravel()
        if (indices >= len(positions)).any():
            raise GlbError("index exceeds POSITION count")
    else:
        indices = np.arange(len(positions), dtype=np.int64)
    if len(indices) % 3:
        raise GlbError("triangle index/vertex count must be divisible by 3")
    name = mesh.get("name")
    if name is None and root.get("nodes"):
        name = _item(root["nodes"], 0, "node").get("name")
    if name is not None and not isinstance(name, str):
        raise GlbError("mesh.name must be a string")
    extras = mesh.get("extras")
    if extras is not None:
        _object(extras, "mesh.extras")
    return GlbMesh(positions, indices.reshape(-1, 3), normals, uvs, name, extras)


def read_glb(path) -> GlbMesh:
    """Read a GLB file; filesystem and decoding failures raise GlbError."""
    try:
        data = Path(path).read_bytes()
    except OSError as exc:
        raise GlbError("cannot read GLB file") from exc
    return read_glb_bytes(data)
