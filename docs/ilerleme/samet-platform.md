# Samet — Platform ve çalışma zamanı: ilerleme durumu

Son güncelleme: 2026-12-12. Kaynak görev listesi: [URUN_PLANI.md §11.3](../URUN_PLANI.md).

## Görev durumu

| Kod | Görev | Durum | Dosya | Not |
|---|---|---|---|---|
| SAM-1 | Monorepo iskeleti + CI | ✅ PR #2'de CI yeşil (2026-12-10) | `.github/workflows/ci.yml` | fmt, clippy (`gpu` özelliği dahil), test, `cargo-deny`; web adımları `web/package.json` gelince çalışır. `develop`/`main` push'unda ve PR'larda koşar |
| SAM-2 | `contracts` crate + TS tip üretimi | Yarım: kabul ölçütü karşılandı, onay bekliyor (ORT-2). PR #2'de Sadık iki değişiklik istiyor (bkz. Açık işler) | `crates/contracts`, [ADR 0005](../adr/0005-sozlesmeler-v0.md) | 48 TS tipi `cargo test` ile `crates/contracts/bindings/` altına üretiliyor, CI güncelliğini denetliyor. Web bu tipleri kullanıyor (SAD-1, PR #3; SAD-2 dalı) |
| SAM-3 | Yerel API iskeleti: health, iş oluştur/durum/canlı ilerleme (SSE), sahte hat + fikstür GLB, OpenAPI | ✅ Uçtan uca sahte iş testleri geçiyor; [ADR 0006](../adr/0006-yerel-api.md) kabul edildi | `crates/queue`, `crates/api`, [`docs/api/`](../api/README.md) | `naso-queue` (bellek içi kuyruk; SAM-4 ile kalıcı seçenek), `naso-api` (`/v1` yolları, SSE, Host/Origin koruması, CORS, oturum belirteci), `naso-api-dev` geliştirme sunucusu (`cargo run -p naso-api`). OpenAPI 3.1 elle yazılı; belge ile gerçek yanıtlar arasındaki uyumu testler denetliyor. `ErrorCode`'a `not_found` ve `conflict` eklendi ([ADR 0005](../adr/0005-sozlesmeler-v0.md) madde 9) |
| SAM-4 | Şifreli SQLite iş deposu, şema geçişi ve yeniden başlatma | ✅ Kalıcılık kabul testi ve tam WSL test koşusu geçti. Gerçek anahtar deposu testi ilk kez Windows CI'da koşacak | `crates/store`, `crates/queue`, `crates/api` | İşler, iptal istekleri ve GLB sonuçları diskte saklanır. Yarım kalan işler aynı kimlikle yeniden kuyruğa girer. [ADR 0007](../adr/0007-kalici-is-deposu.md) |
| SAM-5 | Şifreli dosya deposu, imha, şifreli yedekleme / geri yükleme | ✅ Yedekten geri yükleme testleri geçiyor; [ADR 0011](../adr/0011-dosya-deposu-imha-ve-yedekleme.md) ekip onayı bekliyor | `crates/store`, `crates/queue` | `FileStore` (dosya başına anahtar, 64 KiB parçalı akış şifreleme), bitmiş iş silme, kurtarma anahtarlı tam yedek ve geri yükleme, toplu imha. Yedek zamanlaması ve arayüzü yok; `naso-api-dev` henüz dosya deposunu kullanmıyor (yükleme ucu SAM-9/SAM-13) |
| SAM-6 | Süreç içi kuyruk + worker; aşama çatısı: zaman aşımı, iptal, yeniden deneme, yedek zinciri, GPU semaforu | ✅ Sahte aşamalarla zincir testleri geçiyor; [ADR 0010](../adr/0010-worker-ve-asama-catisi.md) ekip onayı bekliyor | `crates/worker`, `crates/queue` | `Pipeline` + `Worker` (tek seferde tek iş), `GpuSemaphore` (varsayılan 1 izin). `PackagedOutput` `contracts`'a taşındı. Gerçek aşamaların bağlanması SAM-9'da; `naso-api-dev` hâlâ sahte koşucuyu kullanıyor |
| SAM-7 | `ort` sarmalayıcı + imzalı model paketi yükleyici | Yarım: kod ve yerel testler tamam, kabul ölçütü (üç platformda çalışma) CI'da doğrulanacak; [ADR 0012](../adr/0012-model-calisma-zamani-ve-imzali-paket.md) ekip onayı bekliyor | `crates/perceive`, `crates/license`, `.github/workflows/ci.yml` | Ed25519 imzalı paket (`naso-model-sign` ile imzalanır), ONNX Runtime 1.31.0 çalışma anında yüklenir; `Auto`, CPU ve macOS'ta CoreML. CUDA ve DirectML lisans kararına kadar kapalı |
| SAM-8 | Ingest: JPG/PNG çözümleme, EXIF yönü, boyut sınırları | ✅ Bozuk ve dev dosya testleri geçiyor | `crates/imaging`, `crates/contracts` | `IngestStage` fotoğrafları `FileStore`'dan okur; yönü düzeltilmiş RGB8 ve 35 mm odaktan kamera içselleri üretir, videoları kare seçimine (SAM-14) bırakır. Yalnız JPEG ve PNG. Gerçek hatta bağlanması SAM-9'da |

