# Görkem — ML, veri ve değerlendirme: ilerleme durumu

Son güncelleme: 2026-12-12. Kaynak görev listesi: [URUN_PLANI.md §11.3](../URUN_PLANI.md).

## Görev durumu

| Kod | Görev | Durum | Dosya | Not |
|---|---|---|---|---|
| GOR-1 | Metrik kütüphanesi | ✅ | `ml/eval` | Chamfer, burun ölçüleri, silüet ve landmark px metrikleri sentetik mesh'lerle test edildi (5bbea1f) |
| GOR-2 | Gönüllü veri programı | Kısmi | `docs/gonullu`, `ml/volunteers` | Rıza/aydınlatma taslakları, tarama hizmeti akışı ve örnek envanteri hazır (fd4659d); gerçek gönüllü verisi henüz yok |
| GOR-3 | ML altyapısı | Commit'li | `ml/infra` | Yerel MLflow oturumu, rızalı içerik özetli veri sürümleme ve CUDA deneme koşusu (8e17b33) |
| GOR-4 | Sentetik hat v1 | Commit'li | `ml/synth` | FLAME 2023 Open yükleyici, şekil/ifade/poz, prosedürel doku, HDRI, telefon kamerası ve otomatik etiketler (cf6f8b1, 017e05b) |
| GOR-5 | Sentetik hat v2 | Commit'li | `ml/synth` | Saç/gözlük/şapka, çoklu ışık/flaş/gölge, artırma, M2 segmentasyonu ve shard'lı üretim (eb0dec0) |
| GOR-6 | M1 v1 | Commit'li | `ml/train`, `ml/export` | Sentetik snapshot eğitimi, ONNX paketi, parite ve FP16 toleransı (fc958c6, 3efae92) |
| GOR-7 | M6 açı/kalite doğrulayıcı | Commit'li, kabul bekliyor | `ml/train`, `ml/export` | Model paketi üretildi; poz doğruluğu henüz ürün için yeterli değil (aşağıya bakın) |
| GOR-8 | Referans set değerlendirme hattı | Commit'li | `ml/eval` | Pipeline CLI çıktısından rapor ve gece koşusu (3de6e54) |

Plan işaretleri, kabul ölçütü tamamlanınca güncellenir; bu dosya yalnız ayrıntıyı tutar.

## M6 düzeltmesi ve son eğitim koşusu

Son koşuda ilk deneme `adaptive_avg_pool2d_backward_cuda` deterministik olmadığı için eğitimi durdurdu. Düzeltme:

- `m6_net_v2`: 5 aşamalı gövde, 128 px'te 4×4 uzamsal çıktı ve 187 px alıcı alanı; poz kafası ızgarayı doğrudan kullanır,
  kalite kafası GAP kullanır. 128 px yolunda uzamsal havuz çağrılmadığı için deterministik geri yayılım korunur.
- M6 kırpması maske öncelikli; profilde tek piksele küçülen burun/göz landmark'ları silueti kırpmıyor. M1 kırpması değişmedi.
- Doğrulama kalite bozulması epoch/okuma sırasından bağımsız sabit tohumlu %50 karışım; doğrulamada aynalama yok,
  eğitim aynalamasında `left_* ↔ right_*` etiketi takas ediliyor.
- Eski `m6_net_v1` checkpoint'leri dışa aktarmada reddediliyor.

Koşu: veri sürümü `6088e6fa…24346`, 15 epoch, tohum 0, en iyi epoch 15, 3.200 eğitim / 800 doğrulama karesi.

| Metrik | Değer |
|---|---|
| `pose_accuracy` | 0,2563 |
| `pose_macro_f1` | 0,2338 |
| `quality_accuracy` | 0,6788 |
| `quality_macro_f1` | 0,7418 |
| ONNX parite (en büyük mutlak hata) | 1,2e-07 |
| CPU gecikme (medyan) | 1,6 ms |

Model paketi Git dışında `models/m6/0.1.0-a/` altında (ONNX + şema + model kartı + metrikler).

**Bilinen sınır:** Poz doğruluğu altı sınıf için düşük; karışıklık matrisinde sol/sağ profil ve bazal örnekleri ön/3-4 sınıflarına
kayıyor. Kalitede 128 px'te bulanıklık ile kabul edilebilir sınıfı ayrımı zayıf. M6 bu haliyle rehberli çekimde karar verici
olarak kullanılmamalı; eşik/artırma ayarı veya daha uzun eğitimle iyileştirilecek.

## Açık işler

- M6 poz doğruluğunu yükselt (profil/bazal örnek ağırlığı, daha güçlü maske dışı bağlam, uzun eğitim) ve gerçek çekimde doğrula.
- GOR-2/GOR-11: gerçek gönüllü verisini topla; envanteri ve rıza bağlarını doldur.
- GOR-8: gerçek pipeline (E2) bağlandığında gece koşusunu referans setle çalıştır.
