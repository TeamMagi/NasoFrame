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