SAM-1/SAM-2 sonunda CI'ın komutları yerelde (Windows, MSVC, Rust 1.100.1) geçti: 306 test, `cargo deny --all-features check` temiz. GitHub'da `develop` push'larında ve PR #2'de de yeşil. Gerçek FLAME dosyası isteyen 3 test, dosya olmadığında erken dönüyor (anatomy, parity, flame_contracts); CI'da da öyle olacak.

SAM-3 kodu, Windows'ta yeni derlenen `.exe` dosyalarını engelleyen Smart App Control yüzünden WSL'de (Ubuntu) derlenip sınandı. `cargo clippy --workspace --all-targets -- -D warnings`, `cargo deny` ve `cargo fmt --check` geçti. Linux'ta kayan nokta farkı veren üç `naso-facemodel` fikstür testi atlandı ve 389 test geçti. SAM-3'ün belirteçsiz hâli Windows CI'da da geçti (PR #3'ün CI'ı; Sadık bildirdi).

SAM-4 için Ubuntu WSL'deki `~/bin/nf` sarmalayıcısıyla 398 testin tamamı geçti. Sentetik modelde kullanılan açı değerleri sabitlendi ve üç `naso-facemodel` testi mevcut fikstürlerle geçti (`5a8312b`). Biçim, Clippy ve `cargo deny check` denetimleri geçti. Ayrı süreçlerle yürütülen kalıcılık denemesinde sentetik anahtar kullanıldı ve süreç kesildikten sonra durum, GLB ve iptal isteğinin korunduğu doğrulandı. Windows Credential Manager ve macOS Keychain kodu çapraz denetlendi. Bu makinede yerel Windows derlemesini Smart App Control engelledi (`os error 4551`).

Oturum belirteci ve Windows anahtar deposu testinden sonra (2026-12-12): WSL'de workspace `clippy -D warnings` ve 405 testin tamamı geçti, `cargo fmt --check` temiz, yeni bağımlılık yok. Gerçek Credential Manager testi (`naso-store`, `keys.rs`) bu makinede koşulamadı; Windows hedefine çapraz `clippy` ile denetlendi, ilk koşusu Windows CI'da. macOS Keychain'in gerçek koşusu henüz yok.

SAM-6 için WSL'de workspace `clippy -D warnings` ve 446 testin tamamı geçti, `cargo fmt --check` ve `cargo deny` temiz, yeni dış bağımlılık yok. Testler gerçek zaman kullandığı için worker testleri 20 kez, ayrıca 2 çekirdekte yük altında 10 kez tekrarlandı; hepsi geçti. Windows'taki ilk koşu CI'da olacak.

SAM-5 için WSL'de `naso-store` ve `naso-queue` testleri (55) geçti; testler sentetik anahtar ve veri kullanıyor. Windows Credential Manager'a anahtar kurma/silme ve Windows dosya davranışı bu makinede koşulamadı (Smart App Control); ilk koşu Windows CI'da. Windows, içinde açık dosya olan dizini taşıtmadığı için geri yükleme kilitleri taşımadan sonra alıyor; virüs tarayıcısı kaynaklı geçici redde karşı taşıma yeniden deneniyor.

SAM-7 için WSL'de gerçek ONNX Runtime 1.31.0 ile `naso-license` ve `naso-perceive` testleri (20) geçti, atlanan yok; macOS hedefine çapraz `clippy` temiz ve CI'ın indirdiği macOS ile Windows arşivlerinin SHA-256 değerleri doğrulandı. SAM-5 ve SAM-7 birlikteyken WSL'de workspace `clippy -D warnings` temiz, 493 testin tamamı geçti, `cargo fmt --check` ve `cargo deny` temiz. macOS ve Windows'ta gerçek çıkarım ilk kez CI'da koşacak.

