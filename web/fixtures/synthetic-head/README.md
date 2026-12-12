# Sentetik kafa fikstürü

Tamamen parametrik elipsoid, C1 burun profili ve altı araçlı rig. Gerçek yüz, hasta veya FLAME verisi içermez.

Enlem/boylam ızgarası önde ve ekvatorda sıklaştırılır; kutuplar tektir, dikiş köşesi tekrarlanmaz. Landmark'lar en yakın üçgen yüzeyine projekte edilir; araç ağırlıkları burun bölgesi ve iki halka içinde kenar uzunluklu Dijkstra ile üretilir.

- Köşe: 4034
- Üçgen yüz: 8064
- template_hash: 8c4f72924c1aded7
- Geometri: metre; +Y yukarı, +Z ileri, +X kişinin solu. Araç değerleri mm/derece.

Web dizininde yeniden üretim: `npm run fixtures:update`. Köşe sırası korunur; GLB float32 koordinatları f64 şablonla aynı değerlerdir.
