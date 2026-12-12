"""Deterministic, per-sample parameter sampling for synthetic faces."""

from dataclasses import dataclass, fields
from hashlib import sha256
from typing import Literal, Protocol

import numpy as np


class SamplingConfig(Protocol):
    val_modulus: int


@dataclass(frozen=True)
class SampleParams:
    sample_id: str
    split: Literal["train", "validation"]
    shape: np.ndarray
    expression: np.ndarray
    pose: np.ndarray
    translation: np.ndarray
    eye_world: np.ndarray
    target_world: np.ndarray
    up_world: np.ndarray
    focal_eq_mm: float
    distortion_k1_k2: tuple[float, float]
    sensor_noise_sigma: float
    blur_sigma_px: float
    wb_gains_rgb: tuple[float, float, float]
    jpeg_quality: int
    skin_tone_params: dict[str, float]
    sh_seed: int
    nose_params: dict[str, float]


@dataclass(frozen=True)
class SampleParamsV2(SampleParams):
    pitch_deg: float
    yaw_deg: float
    hair_params: dict[str, float]
    glasses_params: dict[str, float]
    hat_params: dict[str, float]
    brow_params: dict[str, float]
    clothing_enabled: bool
    light_params: dict[str, float]
    aug_params: dict[str, float]


def sample_generator(seed: int, index: int) -> np.random.Generator:
    """Create a stream independent of the order in which samples are generated."""
    digest = sha256(f"{seed}:{index}".encode()).digest()
    return np.random.Generator(np.random.PCG64(int.from_bytes(digest[:8], "little")))


def sample_params(
    rng: np.random.Generator,
    index: int,
    shape_dim: int,
    expr_dim: int,
    joint_count: int,
    config: SamplingConfig,
) -> SampleParams:
    """Draw parameters in a fixed order from the supplied generator."""
    shape = np.clip(rng.normal(0, 1, shape_dim), -3, 3).astype(np.float32)
    expression = np.clip(rng.normal(0, 0.5, expr_dim), -2, 2).astype(np.float32)
    pose = np.zeros((joint_count, 3), dtype=np.float32)
    if joint_count > 0:
        pose[0] = rng.uniform(-0.15, 0.15, 3)
    if joint_count > 1:
        pose[1] = rng.uniform(-0.3, 0.3, 3)
    if joint_count > 2:
        pose[2, 0] = rng.uniform(0, 0.25)
    for joint in range(3, min(joint_count, 5)):
        pose[joint] = rng.uniform(-0.1, 0.1, 3)
    translation = rng.normal(0, 0.005, 3).astype(np.float32)

    target = np.array([0.0, 0.02, 0.02]) + rng.uniform(-0.01, 0.01, 3)
    distance = rng.uniform(0.35, 0.75)
    yaw = rng.uniform(-np.pi / 3, np.pi / 3)
    pitch = rng.uniform(-np.deg2rad(25), np.deg2rad(25))
    direction = np.array([np.sin(yaw) * np.cos(pitch), np.sin(pitch),
                          np.cos(yaw) * np.cos(pitch)])
    eye = target + distance * direction
    focal = float(np.exp(rng.uniform(np.log(24), np.log(77))))
    distortion = (float(rng.uniform(-0.08, 0.08)), float(rng.uniform(-0.02, 0.02)))
    noise = float(rng.uniform(0.002, 0.02))
    blur = float(rng.uniform(0, 1.2))
    wb = (float(rng.uniform(0.85, 1.15)), 1.0, float(rng.uniform(0.85, 1.15)))
    jpeg = int(rng.integers(75, 99))
    skin = {
        "melanin": float(rng.uniform(0.05, 0.9)),
        "hemoglobin": float(rng.uniform(0.2, 0.8)),
        "pore_amp": float(rng.uniform(0, 1)),
        "freckle_density": float(rng.uniform(0, 0.3)),
    }
    sh_seed = int(rng.integers(0, 2**64, dtype=np.uint64))
    nose = {"projection_m": float(rng.uniform(-0.004, 0.004)),
            "width_scale": float(rng.uniform(0.9, 1.1))}
    return SampleParams(
        sample_id=f"synthetic-{index:05d}",
        split="validation" if index % config.val_modulus == 0 else "train",
        shape=shape, expression=expression, pose=pose, translation=translation,
        eye_world=eye, target_world=target, up_world=np.array([0.0, 1.0, 0.0]),
        focal_eq_mm=focal, distortion_k1_k2=distortion, sensor_noise_sigma=noise,
        blur_sigma_px=blur, wb_gains_rgb=wb, jpeg_quality=jpeg,
        skin_tone_params=skin, sh_seed=sh_seed, nose_params=nose,
    )


