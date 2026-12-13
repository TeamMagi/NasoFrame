"""Sentetik snapshot üzerinde M1 v1 eğitimi ve doğrulaması."""

from __future__ import annotations

import argparse
import json
import math
import os
import random
import tempfile
import time
from contextlib import nullcontext
from pathlib import Path

import numpy as np
import torch
from torch.utils.data import DataLoader

from ml.train.m1_v1_core import (
    M1UNet,
    m1_v1_accumulate,
    m1_v1_finalize,
    m1_v1_loss,
)
from ml.train.synth_dataset import SynthM1Dataset, load_synth_snapshot
from ml.train.tracking import log_model_run


def _seed_worker(worker_id: int) -> None:
    seed = torch.initial_seed() % (2**32)
    np.random.seed(seed)
    random.seed(seed)


def _save_checkpoint(checkpoint: dict, out: Path) -> None:
    """Aynı dosya sisteminde tamamlanan checkpoint'i atomik olarak yayınla."""
    out.parent.mkdir(parents=True, exist_ok=True)
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(dir=out.parent, prefix=f".{out.name}.", delete=False) as stream:
            temporary = Path(stream.name)
            torch.save(checkpoint, stream)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, out)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def _capture_rng_state(train_generator: torch.Generator, val_generator: torch.Generator) -> dict:
    """Keep RNG state compatible with torch.load(weights_only=True)."""
    numpy_state = np.random.get_state()
    return {
        "torch": torch.get_rng_state(),
        "cuda": torch.cuda.get_rng_state_all() if torch.cuda.is_available() else [],
        "numpy": (numpy_state[0], numpy_state[1].tolist(), *numpy_state[2:]),
        "python": random.getstate(),
        "train_generator": train_generator.get_state(),
        "val_generator": val_generator.get_state(),
    }


def _restore_rng_state(state: dict, train_generator: torch.Generator,
                       val_generator: torch.Generator) -> None:
    """Restore after model initialization and before creating loader iterators."""
    torch.set_rng_state(state["torch"])
    if state["cuda"] and torch.cuda.is_available():
        for index, cuda_state in enumerate(state["cuda"][:torch.cuda.device_count()]):
            torch.cuda.set_rng_state(cuda_state, index)
    numpy_state = state["numpy"]
    np.random.set_state((numpy_state[0], np.asarray(numpy_state[1], dtype=np.uint32), *numpy_state[2:]))
    random.setstate(state["python"])
    train_generator.set_state(state["train_generator"])
    val_generator.set_state(state["val_generator"])


@torch.no_grad()
def evaluate_m1_v1(
    model: M1UNet,
    loader: DataLoader,
    *,
    device: str | torch.device = "cpu",
    size: int = 256,
    nose_region_id: int | None = None,
) -> dict[str, float]:
    """FP32 doğrulama: açı/UV/IoU metriklerini tüm piksellerde biriktir."""
    model.eval()
    state = None
    loss_sum, count = 0.0, 0
    for batch in loader:
        batch = {key: value.to(device) for key, value in batch.items()}
        pred = model(batch["rgb"])
        loss, _ = m1_v1_loss(pred, batch, nose_region_id)
        batch_size = batch["rgb"].shape[0]
        loss_sum += loss.item() * batch_size
        count += batch_size
        state = m1_v1_accumulate(pred, batch, size, state)
    if not count:
        raise ValueError("Doğrulama kümesi boş olamaz")
    return {**m1_v1_finalize(state), "loss": loss_sum / count}


