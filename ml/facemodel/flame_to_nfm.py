"""FLAME 2023 Open ``.pkl`` dosyasını NasoFrame ``.nfm`` biçimine çevirir.

Kullanım::

    python ml/facemodel/flame_to_nfm.py models/flame/flame2023_Open.pkl \
        --out models/flame/flame2023_open.nfm

Gerçek dosya olmadan çalıştırılamaz; yalnızca çevrimdışı (offline) kullanım
içindir ve ürün çalışma zamanında Python yoktur.

Notlar:

* ``shapedirs`` ``[N,3,K]`` dizisinin ilk ``--n-shape`` sütunu şekil, kalanı
  ifade tabanı sayılır. Pakette ayrı ``exprdirs`` varsa o kullanılır.
* ``J_regressor`` seyrek (scipy sparse) ise ``.toarray()`` ile yoğunlaştırılır.
* Chumpy nesneleri ``numpy.asarray`` ile dönüştürülür; chumpy kurulu değilse
  açıklayıcı hata verilir.
* ``kintree_table[0]`` ebeveyn tablosudur; kök -1'e çevrilir.
"""

from __future__ import annotations

import argparse
import pickle
from pathlib import Path

import numpy as np

from nfm import NfmModel, write_nfm

DEFAULT_SOURCE = "FLAME 2023 Open"
DEFAULT_LICENSE = "CC-BY-4.0 (FLAME 2023 Open Model License)"


def load_pickle(path: Path) -> dict:
    """Python 2/3 pickle'ını latin1 kodlamasıyla yükler."""
    with open(path, "rb") as handle:
        try:
            return pickle.load(handle, encoding="latin1")
        except ModuleNotFoundError as exc:
            raise SystemExit(
                f"pickle yüklenemedi ({exc}). FLAME dosyası chumpy/scipy nesneleri "
                "içeriyor olabilir; `pip install chumpy scipy` sonrası tekrar deneyin."
            ) from exc
        except UnicodeDecodeError:
            handle.seek(0)
            return pickle.load(handle)


def as_array(value, name: str) -> np.ndarray:
    """Chumpy/numpy nesnesini numpy dizisine çevirir."""
    if isinstance(value, np.ndarray):
        return value
    try:
        return np.asarray(value)
    except Exception as exc:  # noqa: BLE001 - açıklayıcı hata için
        raise SystemExit(
            f"{name}: nesne numpy dizisine çevrilemedi ({exc}). "
            "chumpy kurulu değilse `pip install chumpy` gerekir."
        ) from exc


def as_dense(value, name: str) -> np.ndarray:
    """Seyrek matrisi yoğun numpy dizisine çevirir."""
    module = type(value).__module__
    if module.startswith("scipy.sparse"):
        if not hasattr(value, "toarray"):
            raise SystemExit(
                f"{name}: scipy sparse matrisi yoğunlaştırılamıyor; scipy kurulu mu?"
            )
        return np.asarray(value.toarray(), dtype=np.float64)
    array = as_array(value, name)
    return np.asarray(array, dtype=np.float64)


