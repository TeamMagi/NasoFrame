# 0007 — Görüntüleyici ekseni ve standart kamera görünümleri

- Durum: önerildi
- Tarih: 2026-12-12
- Karar verenler: Sadık (SAD-3)

## Bağlam

ADR 0002 model/dünya eksenini ve OpenCV kamera kuralını sabitlerken, arayüz (Three.js) dönüşümünün frontend sözleşmesinde ayrıca belirtilmesini istiyor. Three.js dünyası +Y yukarı ve kamera −Z'ye bakar; bu, model ekseniyle aynı çerçevedir, ama kamera uzayı OpenCV'den farklıdır. Ayrıca `ViewLabel` (front, left/right oblique, left/right profile, basal) klinik çekim setini adlandırıyor (plan §5.1); bu etiketlerin kameraya nasıl çevrildiği tek yerde yazılmazsa SAD-5, SAD-8 ve SAD-13 farklı görünümler üretir. Yükleyicinin köşe sırasını koruması da görüntüleyici sözleşmesinin parçasıdır (plan §3.4).

## Karar

1. **Eksen ve dönüşüm.** Model ekseni (+Y yukarı, +Z ileri, +X kişinin solu, metre) Three.js dünya ekseniyle aynıdır. GLB'ye ve yükleyiciye dönüşüm, merkezleme veya ölçekleme uygulanmaz; köşe konumları ADR 0002'deki metre değerleriyle yazılıp okunur. Three.js kamerası −Z'ye baktığı için +Z tarafına konan kamera yüzü önden görür; kamera hedefi, geometriye dokunmadan sınır küresinin merkezidir. OpenCV (fit/render) kamerasına geçişte kamera uzayında y ve z işaret değiştirir: `p_cv = diag(1, −1, −1)·p_three` (X ekseni etrafında 180° dönme, det = +1; yansıma değildir, sol/sağ karışmaz). Dünya→kamera: `R_cv = diag(1, −1, −1)·R_threeᵀ`, `t = −R_cv·c`.

2. **Görünümler.** Azimut +Z'den +X'e doğru pozitiftir; kamera konumu `c = merkez + d·(sin az·cos yük, sin yük, cos az·cos yük)`.

   | `ViewLabel` | Azimut (°) | Yükseklik (°) |
   |---|---|---|
   | `front` | 0 | 0 |
   | `left_oblique` | +45 | 0 |
   | `right_oblique` | −45 | 0 |
   | `left_profile` | +90 | 0 |
   | `right_profile` | −90 | 0 |
   | `basal` | 0 | −65 |

   `left_*` görünümlerinde kişinin sol yanı görünür ve kamera +X tarafındadır. Bu kamera azimutu, ADR 0005'teki baş yaw'ı ile **ters** işaretlidir (`az_kamera = −yaw_baş`): `left_profile` için baş yaw ≈ −90°, kamera azimutu +90°.

3. **Kamera tipi.** Perspektif kamera; dikey görüş açısı 20° (klinik fotoğraftaki uzun odak benzeri, az perspektif bozulması). Yatay görüş açısı en-boy oranından gelir. Uzaklık, yarıçapı `r` olan sınır küresinin görüş açısına sığmasından hesaplanır: `d = 1,08 · r / sin(θ)`; `θ`, dikey ve yatay yarı görüş açılarının küçüğüdür (dar pencerede model taşmaz), 1,08 kenar payıdır; yakın ve uzak kırpma düzlemleri `r` ile ölçeklenir.

4. **Köşe sırası.** Yükleyici köşeleri sıralamaz, birleştirmez (`mergeVertices` vb. yok) ve indeksleri yeniden üretmez; `glb_to_rig_vertex` eşlemesi bu sıraya dayanır. Kural testle korunur: aynı GLB görüntüleyici yoluyla yüklenir; bütün köşe konumları ve indeksler dosyadakiyle sırayla karşılaştırılır, eşlemenin uzunluğu ve aralığı doğrulanır.

5. **Dış kaynak yok.** Görüntüleyici dış kaynağa istek atmaz. `buffers[].uri` ya da `images[].uri` alanı (`data:` dahil) taşıyan GLB açılmaz; veri GLB'nin ikili parçasında gömülü olmalıdır. Rust tarafında `naso_glb::read_glb` aynı kuralı uygular. Ortam ışığı yerelde üretilir (yordamsal ışık ya da uygulamayla gelen yerel HDR); uzak doku, CDN veya uzak ortam haritası kullanılmaz.

## Sonuçlar

- SAD-5, SAD-8 ve SAD-13 aynı görünüm tablosunu ve aynı kamera formülünü kullanır; etiket → kamera eşlemesi tek yerden üretilir.
- ADR 0002'nin istediği arayüz dönüşümü artık tanımlıdır; Three.js ↔ OpenCV geçişi `diag(1, −1, −1)` ile yapılır ve işaret testi yazılabilir.
- Bazal açı −65° bir tasarım başlangıcıdır ve klinik geri bildirimle ayarlanabilir. **Klinik doğrulama yapılmadı**; −65° ölçülmüş bir optimum değildir.
- `web/src/viewer/scene.ts` içindeki mevcut 35° görüş açısı ve sabit 0,6 m uzaklık bu kararla değişir; görünüm eşlemesi test kapsamına alınır.

## Değerlendirilen alternatifler

- **Ortografik kamera:** perspektif bozulması sıfır olurdu, ancak klinik fotoğraflar perspektiftir ve ADR 0002'deki fit/render kamerası perspektif pinhole'dür; SAD-8 karşılaştırması ile oblik/bazal örtüşme bozulurdu. Reddedildi.
- **Geniş açı (mevcut 35°):** burnu ve öne çıkan bölgeleri büyütür, fotoğraf–model görsel karşılaştırmasını (SAD-8) zorlaştırır. Ölçümler geometriden hesaplandığı için etkilenmez. 20° seçildi.
- **Dönüşümü dışa aktarımda yapmak (GLB'yi −Z ileri olacak şekilde döndürmek veya ölçeklemek):** model ile dünya ekseni ayrışır, ADR 0002'deki tek kural ve metre ölçümleri bozulur, köşe sırası eşlemesi ile araç kontrol köşeleri riske girer. Reddedildi; dönüşüm yalnız kamera uzayında yapılır.
- **Azimutu ADR 0005 yaw işaretiyle aynı tanımlamak:** kamera azimutu ile baş pozu aynı büyüklük değildir; aynı işaret `left_profile` etiketini +90° yaw ile karıştırır ve sağ/sol karışmasını sessizce geri getirirdi. Ters işaret bilinçli seçildi.
