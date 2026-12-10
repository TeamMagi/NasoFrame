"""Bir `.nfm` modelinden LBS parite fikstürü üretir.

Kullanım::

    python ml/facemodel/make_parity_fixture.py <model.nfm> <out.json>

Çıktı, sabit parametre setleri için ``lbs.py`` referansının köşe ve eklem
konumlarını JSON olarak yazar. Rust testi (``tests/parity.rs``) aynı setleri
kendi değerlendiricisiyle hesaplayıp 1e-9 m toleransla karşılaştırır.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np

from lbs import evaluate_arrays
from nfm import read_nfm


def pattern(count: int, scale: float) -> list[float]:
    """Modelden bağımsız, deterministik ve küçük katsayı dizisi."""
    return [scale * (((index * 7) % 11) / 5.0 - 1.0) for index in range(count)]


def build_sets(arrays: dict[str, np.ndarray]) -> list[dict]:
    """Parite için kullanılacak sabit parametre setlerini üretir."""
    joint_count = int(np.asarray(arrays["parents"]).shape[0])
    shape_count = int(np.asarray(arrays["shapedirs"]).shape[2])
    expr_count = int(np.asarray(arrays["exprdirs"]).shape[2])

    def zeros_pose() -> list[list[float]]:
        return [[0.0, 0.0, 0.0] for _ in range(joint_count)]

    def pose_with(entries: dict[int, list[float]]) -> list[list[float]]:
        pose = zeros_pose()
        for joint, rotation in entries.items():
            pose[joint] = rotation
        return pose

    shape = pattern(shape_count, 0.6)
    expression = pattern(expr_count, 0.8)

    sets = [
        {
            "name": "sifir",
            "shape": [],
            "expression": [],
            "pose": zeros_pose(),
            "translation": [0.0, 0.0, 0.0],
        },
        {
            "name": "yalniz_sekil",
            "shape": shape,
            "expression": [],
            "pose": zeros_pose(),
            "translation": [0.0, 0.0, 0.0],
        },
        {
            "name": "yalniz_ifade",
            "shape": [],
            "expression": expression,
            "pose": zeros_pose(),
            "translation": [0.0, 0.0, 0.0],
        },
        {
            "name": "cene_boyun_kok",
            "shape": [],
            "expression": [],
            "pose": pose_with(
                {
                    0: [0.35, -0.25, 0.15],
                    1: [0.1, 0.2, -0.1],
                    2: [0.3, 0.05, -0.02],
                }
            ),
            "translation": [0.01, -0.02, 0.03],
        },
        {
            "name": "hepsi",
            "shape": shape,
            "expression": expression,
            "pose": pose_with(
                {
                    0: [-0.2, 0.3, -0.1],
                    1: [0.05, -0.15, 0.2],
                    2: [0.4, -0.1, 0.05],
                    3: [0.0, 0.12, 0.0],
                    4: [0.0, -0.12, 0.0],
                }
            ),
            "translation": [-0.005, 0.012, -0.008],
        },
    ]

    for entry in sets:
        entry["pose"] = entry["pose"][:joint_count]
        result = evaluate_arrays(
            arrays,
            shape=entry["shape"],
            expression=entry["expression"],
            pose=entry["pose"],
            translation=entry["translation"],
        )
        entry["vertices"] = result["vertices"].tolist()
        entry["joints"] = result["joints"].tolist()

    return sets


def main() -> None:
    parser = argparse.ArgumentParser(description="LBS parite fikstürü üretir")
    parser.add_argument("model", type=Path, help="girdi .nfm dosyası")
    parser.add_argument("out", type=Path, help="çıktı JSON dosyası")
    args = parser.parse_args()

    model = read_nfm(args.model)
    arrays = model.arrays
    document = {
        "model": args.model.name,
        "tolerance": 1e-9,
        "sets": build_sets(arrays),
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(document, handle, ensure_ascii=False, separators=(",", ":"))
        handle.write("\n")

    print(f"{len(document['sets'])} parametre seti -> {args.out}")


if __name__ == "__main__":
    main()
