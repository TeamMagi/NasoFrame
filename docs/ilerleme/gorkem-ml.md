# Görkem — ML, veri ve değerlendirme: ilerleme durumu

Son güncelleme: 2026-12-13 (100k sentetik veri ve M1 ölçümü). Kaynak görev listesi: [URUN_PLANI.md §11.3](../URUN_PLANI.md).

## Devir notu (buradan oku)

**Durum:** Faz 2C tamam. M1 v1 ve M6, gerçek FLAME 2023 Open geometrisiyle üretilen
4.000 karelik sentetik set üzerinde yeniden eğitildi. İki paket de FP32 + FP16,
sözleşme `manifest.json`'u (`schema_version: 1`) ve model kartıyla üretildi.
`pytest ml -q`: **395 geçti, 3 atlandı**; `ruff check ml` temiz.

**Sıradaki iş:** GOR-10 kapsamında M1 kapasitesini `base=48/64` ile 100k sette
denemek, 100k modelini yeni sürüm olarak ONNX paketi yapmak ve M6'yı gerçek
çekimde doğrulamak. Ayrıntı "Açık işler" bölümünde.

Ham çıktılar bu makinede, Git dışında:

| Ne | Yol |
|---|---|
| Ortak sentetik snapshot (4.000 kare; 3.200 eğitim / 800 doğrulama) | `data/synth-flame-v2/37901f809298c4ec4f99cf33e7c79f395b70fe832f2437bdb2433c2c369197ab` |
| Doğrulanmış pilot snapshot (25.000 kare, 20.000 eğitim / 5.000 doğrulama, 250’şer karelik 100 parça) | `data/synth-flame-v2/6ec4f5fe2c9f528ff1313a3a12d07f75a4dbd840278fb0a176e4cb8fd44e2384` |
| Doğrulanmış 100k snapshot (100.000 kare; 80.000 eğitim / 20.000 doğrulama) | `data/synth-flame-v2/c20bffece1356712b81e2e0da71691f3c2d86e2c77a0642a2bf77809faf819d1` |
| M1 v1 checkpoint | `data/m1/m1_v1_flame.pt` (`arch: m1_unet_v1`, `size: 256`, en iyi epoch 20) |
| M1 100k checkpoint | `data/m1/m1_v1_flame_100k.pt` (`base=32`, 256 px, 20 epoch) |
| M1 v1 paketi | `models/m1/0.1.0-flame/` (8 dosya; `m1.onnx`, `m1_fp16.onnx`, `manifest.json`, `metrics.json`, `MODEL_CARD.md`, …) |
| M6 checkpoint | `data/m6/m6_v2_flame.pt` (`arch: m6_net_v2`, `size: 128`, en iyi epoch 20) |
| M6 paketi | `models/m6/0.2.0-flame/` (8 dosya; `m6.onnx`, `m6_fp16.onnx`, `manifest.json`, `metrics.json`, `MODEL_CARD.md`, …) |
| Eski (sentetik fikstür) koşuları | `data/m1/m1_v1.pt`, `data/m6/m6_v1.pt`, `models/m6/0.1.0-a/` |

Yeniden üretmek için (Windows, depo kökü):

