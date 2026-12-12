from dataclasses import fields
from types import SimpleNamespace

import numpy as np

from ml.synth.sampling import (
    SampleParams,
    SampleParamsV2,
    sample_generator,
    sample_params,
    sample_params_v2,
)

CONFIG = SimpleNamespace(val_modulus=5)


def sample(index):
    return sample_params_v2(sample_generator(42, index), index, 20, 12, 5, CONFIG)


def assert_fields_equal(a, b, names):
    for name in names:
        x, y = getattr(a, name), getattr(b, name)
        if isinstance(x, np.ndarray):
            np.testing.assert_array_equal(x, y, err_msg=name)
        else:
            assert x == y, name


def test_determinism_and_v1_compatibility():
    for index in range(20):
        v2 = sample(index)
        assert_fields_equal(v2, sample(index), [f.name for f in fields(SampleParamsV2)])
        v1 = sample_params(sample_generator(42, index), index, 20, 12, 5, CONFIG)
        assert_fields_equal(v1, v2, [f.name for f in fields(SampleParams)
                                    if f.name not in {"eye_world", "target_world"}])
        np.testing.assert_array_equal(v1.target_world, v2.target_world)
        np.testing.assert_allclose(np.linalg.norm(v1.eye_world - v1.target_world),
                                   np.linalg.norm(v2.eye_world - v2.target_world))


def test_v2_ranges_and_camera():
    basal = 0
    extreme_yaw = 0
    exposures = []
    for index in range(1000):
        p = sample(index)
        assert -50 <= p.pitch_deg <= 25
        assert -95 <= p.yaw_deg <= 95
        basal += p.pitch_deg <= -18
        extreme_yaw += abs(p.yaw_deg) > 60
        exposures.append(p.aug_params["exposure"])
        pitch, yaw = np.deg2rad([p.pitch_deg, p.yaw_deg])
        direction = np.array([np.sin(yaw) * np.cos(pitch), np.sin(pitch),
                              np.cos(yaw) * np.cos(pitch)])
        delta = p.eye_world - p.target_world
        np.testing.assert_allclose(delta / np.linalg.norm(delta), direction, atol=1e-12)
        for params, ranges in (
            (p.hair_params, {"enabled": (0, 1), "style": (0, 2), "length_m": (0.01, 0.08),
                             "offset_m": (0.003, 0.02), "density": (0.4, 1),
                             "color_r": (0, 1), "color_g": (0, 1), "color_b": (0, 1)}),
            (p.glasses_params, {"enabled": (0, 1), "style": (0, 2),
                                "frame_r_m": (0.018, 0.028), "lens_alpha": (0.15, 0.9),
                                "tint_r": (0, 1), "tint_g": (0, 1), "tint_b": (0, 1)}),
            (p.hat_params, {"enabled": (0, 1), "style": (0, 2), "height_m": (0.02, 0.12)}),
            (p.brow_params, {"thickness": (0.01, 0.03), "arch": (0.005, 0.03),
                             "density": (0.25, 1.0), "lash_density": (0.0, 1.0)}),
            (p.light_params, {"n_lights": (1, 3), "flash_enabled": (0, 1),
                              "flash_intensity": (0.3, 2.5), "shadow_strength": (0.3, 1)}),
            (p.aug_params, {"exposure": (-0.7, 0.7), "gamma_jitter": (-0.1, 0.1),
                            "motion_px": (0, 6), "motion_rad": (0, np.pi),
                            "occluder_prob": (0, 1), "bg_style": (0, 3)}),
        ):
            assert params.keys() == ranges.keys()
            for key, (low, high) in ranges.items():
                assert low <= params[key] <= high, (key, params[key])
        for params, key, choices in (
            (p.hair_params, "enabled", {0, 1}), (p.hair_params, "style", {0, 1, 2}),
            (p.glasses_params, "enabled", {0, 1}), (p.glasses_params, "style", {0, 1, 2}),
            (p.hat_params, "enabled", {0, 1}), (p.hat_params, "style", {0, 1, 2}),
            (p.light_params, "n_lights", {1, 2, 3}), (p.light_params, "flash_enabled", {0, 1}),
            (p.aug_params, "occluder_prob", {0, 1}), (p.aug_params, "bg_style", {0, 1, 2, 3}),
        ):
            assert params[key] in choices
        assert isinstance(p.clothing_enabled, bool)
    assert 0.20 <= basal / 1000 <= 0.30
    assert extreme_yaw > 0
    assert min(exposures) < 0 and max(exposures) > 0
