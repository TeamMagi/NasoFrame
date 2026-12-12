# MediaPipe ONNX paketleri ve parite referansları

Python 3.11 ile, yalnız çevrimdışı hazırlık için kullanılır. Çizimler
prosedüreldir; gerçek yüz veya hasta verisi kullanılmaz. Üretilen modeller,
görüntüler ve referanslar repoya eklenmez; yerelde `data/perceive/` altında tutulur.

Task dosyası:
<https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task>

SHA-256: `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff`.
İki betik de bu özeti doğrular. Dosyayı `data/perceive/face_landmarker.task`
yoluna indirin. Aşağıdaki komutlar repo kökünden çalıştırılır (Linux/macOS):

```bash
python3.11 -m venv data/perceive/venv-convert
python3.11 -m venv data/perceive/venv-reference
data/perceive/venv-convert/bin/python -m pip install -r ml/perceive/requirements-convert.txt
data/perceive/venv-reference/bin/python -m pip install -r ml/perceive/requirements-reference.txt
data/perceive/venv-convert/bin/python ml/perceive/convert.py --task data/perceive/face_landmarker.task --out data/perceive
data/perceive/venv-reference/bin/python ml/perceive/reference.py --task data/perceive/face_landmarker.task --out data/perceive
```

Windows'ta `python3.11` yerine `py -3.11`, `bin/python` yerine
`Scripts/python.exe` kullanılır. NumPy sürümleri farklı olduğu için iki ayrı
venv gereklidir; ortamları birleştirmeyin.

Çıktı düzeni:

```text
packages/
  face_detector/1.0.0/{manifest.json,face_detector.onnx}
  face_landmarker/1.0.0/{manifest.json,face_landmarker.onnx}
parity/
  network/face_detector/{index.json,input.bin,regressors.bin,classificators.bin}
  network/face_landmarker/{index.json,input.bin,Identity.bin,Identity_1.bin,Identity_2.bin}
  images/{on,sag15,sol15,egik20,yatay,dikey,bos}.png
  reference.json
```

Paketler imzasızdır; imzayı tüketici üretir. Girdi NHWC/RGB'dir; ön işleme
`(piksel * pixel_scale - mean) / std` şeklindedir. Ağ referansları sabit
tohumlu girdilerle TFLite'tan alınır, little-endian f32 olarak yazılır ve
ONNX Runtime ile `|fark| <= 1e-3 * (1 + |referans|)` koşuluyla karşılaştırılır.
Görüntü referansları MediaPipe IMAGE modundan gelir; x ve z genişlikle,
y yükseklikle çarpılmış piksel koordinatlarıdır. Boş görüntüde yüz beklenmez;
diğer altı görüntünün her birinde 478 noktalı en az bir yüz zorunludur.

CI'daki `perception-parity` işi iki üreticiyi çalıştırıp Rust parite testine
`NASO_PERCEIVE_PARITY`, `NASO_REQUIRE_PARITY=1`, `NASO_REQUIRE_ORT=1` ve
`ORT_DYLIB_PATH` değişkenlerini geçirir. Dönüşüm ortamındaki ORT 1.20.1,
Rust testinin yüklediği yerel ORT 1.31.0 kitaplığından ayrıdır.