```powershell
# 1. FLAME 2023 Open (temiz oda indirme/dönüştürme) ve Poly Haven 16 CC0 HDRI
powershell -ExecutionPolicy Bypass -File ml/facemodel/download_flame_open.ps1
powershell -ExecutionPolicy Bypass -File ml/synth/download_hdri_cc0.ps1

# 2. 4.000 karelik FLAME v2 snapshot (37901f80…197ab)
$hdrs = Get-ChildItem data/hdri/*.hdr | Sort-Object Name | ForEach-Object FullName
data/gor3/venv/Scripts/python.exe -m ml.synth.pipeline --nfm models/flame/flame2023_open.nfm --topology docs/contracts/topology/flame2023_open.topology.json --store data/synth-flame-v2 --synth-version 2 --samples 4000 --seed 1 --shard-size 250 --workers 12 --hdr @hdrs --verify

# 3. Test, lint, eğitim ve ONNX dışa aktarma
data/gor3/venv/Scripts/python.exe -m pytest ml -q
data/gor3/venv/Scripts/python.exe -m ruff check ml
data/gor3/venv/Scripts/python.exe -m ml.train.m1_v1 --snapshot data/synth-flame-v2/37901f809298c4ec4f99cf33e7c79f395b70fe832f2437bdb2433c2c369197ab --out data/m1/m1_v1_flame.pt --epochs 20 --size 256 --device cuda
data/gor3/venv/Scripts/python.exe -m ml.export.m1_v1 --checkpoint data/m1/m1_v1_flame.pt --snapshot data/synth-flame-v2/37901f809298c4ec4f99cf33e7c79f395b70fe832f2437bdb2433c2c369197ab --out models --version 0.1.0-flame --fp16
data/gor3/venv/Scripts/python.exe -m ml.train.m6 --snapshot data/synth-flame-v2/37901f809298c4ec4f99cf33e7c79f395b70fe832f2437bdb2433c2c369197ab --out data/m6/m6_v2_flame.pt --epochs 20 --size 128 --device cuda
data/gor3/venv/Scripts/python.exe -m ml.export.m6 --checkpoint data/m6/m6_v2_flame.pt --snapshot data/synth-flame-v2/37901f809298c4ec4f99cf33e7c79f395b70fe832f2437bdb2433c2c369197ab --out models --version 0.2.0-flame --fp16
```

`--hdr` argüman sırası snapshot manifest hash'ini etkilediği için `Sort-Object Name` `37901f80…197ab` kimliğini korur. `write_model_package` aynı sürümün üzerine yazmaz; yeniden dışa aktarmada yeni sürüm adı verin.

## Görev durumu

| Kod | Görev | Durum | Dosya | Not |
|---|---|---|---|---|
| GOR-1 | Metrik kütüphanesi | ✅ | `ml/eval` | Chamfer, burun ölçüleri, silüet ve landmark px metrikleri sentetik mesh'lerle test edildi (5bbea1f) |
| GOR-2 | Gönüllü veri programı | Kısmi (5/10–15) | `docs/gonullu`, `ml/volunteers` | Aydınlatma/rıza metinleri repo içinde Taslak v1 (genel yaygınlaştırma için resmî veri sorumlusu/hukuk onayı bekleniyor); tarama hizmeti akışı ve envanter aracı hazır (fd4659d). İlk turda imzalı pilot rızalarıyla 5 gönüllüden 34 telefon fotoğrafı alındı, kalite/açı ön incelemesi yapıldı (10 Ara 2026). Kalan 5–10 kişi, video ve referans tarama paketleri sonraki çekim turunda eklenecek |
| GOR-3 | ML altyapısı | ✅ | `ml/infra` | Yerel MLflow oturumu, rızalı içerik özetli veri sürümleme ve CUDA deneme koşusu (8e17b33) |
| GOR-4 | Sentetik hat v1 | ✅ | `ml/synth` | FLAME 2023 Open yükleyici, şekil/ifade/poz, prosedürel doku, HDRI, telefon kamerası ve otomatik etiketler (cf6f8b1, 017e05b, b7c1197) |
| GOR-5 | Sentetik hat v2 | ✅ | `ml/synth` | Saç/gözlük/şapka, çoklu ışık/flaş/gölge, artırma, M2 segmentasyonu, shard'lı ve devam ettirilebilir üretim (eb0dec0 + Faz 2C düzeltmeleri). 100.000 karelik v2 snapshot üretildi ve doğrulandı (80.000 eğitim / 20.000 doğrulama). M1 100k doğrulamasında normal 9,30°, UV 8,77 px; 25k→100k artışında azalan getiri görüldü. Şimdilik 100k yeterli; 300k gerekirse yeni görev açılır. |
| GOR-6 | M1 v1 | ✅ | `ml/train`, `ml/export` | Gerçek FLAME geometrisiyle eğitilen `0.1.0-flame` paketi; metrikler ve bilinen sınırlar aşağıda. Rust `ort` entegrasyon testi SAM-7'de bekliyor |
| GOR-7 | M6 açı/kalite doğrulayıcı | ✅ | `ml/train`, `ml/export` | `0.2.0-flame` paketi; poz doğruluğu 0,2563 → 0,6050. Kalite sınıflarında acceptable/blurry ayrımı hâlâ zayıf |
| GOR-8 | Referans set değerlendirme hattı | ✅ | `ml/eval` | Pipeline CLI çıktısından rapor ve gece koşusu (3de6e54) |

