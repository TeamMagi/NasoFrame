import hashlib

import numpy as np

from ml.synth.texture import (
    ProceduralTexture,
    apply_brows,
    generate_eyebrow_uv_mask,
    generate_hair_texture,
    generate_skin_texture,
)


def test_eyebrow_mask_is_boolean_finite_and_density_zero_is_empty():
    mask = generate_eyebrow_uv_mask(96, {"density": 0.8, "thickness": 0.03})
    assert mask.dtype == np.bool_
    assert mask.shape == (96, 96)
    assert np.isfinite(mask).all()
    assert mask.any()
    empty = generate_eyebrow_uv_mask(96, {"density": 0.0})
    assert empty.dtype == np.bool_
    assert not empty.any()


def test_eye_centers_place_brows_above_in_top_down_uv():
    centers = ((0.3, 0.5), (0.7, 0.5))
    mask = generate_eyebrow_uv_mask(
        128, {"density": 1.0, "thickness": 0.04, "arch": 0.02}, centers
    )
    rows, cols = np.where(mask)
    assert len(rows) > 0
    assert rows.mean() / 127 < 0.5
    assert np.any(cols < 64) and np.any(cols > 64)


def test_apply_brows_preserves_albedo_outside_mask():
    albedo = np.full((32, 32, 3), 0.7, dtype=np.float32)
    roughness = np.full((32, 32), 0.5, dtype=np.float32)
    texture = ProceduralTexture(albedo, roughness)
    mask = np.zeros((32, 32), dtype=bool)
    mask[8:15, 10:20] = True

    result = apply_brows(texture, mask, np.random.default_rng(4), {"density": 0.8})

    assert result is not texture
    np.testing.assert_array_equal(result.albedo_linear[~mask], albedo[~mask])
    assert np.any(result.albedo_linear[mask] != albedo[mask])
    assert np.all(result.roughness[mask] != roughness[mask])


def test_hair_texture_ranges_finiteness_and_determinism():
    params = {"density": 0.9, "color_r": 0.16, "color_g": 0.08, "color_b": 0.04}
    first = generate_hair_texture(np.random.default_rng(19), 64, params)
    second = generate_hair_texture(np.random.default_rng(19), 64, params)
    assert first.albedo_linear.shape == (64, 64, 3)
    assert first.alpha.shape == first.roughness.shape == (64, 64)
    assert first.albedo_linear.dtype == first.alpha.dtype == first.roughness.dtype == np.float32
    for field in (first.albedo_linear, first.alpha, first.roughness):
        assert np.isfinite(field).all()
    assert first.albedo_linear.min() >= 0 and first.albedo_linear.max() <= 1
    assert first.alpha.min() >= 0 and first.alpha.max() <= 1
    assert first.roughness.min() >= 0.2 and first.roughness.max() <= 0.9
    np.testing.assert_array_equal(first.albedo_linear, second.albedo_linear)
    np.testing.assert_array_equal(first.alpha, second.alpha)
    np.testing.assert_array_equal(first.roughness, second.roughness)


def test_generate_skin_texture_v1_seed_output_digest_is_unchanged():
    texture = generate_skin_texture(
        np.random.default_rng(123),
        48,
        {"melanin": 0.31, "hemoglobin": 0.62, "pore_amp": 0.4, "freckle_density": 0.12},
    )
    digest = hashlib.sha256(
        texture.albedo_linear.tobytes() + texture.roughness.tobytes()
    ).hexdigest()
    assert digest == "4b641f06a0037769f6479887c0c472c3dacc698676688d39736fb409fcf94bf4"