SAM-8 testlerinde yalnız bellekte üretilen sentetik görüntüler var (bozuk, kesik, dev başlıklı ve EXIF'li dosyalar). WSL'de workspace `clippy -D warnings` temiz, 510 testin tamamı geçti; `cargo fmt --check` ve `cargo deny` temiz. `naso-imaging` Windows'ta Smart App Control'e takıldığı için ilk Windows derlemesi CI'da.

## Açık işler

- SAM-2: Sadık PR #2'yi iki madde netleşince onaylayacak: (1) `facemodel::rig::Measurements`'taki `NaN` → `Option` (`NaN` JSON'da `null` yazılıyor ve geri okunamıyor), (2) rig tiplerinin `contracts`'a taşınması ([ADR 0005](../adr/0005-sozlesmeler-v0.md) açık maddesi). İkisi de Serhat'ın `facemodel` crate'ine dokunuyor. Sadık, `percent` birimi ve `depth` ölçek kaynağının aynı PR'a girmesini de iyi buluyor. Ekibin ADR 0005 açık maddelerine kararından sonra ADR "kabul edildi", SAM-2 ✅ yapılacak.
- SAM-3 sonrası: belirteç açıkken web `Authorization` başlığını vermeli (SAD-2 istemcisi `getToken` destekliyor, `createApi()` henüz vermiyor); ürün kabuğu (SAM-9) açılışta belirteç üretip `AppState::with_token` ile vermeli.
- SAM-4/SAM-5: Windows CI'da gerçek anahtar deposu testlerinin ilk koşusu izlenecek, kırmızı olursa düzeltilecek.
- SAM-5: kurtarma anahtarının kliniğe bir kez gösterilmesi, kaybolursa yedeklerin açılamayacağı uyarısı ve yarım kalan geri yüklemenin açıklanması arayüzün işi (SAD-12). Yedek zamanlaması ve saklama süresi kararı açık; eski yedeklerin imhası kliniğin sorumluluğunda (KVKK kılavuzuna yazılmalı).
- SAM-6 sonrası, aşama sahipleri (SER, GOR, SAM) için: `Stage::run` uzun işlerde `ctx.cancel().check()` çağırmalı (çağırmayan aşama terk edilse de GPU iznini tutar) ve panik mesajına hasta verisi koymamalı ([ADR 0010](../adr/0010-worker-ve-asama-catisi.md)). Varsayılan süreler SAM-12 ölçümlerinden sonra ayarlanacak.
- SAM-7: CI'daki `inference` işinin üç platformda ilk koşusu izlenecek; yeşilse SAM-7 ✅ yapılacak.
- SAM-7: model testlerini yerelde koşmak isteyen (SAM, GOR) ONNX Runtime 1.31.0'ı indirip `ORT_DYLIB_PATH` ile göstermeli. DirectML ve CUDA/cuDNN lisans kararı ([LISANS_KAYDI.md](../LISANS_KAYDI.md) "Karar bekliyor") ve üretim model imza anahtarının üretilmesi (SAM-9 öncesi) açık.
- SAM-8: masaüstü içe aktarımında HEIC desteklenmiyor ("JPEG olarak aktarın"); HEIC lisans incelemesi açık. EXIF'te 35 mm odak yoksa `intrinsics` boş kalır; varsayımı `fit` yapmalı (SER).
- SAM-8/SAM-12: 64 MP progresif JPEG çözülürken geçici bellek yaklaşık 0,9 GB olabilir (`zune-jpeg` tamponları sınıra girmiyor, iş toplamına eklenir); donanım ölçümlerinde izlenecek.
- SAM-15 kullanıcıları ve rolleri eklerken 401/403 için ayrı hata kodlarını ve `Origin` göndermeyen istekleri gözden geçirmeli.
- GitHub'da `main` dal koruması (PR + onay + yeşil CI zorunlu) açılacak; repo yöneticisi gerekir.
- CI'ın tam test koşusu yalnız Windows'ta; `naso-license` ve `naso-perceive` ayrıca `inference` işinde Linux, macOS ve Windows'ta koşuyor. Platform kararı (plan §14, madde 2) kapanınca tam koşuya macOS eklenecek.
- GPU testleri CI'da koşulmuyor (gerçek GPU yok); `render` değişince yerelde `cargo test -p naso-render --features gpu`.

## Windows geliştirme ortamı

MSVC toolchain'i kullan: `rustup override set stable-x86_64-pc-windows-msvc` (Visual Studio C++ araçları gerekir). GNU/MinGW kurulumları link aşamasında sorun çıkarabiliyor.

Windows Smart App Control (açıksa) yeni derlenen `.exe` dosyalarını engelleyebilir (`os error 4551`); `cargo build` ve `cargo test` kırılır. Güvenlik ayarına dokunmadan cargo'yu WSL'de (Ubuntu) çalıştırmak işe yarıyor; `CARGO_TARGET_DIR`'ı WSL'in kendi diskinde tut. `cargo fmt` ve `cargo deny` Windows'ta çalışır.