Plan işaretleri 2026-12-13'te gerçek sonuçlara göre güncellendi; kısmi işler
planda ⬜ kalır.

## M1 v1 — gerçek FLAME koşusu

Koşu: veri sürümü `37901f80…197ab`, 3.200 eğitim / 800 doğrulama, 20 epoch,
tohum 0, 256 px, U-Net `base=32`.

| Metrik | Değer |
|---|---|
| `normal_angle_mean_deg` | 14,11 |
| `normal_angle_median_deg` | 11,45 |
| `uv_l2_px` | 18,99 |
| `uv_mm_est` | 10,39 |
| `mask_iou` | 0,879 |
| `loss` | 0,2616 |
| ONNX FP32 parite (en büyük mutlak hata) | normal 1,00e-5 · uv 7,81e-6 · confidence 5,48e-6 |
| ONNX FP16 parite (en büyük mutlak hata) | normal 3,82e-2 · uv 1,83e-2 · confidence 1,63e-2 |
| FP16 toleransı | normal 5e-2 · uv 2e-2 · confidence 5e-2 |
| CPU gecikme (medyan) | 156 ms (FP32) · 156 ms (FP16) |

Önceki sentetik fikstür koşusu (veri sürümü `6088e6fa…24346`) 22,95° normal,
24,16 px UV ve 0,992 IoU veriyordu. Yeni set daha zor olduğu için doğrudan
karşılaştırma değildir; normal ve UV hatası düzelirken maske IoU'su düştü.

**Bilinen sınır:** 14° normal ve ~19 px UV, ürün fit'i için henüz yeterli değil;
model yalnız sentetik görüntülerle eğitildi ve gerçek fotoğrafta doğrulanmadı.
Sonraki adım GOR-10: gerçek taramalarla (NICP) ince ayar. FP16 normal hatası
5e-2 toleransının içinde; tolerans değeri şu an `metrics.json`'a yazılmıyor,
sonraki dışa aktarmada `parity` / `fp16_parity` bloğuna `atol` olarak eklenmeli.

### Veri ölçeklendirme ölçümü (4k / 25k / 100k)

Üç model de aynı 100k doğrulama setinde (20.000 kare) ölçüldü. Sızıntı yok:
25k eğitim ∩ 100k doğrulama boş; 25k doğrulama, 100k doğrulamanın alt kümesi.

| Model | Eğitim karesi | Normal ort. | Normal medyan | UV (px) | UV (mm, tahmini) | Maske IoU | Kayıp |
|---|---|---|---|---|---|---|---|
| 4k | 4.000 | 14,33° | 11,50° | 18,99 | 10,39 | 0,898 | 0,246 |
| 25k | 25.000 | 10,56° | 8,40° | 10,83 | 5,92 | 0,942 | 0,135 |
| 100k | 80.000 | 9,30° | 7,35° | 8,77 | 4,80 | 0,948 | 0,112 |

Veri hacminin getirisi azalıyor. 25k→100k artışında normal hatası %12, UV
hatası %19, kayıp %17 düştü; 4k→25k'da normal %26, UV %43 düşmüştü. Eğitim ve
doğrulama kaybı birbirine yakın (0,106 / 0,112), yani aşırı öğrenme yok. Sıradaki
kaldıraç model kapasitesi (GOR-10).

Eğitim artık epoch düzeyinde devam ettirilebilir (`--resume`, durum
`<out>.state.pt`). 100k koşusu `--num-workers 4` ile epoch başına ~12,5 dk sürdü.
Paketlenmiş M1 hâlâ 0.1.0-flame; 100k modeli henüz paketlenmedi.

## M6 — mimari düzeltme ve gerçek FLAME koşusu

