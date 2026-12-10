# Samet — Platform ve çalışma zamanı: ilerleme durumu

Son güncelleme: 2026-12-10. Kaynak görev listesi: [URUN_PLANI.md §11.3](../URUN_PLANI.md).

## Görev durumu

| Kod | Görev | Durum | Dosya | Not |
|---|---|---|---|---|
| SAM-1 | Monorepo iskeleti + CI | CI yazıldı; GitHub'da yeşil koşu bekleniyor | `.github/workflows/ci.yml` | fmt, clippy (`gpu` özelliği dahil), test, `cargo-deny`; web adımları `web/package.json` gelince çalışır. `develop`/`main` push'unda ve PR'larda koşar |
| SAM-2 | `contracts` crate + TS tip üretimi | v0 taslağı hazır; ORT-2 atölyesinde onay bekliyor | `crates/contracts`, [ADR 0005](../adr/0005-sozlesmeler-v0.md) | 48 TS tipi `cargo test` ile `crates/contracts/bindings/` altına üretiliyor, CI güncelliğini denetliyor. `web/` henüz yok; repodaki örnek, rig ve topoloji JSON'ları bu tiplerle `tsc --strict` denetiminden geçti |

CI'ın komutları yerelde (Windows, MSVC, Rust 1.100.1) geçti: 305 test, `cargo deny --all-features check` temiz. Gerçek FLAME dosyası isteyen 3 test, dosya olmadığında erken dönüyor (anatomy, parity, flame_contracts); CI'da da öyle olacak.

## Açık işler

- GitHub'da CI yeşil görülünce (`develop` → `main` PR'ında) plan tablosunda SAM-1 ✅ yapılacak.
- SAM-2: ORT-2 atölyesinde ADR 0005'teki açık maddeler karara bağlanacak; onaylanınca ADR "kabul edildi", SAM-2 ✅ yapılacak.
- Serhat'a bildirilecek: `facemodel`'e yalnız TS üretim öznitelikleri eklendi; `Measurements`'taki `NaN` JSON'da `null` yazıldığı için geri okunamıyor.
- GitHub'da `main` dal koruması (PR + onay + yeşil CI zorunlu) açılacak; repo yöneticisi gerekir.
- CI yalnız Windows'ta test ediyor. Platform kararı (plan §14, madde 2) kapanınca macOS eklenecek.
- GPU testleri CI'da koşulmuyor (gerçek GPU yok); `render` değişince yerelde `cargo test -p naso-render --features gpu`.

## Windows geliştirme ortamı

MSVC toolchain'i kullan: `rustup override set stable-x86_64-pc-windows-msvc` (Visual Studio C++ araçları gerekir). GNU/MinGW kurulumları link aşamasında sorun çıkarabiliyor.
