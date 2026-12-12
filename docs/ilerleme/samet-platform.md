# Samet — Platform ve çalışma zamanı: ilerleme durumu

Son güncelleme: 2026-12-12. Kaynak görev listesi: [URUN_PLANI.md §11.3](../URUN_PLANI.md).

## Görev durumu

| Kod | Görev | Durum | Dosya | Not |
|---|---|---|---|---|
| SAM-1 | Monorepo iskeleti + CI | ✅ PR #2'de CI yeşil (2026-12-10) | `.github/workflows/ci.yml` | fmt, clippy (`gpu` özelliği dahil), test, `cargo-deny`; web adımları `web/package.json` gelince çalışır. `develop`/`main` push'unda ve PR'larda koşar |
| SAM-2 | `contracts` crate + TS tip üretimi | v0 taslağı hazır; PR #2'de ekip onayı bekliyor (ORT-2) | `crates/contracts`, [ADR 0005](../adr/0005-sozlesmeler-v0.md) | 48 TS tipi `cargo test` ile `crates/contracts/bindings/` altına üretiliyor, CI güncelliğini denetliyor. `web/` henüz yok; repodaki örnek, rig ve topoloji JSON'ları bu tiplerle `tsc --strict` denetiminden geçti |
| SAM-3 | Yerel API iskeleti: health, iş oluştur/durum/canlı ilerleme (SSE), sahte hat + fikstür GLB, OpenAPI | Kod ve testler hazır, `develop`'ta (2026-12-12'de push'landı, PR #2'ye eklendi); [ADR 0006](../adr/0006-yerel-api.md) web tarafının yanıtını bekliyor | `crates/queue`, `crates/api`, [`docs/api/`](../api/README.md) | `naso-queue` (bellek içi kuyruk), `naso-api` (`/v1` yolları, SSE, Host/Origin koruması, CORS), `naso-api-dev` geliştirme sunucusu (`cargo run -p naso-api`). OpenAPI 3.1 elle yazılı; belge ile gerçek yanıtlar arasındaki uyumu testler denetliyor. `ErrorCode`'a `not_found` ve `conflict` eklendi ([ADR 0005](../adr/0005-sozlesmeler-v0.md) madde 9) |
| SAM-4 | Şifreli SQLite iş deposu, şema geçişi ve yeniden başlatma | ✅ Kalıcılık kabul testi ve tam WSL test koşusu geçti. | `crates/store`, `crates/queue`, `crates/api` | İşler, iptal istekleri ve GLB sonuçları diskte saklanır. Yarım kalan işler aynı kimlikle yeniden kuyruğa girer. [ADR 0007](../adr/0007-kalici-is-deposu.md) |

SAM-1/SAM-2 sonunda CI'ın komutları yerelde (Windows, MSVC, Rust 1.100.1) geçti: 306 test, `cargo deny --all-features check` temiz. GitHub'da `develop` push'larında ve PR #2'de de yeşil. Gerçek FLAME dosyası isteyen 3 test, dosya olmadığında erken dönüyor (anatomy, parity, flame_contracts); CI'da da öyle olacak.

SAM-3 kodu, Windows'ta yeni derlenen `.exe` dosyalarını engelleyen Smart App Control yüzünden WSL'de (Ubuntu) derlenip sınandı. `cargo clippy --workspace --all-targets -- -D warnings`, `cargo deny` ve `cargo fmt --check` geçti. Linux'ta kayan nokta farkı veren üç `naso-facemodel` fikstür testi atlandı ve 389 test geçti. SAM-3 kodu Windows CI'da ilk kez push'la koşuyor.

SAM-4 için Ubuntu WSL'deki `~/bin/nf` sarmalayıcısıyla 398 testin tamamı geçti. Sentetik modelde kullanılan açı değerleri sabitlendi ve üç `naso-facemodel` testi mevcut fikstürlerle geçti (`5a8312b`). Biçim, Clippy ve `cargo deny check` denetimleri geçti. Ayrı süreçlerle yürütülen kalıcılık denemesinde sentetik anahtar kullanıldı ve süreç kesildikten sonra durum, GLB ve iptal isteğinin korunduğu doğrulandı. Windows Credential Manager ve macOS Keychain kodu çapraz denetlendi. Yerel anahtar deposu çalıştırma testi bekliyor. Bu makinede yerel Windows derlemesini Smart App Control engelledi (`os error 4551`).

## Açık işler

- SAM-2: PR #2'de Sadık'ın incelemesi ve ekibin ADR 0005 açık maddelerine kararı bekleniyor (ORT-2); onaylanınca ADR "kabul edildi", SAM-2 ✅ yapılacak.
- SAM-3: commit'ler 2026-12-12'de `develop`'a push'landı (PR #2'ye eklendi); Windows CI'daki ilk koşu izlenecek, kırmızı olursa düzeltilecek. [ADR 0006](../adr/0006-yerel-api.md) açık maddelerine Sadık'ın yanıtı bekleniyor (SSE istemcisi, iptal ucu, port, kimlik doğrulama zamanlaması, `web/src/contracts/examples.ts` içinde `ErrorCode`'un yeni üyeleri); yanıtla ADR "kabul edildi", SAM-3 ✅ olur.
- SAM-6 worker'ı aşamadaki paniği (`JoinError`) `failed` durumuna çevirmeli. Kalıcı kuyruk açılışta `running` kalan işleri kurtarır. SAM-15 kimlik doğrulamayı eklerken 403 için ayrı hata kodunu ve `Origin` göndermeyen istekleri gözden geçirmeli.
- Serhat'ın görmesi gerekiyor (PR #2 açıklamasında da yazıyor): `facemodel`'e yalnız TS üretim öznitelikleri eklendi; `Measurements`'taki `NaN` JSON'da `null` yazıldığı için geri okunamıyor.
- GitHub'da `main` dal koruması (PR + onay + yeşil CI zorunlu) açılacak; repo yöneticisi gerekir.
- CI yalnız Windows'ta test ediyor. Platform kararı (plan §14, madde 2) kapanınca macOS eklenecek.
- GPU testleri CI'da koşulmuyor (gerçek GPU yok); `render` değişince yerelde `cargo test -p naso-render --features gpu`.

## Windows geliştirme ortamı

MSVC toolchain'i kullan: `rustup override set stable-x86_64-pc-windows-msvc` (Visual Studio C++ araçları gerekir). GNU/MinGW kurulumları link aşamasında sorun çıkarabiliyor.

Windows Smart App Control (açıksa) yeni derlenen `.exe` dosyalarını engelleyebilir (`os error 4551`); `cargo build` ve `cargo test` kırılır. Güvenlik ayarına dokunmadan cargo'yu WSL'de (Ubuntu) çalıştırmak işe yarıyor; `CARGO_TARGET_DIR`'ı WSL'in kendi diskinde tut. `cargo fmt` ve `cargo deny` Windows'ta çalışır.
