# NasoFrame web — SAD-1

React + TypeScript + Three.js arayüz iskeleti. Şimdilik tarayıcıda Vite ile çalışır;
göreli varlık yolları ve hash yönlendirmesi gelecekteki Tauri kabuğuna uygundur.
Sahibi: Sadık (SAD).

Node: `^20.19.0 || >=22.12.0` (CI: Node 24). Komutlar `web/` içinde çalıştırılır:

```sh
npm ci
npm run dev
npm run typecheck
npm test
npm run build
npm run preview
npm run licenses
```

`licenses`, `package-lock.json`daki tüm paketlerin lisansını CLAUDE.md §4 izin listesine göre denetler (`scripts/check-licenses.mjs`).

- `src/app/`: uygulama yerleşimi, dil seçici ve hash rotaları.
- `src/pages/`: yükleme, işler, görüntüleyici, hastalar ve 404 sayfaları.
- `src/design/`: açık tema değişkenleri, genel stiller ve CSS Modules bileşenleri.
- `src/i18n/`: Türkçe/İngilizce kaynaklar; varsayılan ve yedek dil Türkçe.
- `src/viewer/`: WebGL tuvali, saf sahne kurulumu ve metre cinsinden eksen kuralı.
- `src/contracts/`: sözleşme tipleri ve örnek JSON doğrulayıcıları.
- `src/test/`: ortak test kurulumu; testler ilgili kaynakların yanında bulunur.

`@contracts/*`, `../crates/contracts/bindings/*` altındaki ts-rs tiplerine bakar.
Bu dosyalar repo kökünde `cargo test` ile üretilir; elle değiştirilmez.
`@/*` alias'ı `src/*` içindir. Sözleşme örnekleri `docs/contracts/` altından okunur.

Dil seçimi yalnızca bellekte tutulur. Hasta verisi ve API bağlantısı bu iskelette yoktur.
Sahne +Y yukarı, +Z ileri, +X kişinin solu olacak şekilde metre kullanır;
kamera +Z üzerinde 0,6 m uzaktan orijine bakar. WebGL yoksa hata mesajı gösterilir.
