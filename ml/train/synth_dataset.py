from __future__ import annotations

import hashlib
import json
import math
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import torch
from PIL import Image, ImageFilter
from torch.utils.data import Dataset


@dataclass(frozen=True)
class SnapshotSample:
    sample_id: str
    split: str
    rgb_path: Path
    labels_path: Path
    camera: dict
    params: dict
    landmarks_2d: dict


def _path(root, name):
    path = (root / name).resolve()
    if not path.is_relative_to(root):
        raise ValueError(f"Snapshot dışı yol: {name}")
    return path


def _check_hash(path, expected):
    try:
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
    except OSError as exc:
        raise ValueError(f"Dosya okunamadı: {path}") from exc
    if digest != expected:
        raise ValueError(f"SHA256 uyuşmazlığı: {path}")


def load_synth_snapshot(snapshot: Path, verify_hashes: bool = True) -> tuple[dict, list[SnapshotSample]]:
    root = Path(snapshot).resolve()
    with (root / "manifest.json").open(encoding="utf-8") as f:
        manifest = json.load(f)
    if verify_hashes:
        for entry in manifest["files"]:
            _check_hash(_path(root, entry["path"]), entry["sha256"])
    samples = []
    with (root / "samples.jsonl").open(encoding="utf-8") as f:
        for line in f:
            if not line.strip():
                continue
            row = json.loads(line)
            if row.get("source") != "synthetic" or row.get("consent_ref", object()) is not None:
                raise ValueError("Yalnızca onam referansı olmayan sentetik örnekler kabul edilir")
            rgb = _path(root, row["paths"]["rgb"])
            labels = _path(root, row["paths"]["labels"])
            if verify_hashes:
                _check_hash(rgb, row["sha256"]["rgb"])
                _check_hash(labels, row["sha256"]["labels"])
            samples.append(SnapshotSample(row["sample_id"], row["split"], rgb, labels,
                                          row["camera"], row["params"], row["landmarks_2d"]))
    return manifest, samples


def compute_face_crop(landmarks_2d, mask, h, w, margin=0.25, *, policy="landmark_first"):
    if policy not in ("landmark_first", "mask_first"):
        raise ValueError(f"Geçersiz kırpma politikası: {policy}")
    points = [(float(p[0]), float(p[1])) for p in landmarks_2d.values()
              if len(p) >= 3 and bool(p[2]) and np.isfinite(p[0]) and np.isfinite(p[1])]
    ys, xs = np.nonzero(mask)
    landmark_box = None
    if points:
        px, py = np.asarray(points).T
        landmark_box = (px.min(), px.max(), py.min(), py.max())
    mask_box = (xs.min(), xs.max() + 1, ys.min(), ys.max() + 1) if len(xs) else None
    order = (mask_box, landmark_box) if policy == "mask_first" else (landmark_box, mask_box)
    left, right, top, bottom = next((box for box in order if box is not None), (0, w, 0, h))
    side = max(1, math.ceil(max(right - left, bottom - top) * (1 + 2 * margin)))
    x0 = math.floor((left + right - side) / 2)
    y0 = math.floor((top + bottom - side) / 2)
    return x0, y0, x0 + side, y0 + side


def _crop(array, box):
    x0, y0, x1, y1 = map(int, box)
    h, w = array.shape[:2]
    # Clipped indices implement edge padding even for a box entirely outside the image.
    return array[np.clip(np.arange(y0, y1), 0, h - 1)[:, None],
                 np.clip(np.arange(x0, x1), 0, w - 1)[None, :]]


def _resize(array, size, method):
    if array.ndim == 3:
        return np.stack([_resize(array[..., i], size, method) for i in range(array.shape[2])], axis=-1)
    image = Image.fromarray(array.astype(np.float32), mode="F")
    return np.asarray(image.resize((size, size), method), dtype=np.float32)


def crop_and_resize(rgb_u8, labels, crop_box, size):
    bilinear, nearest = Image.Resampling.BILINEAR, Image.Resampling.NEAREST
    rgb = _resize(_crop(rgb_u8, crop_box), size, bilinear) / 255.0
    mask = (_resize(_crop(labels["mask"], crop_box), size, nearest) > 0).astype(np.uint8)
    normal = _resize(_crop(labels["cam_normal"], crop_box), size, bilinear)
    lengths = np.linalg.norm(normal, axis=-1, keepdims=True)
    normal = np.divide(normal, lengths, out=np.zeros_like(normal), where=lengths > 1e-12)
    normal[mask == 0] = 0
    uv = _resize(_crop(labels["uv"], crop_box), size, bilinear)
    region = _resize(_crop(labels["region_seg"], crop_box), size, nearest).astype(np.uint8)
    return {"rgb": rgb.astype(np.float32), "cam_normal": normal, "uv": uv,
            "mask": mask, "region_seg": region}


