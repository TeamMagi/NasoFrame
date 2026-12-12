# 0013 — Algılama sözleşmesi ve MediaPipe hattı

- Durum: önerildi
- Tarih: 2026-12-12
- Karar verenler: Samet (SAM-10)

## Bağlam

SAM-10-B, ingest sonrası yüz bulma ve 478 landmark üretimini Rust çalışma zamanına taşır.
Kaynak MediaPipe `face_landmarker.task`, float16/1 paketidir; SHA-256:
`64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff`.
BlazeFace short range ve Face Mesh V2 ağırlıkları Apache-2.0 kapsamındadır;
kaynak ve atıf yükümlülükleri `docs/LISANS_KAYDI.md` içinde kayıtlıdır.

## Karar

TFLite ağları çevrimdışı tf2onnx ile opset 17 ONNX biçimine çevrilir;
parti boyutu 1 olarak sabitlenir. Üründe Python kullanılmaz. `face_detector/1.0.0`
ve `face_landmarker/1.0.0` paketleri `ModelPackage::load_version` ile imza ve
bütünlük doğrulamasından geçer; giriş/çıkış adları, f32 türleri, sabit şekilleri
ve RGB/NHWC ön işleme aralıkları aşamada ayrıca denetlenir.

`PerceivedPhotos` süreç içi ara çıktıdır; serde/TypeScript veya ayrı bir kalıcı
şema sürümü taşımaz. Sözleşme değişikliği bu ADR'nin yenilenmesini gerektirir.
Koordinatlar EXIF yönü uygulanmış görüntüdedir: x sağa, y aşağı; x/y piksel,
z yüz merkezine göre x ile aynı piksel ölçeğindedir. Nokta sırası MediaPipe
478 dizisidir; 468 kişinin sağ, 473 sol iris merkezidir. Bu görüntü koordinatları
metre cinsinden model eksenleri değildir. Debug yüz kutusu veya noktaları yazmaz.

Tespit, ortalanmış kare ROI üzerinde siyah dolgulu 128×128 NHWC [-1,1] giriş
kullanır. Tam sayı kaynak koordinatları piksel merkezidir; örnekleme
`merkez + R(theta) * ((i/W-0.5)*kenar, (j/H-0.5)*kenar)` ile bilineardır.
896 anchor y/x/anchor sırasındadır: 16×16 hücre başına 2, 8×8 hücre başına 6.
Ham koordinatlar 128 ölçeğinde çözülür; logit [-100,100] kırpılarak sigmoid
uygulanır. Skor eşiği 0.5, ağırlıklı NMS IoU eşiği kesin olarak >0.3'tür.
Birleşen koordinatlar skorla ağırlıklandırılır, en yüksek skor korunur.
Letterbox geri alınır; `face_count` NMS sonrası sayıdır.

En yüksek skorlu yüz seçilir. ROI merkezi kutu merkezi, kenarı kutunun büyük
kenarının 1.5 katıdır; açı sağ gözden sol göze piksel farkının atan2 değeridir.
256×256 kırpma aynı piksel merkezi kuralını, kenar tekrarı dolgusunu ve [0,1]
girdiyi kullanır. `Identity` 1434 değer içerir; `Identity_1` logitinin sigmoidi
yüz varlığıdır. x/y dönmüş ROI'den görüntüye geri taşınır; z `kenar/256` ile
ölçeklenir. Presence <0.5 olduğunda yüz boş bırakılır. Hiçbir fotoğrafta kabul
edilen yüz yoksa `NoFace` döner. Çıkarım hataları aşama, dosya kimliği ve
görünümle bağlanır; fotoğraflar arasında iptal ve ilerleme kontrol edilir.

Sentetik birim testleri ORT gerektirmeyen iç ağ arayüzünü kullanır. Harici
parite verileri repoya girmez; `NASO_PERCEIVE_PARITY` ile seçilir.
`NASO_REQUIRE_PARITY=1` eksik veri tanımını hataya çevirir. CPU ağ çıktısında
mutlak fark ≤ `1e-3*(1+|referans|)` olmalıdır. Uçtan uca yüz sayısı/varlığı
eşleşir; x/y Öklid hatası fotoğraf başına ortalama ≤1.5 px, maksimum ≤6 px'tir.
Test ortalama ve maksimum hatayı bildirir. Test paketleri geçici dizine
kopyalanır ve çalışma anında üretilen anahtarla imzalanır.

## Sonuçlar

Girdi fotoğraf sırası korunur; yalnız seçilen yüz için landmark üretilir.
Pitch/roll >45° ve büyük yaw açılarında başarı zayıflayabilir; bazal/profil
görünümlerde yüz bulunamayabilir (ürün planı §5.1). 2026-12-12'de resmî task
dosyasından üretilen paketler ve MediaPipe 1.4.0 referansıyla (7 sentetik
görüntü, biri yüzsüz) ölçülen fark: ortalama 0,25 px, en büyük 1,53 px;
ağ çıktılarında en büyük mutlak fark 0,00046. Gerçek fotoğraflarda doğruluk
ayrıca ölçülmedi.
MediaPipe→FLAME eşlemesi ADR 0005'in açık maddesidir; açı tahmini SAM-11'dir.
Her ikisi bu kararın kapsamı dışındadır.

## Değerlendirilen alternatifler

- Çalışma zamanında MediaPipe/Python: Rust çalışma zamanı ve paket doğrulama
  sözleşmesiyle uyumlu değildir.
- Sabit eksenli yeniden boyutlandırma veya standart NMS: MediaPipe kırpma
  geometrisini ve ağırlıklı birleştirmeyi karşılamaz.
- Algılama noktalarını kalıcı JSON sözleşmesine eklemek: bu aşamada yalnız
  süreç içi aktarım gerektiğinden seçilmedi.
