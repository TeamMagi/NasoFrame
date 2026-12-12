# Gerçek model geometri değerlendirmesi

- Model: flame2023_open.nfm (FLAME 2023 Open, 5023 köşe, 9976 yüz)
- Tohum sayısı: 3
- Görüntü: 640×480; yaw 0/+40/−40°; landmark piksel gürültüsü 1 px
- Sentetik kimlik: şekil sigma 1, ifade sigma 0.5 (görüntü başına 0,5×); kimlik ve ifade fitin kullandığı bileşen alt uzayında üretildi
- Fit bileşenleri: 100/300 şekil, 50/100 ifade; yoğun öncül adımı 8 px; dış yineleme 3; en fazla 60 LM adımı
- İnce ayar: burun yoğunlaştırma 1 seviye; burun dış yineleme 1, en fazla 12 LM adımı, normal adımı 2 px; saç dış yineleme 1, en fazla 12 LM adımı
- Bozulmuş yoğun öncül: UV sigma 0.004, normal 5°, aykırı piksel oranı 0.05
- Yoğun mesh: 6203 köşe; kurulum (topoloji, rig, yoğunlaştırma) 66.6 ms
- Toplam çalışma süresi: 110.0 s

## Mükemmel yoğun öncül

| Aşama | Süre ort. (ms) | Ham ort. (mm) | Medyan (mm) | p95 (mm) | Burun ort. (mm) | Benzerlik hizalı ort. (mm) | Ölçek oranı |
|---|---:|---:|---:|---:|---:|---:|---:|
| fit_multiview | 5213.8 | 0.145 | 0.129 | 0.330 | 0.231 | 0.119 | 1.0002 |
| estimate_scale | 0.0 | 1.802 | 1.547 | 3.286 | 2.597 | 0.119 | 1.0249 |
| refine_nose | 3101.6 | 1.803 | 1.561 | 3.286 | 2.598 | 0.141 | 1.0249 |
| fit_hair_volume | 2270.8 | 1.791 | 1.560 | 3.203 | 2.573 | 0.179 | 1.0246 |

- Ölçek: ortalama %2.401, en büyük %3.278 hata; estimated=true
- Koşu başına ortalama toplam süre: 10588.6 ms

## Bozulmuş yoğun öncül

| Aşama | Süre ort. (ms) | Ham ort. (mm) | Medyan (mm) | p95 (mm) | Burun ort. (mm) | Benzerlik hizalı ort. (mm) | Ölçek oranı |
|---|---:|---:|---:|---:|---:|---:|---:|
| fit_multiview | 18523.0 | 4.488 | 3.693 | 10.040 | 7.372 | 2.423 | 0.9534 |
| estimate_scale | 0.0 | 3.161 | 2.619 | 6.977 | 5.353 | 2.423 | 1.0242 |
| refine_nose | 5101.5 | 3.147 | 2.597 | 7.141 | 5.373 | 2.413 | 1.0240 |
| fit_hair_volume | 2305.9 | 3.116 | 2.567 | 7.009 | 5.300 | 2.407 | 1.0226 |

- Ölçek: ortalama %6.902, en büyük %8.681 hata; estimated=true
- Koşu başına ortalama toplam süre: 25933.8 ms

## Klinik ölçüm hatası

| Klinik ölçüm | Mükemmel ort. | Mükemmel en büyük | Bozulmuş ort. | Bozulmuş en büyük |
|---|---:|---:|---:|---:|
| Burun uzunluğu (mm) | 1.005 | 1.413 | 1.148 | 1.639 |
| Uç projeksiyonu (mm) | 0.509 | 0.634 | 2.003 | 3.831 |
| Alar genişlik (mm) | 0.829 | 1.164 | 0.844 | 1.960 |
| Nazofrontal açı (derece) | 0.158 | 0.198 | 3.711 | 4.942 |
| Nazolabial açı (derece) | 1.290 | 2.121 | 3.736 | 6.518 |