class _SynthDataset(Dataset):
    def __init__(self, samples, size, train, seed):
        self.samples, self.size, self.train, self.seed = samples, size, train, seed
        self.epoch = 0

    def __len__(self):
        return len(self.samples)

    def set_epoch(self, e):
        self.epoch = int(e)

    def _norm_index(self, index):
        return index % len(self.samples) if index < 0 and self.samples else index

    def _rng(self, index):
        return np.random.default_rng(
            np.random.SeedSequence([self.seed, self.epoch, self._norm_index(index)])
        )

    def _load(self, index):
        sample = self.samples[index]
        with Image.open(sample.rgb_path) as image:
            rgb = np.asarray(image.convert("RGB"))
        with np.load(sample.labels_path, allow_pickle=False) as data:
            labels = {key: data[key] for key in ("cam_normal", "uv", "mask", "region_seg")}
        h, w = rgb.shape[:2]
        box = compute_face_crop(sample.landmarks_2d, labels["mask"], h, w, policy="mask_first")
        return sample, crop_and_resize(rgb, labels, box, self.size)


def _tensor_image(array):
    return torch.from_numpy(np.ascontiguousarray(array.transpose(2, 0, 1))).float()


class SynthM1Dataset(_SynthDataset):
    def __init__(self, samples, size=256, train=True, seed=0):
        super().__init__(samples, size, train, seed)

    def __getitem__(self, index):
        _, data = self._load(index)
        rgb = data["rgb"]
        if self.train:
            rng = self._rng(index)
            contrast, brightness = rng.uniform(0.9, 1.1, 2)
            rgb = np.clip((rgb - 0.5) * contrast + 0.5, 0, 1)
            rgb = np.clip(rgb * brightness, 0, 1)
        return {"rgb": _tensor_image(rgb), "normal": _tensor_image(data["cam_normal"]),
                "uv": _tensor_image(data["uv"]),
                "mask": torch.from_numpy(data["mask"][None].astype(np.float32)),
                "region": torch.from_numpy(data["region_seg"].astype(np.int64))}


class SynthM6Dataset(_SynthDataset):
    def __init__(self, samples, size=128, train=True, seed=0, label_fn=None,
                 quality_augmentation=True):
        super().__init__(samples, size, train, seed)
        if label_fn is None:
            raise ValueError("label_fn gerekli")
        self.label_fn = label_fn
        self.quality_augmentation = quality_augmentation

    def _load(self, index):
        # Pose and silhouette need the whole face mask. Visible nose/eye landmarks
        # can cover just one pixel or a small surface patch, especially in profile
        # views. Both M1 and M6 use policy="mask_first" (M1 via _SynthDataset).
        sample = self.samples[index]
        with Image.open(sample.rgb_path) as image:
            rgb = np.asarray(image.convert("RGB"))
        with np.load(sample.labels_path, allow_pickle=False) as data:
            mask = data["mask"]
        h, w = rgb.shape[:2]
        box = compute_face_crop(sample.landmarks_2d, mask, h, w, policy="mask_first")
        rgb = _resize(_crop(rgb, box), self.size, Image.Resampling.BILINEAR) / 255.0
        return sample, {"rgb": rgb}

    def __getitem__(self, index):
        sample, data = self._load(index)
        rgb = data["rgb"]
        meta = {"mirrored": False, "distortion": None, "blur_sigma": 0.0, "exposure_factor": 1.0}
        # Validation corruptions depend only on seed/index, never epoch or read
        # order. Use the same 50% mixture as training, without validation flips.
        rng = (self._rng(index) if self.train else
               np.random.default_rng(np.random.SeedSequence([self.seed, 0, self._norm_index(index)])))
        if self.quality_augmentation and rng.random() < 0.5:
            kind = rng.choice(["blur", "overexposed", "underexposed"])
            meta["distortion"] = str(kind)
            if kind == "blur":
                sigma = float(rng.uniform(1.8, 3.5))
                meta["blur_sigma"] = sigma
                image = Image.fromarray(np.uint8(np.clip(rgb * 255, 0, 255)))
                rgb = np.asarray(image.filter(ImageFilter.GaussianBlur(sigma)), dtype=np.float32) / 255
            else:
                factor = float(rng.uniform(*( (1.6, 2.2) if kind == "overexposed" else (0.25, 0.45) )))
                meta["exposure_factor"] = factor
                rgb = np.clip(rgb * factor, 0, 1)
        if self.train and rng.random() < 0.5:
            rgb = rgb[:, ::-1]
            meta["mirrored"] = True
        pose, quality = self.label_fn(sample, meta)
        return {"rgb": _tensor_image(rgb), "pose": torch.as_tensor(pose, dtype=torch.long),
                "quality": torch.as_tensor(quality, dtype=torch.long)}
