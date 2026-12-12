"""Contract tests for FLAME 2023 Open topology, downloader, and license archive."""

from __future__ import annotations

import json
import os
import pickle
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import scipy.sparse as sp

from ml.facemodel import flame_to_nfm
from ml.facemodel.nfm import read_nfm, write_nfm
from ml.synth.model import load_face_asset

REPO_ROOT = Path(__file__).resolve().parents[3]
TOPOLOGY_PATH = REPO_ROOT / "docs/contracts/topology/flame2023_open.topology.json"
DOWNLOADER_PATH = REPO_ROOT / "ml/facemodel/download_flame_open.ps1"
HDRI_DOWNLOADER_PATH = REPO_ROOT / "ml/synth/download_hdri_cc0.ps1"
LICENSE_PATH = REPO_ROOT / "docs/lisanslar/flame-2023-open-2026-12-12.txt"
REAL_FLAME_NFM_PATH = REPO_ROOT / "models/flame/flame2023_open.nfm"

EXPECTED_VERTEX_COUNT = 5023
EXPECTED_FACE_COUNT = 9976
EXPECTED_TEMPLATE_HASH = "632527ca26eb64ae"
EXPECTED_REGIONS = frozenset({"face", "nose", "lips", "left_eye", "right_eye", "scalp", "neck"})
EXPECTED_REFERENCES = frozenset({"nose_tip", "chin", "left_eye", "right_eye"})
EXPECTED_DOWNLOAD_URL = (
    "https://download.is.tue.mpg.de/download.php?domain=flame&sfile=FLAME2023Open.zip&resume=1"
)


def _make_synthetic_flame_dict() -> dict:
    """Gerçek FLAME 2023 Open yapısında küçük ama tam sentetik sözlük üretir."""
    rng = np.random.default_rng(42)
    vertex_count = 6
    joint_count = 3
    n_shape = 3
    n_expr = 2

    v_template = rng.normal(0.0, 0.1, size=(vertex_count, 3)).astype(np.float64)
    faces = np.array(
        [[0, 1, 2], [1, 3, 2], [2, 3, 4], [3, 5, 4]],
        dtype=np.uint32,
    )
    shapedirs = rng.normal(0.0, 0.02, size=(vertex_count, 3, n_shape + n_expr)).astype(np.float64)
    posedirs = rng.normal(0.0, 0.01, size=(vertex_count, 3, 9 * (joint_count - 1))).astype(np.float64)

    j_dense = np.zeros((joint_count, vertex_count), dtype=np.float64)
    j_dense[0, 0] = 0.6
    j_dense[0, 1] = 0.4
    j_dense[1, 2] = 1.0
    j_dense[2, 4] = 0.25
    j_dense[2, 5] = 0.75
    j_regressor = sp.csc_matrix(j_dense)

    kintree_table = np.array([[-1, 0, 1], [0, 1, 2]], dtype=np.int64)
    weights_raw = rng.uniform(0.1, 1.0, size=(vertex_count, joint_count)).astype(np.float64)
    weights = weights_raw / weights_raw.sum(axis=1, keepdims=True)

    return {
        "v_template": v_template,
        "f": faces,
        "shapedirs": shapedirs,
        "posedirs": posedirs,
        "J_regressor": j_regressor,
        "kintree_table": kintree_table,
        "weights": weights,
        "lmk_faces_idx": np.array([0, 2], dtype=np.uint32),
        "lmk_bary_coords": np.array([[0.5, 0.25, 0.25], [0.2, 0.3, 0.5]], dtype=np.float64),
    }


