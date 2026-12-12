"""Sentetik snapshot üzerinde M6 açı/kalite doğrulayıcısını eğit."""

from __future__ import annotations

import argparse
import json
import math
import os
import random
import tempfile
from contextlib import contextmanager
from pathlib import Path

import numpy as np
import torch
from torch.nn import functional as F
from torch.utils.data import DataLoader

from ml.train.m6_core import (
    POSE_CLASSES,
    QUALITY_CLASSES,
    M6Net,
    derive_m6_labels,
    m6_loss,
    m6_metrics,
)
from ml.train.synth_dataset import SynthM6Dataset, load_synth_snapshot
from ml.train.tracking import log_model_run


def _sample_value(sample, keys, default):
    for source in (sample.camera, sample.params):
        for key in keys:
            if source.get(key) is not None:
                return source[key]
    return default


def _label_fn(sample, aug_meta):
    """Dataset artırma anahtarlarını çekirdeğin ölçüm anahtarlarına dönüştür.

    ISP bulanıklığı snapshot'ta bulunmayabilir; bilinmeyen değer sıfırdır.
    Sözleşme gereği toplam sigma, kayıtlı sigma ile artırma sigmasının toplamıdır.
    Eye/target yoksa dünya→kamera dönüşümünden bakış geometrisi türetilir.
    sampling.py ile aynı işarette
    negatif pitch kameranın aşağıda olduğunu belirtir; basal önceliklidir.
    """
    base_blur = float(_sample_value(
        sample, ("blur_sigma_px", "blur_sigma_px_total", "blur_sigma"), 0.0
    ))
    base_exposure = float(_sample_value(sample, ("exposure_gain",), 1.0))
    eye = _sample_value(sample, ("eye_world",), getattr(sample, "eye_world", None))
    target = _sample_value(sample, ("target_world",), getattr(sample, "target_world", None))
    if eye is None or target is None:
        rotation = sample.camera.get("rotation")
        translation = sample.camera.get("translation")
        if rotation is not None and translation is not None:
            rotation = np.asarray(rotation, dtype=np.float64)
            translation = np.asarray(translation, dtype=np.float64)
            if (rotation.shape != (3, 3) or translation.shape != (3,)
                    or not np.isfinite(rotation).all() or not np.isfinite(translation).all()):
                raise ValueError("camera rotation/translation must be finite with shapes (3, 3)/(3,)")
            eye = -rotation.T @ translation
            forward = rotation.T @ np.array([0.0, 0.0, 1.0])
            # OpenCV +Z kameradan hedefe bakar; çekirdek eye - target kullanır.
            sample = {"camera": sample.camera, "params": sample.params,
                      "eye_world": eye, "target_world": eye + forward}
    return derive_m6_labels(sample, {
        **aug_meta,
        "blur_sigma_px_total": base_blur + float(aug_meta.get("blur_sigma", 0.0)),
        "exposure_gain": base_exposure * float(aug_meta.get("exposure_factor", 1.0)),
    })


@contextmanager
def _deterministic(seed):
    enabled = torch.are_deterministic_algorithms_enabled()
    warn_only = torch.is_deterministic_algorithms_warn_only_enabled()
    benchmark = torch.backends.cudnn.benchmark
    cudnn_deterministic = torch.backends.cudnn.deterministic
    workspace = os.environ.get("CUBLAS_WORKSPACE_CONFIG")
    try:
        os.environ["CUBLAS_WORKSPACE_CONFIG"] = ":4096:8"
        random.seed(seed)
        np.random.seed(seed)
        torch.manual_seed(seed)
        torch.cuda.manual_seed_all(seed)
        torch.use_deterministic_algorithms(True)
        torch.backends.cudnn.benchmark = False
        torch.backends.cudnn.deterministic = True
        yield
    finally:
        torch.use_deterministic_algorithms(enabled, warn_only=warn_only)
        torch.backends.cudnn.benchmark = benchmark
        torch.backends.cudnn.deterministic = cudnn_deterministic
        if workspace is None:
            os.environ.pop("CUBLAS_WORKSPACE_CONFIG", None)
        else:
            os.environ["CUBLAS_WORKSPACE_CONFIG"] = workspace


def _class_counts(dataset):
    counts = {"pose": dict.fromkeys(POSE_CLASSES, 0),
              "quality": dict.fromkeys(QUALITY_CLASSES, 0)}
    # Aynı epoch/index aynı artırmayı üretir; bu geçiş shuffle RNG'sini tüketmez.
    for index in range(len(dataset)):
        item = dataset[index]
        counts["pose"][POSE_CLASSES[int(item["pose"])]] += 1
        counts["quality"][QUALITY_CLASSES[int(item["quality"])]] += 1
    return counts


