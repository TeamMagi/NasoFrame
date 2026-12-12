import hashlib
import json
from pathlib import Path

import numpy as np

from ml.facemodel.nfm import read_nfm
from ml.synth.model import load_face_asset
from ml.synth.tests.test_model import FIXTURE, make_topology
from ml.synth.texture import (
    ProceduralTexture,
    apply_anatomical_skin_v2,
    apply_brows,
    eye_uv_centers_from_asset,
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


def _make_anatomical_asset(tmp_path: Path, *, include_eyes=True, include_lips=True):
    nfm = read_nfm(FIXTURE)
    topology = make_topology(nfm)
    vertices = nfm.arrays["v_template"]
    topology["regions"]["scalp"] = np.flatnonzero(vertices[:, 1] >= 0.075).tolist()
    topology["regions"]["face"] = np.flatnonzero(vertices[:, 1] < 0.075).tolist()
    if include_eyes:
        for name, x in (("left_eye", 0.045), ("right_eye", -0.045)):
            dists = np.linalg.norm(vertices - [x, 0.028, 0.07], axis=1)
            topology["regions"][name] = sorted(np.argsort(dists)[:3].tolist())
    else:
        topology["regions"].pop("left_eye", None)
        topology["regions"].pop("right_eye", None)
    if include_lips:
        lip_dists = np.linalg.norm(vertices - [0.0, -0.025, 0.075], axis=1)
        topology["regions"]["lips"] = sorted(np.argsort(lip_dists)[:6].tolist())
    else:
        topology["regions"].pop("lips", None)
    path = tmp_path / "topology.json"
    path.write_text(json.dumps(topology), encoding="utf-8")
    return load_face_asset(FIXTURE, path)


def test_eye_uv_centers_from_asset_returns_sorted_uvs_or_none(tmp_path):
    asset = _make_anatomical_asset(tmp_path)
    centers = eye_uv_centers_from_asset(asset)
    assert centers is not None
    right_uv, left_uv = centers
    assert right_uv[0] < left_uv[0]
    split_ids = asset.vertex_region_id[asset.source_vertex]
    for name, uv in (("right_eye", right_uv), ("left_eye", left_uv)):
        rid = asset.region_names.index(name) + 1
        expected = asset.split_uv[split_ids == rid].mean(axis=0)
        np.testing.assert_allclose(uv, expected, atol=1e-7)

    no_eyes = _make_anatomical_asset(tmp_path, include_eyes=False)
    assert eye_uv_centers_from_asset(no_eyes) is None


def test_apply_brows_with_eye_centers_draws_lashes_proportional_to_density():
    albedo = np.full((64, 64, 3), 0.65, dtype=np.float32)
    roughness = np.full((64, 64), 0.58, dtype=np.float32)
    tex = ProceduralTexture(albedo, roughness)
    empty_mask = np.zeros((64, 64), dtype=bool)
    centers = ((0.37, 0.39), (0.63, 0.39))

    zero_lash = apply_brows(
        tex, empty_mask, np.random.default_rng(7), {"density": 0.8, "lash_density": 0.0},
        eye_uv_centers=centers,
    )
    np.testing.assert_array_equal(zero_lash.albedo_linear, albedo)

    mid_lash = apply_brows(
        tex, empty_mask, np.random.default_rng(7), {"density": 0.8, "lash_density": 0.4},
        eye_uv_centers=centers,
    )
    strong_lash = apply_brows(
        tex, empty_mask, np.random.default_rng(7), {"density": 0.8, "lash_density": 1.0},
        eye_uv_centers=centers,
    )
    lash_row = round((0.39 - 0.018) * 64 - 0.5)
    eye_col = round(0.37 * 64 - 0.5)
    assert strong_lash.albedo_linear[lash_row, eye_col].mean() < mid_lash.albedo_linear[lash_row, eye_col].mean()
    assert mid_lash.albedo_linear[lash_row, eye_col].mean() < albedo[lash_row, eye_col].mean()
    # Lower half of UV far from upper eyelid stays untouched.
    np.testing.assert_array_equal(strong_lash.albedo_linear[40:, :], albedo[40:, :])


def test_apply_anatomical_skin_v2_lips_eyes_and_stubble(tmp_path):
    asset = _make_anatomical_asset(tmp_path)
    base = generate_skin_texture(np.random.default_rng(5), 64)
    base_copy = base.albedo_linear.copy()
    first = apply_anatomical_skin_v2(base, asset, np.random.default_rng(11))
    second = apply_anatomical_skin_v2(base, asset, np.random.default_rng(11))
    np.testing.assert_array_equal(base.albedo_linear, base_copy)
    np.testing.assert_array_equal(first.albedo_linear, second.albedo_linear)
    np.testing.assert_array_equal(first.roughness, second.roughness)
    assert first.albedo_linear.dtype == first.roughness.dtype == np.float32
    assert first.albedo_linear.min() >= 0.0 and first.albedo_linear.max() <= 1.0
    assert first.roughness.min() >= 0.25 and first.roughness.max() <= 0.85

    split_ids = asset.vertex_region_id[asset.source_vertex]
    lips_uv = asset.split_uv[split_ids == asset.region_names.index("lips") + 1]
    lip_col, lip_row = np.clip((lips_uv.mean(axis=0) * 64).astype(int), 0, 63)
    assert first.roughness[lip_row, lip_col] < 0.42
    # Warmer/redder lip shift raises red relative to green/blue vs base skin.
    lip_rg_before = base.albedo_linear[lip_row, lip_col, 0] - base.albedo_linear[lip_row, lip_col, 1]
    lip_rg_after = first.albedo_linear[lip_row, lip_col, 0] - first.albedo_linear[lip_row, lip_col, 1]
    assert lip_rg_after > lip_rg_before

    right_uv, _ = eye_uv_centers_from_asset(asset)
    eye_col, eye_row = np.clip((np.asarray(right_uv) * 64).astype(int), 0, 63)
    assert first.roughness[eye_row, eye_col] <= 0.30
    # Surrounding sclera pixels get brighter/less saturated or iris center is dark.
    eye_patch = first.albedo_linear[max(0, eye_row - 1):eye_row + 2, max(0, eye_col - 2):eye_col + 3]
    assert eye_patch.min() < 0.45 and eye_patch.max() > 0.55

    # Verify stubble probability (~35%) and restriction to UV lower half outside lips/eyes.
    bare_asset = _make_anatomical_asset(tmp_path, include_eyes=False, include_lips=False)
    flat = ProceduralTexture(
        np.full((64, 64, 3), 0.7, dtype=np.float32),
        np.full((64, 64), 0.55, dtype=np.float32),
    )
    stubble_hits = 0
    for seed in range(60):
        styled = apply_anatomical_skin_v2(flat, bare_asset, np.random.default_rng(seed))
        np.testing.assert_array_equal(styled.albedo_linear[:32, :], flat.albedo_linear[:32, :])
        if not np.array_equal(styled.albedo_linear[32:, :], flat.albedo_linear[32:, :]):
            stubble_hits += 1
            assert styled.albedo_linear[32:, :].min() < 0.7
    assert 10 <= stubble_hits <= 32
