"""Contract tests for the image-space synthetic augmentations."""

import numpy as np

from ml.synth.augment import (
    apply_color_exposure,
    apply_motion_blur,
    apply_partial_occluder,
    generate_background,
)


def test_background_styles_have_expected_shape_dtype_and_range():
    for style in range(4):
        image = generate_background(np.random.default_rng(20 + style), 48, 64, style)
        assert image.shape == (48, 64, 3)
        assert image.dtype == np.float32
        assert np.isfinite(image).all()
        assert image.min() >= 0.0
        assert image.max() <= 1.0
    solid = generate_background(np.random.default_rng(3), 8, 9, 0)
    assert np.all(solid == solid[0, 0])


def test_color_exposure_returns_clipped_float32_rgb():
    image = np.full((7, 9, 3), 0.4, dtype=np.float32)
    result = apply_color_exposure(image, exposure=1.0, gamma_jitter=0.0)
    assert result.shape == image.shape
    assert result.dtype == np.float32
    assert np.allclose(result, 0.8)
    assert result.max() <= 1.0


def test_motion_blur_identity_on_flat_image_and_preserves_energy():
    flat = np.full((32, 40, 3), 0.37, dtype=np.float32)
    assert np.array_equal(apply_motion_blur(flat, 0.25, 0.7), flat)
    assert np.allclose(apply_motion_blur(flat, 9.0, 1.1), flat, atol=1e-6)

    rng = np.random.default_rng(12)
    image = rng.uniform(0.0, 1.0, size=(51, 43, 3)).astype(np.float32)
    blurred = apply_motion_blur(image, 13.5, 0.48)
    assert blurred.shape == image.shape
    assert blurred.dtype == np.float32
    assert np.allclose(blurred.sum(axis=(0, 1)), image.sum(axis=(0, 1)), rtol=0.01)


def test_partial_occluder_mask_and_output_are_valid_and_deterministic():
    image = np.full((96, 112, 3), 0.5, dtype=np.float32)
    first, first_mask = apply_partial_occluder(np.random.default_rng(101), image)
    second, second_mask = apply_partial_occluder(np.random.default_rng(101), image)
    assert first.shape == image.shape
    assert first.dtype == np.float32
    assert first_mask.shape == image.shape[:2]
    assert first_mask.dtype == np.bool_
    assert 0 < first_mask.mean() < 0.40
    assert np.isfinite(first).all()
    assert first.min() >= 0.0 and first.max() <= 1.0
    assert np.array_equal(first, second)
    assert np.array_equal(first_mask, second_mask)


def test_background_generation_is_deterministic():
    for style in range(4):
        a = generate_background(np.random.default_rng(55), 31, 47, style)
        b = generate_background(np.random.default_rng(55), 31, 47, style)
        assert np.array_equal(a, b)
