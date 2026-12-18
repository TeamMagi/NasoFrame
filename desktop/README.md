# NasoFrame masaüstü

Sahibi: Samet (SAM-9).

Tauri 2 kabuğu `web/` arayüzünü `naso-host` ile birleştirir. Windows MSI ve macOS APP/DMG paketleri üretir. İkinci açılış mevcut pencereyi öne getirir; kapanış yerel API ve çalışanı durdurur. Otomatik güncelleme (SAM-17) henüz yoktur.

## Geliştirme

Rust 1.100.1, Node 22 (en az 22.12), platformun Tauri geliştirme araçları ve Windows'ta WebView2 gerekir. Rust için `wasm32-unknown-unknown` hedefini ve `Cargo.lock` içindeki `wasm-bindgen` sürümüyle aynı `wasm-bindgen-cli` sürümünü kurun:

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version <Cargo.lock-içindeki-sürüm>
cd web
npm ci
cd ../desktop
npm ci
npm run tauri dev
```

Tauri CLI, hook komutlarını çalıştırmadan önce `src-tauri/` dizinine geçer; bu yüzden `tauri.conf.json` içindeki hook `cwd` değeri (`../../web`) ve `frontendDist` (`../../web/dist`) `src-tauri/` dizinine göredir. Geliştirme hook'u önce WASM üretir, ardından sabit 5173 portunda Vite'ı açar.

Host, işletim sisteminin yerel uygulama veri dizininde şifreli depolar açar ve anahtar için işletim sistemi Keychain hizmetini kullanır. Rastgele loopback portu ve oturum belirteci yalnız uygulama origin'lerine aktarılır. Dış adreslere pencere içinden gezinme engellenir; web ortam değişkenlerine belirteç yazılması gerekmez.

## Koltuk kipi (çok koltuklu klinik)

Aynı uygulama iki kipte çalışır. Varsayılan **ana bilgisayar** kipidir: depolar, işçi, modeller, lisans ve telefon/koltuk dinleyicisi bu makinededir. **Koltuk** kipi, klinikteki ikinci bir bilgisayarı ana bilgisayara LAN'dan bağlar: depo, işçi, model ve lisans açılmaz; yalnız `127.0.0.1` üzerinde rastgele kapıda bir yerel vekil (`naso-seat`) çalışır ve ana bilgisayara eşleştirmeyle sabitlenmiş TLS ile bağlanır. Koltuk diske hasta verisi yazmaz; diskte yalnız şifreli eşleştirme kaydı (`seat.bin`) ve kip işareti (`mode.json`) bulunur. Tasarım: [ADR 0022](../docs/adr/0022-cok-koltuklu-klinik.md).

- `NasoFrame --seat`: bu bilgisayarı koltuk kipine alır; kip kalıcıdır. Veri dizininde ana bilgisayar depoları varsa reddedilir, böylece dolu bir ana bilgisayar yanlışlıkla koltuğa çevrilmez.
- `NasoFrame --host`: ana bilgisayar kipine döndürür; koltuk eşleştirme kaydı diskte kalır.
- İki bayrak birlikte verilemez. `mode.json` bozuksa uygulama sessizce ana bilgisayar kipine geçmez, başlatma hatası verir.
- Koltuk kipinde eşleştirme penceresi açılır: ana bilgisayarda yönetici bir koltuk eşleştirmesi başlatır (`POST /v1/link/pairings` gövdesi `{"kind":"seat"}`), bağlantı metni koltuğa yapıştırılır ve yönetici ana bilgisayarda onaylar. Durum `connected` olunca ana pencere açılır; iptal, kimlik değişimi veya sürüm uyumsuzluğunda eşleştirme penceresi geri gelir.
- İki bilgisayarla elle kabul adımları: [docs/operasyon/cok-koltuk-kabul.md](../docs/operasyon/cok-koltuk-kabul.md).

## Kurulum paketi

ONNX Runtime olmadan arayüz paketi almak için `desktop/` içinde `npm run tauri build -- --bundles msi` (Windows) veya `npm run tauri build -- --bundles dmg,app` (macOS) çalıştırın. Üretim paketinde doğrulanmış çalışma zamanı kaynaklarıyla:

```sh
cd desktop
npx tauri build --config src-tauri/tauri.release.conf.json --bundles msi
# macOS: --bundles dmg,app
```

Çıktılar workspace kökündeki `target/release/bundle/` altındadır. Windows WebView2 için Tauri'nin varsayılan indiricisi kullanılır; ilk kurulum ağ erişimi gerektirebilir. Linux masaüstü paketi bu görevde derlenmez. Linux'ta çekirdek komutlarında masaüstünü hariç tutun:

```sh
cargo clippy --workspace --exclude naso-desktop --all-targets -- -D warnings
cargo test --workspace --exclude naso-desktop
```

## ONNX Runtime ve modeller

Microsoft'un resmî ONNX Runtime **1.31.0** arşivi CI'da sabit SHA-256 ile doğrulanır. Yerel paketlemede de aynı doğrulamayı yapın; özetler `.github/workflows/desktop.yml` içindedir. Şu kaynakları `src-tauri/resources/onnxruntime/` altına koyun:

- Windows: `onnxruntime.dll` ve varsa aynı paketin yardımcı DLL'leri.
- macOS: `libonnxruntime.dylib` ve aynı paketin gerekli dylib dosyaları (sembolik bağlantıların hedefleriyle birlikte).
- Her platformda paketin `LICENSE` ve `ThirdPartyNotices.txt` dosyaları.

Release yapılandırması bunları uygulamanın kaynak dizinindeki `onnxruntime/` altına eşler. Varsayılan yapılandırma kaynak dosyalarını zorunlu tutmaz. Paketlenmiş kitaplık yoksa host geliştirme için `ORT_DYLIB_PATH` değerini kullanır. `resources/` Git dışında kalır; ikilileri ve modelleri commit'lemeyin.

Güvenilen Ed25519 açık anahtarını **derleme öncesi** `NASO_MODEL_PUBLIC_KEY` ile verin (onaltılık); CI bunun için aynı adlı GitHub repository variable değerini kullanır. Özel anahtar uygulamaya veya CI'a konmaz. İmzalı model paketleri uygulamanın kaynak dizininde `models/` altında bulunursa host bunları yükler. Mevcut release yapılandırması model içermez; modellerin dağıtılması gerektiğinde yerel bir ek Tauri resource yapılandırmasıyla bu dizine eşleyin. Model/anahtar yoksa arayüz ve API açılır, algılama işleri modelin kullanılamadığını bildirir.

## CI ve imzalama

`.github/workflows/desktop.yml`, manuel tetiklenir veya `develop` dalındaki masaüstü/host değişikliklerinde Windows MSI ve macOS APP/DMG üretir. Her iki npm kilit dosyasıyla `npm ci` çalıştırır. APP, izinler ve sembolik bağlantılar korunsun diye `.app.tar.gz` olarak; MSI ve DMG doğrudan artifact olarak yüklenir.

Windows kurulum işi MSI'ı ayrı bir Windows koşucusuna indirir ve varsayılan dizine sessizce kurar. Kurulan uygulamayı, ONNX Runtime dosyalarını ve açılışı denetler. Açılış sınaması, pencere olay döngüsünü ve loopback API'nin yetkisiz isteğe verdiği `401` yanıtını doğrular. [Windows Installer seçenekleri](https://learn.microsoft.com/en-us/windows/win32/msi/standard-installer-command-line-options)

macOS kurulum işi DMG'yi ayrı bir ARM64 koşucusuna indirir, salt okunur bağlar ve `NasoFrame.app` paketini geçici bir `Applications` dizinine kopyalar. Disk imajı çıkarıldıktan sonra paket içindeki ONNX Runtime dosyalarını, uygulama açılışını ve loopback API'nin `401` yanıtını denetler.

macOS imzalama ve noter onayı için tüm sırları birlikte tanımlayın: `APPLE_CERTIFICATE` (base64 P12), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD` (uygulamaya özel parola), `APPLE_TEAM_ID`. Tauri yalnız bu sırlar tamken ilgili ortam değişkenleriyle çalıştırılır. Henüz Apple hesabı olmadığı için imzalı paket denenmedi: ONNX Runtime dylib'i uygulama kaynakları arasında gittiğinden noter onayı ve hardened runtime altında yüklenmesi ayrıca doğrulanmalı (gerekirse dylib `bundle.macOS.frameworks` yoluna taşınıp imzalanır).

Windows için `WINDOWS_CERTIFICATE` (base64 PFX) ve `WINDOWS_CERTIFICATE_PASSWORD` gerekir. CI sertifikayı geçici olarak kullanıcının sertifika deposuna aktarır, thumbprint'i ek Tauri yapılandırmasıyla iletir ve işlem sonunda sertifika ile geçici dosyaları kaldırır. Sırlar eksikse ilgili platform imzasız paket üretir ve CI günlüğüne uyarı yazar. Artifact yüklenmesi sürüm yayımlamaz.