def sample_params_v2(
    rng: np.random.Generator,
    index: int,
    shape_dim: int,
    expr_dim: int,
    joint_count: int,
    config: SamplingConfig,
) -> SampleParamsV2:
    """Draw the v1 stream first, followed by v2 parameters in a fixed order."""
    base = sample_params(rng, index, shape_dim, expr_dim, joint_count, config)
    pitch_deg = float(rng.uniform(-50, -18) if rng.random() < 0.25
                      else rng.uniform(-18, 25))
    yaw_deg = float(rng.uniform(-95, 95))
    pitch, yaw = np.deg2rad([pitch_deg, yaw_deg])
    direction = np.array([np.sin(yaw) * np.cos(pitch), np.sin(pitch),
                          np.cos(yaw) * np.cos(pitch)])
    distance = np.linalg.norm(base.eye_world - base.target_world)

    # Interpolate dark brown through blond to gray.
    color_pos = rng.uniform(0, 2)
    colors = np.array([[0.08, 0.035, 0.02], [0.65, 0.48, 0.22], [0.55, 0.55, 0.55]])
    color_index = min(int(color_pos), 1)
    color = colors[color_index] * (1 - (color_pos - color_index))
    color += colors[color_index + 1] * (color_pos - color_index)
    hair = {
        "enabled": float(rng.random() < 0.75), "style": float(rng.integers(0, 3)),
        "length_m": float(rng.uniform(0.01, 0.08)),
        "offset_m": float(rng.uniform(0.003, 0.02)),
        "density": float(rng.uniform(0.4, 1)),
        "color_r": float(color[0]), "color_g": float(color[1]), "color_b": float(color[2]),
    }
    glasses_enabled = float(rng.random() < 0.3)
    glasses_style = float(rng.integers(0, 3))
    frame_radius = float(rng.uniform(0.018, 0.028))
    sunglasses = rng.random() < 0.15
    lens_alpha = float(rng.uniform(0.6, 0.9) if sunglasses else rng.uniform(0.15, 0.7))
    tint = rng.uniform(0.05, 0.3, 3) if sunglasses else rng.uniform(0.7, 1, 3)
    glasses = {
        "enabled": glasses_enabled, "style": glasses_style, "frame_r_m": frame_radius,
        "lens_alpha": lens_alpha, "tint_r": float(tint[0]),
        "tint_g": float(tint[1]), "tint_b": float(tint[2]),
    }
    hat = {"enabled": float(rng.random() < 0.15), "style": float(rng.integers(0, 3)),
           "height_m": float(rng.uniform(0.02, 0.12))}
    brow = {
        "thickness": float(rng.uniform(0.010, 0.030)),
        "arch": float(rng.uniform(0.005, 0.030)),
        "density": float(rng.uniform(0.25, 1.0)),
        "lash_density": float(rng.uniform(0.0, 1.0)),
    }
    clothing = bool(rng.random() < 0.6)
    light = {
        "n_lights": float(rng.integers(1, 4)), "flash_enabled": float(rng.random() < 0.3),
        "flash_intensity": float(rng.uniform(0.3, 2.5)),
        "shadow_strength": float(rng.uniform(0.3, 1)),
    }
    exposure = float(rng.uniform(-0.7, 0.7))
    gamma = float(rng.uniform(-0.1, 0.1))
    motion = float(rng.uniform(0, 6)) if rng.random() < 0.3 else 0.0
    aug = {
        "exposure": exposure, "gamma_jitter": gamma, "motion_px": motion,
        "motion_rad": float(rng.uniform(0, np.pi)),
        "occluder_prob": float(rng.random() < 0.15), "bg_style": float(rng.integers(0, 4)),
    }
    base_fields = {field.name: getattr(base, field.name) for field in fields(SampleParams)}
    base_fields["eye_world"] = base.target_world + distance * direction
    return SampleParamsV2(
        **base_fields, pitch_deg=pitch_deg, yaw_deg=yaw_deg, hair_params=hair,
        glasses_params=glasses, hat_params=hat, brow_params=brow, clothing_enabled=clothing,
        light_params=light, aug_params=aug,
    )
