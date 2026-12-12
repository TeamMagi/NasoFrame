# 0014 — Girdi doğrulama: baş pozu, görünüm etiketi ve uyarılar

- Durum: önerildi
- Tarih: 2026-12-13
- Karar verenler: Samet (SAM-11)

## Bağlam

Ürün planı §5.1 her fotoğraf için açı etiketi, yanlış yuvanın düzeltilmesi,
bulanıklık, parlaklık ve yüz boyutu kontrolü ve engelleyici/uyarı ayrımı ister.
SAM-10 yüz kutusunu ve 478 landmark'ı üretiyor; sözleşmede `CaptureValidation`
hazır, hesaplayan kod yoktu.

## Karar

**Baş pozu.** MediaPipe'ın geometri meta verisindeki 33 noktalı ağırlıklı
Procrustes tabanı (kanonik yüz modeli koordinatları) ile landmark'lar arasında
ağırlıklı Kabsch çözülür; Euler sırası `Ry(yaw)·Rx(pitch)·Rz(roll)`. İşaretler
sözleşmeyle aynıdır. MediaPipe'ın perspektif geri izdüşümü yapılmaz; görünüm
sınıflandırması için gerekmiyor. Tablo `crates/perceive` içinde sabittir
(`docs/LISANS_KAYDI.md`).

**Görünüm.** Açıdan ham etiket: pitch ≤ -30° ve |yaw| < 30° bazal; |yaw| < 25°
ön; ≤ 60° çapraz; üstü profil; negatif yaw sol. İstenen görünüm ölçüme
uyuyorsa korunur (ön: |yaw| ≤ 30°; çapraz: 20–70°; profil: ≥ 45°; bazal:
pitch ≤ -15°). Uymuyorsa önce aynası denenir (sağ/sol karışması), o da uymuyorsa
ham etiket alınır ve `wrong_slot` uyarısı verilir. Sonraki aşamalar
`detected_view`, yoksa `requested_view` kullanır.

**Kalite (yalnız uyarı).** Yüz kutusu üzerinde: uzun kenar < 300 px küçük yüz;
256 px'e indirgenmiş gri görüntüde Laplacian varyansı < 30 bulanık; ortalama
luma < 50 karanlık; > 205 ya da pikselin %20'sinden fazlası ≥ 250 parlak.
Karanlık eşiği koyu ten tonlarında yanlış uyarı vermemek için düşük tutuldu.
Birden çok yüz uyarıdır.

**Engelleyici.** Yalnız zorunlu görünüm eksikse iş durur; zorunlu görünüm
şimdilik `front`tur (`ValidationConfig::required_views`). Yüzü bulunamayan
profil ve bazal fotoğraf işi durdurmaz; uyarı verir. Hiçbir fotoğrafta yüz yoksa
algılama aşaması eskisi gibi `no_face` döner ve doğrulama kaydı oluşmaz.

**Akış.** `PerceiveStage` `CaptureValidation` üretir. Worker sonucu iş kaydında
(şifreli) saklar, engelleyici bulguda işi `missing_view` ile bitirir. Arayüz
sonucu `GET /v1/jobs/{job_id}/validation` ucundan okur. `JobStatusResponse`
değişmez; web tipleri bozulmaz.

## Sonuçlar

- Eşikler sentetik veriyle sınandı, gerçek fotoğrafla ayarlanmadı; referans set
  gelince (SAM-12 ile) gözden geçirilmeli.
- MediaPipe büyük açıda yaw'ı küçük ölçer, gerçek profil ve bazalda çoğu zaman
  yüz bulamaz. Bu görünümler şimdilik otomatik doğrulanmıyor.
- Gözlük ve saç örtmesi kontrolü yok; model ister.

## Değerlendirilen alternatifler

- Simetrik nokta çiftlerinden eksen kurmak: nötr pitch sapması için elle ayar
  ister; kanonik model bunu veriyle çözüyor.
- M6 açı/kalite modelini (GOR-7) şimdi bağlamak: ağırlıklar bu depoda ve bu
  makinede yok, sentetik ölçümü zayıf (poz 0,605) ve kırpması algılama
  kutusundan farklı. Profil/bazal doğrulaması için sonraki adım.
- `JobStatusResponse`'a alan eklemek: sözleşme sürümü ve web tiplerinde
  değişiklik gerektirir.