def convert(
    data: dict,
    n_shape: int,
    source: str,
    license_text: str,
) -> NfmModel:
    """Pickle içeriğini doğrulanmış ``NfmModel``'e dönüştürür."""
    for key in ("v_template", "shapedirs", "posedirs", "J_regressor", "kintree_table", "weights", "f"):
        if key not in data:
            raise SystemExit(f"pickle içinde zorunlu anahtar yok: {key}")

    template = np.asarray(as_dense(data["v_template"], "v_template"), dtype=np.float64)
    if template.ndim != 2 or template.shape[1] != 3:
        raise SystemExit(f"v_template şekli [N,3] olmalı, bulundu {template.shape}")
    vertex_count = template.shape[0]

    faces = np.asarray(as_array(data["f"], "f")).astype(np.uint32).reshape(-1, 3)
    if faces.size and int(faces.max()) >= vertex_count:
        raise SystemExit("f: köşe indeksi köşe sayısını aşıyor")

    shapedirs = np.asarray(as_dense(data["shapedirs"], "shapedirs"), dtype=np.float64)
    if shapedirs.ndim != 3 or shapedirs.shape[:2] != (vertex_count, 3):
        raise SystemExit(f"shapedirs şekli [N,3,K] olmalı, bulundu {shapedirs.shape}")
    total_basis = shapedirs.shape[2]
    if total_basis < n_shape:
        raise SystemExit(
            f"shapedirs {total_basis} sütun içeriyor, --n-shape {n_shape} olamaz"
        )

    if data.get("exprdirs") is not None:
        exprdirs = np.asarray(as_dense(data["exprdirs"], "exprdirs"), dtype=np.float64)
        if exprdirs.ndim == 2:
            exprdirs = exprdirs.reshape(vertex_count, 3, -1)
        if exprdirs.ndim != 3 or exprdirs.shape[:2] != (vertex_count, 3):
            raise SystemExit(f"exprdirs şekli [N,3,E] olmalı, bulundu {exprdirs.shape}")
        shapedirs = shapedirs[:, :, :n_shape]
    else:
        exprdirs = shapedirs[:, :, n_shape:].copy()
        shapedirs = shapedirs[:, :, :n_shape]

    kintree = np.asarray(as_array(data["kintree_table"], "kintree_table"))
    parents = kintree[0].astype(np.int64).reshape(-1)
    joint_count = parents.shape[0]
    parents = np.where((parents < 0) | (parents >= joint_count), -1, parents)
    parents[0] = -1
    for joint in range(1, joint_count):
        if not 0 <= parents[joint] < joint:
            raise SystemExit(f"kintree_table[0][{joint}] = {parents[joint]} geçersiz")

    posedir_count = 9 * (joint_count - 1)
    posedirs = np.asarray(as_dense(data["posedirs"], "posedirs"), dtype=np.float64)
    if posedirs.ndim == 2 and posedirs.shape == (vertex_count * 3, posedir_count):
        posedirs = posedirs.reshape(vertex_count, 3, posedir_count)
    elif posedirs.ndim == 2 and posedirs.shape == (vertex_count, 3 * posedir_count):
        posedirs = posedirs.reshape(vertex_count, 3, posedir_count)
    if posedirs.ndim != 3 or posedirs.shape != (vertex_count, 3, posedir_count):
        raise SystemExit(
            f"posedirs şekli [N,3,{posedir_count}] veya [N*3,{posedir_count}] olmalı, "
            f"bulundu {posedirs.shape}"
        )

    regressor = np.asarray(as_dense(data["J_regressor"], "J_regressor"), dtype=np.float64)
    if regressor.shape != (joint_count, vertex_count):
        raise SystemExit(
            f"J_regressor şekli [{joint_count},{vertex_count}] olmalı, bulundu {regressor.shape}"
        )

    weights = np.asarray(as_dense(data["weights"], "weights"), dtype=np.float64)
    if weights.shape != (vertex_count, joint_count):
        raise SystemExit(
            f"weights şekli [{vertex_count},{joint_count}] olmalı, bulundu {weights.shape}"
        )
    row_sums = weights.sum(axis=1)
    if not np.allclose(row_sums, 1.0, atol=1e-3):
        raise SystemExit("weights satır toplamları 1.0 değil")

    arrays = {
        "v_template": template,
        "faces": faces,
        "shapedirs": np.ascontiguousarray(shapedirs, dtype=np.float64),
        "exprdirs": np.ascontiguousarray(exprdirs, dtype=np.float64),
        "posedirs": np.ascontiguousarray(posedirs, dtype=np.float64),
        "j_regressor": np.ascontiguousarray(regressor, dtype=np.float64),
        "parents": np.ascontiguousarray(parents, dtype=np.int32),
        "weights": np.ascontiguousarray(weights, dtype=np.float64),
    }

    lmk_faces = data.get("lmk_faces_idx")
    lmk_bary = data.get("lmk_bary_coords")
    if lmk_faces is not None and lmk_bary is not None:
        lmk_faces = np.asarray(as_array(lmk_faces, "lmk_faces_idx")).astype(np.uint32).reshape(-1)
        lmk_bary = np.asarray(as_dense(lmk_bary, "lmk_bary_coords"), dtype=np.float64).reshape(-1, 3)
        if lmk_faces.shape[0] != lmk_bary.shape[0]:
            raise SystemExit("lmk_faces_idx ve lmk_bary_coords uzunlukları farklı")
        if lmk_faces.size and int(lmk_faces.max()) >= faces.shape[0]:
            raise SystemExit("lmk_faces_idx: yüz indeksi yüz sayısını aşıyor")
        arrays["lmk_faces_idx"] = lmk_faces
        arrays["lmk_bary_coords"] = lmk_bary

    return NfmModel(arrays=arrays, source=source, license=license_text)


def main() -> None:
    parser = argparse.ArgumentParser(description="FLAME 2023 Open pkl → .nfm")
    parser.add_argument("pickle", type=Path, help="flame2023_Open.pkl")
    parser.add_argument("--out", type=Path, required=True, help="çıktı .nfm dosyası")
    parser.add_argument(
        "--n-shape",
        type=int,
        default=300,
        help="shapedirs'ten ayrılacak şekil bileşeni sayısı (varsayılan 300)",
    )
    parser.add_argument("--source", default=DEFAULT_SOURCE)
    parser.add_argument("--license", dest="license_text", default=DEFAULT_LICENSE)
    args = parser.parse_args()

    data = load_pickle(args.pickle)
    model = convert(data, args.n_shape, args.source, args.license_text)
    write_nfm(args.out, model)

    print(
        f"{args.out}: {model.arrays['v_template'].shape[0]} köşe, "
        f"{model.arrays['faces'].shape[0]} yüz, "
        f"{model.arrays['shapedirs'].shape[2]} şekil, "
        f"{model.arrays['exprdirs'].shape[2]} ifade"
    )


if __name__ == "__main__":
    main()