class FlameLoaderContractTests(unittest.TestCase):
    def test_topology_contract_structure(self) -> None:
        self.assertTrue(TOPOLOGY_PATH.is_file(), f"Topoloji dosyası eksik: {TOPOLOGY_PATH}")
        topology = json.loads(TOPOLOGY_PATH.read_text(encoding="utf-8"))

        self.assertEqual(topology["schema_version"], 1)
        model = topology["model"]
        self.assertEqual(model["source"], "FLAME 2023 Open")
        self.assertEqual(model["vertex_count"], EXPECTED_VERTEX_COUNT)
        self.assertEqual(model["face_count"], EXPECTED_FACE_COUNT)
        self.assertEqual(model["template_hash"], EXPECTED_TEMPLATE_HASH)

        self.assertEqual(
            topology["axes"],
            {"up": "+Y", "forward": "+Z", "left": "+X", "unit": "m"},
        )

        regions = topology["regions"]
        self.assertIsInstance(regions, dict)
        self.assertTrue(EXPECTED_REGIONS.issubset(regions.keys()))
        for name, indices in regions.items():
            self.assertIsInstance(indices, list, f"Bölge listesi hatalı: {name}")
            self.assertGreater(len(indices), 0, f"Bölge boş: {name}")
            self.assertEqual(indices, sorted(set(indices)), f"Bölge sıralı/tekil değil: {name}")
            self.assertGreaterEqual(indices[0], 0)
            self.assertLess(indices[-1], EXPECTED_VERTEX_COUNT)

        self.assertTrue(set(regions["nose"]).issubset(regions["face"]))
        self.assertTrue(set(regions["left_eye"]).isdisjoint(regions["right_eye"]))

        refs = topology["reference_vertices"]
        self.assertIsInstance(refs, dict)
        self.assertTrue(EXPECTED_REFERENCES.issubset(refs.keys()))
        for name in EXPECTED_REFERENCES:
            idx = refs[name]
            self.assertIs(type(idx), int, f"Referans köşe int olmalı: {name}")
            self.assertTrue(0 <= idx < EXPECTED_VERTEX_COUNT, f"Referans aralık dışı: {name}={idx}")

        uv = topology["uv"]
        self.assertEqual(uv["method"], "cylindrical-v0")
        self.assertGreaterEqual(uv["split_vertex_count"], EXPECTED_VERTEX_COUNT)
        self.assertEqual(len(uv["source_vertex"]), uv["split_vertex_count"])
        self.assertEqual(len(uv["uv"]), uv["split_vertex_count"])
        self.assertEqual(len(uv["faces"]), EXPECTED_FACE_COUNT)

    def test_download_script_contract(self) -> None:
        self.assertTrue(DOWNLOADER_PATH.is_file(), f"İndirici betik eksik: {DOWNLOADER_PATH}")
        self.assertTrue(DOWNLOADER_PATH.read_bytes().startswith(b"\xef\xbb\xbf"))
        text = DOWNLOADER_PATH.read_text(encoding="utf-8-sig")

        # İndirme adresi ve kimlik akışı
        self.assertIn(EXPECTED_DOWNLOAD_URL, text)
        self.assertIn("application/x-www-form-urlencoded", text)
        self.assertIn("FLAME_USERNAME", text)
        self.assertIn("FLAME_PASSWORD", text)
        self.assertIn("-AsSecureString", text)

        # Dış try/finally içinde HttpClient / HttpClientHandler ve iç kimlik temizliği
        fn_start = text.index("function Invoke-FlameZipDownload")
        fn_end = text.index("function Expand-FlameOpenCleanRoom")
        fn_body = text[fn_start:fn_end]
        outer_try_idx = fn_body.index("    try {")
        inner_try_idx = fn_body.index("        try {")
        client_idx = fn_body.index("$client = New-Object System.Net.Http.HttpClient($handler)")
        zero_idx = fn_body.index("ZeroFreeGlobalAllocUnicode($ptr)")
        outer_finally_idx = fn_body.rindex("    finally {")
        self.assertLess(outer_try_idx, inner_try_idx)
        self.assertLess(inner_try_idx, client_idx)
        self.assertLess(client_idx, zero_idx)
        self.assertLess(zero_idx, outer_finally_idx)
        outer_finally = fn_body[outer_finally_idx:]
        self.assertIn("$response.Dispose()", outer_finally)
        self.assertIn("$client.Dispose()", outer_finally)
        self.assertIn("$handler.Dispose()", outer_finally)

        # Göreli -OutDir yolunun $RepoRoot'a göre çözülmesi
        self.assertIn("[System.IO.Path]::IsPathRooted($OutDir)", text)
        self.assertIn("Join-Path $RepoRoot $OutDir", text)

        # ZIP magic imza kontrolü (PK\x03\x04)
        for byte_hex in ("0x50", "0x4B", "0x03", "0x04"):
            self.assertIn(byte_hex, text)

        # Clean-room (ADR 0003) çıkarma süzgeci
        self.assertIn("ZipFile]::OpenRead", text)
        self.assertIn("Path]::GetFileName", text)
        self.assertIn("flame2023_Open.pkl", text)
        self.assertIn("FLAME2023_Open Readme.pdf", text)

        # Dönüşüm ve doğrulama zinciri
        self.assertIn("ml/facemodel/flame_to_nfm.py", text)
        self.assertIn("ml/facemodel/make_parity_fixture.py", text)
        self.assertIn("load_face_asset", text)
        self.assertIn("cargo", text)
        self.assertIn("naso-facemodel", text)

        # Özel -OutDir için Rust parite atlama koruması
        self.assertIn('Join-Path $RepoRoot "models\\flame"', text)
        self.assertIn("crates/facemodel/tests/parity.rs", text)
        self.assertIn("models/flame/flame2023_open.nfm", text)

        # MinGW bozuk dlltool PATH koruması (yalnız cargo parity kapsamında)
        self.assertIn(r"C:\MinGW\bin", text)
        self.assertIn("Get-Command dlltool", text)
        self.assertIn("$env:PATH = $oldPath", text)

    def test_hdri_download_script_contract(self) -> None:
        self.assertTrue(HDRI_DOWNLOADER_PATH.is_file(), f"HDRI betiği eksik: {HDRI_DOWNLOADER_PATH}")
        self.assertTrue(HDRI_DOWNLOADER_PATH.read_bytes().startswith(b"\xef\xbb\xbf"))
        text = HDRI_DOWNLOADER_PATH.read_text(encoding="utf-8-sig")

        self.assertIn('$ProgressPreference = "SilentlyContinue"', text)
        self.assertIn(
            "[Net.ServicePointManager]::SecurityProtocol = "
            "[Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12",
            text,
        )
        self.assertIn('$response.PSObject.Properties["hdri"]', text)
        self.assertIn('$hdriObj.PSObject.Properties["1k"]', text)
        self.assertIn('$oneK.PSObject.Properties["hdr"]', text)

    def test_synthetic_flame_pickle_roundtrip_and_cli(self) -> None:
        data = _make_synthetic_flame_dict()
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            pkl_path = tmp_dir / "synthetic_flame.pkl"
            nfm_path = tmp_dir / "synthetic_flame.nfm"
            cli_nfm_path = tmp_dir / "synthetic_flame_cli.nfm"

            with open(pkl_path, "wb") as handle:
                pickle.dump(data, handle, protocol=2)

            loaded = flame_to_nfm.load_pickle(pkl_path)
            model = flame_to_nfm.convert(
                loaded,
                n_shape=3,
                source="Synthetic FLAME",
                license_text="TEST-LICENSE",
            )
            write_nfm(nfm_path, model)

            reloaded = read_nfm(nfm_path)
            self.assertEqual(reloaded.source, "Synthetic FLAME")
            self.assertEqual(reloaded.license, "TEST-LICENSE")
            np.testing.assert_allclose(reloaded.arrays["v_template"], data["v_template"])
            np.testing.assert_array_equal(reloaded.arrays["faces"], data["f"])
            np.testing.assert_allclose(reloaded.arrays["shapedirs"], data["shapedirs"][:, :, :3])
            np.testing.assert_allclose(reloaded.arrays["exprdirs"], data["shapedirs"][:, :, 3:])
            np.testing.assert_allclose(reloaded.arrays["posedirs"], data["posedirs"])
            np.testing.assert_allclose(
                reloaded.arrays["j_regressor"], data["J_regressor"].toarray()
            )
            np.testing.assert_array_equal(
                reloaded.arrays["parents"], np.array([-1, 0, 1], dtype=np.int32)
            )
            np.testing.assert_allclose(reloaded.arrays["weights"], data["weights"])
            np.testing.assert_array_equal(reloaded.arrays["lmk_faces_idx"], data["lmk_faces_idx"])
            np.testing.assert_allclose(reloaded.arrays["lmk_bary_coords"], data["lmk_bary_coords"])

            # CLI çalışması (sys.path[0] == ml/facemodel iken `from nfm import ...` fallback'i)
            proc = subprocess.run(
                [
                    sys.executable,
                    str(REPO_ROOT / "ml/facemodel/flame_to_nfm.py"),
                    str(pkl_path),
                    "--out",
                    str(cli_nfm_path),
                    "--n-shape",
                    "3",
                    "--source",
                    "Synthetic FLAME",
                    "--license",
                    "TEST-LICENSE",
                ],
                cwd=REPO_ROOT,
                check=True,
                capture_output=True,
                encoding="utf-8",
                env={**os.environ, "PYTHONIOENCODING": "utf-8"},
            )
            self.assertIn("6 köşe, 4 yüz, 3 şekil, 2 ifade", proc.stdout)
            cli_reloaded = read_nfm(cli_nfm_path)
            self.assertEqual(set(cli_reloaded.arrays.keys()), set(reloaded.arrays.keys()))
            for key, expected in reloaded.arrays.items():
                np.testing.assert_array_equal(cli_reloaded.arrays[key], expected)

    def test_numpy_underscore_core_pickle_compat(self) -> None:
        data = _make_synthetic_flame_dict()
        raw_p2 = pickle.dumps(data, protocol=2)
        if b"cnumpy.core.multiarray\n_reconstruct\n" in raw_p2:
            patched_p2 = raw_p2.replace(
                b"cnumpy.core.multiarray\n_reconstruct\n",
                b"cnumpy._core.multiarray\n_reconstruct\n",
            )
        else:
            patched_p2 = raw_p2
        self.assertIn(b"cnumpy._core.multiarray\n_reconstruct\n", patched_p2)

        arr = np.arange(12, dtype=np.float64).reshape(4, 3)
        raw_p5 = pickle.dumps({"arr": arr}, protocol=5)
        if b"\x8c\x12numpy.core.numeric" in raw_p5:
            patched_p5 = raw_p5.replace(
                b"\x8c\x12numpy.core.numeric",
                b"\x8c\x13numpy._core.numeric",
            )
            if raw_p5[2] == 0x95:
                frame_len = struct.unpack_from("<Q", raw_p5, 3)[0] + 1
                patched_p5 = patched_p5[:3] + struct.pack("<Q", frame_len) + patched_p5[11:]
        else:
            patched_p5 = raw_p5
        self.assertIn(b"\x8c\x13numpy._core.numeric", patched_p5)

        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            p2_path = tmp_dir / "np2_reconstruct.pkl"
            p5_path = tmp_dir / "np2_frombuffer.pkl"
            p2_path.write_bytes(patched_p2)
            p5_path.write_bytes(patched_p5)

            loaded_p2 = flame_to_nfm.load_pickle(p2_path)
            model_p2 = flame_to_nfm.convert(
                loaded_p2, n_shape=3, source="NP2", license_text="CC-BY-4.0"
            )
            np.testing.assert_allclose(model_p2.arrays["v_template"], data["v_template"])
            np.testing.assert_allclose(
                model_p2.arrays["j_regressor"], data["J_regressor"].toarray()
            )

            loaded_p5 = flame_to_nfm.load_pickle(p5_path)
            np.testing.assert_array_equal(loaded_p5["arr"], arr)

    def test_safe_unpickler_rejects_disallowed_globals(self) -> None:
        csr = sp.csr_matrix(np.eye(2, dtype=np.float64))
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            csr_path = tmp_dir / "csr.pkl"
            eval_path = tmp_dir / "eval.pkl"
            with open(csr_path, "wb") as handle:
                pickle.dump({"J": csr}, handle, protocol=2)
            eval_path.write_bytes(b"\x80\x02cbuiltins\neval\n(V1+1\ntR.")

            with self.assertRaises(pickle.UnpicklingError):
                flame_to_nfm.load_pickle(csr_path)
            with self.assertRaises(pickle.UnpicklingError):
                flame_to_nfm.load_pickle(eval_path)

    def test_license_archive_exists_and_non_empty(self) -> None:
        self.assertTrue(LICENSE_PATH.is_file(), f"Lisans arşivi eksik: {LICENSE_PATH}")
        content = LICENSE_PATH.read_text(encoding="utf-8")
        self.assertGreater(len(content.strip()), 0)
        self.assertIn("https://flame.is.tue.mpg.de/modellicense.html", content)
        self.assertIn("2026-12-12", content)
        self.assertIn("FLAME 2023 Open", content)
        self.assertIn("Open Model License", content)
        self.assertIn("https://creativecommons.org/licenses/by/4.0/", content)

    def test_real_flame_load_face_asset_when_present(self) -> None:
        if not REAL_FLAME_NFM_PATH.is_file():
            self.skipTest(
                f"{REAL_FLAME_NFM_PATH} diskte yok; gerçek FLAME yükleme testi atlandı."
            )
        asset = load_face_asset(REAL_FLAME_NFM_PATH, TOPOLOGY_PATH)
        self.assertEqual(asset.vertex_count, EXPECTED_VERTEX_COUNT)
        self.assertEqual(asset.face_count, EXPECTED_FACE_COUNT)
        self.assertEqual(asset.template_hash, EXPECTED_TEMPLATE_HASH)
        self.assertTrue(EXPECTED_REGIONS.issubset(asset.region_names))
        self.assertTrue(EXPECTED_REFERENCES.issubset(asset.reference_vertices.keys()))


if __name__ == "__main__":
    unittest.main()
