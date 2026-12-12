"""Byte-built synthetic GLB fixtures; no external assets are read."""

import copy
import json
import struct
import unittest
from dataclasses import FrozenInstanceError
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from ml.eval.glb import GlbError, read_glb, read_glb_bytes

POSITIONS = [[0.02, 0, 0], [0, 0.03, 0], [0, 0, 0.04], [0.02, 0, 0]]
INDICES = [2, 0, 1, 3, 2, 1]


def pack_glb(document, binary):
    json_bytes = json.dumps(document, separators=(",", ":")).encode("utf-8")
    json_bytes += b" " * (-len(json_bytes) % 4)
    binary = bytes(binary) + b"\0" * (-len(binary) % 4)
    chunks = (
        struct.pack("<I4s", len(json_bytes), b"JSON") + json_bytes
        + struct.pack("<I4s", len(binary), b"BIN\0") + binary
    )
    return struct.pack("<4sII", b"glTF", 2, 12 + len(chunks)) + chunks


def mesh_document(index_type=5123, *, normals=True, uvs=True):
    """Build Rust-writer-style bufferViews and little-endian accessor bytes."""
    binary = bytearray()
    views, accessors, attributes = [], [], {}

    def add(values, width, component, fmt):
        binary.extend(b"\0" * (-len(binary) % 4))
        start = len(binary)
        for value in values:
            binary.extend(struct.pack("<" + fmt, value))
        views.append({"buffer": 0, "byteOffset": start, "byteLength": len(binary) - start})
        accessors.append({
            "bufferView": len(views) - 1, "componentType": component,
            "count": len(values) // width, "type": {1: "SCALAR", 2: "VEC2", 3: "VEC3"}[width],
        })
        return len(accessors) - 1

    positions = POSITIONS if index_type is not None else [POSITIONS[i] for i in INDICES]
    attributes["POSITION"] = add([v for p in positions for v in p], 3, 5126, "f")
    accessors[0]["min"] = [0, 0, 0]
    accessors[0]["max"] = [0.02, 0.03, 0.04]
    if normals:
        attributes["NORMAL"] = add([0, 0, 1] * len(positions), 3, 5126, "f")
    if uvs:
        attributes["TEXCOORD_0"] = add([0.25, 0.75] * len(positions), 2, 5126, "f")
    primitive = {"attributes": attributes, "mode": 4}
    if index_type is not None:
        fmt = {5121: "B", 5123: "H", 5125: "I"}[index_type]
        primitive["indices"] = add(INDICES, 1, index_type, fmt)
    return {
        "asset": {"version": "2.0", "generator": "synthetic test"},
        "buffers": [{"byteLength": len(binary)}],
        "bufferViews": views, "accessors": accessors,
        "meshes": [{"name": "synthetic face", "extras": {"synthetic": True},
                    "primitives": [primitive]}],
    }, binary


def make_glb():
    return pack_glb(*mesh_document())


