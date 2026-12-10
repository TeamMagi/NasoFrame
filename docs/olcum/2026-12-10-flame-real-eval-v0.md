# Gerçek model geometri değerlendirmesi

- Model: flame2023_open.nfm (FLAME 2023 Open, 5023 köşe, 9976 yüz)
- Tohum sayısı: 3
- Görüntü: 640×480; yaw 0/+40/−40°; landmark piksel gürültüsü 1 px
- Sentetik kimlik: şekil sigma 1, ifade sigma 0.5 (görüntü başına 0,5×); kimlik ve ifade fitin kullandığı bileşen alt uzayında üretildi
- Fit bileşenleri: 100/300 şekil, 50/100 ifade; yoğun öncül adımı 8 px; dış yineleme 3; en fazla 60 LM adımı
- İnce ayar: burun yoğunlaştırma 1 seviye; burun dış yineleme 1, en fazla 12 LM adımı, normal adımı 2 px; saç dış yineleme 1, en fazla 12 LM adımı
- Bozulmuş yoğun öncül: UV sigma 0.004, normal 5°, aykırı piksel oranı 0.05
- Yoğun mesh: 6203 köşe; kurulum (topoloji, rig, yoğunlaştırma) 67.0 ms
- Toplam çalışma süresi: 167.6 s

## Mükemmel yoğun öncül

| Aşama | Süre ort. (ms) | Tüm köşe ort. (mm) | Medyan (mm) | p95 (mm) | Burun ort. (mm) |
|---|---:|---:|---:|---:|---:|
| fit_multiview | 22067.1 | 4.462 | 3.808 | 9.515 | 7.288 |
| estimate_scale | 0.0 | 3.583 | 2.658 | 9.046 | 6.679 |
| refine_nose | 4028.3 | 3.610 | 2.633 | 9.046 | 6.688 |
| fit_hair_volume | 2228.0 | 3.587 | 2.620 | 9.031 | 6.663 |

- Ölçek: ortalama %6.612, en büyük %7.704 hata; estimated=true
- Koşu başına ortalama toplam süre: 28324.4 ms

## Bozulmuş yoğun öncül

| Aşama | Süre ort. (ms) | Tüm köşe ort. (mm) | Medyan (mm) | p95 (mm) | Burun ort. (mm) |
|---|---:|---:|---:|---:|---:|
| fit_multiview | 20423.5 | 7.392 | 6.554 | 14.779 | 11.573 |
| estimate_scale | 0.0 | 5.217 | 4.492 | 10.855 | 8.677 |
| refine_nose | 4836.3 | 5.226 | 4.472 | 10.855 | 8.703 |
| fit_hair_volume | 2139.7 | 5.196 | 4.430 | 10.848 | 8.653 |

- Ölçek: ortalama %9.476, en büyük %9.982 hata; estimated=true
- Koşu başına ortalama toplam süre: 27400.4 ms

## Klinik ölçüm hatası

| Klinik ölçüm | Mükemmel ort. | Mükemmel en büyük | Bozulmuş ort. | Bozulmuş en büyük |
|---|---:|---:|---:|---:|
| Burun uzunluğu (mm) | 0.639 | 1.051 | 1.485 | 2.045 |
| Uç projeksiyonu (mm) | 0.952 | 1.881 | 2.851 | 3.945 |
| Alar genişlik (mm) | 1.361 | 2.959 | 0.740 | 1.717 |
| Nazofrontal açı (derece) | 5.854 | 9.254 | 4.815 | 8.201 |
| Nazolabial açı (derece) | 5.106 | 7.853 | 9.240 | 10.855 |
