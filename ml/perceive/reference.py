"""Yalnız prosedürel görüntülerden MediaPipe piksel koordinatı referansları üretir."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

from convert import TASK_SHA256


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task", type=Path, required=True, help="MediaPipe task dosyası")
    parser.add_argument("--out", type=Path, required=True, help="Üretilecek çıktı dizini")
    args = parser.parse_args()
    try:
        if hashlib.sha256(args.task.read_bytes()).hexdigest() != TASK_SHA256:
            raise ValueError("Task dosyasının SHA-256 özeti beklenen değerle uyuşmuyor.")
        import mediapipe as mp
        import numpy as np
        from mediapipe.tasks import python as mp_python
        from mediapipe.tasks.python import vision
        from synthetic_faces import images

        parity = args.out / "parity"
        image_dir = parity / "images"
        image_dir.mkdir(parents=True, exist_ok=True)
        reference_path = parity / "reference.json"
        reference_path.unlink(missing_ok=True)
        options = vision.FaceLandmarkerOptions(
            base_options=mp_python.BaseOptions(model_asset_path=str(args.task)),
            running_mode=vision.RunningMode.IMAGE,
            num_faces=2,
        )
        records = []
        with vision.FaceLandmarker.create_from_options(options) as landmarker:
            for name, image in images():
                image.save(image_dir / f"{name}.png")
                result = landmarker.detect(mp.Image(
                    image_format=mp.ImageFormat.SRGB,
                    data=np.ascontiguousarray(np.asarray(image)),
                ))
                if name != "bos" and not result.face_landmarks:
                    raise RuntimeError(f"{name}: sentetik görüntüde yüz bulunamadı.")
                if name == "bos" and result.face_landmarks:
                    raise RuntimeError("bos: yüz içermeyen görüntüde beklenmedik yüz bulundu.")
                faces = []
                for points in result.face_landmarks:
                    if len(points) != 478:
                        raise RuntimeError(f"{name}: 478 yerine {len(points)} nokta bulundu.")
                    landmarks = [[p.x * image.width, p.y * image.height, p.z * image.width]
                                 for p in points]
                    if not all(math.isfinite(v) for point in landmarks for v in point):
                        raise RuntimeError(f"{name}: sonlu olmayan koordinat bulundu.")
                    faces.append({"landmarks": landmarks})
                records.append({"file": f"images/{name}.png", "width": image.width,
                                "height": image.height, "faces": faces})
                print(f"{name}: {len(faces)} yüz referansı üretildi.")
        reference_path.write_text(
            json.dumps({"schema": 1, "images": records}, ensure_ascii=False,
                       indent=2, allow_nan=False) + "\n", encoding="utf-8", newline="\n",
        )
    except Exception as exc:
        print(f"Hata: MediaPipe referansı üretilemedi: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
