import tempfile
import time
import unittest
from pathlib import Path

import numpy as np

from ml.synth.lighting import (
    _basis,
    _envmap_to_sh_f64,
    envmap_to_sh,
    eval_sh_irradiance,
    read_hdr_rgbe,
    sample_procedural_sh,
)


def _reference_envmap_to_sh_f64(env_rgb: np.ndarray) -> np.ndarray:
    """Original 64-pass 2D Gauss-Legendre reference implementation."""
    env = np.asarray(env_rgb, dtype=np.float64)
    h, w = env.shape[:2]
    nodes, weights = np.polynomial.legendre.leggauss(8)
    edges = np.cos(np.arange(h + 1) * np.pi / h)
    phi = (np.arange(w) + 0.5) * (2 * np.pi / w)
    result = np.zeros((9, 3), dtype=np.float64)
    for node_y, weight_y in zip(nodes, weights):
        y = ((edges[:-1] + edges[1:]) / 2 + node_y * (edges[:-1] - edges[1:]) / 2)[:, None]
        radius = np.sqrt(np.maximum(0, 1 - y * y))
        for node_phi, weight_phi in zip(nodes, weights):
            p = phi[None, :] + node_phi * np.pi / w
            d = np.stack(np.broadcast_arrays(radius * np.sin(p), y, radius * np.cos(p)), axis=-1)
            area = (edges[:-1] - edges[1:])[:, None] * (np.pi / (2 * w)) * weight_y * weight_phi
            result += np.einsum("hwk,hwc,hw->kc", _basis(d), env, np.broadcast_to(area, (h, w)))
    return result


class LightingTests(unittest.TestCase):
    def test_hdr_flat_and_rle(self):
        pixels = np.array([[32, 64, 128, 129], [255, 128, 1, 128],
                           [42, 50, 60, 0], [10, 20, 30, 130]] * 2, dtype=np.uint8)
        expected = pixels[:, :3] * np.where(pixels[:, 3:4] == 0, 0, np.exp2(pixels[:, 3:4].astype(int) - 136))
        header = b'#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 8\n'
        # Alternate literal and run packets, including a repeated channel.
        rle = b'\x02\x02\x00\x08'
        for channel in range(4):
            rle += bytes([8]) + pixels[:, channel].tobytes()
        rle_run = b'\x02\x02\x00\x08' + b''.join(bytes([136, v]) for v in (32, 64, 128, 129))
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'test.hdr'
            for data in (pixels.tobytes(), rle):
                path.write_bytes(header + data)
                actual = read_hdr_rgbe(path)
                self.assertEqual(actual.dtype, np.float32)
                np.testing.assert_array_equal(actual[0], expected)
            path.write_bytes(header + rle_run)
            np.testing.assert_array_equal(read_hdr_rgbe(path)[0], np.tile(expected[0], (8, 1)))
            for bad in (header + rle[:-1], header.replace(b'-Y', b'+Y') + rle,
                        header.replace(b'32-bit_rle_rgbe', b'other') + rle,
                        header + b'\x02\x02\x00\x08\x00'):
                path.write_bytes(bad)
                with self.assertRaises(ValueError):
                    read_hdr_rgbe(path)

    def test_constant_environment(self):
        sh = envmap_to_sh(np.ones((32, 64, 3)))
        self.assertEqual(sh.dtype, np.float32)
        np.testing.assert_allclose(sh[0], np.sqrt(4*np.pi), atol=1e-5)
        np.testing.assert_allclose(sh[1:], 0, atol=1e-3)
        normals = np.array([[1, 0, 0], [0, 1, 0], [0, 0, -1], [0, -1, 0]])
        np.testing.assert_allclose(eval_sh_irradiance(normals, sh), 1, atol=1e-3)

    def test_directional_lobe(self):
        h, w = 32, 64
        theta = (np.arange(h)[:, None] + 0.5)*np.pi/h
        phi = (np.arange(w)[None, :] + 0.5)*2*np.pi/w
        z = np.sin(theta)*np.cos(phi)
        env = np.repeat(np.exp(16*(z-1))[..., None], 3, axis=-1)
        sh = envmap_to_sh(env)
        result = eval_sh_irradiance(np.array([[0, 0, 1], [0, 0, -1]]), sh)
        self.assertTrue(np.all(result[0] > result[1]))

    def test_procedural_deterministic_and_valid(self):
        a = sample_procedural_sh(np.random.default_rng(42))
        b = sample_procedural_sh(np.random.default_rng(42))
        self.assertEqual(a.source, 'procedural-sh')
        self.assertEqual(a.sh_coeffs.shape, (9, 3))
        self.assertEqual(a.sh_coeffs.dtype, np.float32)
        np.testing.assert_array_equal(a.sh_coeffs, b.sh_coeffs)
        self.assertTrue(0.6 <= np.mean(a.sh_coeffs[0])/np.sqrt(4*np.pi) <= 1.4)
        normals = np.random.default_rng(1).normal(size=(100, 3))
        normals /= np.linalg.norm(normals, axis=-1, keepdims=True)
        result = eval_sh_irradiance(normals, a.sh_coeffs)
        self.assertEqual(result.dtype, np.float32)
        self.assertTrue(np.isfinite(result).all() and (result >= 0).all())

    def test_separable_envmap_to_sh_matches_64_pass_reference(self):
        rng = np.random.default_rng(12345)
        for shape in ((32, 64, 3), (1, 1, 3), (1, 7, 3), (5, 1, 3)):
            env = rng.uniform(0.0, 5.0, size=shape)
            expected_f64 = _reference_envmap_to_sh_f64(env)
            actual_f64 = _envmap_to_sh_f64(env)
            actual_f32 = envmap_to_sh(env)
            np.testing.assert_allclose(actual_f64, expected_f64, atol=1e-12, rtol=0.0)
            self.assertEqual(actual_f32.dtype, np.float32)
            np.testing.assert_allclose(actual_f32, expected_f64, atol=1e-6, rtol=0.0)

    def test_1k_hdri_envmap_to_sh_speed_and_output(self):
        hdri_dir = Path(__file__).resolve().parents[3] / "data" / "hdri"
        hdr_files = sorted(hdri_dir.glob("*_1k.hdr"))
        if not hdr_files:
            self.skipTest("No *_1k.hdr fixture found under data/hdri")
        env = read_hdr_rgbe(hdr_files[0])
        self.assertEqual(env.shape, (512, 1024, 3))
        start = time.perf_counter()
        sh = envmap_to_sh(env)
        elapsed_ms = (time.perf_counter() - start) * 1000.0
        self.assertEqual(sh.shape, (9, 3))
        self.assertEqual(sh.dtype, np.float32)
        self.assertTrue(np.isfinite(sh).all())
        self.assertLess(elapsed_ms, 100.0)


if __name__ == '__main__':
    unittest.main()