class GlbTests(unittest.TestCase):
    def test_all_unsigned_index_types_preserve_vertex_and_face_order(self):
        for component in (5121, 5123, 5125):
            with self.subTest(component=component):
                mesh = read_glb_bytes(pack_glb(*mesh_document(component)))
                self.assertEqual(mesh.positions_m.dtype, np.dtype("float64"))
                self.assertEqual(mesh.faces.dtype, np.dtype("int64"))
                self.assertEqual(mesh.positions_m.shape, (4, 3))
                np.testing.assert_allclose(mesh.positions_m, POSITIONS)
                np.testing.assert_array_equal(mesh.positions_m[0], mesh.positions_m[3])
                np.testing.assert_array_equal(mesh.faces, np.array(INDICES).reshape(2, 3))
                np.testing.assert_array_equal(mesh.normals, [[0, 0, 1]] * 4)
                np.testing.assert_array_equal(mesh.uvs, [[0.25, 0.75]] * 4)
                self.assertEqual(mesh.normals.dtype, np.dtype("float64"))
                self.assertEqual(mesh.uvs.dtype, np.dtype("float64"))
                self.assertEqual(mesh.name, "synthetic face")
                self.assertEqual(mesh.extras, {"synthetic": True})
                with self.assertRaises(FrozenInstanceError):
                    mesh.name = "changed"

    def test_optional_normals_uvs_and_metadata(self):
        for normals, uvs in ((False, False), (True, False), (False, True)):
            with self.subTest(normals=normals, uvs=uvs):
                doc, binary = mesh_document(normals=normals, uvs=uvs)
                del doc["meshes"][0]["name"]
                del doc["meshes"][0]["extras"]
                del doc["meshes"][0]["primitives"][0]["mode"]
                mesh = read_glb_bytes(pack_glb(doc, binary))
                self.assertEqual(mesh.normals is not None, normals)
                self.assertEqual(mesh.uvs is not None, uvs)
                self.assertIsNone(mesh.name)
                self.assertIsNone(mesh.extras)

    def test_nonindexed_triangles(self):
        mesh = read_glb_bytes(pack_glb(*mesh_document(None)))
        np.testing.assert_allclose(mesh.positions_m, [POSITIONS[i] for i in INDICES])
        np.testing.assert_array_equal(mesh.faces, [[0, 1, 2], [3, 4, 5]])

    def test_mesh_metadata_and_first_primitive_match_rust_reader(self):
        doc, binary = mesh_document()
        doc["nodes"] = [{"mesh": 0, "name": "node name"}]
        doc["meshes"].append({"primitives": []})
        doc["meshes"][0]["primitives"].append({"mode": 0})
        self.assertEqual(read_glb_bytes(pack_glb(doc, binary)).name, "synthetic face")
        del doc["meshes"][0]["name"]
        self.assertEqual(read_glb_bytes(pack_glb(doc, binary)).name, "node name")

    def test_accessor_offsets_and_interleaved_stride(self):
        doc, _ = mesh_document()
        binary = bytearray(b"HEAD")
        for position in POSITIONS:
            binary.extend(struct.pack("<I8f", 123, *position, 0, 0, 1, 0.25, 0.75))
        doc["bufferViews"] = [
            {"buffer": 0, "byteOffset": 4, "byteLength": 4 * 36, "byteStride": 36},
            {"buffer": 0, "byteOffset": len(binary), "byteLength": 12},
        ]
        binary.extend(struct.pack("<6H", *INDICES))
        for accessor, offset in zip(doc["accessors"][:3], (4, 16, 28), strict=True):
            accessor["bufferView"] = 0
            accessor["byteOffset"] = offset
        doc["accessors"][3]["bufferView"] = 1
        doc["buffers"][0]["byteLength"] = len(binary)
        mesh = read_glb_bytes(pack_glb(doc, binary))
        np.testing.assert_allclose(mesh.positions_m, POSITIONS)
        np.testing.assert_array_equal(mesh.normals, [[0, 0, 1]] * 4)
        np.testing.assert_array_equal(mesh.uvs, [[0.25, 0.75]] * 4)
        np.testing.assert_array_equal(mesh.faces, np.array(INDICES).reshape(2, 3))

    def test_reads_path_and_wraps_filesystem_errors(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "synthetic.glb"
            path.write_bytes(make_glb())
            np.testing.assert_allclose(read_glb(path).positions_m, POSITIONS)
            self.assertEqual(read_glb(str(path)).name, "synthetic face")
            with self.assertRaises(GlbError):
                read_glb(path.with_name("missing.glb"))

    def test_rejects_bad_headers_and_chunk_structure(self):
        valid = make_glb()
        json_length = struct.unpack_from("<I", valid, 12)[0]
        bin_start = 20 + json_length
        cases = [b"", valid[:11], b"BAD!" + valid[4:], valid[:-1], valid + b"junk"]
        for offset, fmt, value in (
            (4, "<I", 1), (8, "<I", 12), (12, "<I", json_length - 1),
            (12, "<I", len(valid)), (16, "<4s", b"BIN\0"),
            (bin_start + 4, "<4s", b"JSON"), (bin_start + 4, "<4s", b"JUNK"),
        ):
            changed = bytearray(valid)
            struct.pack_into(fmt, changed, offset, value)
            cases.append(bytes(changed))
        json_only = bytearray(valid[:bin_start])
        struct.pack_into("<I", json_only, 8, len(json_only))
        cases.append(bytes(json_only))
        for tail in (valid[bin_start:], b"x"):
            changed = bytearray(valid + tail)
            struct.pack_into("<I", changed, 8, len(changed))
            cases.append(bytes(changed))
        for i, data in enumerate(cases):
            with self.subTest(case=i), self.assertRaises(GlbError):
                read_glb_bytes(data)

    def test_rejects_external_and_data_uri_resources(self):
        for uri in ("outside.bin", "data:application/octet-stream;base64,AAAA"):
            for kind in ("buffers", "images"):
                with self.subTest(uri=uri, kind=kind):
                    doc, binary = mesh_document()
                    if kind == "images":
                        doc[kind] = [{}]
                    doc[kind][0]["uri"] = uri
                    with self.assertRaisesRegex(GlbError, "URI"):
                        read_glb_bytes(pack_glb(doc, binary))

    def test_rejects_nonfinite_attributes(self):
        for accessor in (0, 1, 2):
            for value in (float("nan"), float("inf"), -float("inf")):
                with self.subTest(accessor=accessor, value=value):
                    doc, binary = mesh_document()
                    view = doc["bufferViews"][accessor]
                    struct.pack_into("<f", binary, view["byteOffset"], value)
                    with self.assertRaisesRegex(GlbError, "finite"):
                        read_glb_bytes(pack_glb(doc, binary))

    def test_rejects_out_of_range_indices_including_u32_max(self):
        for component, fmt, value in ((5121, "B", 4), (5123, "H", 4), (5125, "I", 2**32 - 1)):
            with self.subTest(component=component):
                doc, binary = mesh_document(component)
                offset = doc["bufferViews"][-1]["byteOffset"]
                struct.pack_into("<" + fmt, binary, offset, value)
                with self.assertRaisesRegex(GlbError, "index exceeds"):
                    read_glb_bytes(pack_glb(doc, binary))

    def test_rejects_invalid_accessors_and_bounds(self):
        original, binary = mesh_document()
        mutations = [
            ("accessors", 0, "componentType", 5123),
            ("accessors", 0, "type", "VEC2"),
            ("accessors", 0, "count", 5),
            ("accessors", 0, "count", -1),
            ("accessors", 0, "count", True),
            ("accessors", 0, "count", 10**100),
            ("accessors", 0, "bufferView", -1),
            ("accessors", 0, "bufferView", 99),
            ("accessors", 0, "byteOffset", 2),
            ("accessors", 0, "byteOffset", 1000),
            ("accessors", 0, "normalized", True),
            ("accessors", 0, "sparse", {}),
            ("accessors", 1, "count", 3),
            ("accessors", 2, "count", 3),
            ("accessors", 3, "count", 5),
            ("accessors", 3, "type", "VEC3"),
            ("accessors", 3, "componentType", 5126),
            ("bufferViews", 0, "buffer", 1),
            ("bufferViews", 0, "byteLength", len(binary) + 4),
            ("bufferViews", 0, "byteOffset", len(binary)),
            ("bufferViews", 0, "byteStride", 8),
            ("bufferViews", 0, "byteStride", 13),
            ("buffers", 0, "byteLength", len(binary) + 4),
            ("buffers", 0, "byteLength", len(binary) - 4),
        ]
        for group, index, field, value in mutations:
            with self.subTest(group=group, field=field, value=value):
                doc = copy.deepcopy(original)
                doc[group][index][field] = value
                with self.assertRaises(GlbError):
                    read_glb_bytes(pack_glb(doc, binary))

    def test_rejects_missing_position_unsupported_modes_and_invalid_json_shapes(self):
        for value in (None, [], "bad", {"asset": []}):
            with self.subTest(value=value), self.assertRaises(GlbError):
                read_glb_bytes(pack_glb(value, b"\0" * 4))
        for field, value in (("meshes", []), ("buffers", []), ("accessors", {})):
            doc, binary = mesh_document()
            doc[field] = value
            with self.subTest(field=field), self.assertRaises(GlbError):
                read_glb_bytes(pack_glb(doc, binary))
        for mode in (0, 1, 5, 6):
            doc, binary = mesh_document()
            doc["meshes"][0]["primitives"][0]["mode"] = mode
            with self.subTest(mode=mode), self.assertRaises(GlbError):
                read_glb_bytes(pack_glb(doc, binary))
        doc, binary = mesh_document()
        del doc["meshes"][0]["primitives"][0]["attributes"]["POSITION"]
        with self.assertRaisesRegex(GlbError, "POSITION"):
            read_glb_bytes(pack_glb(doc, binary))
        doc, binary = mesh_document(None)
        doc["accessors"][0]["count"] = 5
        del doc["meshes"][0]["primitives"][0]["attributes"]["NORMAL"]
        del doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"]
        with self.assertRaisesRegex(GlbError, "divisible by 3"):
            read_glb_bytes(pack_glb(doc, binary))

    def test_rejects_malformed_json_and_utf8(self):
        for payload in (b"{bad", b"\xff   ", b"NaN ", b'{"number":1e400}', b"1" * 5000):
            payload += b" " * (-len(payload) % 4)
            binary = b"\0" * 4
            data = (
                struct.pack("<4sII", b"glTF", 2, 12 + 8 + len(payload) + 8 + len(binary))
                + struct.pack("<I4s", len(payload), b"JSON") + payload
                + struct.pack("<I4s", len(binary), b"BIN\0") + binary
            )
            with self.subTest(payload=payload), self.assertRaises(GlbError):
                read_glb_bytes(data)
