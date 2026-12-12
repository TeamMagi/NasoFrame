# ml

Çevrimdışı Python tarafı (müşteriye gitmez): sentetik veri, eğitim, değerlendirme, ONNX export.
Sahibi: Görkem (GOR).

| Klasör | İçerik |
|---|---|
| `synth/` | Sentetik veri üretim hattı |
| [`train/`](train/README.md) | Yerel fotoğraf envanteri ve M1 eğitim provası |
| `eval/` | Referans set değerlendirmesi, regresyon raporları |
| [`volunteers/`](volunteers/README.md) | Gönüllü pilotu için çevrimdışı örnek envanteri |
| `export/` | ONNX dönüşümü, kuantizasyon, parite testleri |

Gerçek yüz verisi bu repoya, dış LLM'lere veya SaaS araçlarına konmaz (plan §7).

## Ortam kurulumu

```bash
python -m venv --system-site-packages data/gor3/venv
data/gor3/venv/Scripts/python.exe -m pip install -r ml/requirements.txt
data/gor3/venv/Scripts/python.exe -m pytest ml -q
```

- PyTorch 2.12.0.dev (CUDA 12.8) sistemde kuruludur; `requirements.txt` içine yazılmaz — CUDA'ya uygun tekerleği pytorch.org dizininden kurun.
- Sanal ortam Git dışında tutulur (`data/`).