def _class_weights(counts, device):
    values = torch.tensor(list(counts.values()), dtype=torch.float32, device=device)
    present = values > 0
    weights = torch.zeros_like(values)
    # Eksik sınıflara sıfır; mevcut sınıflara normalize ters frekans.
    weights[present] = values.sum() / (present.sum() * values[present])
    return weights


@torch.inference_mode()
def _evaluate(model, loader, device):
    model.eval()
    pose_pred, pose_true, quality_pred, quality_true = [], [], [], []
    for batch in loader:
        pose, quality = model(batch["rgb"].to(device))
        pose_pred.append(pose.argmax(1).cpu())
        quality_pred.append(quality.argmax(1).cpu())
        pose_true.append(batch["pose"])
        quality_true.append(batch["quality"])
    return m6_metrics(torch.cat(pose_pred), torch.cat(pose_true),
                      torch.cat(quality_pred), torch.cat(quality_true))


def _save_checkpoint(out, checkpoint):
    out.parent.mkdir(parents=True, exist_ok=True)
    temporary = None
    try:
        # Aynı dosya sistemi üzerinde kapalı geçici dosya: Windows'ta da atomik.
        with tempfile.NamedTemporaryFile(dir=out.parent, prefix=out.name + ".",
                                         suffix=".tmp", delete=False) as stream:
            temporary = Path(stream.name)
            torch.save(checkpoint, stream)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, out)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def train_m6(
    snapshot: Path, out: Path, *, epochs=30, batch_size=64, size=128,
    lr=2e-3, seed=0, device="cuda", num_workers=0, class_balance=True,
    tracking_uri=None,
) -> dict:
    """En yüksek doğrulama macro-F1 toplamına sahip checkpoint'i kaydet.

    class_counts, en iyi epoch'un artırılmış eğitim etiketlerini sayar. Ağırlıklar
    her epoch bu sayılardan yeniden hesaplanır. Doğrulama, epoch'tan bağımsız
    sabit tohumlu %50 kalite bozulması içerir; yatay aynalama uygulanmaz.
    """
    if min(epochs, batch_size, size) < 1 or num_workers < 0 or seed < 0:
        raise ValueError("Epoch, batch ve boyut pozitif; işçi sayısı ve tohum negatif olmamalı.")
    if not math.isfinite(lr) or lr <= 0:
        raise ValueError("Öğrenme hızı sonlu ve pozitif olmalı.")
    target = torch.device(device)
    if target.type not in ("cpu", "cuda"):
        raise ValueError("Aygıt cpu veya cuda olmalı.")
    if target.type == "cuda" and not torch.cuda.is_available():
        raise RuntimeError("CUDA kullanılamıyor; CPU için --device cpu seçin.")

    manifest, samples = load_synth_snapshot(Path(snapshot))
    dataset_version = manifest.get("version")
    if not isinstance(dataset_version, str) or not dataset_version:
        raise ValueError("Snapshot manifestinde version gerekli.")
    model_meta: dict = {}
    raw_model = manifest.get("model")
    if isinstance(raw_model, dict):
        vertex_count = raw_model.get("vertex_count")
        if type(vertex_count) is int and vertex_count > 0:
            model_meta["vertex_count"] = vertex_count
        template_hash = raw_model.get("template_hash")
        if isinstance(template_hash, str) and template_hash:
            model_meta["template_hash"] = template_hash
    train_samples = [sample for sample in samples if sample.split == "train"]
    val_samples = [sample for sample in samples if sample.split == "validation"]
    if not train_samples or not val_samples:
        raise ValueError("Snapshot boş olmayan train ve validation bölümleri içermeli.")

    out = Path(out)
    with _deterministic(seed):
        train = SynthM6Dataset(train_samples, size=size, seed=seed, label_fn=_label_fn)
        validation = SynthM6Dataset(val_samples, size=size, train=False,
                                    seed=seed, label_fn=_label_fn)
        train_loader = DataLoader(
            train, batch_size=batch_size, shuffle=True, num_workers=num_workers,
            generator=torch.Generator().manual_seed(seed),
        )
        val_loader = DataLoader(
            validation, batch_size=batch_size, num_workers=num_workers,
            generator=torch.Generator().manual_seed(seed),
        )
        model = M6Net().to(target)
        optimizer = torch.optim.AdamW(model.parameters(), lr=lr, weight_decay=1e-4)
        best_score = -math.inf
        history = []
        for epoch in range(1, epochs + 1):
            train.set_epoch(epoch - 1)
            counts = _class_counts(train)
            print(f"Epoch {epoch}/{epochs} eğitim sınıf sayıları: "
                  + json.dumps(counts, ensure_ascii=False))
            weights = ([_class_weights(counts[key], target) for key in ("pose", "quality")]
                       if class_balance else None)
            model.train()
            loss_total = 0.0
            for batch in train_loader:
                rgb = batch["rgb"].to(target)
                pose_t, quality_t = batch["pose"].to(target), batch["quality"].to(target)
                optimizer.zero_grad(set_to_none=True)
                pose, quality = model(rgb)
                if weights is None:
                    loss = m6_loss(pose, quality, pose_t, quality_t)
                else:
                    loss = F.cross_entropy(pose, pose_t, weight=weights[0], label_smoothing=0.05)
                    loss = loss + F.cross_entropy(
                        quality, quality_t, weight=weights[1], label_smoothing=0.05
                    )
                if not torch.isfinite(loss):
                    raise RuntimeError("Eğitim kaybı sonlu değil.")
                loss.backward()
                torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
                optimizer.step()
                loss_total += float(loss.detach()) * rgb.shape[0]
            metrics = _evaluate(model, val_loader, target)
            score = metrics["pose_macro_f1"] + metrics["quality_macro_f1"]
            history.append({"epoch": epoch, "train_loss": loss_total / len(train),
                            "metrics": metrics, "class_counts": counts})
            print(f"Epoch {epoch}/{epochs}: kayıp={history[-1]['train_loss']:.6f}, "
                  f"pose_accuracy={metrics['pose_accuracy']:.6f}, "
                  f"pose_macro_f1={metrics['pose_macro_f1']:.6f}, "
                  f"quality_macro_f1={metrics['quality_macro_f1']:.6f}, "
                  f"doğrulama F1 toplamı={score:.6f}")
            if score > best_score:
                best_score = score
                best_epoch, best_metrics, best_counts = epoch, metrics, counts
                _save_checkpoint(out, {
                    "schema_version": 1,
                    "arch": M6Net.arch,
                    "config": {"size": int(size)},
                    "state_dict": {key: value.detach().cpu().clone()
                                   for key, value in model.state_dict().items()},
                    "dataset_version": dataset_version,
                    "seed": int(seed),
                    "epoch": int(epoch),
                    "metrics": metrics,
                    "pose_classes": list(POSE_CLASSES),
                    "quality_classes": list(QUALITY_CLASSES),
                    "class_counts": counts,
                    "model": model_meta,
                })

    summary = {
        "checkpoint": str(out), "dataset_version": dataset_version, "seed": int(seed),
        "epoch": best_epoch, "metrics": best_metrics, "class_counts": best_counts,
        "train_count": len(train), "validation_count": len(validation),
        "class_balance": bool(class_balance), "history": history,
    }
    if tracking_uri is not None:
        summary["run_id"] = log_model_run(
            tracking_uri, "nasoframe-m6",
            {"arch": M6Net.arch, "dataset_version": dataset_version, "seed": seed,
             "epochs": epochs, "batch_size": batch_size, "size": size, "lr": lr,
             "device": str(target), "class_balance": class_balance, "best_epoch": best_epoch},
            {key: value for key, value in best_metrics.items() if isinstance(value, (int, float))},
            {"metrics.json": {**best_metrics, "class_counts": best_counts},
             "manifest.json": manifest},
        )
    return summary


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--snapshot", type=Path, required=True, help="Sentetik snapshot dizini")
    parser.add_argument("--out", type=Path, required=True, help="Checkpoint dosyası")
    parser.add_argument("--epochs", type=int, default=30, help="Epoch sayısı")
    parser.add_argument("--batch-size", type=int, default=64, help="Batch boyutu")
    parser.add_argument("--size", type=int, default=128, help="Kare giriş boyutu")
    parser.add_argument("--lr", type=float, default=2e-3, help="Öğrenme hızı")
    parser.add_argument("--seed", type=int, default=0, help="Rastgelelik tohumu")
    parser.add_argument("--device", default="cuda", help="Eğitim aygıtı: cuda veya cpu")
    parser.add_argument("--num-workers", type=int, default=0, help="Veri yükleme işçi sayısı")
    parser.add_argument("--class-balance", action=argparse.BooleanOptionalAction,
                        default=True, help="Ters sınıf frekansı ağırlıklarını kullan")
    parser.add_argument("--tracking-uri", help="İsteğe bağlı MLflow adresi")
    args = parser.parse_args(argv)
    try:
        summary = train_m6(**vars(args))
    except (ValueError, RuntimeError, OSError) as exc:
        parser.exit(1, f"Eğitim hatası: {exc}\n")
    print(json.dumps(summary, ensure_ascii=False, allow_nan=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
