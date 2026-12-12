"""Deterministic, per-sample parameter sampling for synthetic faces."""

from dataclasses import dataclass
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