def train_m1_v1(
    snapshot: Path,
    out: Path,
    *,
    epochs=20,
    batch_size=16,
    size=256,
    lr=1e-3,
    seed=0,
    device="cuda",
    base=32,
    num_workers=0,
    tracking_uri=None,
    resume=False,
) -> dict:
    """En iyi doğrulama checkpoint'ini, metrikleri ve epoch geçmişini döndür."""
    started = time.perf_counter()
    if epochs < 1 or batch_size < 1 or base < 1 or size < 16:
        raise ValueError("epochs, batch_size ve base pozitif; size en az 16 olmalı")
    if num_workers < 0 or not math.isfinite(lr) or lr <= 0:
        raise ValueError("num_workers negatif olamaz; lr sonlu ve pozitif olmalı")
    if not 0 <= seed < 2**32:
        raise ValueError("seed, [0, 2**32) aralığında olmalı")
    target = torch.device(device)
    if target.type not in {"cpu", "cuda"}:
        raise ValueError("Yalnız cpu veya cuda aygıtı desteklenir")
    if target.type == "cuda" and not torch.cuda.is_available():
        raise RuntimeError("CUDA istendi ancak CUDA kullanılamıyor; CPU için --device cpu kullanın")
    use_amp = target.type == "cuda"
    out = Path(out)
    state_path = Path(f"{out}.state.pt")

    manifest, samples = load_synth_snapshot(Path(snapshot))
    version = manifest.get("version")
    if not isinstance(version, str) or not version:
        raise ValueError("Snapshot manifest.version boş olmayan bir metin olmalı")
    training_args = {
        "snapshot": str(Path(snapshot).resolve()), "out": str(out.resolve()),
        "epochs": epochs, "batch_size": batch_size, "size": size, "lr": lr,
        "seed": seed, "base": base, "dataset_version": version,
        "tracking_uri": tracking_uri, "device": str(target), "num_workers": num_workers,
    }
    saved_state = None
    if resume and state_path.exists():
        saved_state = torch.load(state_path, map_location="cpu", weights_only=True)
        for name, value in training_args.items():
            if name not in {"device", "num_workers"} and saved_state["args"].get(name) != value:
                raise ValueError(
                    f"Devam etme argümanı uyuşmuyor: {name} "
                    f"(kayıtlı={saved_state['args'].get(name)!r}, istenen={value!r})"
                )
        if saved_state["epoch"] >= epochs:
            print(f"Eğitim zaten tamamlandı ({saved_state['epoch']}/{epochs} epoch).", flush=True)
            return {"metrics": saved_state["best_metrics"], "checkpoint": str(out),
                    "epoch": saved_state["best_epoch"], "history": saved_state["history"],
                    "duration_seconds": time.perf_counter() - started}

    random.seed(seed)
    np.random.seed(seed)
    torch.manual_seed(seed)
    if use_amp:
        torch.cuda.manual_seed_all(seed)
        torch.backends.cudnn.benchmark = False
        torch.backends.cudnn.deterministic = True
    model_meta: dict = {}
    raw_model = manifest.get("model")
    if isinstance(raw_model, dict):
        vertex_count = raw_model.get("vertex_count")
        if type(vertex_count) is int and vertex_count > 0:
            model_meta["vertex_count"] = vertex_count
        template_hash = raw_model.get("template_hash")
        if isinstance(template_hash, str) and template_hash:
            model_meta["template_hash"] = template_hash
    regions = manifest.get("model", {}).get("regions", [])
    if not isinstance(regions, list) or not all(isinstance(name, str) for name in regions):
        raise ValueError("Snapshot model.regions bölge adlarının listesi olmalı")
    nose_region_id = regions.index("nose") + 1 if "nose" in regions else None
    train_data = SynthM1Dataset([s for s in samples if s.split == "train"], size, True, seed)
    val_data = SynthM1Dataset([s for s in samples if s.split == "validation"], size, False, seed)
    if not len(train_data) or not len(val_data):
        raise ValueError("Snapshot boş olmayan train ve validation kümeleri içermeli")
    train_generator = torch.Generator().manual_seed(seed)
    val_generator = torch.Generator().manual_seed(seed)
    train_loader = DataLoader(
        train_data, batch_size=batch_size, shuffle=True, num_workers=num_workers,
        generator=train_generator, worker_init_fn=_seed_worker,
        pin_memory=use_amp,
    )
    val_loader = DataLoader(
        val_data, batch_size=batch_size, shuffle=False, num_workers=num_workers,
        generator=val_generator, worker_init_fn=_seed_worker,
        pin_memory=use_amp,
    )
    model = M1UNet(base=base).to(target)
    optimizer = torch.optim.AdamW(model.parameters(), lr=lr, weight_decay=1e-4)
    scheduler = torch.optim.lr_scheduler.CosineAnnealingLR(optimizer, T_max=epochs)
    scaler = torch.amp.GradScaler("cuda") if use_amp else None
    best_metrics, best_epoch, history = None, 0, []
    completed_epoch = 0
    if saved_state is not None:
        model.load_state_dict(saved_state["model_state_dict"])
        optimizer.load_state_dict(saved_state["optimizer_state_dict"])
        scheduler.load_state_dict(saved_state["scheduler_state_dict"])
        if scaler is not None and saved_state["scaler_state_dict"] is not None:
            scaler.load_state_dict(saved_state["scaler_state_dict"])
        best_metrics, best_epoch = saved_state["best_metrics"], saved_state["best_epoch"]
        history, completed_epoch = saved_state["history"], saved_state["epoch"]
        _restore_rng_state(saved_state["rng_state"], train_generator, val_generator)

    for epoch in range(completed_epoch + 1, epochs + 1):
        train_data.set_epoch(epoch - 1)
        val_data.set_epoch(epoch - 1)
        model.train()
        loss_sum = 0.0
        for batch in train_loader:
            batch = {key: value.to(target, non_blocking=use_amp) for key, value in batch.items()}
            optimizer.zero_grad(set_to_none=True)
            with torch.autocast("cuda", dtype=torch.float16) if use_amp else nullcontext():
                loss, _ = m1_v1_loss(model(batch["rgb"]), batch, nose_region_id)
            if not torch.isfinite(loss).item():
                raise RuntimeError(f"Epoch {epoch}: eğitim kaybı sonlu değil")
            if scaler is not None:
                scaler.scale(loss).backward()
                scaler.unscale_(optimizer)
                torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
                scaler.step(optimizer)
                scaler.update()
            else:
                loss.backward()
                torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
                optimizer.step()
            loss_sum += loss.item() * batch["rgb"].shape[0]
        metrics = evaluate_m1_v1(model, val_loader, device=target, size=size, nose_region_id=nose_region_id)
        if not all(math.isfinite(value) for value in metrics.values()):
            raise RuntimeError(f"Epoch {epoch}: doğrulama metrikleri sonlu değil")
        train_loss = loss_sum / len(train_data)
        history.append({"epoch": epoch, "train_loss": train_loss, "metrics": metrics})
        if best_metrics is None or metrics["normal_angle_mean_deg"] < best_metrics["normal_angle_mean_deg"]:
            _save_checkpoint({
                "schema_version": 2,
                "arch": "m1_unet_v1",
                "config": {"base": int(base), "size": int(size)},
                "state_dict": model.state_dict(),
                "dataset_version": version,
                "seed": int(seed),
                "epoch": int(epoch),
                "metrics": metrics,
                "nose_region_id": nose_region_id,
                "model": model_meta,
            }, out)
            best_metrics, best_epoch = metrics, epoch
        scheduler.step()
        _save_checkpoint({
            "epoch": epoch,
            "model_state_dict": model.state_dict(),
            "optimizer_state_dict": optimizer.state_dict(),
            "scheduler_state_dict": scheduler.state_dict(),
            "scaler_state_dict": scaler.state_dict() if scaler is not None else None,
            "best_metrics": best_metrics, "best_epoch": best_epoch,
            "args": training_args, "history": history,
            "rng_state": _capture_rng_state(train_generator, val_generator),
        }, state_path)
        print(f"Epoch {epoch}/{epochs}: eğitim kaybı={train_loss:.6f}, "
              f"doğrulama kaybı={metrics['loss']:.6f}, "
              f"ortalama normal açısı={metrics['normal_angle_mean_deg']:.4f}°", flush=True)

    result = {"metrics": best_metrics, "checkpoint": str(out), "epoch": best_epoch, "history": history}
    if tracking_uri is not None:
        result["run_id"] = log_model_run(
            tracking_uri, "m1_v1",
            params={"arch": "m1_unet_v1", "dataset_version": version, "epochs": epochs,
                    "batch_size": batch_size, "size": size, "lr": lr, "seed": seed,
                    "device": str(target), "base": base, "num_workers": num_workers,
                    "best_epoch": best_epoch, "nose_region_id": nose_region_id},
            metrics=best_metrics,
            json_artifacts={"metrics.json": best_metrics, "manifest.json": manifest},
        )
    result["duration_seconds"] = time.perf_counter() - started
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--snapshot", type=Path, required=True, help="Sentetik snapshot dizini")
    parser.add_argument("--out", type=Path, required=True, help="En iyi checkpoint'in yolu")
    parser.add_argument("--epochs", type=int, default=20)
    parser.add_argument("--batch-size", type=int, default=16)
    parser.add_argument("--size", type=int, default=256)
    parser.add_argument("--lr", type=float, default=1e-3)
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--device", default="cuda", help="cuda veya cpu")
    parser.add_argument("--base", type=int, default=32)
    parser.add_argument("--num-workers", type=int, default=0)
    parser.add_argument("--tracking-uri", default=None)
    parser.add_argument("--resume", action="store_true", help="<out>.state.pt varsa son tamamlanan epoch'tan devam et")
    args = parser.parse_args(argv)
    try:
        result = train_m1_v1(**vars(args))
    except (ValueError, RuntimeError, OSError) as exc:
        parser.exit(1, f"Eğitim hatası: {exc}\n")
    print(json.dumps({key: value for key, value in result.items() if key != "history"},
                     ensure_ascii=False, allow_nan=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
