"""NasoFrame yüz modeli (`.nfm`) okuyucu/yazıcı.

`.nfm` little-endian ikili kaptır::

    [0..8)            magic b"NASOFM01"
    [8..12)           u32 json_len
    [12..12+json_len) UTF-8 JSON başlık
    ...               sıfır dolgu; veri bölümü 8 bayta hizalı başlar
    sonra             dizilerin ham baytları

Başlıktaki ``offset`` değerleri veri bölümünün başından sayılır. Bu modül
Rust tarafındaki ``crates/facemodel`` yükleyicisiyle aynı biçimi okur/yazar.
"""

from __future__ import annotations

import json
import struct
from dataclasses import dataclass, field

import numpy as np

MAGIC = b"NASOFM01"
FORMAT_VERSION = 1
ALIGN = 8

DTYPES = {
    "f32": np.dtype("<f4"),
    "f64": np.dtype("<f8"),
    "u32": np.dtype("<u4"),
    "i32": np.dtype("<i4"),
}


@dataclass
class NfmModel:
    """Bir `.nfm` dosyasının içeriği: adlandırılmış diziler ve başlık bilgisi."""

    arrays: dict[str, np.ndarray] = field(default_factory=dict)
    source: str = ""
    license: str = ""
    format_version: int = FORMAT_VERSION


def _header_end(data: bytes) -> tuple[int, dict]:
    if len(data) < 12:
        raise ValueError(f"dosya çok kısa: en az 12 bayt, {len(data)} bayt var")
    if data[:8] != MAGIC:
        raise ValueError(f"magic yanlış: {data[:8]!r}, beklenen {MAGIC!r}")
    (json_len,) = struct.unpack_from("<I", data, 8)
    end = 12 + json_len
    if end > len(data):
        raise ValueError(f"başlık kesik: {end} bayt gerekli, {len(data)} bayt var")
    header = json.loads(data[12:end].decode("utf-8"))
    if header.get("format_version") != FORMAT_VERSION:
        raise ValueError(f"desteklenmeyen format sürümü: {header.get('format_version')!r}")
    return end, header


def read_nfm_bytes(data: bytes) -> NfmModel:
    """Ham baytlardan model okur; bozuk veride ``ValueError`` yükseltir."""
    header_end, header = _header_end(data)
    data_start = (header_end + ALIGN - 1) // ALIGN * ALIGN
    if data_start > len(data):
        raise ValueError(f"veri bölümü eksik: {data_start} bayt gerekli, {len(data)} bayt var")
    payload = data[data_start:]

    arrays: dict[str, np.ndarray] = {}
    for name, desc in header.get("arrays", {}).items():
        dtype_text = desc.get("dtype")
        if dtype_text not in DTYPES:
            raise ValueError(f"dizi {name}: desteklenmeyen dtype {dtype_text!r}")
        dtype = DTYPES[dtype_text]
        shape = tuple(int(dim) for dim in desc.get("shape", []))
        count = 1
        for dim in shape:
            count *= dim
        expected = count * dtype.itemsize
        nbytes = int(desc.get("nbytes", -1))
        if nbytes != expected:
            raise ValueError(f"dizi {name}: {nbytes} bayt, {expected} bayt bekleniyordu")
        offset = int(desc.get("offset", -1))
        if offset < 0 or offset + nbytes > len(payload):
            raise ValueError(f"dizi {name}: {offset}+{nbytes} veri bölümünü aşıyor")
        flat = np.frombuffer(payload[offset : offset + nbytes], dtype=dtype)
        arrays[name] = flat.reshape(shape).astype(dtype.newbyteorder("="), copy=True)

    return NfmModel(
        arrays=arrays,
        source=header.get("source", ""),
        license=header.get("license", ""),
        format_version=header["format_version"],
    )


def read_nfm(path) -> NfmModel:
    """`.nfm` dosyasını okur."""
    with open(path, "rb") as handle:
        return read_nfm_bytes(handle.read())


def write_nfm_bytes(model: NfmModel) -> bytes:
    """Modeli `.nfm` baytlarına yazar; diziler kendi dtype'larıyla yazılır."""
    payload = bytearray()
    descriptors: dict[str, dict] = {}

    for name, array in model.arrays.items():
        value = np.asarray(array)
        if value.dtype == np.dtype("float32"):
            dtype_text = "f32"
        elif value.dtype == np.dtype("float64"):
            dtype_text = "f64"
        elif value.dtype == np.dtype("uint32"):
            dtype_text = "u32"
        elif value.dtype == np.dtype("int32"):
            dtype_text = "i32"
        else:
            raise ValueError(f"dizi {name}: desteklenmeyen numpy dtype {value.dtype}")

        while len(payload) % ALIGN != 0:
            payload.append(0)
        raw = np.ascontiguousarray(value, dtype=DTYPES[dtype_text]).tobytes()
        descriptors[name] = {
            "dtype": dtype_text,
            "shape": [int(dim) for dim in value.shape],
            "offset": len(payload),
            "nbytes": len(raw),
        }
        payload.extend(raw)

    header = {
        "format_version": model.format_version,
        "source": model.source,
        "license": model.license,
        "arrays": descriptors,
    }
    header_bytes = json.dumps(
        header, ensure_ascii=False, separators=(",", ":"), sort_keys=True
    ).encode("utf-8")

    out = bytearray(MAGIC)
    out.extend(struct.pack("<I", len(header_bytes)))
    out.extend(header_bytes)
    while len(out) % ALIGN != 0:
        out.append(0)
    out.extend(payload)
    return bytes(out)


def write_nfm(path, model: NfmModel) -> None:
    """Modeli `.nfm` dosyasına yazar."""
    with open(path, "wb") as handle:
        handle.write(write_nfm_bytes(model))