İlk koşu `adaptive_avg_pool2d_backward_cuda` deterministik olmadığı için
durduruldu. Düzeltmeler:

- `m6_net_v2`: 5 aşamalı gövde, 128 px'te 4×4 uzamsal çıktı ve 187 px alıcı
  alanı; poz kafası ızgarayı doğrudan kullanır, kalite kafası GAP kullanır.
  128 px yolunda uzamsal havuz çağrılmadığı için deterministik geri yayılım korunur.
- M6 kırpması maske öncelikli; profilde tek piksele küçülen burun/göz
  landmark'ları silueti kırpmıyor. M1 kırpması da Faz 2C'de maske öncelikli oldu.
- Doğrulama kalite bozulması epoch/okuma sırasından bağımsız sabit tohumlu %50
  karışım; doğrulamada aynalama yok, eğitim aynalamasında `left_* ↔ right_*`
  etiketi takas ediliyor.
- Eski `m6_net_v1` checkpoint'leri dışa aktarmada reddediliyor.

Koşu: veri sürümü `37901f80…197ab`, 20 epoch, tohum 0, en iyi epoch 20,
3.200 eğitim / 800 doğrulama karesi.

| Metrik | Değer |
|---|---|
| `pose_accuracy` | 0,6050 |
| `pose_macro_f1` | 0,5823 |
| `quality_accuracy` | 0,5150 |
| `quality_macro_f1` | 0,6027 |
| ONNX FP32 parite (en büyük mutlak hata) | 1,34e-7 (poz) · 1,19e-7 (kalite) |
| ONNX FP16 parite (en büyük mutlak hata) | 3,04e-4 (poz) · 3,23e-4 (kalite) |
| CPU gecikme (medyan) | 1,71 ms (FP32) · 1,64 ms (FP16) |

Karışıklık matrisleri (satır = gerçek, sütun = tahmin;
pose sırası: basal, frontal, left_3_4, right_3_4, left_profile, right_profile):

```text
pose:
[[129,  16,  13,   8,  17,  21],
 [  7,  45,   4,  14,   2,   5],
 [ 11,  25,  50,   2,  15,   2],
 [ 11,  17,   3,  48,   1,  26],
 [ 22,   3,  29,   0,  99,   1],
 [ 22,   5,   1,  13,   0, 113]]

quality (acceptable, blurry, overexposed, underexposed):
[[140, 260, 37, 32],
 [ 40, 105,  0,  0],
 [ 11,   8, 76,  0],
 [  0,   0,  0, 91]]
```

Eski sentetik fikstür koşusu 0,2563 poz ve 0,6788 kalite doğruluğu veriyordu;
veri seti değiştiği için bu sayılar doğrudan karşılaştırılamaz. Yeni sette poz
belirgin biçimde iyileşti; kalite tarafında "acceptable" örneklerin büyük kısmı
"blurry" olarak tahmin ediliyor (260/469).

**Bilinen sınır:** M6 bu haliyle rehberli çekimde karar verici olarak
kullanılmamalı; eşik/etiket dengesi ve gerçek çekim doğrulaması gerekli.

## Açık işler

- **M1:** normal 14,11°, UV 18,99 px (10,39 mm) — fit için zayıf. GOR-10'da
  gerçek taramalarla ince ayar; ayrıca daha büyük/çeşitli sentetik set ve
  gerçek fotoğraf değerlendirmesi. FP16 toleransını `metrics.json`'a yaz.
  100k sette `base=48/64` dene; 100k modeli yeni sürüm olarak paketle.
- **M6:** kalite sınıfı dengesi (acceptable/blurry), bazal ve sağ/sol 3-4
  karışıklıkları; gerçek çekimde ve eşik kalibrasyonuyla doğrula.
- **GOR-2/GOR-11:** 5 gönüllüden 10–15'e çık; video ve referans tarama
  paketlerini, envanter/rıza bağlarını tamamla.
- **GOR-6:** SAM-7 geldiğinde Rust `ort` ile gerçek model paketi entegrasyon
  testini çalıştır (Python parite testi hazır).
- **GOR-8:** gerçek pipeline (E2) bağlandığında gece koşusunu referans setle
  çalıştır.
