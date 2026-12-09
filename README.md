# NasoFrame

Fotoğraftan kişiye özel 3D kafa ve burun simülasyonu. Klinikte, yerelde çalışır; yalnız klinik personeli kullanır, hasta verisi klinikten çıkmaz.

- Ürün planı: [docs/URUN_PLANI.md](docs/URUN_PLANI.md)
- Mimari / crate katmanları: [docs/MIMARI.md](docs/MIMARI.md)
- Lisans kaydı: [docs/LISANS_KAYDI.md](docs/LISANS_KAYDI.md)
- Kararlar (ADR): [docs/adr/](docs/adr/)

## Yapı

```text
crates/   Rust çekirdeği (Cargo workspace, crate adları naso-*)
desktop/  Tauri masaüstü uygulaması (klinikte çalışır)
web/      React + Three.js masaüstü arayüzü
mobile/   Çekim uygulaması (React Native, iOS + Android)
ml/       Python: sentetik veri, eğitim, değerlendirme, ONNX export (çevrimdışı)
models/   Model paketi manifestleri (dosyalar Git dışında)
docs/     Plan, mimari, ADR, sözleşmeler, lisans kaydı
deploy/   Bulut servisleri (lisans, güncelleme)
```

## Geliştirme

```sh
cargo check
cargo clippy --all-targets
cargo deny check licenses   # cargo install cargo-deny
```
