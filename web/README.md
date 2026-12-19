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

## API ve sahte API (SAD-2)

- `src/api/`: yerel API istemcisi (`docs/api/openapi.json`, ADR 0006). İlerleme SSE akışı `fetch` ile okunur (ileride `Authorization` başlığı için).
- `VITE_API_MODE=mock` (varsayılan): tarayıcı içi sahte API, Rust sunucusu gerekmez; Samet'in sahte hattıyla aynı davranır (6 aşama, `fake:no_face`, iptal/409, kuyruk sınırları).
- `VITE_API_MODE=real`: `VITE_API_URL` (varsayılan `http://127.0.0.1:48080`) üzerindeki `naso-api`. Örnek: `.env.example`.
- Gerçek sunucuya karşı sözleşme testi: kökte `cargo run -p naso-api`, sonra `web/` içinde `NASO_API_URL=http://127.0.0.1:48080 npx vitest run src/api`.
- Oturum belirteci: sunucu `NASO_API_TOKEN` ile açıldıysa web'e aynı değer `.env.local` içinde `VITE_API_TOKEN` olarak verilir (testlerde `NASO_API_TOKEN`). Yalnız geliştirme içindir; ayarlıyken üretim derlemesi durur.

## Sentetik kafa ve rig fikstürü

`fixtures/synthetic-head/` (`head.glb`, `head.rig.json`): parametrik, gerçek yüz ya da FLAME verisi içermez. Rig, `docs/contracts/rig/README.md` sözleşmesine uyar; `template_hash` Rust'taki FNV-1a ile aynı hesaplanır. Üreteç `src/fixtures/synthetic/`; yeniden üretim `npm run fixtures:update`, testler diskteki dosyanın bayt bayt aynı üretildiğini denetler.

## Görüntüleyici (SAD-3)

- Rota: `#/goruntuleyici/:jobId?`; sahte modda iş seçilmezse sentetik örnek açılır.
- 1–6 görünüm seçer, 0 görünümü sıfırlar; metin alanlarında kısayollar çalışmaz.
- Eksen ve görünüm kararları: [ADR 0008](../docs/adr/0008-goruntuleyici-ekseni-ve-gorunumler.md).
- Model yükleyici GLB içindeki dış kaynak isteklerini engeller.
- Köşe sırası kaynak taraması ve GLB testleriyle korunur.
- Yerel GLB dosyası açma yalnız geliştirme modunda kullanılabilir.

## Burun araçları (SAD-4)

Rust toolchain ve `rustup target add wasm32-unknown-unknown` gerekir.
`Cargo.lock` içindeki `wasm-bindgen` sürümüyle `cargo install --locked wasm-bindgen-cli --version <sürüm>` çalıştırın.
`web/` içinde `npm run wasm`, Rust çekirdeğini ve tarayıcı paketini derler.
Üretilen `src/nose/pkg/` Git'e eklenmez; WASM dosyası uygulamayla birlikte sunulur.
Rust kodu değişince `npm run wasm` ile yeniden derleyin; `npm run build` de her seferinde derler.
`typecheck` ve `test`, yalnız paket eksikse WASM derlemesini başlatır.

## Burun araç paneli (SAD-5)

- Görüntüleyicinin yanında 6 kaydırıcı ve sayı kutusu var; sınırlar ve birimler rig dosyasından gelir (adım 0,1 mm / 0,5°).
- Burun WASM ile canlı değişir; normaller plan §5.5'teki delta normal yöntemiyle güncellenir. Bütün değerler 0'da konum ve normal dizileri orijinal baytlarına döner.
- Geri al Ctrl+Z, yinele Ctrl+Shift+Z / Ctrl+Y (her bırakılan sürükleme bir adım; sürüklerken kilitli). Araç seçilince kamera ilgili görünüme döner (kapatılabilir).
- Gerçek işlerde API rig dosyasını henüz vermediği için panel kapalıdır; sahte modda sentetik kafada çalışır. Düzenlemeler tarayıcıya kaydedilmez.

## Yükleme ve iş ilerlemesi (SAD-6)

- `#/yukleme`: telefondan gelen fotoğraflar listelenir; görünüm ve kalite seçilip iş başlatılır. Masaüstünden dosya içe aktarma ucu henüz yok. Geliştirme sunucusunda (`naso-api-dev`) telefon yolu olmadığından bu sayfa bilgi mesajı gösterir; liste masaüstü uygulamasında dolar.
- `#/isler/:jobId?`: 6 aşamanın canlı ilerlemesi (SSE), iptal, doğrulama raporu ve hata mesajları; iş bitince model görüntüleyicide açılır. İş listesi yalnız bu oturumun belleğindedir.
